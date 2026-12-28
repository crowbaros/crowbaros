use super::{NOTE_DETAILS, NoteUse, Store, TURN_SOURCES, failed};
use crate::store::DiscussionScope;
use crowbar_protocol::lever::TaskMessage;
use rusqlite::params;

const MESSAGE_SOURCES: &str = "WITH sources(reference,sender) AS (
    SELECT b.source,m.sender FROM task_message_notes b JOIN task_messages m USING(group_id,number)
    WHERE b.group_id=?1 AND b.number=?2
)";

impl Store {
    pub(in crate::store::threads) fn save_message_sources(
        &self,
        group: &str,
        number: u64,
        source: i64,
    ) -> Result<(), String> {
        self.conn
            .prepare_cached(&format!(
                "{TURN_SOURCES} INSERT INTO task_message_notes(group_id,number,source)
                 SELECT DISTINCT ?2,?3,reference FROM sources"
            ))
            .and_then(|mut q| q.execute(params![source, group, number as i64]))
            .map(drop)
            .map_err(failed)
    }

    fn message_notes(
        &self,
        scope: &DiscussionScope,
        number: u64,
        unavailable: &[&str],
        usage: NoteUse,
    ) -> Result<Option<bool>, String> {
        self.conn
            .prepare_cached(&format!("{MESSAGE_SOURCES} {NOTE_DETAILS}"))
            .and_then(|mut query| {
                let rows = query.query(params![scope.group, number as i64])?;
                Self::check_sources(&self.conn, rows, &scope.sender.thread, unavailable, usage)
            })
            .map_err(failed)
    }

    pub(in crate::store::threads) fn message_receipt_visible(
        &self,
        scope: &DiscussionScope,
        number: u64,
        unavailable: &[&str],
    ) -> Result<bool, String> {
        Ok(self.message_notes(scope, number, unavailable, NoteUse::Input)? != Some(false))
    }

    pub(in crate::store::threads) fn deliver_message(
        &self,
        scope: &DiscussionScope,
        message: &mut TaskMessage,
        unavailable: &[&str],
    ) -> Result<(), String> {
        let reader = &scope.sender;
        match self.message_notes(scope, message.id, unavailable, NoteUse::Relay)? {
            None => return Ok(()),
            Some(false) => {
                message.text =
                    "Lever withheld this message because it could not verify all the project notes it used.".into();
                return Ok(());
            }
            Some(true) if *reader == message.sender => return Ok(()),
            Some(true) => {}
        }
        let turn = self
            .conn
            .prepare_cached("SELECT id FROM turns WHERE thread_id=?1 AND turn_number=?2 AND state='working'")
            .and_then(|mut query| query.query_row(params![reader.thread, reader.turn as i64], |r| r.get::<_, i64>(0)))
            .map_err(failed)?;
        let received = self
            .conn
            .execute(
                "INSERT OR IGNORE INTO goal_note_receipts(turn_id,group_id,number) VALUES(?1,?2,?3)",
                params![turn, scope.group, message.id as i64],
            )
            .map_err(failed)?;
        if received != 0 {
            Self::mark_note_reader(&self.conn, &reader.thread, reader.turn).map_err(failed)?;
        }
        Ok(())
    }
}
