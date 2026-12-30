use super::StoreConnection;
use rusqlite::functions::FunctionFlags;
use rusqlite::{Connection, OptionalExtension, params};
use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

const SAVE_AFTER: Duration = Duration::from_millis(50);
const RETRY_AFTER: Duration = Duration::from_millis(250);
const BATCH_BYTES: usize = 8 * 1024;

#[derive(Default)]
pub(super) struct Batches {
    pending: RefCell<Vec<Batch>>,
    warning: Cell<Option<String>>,
}

struct Batch {
    thread: String,
    turn: i64,
    thought: String,
    deadline: Instant,
    blocked: bool,
}

enum Save<'a> {
    Due(Instant),
    All,
    Thread(&'a str),
    Turn(i64),
    Stream(i64, &'a str),
}

impl Save<'_> {
    fn includes(&self, batch: &Batch) -> bool {
        match self {
            Self::Due(now) => batch.deadline <= *now,
            Self::All => true,
            Self::Thread(thread) => *thread == batch.thread,
            Self::Turn(turn) => *turn == batch.turn,
            Self::Stream(turn, thought) => *turn == batch.turn && *thought == batch.thought,
        }
    }
}

pub(in crate::store) fn prepare(db: &Connection) -> rusqlite::Result<()> {
    db.create_scalar_function(
        "can_record_scope",
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| Ok(crate::store::can_record_scope(ctx.get_raw(0).as_str()?)),
    )?;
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
        self.text
            .pending
            .borrow()
            .iter()
            .map(|batch| batch.deadline)
            .min()
            .map(|at| at.saturating_duration_since(Instant::now()))
    }

    pub(in crate::store) fn retrying_text(&self, thread: &str) -> bool {
        self.text
            .pending
            .borrow()
            .iter()
            .any(|batch| batch.thread == thread && batch.blocked)
    }

    pub(in crate::store) fn gather_text(
        &self,
        thread: &str,
        turn: i64,
        thought: &str,
        text: &str,
        now: i64,
    ) -> Result<(), String> {
        if text.is_empty() {
            return Ok(());
        }
        self.save_ready();
        let at = Instant::now();
        let mut insert = self
            .db
            .prepare_cached(
                "INSERT INTO pending_text(turn_id,thought,text,updated_at) VALUES(?1,?2,?3,?4)
                 ON CONFLICT(turn_id,thought) DO UPDATE SET text=text||excluded.text,updated_at=excluded.updated_at
                 WHERE octet_length(text)+octet_length(excluded.text)<=?5 RETURNING octet_length(text)",
            )
            .map_err(failed)?;
        let mut append = || {
            insert.query_row(params![turn, thought, text, now, BATCH_BYTES as i64], |row| {
                row.get::<_, i64>(0)
            })
        };
        let stream = Save::Stream(turn, thought);
        if text.len() > BATCH_BYTES {
            self.save(&stream)?;
            let tx = self.db.unchecked_transaction().map_err(failed)?;
            append().map_err(failed)?;
            self.write_batch(turn, thought)?;
            return tx.commit().map_err(failed);
        }
        let bytes = match append().optional().map_err(failed)? {
            Some(bytes) => bytes,
            None => {
                self.save(&stream)?;
                append().map_err(failed)?
            }
        } as usize;
        if bytes == text.len() {
            let mut pending = self.text.pending.borrow_mut();
            pending.retain(|batch| !stream.includes(batch));
            pending.push(Batch {
                thread: thread.into(),
                turn,
                thought: thought.into(),
                deadline: at + SAVE_AFTER,
                blocked: false,
            });
        }
        if bytes == BATCH_BYTES {
            for batch in self.text.pending.borrow_mut().iter_mut() {
                if stream.includes(batch) && !batch.blocked {
                    batch.deadline = at;
                }
            }
            self.save_ready();
        }
        Ok(())
    }

    fn write_batch(&self, turn: i64, thought: &str) -> Result<(), String> {
        self.db
            .prepare_cached("DELETE FROM pending_text WHERE turn_id=?1 AND thought=?2")
            .and_then(|mut delete| delete.execute(params![turn, thought]))
            .map(drop)
            .map_err(failed)
    }

    fn save(&self, which: &Save<'_>) -> Result<(), String> {
        let mut failure = None;
        self.text.pending.borrow_mut().retain_mut(|batch| {
            if !which.includes(batch) {
                return true;
            }
            match self.write_batch(batch.turn, &batch.thought) {
                Ok(()) => !self.db.is_autocommit(),
                Err(error) => {
                    if !batch.blocked || !matches!(which, Save::Due(_)) {
                        failure.get_or_insert(error);
                    }
                    batch.blocked = true;
                    batch.deadline = Instant::now() + RETRY_AFTER;
                    true
                }
            }
        });
        failure.map_or(Ok(()), Err)
    }

    fn try_save(&self, which: &Save<'_>) {
        if let Err(error) = self.save(which) {
            self.text.warning.set(Some(error));
        }
    }

    fn save_ready(&self) {
        self.try_save(&Save::Due(Instant::now()));
    }

    pub(in crate::store) fn save_before_answer(&self, turn: i64) {
        self.try_save(&Save::Turn(turn));
    }

    pub(in crate::store) fn save_due_text(&self) -> Option<String> {
        self.save_ready();
        self.text.warning.take()
    }

    pub(in crate::store) fn save_text(&self, thread: Option<&str>) -> Result<(), String> {
        self.save(&thread.map_or(Save::All, Save::Thread))
    }
}
