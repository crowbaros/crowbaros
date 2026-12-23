use super::Store;
use crowbar_protocol::lever::SessionInstructions;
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
        digest: &str,
        given: &SessionInstructions,
    ) -> Result<(), String> {
        let given = serde_json::to_string(given).map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "INSERT OR REPLACE INTO session_instructions(thread_id,turn_number,session,digest,given)
                 VALUES(?1,?2,?3,?4,?5)",
                params![thread, turn as i64, session, digest, given],
            )
            .map(|_| ())
            .map_err(failed)
    }

    pub(crate) fn session_instructions(&self, session: &str, through: Option<u64>) -> Result<Option<String>, String> {
        self.conn
            .query_row(
                "SELECT digest FROM session_instructions WHERE session=?1 AND (?2 IS NULL OR turn_number<=?2)
                 ORDER BY rowid DESC LIMIT 1",
                params![session, through.map(|turn| turn as i64)],
                |row| row.get(0),
            )
            .optional()
            .map_err(failed)
    }

    pub(crate) fn started_instructions(&self, thread: &str) -> Result<Option<(SessionInstructions, String)>, String> {
        let row: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT given,digest FROM session_instructions WHERE thread_id=?1 ORDER BY turn_number DESC LIMIT 1",
                [thread],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(failed)?;
        Ok(row.and_then(|(given, digest)| Some((serde_json::from_str(&given).ok()?, digest))))
    }
}
