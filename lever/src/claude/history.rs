use super::events::usable_task_title;
use super::format::{format_tool_call, format_tool_result_detail, redact_claude_text};
use super::protocol::is_valid_uuid;
use super::transcript::{MAX_TRANSCRIPT, Transcript, entries, projects};
use super::{configured_dir, store_key};
use crate::fulcrum::{strip_share_fences, visible_share_blocks};
use crate::harness::{HarnessConfig, HarnessEvent, ImportedAct, ImportedSubagent, ImportedTurn, SessionHistory};
use crowbar_fs::open_regular_beneath_nofollow;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Read;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};

const MAX_HELPER_FILES: usize = 1024;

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
    let mut found = None;
    for dir in projects(root).map_err(|_| ())? {
        let Ok(file) = Transcript::open(root, &dir.join(&name), MAX_TRANSCRIPT) else {
            continue;
        };
        let mut replay = Replay::new(home, id);
        let Ok(Some(session)) = file.main_session(id, |row, prompt| replay.message(row, prompt)) else {
            continue;
        };
        if session.cwd != cwd || found.is_some() {
            return Err(());
        }
        replay.history.title = session.title;
        found = Some((dir, replay));
    }
    let (dir, mut replay) = found.ok_or(())?;
    replay.finish_text();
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
    agents: HashMap<String, Option<String>>,
    ids: Vec<&'a str>,
    blocks: Vec<String>,
}

impl<'a> Replay<'a> {
    fn new(home: &'a Path, session: &'a str) -> Self {
        Self {
            home,
            session,
            history: SessionHistory::default(),
            calls: HashMap::new(),
            agents: HashMap::new(),
            ids: vec![session],
            blocks: Vec::new(),
        }
    }

    fn message(&mut self, row: &Value, prompt: Option<&str>) {
        if let Some(text) = prompt {
            self.finish_text();
            self.history.turns.push(ImportedTurn {
                message: redact_claude_text(text, self.ids.clone()),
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
            let results = content
                .as_array()
                .into_iter()
                .flatten()
                .filter(|block| block["type"] == "tool_result");
            let single = results.clone().nth(1).is_none();
            let result = &row["toolUseResult"];
            let link = result.get("toolUseId").or_else(|| result.get("tool_use_id"));
            for block in results {
                let linked = link.map_or(single, |id| *id == block["tool_use_id"]);
                self.result(block, if linked { result } else { &Value::Null });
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
        if !text.is_empty() {
            self.blocks.push(text.to_owned());
        }
    }

    fn finish_text(&mut self) {
        let Some(turn) = self.history.turns.last_mut() else {
            return;
        };
        let mut offsets = vec![0];
        for text in visible_share_blocks(self.blocks.drain(..)) {
            if !text.is_empty() {
                if !turn.answer.is_empty() && !turn.answer.ends_with('\n') && !text.starts_with('\n') {
                    turn.answer.push('\n');
                }
                turn.answer.push_str(&redact_claude_text(&text, self.ids.clone()));
            }
            offsets.push(turn.answer.len() as u64);
        }
        for at in turn
            .acts
            .iter_mut()
            .filter_map(|act| act.at.as_mut())
            .chain(turn.subagents.iter_mut().filter_map(|sub| sub.at.as_mut()))
        {
            *at = offsets[*at as usize];
        }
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
        let at = Some(self.blocks.len() as u64);
        let mut ids = self.ids.clone();
        ids.push(id);
        let clean = |text: &str| redact_claude_text(&strip_share_fences(text), ids.clone());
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
                after_acts: Some(turn.acts.len()),
                ..ImportedSubagent::default()
            });
        } else {
            self.calls.insert(id.into(), Call::Act(index, turn.acts.len()));
            let formatted = format_tool_call(name, input, self.home, None);
            turn.acts.push(ImportedAct {
                harness_call_id: id.into(),
                kind: formatted.kind.into(),
                title: clean(&formatted.title),
                state: "failed".into(),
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
        let mut ids = self.ids.clone();
        ids.push(id);
        match self.calls.get(id) {
            Some(&Call::Act(t, i)) => {
                let act = &mut self.history.turns[t].acts[i];
                act.state = state.into();
                if let Some(output) = format_tool_result_detail(&act.title, block.get("content"), failed) {
                    act.detail = Some(redact_claude_text(&output, ids));
                }
            }
            Some(&Call::Helper(t, i)) => {
                let helper = &mut self.history.turns[t].subagents[i];
                helper.state = state.into();
                let agent = result["agentId"].as_str().filter(|s| valid_agent(s));
                if let Some(agent) = agent {
                    link_agent(&mut self.agents, id, agent);
                    ids.push(agent);
                }
                let detail = format_tool_result_detail("", result.get("content"), failed)
                    .or_else(|| format_tool_result_detail("", block.get("content"), failed))
                    .map(|text| {
                        let visible = text
                            .lines()
                            .take_while(|line| !line.trim_start().starts_with("agentId:"))
                            .collect::<Vec<_>>()
                            .join("\n");
                        redact_claude_text(visible.trim(), ids)
                    })
                    .filter(|text| !text.is_empty());
                if failed {
                    helper.error = detail;
                } else {
                    helper.answer = detail.unwrap_or_default();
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
        if read_sidecars(root, dir, &mut remaining, &self.calls, &mut self.agents).is_err() {
            return;
        }
        let helpers = self.history.turns.iter_mut().flat_map(|t| &mut t.subagents);
        for helper in helpers.take(MAX_HELPER_FILES) {
            let call = &helper.harness_session_id;
            let Some(Some(agent)) = self.agents.get(call) else {
                continue;
            };
            helper.answer = redact_claude_text(&helper.answer, vec![agent]);
            helper.error = helper.error.take().map(|text| redact_claude_text(&text, vec![agent]));
            if remaining == 0 {
                continue;
            }
            let path = dir.join(format!("agent-{agent}.jsonl"));
            let Ok(file) = Transcript::open(root, &path, remaining) else {
                continue;
            };
            remaining -= file.metadata.len();
            let mut child = Replay::new(self.home, self.session);
            child.ids.extend([agent.as_str(), call.as_str()]);
            child.history.turns.push(ImportedTurn::default());
            let valid = file.rows(|row| {
                if matches!(row["type"].as_str(), Some("user" | "assistant")) {
                    if row["sessionId"] != self.session
                        || (!row["agentId"].is_null() && row["agentId"] != *agent)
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
            child.finish_text();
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

fn link_agent(links: &mut HashMap<String, Option<String>>, call: &str, agent: &str) {
    let link = links.entry(call.into()).or_insert_with(|| Some(agent.into()));
    if link.as_deref() != Some(agent) {
        *link = None;
    }
}

fn read_sidecars(
    root: &Path,
    dir: &Path,
    remaining: &mut u64,
    calls: &HashMap<String, Call>,
    links: &mut HashMap<String, Option<String>>,
) -> Result<(), ()> {
    let entries = entries(root, dir).map_err(|_| ())?;
    let mut names = Vec::new();
    let mut count = 0;
    for entry in entries {
        let entry = entry.map_err(|_| ())?;
        if matches!(entry.file_name().to_bytes(), b"." | b"..") {
            continue;
        }
        count += 1;
        if count > MAX_HELPER_FILES {
            return Err(());
        }
        let Ok(name) = entry.file_name().to_str() else { continue };
        let Some(agent) = name
            .strip_prefix("agent-")
            .and_then(|s| s.strip_suffix(".meta.json"))
            .filter(|s| valid_agent(s))
        else {
            continue;
        };
        names.push(agent.to_owned());
    }
    for agent in names {
        if *remaining == 0 {
            return Err(());
        }
        let path = dir.join(format!("agent-{agent}.meta.json"));
        let Ok((file, meta)) = open_regular_beneath_nofollow(root, &path, Some((*remaining).min(64 * 1024))) else {
            continue;
        };
        *remaining -= meta.len();
        if let Ok(metadata) = serde_json::from_reader::<_, Value>(file.take(meta.len()))
            && metadata["parentAgentId"].is_null()
            && let Some(call) = metadata["toolUseId"].as_str()
            && matches!(calls.get(call), Some(Call::Helper(..)))
        {
            link_agent(links, call, &agent);
        }
    }
    Ok(())
}
