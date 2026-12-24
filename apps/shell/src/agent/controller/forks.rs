use super::{AgentEffect, AgentState};
use crate::agent::types::{AgentCommand, AgentEvent};
use crowbar_protocol::lever::{ForkOrigin, ForkPoint, ForkThread, TextSliceWire};

#[derive(Debug)]
struct PendingFork {
    request: ForkThread,
    from: Option<String>,
    listed: bool,
    edit_draft: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PendingMessageAction {
    Copy,
    Edit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PendingMessageRead {
    thread: String,
    point: ForkPoint,
    action: PendingMessageAction,
}

#[derive(Debug)]
pub(super) struct ResolvedFork {
    pub(super) matched: bool,
    pub(super) open: bool,
    pub(super) edit_draft: Option<String>,
}

#[derive(Debug, Default)]
pub(super) struct Forks {
    pending: Option<PendingFork>,
    pending_message: Option<PendingMessageRead>,
}

impl Forks {
    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn read_message(
        &mut self,
        thread: String,
        point: ForkPoint,
        offset: u64,
        action: PendingMessageAction,
        effects: &mut Vec<AgentEffect>,
    ) {
        self.pending_message = Some(PendingMessageRead {
            thread: thread.clone(),
            point,
            action,
        });
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::ReadMessage {
            thread,
            turn: point.turn,
            offset,
        }));
    }

    pub(super) fn on_message_slice(
        &mut self,
        part: &TextSliceWire,
        state: &AgentState,
        effects: &mut Vec<AgentEffect>,
    ) -> Option<(String, ForkPoint, PendingMessageAction)> {
        let matches = self
            .pending_message
            .as_ref()
            .is_some_and(|pending| pending.thread == part.thread && pending.point.turn == part.turn);
        if !matches {
            return None;
        }
        let Some(turn) = state.turns().iter().find(|t| t.turn == part.turn) else {
            self.pending_message = None;
            return None;
        };
        if let Some(offset) = turn.next_message_offset() {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::ReadMessage {
                thread: part.thread.clone(),
                turn: part.turn,
                offset,
            }));
            return None;
        }
        let done = self.pending_message.take()?;
        Some((done.thread, done.point, done.action))
    }

    pub(super) fn begin(
        &mut self,
        request: ForkThread,
        edit_draft: Option<String>,
        state: &AgentState,
        effects: &mut Vec<AgentEffect>,
    ) {
        self.pending = Some(PendingFork {
            request: request.clone(),
            from: state.thread().map(str::to_owned),
            listed: state.list_view(),
            edit_draft,
        });
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::Fork(request)));
    }

    pub(super) fn resolved(&mut self, key: &str, origin: &ForkOrigin, state: &AgentState) -> ResolvedFork {
        let Some(pending) = self.pending.take_if(|p| p.request.key == key) else {
            return ResolvedFork {
                matched: false,
                open: false,
                edit_draft: None,
            };
        };
        let same_request = pending.request.thread == origin.thread
            && pending.request.point == Some(origin.point)
            && pending.request.before == origin.before;
        let open = same_request && pending.from.as_deref() == state.thread() && pending.listed == state.list_view();
        ResolvedFork {
            matched: same_request,
            open,
            edit_draft: same_request.then_some(pending.edit_draft).flatten(),
        }
    }

    pub(super) fn failed(&mut self, key: &str) -> bool {
        self.pending.take_if(|p| p.request.key == key).is_some()
    }

    pub(super) fn on_event(&mut self, event: &AgentEvent, effects: &mut Vec<AgentEffect>) {
        if matches!(
            event,
            AgentEvent::Disconnected | AgentEvent::Error { request: None, .. }
        ) {
            self.pending_message = None;
        }
        if matches!(event, AgentEvent::Connected { .. })
            && let Some(pending) = &self.pending
        {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::Fork(
                pending.request.clone(),
            )));
        }
    }
}
