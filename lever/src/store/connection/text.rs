use super::StoreConnection;
use rusqlite::{Connection, OptionalExtension, params};
use std::time::{Duration, Instant};

const SAVE_AFTER: Duration = Duration::from_millis(50);
const BATCH_BYTES: i64 = 8 * 1024;

pub(in crate::store) fn prepare(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TEMP TABLE pending_text (
            turn_id INTEGER NOT NULL, thought TEXT NOT NULL, text TEXT NOT NULL, updated_at INTEGER NOT NULL,
            PRIMARY KEY(turn_id,thought)
         ) WITHOUT ROWID;
         CREATE TEMP TRIGGER save_text BEFORE DELETE ON pending_text
         WHEN EXISTS(SELECT 1 FROM turns WHERE id=OLD.turn_id)
         BEGIN
             INSERT INTO text_parts(turn_id,thought,bytes,text)
             SELECT OLD.turn_id,OLD.thought,ifnull(max(bytes),0)+octet_length(OLD.text),OLD.text
             FROM text_parts WHERE turn_id=OLD.turn_id AND thought=OLD.thought;
             UPDATE threads SET updated_at=OLD.updated_at
             WHERE id=(SELECT thread_id FROM turns WHERE id=OLD.turn_id) AND updated_at<OLD.updated_at;
         END;
         CREATE TEMP VIEW live_turns AS
            SELECT t.*,
                CASE WHEN state='working' THEN answer
                    || ifnull((SELECT group_concat(text,'' ORDER BY bytes) FROM text_parts
                               WHERE turn_id=t.id AND thought=''),'')
                    || ifnull((SELECT text FROM pending_text WHERE turn_id=t.id AND thought=''),'')
                ELSE answer END AS reply,
                octet_length(answer) + CASE WHEN state='working' THEN
                    ifnull((SELECT max(bytes) FROM text_parts WHERE turn_id=t.id AND thought=''),0)
                    + ifnull((SELECT octet_length(text) FROM pending_text WHERE turn_id=t.id AND thought=''),0)
                ELSE 0 END AS reply_bytes
            FROM turns t;
         CREATE TEMP VIEW live_thoughts AS
            SELECT h.*, CASE WHEN t.state='working' THEN h.text
                || ifnull((SELECT group_concat(text,'' ORDER BY bytes) FROM text_parts
                           WHERE turn_id=t.id AND thought=h.id),'')
                || ifnull((SELECT text FROM pending_text WHERE turn_id=t.id AND thought=h.id),'')
            ELSE h.text END AS body
            FROM thoughts h JOIN turns t USING(thread_id,turn_number);",
    )
}

fn failed(e: rusqlite::Error) -> String {
    format!("could not save streamed text: {e}")
}

impl StoreConnection {
    pub(in crate::store) fn text_wait(&self) -> Option<Duration> {
        self.text_deadline
            .get()
            .map(|at| at.saturating_duration_since(Instant::now()))
    }

    pub(in crate::store) fn gather_text(&self, turn: i64, thought: &str, text: &str, now: i64) -> Result<(), String> {
        if text.is_empty() {
            return Ok(());
        }
        if self.text_wait() == Some(Duration::ZERO) {
            self.save_text(None)?;
        }
        let at = Instant::now();
        let mut insert = self
            .db
            .prepare_cached(
                "INSERT INTO pending_text(turn_id,thought,text,updated_at) VALUES(?1,?2,?3,?4)
                 ON CONFLICT(turn_id,thought) DO UPDATE SET text=text||excluded.text,updated_at=excluded.updated_at
                 WHERE octet_length(text)<?5 RETURNING octet_length(text)",
            )
            .map_err(failed)?;
        let mut append = || {
            insert.query_row(params![turn, thought, text, now, BATCH_BYTES], |row| {
                row.get::<_, i64>(0)
            })
        };
        let bytes = match append().optional().map_err(failed)? {
            Some(bytes) => bytes,
            None => {
                self.save_text(None)?;
                append().map_err(failed)?
            }
        };
        if self.text_deadline.get().is_none() {
            self.text_deadline.set(Some(at + SAVE_AFTER));
        }
        if bytes >= BATCH_BYTES {
            self.save_text(None)?;
        }
        Ok(())
    }

    pub(in crate::store) fn save_text(&self, thread: Option<&str>) -> Result<(), String> {
        if self.text_deadline.get().is_none() {
            return Ok(());
        }
        let saved = self
            .db
            .prepare_cached(
                "DELETE FROM pending_text WHERE ?1 IS NULL OR EXISTS(
                    SELECT 1 FROM turns WHERE id=pending_text.turn_id AND thread_id=?1)",
            )
            .and_then(|mut statement| statement.execute([thread]));
        if let Err(err) = saved {
            if thread.is_none() {
                self.text_deadline.set(Some(Instant::now() + SAVE_AFTER));
            }
            return Err(failed(err));
        }
        if self.db.is_autocommit()
            && (thread.is_none()
                || self
                    .db
                    .query_row("SELECT NOT EXISTS(SELECT 1 FROM pending_text)", [], |row| {
                        row.get::<_, bool>(0)
                    })
                    .map_err(failed)?)
        {
            self.text_deadline.set(None);
        }
        Ok(())
    }
}
