use super::events::usable_task_title;
use super::format::{format_tool_call, format_tool_result_detail, redact_claude_text};
use super::protocol::is_valid_uuid;
use super::transcript::{MAX_TRANSCRIPT, Transcript, projects};
use super::{configured_dir, store_key};
use crate::fulcrum::strip_share_fences;
use crate::harness::{HarnessConfig, HarnessEvent, ImportedAct, ImportedSubagent, ImportedTurn, SessionHistory};
use crowbar_fs::{open_dir_beneath_nofollow, open_regular_beneath_nofollow};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Read;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};

pub(super) struct Load {
    thread: String,
    wake: UnixStream,
    result: Receiver<Result<SessionHistory, ()>>,
}

impl Load {
    pub(super) fn start(
        config: &HarnessConfig,
        key: Option<String>,
        thread: &str,
        id: &str,
        cwd: &str,
    ) -> Option<Self> {
        let dir = configured_dir(config);
        let home = config.home_dir();
        let (wake, signal) = UnixStream::pair().ok()?;
        let (send, result) = mpsc::channel();
        let id = id.to_owned();
        let cwd = cwd.to_owned();
        std::thread::Builder::new()
            .name("claude-history".into())
            .spawn(move || {
                let history = if key.is_some_and(|expected| expected != store_key(&dir)) {
                    Err(())
                } else {
                    read_history(&dir.join("projects"), &home, &id, &cwd)
                };
                let _ = send.send(history);
                drop(signal);
            })
            .ok()?;
        Some(Self {
            thread: thread.into(),
            wake,
            result,
        })
    }

    pub(super) fn fd(&self) -> RawFd {
        self.wake.as_raw_fd()
    }

    pub(super) fn poll(&self) -> Option<HarnessEvent> {
        match self.result.try_recv() {
            Ok(Ok(history)) => Some(HarnessEvent::HistoryLoaded {
                thread_id: self.thread.clone(),
                history,
                catalog: None,
            }),
            Err(TryRecvError::Empty) => None,
            _ => Some(failed(&self.thread)),
        }
    }
}

pub(super) fn failed(thread: &str) -> HarnessEvent {
    HarnessEvent::HistoryLoadFailed {
        thread_id: thread.into(),
        message: "Lever couldn’t read this Claude Code session. Check the original account folder and try again."
            .into(),
    }
}

fn read_history(root: &Path, home: &Path, id: &str, cwd: &str) -> Result<SessionHistory, ()> {
    if !is_valid_uuid(id) || !Path::new(cwd).is_absolute() {
        return Err(());
    }
    let name = format!("{id}.jsonl");
    let mut matching = projects(root)
        .map_err(|_| ())?
        .into_iter()
        .filter(|dir| root.join(dir).join(&name).symlink_metadata().is_ok());
    let dir = matching.next().ok_or(())?;
    if matching.next().is_some() {
        return Err(());
    }
    let mut replay = Replay::new(home, id);
    let session = Transcript::open(root, &dir.join(name), MAX_TRANSCRIPT)?
        .main_session(id, |row, prompt| replay.message(row, prompt))?
        .filter(|session| session.cwd == cwd)
        .ok_or(())?;
    replay.history.title = session.title;
    replay.load_helpers(root, &dir.join(id).join("subagents"));
    Ok(replay.history)
}

enum Call {
    Act(usize, usize),
    Helper(usize, usize),
}

struct Replay<'a> {
    home: &'a Path,
    session: &'a str,
    history: SessionHistory,
    calls: HashMap<String, Call>,
    agents: HashMap<String, String>,
}

impl<'a> Replay<'a> {
    fn new(home: &'a Path, session: &'a str) -> Self {
        Self {
            home,
            session,
            history: SessionHistory::default(),
            calls: HashMap::new(),
            agents: HashMap::new(),
        }
    }

    fn message(&mut self, row: &Value, prompt: Option<&str>) {
        if let Some(text) = prompt {
            self.history.turns.push(ImportedTurn {
                message: redact_claude_text(text, vec![self.session]),
                reference: row["promptId"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| format!("{:x}", Sha256::digest(s.as_bytes()))),
                ..ImportedTurn::default()
            });
            return;
        }
        let message = &row["message"];
        let content = &message["content"];
        if row["type"] == "user" {
            for block in content.as_array().into_iter().flatten() {
                if block["type"] == "tool_result" {
                    self.result(block, &row["toolUseResult"]);
                }
            }
            return;
        }
        if row["type"] != "assistant" || self.history.turns.is_empty() {
            return;
        }
        if let Some(model) = message["model"]
            .as_str()
            .filter(|s| !s.is_empty() && *s != "<synthetic>")
        {
            self.history.model = Some(model.into());
        }
        if let Some(text) = content.as_str() {
            self.text(text);
        }
        for block in content.as_array().into_iter().flatten() {
            match block["type"].as_str() {
                Some("text") => self.text(block["text"].as_str().unwrap_or_default()),
                Some("tool_use") => self.tool(block),
                _ => {}
            }
        }
    }

    fn text(&mut self, text: &str) {
        let text = strip_share_fences(text);
        if text.is_empty() {
            return;
        }
        let Some(turn) = self.history.turns.last_mut() else {
            return;
        };
        let answer = &mut turn.answer;
        if !answer.is_empty() && !answer.ends_with('\n') && !text.starts_with('\n') {
            answer.push('\n');
        }
        answer.push_str(&redact_claude_text(&text, vec![self.session]));
    }

    fn tool(&mut self, block: &Value) {
        let (Some(id), Some(name)) = (block["id"].as_str(), block["name"].as_str()) else {
            return;
        };
        if id.is_empty()
            || self.calls.contains_key(id)
            || matches!(name, "" | "AskUserQuestion" | "EnterPlanMode" | "ExitPlanMode")
        {
            return;
        }
        let index = self.history.turns.len() - 1;
        let turn = &mut self.history.turns[index];
        let input = &block["input"];
        let at = Some(turn.answer.len() as u64);
        let clean = |text: &str| redact_claude_text(&strip_share_fences(text), vec![self.session, id]);
        if matches!(name, "Agent" | "Task") {
            self.calls.insert(id.into(), Call::Helper(index, turn.subagents.len()));
            let title = usable_task_title(input["description"].as_str())
                .or_else(|| usable_task_title(input["subagent_type"].as_str()))
                .unwrap_or_else(|| "Subagent".into());
            turn.subagents.push(ImportedSubagent {
                harness_session_id: id.into(),
                title: clean(&title),
                state: "stopped".into(),
                prompt: input["prompt"].as_str().map(clean),
                at,
                ..ImportedSubagent::default()
            });
        } else {
            self.calls.insert(id.into(), Call::Act(index, turn.acts.len()));
            let formatted = format_tool_call(name, input, self.home, None);
            turn.acts.push(ImportedAct {
                harness_call_id: id.into(),
                kind: formatted.kind.into(),
                title: clean(&formatted.title),
                state: "stopped".into(),
                detail: formatted.detail.as_deref().map(clean),
                at,
            });
        }
    }

    fn result(&mut self, block: &Value, result: &Value) {
        let Some(id) = block["tool_use_id"].as_str() else {
            return;
        };
        let failed = block["is_error"] == true;
        let state = if failed { "failed" } else { "done" };
        let detail = |title| {
            format_tool_result_detail(title, block.get("content"), failed)
                .map(|text| redact_claude_text(&text, vec![self.session, id]))
        };
        match self.calls.get(id) {
            Some(&Call::Act(t, i)) => {
                let act = &mut self.history.turns[t].acts[i];
                act.state = state.into();
                if let Some(output) = detail(&act.title) {
                    act.detail = Some(output);
                }
            }
            Some(&Call::Helper(t, i)) => {
                let helper = &mut self.history.turns[t].subagents[i];
                helper.state = state.into();
                if let Some(agent) = result["agentId"].as_str().filter(|s| valid_agent(s)) {
                    self.agents.insert(id.into(), agent.into());
                }
                if failed {
                    helper.error = detail("");
                } else {
                    helper.answer = detail("").unwrap_or_default();
                }
            }
            None => {}
        }
    }

    fn load_helpers(&mut self, root: &Path, dir: &Path) {
        if !self.history.turns.iter().any(|t| !t.subagents.is_empty()) {
            return;
        }
        let mut remaining = MAX_TRANSCRIPT;
        let sidecars = agent_sidecars(root, dir, &mut remaining);
        for helper in self.history.turns.iter_mut().flat_map(|t| &mut t.subagents) {
            let call = &helper.harness_session_id;
            let Some(agent) = self.agents.get(call).or_else(|| sidecars.get(call)) else {
                continue;
            };
            let path = dir.join(format!("agent-{agent}.jsonl"));
            let Ok(file) = Transcript::open(root, &path, remaining) else {
                continue;
            };
            remaining -= file.metadata.len();
            let mut child = Self::new(self.home, self.session);
            child.history.turns.push(ImportedTurn::default());
            let valid = file.rows(|row| {
                if matches!(row["type"].as_str(), Some("user" | "assistant")) {
                    if row["sessionId"] != self.session
                        || row["agentId"].as_str().is_some_and(|id| id != agent)
                        || (row["agentId"] != *agent && row["isSidechain"] != true)
                    {
                        return Err(());
                    }
                    if row["isMeta"] != true && row["teamName"].is_null() {
                        child.message(&row, None);
                    }
                }
                Ok(())
            });
            if valid.is_ok()
                && let Some(turn) = child.history.turns.pop()
            {
                if !turn.answer.is_empty() {
                    helper.answer = turn.answer;
                }
                helper.acts = turn.acts;
            }
        }
    }
}

fn valid_agent(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 200
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

fn agent_sidecars(root: &Path, dir: &Path, remaining: &mut u64) -> HashMap<String, String> {
    let mut links = HashMap::new();
    let Ok(entries) = open_dir_beneath_nofollow(root, dir).and_then(|d| Ok(rustix::fs::Dir::new(d)?)) else {
        return links;
    };
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().to_str() else { continue };
        let Some(agent) = name
            .strip_prefix("agent-")
            .and_then(|s| s.strip_suffix(".meta.json"))
            .filter(|s| valid_agent(s))
        else {
            continue;
        };
        let Ok((file, meta)) = open_regular_beneath_nofollow(root, &dir.join(name), Some((*remaining).min(64 * 1024)))
        else {
            continue;
        };
        *remaining -= meta.len();
        if let Ok(metadata) = serde_json::from_reader::<_, Value>(file.take(meta.len()))
            && metadata["parentAgentId"].is_null()
            && let Some(call) = metadata["toolUseId"].as_str()
        {
            links.insert(call.into(), agent.into());
        }
    }
    links
}
