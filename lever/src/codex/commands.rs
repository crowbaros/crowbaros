use super::{Event, TurnOutcome};
use serde_json::{Value, json};

struct Command {
    session: String,
    turn: String,
    process: String,
    child: bool,
    background: bool,
    stopping: bool,
}

impl Command {
    fn terminate(&self) -> Value {
        json!({"threadId":self.session,"processId":self.process})
    }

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

pub(super) fn call_id(session: &str, turn: &str, item: &str) -> String {
    json!([session, turn, item]).to_string()
}

#[derive(Default)]
pub(super) struct Commands {
    live: std::collections::HashMap<String, Command>,
}

impl Commands {
    pub(super) fn tracks(&self, call: &str) -> bool {
        self.live.contains_key(call)
    }

    pub(super) fn observe(&mut self, sid: &str, turn: &str, child: bool, item: &Value, done: bool) -> String {
        let call = call_id(sid, turn, item["id"].as_str().unwrap_or_default());
        if done {
            self.live.remove(&call);
        } else if item["source"] != "unifiedExecInteraction"
            && let Some(process) = item["processId"].as_str().filter(|s| !s.is_empty())
        {
            self.live.entry(call.clone()).or_insert_with(|| Command {
                session: sid.to_owned(),
                turn: turn.to_owned(),
                process: process.to_owned(),
                child,
                background: false,
                stopping: false,
            });
        }
        call
    }

    pub(super) fn turn_ended(
        &mut self,
        thread: &str,
        sid: &str,
        turn: &str,
        outcome: &TurnOutcome,
        events: &mut Vec<Event>,
    ) -> Vec<Value> {
        let mut terminate = Vec::new();
        self.live.retain(|call, command| {
            if command.background || command.session != sid || command.turn != turn {
                return true;
            }
            let (state, detail) = match outcome {
                TurnOutcome::Done => {
                    command.background = true;
                    events.push(command.update(thread, call, "background", None));
                    return true;
                }
                TurnOutcome::Stopped => ("stopped", "Stopped."),
                TurnOutcome::Failed(_) => ("failed", "The turn failed before Codex reported the command’s result."),
            };
            events.push(command.update(thread, call, state, Some(detail.into())));
            terminate.push(command.terminate());
            false
        });
        terminate
    }

    pub(super) fn finish(&mut self, thread: &str, sid: &str, turn: &str, item: &Value) -> Option<Event> {
        if item["type"] != "commandExecution" {
            return None;
        }
        let id = item["id"].as_str()?;
        let call = call_id(sid, turn, id);
        let command = self.live.get(&call).filter(|command| command.background)?;
        if item["processId"].as_str() != Some(&command.process) {
            return None;
        }
        let code = item["exitCode"].as_i64();
        let success = item["status"] == "completed" && code.is_none_or(|code| code == 0);
        let stopped = command.stopping || matches!(item["status"].as_str(), Some("cancelled" | "interrupted"));
        let state = if stopped {
            "stopped"
        } else if success {
            "done"
        } else {
            "failed"
        };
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
        let event = command.update(thread, &call, state, Some(detail));
        self.live.remove(&call);
        Some(event)
    }

    pub(super) fn stop(&mut self, call: &str) -> Option<Value> {
        let command = self.live.get_mut(call)?;
        if !command.background || std::mem::replace(&mut command.stopping, true) {
            return None;
        }
        Some(command.terminate())
    }
}
