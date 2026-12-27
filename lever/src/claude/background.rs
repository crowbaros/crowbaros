//! The commands and subagents a step waits on, and those Lever had Claude Code
//! move to the background so that the person's message is read sooner.

use crowbar_protocol::lever::ActState;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

pub(super) const RUNS_ON: &str =
    "Moved to the background so that the Agent could read your message. Its output shows here once it ends.";
const OUTPUT_BYTES: u64 = 16 * 1024;

#[derive(Default)]
pub(super) struct StepWork {
    waited_on: HashMap<String, Waiting>,
    moved: HashMap<String, Moved>,
    finished: HashSet<String>,
}

struct Waiting {
    task_id: String,
    command: bool,
    helper: bool,
}

struct Moved {
    reason: &'static str,
    task_id: String,
    stop_asked: bool,
}

pub(super) struct CommandUpdate {
    pub(super) call_id: String,
    pub(super) state: ActState,
    pub(super) detail: String,
}

impl StepWork {
    pub(super) fn finished(&self, value: &Value) -> bool {
        value["tool_use_id"]
            .as_str()
            .is_some_and(|id| self.finished.contains(id))
    }

    pub(super) fn started(&mut self, task: &Value) -> Option<CommandUpdate> {
        let call = task["tool_use_id"].as_str().filter(|s| !s.is_empty())?;
        let task_id = task["task_id"].as_str().filter(|s| !s.is_empty())?;
        let command = task["task_type"] == "local_bash";
        let helper = task["owned_by_subagent"] == true || !task["parent_task_id"].is_null();
        if command && task["is_backgrounded"] == true {
            return self.in_background(call, task_id);
        } else if task["is_backgrounded"] == false && (command || !helper) {
            self.waited_on.insert(
                call.to_owned(),
                Waiting {
                    task_id: task_id.to_owned(),
                    command,
                    helper,
                },
            );
        }
        None
    }

    pub(super) fn updated(&mut self, task: &Value) -> Option<CommandUpdate> {
        if task["patch"]["is_backgrounded"] != true {
            return None;
        }
        let id = task["task_id"].as_str()?;
        let call = self
            .waited_on
            .iter()
            .find_map(|(call, work)| (work.command && work.task_id == id).then(|| call.clone()))?;
        self.in_background(&call, id)
    }

    fn in_background(&mut self, call: &str, task: &str) -> Option<CommandUpdate> {
        self.waited_on.remove(call);
        let std::collections::hash_map::Entry::Vacant(slot) = self.moved.entry(call.to_owned()) else {
            return None;
        };
        let reason = "Running in the background. Its output shows here once it ends.";
        slot.insert(Moved {
            reason,
            task_id: task.to_owned(),
            stop_asked: false,
        });
        Some(CommandUpdate {
            call_id: call.to_owned(),
            state: ActState::Background,
            detail: reason.into(),
        })
    }

    pub(super) fn answered(&mut self, call_id: &str) {
        self.waited_on.remove(call_id);
    }

    pub(super) fn step_ended(&mut self) {
        self.waited_on.retain(|_, work| work.helper);
    }

    pub(super) fn take_waited_on(&mut self) -> Vec<(String, String)> {
        self.waited_on
            .extract_if(|_, work| !work.helper)
            .map(|(call, work)| (call, work.task_id))
            .collect()
    }

    pub(super) fn moved(&mut self, call_id: String, task_id: String) {
        self.moved
            .entry(call_id)
            .and_modify(|moved| moved.reason = RUNS_ON)
            .or_insert(Moved {
                task_id,
                stop_asked: false,
                reason: RUNS_ON,
            });
    }

    pub(super) fn reason(&self, call_id: &str) -> Option<&'static str> {
        self.moved.get(call_id).map(|task| task.reason)
    }

    pub(super) fn take_to_stop(&mut self, only: Option<&str>) -> Vec<String> {
        self.moved
            .iter_mut()
            .filter(|(call_id, _)| only.is_none_or(|only| only == call_id.as_str()))
            .filter_map(|(_, moved)| (!std::mem::replace(&mut moved.stop_asked, true)).then(|| moved.task_id.clone()))
            .collect()
    }

    pub(super) fn ended(&mut self, notification: &Value) -> Option<CommandUpdate> {
        let task_id = notification["task_id"].as_str()?;
        let call_id = self
            .moved
            .iter()
            .find_map(|(call_id, moved)| (moved.task_id == task_id).then(|| call_id.clone()))?;
        if notification["tool_use_id"].as_str().is_some_and(|id| id != call_id) {
            return None;
        }
        self.moved.remove(&call_id);
        self.finished.insert(call_id.clone());
        let output = notification["output_file"]
            .as_str()
            .filter(|path| !path.is_empty())
            .and_then(|path| end_of_output(Path::new(path)));
        let status = notification["status"].as_str().unwrap_or("completed");
        let (state, why) = match status {
            "completed" => (ActState::Done, None),
            "stopped" => (ActState::Stopped, Some("Stopped.")),
            _ => (
                ActState::Failed,
                Some(notification["summary"].as_str().unwrap_or("The command failed.").trim()),
            ),
        };
        let detail = [output.as_deref(), why]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n");
        Some(CommandUpdate {
            call_id,
            state,
            detail: if detail.is_empty() {
                "It ended with no output.".to_owned()
            } else {
                detail
            },
        })
    }
}

fn end_of_output(path: &Path) -> Option<String> {
    let (mut file, meta) = crowbar_fs::open_regular_nonblock(path, None).ok()?;
    let from = meta.len().saturating_sub(OUTPUT_BYTES);
    file.seek(SeekFrom::Start(from)).ok()?;
    let mut bytes = Vec::new();
    file.take(OUTPUT_BYTES).read_to_end(&mut bytes).ok()?;
    let read = String::from_utf8_lossy(&bytes);
    let text = if from == 0 {
        read.trim().to_owned()
    } else {
        let whole_lines = read.split_once('\n').map_or(&*read, |(_, rest)| rest);
        format!("…\n{}", whole_lines.trim())
    };
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::json;

    fn started(call_id: &str, task_id: &str) -> Value {
        json!({"tool_use_id": call_id, "task_id": task_id, "is_backgrounded": false})
    }

    fn scratch() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("lever-output-{}", crate::sys::random_hex(6)))
    }

    #[test]
    fn only_what_the_main_session_waits_on_can_be_moved() {
        for (field, value) in [
            ("is_backgrounded", json!(true)),
            ("is_backgrounded", Value::Null),
            ("owned_by_subagent", json!(true)),
            ("parent_task_id", json!("agent")),
            ("tool_use_id", json!("")),
            ("task_id", json!("")),
        ] {
            let mut work = StepWork::default();
            let mut task = started("call", "task");
            task[field] = value;
            work.started(&task);
            assert_eq!(work.take_waited_on(), [], "{task}");
        }
        let mut work = StepWork::default();
        work.started(&started("over", "gone"));
        work.started(&started("call", "task"));
        work.answered("over");
        assert_eq!(work.take_waited_on(), [("call".into(), "task".into())]);
        assert_eq!(work.take_waited_on(), [], "it is asked for once");
    }

    #[test]
    fn a_moved_command_ends_once_with_its_output_and_why_it_ended() {
        let file = scratch();
        std::fs::write(&file, "one\ntwo\n").unwrap();
        for (status, output, state, detail) in [
            ("completed", file.to_str(), ActState::Done, "one\ntwo"),
            ("completed", None, ActState::Done, "It ended with no output."),
            (
                "completed",
                Some("/nonexistent/output"),
                ActState::Done,
                "It ended with no output.",
            ),
            (
                "failed",
                file.to_str(),
                ActState::Failed,
                "one\ntwo\nfailed with exit code 3",
            ),
            ("stopped", None, ActState::Stopped, "Stopped."),
        ] {
            let mut work = StepWork::default();
            work.moved("call".into(), "task".into());
            let mut told = json!({"task_id":"task","status":status,"summary":"failed with exit code 3"});
            told["output_file"] = json!(output);
            assert!(work.ended(&json!({"task_id":"other"})).is_none());
            let ended = work.ended(&told).unwrap();
            assert_eq!(
                (ended.call_id.as_str(), ended.state, ended.detail.as_str()),
                ("call", state, detail)
            );
            assert!(work.ended(&told).is_none());
            assert!(work.reason("call").is_none());
        }
        std::fs::remove_file(&file).unwrap();
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn long_output_keeps_its_end_in_whole_lines(lines in prop::collection::vec("[a-zé]{0,300}", 0..200)) {
            let file = scratch();
            let written = lines.join("\n");
            std::fs::write(&file, &written).unwrap();
            let read = end_of_output(&file).unwrap_or_default();
            std::fs::remove_file(&file).unwrap();
            prop_assert!(read.len() as u64 <= OUTPUT_BYTES + "…\n".len() as u64);
            match read.strip_prefix("…\n") {
                None => prop_assert_eq!(read, written.trim()),
                Some(end) => {
                    prop_assert!(written.trim_end().ends_with(end));
                    let before = &written.trim_end()[..written.trim_end().len() - end.len()];
                    prop_assert!(before.trim_end_matches(' ').ends_with('\n') || end.is_empty(), "a line was cut");
                }
            }
        }
    }
}
