use super::{AgentEffect, FocusTarget, UnsentThreadDraft};
use crate::agent::types::{AgentCommand, AgentEvent, LaunchOutcome};
use crowbar_protocol::lever::{LaunchThread, ProjectSummary};

#[derive(Debug, Default)]
pub(super) enum Launch {
    #[default]
    Idle,
    Pending {
        request: Box<LaunchThread>,
        destination: Option<Box<ProjectSummary>>,
        owner: String,
        attempt: Attempt,
    },
    Started {
        thread: String,
        title: String,
    },
}

#[derive(Debug)]
pub(super) enum Attempt {
    First,
    Retry,
    Unconfirmed(Option<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LaunchNotice {
    Starting,
    Unconfirmed { key: String, reason: Option<String> },
    Started { thread: String, title: String },
}

pub(super) struct Recovery {
    pub(super) reason: String,
    pub(super) owner: String,
    pub(super) draft: Option<UnsentThreadDraft>,
}

impl Launch {
    pub(super) fn notice(&self) -> Option<LaunchNotice> {
        Some(match self {
            Self::Idle => return None,
            Self::Pending {
                request,
                attempt: Attempt::Unconfirmed(reason),
                ..
            } => LaunchNotice::Unconfirmed {
                key: request.request_id.clone()?,
                reason: reason.clone(),
            },
            Self::Pending { .. } => LaunchNotice::Starting,
            Self::Started { thread, title } => LaunchNotice::Started {
                thread: thread.clone(),
                title: title.clone(),
            },
        })
    }

    pub(super) fn blocker(&self) -> Option<&'static str> {
        match self {
            Self::Pending {
                attempt: Attempt::Unconfirmed(_),
                ..
            } => Some("Retry or dismiss the unconfirmed launch first."),
            Self::Pending { .. } => Some("Wait for the other thread to start."),
            _ => None,
        }
    }

    pub(super) fn start(
        &mut self,
        request: Box<LaunchThread>,
        destination: Option<Box<ProjectSummary>>,
        owner: String,
        effects: &mut Vec<AgentEffect>,
    ) {
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::Launch(request.clone())));
        *self = Self::Pending {
            request,
            destination,
            owner,
            attempt: Attempt::First,
        };
    }

    pub(super) fn finish(&mut self, key: &str, outcome: LaunchOutcome) -> Option<Recovery> {
        let Self::Pending { request, attempt, .. } = self else {
            return None;
        };
        if matches!(attempt, Attempt::Unconfirmed(_)) || request.request_id.as_deref() != Some(key) {
            return None;
        }
        match outcome {
            LaunchOutcome::Unconfirmed => *attempt = Attempt::Unconfirmed(None),
            LaunchOutcome::Started { thread, title } => *self = Self::Started { thread, title },
            LaunchOutcome::Refused(reason) if matches!(attempt, Attempt::Retry) => {
                *attempt = Attempt::Unconfirmed(Some(reason));
            }
            LaunchOutcome::Refused(reason) => return self.recover(reason),
        }
        None
    }

    fn recover(&mut self, reason: String) -> Option<Recovery> {
        let Self::Pending {
            request,
            destination,
            owner,
            ..
        } = std::mem::take(self)
        else {
            return None;
        };
        let request = *request;
        Some(Recovery {
            owner,
            draft: request.message.map(|message| UnsentThreadDraft {
                text: format!("/launch {message}"),
                project: destination.map(|project| *project),
                inherited_instance: request.instance.is_none(),
                instance: request.instance,
                model: request.model,
                effort: request.effort,
                switches: request.switches.unwrap_or_default(),
                mode: request.mode,
                ..Default::default()
            }),
            reason,
        })
    }

    pub(super) fn retry(&mut self, key: &str, effects: &mut Vec<AgentEffect>) {
        if let Self::Pending { request, attempt, .. } = self
            && matches!(attempt, Attempt::Unconfirmed(_))
            && request.request_id.as_deref() == Some(key)
        {
            *attempt = Attempt::Retry;
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::Launch(request.clone())));
            effects.push(AgentEffect::Focus(FocusTarget::Composer));
        }
    }

    pub(super) fn dismiss(&mut self, id: &str, effects: &mut Vec<AgentEffect>) -> Option<Recovery> {
        let recovery = match self {
            Self::Pending {
                request,
                attempt: Attempt::Unconfirmed(_),
                ..
            } if request.request_id.as_deref() == Some(id) => {
                self.recover("The thread may have started. Check Threads before launching again.".into())
            }
            Self::Started { thread, .. } if thread == id => {
                *self = Self::Idle;
                None
            }
            _ => return None,
        };
        effects.push(AgentEffect::Focus(FocusTarget::Composer));
        recovery
    }

    pub(super) fn on_event(&mut self, event: &AgentEvent) {
        let Self::Started { thread, title } = self else {
            return;
        };
        match event {
            AgentEvent::Lifecycle { thread: ended, .. } if ended == thread => *self = Self::Idle,
            AgentEvent::ThreadChanges { removed, .. } if removed.contains(thread) => *self = Self::Idle,
            AgentEvent::Resumed(record) | AgentEvent::Recovered(record) if record.thread == *thread => {
                *self = Self::Idle;
            }
            AgentEvent::Threads { threads, .. } | AgentEvent::ThreadChanges { threads, .. } => {
                if let Some(row) = threads.iter().find(|row| row.thread == *thread) {
                    if row.archived {
                        *self = Self::Idle;
                    } else if !row.title.is_empty() {
                        title.clone_from(&row.title);
                    }
                }
            }
            _ => {}
        }
    }
}
