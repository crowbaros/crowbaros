use super::serde_helpers::is_false;
use super::words::StartNeed;
use serde::{Deserialize, Serialize};

pub const DECISION_VERSION: u8 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RequestLink {
    pub thread: String,
    pub turn: u64,
    pub request: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub share: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingRequest {
    pub link: RequestLink,
    pub title: String,
}

/// A read-only destination. It cannot be used as an answer or recovery request.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionLink {
    pub thread: String,
    pub turn: u64,
    pub target: DecisionTarget,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum DecisionTarget {
    Request {
        id: String,
    },
    Share {
        id: String,
    },
    DesktopAsk {
        id: String,
    },
    Start {
        group: String,
        task: String,
        need: StartNeed,
    },
    Recovery {
        group: String,
        revision: u64,
    },
    Review {
        group: String,
        revision: u64,
    },
}

impl DecisionTarget {
    pub fn identity(&self) -> (&'static str, &str) {
        match self {
            Self::Request { id } => ("request", id),
            Self::Share { id } => ("share", id),
            Self::DesktopAsk { id } => ("desktop-ask", id),
            Self::Start { task, .. } => ("start", task),
            Self::Recovery { group, .. } => ("recovery", group),
            Self::Review { group, .. } => ("review", group),
        }
    }

    pub fn group(&self) -> Option<&str> {
        match self {
            Self::Recovery { group, .. } | Self::Review { group, .. } | Self::Start { group, .. } => Some(group),
            _ => None,
        }
    }

    pub fn held(&self) -> bool {
        matches!(self, Self::Recovery { .. } | Self::Review { .. })
    }

    pub fn status(&self) -> &'static str {
        match self {
            Self::Recovery { .. } | Self::Start { .. } => "Recovery needed",
            Self::Review { .. } => "Ready for review",
            _ => "Waiting for an answer",
        }
    }
}

impl DecisionLink {
    fn request_id(&self) -> Option<(&str, bool)> {
        match &self.target {
            DecisionTarget::Request { id } => Some((id, false)),
            DecisionTarget::Share { id } => Some((id, true)),
            _ => None,
        }
    }

    pub fn matches_request(&self, link: &RequestLink) -> bool {
        self.thread == link.thread && self.turn == link.turn && self.request_id() == Some((&link.request, link.share))
    }

    pub fn request(&self) -> Option<RequestLink> {
        let (request, share) = self.request_id()?;
        Some(RequestLink {
            thread: self.thread.clone(),
            turn: self.turn,
            request: request.to_owned(),
            share,
        })
    }
}

impl From<RequestLink> for DecisionLink {
    fn from(link: RequestLink) -> Self {
        Self {
            thread: link.thread,
            turn: link.turn,
            target: if link.share {
                DecisionTarget::Share { id: link.request }
            } else {
                DecisionTarget::Request { id: link.request }
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionGoal {
    pub thread: String,
    pub goal: String,
    pub revision: u64,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DecisionOrigin {
    Thread,
    Delegate,
    Side,
    Subagent,
}

impl DecisionOrigin {
    pub fn label(self) -> &'static str {
        match self {
            Self::Thread => "Thread",
            Self::Delegate => "Delegate",
            Self::Side => "Side",
            Self::Subagent => "Subagent",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DecisionReason {
    Request,
    Command,
    Edit,
    Delete,
    Move,
    Read,
    Fetch,
    Plan,
    Assignment,
    TaskWorkspace,
    CancelTask,
    SendMessage,
    StopThread,
    Launch,
    PrepareCopy,
    RemoveCopies,
    Project,
    Script,
    Integrate,
    Image,
    SetWait,
    EndWait,
    Clipboard,
    Selection,
    Capture,
    Use,
    Recording,
    Question,
    PrivateInput,
    ChooseThread,
    KeepNote,
    Share,
    DesktopAsk,
    TaskStart,
    Interrupted,
    ResultOnHold,
}

impl DecisionReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::Request => "Permission to act",
            Self::Command => "Run a command",
            Self::Edit => "Edit files",
            Self::Delete => "Delete files",
            Self::Move => "Move files",
            Self::Read => "Read files",
            Self::Fetch => "Fetch content",
            Self::Plan => "Review a plan",
            Self::Assignment => "Give work to delegates",
            Self::TaskWorkspace => "Choose a workspace",
            Self::CancelTask => "Cancel a task",
            Self::SendMessage => "Send a message",
            Self::StopThread => "Stop a thread",
            Self::Launch => "Start a thread",
            Self::PrepareCopy => "Prepare a copy",
            Self::RemoveCopies => "Remove copies",
            Self::Project => "Change a project",
            Self::Script => "Run a project script",
            Self::Integrate => "Integrate copies",
            Self::Image => "Generate an image",
            Self::SetWait => "Set a wait",
            Self::EndWait => "End a wait",
            Self::Clipboard => "Share the clipboard",
            Self::Selection => "Share the selection",
            Self::Capture => "Share a view",
            Self::Use => "Allow control",
            Self::Recording => "Allow recording",
            Self::Question => "Question",
            Self::PrivateInput => "Private input",
            Self::ChooseThread => "Choose a thread",
            Self::KeepNote => "Keep a project note",
            Self::Share => "Share request",
            Self::DesktopAsk => "Act as root",
            Self::TaskStart => "Task waiting to start",
            Self::Interrupted => "Interrupted work",
            Self::ResultOnHold => "Result on hold",
        }
    }
}

/// Safe context for one decision. The request and the result stay with their owner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    pub link: DecisionLink,
    pub origin: DecisionOrigin,
    pub reason: DecisionReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<DecisionGoal>,
}

impl Decision {
    pub fn order(&self) -> impl Ord + '_ {
        (
            self.project_label(),
            self.project.as_deref(),
            self.goal.as_ref().map(|goal| goal.goal.as_str()),
            &self.link.thread,
            self.link.turn,
            self.link.target.identity(),
        )
    }

    pub fn consequence(&self) -> &'static str {
        if let DecisionTarget::Start { need, .. } = &self.link.target {
            return need.sentence().unwrap_or("Check the task before continuing.");
        }
        match self.reason {
            DecisionReason::Request => "Review the access this thread is asking for.",
            DecisionReason::Command => "Allowing this request lets the thread run the command shown.",
            DecisionReason::Edit => "Allowing this request lets the thread change the files shown.",
            DecisionReason::Delete => "Allowing this request lets the thread delete the files shown.",
            DecisionReason::Move => "Allowing this request lets the thread move the files shown.",
            DecisionReason::Read => "The thread can read the files shown.",
            DecisionReason::Fetch => "The thread can contact the destination shown.",
            DecisionReason::Plan => "Check what the thread proposes before it continues.",
            DecisionReason::Assignment => "Check the assignments and the access each delegate will have.",
            DecisionReason::TaskWorkspace => "Check where the delegate will work before it starts.",
            DecisionReason::CancelTask => "The selected task will stop.",
            DecisionReason::SendMessage => "The message can start work in the receiving thread.",
            DecisionReason::StopThread => "The listed work will stop and queued messages can be dropped.",
            DecisionReason::Launch => "A new thread can start work in the destination shown.",
            DecisionReason::PrepareCopy => "The Agent can create the working copy shown.",
            DecisionReason::RemoveCopies => "The copies you approve will be removed.",
            DecisionReason::Project => "Review the project and the settings that will change.",
            DecisionReason::Script => "The script can change files in the workspace shown.",
            DecisionReason::Integrate => "The selected changes can be applied to the destination shown.",
            DecisionReason::Image => "The image request can be sent to the provider shown.",
            DecisionReason::SetWait => "An event can start a later turn in this thread.",
            DecisionReason::EndWait => "This wait will no longer start a turn.",
            DecisionReason::Clipboard => "This thread can read the shared clipboard contents.",
            DecisionReason::Selection => "This thread can read the selected text.",
            DecisionReason::Capture => "This thread can see the window or display you share.",
            DecisionReason::Use => "This thread can use the pointer and keyboard where you allow it.",
            DecisionReason::Recording => "This thread can record what you choose to share.",
            DecisionReason::Question => "Your answer goes to this thread.",
            DecisionReason::PrivateInput => "Your input goes to this thread, outside the conversation.",
            DecisionReason::ChooseThread => "This turn can read the thread you choose.",
            DecisionReason::KeepNote => "The note will be available to the project.",
            DecisionReason::Share => "Choose what this thread can see or use.",
            DecisionReason::DesktopAsk => "Approval lets the thread carry out the listed acts as root.",
            DecisionReason::Interrupted => "Check what ran. Repeating work can repeat an action or charge.",
            DecisionReason::ResultOnHold => "Review the saved results before returning them to the parent.",
            DecisionReason::TaskStart => "Check the task before continuing.",
        }
    }

    pub fn project_label(&self) -> &str {
        self.project_name.as_deref().unwrap_or(if self.project.is_some() {
            "Project unavailable"
        } else {
            "No project"
        })
    }
}
