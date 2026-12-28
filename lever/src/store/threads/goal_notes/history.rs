use super::{Store, failed};
use crate::store::{NoteReplay, ThreadRecord, TurnRecord};
use std::collections::BTreeSet;

fn omit_model_text(turn: &mut TurnRecord) {
    if turn.origin.is_some() || turn.sender.is_some() {
        turn.message.clear();
        turn.sender = None;
        turn.images.clear();
        turn.documents.clear();
    }
    turn.steered.retain(|steer| steer.sender.is_none());
    turn.answer.clear();
    turn.acts.clear();
    turn.notes.clear();
    turn.requests.clear();
    turn.subagents.clear();
    turn.thoughts.clear();
    turn.compactions.clear();
    turn.videos.clear();
    turn.error = None;
}

impl Store {
    pub(crate) fn history_replay(
        &self,
        source: &str,
        turn: u64,
        reader: &str,
        unavailable: &[&str],
    ) -> Result<NoteReplay, String> {
        let input = self.note_reader(source, turn)?;
        self.note_replay(input, Some(reader), unavailable).map_err(failed)
    }

    pub(crate) fn prepare_history_turn(
        &self,
        source: &str,
        turn: &mut TurnRecord,
        reader: &str,
        unavailable: &[&str],
    ) -> Result<NoteReplay, String> {
        let replay = self.history_replay(source, turn.turn, reader, unavailable)?;
        if replay == NoteReplay::Withheld {
            omit_model_text(turn);
        }
        Ok(replay)
    }

    pub(crate) fn history_for_handoff(&self, thread: &str) -> Result<Option<ThreadRecord>, String> {
        let Some(mut record) = self.get_thread(thread)? else {
            return Ok(None);
        };
        let protected = self
            .conn
            .prepare_cached("SELECT turn_number FROM goal_note_readers WHERE thread_id=?1")
            .map_err(failed)?
            .query_map([thread], |r| r.get::<_, i64>(0).map(|turn| turn as u64))
            .map_err(failed)?
            .collect::<rusqlite::Result<BTreeSet<_>>>()
            .map_err(failed)?;
        for turn in &mut record.turns {
            if protected.contains(&turn.turn) {
                omit_model_text(turn);
            }
        }
        for movement in &mut record.moves {
            if protected.contains(&movement.turn) {
                movement.error = None;
            }
        }
        Ok(Some(record))
    }
}
