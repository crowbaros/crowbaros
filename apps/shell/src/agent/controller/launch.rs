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
        unconfirmed: bool,
    },
    Started {
        thread: String,
        title: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LaunchNotice {
    Starting,
    Unconfirmed(String),
    Started { thread: String, title: String },
}

pub(super) struct Refusal {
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
                unconfirmed: true,
                ..
            } => LaunchNotice::Unconfirmed(request.request_id.clone()?),
            Self::Pending { .. } => LaunchNotice::Starting,
            Self::Started { thread, title } => LaunchNotice::Started {
                thread: thread.clone(),
                title: title.clone(),
            },
        })
    }

    pub(super) fn blocker(&self) -> Option<&'static str> {
        match self {
            Self::Pending { unconfirmed: true, .. } => Some("Retry or dismiss the unconfirmed launch first."),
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
            unconfirmed: false,
        };
    }

    pub(super) fn finish(&mut self, key: &str, outcome: LaunchOutcome) -> Option<Refusal> {
        let Self::Pending {
            request,
            destination,
            owner,
            unconfirmed,
        } = self
        else {
            return None;
        };
        if *unconfirmed || request.request_id.as_deref() != Some(key) {
            return None;
        }
        match outcome {
            LaunchOutcome::Unconfirmed => *unconfirmed = true,
            LaunchOutcome::Started { thread, title } => *self = Self::Started { thread, title },
            LaunchOutcome::Refused(reason) => {
                let failure = Refusal {
                    owner: std::mem::take(owner),
                    draft: request.message.take().map(|message| UnsentThreadDraft {
                        text: format!("/launch {message}"),
                        project: destination.take().map(|project| *project),
                        inherited_instance: request.instance.is_none(),
                        instance: request.instance.take(),
                        model: request.model.take(),
                        effort: request.effort.take(),
                        mode: request.mode.take(),
                        ..Default::default()
                    }),
                    reason,
                };
                *self = Self::Idle;
                return Some(failure);
            }
        }
        None
    }

    pub(super) fn retry(&mut self, key: &str, effects: &mut Vec<AgentEffect>) {
        if let Self::Pending {
            request, unconfirmed, ..
        } = self
            && *unconfirmed
            && request.request_id.as_deref() == Some(key)
        {
            *unconfirmed = false;
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::Launch(request.clone())));
            effects.push(AgentEffect::Focus(FocusTarget::Composer));
        }
    }

    pub(super) fn dismiss(&mut self, id: &str, effects: &mut Vec<AgentEffect>) {
        let current = match self {
            Self::Pending {
                request,
                unconfirmed: true,
                ..
            } => request.request_id.as_deref(),
            Self::Started { thread, .. } => Some(thread.as_str()),
            _ => None,
        };
        if current == Some(id) {
            *self = Self::Idle;
            effects.push(AgentEffect::Focus(FocusTarget::Composer));
        }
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
