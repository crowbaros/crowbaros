use super::{ParentCalls, Prompt, main_only};
use crate::claude::format::from_claude_mode;
use crate::harness::BackgroundRequest;
use serde_json::Value;
use std::collections::HashMap;

enum Work {
    Command,
    Agent,
}

struct Task {
    work: Work,
    call: String,
    run: String,
    background: bool,
}

struct Notification {
    header: String,
    run: String,
}

#[derive(PartialEq, Eq)]
enum Phase {
    Sent,
    Working,
    Finishing,
    Waiting,
}

pub(super) struct Reports {
    request: BackgroundRequest,
    command: String,
    phase: Phase,
    launches: HashMap<String, Work>,
    tasks: HashMap<String, Task>,
    notifications: HashMap<String, Notification>,
    reporting: Option<String>,
}

pub(super) fn main_event(value: &Value) -> bool {
    main_only(value)
        && value["parent_tool_use_id"].is_null()
        && value.get("origin").is_none()
        && value.get("wakeup_source").is_none()
}

fn identifier(field: &Value) -> Option<&str> {
    field
        .as_str()
        .filter(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')))
}

impl Reports {
    pub(super) fn mode_matches(&self, mode: &Value) -> bool {
        mode.as_str().and_then(from_claude_mode) == Some(self.request.mode.as_str())
    }

    pub(super) fn launch(&mut self, id: &str, block: &Value) {
        if self.phase != Phase::Working {
            return;
        }
        let work = match block["name"].as_str() {
            Some("Bash") => Work::Command,
            Some("Agent") => Work::Agent,
            _ => return,
        };
        self.launches.insert(id.into(), work);
    }

    pub(super) fn finish_call(&mut self, id: &str) {
        self.launches.remove(id);
    }

    fn started(&mut self, value: &Value) {
        let Some(call) = identifier(&value["tool_use_id"]) else {
            return;
        };
        let Some(work) = self.launches.remove(call) else { return };
        let (Some(task), Some(run), Some(background)) = (
            identifier(&value["task_id"]),
            identifier(&value["run_id"]),
            value["is_backgrounded"].as_bool(),
        ) else {
            return;
        };
        if self.tasks.remove(task).is_some() {
            return;
        }
        if self.phase != Phase::Working
            || !super::unowned(value)
            || !value["parent_tool_use_id"].is_null()
            || value.get("origin").is_some()
            || value.get("wakeup_source").is_some()
            || match work {
                Work::Command => {
                    value["task_type"] != "local_bash"
                        || value.get("subagent_type").is_some()
                        || value.get("spawn_depth").is_some()
                }
                Work::Agent => value["task_type"] != "local_agent" || value["spawn_depth"] != 1,
            }
        {
            return;
        }
        self.tasks.insert(
            task.into(),
            Task {
                work,
                call: call.into(),
                run: run.into(),
                background,
            },
        );
    }

    fn at_stop(&mut self, input: &Value) {
        if self.phase != Phase::Working || !self.mode_matches(&input["permission_mode"]) {
            return;
        }
        self.phase = Phase::Finishing;
        self.launches.clear();
        self.tasks.retain(|id, task| {
            if !task.background {
                return false;
            }
            let kind = match task.work {
                Work::Command => "shell",
                Work::Agent => "subagent",
            };
            input["background_tasks"].as_array().is_some_and(|tasks| {
                tasks
                    .iter()
                    .any(|entry| entry["id"] == *id && entry["status"] == "running" && entry["type"] == kind)
            })
        });
    }

    fn notified(&mut self, value: &Value) {
        let Some(id) = identifier(&value["task_id"]) else {
            return;
        };
        self.notifications.remove(id);
        let Some(task) = self.tasks.remove(id) else { return };
        let (Some(status), Some(file)) = (value["status"].as_str(), value["output_file"].as_str()) else {
            return;
        };
        if self.phase != Phase::Waiting
            || !main_event(value)
            || value["run_id"] != task.run
            || value["tool_use_id"] != task.call
            || !matches!(status, "completed" | "failed")
            || file.is_empty()
            || file.contains(['\n', '\r', '<', '>'])
        {
            return;
        }
        let header = format!(
            "<task-notification>\n<task-id>{id}</task-id>\n<tool-use-id>{}</tool-use-id>\n<output-file>{file}</output-file>\n<status>{status}</status>\n<summary>",
            task.call
        );
        self.notifications
            .insert(id.into(), Notification { header, run: task.run });
    }

    pub(super) fn submitted(&mut self, input: &Value) -> bool {
        let Some(prompt) = input["prompt"].as_str() else {
            return false;
        };
        let Some((id, _)) = prompt
            .strip_prefix("<task-notification>\n<task-id>")
            .and_then(|s| s.split_once("</task-id>\n"))
        else {
            return false;
        };
        let Some(notification) = self.notifications.remove(id) else {
            return false;
        };
        if !self.mode_matches(&input["permission_mode"])
            || !main_event(input)
            || !prompt
                .strip_prefix(&notification.header)
                .and_then(|s| s.strip_suffix("\n</task-notification>"))
                .is_some_and(|body| {
                    body.contains("</summary>")
                        && !body.contains("<task-notification>")
                        && !body.contains("</task-notification>")
                })
        {
            return false;
        }
        self.reporting.get_or_insert(notification.run);
        true
    }
}

impl ParentCalls {
    pub(in crate::claude) fn begin_background_request(&mut self, request: BackgroundRequest) {
        if let Prompt::Sent(command) = &self.prompt
            && self.ready()
        {
            self.reports = Some(Reports {
                request,
                command: command.clone(),
                phase: Phase::Sent,
                launches: HashMap::new(),
                tasks: HashMap::new(),
                notifications: HashMap::new(),
                reporting: None,
            });
        }
    }

    pub(in crate::claude) fn revoke_background_request(&mut self, turn: Option<u64>) {
        if turn.is_some_and(|turn| self.reports.as_ref().is_none_or(|reports| reports.request.turn != turn)) {
            return;
        }
        self.reports = None;
        if matches!(self.prompt, Prompt::Submitted(_) | Prompt::Reporting(_)) {
            self.end_prompt();
        }
    }

    pub(in crate::claude) fn reporting_request(&self) -> Option<&BackgroundRequest> {
        matches!(self.prompt, Prompt::Reporting(_)).then_some(&self.reports.as_ref()?.request)
    }

    pub(in crate::claude) fn init(&mut self, value: &Value, prompted: bool) {
        let Some(reports) = &mut self.reports else { return };
        if main_event(value)
            && self.session.as_deref() == value["session_id"].as_str()
            && reports.mode_matches(&value["permissionMode"])
        {
            match &self.prompt {
                Prompt::Active(_)
                    if prompted
                        && reports.phase == Phase::Sent
                        && value["user_message_uuids"]
                            .as_array()
                            .is_some_and(|ids| matches!(ids.as_slice(), [id] if id == &reports.command)) =>
                {
                    reports.phase = Phase::Working;
                    return;
                }
                Prompt::Submitted(id)
                    if !prompted
                        && reports.phase == Phase::Waiting
                        && value.get("user_message_uuid").is_none()
                        && value.get("user_message_uuids").is_none() =>
                {
                    self.prompt = Prompt::Reporting(id.clone());
                    return;
                }
                _ => {}
            }
        }
        self.revoke_background_request(None);
    }

    pub(in crate::claude) fn report_reference(&self) -> Option<(u64, String)> {
        Some((self.reporting_request()?.turn, self.turn_digests.last()?.clone()))
    }

    pub(in crate::claude) fn stop_hook(&mut self, input: &Value) {
        if let Some(reports) = &mut self.reports
            && matches!(&self.prompt, Prompt::Active(id) if input["prompt_id"] == *id)
            && input["hook_event_name"] == "Stop"
            && main_event(input)
        {
            reports.at_stop(input);
        }
    }

    pub(in crate::claude) fn task_started(&mut self, value: &Value) {
        if let Some(reports) = &mut self.reports
            && self.session.as_deref() == value["session_id"].as_str()
        {
            reports.started(value);
        }
    }

    pub(in crate::claude) fn task_updated(&mut self, value: &Value) {
        let Some(reports) = &mut self.reports else { return };
        let Some(id) = identifier(&value["task_id"]) else {
            return;
        };
        let Some(task) = reports.tasks.get_mut(id) else { return };
        let patch = &value["patch"];
        if patch["status"] == "stopped" {
            reports.tasks.remove(id);
        } else if let Some(background) = patch.get("is_backgrounded") {
            task.background = background == true
                && self.session.as_deref() == value["session_id"].as_str()
                && main_event(value)
                && value["run_id"] == task.run
                && reports.phase == Phase::Working;
        }
    }

    pub(in crate::claude) fn task_notification(&mut self, value: &Value) {
        if let Some(reports) = &mut self.reports
            && self.session.as_deref() == value["session_id"].as_str()
        {
            reports.notified(value);
        }
    }

    pub(in crate::claude) fn stop_task(&mut self, id: &str) {
        if let Some(reports) = &mut self.reports {
            reports.tasks.remove(id);
            reports.notifications.remove(id);
        }
    }

    pub(in crate::claude) fn result(&mut self, value: &Value) {
        if let Some(reports) = &mut self.reports {
            let same = self.session.as_deref() == value["session_id"].as_str()
                && value["is_error"] == false
                && value["subtype"] == "success";
            if reports.tasks.is_empty() && reports.notifications.is_empty() {
                self.reports = None;
            } else if same
                && reports.phase == Phase::Finishing
                && main_event(value)
                && value["user_message_uuid"] == reports.command
                && value.get("user_message_uuids").is_none_or(|ids| {
                    ids.as_array()
                        .is_some_and(|ids| matches!(ids.as_slice(), [id] if id == &reports.command))
                })
            {
                reports.phase = Phase::Waiting;
            } else if !same
                || reports.phase != Phase::Waiting
                || !matches!(self.prompt, Prompt::Reporting(_))
                || !main_only(value)
                || !value["parent_tool_use_id"].is_null()
                || value["origin"]["kind"] != "task-notification"
                || value["origin"]["producer"] != "session-task"
                || !reports
                    .reporting
                    .take()
                    .is_some_and(|run| value["origin"]["runId"] == run)
            {
                self.reports = None;
            }
        }
        self.end_prompt();
        self.request_calls.clear();
    }
}
