use super::{Event, Protocol};
use serde_json::{Value, json};

pub(super) struct Command {
    session: String,
    turn: String,
    process: String,
    child: bool,
    background: bool,
    stopping: bool,
}

impl Command {
    fn update(&self, thread: &str, call: &str, state: &str, detail: Option<String>) -> Event {
        if self.child {
            Event::SubagentAct {
                thread_id: thread.into(),
                harness_subagent_id: self.session.clone(),
                subagent_title: None,
                harness_call_id: call.into(),
                kind: None,
                title: None,
                state: Some(state.into()),
                detail,
            }
        } else {
            Event::Act {
                thread_id: thread.into(),
                harness_call_id: call.into(),
                is_new: false,
                kind: None,
                title: None,
                state: Some(state.into()),
                detail,
            }
        }
    }
}

fn call_id(session: &str, turn: &str, item: &str) -> String {
    json!([session, turn, item]).to_string()
}

impl Protocol {
    pub(super) fn command_id(&self, sid: &str, item: &str) -> String {
        self.command_turn(sid)
            .map_or_else(|| item.into(), |turn| call_id(sid, turn, item))
    }

    fn command_turn(&self, sid: &str) -> Option<&str> {
        if self.session.as_deref() == Some(sid) {
            self.turn_id.as_deref()
        } else {
            self.child_turns.get(sid).map(|helper| helper.id.as_str())
        }
    }

    pub(super) fn note_command(&mut self, sid: &str, child: bool, item: &Value, done: bool) -> String {
        let id = item["id"].as_str().unwrap_or_default();
        let call = self.command_id(sid, id);
        if done {
            self.commands.remove(&call);
        } else if item["source"] != "unifiedExecInteraction"
            && let Some(process) = item["processId"].as_str().filter(|s| !s.is_empty())
            && let Some(turn) = self.command_turn(sid).map(str::to_owned)
        {
            self.commands.entry(call.clone()).or_insert_with(|| Command {
                session: sid.to_owned(),
                turn,
                process: process.to_owned(),
                child,
                background: false,
                stopping: false,
            });
        }
        call
    }

    pub(super) fn leave_commands_running(&mut self, sid: &str, turn: &str) {
        for (call, command) in &mut self.commands {
            if !command.background && command.session == sid && command.turn == turn {
                command.background = true;
                self.events.push(command.update(&self.thread, call, "background", None));
            }
        }
    }

    pub(super) fn command_finished(&mut self, sid: &str, turn: &str, item: &Value) -> bool {
        if item["type"] != "commandExecution" {
            return false;
        }
        let Some(id) = item["id"].as_str() else { return false };
        let call = call_id(sid, turn, id);
        let Some(command) = self.commands.get(&call).filter(|command| command.background) else {
            return false;
        };
        if item["processId"].as_str() != Some(&command.process) {
            return false;
        }
        let code = item["exitCode"].as_i64();
        let success = item["status"] == "completed" && code.is_none_or(|code| code == 0);
        let stopped = command.stopping || matches!(item["status"].as_str(), Some("cancelled" | "interrupted"));
        let state = if success && !stopped { "done" } else { "failed" };
        let mut detail = if stopped {
            "Stopped.".to_owned()
        } else if let Some(code) = code {
            format!("Ended with exit code {code}.")
        } else if success {
            "Finished.".to_owned()
        } else {
            "The command failed.".to_owned()
        };
        if let Some(output) = item["aggregatedOutput"].as_str().filter(|s| !s.is_empty()) {
            detail.push('\n');
            detail.extend(output.chars().take(16384));
        }
        self.events
            .push(command.update(&self.thread, &call, state, Some(detail)));
        self.commands.remove(&call);
        true
    }

    pub(super) fn stop_command(&mut self, call: &str) -> Option<Value> {
        let command = self.commands.get_mut(call)?;
        if !command.background || std::mem::replace(&mut command.stopping, true) {
            return None;
        }
        Some(json!({"threadId":command.session,"processId":command.process}))
    }
}
