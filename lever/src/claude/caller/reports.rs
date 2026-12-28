use super::{ParentCalls, Prompt, main_event, main_only};
use crate::claude::format::from_claude_mode;
use crate::harness::{BackgroundRequest, OwnTurnSource};
use serde_json::Value;
use std::collections::HashMap;
use std::time::Instant;

const MAX_PENDING_TASKS: usize = 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Origin {
    Turn(u64),
    Scheduled,
}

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

struct Launch {
    origin: Origin,
    work: Work,
    interrupted_in: Option<Origin>,
}

struct Task {
    origin: Origin,
    work: Work,
    call: String,
    run: String,
    background: bool,
}

impl Task {
    fn header(&self, id: &str, value: &Value) -> Option<String> {
        let (Some(status), Some(file)) = (value["status"].as_str(), value["output_file"].as_str()) else {
            return None;
        };
        if !self.background
            || !self.matches_run(value)
            || value.get("tool_use_id").is_none()
            || !matches!(status, "completed" | "failed")
            || file.is_empty()
            || file.contains(['\n', '\r', '<', '>'])
        {
            return None;
        }
        Some(format!(
            "<task-notification>\n<task-id>{id}</task-id>\n<tool-use-id>{}</tool-use-id>\n<output-file>{file}</output-file>\n<status>{status}</status>\n<summary>",
            self.call
        ))
    }

    fn matches_run(&self, value: &Value) -> bool {
        main_event(value)
            && value["run_id"] == self.run
            && value.get("task_type").is_none_or(|kind| kind == self.work.task_type())
            && value.get("tool_use_id").is_none_or(|call| call == &self.call)
    }
}

struct Notification {
    task: Task,
    header: String,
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
    pending: HashMap<String, String>,
    reporting: Option<String>,
}

#[derive(Default)]
pub(super) struct Origins {
    current: Option<Origin>,
    retiring: Option<Origin>,
    own_turn: Option<u64>,
    launches: HashMap<String, Launch>,
    tasks: HashMap<String, Task>,
    notifications: HashMap<String, Notification>,
    announced: Option<Instant>,
}

fn identifier(field: &Value) -> Option<&str> {
    field
        .as_str()
        .filter(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')))
}

impl Origins {
    pub(super) fn clear_interruption(&mut self) {
        self.retiring = None;
        self.own_turn = None;
    }

    pub(super) fn end_prompt(&mut self) {
        self.current = None;
        self.launches.retain(|_, launch| launch.interrupted_in.is_some());
        self.tasks.retain(|_, task| task.background);
    }

    pub(super) fn launch(&mut self, id: &str, block: &Value) {
        let Some(origin) = self.current.or(self.retiring) else {
            return;
        };
        if self.launches.len() >= MAX_PENDING_TASKS {
            return;
        }
        let work = match block["name"].as_str() {
            Some("Bash") => Work::Command,
            Some("Agent") => Work::Agent,
            _ => return,
        };
        self.launches.insert(
            id.into(),
            Launch {
                origin,
                work,
                interrupted_in: self.retiring.map(|source| self.own_turn.map_or(source, Origin::Turn)),
            },
        );
    }

    pub(super) fn finish_call(&mut self, id: &str) {
        self.launches.remove(id);
    }

    fn started(&mut self, task: &str, value: &Value) -> Option<(Origin, bool)> {
        if self.tasks.remove(task).is_some() || self.tasks.len() + self.notifications.len() >= MAX_PENDING_TASKS {
            return None;
        }
        let call = identifier(&value["tool_use_id"])?;
        if self.notifications.contains_key(call) {
            return None;
        }
        let Launch {
            origin,
            work,
            interrupted_in,
        } = self.launches.remove(call)?;
        let run = identifier(&value["run_id"])?;
        let background = value["is_backgrounded"].as_bool()?;
        if (interrupted_in.is_some() && !background)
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
            return None;
        }
        self.tasks.insert(
            task.into(),
            Task {
                origin,
                work,
                call: call.into(),
                run: run.into(),
                background,
            },
        );
        Some((interrupted_in.unwrap_or(origin), interrupted_in.is_some()))
    }

    fn notified(&mut self, id: &str, value: &Value) -> bool {
        let Some(task) = self.tasks.remove(id) else {
            return false;
        };
        let Some(header) = task.header(id, value) else {
            return false;
        };
        self.notifications
            .insert(task.call.clone(), Notification { task, header });
        self.announced = Some(Instant::now());
        true
    }

    fn submitted<'a>(&mut self, input: &'a Value) -> Option<(&'a str, Notification)> {
        let prompt = input["prompt"].as_str()?;
        let (id, rest) = prompt
            .strip_prefix("<task-notification>\n<task-id>")?
            .split_once("</task-id>\n<tool-use-id>")?;
        let (call, _) = rest.split_once("</tool-use-id>\n")?;
        let notification = self.notifications.remove(call)?;
        if !main_event(input)
            || !prompt
                .strip_prefix(&notification.header)
                .and_then(|s| s.strip_suffix("\n</task-notification>"))
                .is_some_and(|body| {
                    body.contains("</summary>")
                        && !body.contains("<task-notification>")
                        && !body.contains("</task-notification>")
                })
        {
            return None;
        }
        Some((id, notification))
    }
}

fn one_command(ids: &Value, command: &str) -> bool {
    ids.as_array()
        .is_some_and(|ids| matches!(ids.as_slice(), [id] if id == command))
}

impl Reports {
    pub(super) fn mode_matches(&self, mode: &Value) -> bool {
        mode.as_str().and_then(from_claude_mode) == Some(self.request.mode.as_str())
    }

    fn at_stop(&mut self, input: &Value, origins: &Origins) {
        if self.phase != Phase::Working || !self.mode_matches(&input["permission_mode"]) {
            return;
        }
        self.phase = Phase::Finishing;
        self.pending.retain(|id, call| {
            let Some(task) = origins.tasks.get(id) else {
                return false;
            };
            if *call != task.call || !task.background || task.origin != Origin::Turn(self.request.turn) {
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

    fn can_wait_for_more(&mut self, value: &Value, prompt: &Prompt) -> bool {
        if self.pending.is_empty() || value["is_error"] != false || value["subtype"] != "success" {
            return false;
        }
        match self.phase {
            Phase::Finishing
                if matches!(prompt, Prompt::Active(_))
                    && main_event(value)
                    && value["user_message_uuid"] == self.command
                    && value
                        .get("user_message_uuids")
                        .is_none_or(|ids| one_command(ids, &self.command)) =>
            {
                self.phase = Phase::Waiting;
                true
            }
            Phase::Waiting if matches!(prompt, Prompt::Reporting(..)) => {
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
                pending: HashMap::new(),
                reporting: None,
            });
        }
    }

    pub(in crate::claude) fn revoke_background_request(&mut self, turn: Option<u64>) {
        if turn.is_some_and(|turn| self.reports.as_ref().is_none_or(|reports| reports.request.turn != turn)) {
            return;
        }
        self.reports = None;
        if matches!(self.prompt, Prompt::Submitted(..) | Prompt::Reporting(..)) {
            self.calls.clear();
        }
    }

    pub(super) fn submit_report(&mut self, input: &Value) -> Option<Origin> {
        let (id, notification) = self.origins.submitted(input)?;
        if let Some(reports) = &mut self.reports
            && notification.task.origin == Origin::Turn(reports.request.turn)
            && reports.phase == Phase::Waiting
            && reports.mode_matches(&input["permission_mode"])
            && reports.pending.remove(id).as_ref() == Some(&notification.task.call)
        {
            reports.reporting.get_or_insert(notification.task.run);
        } else {
            self.revoke_background_request(None);
        }
        Some(notification.task.origin)
    }

    pub(in crate::claude) fn reporting_request(&self) -> Option<&BackgroundRequest> {
        let Prompt::Reporting(_, Origin::Turn(turn)) = self.prompt else {
            return None;
        };
        let reports = self.reports.as_ref()?;
        (reports.request.turn == turn && reports.reporting.is_some()).then_some(&reports.request)
    }

    pub(in crate::claude) fn init(&mut self, value: &Value, prompt: Option<(u64, &str)>) {
        self.origins.clear_interruption();
        self.origins.announced = None;
        if main_event(value) && self.session.as_deref() == value["session_id"].as_str() {
            match (&self.prompt, prompt) {
                (Prompt::Active(_), Some((turn, command)))
                    if one_command(&value["user_message_uuids"], command)
                        && value.get("user_message_uuid").is_none_or(|id| id == command) =>
                {
                    self.origins.current = Some(Origin::Turn(turn));
                    if let Some(reports) = &mut self.reports
                        && reports.request.turn == turn
                        && reports.command == command
                        && reports.phase == Phase::Sent
                        && reports.mode_matches(&value["permissionMode"])
                    {
                        reports.phase = Phase::Working;
                    } else {
                        self.revoke_background_request(None);
                    }
                    return;
                }
                (Prompt::Submitted(id, origin), None)
                    if value.get("user_message_uuid").is_none() && value.get("user_message_uuids").is_none() =>
                {
                    self.origins.current = Some(*origin);
                    self.prompt = Prompt::Reporting(id.clone(), *origin);
                    if self
                        .reports
                        .as_ref()
                        .is_some_and(|reports| !reports.mode_matches(&value["permissionMode"]))
                    {
                        self.revoke_background_request(None);
                    }
                    return;
                }
                _ => {}
            }
        }
        self.revoke_background_request(None);
        if matches!(self.prompt, Prompt::Submitted(..) | Prompt::Reporting(..)) {
            self.end_prompt();
        }
    }

    pub(in crate::claude) fn scheduled(&mut self) {
        self.end();
        self.origins.clear_interruption();
        self.origins.current = Some(Origin::Scheduled);
    }

    pub(in crate::claude) fn submitted_report(&self) -> bool {
        matches!(self.prompt, Prompt::Submitted(..))
    }

    pub(in crate::claude) fn report_announced(&self) -> Option<Instant> {
        self.origins.announced
    }

    pub(in crate::claude) fn expects_report(&self) -> bool {
        self.submitted_report() || !self.origins.notifications.is_empty()
    }

    pub(in crate::claude) fn report_source(&self) -> Option<OwnTurnSource> {
        let Prompt::Reporting(_, origin) = self.prompt else {
            return None;
        };
        Some(match origin {
            Origin::Turn(turn) => OwnTurnSource::Report {
                turn,
                reference: self.turn_digests.last()?.clone(),
            },
            Origin::Scheduled => OwnTurnSource::Scheduled,
        })
    }

    pub(in crate::claude) fn stop_hook(&mut self, input: &Value) {
        if matches!(&self.prompt, Prompt::Active(id) if input["prompt_id"] == *id)
            && input["hook_event_name"] == "Stop"
            && main_event(input)
        {
            if let Some(reports) = &mut self.reports {
                reports.at_stop(input, &self.origins);
            }
            self.origins.end_prompt();
        }
    }

    pub(in crate::claude) fn own_turn_recorded(&mut self, turn: u64) {
        self.origins.own_turn = Some(turn);
    }

    pub(in crate::claude) fn interrupt(&mut self) {
        self.origins.retiring = self.origins.current.or(self.origins.retiring);
        for launch in self.origins.launches.values_mut() {
            launch
                .interrupted_in
                .get_or_insert(self.origins.own_turn.map_or(launch.origin, Origin::Turn));
        }
        self.end();
    }

    pub(in crate::claude) fn task_started(&mut self, value: &Value) -> Option<u64> {
        if self.session.as_deref() != value["session_id"].as_str() {
            return None;
        }
        let id = identifier(&value["task_id"])?;
        if self
            .origins
            .tasks
            .get(id)
            .is_some_and(|task| value["tool_use_id"] == task.call && task.matches_run(value))
        {
            return None;
        }
        self.stop_task(id);
        let (Origin::Turn(turn), interrupted) = self.origins.started(id, value)? else {
            return None;
        };
        if interrupted {
            return Some(turn);
        }
        if let Some(reports) = &mut self.reports
            && turn == reports.request.turn
            && reports.phase == Phase::Working
        {
            reports
                .pending
                .insert(id.into(), self.origins.tasks.get(id)?.call.clone());
        }
        None
    }

    pub(in crate::claude) fn task_updated(&mut self, value: &Value) {
        let Some(id) = identifier(&value["task_id"]) else {
            return;
        };
        let Some(task) = self.origins.tasks.get_mut(id) else {
            return;
        };
        let patch = &value["patch"];
        if patch["status"] == "stopped" {
            self.stop_task(id);
        } else if let Some(background) = patch.get("is_backgrounded") {
            if self.session.as_deref() == value["session_id"].as_str()
                && task.matches_run(value)
                && self.origins.current == Some(task.origin)
            {
                task.background = background == true;
            } else {
                self.stop_task(id);
            }
        }
    }

    pub(in crate::claude) fn task_notification(&mut self, value: &Value, command_ended: bool) {
        if self.session.as_deref() == value["session_id"].as_str()
            && let Some(id) = identifier(&value["task_id"])
        {
            if let Some(call) = value["tool_use_id"].as_str()
                && let Some(saved) = self.origins.notifications.get(call)
            {
                if saved.task.header(id, value).as_ref() != Some(&saved.header)
                    && let Some(reports) = &mut self.reports
                    && reports.pending.get(id).is_some_and(|key| key == call)
                {
                    reports.pending.remove(id);
                }
                return;
            }
            if command_ended {
                return;
            }
            let matched = self.origins.notified(id, value);
            if !matched
                || self
                    .reports
                    .as_ref()
                    .is_some_and(|reports| reports.phase != Phase::Waiting)
            {
                self.stop_task(id);
            }
        }
    }

    pub(in crate::claude) fn stop_task(&mut self, id: &str) {
        if let Some(reports) = &mut self.reports {
            reports.pending.remove(id);
        }
    }

    pub(in crate::claude) fn result(&mut self, value: &Value) {
        self.origins.clear_interruption();
        self.origins.announced = None;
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
