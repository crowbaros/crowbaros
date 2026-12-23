use super::Store;
use crate::guidance::Held;
use rusqlite::{OptionalExtension, params};

fn failed(e: rusqlite::Error) -> String {
    format!("Could not read or save what a session was given: {e}")
}

impl Store {
    pub(crate) fn save_session_instructions(
        &self,
        thread: &str,
        turn: u64,
        session: &str,
        held: &Held,
    ) -> Result<(), String> {
        let given = serde_json::to_string(&held.given).map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "INSERT OR REPLACE INTO session_instructions(thread_id,turn_number,session,digest,given)
                 VALUES(?1,?2,?3,?4,?5)",
                params![thread, turn as i64, session, held.digest, given],
            )
            .map(|_| ())
            .map_err(failed)
    }

    pub(crate) fn session_instructions(&self, session: &str, through: Option<u64>) -> Result<Option<Held>, String> {
        self.held_instructions(
            "session=?1 AND (?2 IS NULL OR turn_number<=?2) ORDER BY rowid DESC",
            params![session, through.map(|turn| turn as i64)],
        )
    }

    pub(crate) fn started_instructions(&self, thread: &str) -> Result<Option<Held>, String> {
        self.held_instructions("thread_id=?1 ORDER BY turn_number DESC", params![thread])
    }

    fn held_instructions(&self, which: &str, params: impl rusqlite::Params) -> Result<Option<Held>, String> {
        let row: Option<(String, String)> = self
            .conn
            .query_row(
                &format!("SELECT given,digest FROM session_instructions WHERE {which} LIMIT 1"),
                params,
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(failed)?;
        row.map(|(given, digest)| {
            let given = serde_json::from_str(&given).map_err(|e| e.to_string())?;
            Ok(Held { given, digest })
        })
        .transpose()
    }
}
