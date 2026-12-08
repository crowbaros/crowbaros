//! What the parts that act under a share ask of the turns: the Share cards
//! that wait on the person, the key a new thread's shares were granted
//! under, what a thread was last shown, and the reply a tool that waited is
//! owed.

use super::coords::CaptureCoords;
use super::shares::WaitingShare;
use super::turns::TurnTracker;
use super::wire::{Broadcast, PeerReply, ReplyFrame, mcp_result};
use crate::fulcrum::CapturePayload;
use crowbar_protocol::lever::ShareAudit;

/// The Share cards that wait and what the threads were shown, with the
/// replies kept for the tools that wait on them.
pub(super) struct ShareCards<'a> {
    turns: &'a mut TurnTracker,
    replies: &'a mut Vec<PeerReply>,
}

impl<'a> ShareCards<'a> {
    pub(super) fn new(turns: &'a mut TurnTracker, replies: &'a mut Vec<PeerReply>) -> Self {
        Self { turns, replies }
    }

    /// The pending Fulcrum share key a new thread's shares were granted
    /// under, until the shell binds them to the thread.
    pub(super) fn alias(&self, thread_id: &str) -> Option<String> {
        self.turns.pending_share_alias(thread_id).cloned()
    }

    /// Notes that a thread's turn must tell Fulcrum when it ends.
    pub(super) fn turn_reached_fulcrum(&mut self, thread_id: &str) {
        self.turns.mark_fulcrum_turn(thread_id.to_string());
    }

    /// Holds a card that waits for the person, under its own ID.
    pub(super) fn hold(&mut self, waiting: WaitingShare) {
        self.turns.hold_share_request(waiting.id.clone(), waiting);
    }

    /// Lets go of a card that waited, and gives it back.
    pub(super) fn take(&mut self, request_id: &str) -> Option<WaitingShare> {
        self.turns.take_waiting_share(request_id)
    }

    /// The act a card's answer let through did not find its share: the card
    /// waits on, to be answered again.
    pub(super) fn answer_fell_through(&mut self, request_id: &str) {
        if let Some(waiting) = self.turns.waiting_share_mut(request_id) {
            waiting.resolving = false;
        }
    }

    /// The event for a card the person answered while it waited, whatever
    /// became of the act it let through: it shows what they chose. The quiet
    /// a turn the harness began waits for counts from now.
    pub(super) fn answered(&mut self, waiting: WaitingShare, answer: &str) -> Broadcast {
        self.turns.answered_card_event(waiting, answer)
    }

    /// Takes the person's answer to a card that still waited when the act it
    /// let through then failed: the card ends answered with what they chose,
    /// so the shell keeps the share they gave, and the paused tool call hears
    /// why the act failed. None when the card no longer waits.
    pub(super) fn answered_after_failed_act(
        &mut self,
        request_id: &str,
        answer: &str,
        text: String,
    ) -> Option<Broadcast> {
        let waiting = self.turns.take_waiting_share(request_id)?;
        self.replies.push(PeerReply {
            peer_id: waiting.peer_id,
            message: mcp_result(false, text, None),
            subscribe: None,
        });
        Some(self.turns.answered_card_event(waiting, answer))
    }

    /// Answers a tool call that held a thread's turn with no card: the quiet
    /// a turn the harness began waits for counts from now, and the reply is
    /// kept for the tool's peer.
    pub(super) fn tool_answered(&mut self, thread_id: &str, peer_id: u64, message: ReplyFrame) {
        self.turns.heard_from(thread_id);
        self.replies.push(PeerReply {
            peer_id,
            message,
            subscribe: None,
        });
    }

    /// Keeps what a share gave a thread, without what it held, so the act
    /// the harness reports for it shows the share and never its content.
    pub(super) fn shown(
        &mut self,
        thread_id: &str,
        kind: &str,
        audit: ShareAudit,
        payload_text: Option<&str>,
        extra_payload: Option<&str>,
    ) {
        self.turns
            .record_share_audit(thread_id, kind, audit, payload_text, extra_payload);
    }

    /// Remembers the size of a window's capture, for the pointer tools.
    pub(super) fn captured(&mut self, thread_id: &str, window_id: &str, capture: &CapturePayload) {
        self.turns.remember_window_capture(thread_id, window_id, capture);
    }

    /// Remembers what a capture of the window would be, for the pointer
    /// tools, when the Agent found a place in its tree before it captured.
    pub(super) fn would_capture(&mut self, thread_id: &str, window_id: &str, coords: CaptureCoords) {
        self.turns.remember_window_coords(thread_id, window_id, coords);
    }

    /// The size of the last capture a thread had of a window.
    pub(super) fn last_capture(&self, thread_id: &str, window_id: &str) -> Option<CaptureCoords> {
        self.turns.last_window_capture(thread_id, window_id)
    }
}
