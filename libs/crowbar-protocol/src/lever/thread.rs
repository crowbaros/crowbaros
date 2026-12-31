// SPDX-License-Identifier: MIT

use super::copies::ThreadCopy;
use super::decisions::{Decision, DecisionLink, DecisionTarget, PendingRequest};
use super::delegate::{DelegateAccess, TurnDelegate};
use super::desktop::{ShareAudit, ShareRequestWire};
use super::directory::DirectoryIdentity;
use super::harness::{HarnessKind, Switches};
use super::serde_helpers::{
    default_act_title, default_idle, default_other, default_pending, default_request_waiting, default_subagent_done,
    default_subagent_title, default_turn_done, deserialize_lenient_vec, is_false, is_zero,
};
use super::starts::ProjectStart;
use super::task_retry::TaskRetry;
use super::words::{
    ActState, CompactionState, ParentActivity, ProjectIcon, QueuedState, RequestState, StartNeed, SubagentState,
    TaskReport, TaskState, ThreadState, TurnOrigin, TurnState, on_one_line,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const PROMOTION_EXPLANATION: &str = "Work here and in attached threads will continue with the same read-only access. \
    Stopping the parent will no longer stop this branch. Stop it here or use Super+Escape to stop all work. \
    The parent keeps the original task and can still receive its result once.";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SideContext {
    Checking,
    Handoff,
    Native,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SideOrigin {
    pub thread: String,
    pub turn: u64,
    pub independent: bool,
    pub context: SideContext,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SideSource {
    pub thread: String,
    pub cwd: String,
    pub project: Option<String>,
    pub instance: String,
    pub model: String,
    pub effort: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskParent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_copy: Option<Box<TaskSystemCopy>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fleet: Option<Box<super::FleetTaskView>>,
    pub access: DelegateAccess,
    /// The mode the child has now.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mode: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub independent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<ParentActivity>,
    pub thread: String,
    pub turn: u64,
    pub group: String,
    pub task: String,
}

/// Why only an ordinary Retry is available for a message at a usage limit.
pub fn retry_restriction(
    parent: Option<&TaskParent>,
    side: Option<&SideOrigin>,
    delegate: Option<&TurnDelegate>,
) -> Option<&'static str> {
    if parent.is_some_and(|parent| !parent.independent) || side.is_some_and(|side| !side.independent) {
        Some("This thread stays on its harness so the parent can track its work and access.")
    } else if parent.is_some_and(|parent| parent.access.limited()) {
        Some("This child can only read. Choose Retry to check its original session and access.")
    } else if delegate.is_some() {
        Some("This message names a delegate. Choose Retry to check its folder and access again.")
    } else {
        None
    }
}

impl TaskParent {
    /// What to tell the person before the child becomes independent.
    /// `gave_work` says whether delegates of its own are attached to it.
    pub fn promotion_explanation(&self, gave_work: bool) -> String {
        let explanation = if !self.access.limited() {
            "This thread will keep the access it has now, unless Lever can’t compare it with the parent’s access or keep to both. \
             In that case it asks first, and a Codex thread only reads, until you pick another mode. The parent’s access will no longer limit it. \
             Stopping the parent will no longer stop this thread. The parent keeps the task and can still receive its result once."
        } else {
            PROMOTION_EXPLANATION
        };
        if gave_work {
            format!("{explanation} The threads it gave work to go with it.")
        } else {
            explanation.into()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DelegateEvidence {
    pub task: String,
    pub outcome: TaskState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_turn: Option<u64>,
    pub assigned: EvidenceTurn,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<EvidenceTurn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// The folder that is compared, where the work was given. Present when the
    /// child works in its own copy, which does not follow that folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceTurn {
    pub turn: u64,
    pub answer_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<EvidenceSource>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceSource {
    pub observed: i64,
    pub access: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entries: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_changed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_changed: Option<bool>,
}

pub const RESULT_EXCERPT_BYTES: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskChild {
    pub thread: String,
    pub turn: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TaskMessageKind {
    #[default]
    Message,
    Question,
    Answer,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskMessage {
    pub id: u64,
    pub sender: TaskChild,
    pub origin: TaskChild,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<u64>,
    pub kind: TaskMessageKind,
    pub text: String,
}

impl TaskMessage {
    pub fn heading<'a>(&self, parent: &str, tasks: impl Iterator<Item = &'a TaskSummary> + Clone) -> String {
        let name = |id: &str| {
            if id == parent {
                return "Parent".to_owned();
            }
            let Some(task) = tasks.clone().find(|t| t.child.as_ref().is_some_and(|c| c.thread == id)) else {
                return id.to_owned();
            };
            match task.purpose.as_deref() {
                Some(label)
                    if label != "Parent" && !tasks.clone().any(|t| t.id != task.id && t.purpose == task.purpose) =>
                {
                    label.to_owned()
                }
                _ => format!("Task {}", task.position + 1),
            }
        };
        let from = name(&self.sender.thread);
        match (self.kind, self.to.as_deref()) {
            (TaskMessageKind::Question, _) => format!("Question for parent · {from}"),
            (TaskMessageKind::Answer, Some(to)) => format!("Parent’s answer to {}", name(to)),
            _ => {
                let mut title = match self.to.as_deref() {
                    Some(to) => format!("Direct · {from} to {}", name(to)),
                    None => format!("Group · {from}"),
                };
                if self.origin != self.sender {
                    title.push_str(" · Relayed from ");
                    title.push_str(&name(&self.origin.thread));
                }
                title
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDiscussion {
    pub revision: u64,
    pub messages: Vec<TaskMessage>,
    pub limited: bool,
}

impl TaskDiscussion {
    pub const LIMIT_NOTICE: &'static str =
        "Too many messages or a reply loop. Lever stopped new messages in this group.";
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRecovery {
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_hold: Option<super::GoalHold>,
    #[serde(flatten)]
    pub state: RecoveryState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum RecoveryState {
    Unsent,
    Uncertain,
    Held,
    Resumed,
    Returning,
    Claimed {
        turn: u64,
    },
    ReturnInterrupted {
        turn: u64,
    },
    /// The parent read the result itself, so no report repeats it.
    Read {
        turn: u64,
    },
    Suppressed,
}

impl RecoveryState {
    pub fn held(self) -> bool {
        matches!(self, Self::Unsent | Self::Uncertain | Self::Held)
    }

    fn arrival(self) -> Option<(u64, bool)> {
        match self {
            Self::Claimed { turn } | Self::Read { turn } => Some((turn, false)),
            Self::ReturnInterrupted { turn } => Some((turn, true)),
            _ => None,
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Unsent => "Prompt not sent".into(),
            Self::Uncertain => "Prompt may have been sent".into(),
            Self::Held => "Report on hold".into(),
            Self::Resumed => "Resumed".into(),
            Self::Returning => "Waiting to report to the parent".into(),
            Self::Claimed { turn } => format!("Report saved in parent turn {turn}"),
            Self::ReturnInterrupted { turn } => {
                format!("Parent turn {turn} was interrupted. Check that turn. The report won’t be sent again.")
            }
            Self::Read { turn } => format!("Read in parent turn {turn}"),
            Self::Suppressed => "Stopped. No report will be sent.".into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskPause {
    pub revision: u64,
    pub state: PauseState,
    #[serde(default, skip_serializing_if = "is_false")]
    pub inherited: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PauseState {
    Paused,
    Waiting,
    Finishing,
    Desktop,
    Unsupported,
    Released,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupAction {
    Pause,
    Resume,
}

impl GroupAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pause => "Pause group",
            Self::Resume => "Resume group",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskSummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Box<super::TaskRole>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fleet: Option<Box<super::FleetTaskView>>,
    pub access: DelegateAccess,
    /// The mode the child has now, or the one it was given when it is gone. A
    /// task that waits for others, or ended before it started, has the mode it
    /// was approved for: `after` tells that no child had it. Empty for a
    /// refused task.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mode: String,
    /// Why the child got less access than its parent, or than was chosen for
    /// its target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// The child's own copy of the project, or none when it works in its
    /// parent's folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<Box<TaskCopy>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_copy: Option<Box<TaskSystemCopy>>,
    /// Files that changed while a child with its parent's access worked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<Box<TaskChanges>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discussion: Option<Box<TaskDiscussion>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery: Option<TaskRecovery>,
    /// Present once a start of this assignment failed before its prompt was sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<TaskRetry>,
    /// Whether the child, or a delegate under it, waits for the person.
    #[serde(default, skip_serializing_if = "is_false")]
    pub waiting: bool,
    /// Work given out under this assignment that has not come back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegates: Option<TaskDelegates>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub independent: bool,
    pub id: String,
    pub group: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub group_stopped: bool,
    /// The group still has attached work to stop after its report was suppressed.
    #[serde(default, skip_serializing_if = "is_false")]
    pub group_work_pending: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub stopping: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause: Option<TaskPause>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub return_pending: bool,
    #[serde(default, skip_serializing_if = "TaskReport::is_group")]
    pub report: TaskReport,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_purpose: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    pub turn: u64,
    pub position: u64,
    pub state: TaskState,
    pub instance: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The child and the turn whose answer goes to the parent. The turn moves
    /// forward when the child goes on with results it waited for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child: Option<TaskChild>,
    pub started: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Current activity or the last observed progress on an interrupted assignment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<String>,
    /// Earlier child turn that supplied progress when a repeat stopped before dispatch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress_turn: Option<u64>,
    /// Whether an interrupted assignment may have reached the Model, including before a failed or stopped repeat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_may_have_been_sent: Option<bool>,
    /// Short single-line excerpt of the child's settled answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
    /// How many bytes of the parent turn's answer had come when this task began.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    /// Thread-wide chronological sequence number across timeline items.
    #[serde(rename = "order", default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    /// Files that a child with its parent's access may share with another
    /// thread that worked at the same time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overlaps: Vec<TaskOverlap>,
    /// What this task waits for, or waited for if it never started. Empty once
    /// it has started.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<TaskPrerequisite>,
    /// Project limit that held this assignment back. Kept if it never starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_limit: Option<u8>,
    /// What the start still needs from the person, once all of `after` have
    /// succeeded. None while it waits for something that passes by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs: Option<StartNeed>,
}

/// Ends the refusal of a copy that Lever chose, in the words of the request.
pub const SHARE_INSTEAD: &str = "Give workspace as root to share the folder.";

/// Status while a waiting task's copy is being made and checked.
pub const PREPARING_COPY: &str = "Preparing its copy";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemCopyState {
    #[default]
    Waiting,
    Preparing,
    Ready,
    Running,
    Comparing,
    Selecting,
    Asking,
    Checking,
    Applying,
    Applied,
    Partial,
    NotApplied,
    Undone,
    ChangedSince,
    Stopped,
    Missing,
    Refused,
    Stale,
    Failed,
    Unavailable,
    Interrupted,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemCopyApplication {
    pub record: String,
    pub changed: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unchanged: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub undone: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed_since: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskSystemCopy {
    #[serde(default, skip_serializing_if = "is_false")]
    pub ended: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_record: Option<String>,
    #[serde(default)]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub state: SystemCopyState,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selected: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub applied: Vec<SystemCopyApplication>,
}

#[derive(Default)]
pub struct SystemCopyReceipt<'a> {
    pub files: Vec<(&'static str, &'a [String])>,
    pub notes: Vec<String>,
    pub commands: Vec<SystemCopyCommand<'a>>,
}

pub struct SystemCopyCommand<'a> {
    pub purpose: &'static str,
    pub verb: &'static str,
    pub target: Option<&'a str>,
}

impl SystemCopyCommand<'_> {
    pub const PROGRAM: &str = "crowbar system-copy";

    pub fn arguments(&self) -> String {
        match self.target {
            Some(id) => format!("{} {id}", self.verb),
            None => self.verb.to_owned(),
        }
    }

    pub fn text(&self) -> String {
        format!("{} {}", Self::PROGRAM, self.arguments())
    }
}

impl<'a> SystemCopyReceipt<'a> {
    fn command(&mut self, purpose: &'static str, verb: &'static str, target: Option<&'a str>) {
        self.commands.push(SystemCopyCommand { purpose, verb, target });
    }
}

impl TaskSystemCopy {
    pub const PLACEMENT: &str = "In a system copy the delegate can run commands as root offline. The original stays read-only unless you approve selected files in a separate protected ask. The copy uses disk space and stays for review.";
    pub const FOLLOW_UP: &str = "The experiment ended. Follow-up messages are read-only.";
    pub const SCOPE: &str = "Commands run as root in the copy, offline and without home files. They use real disk space and time. Applying files needs your separate approval.";
    pub const UNDO_LIMIT: &str = "Undo can restore files that still match. Programs may already have acted on them.";

    pub fn can_prepare(&self, child: &str) -> bool {
        self.owner.as_deref() == Some(child)
            && matches!(self.state, SystemCopyState::Preparing | SystemCopyState::Ready)
            && self.selected.is_empty()
            && self.applied.is_empty()
            && self.pending_record.is_none()
    }

    pub fn summary(&self) -> String {
        let mut line = "System copy".to_owned();
        if let Some(id) = &self.id {
            line.push(' ');
            line.push_str(id);
        }
        if let Some(owner) = &self.owner {
            line.push_str(" · Owner ");
            line.push_str(owner);
        }
        line.push_str(" · ");
        line.push_str(&self.status());
        line
    }

    pub fn status(&self) -> String {
        let ended = self.ended;
        use SystemCopyState as State;
        let status = match self.state {
            State::Waiting if ended => "Didn’t start",
            State::Waiting => "Waiting to start",
            State::Preparing if ended => "Setup interrupted",
            State::Preparing => "Checking isolation",
            State::Ready if ended => "Copy kept when the task ended",
            State::Ready => "Ready",
            State::Running | State::Comparing | State::Selecting | State::Asking | State::Checking if ended => {
                "Stopped"
            }
            State::Running => "Running in the copy",
            State::Comparing => "Comparing files",
            State::Selecting => "Checking selected files",
            State::Asking => "Waiting for your approval",
            State::Checking => "Checking the selection again",
            State::Applying if !ended => "Applying selected files",
            State::Applying | State::Interrupted => "Application interrupted · Check what changed",
            State::Applied => "Selection applied",
            State::Partial => "Some files applied",
            State::NotApplied => "No files applied",
            State::Undone => "Selection undone",
            State::ChangedSince => "Files changed since the attempt",
            State::Refused => "Declined · No files applied",
            State::Stopped => "Stopped before application",
            State::Stale => "Selection or access changed · No files applied",
            State::Failed => "Operation failed",
            State::Unavailable => "Isolation unavailable",
            State::Missing => "No longer available",
        };
        if ended && self.id.is_some() && !matches!(self.state, State::Ready | State::Missing) {
            format!("{status} · Copy kept when the task ended")
        } else {
            status.to_owned()
        }
    }

    pub fn approval_prompt(&self) -> Option<&'static str> {
        (self.state == SystemCopyState::Asking && !self.ended)
            .then_some("Review the files in the protected prompt. It appears over the Agent when there’s room and nothing covers it.")
    }

    pub fn details(&self) -> Vec<String> {
        let receipt = self.receipt();
        let mut lines = vec![self.summary()];
        lines.extend(
            receipt
                .files
                .iter()
                .map(|(label, paths)| format!("{label}  {}", paths.join(", "))),
        );
        lines.extend(self.approval_prompt().map(str::to_owned));
        lines.extend(receipt.notes);
        lines.extend(
            receipt
                .commands
                .iter()
                .map(|cmd| format!("{} with {}", cmd.purpose, cmd.text())),
        );
        lines
    }

    pub fn receipt(&self) -> SystemCopyReceipt<'_> {
        use SystemCopyState as State;
        use crowbar_ipc::root_helper::{is_valid_applied_record, is_valid_system_copy};
        let mut receipt = SystemCopyReceipt::default();
        if !self.selected.is_empty() && self.state != State::Applied {
            receipt.files.push(("Selected", &self.selected));
        }
        if matches!(self.state, State::Interrupted | State::Partial | State::ChangedSince)
            || self.ended && self.state == State::Applying
        {
            if let Some(record) = &self.pending_record {
                receipt.notes.push(format!("Look for record {record}."));
            }
            receipt.notes.push("No automatic retry.".into());
            receipt.command("Check applied files", "applied", None);
        }
        let kept = self.ended && self.state != State::Missing;
        let retained = self.id.as_deref().filter(|_| kept);
        if retained.is_some() {
            receipt.command("Check if it’s still available", "list", None);
        } else if kept && self.owner.is_some() {
            receipt.command("Check for a copy", "list", None);
        }
        let valid_id = retained.filter(|id| is_valid_system_copy(id));
        if let Some(id) = valid_id {
            receipt.command("Review changes", "changes", Some(id));
        } else if retained.is_some() {
            receipt
                .notes
                .push("Can’t identify the copy to review or discard.".into());
        }
        for change in &self.applied {
            if self.applied.len() > 1 {
                receipt.files.push(("Record", std::slice::from_ref(&change.record)));
            }
            for (label, paths) in [
                ("Applied", &change.changed),
                ("Unchanged", &change.unchanged),
                ("Undone", &change.undone),
                ("Changed since", &change.changed_since),
            ] {
                if !paths.is_empty() {
                    receipt.files.push((label, paths));
                }
            }
            if !change.changed.is_empty() {
                if is_valid_applied_record(&change.record) {
                    receipt.command("Undo applied files", "undo", Some(&change.record));
                } else {
                    receipt.notes.push("Can’t identify the record to undo.".into());
                }
            }
        }
        if !self.applied.is_empty()
            || matches!(
                self.state,
                State::Interrupted | State::Partial | State::Applying | State::Asking | State::Checking
            )
        {
            receipt.notes.push(Self::UNDO_LIMIT.into());
        }
        if let Some(id) = valid_id {
            receipt.command("Discard the copy", "discard", Some(id));
        }
        receipt
    }
}

/// The copy of a project that a task works in by itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCopy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alternative: Option<Box<super::copies::Alternative>>,
    /// Lever is making this waiting assignment’s copy.
    #[serde(default, skip_serializing_if = "is_false")]
    pub preparing: bool,
    /// Where the copy is, or none while it is chosen and not made yet.
    #[serde(flatten)]
    pub made: Option<ThreadCopy>,
    /// Why Lever chose a copy, when nobody asked for one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// What the copy does not have or can't compare. Only a receipt says it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
}

/// A task that must succeed before another one starts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskPrerequisite {
    pub task: String,
    /// Its place in the group, counted from 0 as in [`TaskSummary::position`].
    pub position: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    pub state: TaskState,
}

impl TaskPrerequisite {
    /// How a sentence names it: its purpose, or its number in the group.
    pub fn name(&self) -> String {
        self.purpose.as_ref().map_or_else(
            || format!("task {}", self.position + 1),
            |purpose| format!("“{}”", on_one_line(purpose)),
        )
    }
}

/// What a child gave to other threads under its assignment.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDelegates {
    /// Attached tasks under this one that work, at every level.
    pub working: u32,
    /// Those waiting to start, including those waiting for project capacity.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub starting: u32,
    /// Whether the child ended its turn and waits for their results.
    #[serde(default, skip_serializing_if = "is_false")]
    pub awaited: bool,
    /// The limit holding up a child whose delegates have results ready.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_limit: Option<u8>,
    /// Local parent threads with attached assignments still needing a paired Stop.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_stops: Vec<String>,
    /// A wait for a paired Stop ended without confirming the outcome.
    #[serde(default, skip_serializing_if = "is_false")]
    pub stop_unconfirmed: bool,
    /// Additional paired assignments reached by Stop through attached threads, including settled ones.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub stop_revision: u32,
}

impl TaskDelegates {
    pub fn has_paired_stop(&self) -> bool {
        !self.pending_stops.is_empty() || self.stop_unconfirmed
    }
}

/// How Lever knows that two threads work on the same file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OverlapEvidence {
    /// Each thread's harness reported that it changed the file.
    Reported,
    /// The file changed while both threads worked, and neither harness
    /// reported it.
    Unattributed,
    /// The parent expected at least one of them to change the file.
    Expected,
}

/// Files of a child that another thread changed too, or may change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskOverlap {
    pub thread: String,
    /// The other thread's title, or none for the parent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub evidence: OverlapEvidence,
    /// Some of the files, from the task's folder or whole when they are
    /// outside it. A dot is the folder itself.
    pub files: Vec<String>,
    pub count: u32,
}

impl TaskOverlap {
    /// How many files an overlap names at most.
    pub const NAMED: usize = 8;

    /// One sentence that says what is known and who else is involved.
    pub fn warning(&self) -> String {
        let first = match self.files.first().map(String::as_str) {
            None => "A file".to_owned(),
            Some(".") => "This folder".to_owned(),
            Some(file) => on_one_line(file),
        };
        let files = and_others(first, self.count);
        let other = self
            .title
            .as_ref()
            .map_or_else(|| "the parent".to_owned(), |title| format!("“{}”", on_one_line(title)));
        let it = if self.count > 1 { "them" } else { "it" };
        match self.evidence {
            OverlapEvidence::Reported => format!("{files} also edited by {other}."),
            OverlapEvidence::Unattributed => {
                format!("{files} changed while {other} worked too. Lever can’t tell who changed {it}.")
            }
            OverlapEvidence::Expected => format!("{files} may also be changed by {other}."),
        }
    }
}

/// Files that changed while a child worked, from the task's folder or whole
/// when they are outside it. At most [`TaskOverlap::NAMED`] of each kind are
/// named, and each count covers them all.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskChanges {
    /// Files the child's harness reported that it changed.
    #[serde(default)]
    pub reported: Vec<String>,
    #[serde(default)]
    pub reported_count: u32,
    /// Files that changed and that no harness accounts for.
    #[serde(default)]
    pub unattributed: Vec<String>,
    #[serde(default)]
    pub unattributed_count: u32,
    /// Whether no other thread was in the child's own copy when Lever compared
    /// it. The person then reads `unattributed` as the child's work.
    #[serde(default, skip_serializing_if = "is_false")]
    pub alone: bool,
}

impl TaskChanges {
    /// What the task changed, in a sentence for the person.
    pub fn changed(&self) -> Option<String> {
        let (files, count) = if self.alone {
            let count = self.reported_count.saturating_add(self.unattributed_count);
            (self.reported.first().or(self.unattributed.first()), count)
        } else {
            (self.reported.first(), self.reported_count)
        };
        files.map(|file| format!("Changed {}.", and_others(on_one_line(file), count)))
    }

    /// What changed that Lever can't account for, in a sentence for the person.
    pub fn doubted(&self) -> Option<String> {
        let file = self.unattributed.first().filter(|_| !self.alone)?;
        let files = and_others(on_one_line(file), self.unattributed_count);
        let it = if self.unattributed_count > 1 { "them" } else { "it" };
        Some(format!(
            "{files} changed while this thread worked. Lever can’t tell who changed {it}."
        ))
    }
}

fn and_others(first: String, count: u32) -> String {
    match count {
        0 | 1 => first,
        2 => format!("{first} and 1 other file"),
        n => format!("{first} and {} other files", n - 1),
    }
}

/// Recognized test invocations. A command's state says nothing about what it covered.
pub fn is_test_command(title: &str) -> bool {
    test_invocation(title).is_some()
}

/// The recognized program and subcommand, without arguments.
pub fn test_invocation(command: &str) -> Option<impl Iterator<Item = &str>> {
    let words = command.lines().next()?.split_ascii_whitespace();
    let mut parts = words.clone();
    let count = match parts.next()? {
        "cargo" | "go" | "npm" | "pnpm" | "bun" | "yarn" if parts.next() == Some("test") => 2,
        "python" | "python3" if parts.next() == Some("-m") && matches!(parts.next(), Some("pytest" | "unittest")) => 3,
        "pytest" | "jest" | "vitest" => 1,
        _ => return None,
    };
    Some(words.take(count))
}

/// The heading to show for a turn that brings results back to a parent.
pub fn task_result_heading(message: &str) -> String {
    message
        .lines()
        .next()
        .and_then(|line| line.strip_suffix('.'))
        .and_then(|line| line.strip_prefix("Results for turn "))
        .filter(|turn| !turn.is_empty() && turn.len() <= 20 && turn.bytes().all(|b| b.is_ascii_digit()))
        .map_or_else(|| "Results".into(), |turn| format!("Results for turn {turn}"))
}

fn project_limit_sentence(limit: u8) -> String {
    let delegates = if limit == 1 { "delegate" } else { "delegates" };
    format!("Limit of {limit} {delegates} at once.")
}

pub fn project_wait(limit: u8) -> String {
    format!("Waiting for a place in this project. {}", project_limit_sentence(limit))
}

pub fn task_start_status(needs: Option<&StartNeed>, project_limit: Option<u8>, preparing: bool) -> Option<String> {
    if needs.is_none() && preparing {
        return Some(PREPARING_COPY.into());
    }
    let sentence = needs.and_then(StartNeed::sentence);
    if let Some(limit) = project_limit {
        return Some(sentence.map_or_else(|| project_wait(limit), str::to_owned));
    }
    sentence.map(|need| format!("Ready to start. {need}"))
}

impl DecisionLink {
    pub fn matches_tasks(&self, tasks: &[TaskSummary]) -> bool {
        let Some(id) = self.target.group() else { return false };
        let mut group = tasks.iter().filter(|task| task.group == id);
        match &self.target {
            DecisionTarget::Start { task: key, need, .. } => group.any(|task| {
                task.id == *key
                    && task.turn == self.turn
                    && !task.group_stopped
                    && !task.group_paused()
                    && task.state == TaskState::Starting
                    && task.needs.as_ref() == Some(need)
            }),
            DecisionTarget::Recovery { revision, .. } | DecisionTarget::Review { revision, .. } => {
                let mut held = false;
                let mut interrupted = false;
                for task in group {
                    let Some(recovery) = task.recovery else { return false };
                    if task.turn != self.turn
                        || task.group_stopped
                        || task.group_paused()
                        || recovery.revision != *revision
                        || *revision == 0
                    {
                        return false;
                    }
                    held |= recovery.state.held();
                    interrupted |= matches!(task.state, TaskState::Interrupted | TaskState::Starting);
                }
                held && interrupted == matches!(self.target, DecisionTarget::Recovery { .. })
            }
            _ => false,
        }
    }
}

impl TaskSummary {
    pub fn alternative(&self) -> Option<&super::copies::Alternative> {
        self.copy.as_ref()?.alternative.as_deref()
    }

    /// Whether this assignment still connects its parent to the thread that owns the window.
    pub fn matches_workspace_owner(&self, parent: &str, owner: &str, current: &TaskParent) -> bool {
        !self.independent
            && !current.independent
            && !self.access.limited()
            && !current.access.limited()
            && current.thread == parent
            && current.turn == self.turn
            && current.group == self.group
            && current.task == self.id
            && self.child.as_ref().is_some_and(|child| child.thread == owner)
    }

    /// Whether Lever waits to start this assignment again.
    pub fn waits_to_retry(&self) -> bool {
        self.retry.as_ref().is_some_and(|retry| retry.waits(&self.state))
    }

    /// Why Lever waits to start this assignment again, and that its prompt is
    /// still in Lever. None once its group is stopped.
    pub fn retry_reason(&self) -> Option<String> {
        let waits = self.waits_to_retry() && !self.group_stopped;
        let retry = self.retry.as_ref().filter(|_| waits)?;
        Some(format!("{} No prompt was sent.", retry.reason()))
    }

    /// What the person should know about an assignment that did not start at
    /// once.
    pub fn retry_status(&self) -> Option<String> {
        self.retry.as_ref().map(|retry| retry.status(&self.state))
    }

    /// Whether this task is waiting or ended before it could start.
    pub fn unstarted(&self) -> bool {
        !self.after.is_empty() || self.project_limit.is_some()
    }

    /// Whether this task still waits for other tasks or a place in the project.
    pub fn waits_to_start(&self) -> bool {
        self.unstarted() && self.state == TaskState::Starting
    }

    /// Whether this task failed before it could start.
    pub fn never_started(&self) -> bool {
        self.unstarted() && self.state == TaskState::Failed
    }

    /// Which tasks a waiting task still waits for, or what its start needs from
    /// the person. None once it has started or ended.
    pub fn wait_status(&self) -> Option<String> {
        if !self.waits_to_start() {
            return None;
        }
        let (interrupted, unfinished): (Vec<_>, Vec<_>) = self
            .after
            .iter()
            .filter(|task| task.state != TaskState::Done)
            .partition(|task| task.state == TaskState::Interrupted);
        let names: Vec<_> = unfinished.iter().chain(&interrupted).map(|task| task.name()).collect();
        if names.is_empty() {
            let preparing = self
                .copy
                .as_ref()
                .is_some_and(|copy| copy.made.is_none() && (copy.preparing || self.project_limit.is_none()));
            let status = task_start_status(self.needs.as_ref(), self.project_limit, preparing);
            return Some(status.unwrap_or_else(|| "Ready to start".into()));
        }
        let held = match interrupted.len() {
            0 => "",
            1 => ", which was interrupted",
            _ => ", which were interrupted",
        };
        Some(format!("Waits for {}{held}", names.join(" and ")))
    }

    fn made_copy(&self) -> Option<&ThreadCopy> {
        self.copy.as_ref()?.made.as_ref()
    }

    /// Says whether a task’s copy was removed or holds its changes.
    /// None when a file elsewhere changed too or may have, also when not every
    /// file is named.
    pub fn only_in_its_copy(&self) -> Option<&'static str> {
        if self.made_copy().is_some_and(|copy| copy.copy_removed) {
            return Some("Its copy was removed.");
        }
        let own = self.changes.iter().flat_map(|changes| {
            [
                (&changes.reported, changes.reported_count),
                (&changes.unattributed, changes.unattributed_count),
            ]
        });
        let shared = self.overlaps.iter();
        let shared = shared.filter(|overlap| overlap.evidence != OverlapEvidence::Expected);
        let known: Vec<_> = own
            .chain(shared.map(|overlap| (&overlap.files, overlap.count)))
            .collect();
        let all_named = known.iter().all(|(files, count)| *count as usize <= files.len());
        let mut changed = known.iter().flat_map(|(files, _)| *files).peekable();
        let in_its_copy = !self.state.is_active()
            && self.made_copy().is_some()
            && all_named
            && changed.peek().is_some()
            && changed.all(|file| !file.starts_with('/'));
        in_its_copy.then_some("This task changed its copy. See Saved results for the project.")
    }

    pub fn dispatch_warning(&self) -> Option<&'static str> {
        if self.state == TaskState::Interrupted
            && self.system_copy.is_some()
            && self.recovery.is_some_and(|r| r.state == RecoveryState::Uncertain)
        {
            return Some(
                "Check the experiment’s files and return the saved results. To run it again, start a new assignment.",
            );
        }
        match (&self.state, self.prompt_may_have_been_sent) {
            (TaskState::Failed | TaskState::Stopped, Some(true)) => {
                Some("An earlier prompt may have been sent. This repeat wasn’t sent.")
            }
            (TaskState::Interrupted, Some(true))
                if self.child.is_none()
                    || (self.excerpt.is_none()
                        && self.recovery.is_none_or(|r| r.state != RecoveryState::Uncertain)) =>
            {
                Some("The prompt may have been sent. Check for effects before repeating the work.")
            }
            _ => None,
        }
    }

    pub fn last_progress_label(&self) -> String {
        self.progress_turn.map_or_else(
            || "Last progress".into(),
            |turn| format!("Last progress from turn {turn}"),
        )
    }

    /// What the child waits for, including paired Stops that can outlive its turn.
    pub fn delegates_status(&self) -> Option<String> {
        let delegates = self.delegates.as_ref()?;
        if !delegates.pending_stops.is_empty() {
            return Some(
                "Stop pending on another machine. Keep handoffs open for the Agent’s tasks. Otherwise use fleet sync"
                    .into(),
            );
        }
        if delegates.stop_unconfirmed {
            return Some("Stop unconfirmed. Work may still be running on another machine".into());
        }
        if !self.state.is_active() {
            return None;
        }
        if let Some(limit) = delegates.project_limit.filter(|_| delegates.awaited) {
            return Some(format!(
                "Waiting for a project place to answer. {}",
                project_limit_sentence(limit)
            ));
        }
        let count = |n, one: &str, more: &str| match n {
            1 => format!("1 {one}"),
            n => format!("{n} {more}"),
        };
        let at_work = count(delegates.working, "delegate", "delegates");
        match (delegates.awaited, delegates.working, delegates.starting) {
            (true, 0, 0) => Some("Waiting for its delegates".into()),
            (true, 0, n) => Some(format!("Waiting for {} to start", count(n, "task", "tasks"))),
            (true, ..) => Some(format!("Waiting for {at_work}")),
            (false, 0, 0) => None,
            (false, 0, n) => Some(count(n, "task waits to start", "tasks wait to start")),
            (false, ..) => Some(format!("{at_work} working")),
        }
    }

    pub fn active_and_attached(&self) -> bool {
        !self.independent && self.state.is_active()
    }

    /// Whether the task has ended and its result has yet to reach the parent.
    pub fn result_waits(&self) -> bool {
        self.return_pending && !self.state.is_active()
    }

    pub fn can_pause(&self) -> bool {
        self.active_and_attached() && !self.stopping
    }

    pub fn group_paused(&self) -> bool {
        self.pause.is_some_and(|pause| pause.state != PauseState::Released) && !self.group_stopped
    }

    pub fn pause_status(&self) -> Option<&'static str> {
        let pause = self.pause?;
        if self.independent || self.group_stopped {
            return None;
        }
        if !self.state.is_active() && !self.waiting && pause.state != PauseState::Waiting {
            return match (&self.state, pause.state) {
                (TaskState::Done, PauseState::Desktop) => Some("Done · Answer on the desktop"),
                (TaskState::Done, PauseState::Finishing) => Some("Done · Finishing an operation"),
                (TaskState::Done, PauseState::Unsupported) => Some("Done · This turn can’t pause"),
                (TaskState::Failed, PauseState::Desktop) => Some("Failed · Answer on the desktop"),
                (TaskState::Failed, PauseState::Finishing) => Some("Failed · Finishing an operation"),
                (TaskState::Failed, PauseState::Unsupported) => Some("Failed · This turn can’t pause"),
                (TaskState::Interrupted, PauseState::Desktop) => Some("Interrupted · Answer on the desktop"),
                (TaskState::Interrupted, PauseState::Finishing) => Some("Interrupted · Finishing an operation"),
                (TaskState::Interrupted, PauseState::Unsupported) => Some("Interrupted · This turn can’t pause"),
                _ => None,
            };
        }
        match pause.state {
            PauseState::Paused => Some("Paused"),
            PauseState::Waiting if pause.inherited => Some("Paused · Resume the parent group to answer"),
            PauseState::Waiting => Some("Paused · Resume the group to answer"),
            PauseState::Finishing if self.waiting && pause.inherited => {
                Some("Finishing an operation · Resume the parent group to answer")
            }
            PauseState::Finishing if self.waiting => Some("Finishing an operation · Resume the group to answer"),
            PauseState::Finishing => Some("Finishing an operation · Can’t pause mid-turn"),
            PauseState::Desktop => Some("This turn can’t pause · Answer on the desktop"),
            PauseState::Unsupported if self.waiting && pause.inherited => {
                Some("This turn can’t pause · Resume the parent group to answer")
            }
            PauseState::Unsupported if self.waiting => Some("This turn can’t pause · Resume the group to answer"),
            PauseState::Unsupported => Some("This turn can’t pause"),
            PauseState::Released => None,
        }
    }

    pub fn group_action<'a>(tasks: impl IntoIterator<Item = &'a Self>) -> Option<GroupAction> {
        let mut members = tasks.into_iter();
        let first = members.next()?;
        let mut pausable = false;
        for task in std::iter::once(first).chain(members) {
            if task.group != first.group
                || matches!(task.fleet.as_deref(), Some(super::FleetTaskView::Incoming { .. }))
                || task.group_stopped
                || task.pause.is_some_and(|pause| pause.inherited)
                || task.group_paused() != first.group_paused()
                || task.pause.map(|p| p.revision) != first.pause.map(|p| p.revision)
            {
                return None;
            }
            pausable |= task.can_pause();
        }
        if first.group_paused() {
            Some(GroupAction::Resume)
        } else {
            pausable.then_some(GroupAction::Pause)
        }
    }

    pub fn can_stop_group(&self) -> bool {
        !self.group_stopped
            && (self.group_work_pending
                || self.active_and_attached()
                || self.group_paused()
                || self.return_pending
                || self.recovery.is_some_and(|r| r.state.held()))
    }

    /// The local threads where a person can send or confirm this branch's Stops.
    pub fn pending_stop_threads<'a>(&'a self, parent: &'a str) -> impl Iterator<Item = &'a str> {
        let direct =
            self.fleet.as_deref().and_then(super::FleetTaskView::status) == Some(super::FleetTaskState::Stopping);
        direct
            .then_some(parent)
            .into_iter()
            .chain(
                self.delegates
                    .iter()
                    .flat_map(|d| d.pending_stops.iter().map(String::as_str)),
            )
            .filter(|_| !self.independent)
    }

    pub fn return_hold(tasks: &[Self]) -> Option<&'static str> {
        tasks
            .iter()
            .find_map(|task| task.recovery?.return_hold)
            .map(super::GoalHold::reason)
    }

    pub fn group_status(tasks: &[Self]) -> Option<&'static str> {
        let attached = tasks.iter().any(Self::active_and_attached);
        if tasks.iter().any(|task| task.group_stopped) || attached && !tasks.iter().any(Self::can_pause) {
            if tasks.iter().any(|task| {
                task.fleet.as_deref().and_then(super::FleetTaskView::status)
                    == Some(super::FleetTaskState::OutcomeUnknown)
                    || !task.independent && task.delegates.as_ref().is_some_and(|d| d.stop_unconfirmed)
            }) {
                Some("Stop unconfirmed")
            } else if attached
                || tasks.iter().any(|task| {
                    !task.independent && task.delegates.as_ref().is_some_and(|d| !d.pending_stops.is_empty())
                })
            {
                Some("Stopping group")
            } else {
                Some("Group stopped")
            }
        } else if tasks.iter().any(Self::group_paused) {
            if tasks.iter().any(|task| task.pause.is_some_and(|p| p.inherited)) {
                Some("Paused by a parent group")
            } else if tasks.iter().any(|task| {
                if !task.active_and_attached() {
                    return task.pause_status().is_some() && task.pause.is_some_and(|p| p.state != PauseState::Waiting);
                }
                task.delegates.as_ref().is_some_and(|delegates| delegates.working > 0)
                    || task.pause.is_some_and(|p| {
                        matches!(
                            p.state,
                            PauseState::Finishing | PauseState::Desktop | PauseState::Unsupported
                        )
                    })
            }) {
                Some("New starts paused")
            } else {
                Some("Group paused")
            }
        } else {
            tasks
                .iter()
                .any(|task| task.result_waits() || !attached && task.return_pending)
                .then_some("Return pending")
        }
    }

    /// Where the reports of a whole group stand, when that is the same for
    /// every task. Otherwise each task says it for itself.
    pub fn group_recovery(tasks: &[Self]) -> Option<RecoveryState> {
        let mut states = tasks.iter().map(|task| {
            task.recovery
                .map(|r| if r.state.held() { RecoveryState::Held } else { r.state })
        });
        let first = states.next()??;
        states.all(|state| state == Some(first)).then_some(first)
    }

    /// What this task says about its own report beside what its group says.
    /// A task that still works has no report to speak of.
    pub fn own_recovery(&self, group: Option<RecoveryState>) -> Option<RecoveryState> {
        let too_early =
            |state| self.state.is_active() && matches!(state, RecoveryState::Returning | RecoveryState::Held);
        self.recovery
            .map(|r| r.state)
            .filter(|state| group != Some(*state) && !too_early(*state))
    }

    /// When a parent that waits hears of a group's results, while the choice
    /// still matters.
    pub fn report_choice(tasks: &[Self]) -> Option<&'static str> {
        let first = tasks.first()?;
        if tasks.len() < 2
            || first.group_stopped
            || first.group_paused()
            || !tasks.iter().any(|task| task.state.is_active())
        {
            return None;
        }
        match first.report {
            TaskReport::Each => Some("Reports each result"),
            TaskReport::Group => Some("Reports when all finish"),
            TaskReport::Other(_) => None,
        }
    }

    pub fn active_groups(tasks: &[Self]) -> impl Iterator<Item = &Self> {
        tasks
            .chunk_by(|a, b| a.group == b.group)
            .filter(|group| group.iter().any(|task| task.state.is_active()))
            .flatten()
    }

    pub fn supersedes(&self, previous: &Self) -> bool {
        let notice = self.fleet.as_deref().and_then(super::FleetTaskView::notice);
        let prior_notice = previous.fleet.as_deref().and_then(super::FleetTaskView::notice);
        let detached = self.independent != previous.independent
            && matches!(previous.fleet.as_deref(), Some(super::FleetTaskView::Outgoing { .. }));
        let changed_result = !previous.state.is_active() && (notice != prior_notice || detached);
        let revision = self.recovery.map_or(0, |r| r.revision);
        let before = previous.recovery.map_or(0, |r| r.revision);
        let pending = |task: &Self| task.delegates.as_ref().map_or(0, |d| d.pending_stops.len());
        let unknown = |task: &Self| task.delegates.as_ref().is_some_and(|d| d.stop_unconfirmed);
        let stop_revision = |task: &Self| task.delegates.as_ref().map_or(0, |d| d.stop_revision);
        let new_stop = stop_revision(self) > stop_revision(previous);
        let stop_changed = new_stop || pending(self) < pending(previous) || unknown(self) && !unknown(previous);
        if !previous.state.is_active()
            && (pending(self) > pending(previous)
                && !new_stop
                && self.group_stopped == previous.group_stopped
                && revision == before
                || !unknown(self) && unknown(previous))
            && !self.independent
            && self.child.is_some()
            && self.state == previous.state
        {
            return false;
        }
        if notice.is_some_and(|notice| self.excerpt.as_deref() != Some(notice.text()))
            || changed_result
                && (notice == prior_notice && self.excerpt != previous.excerpt
                    || !self
                        .fleet
                        .as_deref()
                        .zip(previous.fleet.as_deref())
                        .is_some_and(|(new, old)| new.advances_result(old)))
        {
            return false;
        }
        let decision = self.alternative().map(|version| version.decision);
        let prior_decision = previous.alternative().map(|version| version.decision);
        let removed = self.made_copy().is_some_and(|copy| copy.copy_removed);
        let was_removed = previous.made_copy().is_some_and(|copy| copy.copy_removed);
        let messages = self.discussion.as_ref().map(|d| d.revision);
        let prior_messages = previous.discussion.as_ref().map(|d| d.revision);
        let arrival = self.recovery.and_then(|r| r.state.arrival());
        let prior_arrival = previous.recovery.and_then(|r| r.state.arrival());
        let next_turn = previous
            .child
            .as_ref()
            .zip(self.child.as_ref())
            .is_some_and(|(old, new)| old.thread == new.thread && old.turn < new.turn);
        let went_on = previous.state.is_active() && next_turn;
        let resumed = revision > before
            && !previous.group_stopped
            && !previous.return_pending
            && previous.state == TaskState::Interrupted
            && previous
                .recovery
                .is_some_and(|r| matches!(r.state, RecoveryState::Unsent | RecoveryState::Uncertain))
            && !previous.independent
            && next_turn;
        let pause = self.pause.map(|p| p.revision);
        let prior_pause = previous.pause.map(|p| p.revision);
        self.id == previous.id
            && pause >= prior_pause
            && stop_revision(self) >= stop_revision(previous)
            && self.system_copy.as_ref().map(|copy| copy.revision)
                >= previous.system_copy.as_ref().map(|copy| copy.revision)
            && decision >= prior_decision
            && revision >= before
            && (revision > before || arrival >= prior_arrival)
            && messages >= prior_messages
            && self.group == previous.group
            && self.turn == previous.turn
            && self.position == previous.position
            && self != previous
            && (!was_removed || removed)
            && (!removed
                || !self.state.is_active()
                    && self
                        .made_copy()
                        .zip(previous.made_copy())
                        .is_none_or(|(now, old)| now.copy_id == old.copy_id))
            && (!previous.group_stopped || self.group_stopped)
            && (!previous.stopping || self.stopping || !self.state.is_active())
            && !(self.group_stopped && (self.return_pending || self.group_work_pending))
            && (self.child.is_none() || self.child == previous.child || resumed || went_on || previous.waits_to_start())
            && (!previous.independent || self.independent || self.child.is_none())
            && (previous.waits_to_start() || !self.waits_to_start())
            && if previous.state.is_active() {
                !(previous.state == TaskState::Working && self.state == TaskState::Starting)
                    && !(self.state.is_active() && TaskRetry::goes_back(previous.retry.as_ref(), self.retry.as_ref()))
            } else {
                resumed
                    || self.state == previous.state
                        && (revision > before
                            || changed_result
                            || pause > prior_pause
                            || self.pause_status() != previous.pause_status()
                            || stop_changed
                            || removed != was_removed
                            || decision > prior_decision
                            || messages > prior_messages
                            || self.group_stopped != previous.group_stopped
                            || self.group_work_pending != previous.group_work_pending
                            || self.return_pending != previous.return_pending
                            || arrival > prior_arrival
                            || self.changes != previous.changes
                            || self.system_copy != previous.system_copy
                            || self.overlaps != previous.overlaps
                            || self.mode != previous.mode
                            || self.recovery.is_some_and(|r| r.state.held())
                                && previous.recovery.is_some_and(|r| r.state.held())
                                && self.recovery.and_then(|r| r.return_hold)
                                    != previous.recovery.and_then(|r| r.return_hold)
                            || previous.recovery.is_none() && self.recovery.is_some_and(|r| r.state.held())
                            || previous.recovery.is_some_and(|r| r.state.held())
                                && !self.recovery.is_some_and(|r| r.state.held())
                            || previous.child.is_some()
                                && (self.child.is_none() || (self.independent && !previous.independent)))
            }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskHistory {
    pub thread: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<TaskParent>,
    pub tasks: Vec<TaskSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_activity: Option<ParentActivity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<u64>,
}

/// The thread that sent a message into another thread, retained with the
/// message so its source survives reconnects and deletion.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageSender {
    pub thread: String,
    pub title: String,
    pub turn: u64,
}

impl MessageSender {
    pub fn title_line(raw: &str) -> String {
        let line = raw
            .replace(super::UpdateProject::unsafe_character, " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if line.is_empty() {
            return "Untitled thread".to_owned();
        }
        if line.chars().nth(200).is_some() {
            let start = line.chars().take(199).collect::<String>();
            return format!("{}…", start.trim_end());
        }
        line
    }

    pub fn heading(&self) -> String {
        format!("From {}", Self::title_line(&self.title))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive: Option<String>,
    #[serde(flatten, with = "super::starts::summary_start")]
    pub start: ProjectStart,
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "ProjectIcon::is_folder")]
    pub icon: ProjectIcon,
    pub primary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub folder_identities: BTreeMap<String, DirectoryIdentity>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThreadEnding {
    Archive,
    Delete,
}

/// What an archive or a delete waits for: windows the thread opened that are
/// on the person's workspaces, and those it opened since. Nothing of the
/// thread changes until they are gone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowsClosing {
    /// Names what the person judges: how it ends, the thread or the project,
    /// and the windows still open. Another one when any of these changes.
    pub revision: String,
    pub end: ThreadEnding,
    /// The project that is being archived, when it is not the thread alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Up to three of the windows still open, each by its workspace,
    /// app and title.
    #[serde(default)]
    pub windows: Vec<String>,
    /// How many windows are still open. With none and not `paused`, it goes
    /// on once Fulcrum has answered that they are gone.
    #[serde(default)]
    pub count: usize,
    /// Whether the windows were asked to close. When they could not be, only
    /// the person closes them.
    #[serde(default)]
    pub asked: bool,
    /// Whether it no longer ends by itself once the windows are gone: the
    /// person closed what an app asked and kept its window, or the windows
    /// have been open for long. Only the person's answer ends it then, also
    /// once no window is left.
    #[serde(default, skip_serializing_if = "is_false")]
    pub paused: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectArchivePreview {
    pub project: String,
    pub name: String,
    pub primary: String,
    pub revision: String,
    pub threads: usize,
    pub attached: usize,
    pub working: usize,
    pub requests: usize,
    pub queued: usize,
    pub waits: usize,
    pub schedules: usize,
    #[serde(default)]
    pub session_jobs: usize,
    pub actions: usize,
    pub reports: usize,
    /// Windows of the member threads on the person's workspaces, which are
    /// asked to close before anything stops.
    #[serde(default)]
    pub windows: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attached_titles: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub working_titles: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub request_titles: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wait_names: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub schedule_names: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub window_names: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ForkMessage {
    Message,
    Steer(u32),
    Reply,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForkPoint {
    pub turn: u64,
    pub message: ForkMessage,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryLink {
    pub thread: String,
    pub project: Option<String>,
    pub point: Option<ForkPoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<HistoryPosition>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryPosition {
    pub offset: u64,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryPassage {
    pub offset: u64,
    pub text: String,
    pub bytes: u64,
}

impl HistoryLink {
    pub fn matches(&self, row: &ThreadSummary) -> bool {
        !row.archived && self.thread == row.thread && self.project == row.project
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryCursor {
    pub record: i64,
    pub part: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryQuery {
    pub request: u64,
    pub text: String,
    pub project: Option<String>,
    pub cursor: Option<HistoryCursor>,
}

impl HistoryQuery {
    pub const MAX_BYTES: usize = 512;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryMatch {
    pub link: HistoryLink,
    pub excerpt: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryPage {
    pub matches: Vec<HistoryMatch>,
    pub next: Option<HistoryCursor>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForkThread {
    pub thread: String,
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<ForkPoint>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub before: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForkOrigin {
    pub thread: String,
    pub point: ForkPoint,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub before: bool,
    #[serde(default)]
    pub native: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<String>,
}

impl ForkOrigin {
    /// Returns the number of turns inherited from the source thread when this fork was created.
    pub fn inherited_turns(&self) -> u64 {
        if self.before && self.point.message == ForkMessage::Message {
            self.point.turn.saturating_sub(1)
        } else {
            self.point.turn
        }
    }

    /// Returns whether this fork ends on a complete turn boundary eligible for native harness forking.
    pub fn at_turn_boundary(&self) -> bool {
        self.point.message == ForkMessage::Reply || (self.before && self.point.message == ForkMessage::Message)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum WorkingFolderIdentity {
    Registered(DirectoryIdentity),
    Alias(BTreeMap<String, DirectoryIdentity>),
}

impl ProjectSummary {
    pub fn conversation<'a>(&self, threads: &'a [ThreadSummary]) -> Option<&'a ThreadSummary> {
        threads
            .iter()
            .find(|row| row.conversation && row.project.as_ref() == Some(&self.id))
    }

    pub fn refresh_label(&mut self, saved: &[Self]) {
        if let Some(current) = saved.iter().find(|p| p.id == self.id) {
            self.name.clone_from(&current.name);
            self.icon.clone_from(&current.icon);
            self.pinned = current.pinned;
        }
    }

    /// Whether both keep their primary folder at the same path and in the same place.
    pub fn same_primary_folder(&self, other: &Self) -> bool {
        self.primary == other.primary
            && self.folder_identities.get(&self.primary) == other.folder_identities.get(&other.primary)
    }

    pub fn folder_identity(&self, cwd: &str) -> Option<WorkingFolderIdentity> {
        if let Some(identity) = self.folder_identities.get(cwd) {
            return Some(WorkingFolderIdentity::Registered(identity.clone()));
        }
        self.folder_identities.get(&self.primary)?;
        Some(WorkingFolderIdentity::Alias(self.folder_identities.clone()))
    }
}

/// One entry in a thread list or a list update.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadSummary {
    #[serde(default, skip_serializing_if = "is_false")]
    pub conversation: bool,
    #[serde(flatten)]
    pub copy: Option<Box<ThreadCopy>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reply: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork: Option<Box<ForkOrigin>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project_choices: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<Box<TaskParent>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<Box<SideOrigin>>,
    #[serde(default)]
    pub archived: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub moved_away: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub finished: bool,
    pub thread: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default)]
    pub started: i64,
    #[serde(default)]
    pub updated: i64,
    #[serde(default)]
    pub turns: u64,
    #[serde(default = "default_idle")]
    pub state: ThreadState,
    #[serde(default)]
    pub working: bool,
    #[serde(default)]
    pub waiting: bool,
    /// This thread owns a result that waits for the person to release it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub result_on_hold: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<PendingRequest>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub decisions: Vec<Decision>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub queued: bool,
    #[serde(default)]
    pub subagents: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// A turn of the thread ended since the person last looked at it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unread: bool,
    /// A Model is writing the thread's title.
    #[serde(default, skip_serializing_if = "is_false")]
    pub titling: bool,
    /// Archiving or deleting the thread waits for these windows to close.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closing: Option<Box<WindowsClosing>>,
}

impl ThreadSummary {
    pub fn held_decisions(&self) -> impl Iterator<Item = &Decision> {
        self.decisions.iter().filter(|d| {
            self.result_on_hold
                && !self.archived
                && self.closing.is_none()
                && d.link.thread == self.thread
                && d.link.target.held()
        })
    }

    /// Whether `thread` gave this one its work and still holds it.
    pub fn is_delegate_of(&self, thread: &str) -> bool {
        self.parent
            .as_ref()
            .is_some_and(|parent| !parent.independent && parent.thread == thread)
    }
}

/// One act on the wire (inside a turn, subagent, `act` event, or `subagent-act` event).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActWire {
    #[serde(rename = "act")]
    pub id: String,
    #[serde(default = "default_other")]
    pub kind: String,
    #[serde(default = "default_act_title")]
    pub title: String,
    #[serde(default = "default_pending")]
    pub state: ActState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated_image: Option<Box<super::GeneratedImageWire>>,
    /// The pictures the Agent looked at with this act, in the order it saw them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub viewed_images: Vec<super::ViewedImageWire>,
    /// How many bytes of the turn's answer had come when the act began: where
    /// in the answer it falls. A subagent's act counts what the subagent had
    /// answered, counting only its answer messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    /// Thread-wide chronological sequence number across top-level timeline items,
    /// or per-subagent sequence number on a subagent's own acts.
    #[serde(rename = "order", default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
}

/// One note on the wire.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteWire {
    #[serde(rename = "note")]
    pub id: String,
    pub text: String,
    /// Where in the turn Lever told the Agent this too. A note without it is
    /// for the person alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told: Option<NotePlace>,
    /// Whether it tells of work under way. Lever doesn't save such a note, and
    /// a `note-gone` event takes it away.
    #[serde(default, skip_serializing_if = "is_false")]
    pub progress: bool,
}

/// Where a note falls in a turn that was under way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotePlace {
    /// How many bytes of the turn's answer had come.
    pub at: u64,
    /// Thread-wide chronological sequence shared with acts, steers and tasks.
    pub order: u64,
}

/// One reasoning trace block on the wire (inside a turn).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThoughtWire {
    #[serde(rename = "thought")]
    pub id: String,
    #[serde(default)]
    pub text: String,
    /// How many bytes of the turn's answer had come when this reasoning block
    /// began: where in the turn it falls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    /// Thread-wide chronological sequence number across timeline items.
    #[serde(rename = "order", default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
}

/// One context compaction entry on the wire (inside a turn or `compaction` event).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionWire {
    #[serde(rename = "compaction")]
    pub id: String,
    pub state: CompactionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<i64>,
    /// How many bytes of the turn's answer had come when compaction began.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    /// Thread-wide chronological sequence number across timeline items.
    #[serde(rename = "order", default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
}

/// One answer choice offered by a permission request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestAnswer {
    pub answer: String,
    #[serde(default)]
    pub name: String,
}

impl RequestAnswer {
    /// The harness's name for the answer, or a plain one when it gave none.
    pub fn label(&self) -> String {
        if !self.name.trim().is_empty() {
            return self.name.trim().to_string();
        }
        answer_label(&self.answer).to_string()
    }
}

/// A plain name for an answer the harness did not name.
pub fn answer_label(answer: &str) -> &'static str {
    match answer {
        "once" => "Allow once",
        "always" => "Always allow",
        "no" => "Refuse",
        "never" => "Never allow",
        "reply" => "Answered",
        _ => "Answer",
    }
}

/// One selectable choice inside a harness question request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestQuestionOption {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

/// One question the harness asks the person as part of a `question` request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestQuestion {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub multi_select: bool,
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub options: Vec<RequestQuestionOption>,
    /// What the person answered, once the request is answered: the labels of
    /// the options chosen or the text typed, in full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
}

pub const MAX_SECRET_FIELD_BYTES: usize = 8192;
pub const MAX_SECRET_FIELDS: usize = 8;
pub const MAX_ATTACHED_SECRET_NAME_BYTES: usize = 64;
pub const SECRET_FILE_TTL_SECONDS: u64 = 24 * 60 * 60;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretField {
    pub name: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default = "super::serde_helpers::default_true")]
    pub secret: bool,
    #[serde(default)]
    pub optional: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretRequest {
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub fields: Vec<SecretField>,
    pub expires_at: i64,
    pub ttl_seconds: u64,
}

pub fn valid_attached_secret_name(name: &str) -> bool {
    (1..=MAX_ATTACHED_SECRET_NAME_BYTES).contains(&name.len())
        && name.trim() == name
        && name.chars().next().is_some_and(|c| c.is_alphanumeric() || c == '_')
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.'))
}

pub fn valid_secret_field(value: &str) -> bool {
    value.len() <= MAX_SECRET_FIELD_BYTES && !value.contains(['\r', '\n', '\0'])
}

/// The response field that carries the chosen thread's ID when the person
/// allows a [`ThreadRequest`].
pub const THREAD_CHOICE: &str = "thread";
/// The answer that ends the read access a [`ThreadRequest`] gave.
pub const TAKE_BACK: &str = "take-back";

/// One of the person's threads, as a request names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadChoice {
    #[serde(rename = "thread_id")]
    pub thread: String,
    pub title: String,
    /// The project's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

/// What a `request_thread` request shows the person besides the reason in its
/// title.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadRequest {
    /// The Agent's words for the thread it wants.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen: Option<ThreadChoice>,
    /// The Agent can read the chosen thread and the person can take it back.
    /// It says nothing once the turn that asked has ended.
    #[serde(default, skip_serializing_if = "is_false")]
    pub readable: bool,
}

/// A permission request on the wire (inside a turn or `request` event).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestWire {
    #[serde(rename = "request")]
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub act: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent: Option<String>,
    #[serde(default = "default_other")]
    pub kind: String,
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub answers: Vec<RequestAnswer>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub questions: Vec<RequestQuestion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<SecretRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<Box<ThreadRequest>>,
    /// The note a waiting `keep_note` request suggests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<Box<super::NoteDraft>>,
    #[serde(default = "default_request_waiting")]
    pub state: RequestState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
}

impl RequestWire {
    pub fn awaiting_private_delivery(&self) -> bool {
        self.kind == super::TOOL_REQUEST_SECRET
            && self.state == RequestState::Answered
            && matches!(self.answer.as_deref(), Some("submitted" | "delivering"))
    }

    pub fn secret_receipt(&self) -> &'static str {
        SecretRequest::receipt(self.answer.as_deref())
    }
}

impl SecretRequest {
    pub fn receipt(answer: Option<&str>) -> &'static str {
        match answer {
            Some("submitted" | "delivering") => "Submitted",
            Some("provided") => "Provided",
            Some("timed_out") => "Timed out",
            Some("declined") => "Declined",
            Some("stopped") => "Stopped",
            Some("archived") => "Archived",
            Some("deleted") => "Deleted",
            Some("restarted") => "Lever restarted",
            Some("access_changed") => "Access changed",
            Some("model_changed") => "Model changed",
            Some("session_changed") => "Session changed",
            Some("folder_changed") => "Folder changed",
            Some("goal_changed") => "Goal changed",
            Some("interrupted") => "Interrupted",
            Some("uncertain") => "Delivery unconfirmed",
            Some("undelivered") => "Couldn’t deliver input",
            Some("unavailable") => "Couldn’t save input",
            _ => "Withdrawn",
        }
    }
}

/// One message recorded inside a subagent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentMessage {
    pub role: String,
    pub text: String,
    /// Where the message begins among the subagent's messages and acts.
    #[serde(rename = "order", default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    /// The local videos `text` embeds, in order.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub videos: Vec<super::VideoWire>,
}

/// Controls the harness offers for a particular live run of one subagent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentControls {
    pub run: u64,
    pub stop: bool,
    pub steer: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopping: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl SubagentControls {
    pub fn stopping(run: u64) -> Self {
        Self {
            run,
            stop: false,
            steer: false,
            stopping: true,
            reason: Some("Waiting for this subagent to stop.".into()),
        }
    }

    pub fn stop_only(run: u64, reason: &str) -> Self {
        Self {
            run,
            stop: true,
            steer: false,
            stopping: false,
            reason: Some(reason.into()),
        }
    }
}

/// One subagent record on the wire (inside a resumed turn).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentWire {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controls: Option<SubagentControls>,
    #[serde(rename = "subagent")]
    pub id: String,
    #[serde(default = "default_subagent_title")]
    pub title: String,
    #[serde(default = "default_subagent_done")]
    pub state: SubagentState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<i64>,
    /// How many bytes of the turn's answer had come when this subagent began.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    /// Thread-wide chronological sequence number across timeline items.
    #[serde(rename = "order", default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub messages: Vec<SubagentMessage>,
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub acts: Vec<ActWire>,
}

/// Subagent status payload carried by a live `subagent` event (without
/// re-sending `messages` or `acts`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentEventWire {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controls: Option<SubagentControls>,
    #[serde(rename = "subagent")]
    pub id: String,
    #[serde(default = "default_subagent_title")]
    pub title: String,
    #[serde(default = "default_subagent_done")]
    pub state: SubagentState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<i64>,
    /// How many bytes of the turn's answer had come when this subagent began.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    /// Thread-wide chronological sequence number across timeline items.
    #[serde(rename = "order", default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub messages: Vec<SubagentMessage>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub acts: Vec<ActWire>,
}

/// Maximum number of images attached to one `send` request.
pub const MAX_SEND_IMAGES: usize = 6;
pub const MAX_ATTACHMENT_PNG_BYTES: usize = 2 * 1024 * 1024;

/// Maximum number of documents attached to one `send` request.
pub const MAX_SEND_DOCUMENTS: usize = 6;

/// Maximum byte size of a single attached document (25 MiB).
pub const MAX_DOCUMENT_BYTES: u64 = 25 * 1024 * 1024;

/// One image attached by the person to a `send` request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendImage {
    pub mime_type: String,
    pub data_base64: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// One local document attached by the person to a `send` request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendDocument {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// One persisted image attachment shown on a turn, steered message, or queued message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageAttachmentWire {
    pub id: String,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_base64: Option<String>,
}

/// One persisted document attachment shown on a turn, steered message, or queued message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentAttachmentWire {
    pub id: String,
    pub name: String,
    pub mime_type: String,
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// A queued message on the wire (inside a turn or `queued` event).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedWire {
    #[serde(rename = "queued")]
    pub id: String,
    pub text: String,
    pub state: QueuedState,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub images: Vec<ImageAttachmentWire>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub documents: Vec<DocumentAttachmentWire>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegate: Option<TurnDelegate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender: Option<MessageSender>,
}

/// A steered message on the wire (inside a turn or `steered` event).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SteerWire {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    #[serde(rename = "order", default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub shares: Vec<ShareAudit>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub images: Vec<ImageAttachmentWire>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub documents: Vec<DocumentAttachmentWire>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender: Option<MessageSender>,
}

/// What stands between the words before an act and the words after it in a
/// turn's answer: the break of a paragraph.
pub const ANSWER_BREAK: &str = "\n\n";

/// A text of a turn that a part of its record can carry cut short, and that
/// `read-text` reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TurnText {
    /// The person's message.
    Message,
    /// The turn's answer.
    Answer,
    /// The detail of one of the turn's acts, named by `act`.
    Act,
    /// One reasoning trace block of the turn, named by `thought`.
    Thought,
    /// One of a subagent's messages, named by `subagent` and its `index`.
    SubagentMessage,
    /// The detail of one of a subagent's acts, named by `subagent` and `act`.
    SubagentAct,
    /// A text a later Lever names.
    #[serde(other)]
    Other,
}

/// A text a part of a turn's record carries cut short: which it is, and how
/// many bytes long it is whole.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CutText {
    pub text: TurnText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub act: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thought: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<u64>,
    pub bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeSummary {
    pub files: u32,
    pub incomplete: bool,
    /// How many of the files changed while a related thread worked too, so
    /// that either may have changed them. A file only this turn's harness
    /// reported does not count.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub with_others: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChangeDetail {
    Text,
    Binary,
    Unavailable,
}

/// The whole diff of an empty file that was added or deleted.
pub const EMPTY_FILE_DIFF: &str = "Empty file";

/// How a diff ends when Lever kept only its start.
pub const TRUNCATED_DIFF: &str = "\n… Diff truncated\n";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedFile {
    pub path: String,
    pub kind: ChangeKind,
    pub detail: ChangeDetail,
}

/// One turn on the wire (inside a `resumed` or `turns` reply).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnWire {
    pub turn: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<ChangeSummary>,
    pub message: String,
    #[serde(default)]
    pub answer: String,
    /// The local videos `answer` embeds, in order.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub videos: Vec<super::VideoWire>,
    #[serde(default = "default_turn_done")]
    pub state: TurnState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<super::TurnFailure>,
    /// On a thread's newest turn alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<super::RetryOffer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<TurnOrigin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender: Option<MessageSender>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub shares: Vec<ShareAudit>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub images: Vec<ImageAttachmentWire>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub documents: Vec<DocumentAttachmentWire>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegate: Option<TurnDelegate>,
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub acts: Vec<ActWire>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub thoughts: Vec<ThoughtWire>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub compactions: Vec<CompactionWire>,
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub requests: Vec<RequestWire>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub share_requests: Vec<ShareRequestWire>,
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub notes: Vec<NoteWire>,
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub subagents: Vec<SubagentWire>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub tasks: Vec<TaskSummary>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub steered: Vec<SteerWire>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub queued: Vec<QueuedWire>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub cut: Vec<CutText>,
}

/// Which text of a turn: as a [`CutText`] or a `read-text` request names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextName<'a> {
    pub text: TurnText,
    pub act: Option<&'a str>,
    pub thought: Option<&'a str>,
    pub subagent: Option<&'a str>,
    pub index: Option<u64>,
}

impl CutText {
    /// The text this names.
    pub fn name(&self) -> TextName<'_> {
        TextName {
            text: self.text,
            act: self.act.as_deref(),
            thought: self.thought.as_deref(),
            subagent: self.subagent.as_deref(),
            index: self.index,
        }
    }
}

impl TurnWire {
    /// The text of this turn that `name` names.
    pub fn text(&self, name: TextName<'_>) -> Option<&str> {
        let subagent = || self.subagents.iter().find(|sub| Some(sub.id.as_str()) == name.subagent);
        match name.text {
            TurnText::Message => Some(&self.message),
            TurnText::Answer => Some(&self.answer),
            TurnText::Act => self
                .acts
                .iter()
                .find(|act| Some(act.id.as_str()) == name.act)?
                .detail
                .as_deref(),
            TurnText::Thought => self
                .thoughts
                .iter()
                .find(|thought| Some(thought.id.as_str()) == name.thought)
                .map(|thought| thought.text.as_str()),
            TurnText::SubagentMessage => subagent()?
                .messages
                .get(usize::try_from(name.index?).ok()?)
                .map(|message| message.text.as_str()),
            TurnText::SubagentAct => subagent()?
                .acts
                .iter()
                .find(|act| Some(act.id.as_str()) == name.act)?
                .detail
                .as_deref(),
            TurnText::Other => None,
        }
    }

    /// The text of this turn that `name` names, to change.
    pub fn text_mut(&mut self, name: TextName<'_>) -> Option<&mut String> {
        let subagent = self
            .subagents
            .iter_mut()
            .find(|sub| Some(sub.id.as_str()) == name.subagent);
        match name.text {
            TurnText::Message => Some(&mut self.message),
            TurnText::Answer => Some(&mut self.answer),
            TurnText::Act => self
                .acts
                .iter_mut()
                .find(|act| Some(act.id.as_str()) == name.act)?
                .detail
                .as_mut(),
            TurnText::Thought => self
                .thoughts
                .iter_mut()
                .find(|thought| Some(thought.id.as_str()) == name.thought)
                .map(|thought| &mut thought.text),
            TurnText::SubagentMessage => subagent?
                .messages
                .get_mut(usize::try_from(name.index?).ok()?)
                .map(|message| &mut message.text),
            TurnText::SubagentAct => subagent?
                .acts
                .iter_mut()
                .find(|act| Some(act.id.as_str()) == name.act)?
                .detail
                .as_mut(),
            TurnText::Other => None,
        }
    }
}

/// One subdirectory entry returned by `list-dirs`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirEntry {
    pub name: String,
    pub path: String,
}

/// Directory listing returned by `list-dirs`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirListing {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<DirectoryIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    pub path: String,
    pub home: String,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub entries: Vec<DirEntry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WaitDay {
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

impl WaitDay {
    pub const ALL: [Self; 7] = [
        Self::Monday,
        Self::Tuesday,
        Self::Wednesday,
        Self::Thursday,
        Self::Friday,
        Self::Saturday,
        Self::Sunday,
    ];

    fn short(self) -> &'static str {
        match self {
            Self::Monday => "Mon",
            Self::Tuesday => "Tue",
            Self::Wednesday => "Wed",
            Self::Thursday => "Thu",
            Self::Friday => "Fri",
            Self::Saturday => "Sat",
            Self::Sunday => "Sun",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitCalendar {
    pub hour: u8,
    pub minute: u8,
    pub weekdays: Vec<WaitDay>,
}

impl WaitCalendar {
    pub fn label(&self, format: crate::time_format::TimeFormat) -> String {
        let time = format.clock(self.hour.into(), self.minute.into(), None);
        if self.weekdays == WaitDay::ALL {
            format!("{time} every day")
        } else if self.weekdays == WaitDay::ALL[..5] {
            format!("{time} on weekdays")
        } else {
            let days = self.weekdays.iter().map(|day| day.short()).collect::<Vec<_>>();
            format!("{time} on {}", days.join(", "))
        }
    }
}

/// One Claude Code job in a thread's group. Times are seconds since 1970.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitJob {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends: Option<i64>,
}

/// One wait that outlasts its turn, in a `waits` reply
/// or a `wait` event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitWire {
    /// The unanswered turn the person chose to retry when the account resets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_turn: Option<u64>,
    /// Lever's ID for it, `w-...`.
    pub wait: String,
    pub thread: String,
    /// What it waits on: `window_opened`, `window_closed`, `process_exited`,
    /// `time`, or `session` for jobs that live only in the harness process.
    pub on: String,
    /// What it waits on, in words the person reads.
    pub what: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calendar: Option<WaitCalendar>,
    /// Jobs stopped together. A surface can render their times again when the clock format changes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jobs: Vec<WaitJob>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Whether it waits again after its turn starts.
    #[serde(default)]
    pub repeat: bool,
    /// Why it is held, when it is: `stop`, `goal`, `too-often`, or `passed` (it was
    /// for once, and what it waited for came while a Stop held it: it comes
    /// never, and is kept until it is ended).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<String>,
    /// For a wait on the clock, when it next comes, in seconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<i64>,
    /// When it was set, in seconds since 1970.
    #[serde(default)]
    pub set: i64,
    /// How many turns it has started.
    #[serde(default)]
    pub turns: u64,
    /// Its event came. The turn awaits a free thread and any remaining delay.
    #[serde(default, skip_serializing_if = "is_false")]
    pub came: bool,
}

impl WaitWire {
    /// What Stop affects when a group of session jobs is visible.
    pub const JOB_NOTICE: &str = "Stop or restart ends all Claude Code jobs in this thread.";

    /// Why a thread with session jobs must stay on its harness.
    pub const SESSION_MOVE: &str =
        "Stop the Claude Code jobs in this thread or wait for them to finish before changing harnesses.";

    /// What to do with a scheduled retry held by Stop.
    pub const STOPPED_RETRY: &str =
        "Stop is holding this retry. A new message cancels it. Cancel it to choose the reset time again.";

    /// Why the waits in this thread rule out a move to another harness.
    pub fn move_restriction(waits: &[Self], thread: &str) -> Option<&'static str> {
        waits
            .iter()
            .any(|wait| wait.thread == thread && wait.on == "session")
            .then_some(Self::SESSION_MOVE)
    }

    /// The saved note or the group's jobs with times in the person's clock format.
    pub fn display_note(&self, when: impl Fn(i64) -> String) -> Option<String> {
        if self.jobs.is_empty() {
            return self.note.clone();
        }
        Some(format!("{}\n{}", Self::JOB_NOTICE, self.display_jobs(when)))
    }

    /// The jobs for a surface that already shows the scope of Stop.
    pub fn display_jobs(&self, when: impl Fn(i64) -> String) -> String {
        use std::fmt::Write;
        let mut note = String::new();
        for job in &self.jobs {
            if !note.is_empty() {
                note.push('\n');
            }
            note.push_str(&job.label);
            if let Some(next) = job.next {
                let _ = write!(note, " · Next {}", when(next));
            }
            if let Some(ends) = job.ends {
                let _ = write!(note, " · Ends {}", when(ends));
            }
        }
        note
    }
}

/// One recorded move of a thread from one harness instance to another.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadMoveWire {
    pub turn: u64,
    pub from_instance: String,
    #[serde(default)]
    pub from_harness_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_kind: Option<HarnessKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_accent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_model: Option<String>,
    pub to_instance: String,
    #[serde(default)]
    pub to_harness_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_kind: Option<HarnessKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_accent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_changed_to: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub failed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A cross-harness move chosen between turns that commits when the next turn starts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingMoveWire {
    pub from_instance: String,
    #[serde(default)]
    pub from_harness_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_kind: Option<HarnessKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_accent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_model: Option<String>,
    pub to_instance: String,
    #[serde(default)]
    pub to_harness_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_kind: Option<HarnessKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_accent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_changed_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pre_pending_mode: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptSuggestion {
    pub turn: u64,
    pub text: String,
}

/// Full payload of a `resumed` reply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumedWire {
    /// The harness has session history that Lever still needs to read.
    #[serde(default, skip_serializing_if = "is_false")]
    pub needs_history: bool,
    /// The turn that continued after a higher-numbered report, even if both have ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_turn: Option<u64>,
    #[serde(flatten)]
    pub copy: Option<Box<ThreadCopy>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork: Option<Box<ForkOrigin>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<PromptSuggestion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<Box<TaskParent>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<Box<SideOrigin>>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub earlier_tasks: Vec<TaskSummary>,
    pub thread: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_instance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_name: Option<String>,
    #[serde(default)]
    pub started: i64,
    #[serde(default)]
    pub updated: i64,
    #[serde(default)]
    pub working: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_source: Option<super::AccessSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The switches the person chose for this thread, or its harness reported
    /// on.
    #[serde(default, skip_serializing_if = "Switches::is_empty")]
    pub switches: Switches,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_move: Option<PendingMoveWire>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub moves: Vec<ThreadMoveWire>,
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub turns: Vec<TurnWire>,
    /// The `seq` of the last event Lever sent of any thread before this
    /// reply.
    #[serde(default)]
    pub seq: u64,
    /// Turns older than the first of `turns` are left for `read-turns`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub more: bool,
}

impl ResumedWire {
    /// The current turn, if its part of the record has been read.
    pub fn current(&self) -> Option<&TurnWire> {
        if let Some(number) = self.current_turn {
            return self.turns.iter().rev().find(|turn| turn.turn == number);
        }
        self.turns
            .iter()
            .rev()
            .find(|turn| turn.state == TurnState::Working)
            .or_else(|| {
                self.turns
                    .iter()
                    .rev()
                    .find(|turn| turn.origin != Some(TurnOrigin::Harness))
                    .filter(|turn| turn.retry.is_some())
            })
            .or_else(|| self.turns.last())
    }
}

/// Full payload of a `turns` reply: a part of a thread's record older than
/// the turns its client holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnsWire {
    pub thread: String,
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub turns: Vec<TurnWire>,
    #[serde(default)]
    pub seq: u64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub more: bool,
}

/// Full payload of a `text` reply: a slice of one of a turn's texts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextSliceWire {
    pub thread: String,
    pub turn: u64,
    pub text: TurnText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub act: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thought: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<u64>,
    /// Where the slice begins, in bytes, and how long the text is whole.
    pub offset: u64,
    pub bytes: u64,
    pub slice: String,
}

#[cfg(kani)]
mod proofs {
    use super::*;

    fn member(outcome: u8, revision: u64, stopped: bool) -> TaskSummary {
        let state = match outcome {
            0 => TaskState::Starting,
            1 => TaskState::Working,
            2 => TaskState::Done,
            3 => TaskState::Failed,
            4 => TaskState::Stopped,
            5 => TaskState::Interrupted,
            6 => TaskState::Refused,
            _ => TaskState::Other(String::new()),
        };
        TaskSummary {
            role: None,
            system_copy: None,
            fleet: None,
            access: DelegateAccess::Commands,
            mode: String::new(),
            why: None,
            copy: None,
            changes: None,
            discussion: Some(Box::new(TaskDiscussion {
                revision,
                ..TaskDiscussion::default()
            })),
            recovery: None,
            retry: None,
            waiting: false,
            delegates: None,
            independent: false,
            id: String::new(),
            group: String::new(),
            group_stopped: stopped,
            group_work_pending: false,
            stopping: false,
            pause: None,
            return_pending: false,
            report: TaskReport::Group,
            group_purpose: None,
            purpose: None,
            turn: 1,
            position: 0,
            ended: (!state.is_active()).then_some(2),
            state,
            instance: String::new(),
            model: String::new(),
            effort: None,
            child: None,
            started: 1,
            error: None,
            activity: None,
            progress_turn: None,
            prompt_may_have_been_sent: None,
            excerpt: None,
            at: None,
            seq: None,
            overlaps: Vec::new(),
            after: Vec::new(),
            project_limit: None,
            needs: None,
        }
    }

    /// For every local task state without a pause or recovery, Stop is
    /// available exactly for attached active work, a pending group report
    /// or other attached work. A recorded group Stop always takes priority.
    /// Unwind 3 covers empty strings and lists.
    #[kani::proof]
    #[kani::unwind(3)]
    fn a_suppressed_report_can_leave_work_to_stop() {
        let mut task = member(kani::any(), 0, kani::any());
        task.independent = kani::any();
        task.return_pending = kani::any();
        task.group_work_pending = kani::any();
        let active = matches!(task.state, TaskState::Starting | TaskState::Working) && !task.independent;
        let pending = active || task.return_pending || task.group_work_pending;
        assert_eq!(task.can_stop_group(), pending && !task.group_stopped);
    }

    /// For all access pairs, independent flags, child presence and combinations
    /// of matching identifiers, only the current attached desktop assignment
    /// matches. One-byte names represent equal and unequal IDs. Unwind 3
    /// covers their comparisons.
    #[kani::proof]
    #[kani::unwind(3)]
    fn workspace_access_requires_the_current_assignment_and_its_owner() {
        let mut task = member(2, 0, false);
        let access = |index: u8| DelegateAccess::ALL[usize::from(index & 3)];
        let (given, current): (u8, u8) = kani::any();
        task.access = access(given);
        task.independent = kani::any();
        task.id = "t".into();
        task.group = "g".into();
        let (child, parent, owner, id, group, turn): (bool, bool, bool, bool, bool, bool) = kani::any();
        task.child = child.then(|| TaskChild {
            thread: "c".into(),
            turn: 1,
        });
        let link = TaskParent {
            system_copy: None,
            fleet: None,
            access: access(current),
            mode: String::new(),
            independent: kani::any(),
            activity: None,
            thread: if parent { "p" } else { "x" }.into(),
            turn: if turn { 1 } else { 2 },
            group: if group { "g" } else { "y" }.into(),
            task: if id { "t" } else { "z" }.into(),
        };
        let expected = task.access == DelegateAccess::Parent
            && link.access == DelegateAccess::Parent
            && !task.independent
            && !link.independent
            && child
            && parent
            && owner
            && id
            && group
            && turn;
        assert_eq!(
            task.matches_workspace_owner("p", if owner { "c" } else { "w" }, &link),
            expected
        );
    }

    /// Across all task states, Stop flags and delegate revisions, accepting
    /// an update never lowers the recorded Stop revision. The task IDs are
    /// fixed. Unwind 3 covers comparisons of empty lists and strings.
    #[kani::proof]
    #[kani::unwind(3)]
    fn accepted_updates_never_lose_a_paired_stop_revision() {
        let update = || {
            let mut task = member(kani::any(), 0, kani::any());
            let revision = kani::any();
            let present = kani::any::<bool>();
            task.delegates = present.then(|| TaskDelegates {
                stop_revision: revision,
                stop_unconfirmed: kani::any(),
                ..TaskDelegates::default()
            });
            let pause = kani::any::<Option<u64>>();
            task.pause = pause.map(|revision| TaskPause {
                revision,
                state: if kani::any() {
                    PauseState::Paused
                } else {
                    PauseState::Released
                },
                inherited: kani::any(),
            });
            (task, if present { revision } else { 0 }, pause)
        };
        let (before, old, prior_pause) = update();
        let (after, new, pause) = update();
        assert!(!after.supersedes(&before) || new >= old && pause >= prior_pause);
    }

    /// For every task state and one unknown state, a copy-only removal
    /// takes effect exactly when the task has ended. A subsequent update
    /// missing the removal cannot take effect, for any new state, Stop
    /// flag or discussion revision. The task and copy IDs are fixed and
    /// strings and lists are empty. Unwind 3 covers their comparisons.
    #[kani::proof]
    #[kani::unwind(3)]
    fn removal_is_visible_and_a_stale_update_never_restores_the_copy() {
        let copy = |copy_removed| {
            Box::new(TaskCopy {
                alternative: None,
                preparing: false,
                made: Some(ThreadCopy {
                    copy_id: String::new(),
                    copy_path: String::new(),
                    copy_recovery: None,
                    copy_source: String::new(),
                    copy_branch: None,
                    copy_removed,
                }),
                why: None,
                left_out: Vec::new(),
            })
        };
        let state = kani::any();
        let mut before = member(state, 0, false);
        before.copy = Some(copy(false));
        let mut removed = member(state, 0, false);
        removed.copy = Some(copy(true));
        assert!(removed.supersedes(&before) == !before.state.is_active());
        let mut late = member(kani::any(), kani::any(), kani::any());
        late.copy = kani::any::<bool>().then(|| copy(false));
        assert!(!late.supersedes(&removed));
    }

    /// For one assignment in any task state, a decision alone updates the
    /// row exactly when its revision increases. A stale decision never
    /// replaces a later one, even with a new discussion revision. Other
    /// metadata is fixed. Unwind 3 covers empty strings and lists.
    #[kani::proof]
    #[kani::unwind(3)]
    fn a_late_task_event_never_reverses_the_choice_of_versions() {
        let state = kani::any();
        let row = |decision, messages| {
            let mut row = member(state, messages, false);
            row.copy = Some(Box::new(TaskCopy {
                preparing: false,
                alternative: Some(Box::new(crate::lever::Alternative {
                    project: String::new(),
                    source_identity: String::new(),
                    working_identity: String::new(),
                    basis: String::new(),
                    observed: 0,
                    source_revision: None,
                    start_revision: None,
                    decision,
                    chosen: None,
                })),
                made: None,
                why: None,
                left_out: Vec::new(),
            }));
            row
        };
        let before = kani::any();
        let after = kani::any();
        let old = row(before, 0);
        let new = row(after, 0);
        assert!(new.supersedes(&old) == (after > before));
        if after < before {
            assert!(!row(after, kani::any()).supersedes(&old));
        }
    }

    /// For the same task and outcome, an update advances the discussion or
    /// sets Stop, never reversing either. Covers every pair of u64 revisions
    /// and Stop flags, all task states and one unknown state. Message lists
    /// and strings are empty and other metadata is fixed. Unwind 3 covers
    /// comparisons of these empty collections. No assumptions or stubs.
    #[kani::proof]
    #[kani::unwind(3)]
    fn discussion_updates_never_undo_stop_or_restore_an_older_record() {
        let state = kani::any();
        let before: u64 = kani::any();
        let after: u64 = kani::any();
        let stopped: bool = kani::any();
        let stop: bool = kani::any();
        let old = member(state, before, stopped);
        let update = member(state, after, stop);
        let expected = match (stopped, stop) {
            (true, false) => false,
            (false, true) => after >= before,
            _ => after > before,
        };
        assert!(update.supersedes(&old) == expected);
    }

    /// A row that keeps its child never goes back to an earlier turn of it,
    /// and its turn moves forward only while the task is unfinished. Covers
    /// every pair of u64 turns, all task states and one unknown state on both
    /// sides. Discussion revisions, strings and other metadata are fixed, and
    /// there is no recovery. Unwind 3 covers comparisons of the empty
    /// collections. No assumptions or stubs.
    #[kani::proof]
    #[kani::unwind(3)]
    fn an_accepted_update_never_has_an_earlier_child_turn() {
        let at = |state, turn| TaskSummary {
            child: Some(TaskChild {
                thread: String::new(),
                turn,
            }),
            ..member(state, 0, false)
        };
        let before: u64 = kani::any();
        let after: u64 = kani::any();
        let old = at(kani::any(), before);
        let update = at(kani::any(), after);
        if update.supersedes(&old) {
            assert!(after >= before);
            assert!(after == before || old.state.is_active());
        }
    }
}
