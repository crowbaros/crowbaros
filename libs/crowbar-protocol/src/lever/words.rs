// SPDX-License-Identifier: MIT

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

macro_rules! wire_word {
    (
        $(#[$meta:meta])*
        $name:ident { $( $(#[$variant_meta:meta])* $variant:ident => $word:literal ),+ $(,)? }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash)]
        pub enum $name {
            $( $(#[$variant_meta])* $variant, )+
            /// A word this build does not know, kept as it came. Read a word
            /// with `From`, which never puts a known word here.
            Other(String),
        }

        impl $name {
            /// Every word this build knows, in the order they are declared.
            pub const KNOWN: &'static [Self] = &[ $( Self::$variant, )+ ];

            /// The word as it is on the wire.
            pub fn as_str(&self) -> &str {
                match self {
                    $( Self::$variant => $word, )+
                    Self::Other(word) => word,
                }
            }
        }

        impl From<&str> for $name {
            fn from(word: &str) -> Self {
                match word {
                    $( $word => Self::$variant, )+
                    _ => Self::Other(word.to_string()),
                }
            }
        }

        impl From<String> for $name {
            fn from(word: String) -> Self {
                match word.as_str() {
                    $( $word => Self::$variant, )+
                    _ => Self::Other(word),
                }
            }
        }

        impl From<$name> for String {
            fn from(word: $name) -> Self {
                match word {
                    $name::Other(word) => word,
                    known => known.as_str().to_string(),
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.as_str())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                String::deserialize(deserializer).map(Self::from)
            }
        }
    };
}

wire_word! {
    GoalState {
        Open => "open",
        Finished => "finished",
        Stopped => "stopped",
        AwaitingReview => "awaiting-review",
    }
}

wire_word! {
    GoalContinuationState {
        Waiting => "waiting",
        Pending => "pending",
        Held => "held",
        Blocked => "blocked",
        Returned => "returned",
    }
}

wire_word! {
    GoalActor {
        Drawer => "drawer",
        Terminal => "terminal",
        Agent => "agent",
    }
}

wire_word! {
    GoalChangeKind {
        Add => "add",
        Edit => "edit",
        Correct => "correct",
        Finish => "finish",
        Reopen => "reopen",
        Stop => "stop",
        Resume => "resume",
    }
}

wire_word! {
    #[derive(Default)]
    ProjectIcon {
        #[default]
        Folder => "folder",
        Pencil => "pencil",
        Image => "image",
        Terminal => "terminal",
        File => "file",
    }
}

impl ProjectIcon {
    pub(super) fn is_folder(&self) -> bool {
        matches!(self, Self::Folder)
    }
}

wire_word! {
    /// Why Lever closed a connection whose peer did nothing wrong: the `why`
    /// of a `closed` event.
    ClosedWhy {
        /// The peer let more events wait than Lever keeps for it.
        FellBehind => "fell-behind",
    }
}

wire_word! {
    /// Why Lever refused a request: the `code` of an `error` or
    /// `thread-refused` reply.
    ErrorCode {
        AlreadyExists => "already-exists",
        Cancelled => "cancelled",
        ConfirmArchiveDelete => "confirm-archive-delete",
        /// What a refusal that names no code is read as.
        Error => "error",
        HarnessError => "harness-error",
        InstanceOff => "instance-off",
        InstanceRemoved => "instance-removed",
        InvalidAnswer => "invalid-answer",
        InvalidEffort => "invalid-effort",
        InvalidMode => "invalid-mode",
        InvalidModel => "invalid-model",
        InvalidRequest => "invalid-request",
        InvalidSwitch => "invalid-switch",
        KeyringError => "keyring-error",
        Locked => "locked",
        /// Sending a message again may repeat work, and the person has yet to
        /// choose that.
        MayRepeat => "may-repeat",
        NeedsHistory => "needs-history",
        NoHarness => "no-harness",
        NoInstance => "no-instance",
        NoModel => "no-model",
        NoQueued => "no-queued",
        NoRequest => "no-request",
        NoThread => "no-thread",
        NoWait => "no-wait",
        NotInstalled => "not-installed",
        NotShared => "not-shared",
        /// The project changed after the caller read it. Read it again.
        ProjectChanged => "project-changed",
        ProjectError => "project-error",
        Refused => "refused",
        SettingsError => "settings-error",
        ShareFailed => "share-failed",
        StorageError => "storage-error",
        SubagentAsks => "subagent-asks",
        Unauthorized => "unauthorized",
        Unsupported => "unsupported",
        UnsupportedVersion => "unsupported-version",
        Working => "working",
    }
}

wire_word! {
    /// What began a turn that the person's own message did not: the `origin`
    /// of a turn and of its `message` event. A turn the person began has none.
    TurnOrigin {
        /// The harness began the turn itself, as when a subagent's report
        /// wakes its thread.
        Harness => "harness",
        /// A wait the thread set came.
        Wait => "wait",
        Launch => "launch",
        TaskResult => "task-result",
        /// A task the thread's parent gave it.
        Assignment => "assignment",
        /// The person answered a private request after its tool call returned.
        PrivateInput => "private-input",
    }
}

wire_word! {
    /// Which results wake a parent that waits for the tasks it gave together.
    #[derive(Default)]
    TaskReport {
        /// Each result, as its task ends.
        Each => "each",
        /// One report, once every task has ended.
        #[default]
        Group => "group",
    }
}

wire_word! {
    ProjectLimitSource {
        Project => "project",
        Default => "default",
        Unavailable => "unavailable",
    }
}

wire_word! {
    /// What only the person can do to let a task start whose prerequisites
    /// have succeeded: the `needs` of a task.
    StartNeed {
        /// Write to the parent, which confirms its access or lifts a Stop.
        Message => "message",
        /// Finish or cancel the parent's move to another harness.
        Move => "move",
        /// Unlock the keyring that holds the harness's sign-in.
        Unlock => "unlock",
        /// Decide about the parent's own task, which ended early, or about the
        /// group.
        Decision => "decision",
    }
}

impl StartNeed {
    /// What to tell the person beside the parent thread. None for a word this
    /// build does not know.
    pub fn sentence(&self) -> Option<&'static str> {
        match self {
            Self::Message => Some("Write to this thread to go on."),
            Self::Move => Some("Finish moving this thread to go on."),
            Self::Unlock => Some("Unlock the keyring to go on."),
            Self::Decision => Some("Decide about this thread’s unfinished task or this group to go on."),
            Self::Other(_) => None,
        }
    }
}

impl TaskReport {
    pub fn is_group(&self) -> bool {
        *self == Self::Group
    }
}

wire_word! {
    /// Where a turn is: the `state` of a turn in a `resumed` reply.
    TurnState {
        Working => "working",
        Done => "done",
        Failed => "failed",
        /// The person stopped it.
        Stopped => "stopped",
        /// Lever or its harness went away while it worked.
        Interrupted => "interrupted",
    }
}

wire_word! {
    /// Why a turn was not answered, where the harness said so in a way Lever
    /// knows. Any other failure has the harness's message alone.
    FailureCause {
        /// The harness could not reach its Model.
        Unreachable => "unreachable",
        /// The harness has no sign-in, or its provider refused the one it has.
        NotSignedIn => "not-signed-in",
        /// The account has reached a usage or spending limit.
        UsageLimit => "usage-limit",
        /// A request was throttled without an account limit.
        RateLimited => "rate-limited",
        /// The Model does not exist for this account, or is out of capacity.
        ModelUnavailable => "model-unavailable",
        /// The harness's program could not be started.
        HarnessMissing => "harness-missing",
        /// The harness exited while it had the message.
        HarnessStopped => "harness-stopped",
    }
}

wire_word! {
    /// Why Lever could not start the work of an assignment and may try again.
    /// Each is known before the prompt leaves Lever and can pass by itself.
    StartFailure {
        /// The harness exited by itself before it was ready.
        Exited => "exited",
        /// The system had no room for another process.
        Resources => "resources",
        /// The harness could not reach its provider to open a session.
        Unreachable => "unreachable",
        /// Lever could not check the working folder in time.
        FolderCheck => "folder-check",
    }
}

wire_word! {
    /// Where the starts of an assignment that did not start at once stand:
    /// the `state` of a task's `retry`.
    RetryState {
        /// Lever tries again by itself after a pause.
        Waiting => "waiting",
        /// The newest start is under way, or the prompt was sent.
        Started => "started",
        /// The assignment ended and its prompt never left Lever.
        Unsent => "unsent",
    }
}

wire_word! {
    /// Where an act is: the `state` of an act in a turn, in a subagent, and
    /// of an `act` or `subagent-act` event.
    ActState {
        Pending => "pending",
        Working => "working",
        /// The command moved to the background. It runs on after its step, and
        /// after its turn.
        Background => "background",
        Stopped => "stopped",
        Done => "done",
        Failed => "failed",
    }
}

wire_word! {
    /// Where a context compaction is: the `state` of a compaction item in a
    /// turn and of a `compaction` event.
    CompactionState {
        InProgress => "in-progress",
        Completed => "completed",
        Failed => "failed",
        Cancelled => "cancelled",
    }
}

wire_word! {
    /// Where a request is: the `state` of a request in a turn and of a
    /// `request` event.
    RequestState {
        /// It waits for the person.
        Waiting => "waiting",
        Answered => "answered",
        /// The harness took it back, or its turn ended.
        Withdrawn => "withdrawn",
    }
}

wire_word! {
    /// Where a share request is: the `state` of a share request in a turn
    /// and of a `share-request` event.
    ShareRequestState {
        /// It waits for the person.
        Waiting => "waiting",
        Answered => "answered",
        /// Lever took it back before the person answered.
        Withdrawn => "withdrawn",
    }
}

wire_word! {
    /// Where a message sent while a turn worked is: the `state` of a queued
    /// message in a turn and of a `queued` event.
    #[derive(Default)]
    QueuedState {
        /// It waits behind the turn.
        #[default]
        Queued => "queued",
        /// The harness was asked to take it into the turn, and has yet to
        /// answer.
        Steering => "steering",
        /// Waiting for a steer acknowledgement. A disconnect leaves delivery uncertain.
        Confirming => "confirming",
        /// The harness may have taken the message. Lever never resends it.
        Uncertain => "uncertain",
        /// Lever is beginning its turn.
        Going => "going",
        /// A Stop dropped it.
        Dropped => "dropped",
        /// It went as a turn of its own.
        Sent => "sent",
        /// The person took it back.
        Removed => "removed",
    }
}

wire_word! {
    /// Where a subagent is: the `state` of a subagent in a turn and of a
    /// `subagent` event.
    SubagentState {
        Working => "working",
        Done => "done",
        Failed => "failed",
        /// The person stopped its thread.
        Stopped => "stopped",
        /// Lever or its harness went away while it worked.
        Interrupted => "interrupted",
    }
}

wire_word! {
    /// Where a thread is, in the thread list: `working` while a turn or a
    /// subagent of it works, and otherwise where its newest turn is.
    ThreadState {
        /// The thread has no turn yet.
        Idle => "idle",
        Working => "working",
        Done => "done",
        Failed => "failed",
        Stopped => "stopped",
        Interrupted => "interrupted",
    }
}

impl From<&TurnState> for ThreadState {
    fn from(state: &TurnState) -> Self {
        Self::from(state.as_str())
    }
}

wire_word! {
    TaskState {
        Starting => "starting",
        Working => "working",
        Done => "done",
        Failed => "failed",
        Stopped => "stopped",
        Interrupted => "interrupted",
        Refused => "refused",
    }
}

wire_word! {
    ParentActivity {
        Working => "working",
        /// The parent has ended its turn and a group still works for it.
        WaitingForResults => "waiting-for-results",
        WaitingForPerson => "waiting-for-person",
    }
}

impl ParentActivity {
    /// What a parent does while a group still works for it.
    pub fn while_collecting(working: bool, waiting_for_person: bool) -> Self {
        if waiting_for_person {
            Self::WaitingForPerson
        } else if working {
            Self::Working
        } else {
            Self::WaitingForResults
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Working => "Parent working",
            Self::WaitingForResults => "Parent waiting for results",
            Self::WaitingForPerson => "Parent waiting for you",
            Self::Other(_) => "Parent activity unknown",
        }
    }
}

impl TurnOrigin {
    /// Whether the turn began with a task the thread's parent gave it.
    pub fn is_assignment(&self) -> bool {
        *self == Self::Assignment
    }
}

impl QueuedState {
    /// Whether the harness has the message and has yet to say that it took it
    /// into the turn.
    pub fn awaits_harness(&self) -> bool {
        matches!(self, Self::Steering | Self::Confirming)
    }
}

impl TaskState {
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Starting | Self::Working)
    }
}

pub(super) fn valid_thread_id(id: &str) -> bool {
    id.strip_prefix("t-")
        .is_some_and(|key| !key.is_empty() && key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
}

pub(super) fn on_one_line(text: &str) -> String {
    text.replace(char::is_control, " ")
}
