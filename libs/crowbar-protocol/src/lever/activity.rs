use super::serde_helpers::is_false;
use super::{DecisionLink, ResourceBudget, ResourceLimit, ThreadState};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ActivityAction {
    Read,
    Preview { thread: String },
    Stop { thread: String, preview: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "view", rename_all = "kebab-case")]
pub enum ActivityReport {
    Machine {
        threads: Vec<ActivityThread>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        projects: Vec<ProjectResources>,
    },
    Preview {
        preview: String,
        targets: Vec<StopTarget>,
    },
    Stopped {
        thread: String,
    },
    Unavailable {
        reason: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum OutgoingDelivery {
    Queued { thread: String, message: String },
    Starting { thread: String, turn: u64 },
}

impl OutgoingDelivery {
    fn effect(&self) -> String {
        match self {
            Self::Queued { thread, message } => format!("Withdraw queued message {message} from {thread}"),
            Self::Starting { thread, turn } => format!("Stop turn {turn} in {thread} before the message is sent"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityScript {
    pub run: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub pending: bool,
}

impl ActivityScript {
    pub fn description(&self) -> String {
        if self.pending {
            format!("{} (pending {})", self.name, self.run)
        } else {
            format!("{} ({})", self.name, self.run)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedAssignment {
    pub task: String,
    pub machine: super::FleetMachine,
    pub contacted: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub stopping: bool,
}

impl PairedAssignment {
    pub fn description(&self) -> String {
        let status = if self.stopping {
            "Stop requested"
        } else if self.contacted {
            "Paired assignment"
        } else {
            "Unsent assignment"
        };
        format!("{status} {} · {} · {}", self.task, self.machine.name, self.machine.id.0)
    }

    fn effect(&self) -> String {
        let destination = format!("{} · {}", self.machine.name, self.machine.id.0);
        if self.contacted {
            format!(
                "Request Stop for {} on {destination}. Work may continue until that machine confirms.",
                self.task
            )
        } else {
            format!("Cancel unsent assignment {} for {destination}", self.task)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum PendingWork {
    Message,
    Side,
    Assignment,
    Recovery,
    Compaction { turn: u64 },
}

impl PendingWork {
    pub fn description(self) -> String {
        match self {
            Self::Message => "Checking folders for a message".into(),
            Self::Side => "Checking folders for Side".into(),
            Self::Assignment => "Checking folders for an assignment".into(),
            Self::Recovery => "Checking folders for assignment recovery".into(),
            Self::Compaction { turn } => format!("Background compaction after turn {turn}"),
        }
    }

    fn effect(self) -> String {
        match self {
            Self::Message => "Cancel unsent message".into(),
            Self::Side => "Cancel Side request".into(),
            Self::Assignment => "Cancel pending assignment".into(),
            Self::Recovery => "Cancel assignment recovery".into(),
            Self::Compaction { turn } => format!("Cancel background compaction after turn {turn}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopTarget {
    pub thread: String,
    pub title: String,
    pub turn: Option<u64>,
    pub helpers: usize,
    pub requests: usize,
    pub queued: usize,
    pub assignments: usize,
    pub waits: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outgoing: Vec<OutgoingDelivery>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paired: Vec<PairedAssignment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<ActivityScript>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub setups: Vec<ActivitySetup>,
    #[serde(default = "no_background_processes")]
    pub background_processes: Option<usize>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub session_processes: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<PendingWork>,
}

fn no_background_processes() -> Option<usize> {
    Some(0)
}

impl StopTarget {
    pub fn effects(&self) -> String {
        let mut parts = Vec::new();
        if let Some(turn) = self.turn {
            parts.push(format!("Turn {turn}"));
        }
        for (count, name) in [
            (self.helpers, "subagent"),
            (self.requests, "request"),
            (self.assignments, "waiting assignment"),
            (self.queued, "queued message"),
            (self.waits, "wait"),
        ] {
            if count > 0 {
                parts.push(format!("{count} {name}{}", if count == 1 { "" } else { "s" }));
            }
        }
        if self.session_processes {
            parts.push("End processes in this session".into());
        }
        match self.background_processes {
            Some(0) => {}
            Some(1) => parts.push("1 background process".into()),
            Some(n) => parts.push(format!("{n} background processes")),
            None => parts.push("Background processes (count unknown)".into()),
        }
        parts.extend(self.pending.iter().copied().map(PendingWork::effect));
        parts.extend(self.outgoing.iter().map(OutgoingDelivery::effect));
        parts.extend(self.paired.iter().map(PairedAssignment::effect));
        for action in &self.actions {
            parts.push(format!("Cancel project action {}", action.description()));
        }
        for setup in &self.setups {
            parts.push(format!(
                "Cancel copy setup {} for {} in {} and keep the copy",
                setup.run, setup.thread, setup.project
            ));
        }
        if parts.is_empty() {
            return "Thread and attached work".into();
        }
        parts.join(" · ")
    }
}

pub const STOP_ACTIVITY_EFFECTS: &str = "Stop ends work in these threads, including running commands and MCP servers. Queued messages are dropped and waits are held. Independent threads and saved results stay. Changes already made may remain.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ActivityState {
    Waiting,
    Working,
    Finished,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityThread {
    pub thread: String,
    pub title: String,
    pub project: Option<String>,
    pub project_name: Option<String>,
    pub parent: Option<String>,
    #[serde(default)]
    pub attached_work: bool,
    #[serde(default)]
    pub retired: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub session_processes: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<PendingWork>,
    pub turn: Option<u64>,
    pub outcome: ThreadState,
    pub working: bool,
    pub waiting: bool,
    pub queued: bool,
    pub assignments: usize,
    pub waits: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outgoing: Vec<OutgoingDelivery>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paired: Vec<PairedAssignment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<ActivityScript>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waiting_deadlines: Vec<super::WaitingDeadline>,
    pub requests: Vec<DecisionLink>,
    pub helpers: Vec<ActivityHelper>,
    pub processes: Vec<ActivityProcess>,
    #[serde(default, skip_serializing_if = "super::ActivityUsage::is_unknown")]
    pub usage: super::ActivityUsage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<super::TurnTiming>,
}

impl ActivityThread {
    fn checking_folders(&self) -> bool {
        self.pending
            .iter()
            .any(|job| !matches!(job, PendingWork::Compaction { .. }))
    }

    pub fn state(&self) -> ActivityState {
        match self.local_state() {
            ActivityState::Finished if !self.paired.is_empty() || self.checking_folders() => ActivityState::Waiting,
            state => state,
        }
    }

    fn local_state(&self) -> ActivityState {
        if self.waiting || !self.requests.is_empty() {
            ActivityState::Waiting
        } else if self.working
            || !self.actions.is_empty()
            || !self.helpers.is_empty()
            || self.processes.iter().any(|p| p.role == ProcessRole::Command)
        {
            ActivityState::Working
        } else if self.queued || !self.outgoing.is_empty() || self.waits > 0 || self.assignments > 0 {
            ActivityState::Waiting
        } else {
            ActivityState::Finished
        }
    }

    pub fn status(&self) -> &'static str {
        match self.state() {
            ActivityState::Waiting if self.waiting || !self.requests.is_empty() => "Waiting for you",
            ActivityState::Waiting if self.assignments > 0 => "Waiting to start",
            ActivityState::Waiting if self.checking_folders() => "Checking folders",
            ActivityState::Waiting if self.queued => "Queued",
            ActivityState::Waiting if !self.outgoing.is_empty() => "Waiting for delivery",
            ActivityState::Waiting if self.paired.iter().any(|task| !task.stopping) => "Waiting for a paired machine",
            ActivityState::Waiting if !self.paired.is_empty() => "Waiting for Stop confirmation",
            ActivityState::Waiting => "Waiting",
            ActivityState::Working => "Working",
            ActivityState::Finished => match self.outcome {
                ThreadState::Failed => "Failed",
                ThreadState::Stopped => "Stopped",
                ThreadState::Interrupted => "Interrupted",
                ThreadState::Idle => "Idle",
                _ => "Finished",
            },
        }
    }

    pub fn project_label(&self) -> &str {
        self.project_name
            .as_deref()
            .or(self.project.as_deref())
            .unwrap_or("No project")
    }

    pub fn resumption(&self) -> Option<&'static str> {
        if self.working || self.state() != ActivityState::Finished {
            return None;
        }
        if matches!(
            self.outcome,
            ThreadState::Stopped | ThreadState::Interrupted | ThreadState::Failed
        ) {
            return Some(if self.parent.is_some() {
                "Review the task from its parent before continuing. Work may have taken effect."
            } else {
                "This turn ended. Review earlier actions and send a new message to continue."
            });
        }
        None
    }

    pub fn can_stop(&self) -> bool {
        self.attached_work
            || self.retired
            || self.session_processes
            || !self.pending.is_empty()
            || self.local_state() != ActivityState::Finished
            || self.paired.iter().any(|task| !task.stopping)
            || self.processes.iter().any(|p| p.role == ProcessRole::McpServer)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityHelper {
    pub id: String,
    pub turn: u64,
    pub title: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProcessRole {
    Harness,
    McpServer,
    Bridge,
    Command,
    ProjectAction,
    Other,
}

impl ProcessRole {
    pub fn label(self) -> &'static str {
        match self {
            Self::Harness => "Harness",
            Self::McpServer => "MCP server",
            Self::Bridge => "Harness helper",
            Self::Command => "Command",
            Self::ProjectAction => "Project action",
            Self::Other => "Process",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityProcess {
    pub pid: u32,
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub project_unknown: bool,
    pub name: Option<String>,
    pub role: ProcessRole,
    pub helper: Option<String>,
    pub turn: Option<u64>,
    pub cpu_ms: Option<u64>,
    pub resident_bytes: Option<u64>,
}

impl ActivityProcess {
    pub fn description(&self) -> String {
        let mut line = format!("{} · PID {}", self.role.label(), self.pid);
        if let Some(name) = &self.name {
            let _ = write!(line, " · {name}");
        }
        if let Some(turn) = self.turn {
            let _ = write!(line, " · Turn {turn}");
        }
        if let Some(helper) = &self.helper {
            let _ = write!(line, " · Subagent {helper}");
        }
        line
    }

    pub fn in_thread(&self, row: &ActivityThread) -> String {
        let label = self.description();
        if self.project_unknown {
            return format!("{label} · Project unknown");
        }
        if self.project == row.project {
            return label;
        }
        let owner = self.project.as_deref().unwrap_or("No project");
        format!("{label} · Started in {owner}")
    }

    pub fn resources(&self) -> String {
        let cpu = self.cpu_ms.map_or_else(|| "unknown".into(), |ms| format!("{ms} ms"));
        let memory = self
            .resident_bytes
            .map_or_else(|| "unknown".into(), |bytes| format!("{} KiB", bytes / 1024));
        format!("CPU time {cpu} · Resident memory {memory}")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivitySetup {
    pub thread: String,
    pub caller: Option<String>,
    pub project: String,
    pub run: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub processes: Vec<ActivityProcess>,
}

impl ActivitySetup {
    pub fn description(&self) -> String {
        let mut text = format!("Copy setup {} · Reserved thread {}", self.run, self.thread);
        if let Some(caller) = &self.caller {
            let _ = write!(text, " · Started by {caller}");
        }
        text
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectResources {
    pub project: String,
    pub name: Option<String>,
    pub budget: Option<ResourceBudget>,
    pub cpu_applied: Option<bool>,
    pub memory_applied: Option<bool>,
    pub cpu_ms: Option<u64>,
    pub memory_bytes: Option<u64>,
    pub throttles: Option<u64>,
    pub memory_hits: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<ActivityProcess>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub setups: Vec<ActivitySetup>,
}

impl ProjectResources {
    fn status(applied: Option<bool>, hits: Option<u64>, limited: bool) -> &'static str {
        match (applied, hits) {
            (None, _) => "enforcement unknown",
            (Some(false), _) => "limit not applied",
            (Some(true), _) if !limited => "No project limit",
            (Some(true), Some(0)) => "applied",
            (Some(true), Some(_)) => "limit reached",
            (Some(true), None) => "applied · hits unknown",
        }
    }

    pub fn cpu(&self) -> String {
        let time = self.cpu_ms.map_or_else(|| "unknown".into(), |ms| format!("{ms} ms"));
        let limit = match self.budget {
            Some(budget) => {
                let limited = budget.cpu_percent != ResourceLimit::Unlimited;
                let status = Self::status(self.cpu_applied, self.throttles, limited);
                if limited {
                    format!("{} of one core · {status}", budget.cpu_label())
                } else {
                    status.into()
                }
            }
            None => "limit unknown".into(),
        };
        format!("CPU time {time} · {limit}")
    }

    pub fn memory(&self) -> String {
        let current = self
            .memory_bytes
            .map_or_else(|| "unknown".into(), |bytes| format!("{} KiB", bytes / 1024));
        let limit = match self.budget {
            Some(budget) => {
                let limited = budget.memory_mib != ResourceLimit::Unlimited;
                let status = Self::status(self.memory_applied, self.memory_hits, limited);
                if limited {
                    format!("{} · {status}", budget.memory_label())
                } else {
                    status.into()
                }
            }
            None => "limit unknown".into(),
        };
        format!("Memory {current} · {limit}")
    }
}

pub fn activity_summary(threads: &[ActivityThread]) -> String {
    let mut working = 0;
    let mut waiting = 0;
    let mut finished = 0;
    let mut requests = std::collections::HashSet::new();
    let mut seen = std::collections::HashSet::new();
    for thread in threads {
        requests.extend(&thread.requests);
        if seen.insert(&thread.thread) {
            match thread.state() {
                ActivityState::Working => working += 1,
                ActivityState::Waiting => waiting += 1,
                ActivityState::Finished => finished += 1,
            }
        }
    }
    let n = requests.len();
    format!(
        "{working} working · {waiting} waiting · {finished} finished · {n} request{}",
        if n == 1 { "" } else { "s" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::json;

    #[test]
    fn machine_activity_distinguishes_an_unknown_origin_from_no_project() {
        let mut row: ActivityThread = serde_json::from_value(json!({
            "thread":"book","title":"Read","outcome":"done","working":false,"waiting":false,
            "queued":false,"waits":0,"assignments":0,"requests":[],"helpers":[],
            "processes":[{"pid":42,"role":"command"}]
        }))
        .unwrap();
        let mut process = row.processes.pop().unwrap();
        assert!(!process.project_unknown);
        assert!(serde_json::to_value(&process).unwrap().get("project_unknown").is_none());
        assert_eq!(process.in_thread(&row), process.description());
        row.project = Some("book".into());
        assert!(process.in_thread(&row).ends_with("Started in No project"));
        process.project_unknown = true;
        let encoded = serde_json::to_value(&process).unwrap();
        assert_eq!(encoded["project_unknown"], true);
        assert_eq!(serde_json::from_value::<ActivityProcess>(encoded).unwrap(), process);
        for project in [Some("book".into()), None] {
            row.project = project;
            assert_eq!(process.in_thread(&row), "Command · PID 42 · Project unknown");
        }
    }

    #[test]
    fn machine_activity_marks_folder_checks_as_waiting_and_keeps_scheduled_compaction_out_of_active_counts() {
        let mut row: ActivityThread = serde_json::from_value(json!({
            "thread":"book","title":"Read","outcome":"done","working":false,"waiting":false,
            "queued":false,"waits":0,"assignments":0,"requests":[],"helpers":[],"processes":[]
        }))
        .unwrap();
        assert!(!row.can_stop());
        row.pending.push(PendingWork::Compaction { turn: 3 });
        assert!(row.can_stop());
        assert_eq!(row.state(), ActivityState::Finished);
        for check in [
            PendingWork::Message,
            PendingWork::Side,
            PendingWork::Assignment,
            PendingWork::Recovery,
        ] {
            row.pending.push(check);
            assert_eq!(row.state(), ActivityState::Waiting);
            assert_eq!(row.status(), "Checking folders");
            assert!(check.description().starts_with("Checking folders"));
            assert!(check.effect().starts_with("Cancel "));
        }
        assert_eq!(
            activity_summary(&[row.clone(), row]),
            "0 working · 1 waiting · 0 finished · 0 requests"
        );
    }

    proptest! {
        #[test]
        fn machine_activity_ignores_repeated_references_to_the_same_work_and_decision(ids in prop::collection::vec(0_u8..16, 1..64)) {
            let mut rows = Vec::new();
            for id in ids {
                let link = json!({"thread":id.to_string(),"turn":1,"target":{"kind":"request","id":format!("r-{id}")}});
                rows.push(serde_json::from_value::<ActivityThread>(json!({
                    "thread":id.to_string(),"title":"Work","outcome":"working","working":true,"waiting":true,
                    "queued":true,"waits":0,"assignments":0,"requests":[link,link],"helpers":[],"processes":[]
                })).unwrap());
            }
            let summary = activity_summary(&rows);
            rows.sort_by(|a,b| a.thread.cmp(&b.thread));
            rows.dedup_by(|a,b| a.thread == b.thread);
            let count = rows.len();
            let suffix = if count == 1 { "" } else { "s" };
            prop_assert_eq!(summary, format!("0 working · {} waiting · 0 finished · {} request{}", count, count, suffix));
        }
    }
}
