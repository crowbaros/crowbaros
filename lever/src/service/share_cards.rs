//! What the parts that act under a share are handed: the shares part's
//! ledger, with the steps that also touch a turn at work or the reply a tool
//! that waited is owed.

use super::dispatch::PeerState;
use super::share_ledger::ShareLedger;
use super::shares::WaitingShare;
use super::turns::TurnTracker;
use super::wire::{Broadcast, PeerReply, ReplyFrame, ThreadChange, mcp_result, thread_updated};
use std::ops::{Deref, DerefMut};

/// The shares part's ledger, with the turns it is kept beside and the
/// replies kept for the tools that wait.
pub(super) struct ShareCards<'a> {
    turns: &'a mut TurnTracker,
    peers: &'a mut PeerState,
}

impl Deref for ShareCards<'_> {
    type Target = ShareLedger;

    fn deref(&self) -> &ShareLedger {
        self.turns.shares()
    }
}

impl DerefMut for ShareCards<'_> {
    fn deref_mut(&mut self) -> &mut ShareLedger {
        self.turns.shares_mut()
    }
}

impl<'a> ShareCards<'a> {
    pub(super) fn new(turns: &'a mut TurnTracker, peers: &'a mut PeerState) -> Self {
        Self { turns, peers }
    }

    pub(super) fn restore_answer(&mut self, request_id: &str) -> Option<Broadcast> {
        let thread = self.answer_fell_through(request_id)?;
        Some(thread_updated(thread, ThreadChange::default()))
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
        let waiting = self.take(request_id)?;
        self.peers.keep_reply(PeerReply {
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
        self.peers.keep_reply(PeerReply {
            peer_id,
            message,
            subscribe: None,
        });
    }

    /// Forgets what Lever kept in memory of a thread's shares when the
    /// thread is archived or deleted: its audits, its captures' sizes, and
    /// what its turn at work and its queued and steered messages carried.
    /// Gives the pending Fulcrum share key the thread still held.
    pub(super) fn forget_thread(&mut self, thread_id: &str) -> Option<String> {
        let alias = self.take_pending_share_alias(thread_id);
        self.end_fulcrum_turn(thread_id);
        self.forget_suppressed_input_acts(thread_id);
        self.clear_share_audits_for_thread(thread_id);
        self.turns.drop_text_redactors_of(thread_id);
        self.clear_window_captures_for_thread(thread_id);
        self.drop_queued_shares_of(thread_id);
        if let Some(active) = self.turns.working_turn_mut(thread_id) {
            active.share_prompt = None;
            active.share_images.clear();
            active.share_audits.clear();
        }
        self.turns.clear_pending_steer_shares(thread_id);
        alias
    }
}
