use super::{MAX_READERS, agent_id};
use crate::claude::format::{crowbar_mcp_tool_name, format_tool_call, format_tool_result_detail};
use crate::claude::transcript::{MAX_LINE, MAX_TRANSCRIPT, projects};
use crate::fulcrum::{strip_share_fences, visible_share_blocks};
use crowbar_fs::open_regular_beneath_nofollow;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::Instant;

pub(in crate::claude) enum Change {
    Started(String),
    Message {
        role: &'static str,
        text: String,
    },
    Act {
        call: String,
        kind: Option<&'static str>,
        title: Option<String>,
        state: &'static str,
        detail: Option<String>,
    },
    Ended(&'static str),
}

pub(super) struct Batch {
    pub(super) changes: Vec<(String, Change)>,
    pub(super) drained: bool,
    pub(super) journal_partial: bool,
    pub(super) partial_readers: HashSet<String>,
}

pub(super) struct Watch {
    requests: SyncSender<ReadRequest>,
    pub(super) results: Receiver<Batch>,
    pub(super) reading_since: Option<Instant>,
}

pub(super) struct ReadRequest {
    pub(super) agents: Vec<String>,
    pub(super) last: bool,
    pub(super) known_only: bool,
}

impl Watch {
    pub(super) fn start(root: PathBuf, home: PathBuf, session: String, run: String) -> Option<Self> {
        let (requests, work) = sync_channel::<ReadRequest>(1);
        let (publish, results) = sync_channel(1);
        std::thread::Builder::new()
            .name("claude-workflow".into())
            .spawn(move || {
                let mut files = Files::default();
                while let Ok(request) = work.recv() {
                    if files.directory.is_none() {
                        files.directory = directory(&root, &session, &run);
                    }
                    let mut budget = Budget {
                        remaining: MAX_LINE,
                        rows: 256,
                        more: false,
                        mode: if request.last { ReadMode::Final } else { ReadMode::Live },
                    };
                    let batch = files.read(&root, &home, &session, request.agents, request.known_only, &mut budget);
                    if publish.send(batch).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self {
            requests,
            results,
            reading_since: None,
        })
    }

    pub(super) fn read(&mut self, request: ReadRequest) -> bool {
        self.reading_since = self.requests.try_send(request).is_ok().then(Instant::now);
        self.reading_since.is_some()
    }
}

#[derive(Default)]
struct Cursor {
    identity: Option<(u64, u64)>,
    offset: u64,
    closed: bool,
    partial: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadMode {
    Live,
    Final,
    Snapshot,
}

struct Budget {
    remaining: u64,
    rows: usize,
    more: bool,
    mode: ReadMode,
}

impl Cursor {
    fn read(&mut self, root: &Path, path: &Path, budget: &mut Budget, mut row: impl FnMut(Value)) {
        self.partial = false;
        if self.closed {
            return;
        }
        let Ok((mut file, metadata)) = open_regular_beneath_nofollow(root, path, Some(MAX_TRANSCRIPT)) else {
            return;
        };
        let identity = (metadata.dev(), metadata.ino());
        if *self.identity.get_or_insert(identity) != identity || metadata.len() < self.offset {
            self.closed = true;
            return;
        }
        if metadata.len() == self.offset || file.seek(SeekFrom::Start(self.offset)).is_err() {
            return;
        }
        let mut input = BufReader::new(file.take(metadata.len() - self.offset));
        let mut line = Vec::new();
        while self.offset < metadata.len() {
            if budget.rows == 0 || budget.remaining == 0 {
                budget.more = true;
                break;
            }
            line.clear();
            let Ok(n) = (&mut input).take(MAX_LINE + 1).read_until(b'\n', &mut line) else {
                break;
            };
            if n as u64 > MAX_LINE {
                self.closed = true;
                break;
            }
            if n == 0 || budget.mode == ReadMode::Snapshot && n as u64 > budget.remaining {
                break;
            }
            if budget.mode != ReadMode::Snapshot && !line.ends_with(b"\n") {
                self.partial = budget.mode == ReadMode::Live;
                break;
            }
            self.offset += n as u64;
            budget.rows -= 1;
            budget.remaining = budget.remaining.saturating_sub(n as u64);
            if let Ok(value) = serde_json::from_slice(&line) {
                row(value);
            }
        }
    }
}

#[derive(Default)]
struct Files {
    directory: Option<PathBuf>,
    journal: Cursor,
    readers: BTreeMap<String, Transcript>,
}

fn directory(root: &Path, session: &str, run: &str) -> Option<PathBuf> {
    let mut found = None;
    for project in projects(root).ok()? {
        let main = project.join(format!("{session}.jsonl"));
        if open_regular_beneath_nofollow(root, &main, None).is_ok() {
            if found.is_some() {
                return None;
            }
            found = Some(project.join(session).join("subagents/workflows").join(run));
        }
    }
    found
}

pub(in crate::claude) fn snapshot(
    root: &Path,
    home: &Path,
    session: &str,
    directory: PathBuf,
    remaining: &mut u64,
) -> Vec<(String, Change)> {
    let mut files = Files {
        directory: Some(directory),
        ..Files::default()
    };
    let mut budget = Budget {
        remaining: *remaining,
        rows: 65_536,
        more: false,
        mode: ReadMode::Snapshot,
    };
    let batch = files.read(root, home, session, Vec::new(), false, &mut budget);
    *remaining = budget.remaining;
    batch.changes
}

impl Files {
    fn read(
        &mut self,
        root: &Path,
        home: &Path,
        session: &str,
        agents: Vec<String>,
        known_only: bool,
        budget: &mut Budget,
    ) -> Batch {
        let mut changes = Vec::new();
        let Some(folder) = self.directory.as_deref() else {
            return Batch {
                changes,
                drained: true,
                journal_partial: false,
                partial_readers: HashSet::new(),
            };
        };
        for id in agents.into_iter().take(MAX_READERS) {
            if self.readers.len() < MAX_READERS || self.readers.contains_key(&id) {
                self.readers.entry(id).or_default().reported = true;
            }
        }
        self.journal.read(root, &folder.join("journal.jsonl"), budget, |row| {
            let Some(id) = agent_id(&row) else { return };
            if row.get("sessionId").is_some_and(|owner| owner != session)
                || self
                    .readers
                    .get(id)
                    .is_some_and(|reader| reader.finished || reader.end.is_some())
            {
                return;
            }
            if row["type"] == "started" && self.readers.len() < MAX_READERS {
                let reader = self.readers.entry(id.into()).or_default();
                if !reader.started {
                    reader.started = true;
                    if !known_only {
                        changes.push((id.into(), Change::Started(row["label"].as_str().unwrap_or("").into())));
                    }
                }
            } else if let Some(reader) = self.readers.get_mut(id) {
                match row["type"].as_str() {
                    Some("result") => reader.end = Some(("done", row["result"].as_str().map(String::from))),
                    Some("failed") => reader.end = Some(("failed", None)),
                    _ => {}
                }
            }
        });
        let mut partial_readers = HashSet::new();
        for (id, reader) in &mut self.readers {
            if reader.finished || known_only && !reader.reported {
                continue;
            }
            let path = folder.join(format!("agent-{id}.jsonl"));
            reader.cursor.read(root, &path, budget, |row| {
                if row["isSidechain"] == true && row["sessionId"] == session && row["agentId"] == *id {
                    reader
                        .content
                        .message(&row, home, |change| changes.push((id.clone(), change)));
                }
            });
            if reader.cursor.partial {
                partial_readers.insert(id.clone());
                continue;
            }
            if !budget.more
                && let Some((mut state, result)) = reader.end.take()
            {
                if state == "failed" && stopped(root, folder, id) {
                    state = "stopped";
                }
                if !reader.content.answered_after_act
                    && let Some(result) = result
                {
                    let text = strip_share_fences(&result);
                    if !text.trim().is_empty() {
                        changes.push((id.clone(), Change::Message { role: "answer", text }));
                    }
                }
                reader.finished = true;
                reader.content.calls.clear();
                changes.push((id.clone(), Change::Ended(state)));
            }
        }
        Batch {
            changes,
            drained: !budget.more,
            journal_partial: self.journal.partial,
            partial_readers,
        }
    }
}

fn stopped(root: &Path, folder: &Path, id: &str) -> bool {
    let path = folder.join(format!("agent-{id}.meta.json"));
    let Ok((file, _)) = open_regular_beneath_nofollow(root, &path, Some(65536)) else {
        return false;
    };
    serde_json::from_reader::<_, Value>(file.take(65536)).is_ok_and(|row| row["stoppedByUser"] == true)
}

#[derive(Default)]
struct Transcript {
    cursor: Cursor,
    content: Content,
    started: bool,
    reported: bool,
    finished: bool,
    end: Option<(&'static str, Option<String>)>,
}

#[derive(Default)]
struct Content {
    prompted: bool,
    answered_after_act: bool,
    calls: HashMap<String, (String, bool)>,
}

impl Content {
    fn message(&mut self, row: &Value, home: &Path, mut emit: impl FnMut(Change)) {
        let message = &row["message"];
        if row["type"] != message["role"] || row["isMeta"] == true || row["isApiErrorMessage"] == true {
            return;
        }
        let content = &message["content"];
        let user = match row["type"].as_str() {
            Some("user") => true,
            Some("assistant") => false,
            _ => return,
        };
        let blocks = content.as_array().into_iter().flatten();
        if !user || !self.prompted {
            let text = match content.as_str() {
                Some(text) => strip_share_fences(text),
                None => visible_share_blocks(
                    blocks
                        .clone()
                        .filter(|b| b["type"] == "text")
                        .filter_map(|b| b["text"].as_str()),
                )
                .collect::<Vec<_>>()
                .join("\n"),
            };
            let text = text.trim();
            if !text.is_empty() && !text.starts_with("[Request interrupted") {
                let role = if user {
                    self.prompted = true;
                    "prompt"
                } else {
                    self.answered_after_act = true;
                    "answer"
                };
                emit(Change::Message {
                    role,
                    text: text.into(),
                });
            }
        }
        for block in blocks {
            match (user, block["type"].as_str()) {
                (false, Some("tool_use")) => {
                    let (Some(call), Some(name)) = (block["id"].as_str(), block["name"].as_str()) else {
                        continue;
                    };
                    if call.is_empty() || call.len() > 256 || self.calls.contains_key(call) || self.calls.len() >= 1024
                    {
                        continue;
                    }
                    self.answered_after_act = false;
                    let tool = format_tool_call(name, &block["input"], home, None);
                    self.calls
                        .insert(call.into(), (tool.title.clone(), crowbar_mcp_tool_name(name).is_some()));
                    emit(Change::Act {
                        call: call.into(),
                        kind: Some(tool.kind),
                        title: Some(tool.title),
                        state: "working",
                        detail: tool.detail,
                    });
                }
                (true, Some("tool_result")) => {
                    let Some(call) = block["tool_use_id"].as_str() else {
                        continue;
                    };
                    let Some((title, lever)) = self.calls.remove(call) else {
                        continue;
                    };
                    let failed = block["is_error"] == true;
                    let detail = format_tool_result_detail(&title, lever, block.get("content"), failed);
                    emit(Change::Act {
                        call: call.into(),
                        kind: None,
                        title: None,
                        state: if failed { "failed" } else { "done" },
                        detail,
                    });
                }
                _ => {}
            }
        }
    }
}
