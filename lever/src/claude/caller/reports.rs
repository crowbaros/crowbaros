use super::{ParentCalls, Prompt, main_event, main_only};
use crate::claude::format::from_claude_mode;
use crate::harness::BackgroundRequest;
use serde_json::Value;
use std::collections::HashMap;

enum Work {
    Command,
    Agent,
}

impl Work {
    fn task_type(&self) -> &'static str {
        match self {
            Self::Command => "local_bash",
            Self::Agent => "local_agent",
        }
    }
}

struct Task {
    work: Work,
    call: String,
    run: String,
    background: bool,
}

impl Task {
    fn matches_run(&self, value: &Value) -> bool {
        main_event(value)
            && value["run_id"] == self.run
            && value.get("task_type").is_none_or(|kind| kind == self.work.task_type())
            && value.get("tool_use_id").is_none_or(|call| call == &self.call)
    }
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

fn identifier(field: &Value) -> Option<&str> {
    field
        .as_str()
        .filter(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')))
}

impl Reports {
    fn one_command(&self, ids: &Value) -> bool {
        ids.as_array()
            .is_some_and(|ids| matches!(ids.as_slice(), [id] if id == &self.command))
    }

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
        let Some(task) = identifier(&value["task_id"]) else {
            return;
        };
        if self.tasks.remove(task).is_some() {
            return;
        }
        let Some(call) = identifier(&value["tool_use_id"]) else {
            return;
        };
        let Some(work) = self.launches.remove(call) else { return };
        let (Some(run), Some(background)) = (identifier(&value["run_id"]), value["is_backgrounded"].as_bool()) else {
            return;
        };
        if self.phase != Phase::Working
            || !super::unowned(value)
            || !value["parent_tool_use_id"].is_null()
            || value.get("origin").is_some()
            || value.get("wakeup_source").is_some()
            || value["task_type"] != work.task_type()
            || match work {
                Work::Command => value.get("subagent_type").is_some() || value.get("spawn_depth").is_some(),
                Work::Agent => value["spawn_depth"] != 1,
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
            || !task.matches_run(value)
            || value.get("tool_use_id").is_none()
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

    fn can_wait_for_more(&mut self, value: &Value, prompt: &Prompt) -> bool {
        if self.tasks.is_empty() && self.notifications.is_empty()
            || value["is_error"] != false
            || value["subtype"] != "success"
        {
            return false;
        }
        match self.phase {
            Phase::Finishing
                if matches!(prompt, Prompt::Active(_))
                    && main_event(value)
                    && value["user_message_uuid"] == self.command
                    && value.get("user_message_uuids").is_none_or(|ids| self.one_command(ids)) =>
            {
                self.phase = Phase::Waiting;
                true
            }
            Phase::Waiting if matches!(prompt, Prompt::Reporting(_)) => {
                main_only(value)
                    && value["parent_tool_use_id"].is_null()
                    && value.get("wakeup_source").is_none()
                    && value["origin"]["kind"] == "task-notification"
                    && value["origin"]["producer"] == "session-task"
                    && self.reporting.take().is_some_and(|run| value["origin"]["runId"] == run)
            }
            _ => false,
        }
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
                        && reports.one_command(&value["user_message_uuids"])
                        && value.get("user_message_uuid").is_none_or(|id| id == &reports.command) =>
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
                && task.matches_run(value)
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
        if let Some(reports) = &mut self.reports
            && (self.session.as_deref() != value["session_id"].as_str()
                || !reports.can_wait_for_more(value, &self.prompt))
        {
            self.reports = None;
        }
        self.end_prompt();
        self.request_calls.clear();
    }
}
