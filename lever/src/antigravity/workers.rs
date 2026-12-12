use crate::acp::{ReadLaunch, Worker, WorkerBatch, WorkerLinks};
use crate::discovery::parse_rfc3339_unix;
use rustix::fs::Dir;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

const LIMIT: usize = 32;
const FILE_BYTES: u64 = 128 * 1024;

fn uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

fn call_id(call: &str) -> bool {
    call.strip_prefix("call_")
        .is_some_and(|n| !n.is_empty() && n.len() <= 32 && n.bytes().all(|b| b.is_ascii_digit()))
}

pub(super) fn caller(call: &str) -> Option<&str> {
    let (id, call) = call.split_once(':')?;
    (uuid(id) && call_id(call)).then_some(id)
}

struct Records {
    folder: PathBuf,
    root: String,
    reads: AtomicU64,
    bytes: AtomicU64,
}

fn spend(remaining: &AtomicU64, charge: u64) -> Option<()> {
    remaining
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(charge))
        .ok()
        .map(|_| ())
}

type Time = (i64, u32);

fn when(message: &Value) -> Option<Time> {
    let s = message["timestamp"].as_str()?;
    let seconds = parse_rfc3339_unix(s)?;
    let fraction = s.strip_suffix('Z')?.split_once('.').map_or("", |(_, f)| f);
    if fraction.len() > 9 {
        return None;
    }
    let nanos = fraction
        .bytes()
        .chain(std::iter::repeat(b'0'))
        .take(9)
        .fold(0u32, |n, d| n * 10 + u32::from(d - b'0'));
    Some((seconds, nanos))
}

fn arguments(tool: &Value) -> Option<Value> {
    serde_json::from_str(tool["argumentsJson"].as_str()?).ok()
}

impl Records {
    fn path(session: &str, relative: &str) -> PathBuf {
        Path::new("antigravity-cli/brain")
            .join(session)
            .join(".system_generated")
            .join(relative)
    }

    fn ids(&self, session: &str, folder: &str) -> Option<Vec<String>> {
        spend(&self.reads, 1)?;
        let path = Self::path(session, folder);
        let dir = match crowbar_fs::open_dir_beneath_nofollow(&self.folder, &path) {
            Ok(dir) => dir,
            Err(e) if e.kind() == ErrorKind::NotFound => return Some(Vec::new()),
            Err(_) => return None,
        };
        let mut ids = Vec::new();
        for (n, entry) in Dir::new(dir).ok()?.enumerate() {
            if n >= 128 {
                return None;
            }
            let entry = entry.ok()?;
            if let Some(id) = entry
                .file_name()
                .to_str()
                .ok()?
                .strip_suffix(".json")
                .filter(|id| uuid(id))
            {
                ids.push(id.to_owned());
            }
        }
        ids.sort_unstable();
        Some(ids)
    }

    fn read(&self, session: &str, relative: &str) -> Option<Vec<u8>> {
        spend(&self.reads, 1)?;
        let limit = FILE_BYTES.min(self.bytes.load(Ordering::Relaxed));
        let (file, meta) =
            crowbar_fs::open_regular_beneath_nofollow(&self.folder, &Self::path(session, relative), Some(limit))
                .ok()?;
        if meta.nlink() != 1 {
            return None;
        }
        let mut buf = Vec::new();
        file.take(limit + 1).read_to_end(&mut buf).ok()?;
        spend(&self.bytes, buf.len() as u64)?;
        (buf.len() as u64 <= limit).then_some(buf)
    }

    fn json(&self, session: &str, relative: &str) -> Option<Value> {
        serde_json::from_slice(&self.read(session, relative)?).ok()
    }

    fn message(&self, to: &str, id: &str) -> Option<Value> {
        let msg = self.json(to, &format!("messages/{id}.json"))?;
        let source = &msg["sourceMetadata"];
        (msg["id"] == id
            && msg["recipient"] == to
            && msg.get("hideFromUser").is_none_or(|v| v == false)
            && source["rootConversationId"] == self.root
            && msg["sender"] == source["conversationId"]
            && source["tool"]["conversationId"] == msg["sender"])
            .then_some(msg)
    }

    fn launched(&self, child: &str, call: &str, name: &str, input: &Value) -> Option<Time> {
        self.ids(child, "messages")?.iter().find_map(|id| {
            let msg = self.message(child, id)?;
            let tool = &msg["sourceMetadata"]["tool"]["toolCall"];
            if msg["sender"] != self.root
                || tool["name"] != name
                || tool["id"] != call
                || arguments(tool).as_ref() != Some(input)
            {
                return None;
            }
            when(&msg)
        })
    }

    fn matches(&self, child: &str, role: &str) -> Option<bool> {
        let entry = self.json(&self.root, &format!("subagents/{child}.json"))?;
        Some(
            entry["conversationId"] == child
                && entry["state"] == "SUBAGENT_STATE_ALIVE"
                && entry["subagentDescriptor"]["role"] == role,
        )
    }

    fn classic(self: Arc<Self>, call: &str, input: &Value) -> Option<WorkerBatch> {
        let title = super::label(&input["Role"])?;
        let prompt = input["Prompt"].as_str()?.to_owned();
        let mut found = None;
        for child in self.ids(&self.root, "subagents")? {
            if child != self.root
                && self.matches(&child, title)?
                && let Some(start) = self.launched(&child, call, "invoke_subagent", input)
            {
                if found.is_some() {
                    return None;
                }
                found = Some((child, start));
            }
        }
        let (id, start) = found?;
        let seen = self.ids(&self.root, "messages")?;
        Some(WorkerBatch {
            members: vec![Worker {
                session_id: id.clone(),
                title: title.to_owned(),
                prompt,
            }],
            reports: Box::new(move || {
                self.inbox(&id, start, &seen)
                    .map_or_default(|text| BTreeMap::from([(id, text)]))
            }),
        })
    }

    fn inbox(&self, child: &str, start: Time, seen: &[String]) -> Option<String> {
        let mut lines = Vec::new();
        for id in self.ids(&self.root, "messages")? {
            if seen.contains(&id) {
                continue;
            }
            let Some(msg) = self.message(&self.root, &id) else {
                continue;
            };
            let tool = &msg["sourceMetadata"]["tool"]["toolCall"];
            if msg["sender"] == child
                && tool["name"] == "send_message"
                && tool["id"].as_str().is_some_and(call_id)
                && let Some(time) = when(&msg).filter(|time| *time > start)
                && let Some(args) = arguments(tool)
                && args["Recipient"] == self.root
                && args["Message"] == msg["content"]
                && let Some(text) = msg["content"].as_str().filter(|s| !s.trim().is_empty())
            {
                lines.push((time, id, text.to_owned()));
            }
        }
        lines.sort_unstable();
        (!lines.is_empty()).then(|| {
            lines
                .into_iter()
                .map(|(_, _, text)| text)
                .collect::<Vec<_>>()
                .join("\n\n")
        })
    }

    fn roster(&self) -> Option<Value> {
        let roster = self.json(&self.root, "swarm/members.json")?;
        (roster["members"]["coordinator"]["conversation_id"] == self.root).then_some(roster)
    }

    fn board(&self) -> Option<Vec<Value>> {
        let buf = self.read(&self.root, "swarm/board.jsonl")?;
        let mut rows = Vec::new();
        let mut seq = 0;
        for line in std::str::from_utf8(&buf).ok()?.lines() {
            let row: Value = serde_json::from_str(line).ok()?;
            let next = row["seq"].as_u64()?;
            if next <= seq {
                return None;
            }
            seq = next;
            rows.push(row);
        }
        Some(rows)
    }

    fn swarm(self: Arc<Self>, call: &str, input: &Value, count: usize) -> Option<WorkerBatch> {
        let base = super::label(&input["name"])?;
        let roster = self.roster()?;
        let before = self.board()?;
        let mut members = Vec::new();
        let mut names = BTreeMap::new();
        for i in 0..count {
            let title = if count > 1 {
                format!("{base}-{}", i + 1)
            } else {
                base.to_owned()
            };
            let child = roster["members"][&title]["conversation_id"]
                .as_str()
                .filter(|id| uuid(id))?;
            if child == self.root || !self.matches(child, &format!("Swarm Worker ({title})"))? {
                return None;
            }
            self.launched(child, call, "swarm", input)?;
            let prompt = [input["brief"].as_str(), input["tasks"].get(i).and_then(Value::as_str)]
                .into_iter()
                .flatten()
                .filter(|text| !text.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n\n");
            names.insert(title.clone(), child.to_owned());
            members.push(Worker {
                session_id: child.to_owned(),
                title,
                prompt,
            });
        }
        Some(WorkerBatch {
            members,
            reports: Box::new(move || self.posts(&names, &before).unwrap_or_default()),
        })
    }

    fn posts(&self, names: &BTreeMap<String, String>, before: &[Value]) -> Option<BTreeMap<String, String>> {
        let roster = self.roster()?;
        let board = self.board()?;
        let mut posts = BTreeMap::<String, String>::new();
        for row in board.strip_prefix(before)? {
            let Some(agent) = row["agent"].as_str() else {
                continue;
            };
            if let Some(id) = names.get(agent)
                && roster["members"][agent]["conversation_id"] == *id
                && row.get("kind").is_none()
                && let Some(text) = row["text"].as_str().filter(|t| !t.trim().is_empty())
            {
                let lines = posts.entry(id.clone()).or_default();
                if !lines.is_empty() {
                    lines.push_str("\n\n");
                }
                lines.push_str(text);
            }
        }
        Some(posts)
    }
}

struct Links {
    records: Arc<Records>,
    calls: HashMap<String, Option<(String, Value)>>,
    remaining: usize,
}

pub(super) fn follow(folder: &Path, session: &str) -> Option<Box<dyn WorkerLinks>> {
    if !uuid(session) || !folder.is_absolute() {
        return None;
    }
    Some(Box::new(Links {
        records: Arc::new(Records {
            folder: folder.to_owned(),
            root: session.to_owned(),
            reads: AtomicU64::new(512),
            bytes: AtomicU64::new(4 * 1024 * 1024),
        }),
        calls: HashMap::new(),
        remaining: LIMIT,
    }))
}

fn workers(name: &str, input: &Value) -> Option<usize> {
    match name {
        "invoke_subagent" => Some(1),
        "swarm" if input["action"] == "add" => {
            let n = match input.get("n") {
                None => 1,
                Some(n) => usize::try_from(n.as_u64()?).ok()?,
            };
            let tasks = match input.get("tasks") {
                None => 0,
                Some(tasks) => tasks.as_array()?.len(),
            };
            Some(n.max(tasks).max(1))
        }
        _ => None,
    }
}

impl WorkerLinks for Links {
    fn launch(&mut self, update: &Value) -> Option<ReadLaunch> {
        let call = update["toolCallId"].as_str().filter(|id| call_id(id))?;
        let input = &update["rawInput"];
        if update["sessionUpdate"] == "tool_call" {
            if let Some(previous) = self.calls.get_mut(call) {
                *previous = None;
                return None;
            }
            let name = super::native_tool(update)?;
            if self.calls.len() < LIMIT
                && update["status"] == "in_progress"
                && workers(name, input)? <= self.remaining
                && input.to_string().len() <= FILE_BYTES as usize
            {
                self.calls
                    .insert(call.to_owned(), Some((name.to_owned(), input.clone())));
            }
            return None;
        }
        let proposed = self.calls.get_mut(call)?;
        let (name, args) = proposed.as_ref()?;
        if update.get("status").is_none_or(|s| s == "in_progress")
            && update.get("name").is_none_or(|n| n == name)
            && update
                .get("title")
                .is_none_or(|t| t.as_str().and_then(|s| s.strip_prefix("Run ")) == Some(name.as_str()))
            && update.get("kind").is_none_or(|k| k == "other")
            && update.get("rawInput").is_none_or(|i| i == args)
            && update["_meta"].get("is_mcp_tool_call").is_none_or(|m| m == false)
        {
            return None;
        }
        let (name, args) = proposed.take()?;
        if update["sessionUpdate"] != "tool_call_update"
            || update["status"] != "completed"
            || super::native_tool(update)? != name
            || &args != input
        {
            return None;
        }
        let count = workers(&name, &args)?;
        self.remaining = self.remaining.checked_sub(count)?;
        let records = Arc::clone(&self.records);
        let call = call.to_owned();
        Some(Box::new(move || {
            if name == "invoke_subagent" {
                records.classic(&call, &args)
            } else {
                records.swarm(&call, &args, count)
            }
        }))
    }
}
