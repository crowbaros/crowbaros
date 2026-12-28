use super::{NoteReplay, Store, failed};
use crate::store::DiscussionScope;
use crowbar_protocol::lever::TaskMessage;
use rusqlite::params;

impl Store {
    fn message_input(&self, scope: &DiscussionScope, number: u64) -> Result<Option<i64>, String> {
        self.conn
            .prepare_cached("SELECT note_input FROM task_messages WHERE group_id=?1 AND number=?2")
            .and_then(|mut query| query.query_row(params![scope.group, number as i64], |row| row.get(0)))
            .map_err(failed)
    }

    pub(in crate::store::threads) fn message_receipt_visible(
        &self,
        scope: &DiscussionScope,
        number: u64,
        unavailable: &[&str],
    ) -> Result<bool, String> {
        let Some(input) = self.message_input(scope, number)? else {
            return Ok(true);
        };
        Self::goal_notes_visible(&self.conn, input, &scope.sender.thread, unavailable).map_err(failed)
    }

    pub(in crate::store::threads) fn deliver_message(
        &self,
        scope: &DiscussionScope,
        message: &mut TaskMessage,
        unavailable: &[&str],
    ) -> Result<(), String> {
        let input = self.message_input(scope, message.id)?;
        let reader = &scope.sender;
        let replay = self
            .note_replay(input, Some(&reader.thread), unavailable)
            .map_err(failed)?;
        if replay == NoteReplay::Withheld {
            message.text =
                "Lever withheld this message because it could not verify all the project notes it used.".into();
        }
        self.bind_note_inputs(
            &reader.thread,
            reader.turn,
            replay.delivered(*reader != message.sender && !message.text.is_empty()),
        )
    }
}
