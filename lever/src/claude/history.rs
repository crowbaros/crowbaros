mod workflows;

use super::events::usable_task_title;
use super::format::{HistoryRedactor, crowbar_mcp_tool_name, format_tool_call, format_tool_result_detail};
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
        found = Some((dir, replay, session.title));
    }
    let (dir, mut replay, title) = found.ok_or(())?;
    let helpers = replay.load_helpers(root, &dir.join(id).join("subagents"));
    replay.finish(title, helpers)
}

enum Call {
    Act(usize, usize, bool),
    Helper(usize, usize),
    Workflow(usize, usize, Option<String>),
    Hidden,
}

#[derive(Default)]
struct PendingTurn {
    turn: ImportedTurn,
    blocks: Vec<String>,
}

struct Replay<'a> {
    home: &'a Path,
    session: &'a str,
    model: Option<String>,
    turns: Vec<PendingTurn>,
    calls: HashMap<String, Call>,
    agents: HelperLinks,
    workflows: HelperLinks,
    private: Vec<String>,
}

impl<'a> Replay<'a> {
    fn new(home: &'a Path, session: &'a str) -> Self {
        Self {
            home,
            session,
            model: None,
            turns: Vec::new(),
            calls: HashMap::new(),
            agents: HelperLinks::default(),
            workflows: HelperLinks::default(),
            private: Vec::new(),
        }
    }

    fn message(&mut self, row: &Value, prompt: Option<&str>) {
        if let Some(text) = prompt {
            let turn = ImportedTurn {
                message: text.into(),
                reference: row["promptId"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| format!("{:x}", Sha256::digest(s.as_bytes()))),
                ..ImportedTurn::default()
            };
            self.turns.push(PendingTurn {
                turn,
                blocks: Vec::new(),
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
        if row["type"] != "assistant" || self.turns.is_empty() {
            return;
        }
        if let Some(model) = message["model"]
            .as_str()
            .filter(|s| !s.is_empty() && *s != "<synthetic>")
        {
            self.model = Some(model.into());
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
        if !text.is_empty()
            && let Some(pending) = self.turns.last_mut()
        {
            pending.blocks.push(text.to_owned());
        }
    }

    fn ids(&self) -> impl Iterator<Item = &str> + Clone {
        self.calls
            .keys()
            .chain(self.agents.by_agent.keys())
            .chain(self.workflows.by_agent.keys())
            .chain(&self.private)
            .map(String::as_str)
    }

    fn finish(self, title: Option<String>, mut helpers: HashMap<String, Self>) -> Result<SessionHistory, ()> {
        let ids = std::iter::once(self.session)
            .chain(self.ids())
            .chain(helpers.values().flat_map(Self::ids));
        let redactor = HistoryRedactor::new(ids)?;
        let mut history = SessionHistory {
            title,
            model: self.model,
            ..SessionHistory::default()
        };
        for pending in self.turns {
            let mut turn = pending.finish(&redactor);
            for helper in &mut turn.subagents {
                if let Some(mut child) = helpers.remove(&helper.harness_session_id)
                    && let Some(pending) = child.turns.pop()
                {
                    let nested = pending.finish(&redactor);
                    if !nested.answer.is_empty() {
                        helper.answer = nested.answer;
                    }
                    helper.acts = nested.acts;
                }
            }
            history.turns.push(turn);
        }
        Ok(history)
    }

    fn tool(&mut self, block: &Value) {
        let (Some(id), Some(name)) = (block["id"].as_str(), block["name"].as_str()) else {
            return;
        };
        if id.is_empty() || self.calls.contains_key(id) {
            return;
        }
        if matches!(name, "" | "AskUserQuestion" | "EnterPlanMode" | "ExitPlanMode") {
            self.calls.insert(id.into(), Call::Hidden);
            return;
        }
        let index = self.turns.len() - 1;
        let at = Some(self.turns[index].blocks.len() as u64);
        let turn = &mut self.turns[index].turn;
        let input = &block["input"];
        if name == "Workflow" {
            self.calls.insert(
                id.into(),
                Call::Workflow(index, turn.subagents.len(), super::workflow::resume_from(input)),
            );
            turn.subagents.push(ImportedSubagent {
                harness_session_id: id.into(),
                title: "Workflow".into(),
                state: "interrupted".into(),
                at,
                after_acts: Some(turn.acts.len()),
                ..Default::default()
            });
        } else if matches!(name, "Agent" | "Task") {
            self.calls.insert(id.into(), Call::Helper(index, turn.subagents.len()));
            let title = usable_task_title(input["description"].as_str())
                .or_else(|| usable_task_title(input["subagent_type"].as_str()))
                .unwrap_or_else(|| "Subagent".into());
            turn.subagents.push(ImportedSubagent {
                harness_session_id: id.into(),
                title: strip_share_fences(&title),
                state: "stopped".into(),
                prompt: input["prompt"].as_str().map(strip_share_fences),
                at,
                after_acts: Some(turn.acts.len()),
                ..ImportedSubagent::default()
            });
        } else {
            let from_lever = crowbar_mcp_tool_name(name).is_some();
            self.calls
                .insert(id.into(), Call::Act(index, turn.acts.len(), from_lever));
            let formatted = format_tool_call(name, input, self.home, None);
            turn.acts.push(ImportedAct {
                harness_call_id: id.into(),
                kind: formatted.kind.into(),
                title: strip_share_fences(&formatted.title),
                state: "failed".into(),
                detail: formatted.detail.as_deref().map(strip_share_fences),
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
        match self.calls.get(id) {
            Some(&Call::Act(t, i, from_lever)) => {
                let act = &mut self.turns[t].turn.acts[i];
                act.state = state.into();
                if let Some(output) = format_tool_result_detail(&act.title, from_lever, block.get("content"), failed) {
                    act.detail = Some(output);
                }
            }
            Some(&Call::Workflow(t, i, ref resume)) => {
                let group = &mut self.turns[t].turn.subagents[i];
                if failed {
                    group.state = "failed".into();
                } else if let Some(run) = super::workflow::folder(result) {
                    if let Some(title) = usable_task_title(result["workflowName"].as_str()) {
                        group.title = strip_share_fences(&title);
                    }
                    if resume.as_deref() == Some(run) {
                        self.workflows.resume(id, run);
                    } else {
                        self.workflows.link(id, run);
                    }
                    if let Some(task) = result["taskId"].as_str().filter(|s| !s.is_empty()) {
                        self.private.push(task.into());
                    }
                }
            }
            Some(&Call::Helper(t, i)) => {
                let helper = &mut self.turns[t].turn.subagents[i];
                helper.state = state.into();
                let agent = result["agentId"].as_str().filter(|s| valid_agent(s));
                if let Some(agent) = agent {
                    self.agents.link(id, agent);
                }
                let detail = format_tool_result_detail("", false, result.get("content"), failed)
                    .or_else(|| format_tool_result_detail("", false, block.get("content"), failed))
                    .map(|text| {
                        let visible = text
                            .lines()
                            .take_while(|line| !line.trim_start().starts_with("agentId:"))
                            .collect::<Vec<_>>()
                            .join("\n");
                        visible.trim().to_owned()
                    })
                    .filter(|text| !text.is_empty());
                if failed {
                    helper.error = detail;
                } else {
                    helper.answer = detail.unwrap_or_default();
                }
            }
            Some(Call::Hidden) | None => {}
        }
    }

    fn load_helpers(&mut self, root: &Path, dir: &Path) -> HashMap<String, Self> {
        let mut children = HashMap::new();
        if !self.turns.iter().any(|t| !t.turn.subagents.is_empty()) {
            return children;
        }
        let mut remaining = MAX_TRANSCRIPT;
        let sidecars = read_sidecars(root, dir, &mut remaining, &self.calls, &mut self.agents);
        let used = self.session.len() + self.ids().map(str::len).sum::<usize>();
        let mut id_budget = HistoryRedactor::MAX_ID_BYTES.saturating_sub(used);
        workflows::load(self, root, dir, &mut remaining, &mut id_budget, &mut children);
        if sidecars.is_err() {
            return children;
        }
        let helpers = self
            .turns
            .iter()
            .flat_map(|t| &t.turn.subagents)
            .filter(|h| h.parent.is_none());
        for helper in helpers.take(MAX_HELPER_FILES) {
            let call = &helper.harness_session_id;
            let Some(agent) = self.agents.agent(call) else {
                continue;
            };
            if remaining == 0 {
                break;
            }
            let path = dir.join(format!("agent-{agent}.jsonl"));
            let Ok(file) = Transcript::open(root, &path, remaining) else {
                continue;
            };
            remaining -= file.metadata.len();
            let mut child = Replay::new(self.home, self.session);
            child.turns.push(PendingTurn::default());
            let valid = file.rows(|row| {
                if matches!(row["type"].as_str(), Some("user" | "assistant")) {
                    if row["sessionId"] != self.session
                        || (!row["agentId"].is_null() && row["agentId"] != agent)
                        || (row["agentId"] != agent && row["isSidechain"] != true)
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
                && let Some(left) = id_budget.checked_sub(child.ids().map(str::len).sum::<usize>())
            {
                id_budget = left;
                children.insert(call.clone(), child);
            }
        }
        children
    }
}

impl PendingTurn {
    fn finish(self, redactor: &HistoryRedactor) -> ImportedTurn {
        let mut turn = self.turn;
        turn.message = redactor.clean(&turn.message);
        let mut offsets = vec![0];
        for text in visible_share_blocks(self.blocks) {
            if !text.is_empty() {
                if !turn.answer.is_empty() && !turn.answer.ends_with('\n') && !text.starts_with('\n') {
                    turn.answer.push('\n');
                }
                turn.answer.push_str(&redactor.clean(&text));
            }
            offsets.push(turn.answer.len() as u64);
        }
        for act in &mut turn.acts {
            act.at = act.at.map(|at| offsets[at as usize]);
            act.title = redactor.clean(&act.title);
            act.detail = act.detail.as_deref().map(|text| redactor.clean(text));
        }
        for helper in &mut turn.subagents {
            helper.at = helper.at.map(|at| offsets[at as usize]);
            helper.title = redactor.clean(&helper.title);
            helper.prompt = helper.prompt.as_deref().map(|text| redactor.clean(text));
            helper.answer = redactor.clean(&helper.answer);
            helper.error = helper.error.as_deref().map(|text| redactor.clean(text));
        }
        turn
    }
}

fn valid_agent(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 200
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

#[derive(Default)]
struct HelperLinks {
    by_call: HashMap<String, Option<String>>,
    by_agent: HashMap<String, Option<String>>,
}

impl HelperLinks {
    fn link(&mut self, call: &str, agent: &str) {
        fn claim(links: &mut HashMap<String, Option<String>>, key: &str, value: &str) {
            let link = links.entry(key.into()).or_insert_with(|| Some(value.into()));
            if link.as_deref() != Some(value) {
                *link = None;
            }
        }
        claim(&mut self.by_call, call, agent);
        claim(&mut self.by_agent, agent, call);
    }

    fn resume(&mut self, call: &str, run: &str) {
        if let Some(Some(previous)) = self.by_agent.get(run)
            && self.agent(previous) == Some(run)
            && !self.by_call.contains_key(call)
        {
            self.by_agent.insert(run.into(), Some(call.into()));
        }
        self.link(call, run);
    }

    fn agent(&self, call: &str) -> Option<&str> {
        let agent = self.by_call.get(call)?.as_deref()?;
        (self.by_agent.get(agent)?.as_deref() == Some(call)).then_some(agent)
    }
}

fn read_sidecars(
    root: &Path,
    dir: &Path,
    remaining: &mut u64,
    calls: &HashMap<String, Call>,
    links: &mut HelperLinks,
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
            links.link(call, &agent);
        }
    }
    Ok(())
}
