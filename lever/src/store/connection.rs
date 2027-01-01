use super::RecoveringReminder;
use rusqlite::{Connection, OpenFlags};
use std::collections::BTreeSet;
use std::ops::Deref;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

mod checkpoints;
pub(super) mod text;

pub(super) struct StoreConnection {
    checkpoints: Option<checkpoints::Checkpoints>,
    db: Connection,
    text: text::Batches,
    request_ends: PendingIds,
    deferred_requests: PendingIds,
    desktop_ends: PendingIds,
    desktop_running: PendingIds,
    recovering_reminders: Vec<RecoveringReminder>,
}

impl StoreConnection {
    pub(super) fn reader(path: &Path) -> rusqlite::Result<Connection> {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        text::prepare(&db)?;
        Ok(db)
    }

    pub(super) fn new(db: Connection) -> Result<Self, String> {
        let request_ends = PendingIds::register(&db, "request_ended")?;
        let deferred_requests = PendingIds::register(&db, "request_deferred")?;
        let desktop_ends = PendingIds::register(&db, "desktop_ask_ended")?;
        let desktop_running = PendingIds::register(&db, "desktop_running")?;
        Ok(Self {
            checkpoints: None,
            db,
            text: text::Batches::default(),
            request_ends,
            deferred_requests,
            desktop_ends,
            desktop_running,
            recovering_reminders: Vec::new(),
        })
    }

    pub(super) fn collect_recovering_reminders(&mut self) -> Result<(), String> {
        self.recovering_reminders = self
            .db
            .prepare(
                "SELECT r.thread_id,r.turn_number,h.request_id FROM unsent_reminders r
                 LEFT JOIN held_access h ON h.turn_id=r.turn ORDER BY r.turn",
            )
            .and_then(|mut query| {
                query
                    .query_map([], |row| {
                        Ok(RecoveringReminder {
                            thread: row.get(0)?,
                            turn: row.get::<_, i64>(1)? as u64,
                            request: row.get(2)?,
                        })
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(|e| format!("Could not identify the reminders to recover. {e}"))?;
        Ok(())
    }

    pub(super) fn take_recovering_reminders(&mut self) -> Vec<RecoveringReminder> {
        std::mem::take(&mut self.recovering_reminders)
    }

    pub(super) fn request_end_pending(&self, id: &str, pending: bool) {
        self.request_ends.set(id, pending);
    }

    pub(super) fn set_request_deferred(&self, id: &str, deferred: bool) {
        self.deferred_requests.set(id, deferred);
    }

    pub(super) fn set_desktop_running(&self, turn: &str, running: bool) {
        self.desktop_running.set(turn, running);
    }

    pub(super) fn desktop_end_pending(&self, id: &str, pending: bool) {
        self.desktop_ends.set(id, pending);
    }

    pub(super) fn finish_checkpoints(&mut self) {
        self.checkpoints = None;
    }

    pub(super) fn close(mut self) -> rusqlite::Result<()> {
        self.finish_checkpoints();
        self.db.close().map_err(|(_, err)| err)
    }
}

impl Deref for StoreConnection {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        &self.db
    }
}

struct PendingIds(Arc<Mutex<BTreeSet<String>>>);

impl PendingIds {
    fn register(conn: &Connection, name: &str) -> Result<Self, String> {
        let ids = Arc::new(Mutex::new(BTreeSet::<String>::new()));
        let pending = Arc::clone(&ids);
        conn.create_scalar_function(name, 1, rusqlite::functions::FunctionFlags::SQLITE_UTF8, move |ctx| {
            let id = ctx.get_raw(0).as_str()?;
            Ok(pending.lock().unwrap_or_else(PoisonError::into_inner).contains(id))
        })
        .map_err(|err| format!("could not track pending answers: {err}"))?;
        Ok(Self(ids))
    }

    fn set(&self, id: &str, pending: bool) {
        let mut ids = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if pending {
            ids.insert(id.to_owned());
        } else {
            ids.remove(id);
        }
    }
}
