// SPDX-License-Identifier: MIT

use super::{AgentState, Turn, TurnState};
use crowbar_protocol::lever::{RetryOffer, TurnFailure};

impl AgentState {
    pub(crate) fn current_turn(&self) -> Option<u64> {
        self.active_turn.or_else(|| self.working_turn().map(|turn| turn.turn))
    }

    pub(crate) fn working_turn(&self) -> Option<&Turn> {
        self.turns.iter().rev().find(|turn| turn.state == TurnState::Working)
    }

    pub(super) fn current_record_index(&self) -> Option<usize> {
        match self.thread_instance.current_turn {
            Some(number) => self.turns.iter().rposition(|turn| turn.turn == number),
            None => self.turns.len().checked_sub(1),
        }
    }

    pub(super) fn current_record(&self) -> Option<&Turn> {
        self.turns.get(self.current_record_index()?)
    }

    pub(crate) fn retry_turn(&self) -> Option<&Turn> {
        self.current_record()
            .filter(|turn| !turn.from_harness && turn.retry.is_some())
    }

    pub(crate) fn retry_offer(&self, turn: u64) -> Option<&RetryOffer> {
        self.retry_turn().filter(|offered| offered.turn == turn)?.retry.as_ref()
    }

    pub(crate) fn queue_waits_for_person(&self) -> bool {
        self.current_turn().is_none()
            && (self.waits_for_retry()
                || self
                    .current_record()
                    .is_some_and(|turn| turn.state == TurnState::Interrupted))
    }

    pub(super) fn waits_for_retry(&self) -> bool {
        self.retry_turn()
            .is_some_and(|turn| turn.failure.as_ref().is_some_and(TurnFailure::stops_queue))
    }
}
