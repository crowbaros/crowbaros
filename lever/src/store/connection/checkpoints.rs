use super::StoreConnection;
use crate::disk_worker::DiskWorker;
use rusqlite::{Connection, OpenFlags};
use std::path::Path;
use std::sync::mpsc::TrySendError;
use std::time::Duration;

pub(super) struct Checkpoints {
    worker: DiskWorker<()>,
    changes: u64,
    threshold: i64,
}

fn checkpoint_if_due(db: &Connection, threshold: i64) -> rusqlite::Result<()> {
    let pages: i64 = db.query_row("PRAGMA main.wal_checkpoint(NOOP)", [], |row| row.get(1))?;
    if pages >= threshold {
        db.execute_batch("PRAGMA main.wal_checkpoint(PASSIVE)")?;
    }
    Ok(())
}

impl StoreConnection {
    pub(in crate::store) fn start_checkpoints(&mut self, path: &Path) -> Result<(), String> {
        let failed = |err| format!("could not set up database checkpoints: {err}");
        let threshold: i64 = self
            .db
            .pragma_query_value(None, "wal_autocheckpoint", |row| row.get(0))
            .map_err(failed)?;
        if threshold <= 0 {
            return Ok(());
        }
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(failed)?;
        db.busy_timeout(Duration::ZERO).map_err(failed)?;
        db.pragma_update(None, "synchronous", "NORMAL").map_err(failed)?;
        let worker = DiskWorker::start("wal-checkpoint", 1, move |()| {
            let _ = checkpoint_if_due(&db, threshold);
        })
        .map_err(|err| format!("could not start database checkpoints: {err}"))?;
        self.db.pragma_update(None, "wal_autocheckpoint", 0).map_err(failed)?;
        self.checkpoints = Some(Checkpoints {
            worker,
            changes: 0,
            threshold,
        });
        Ok(())
    }

    pub(in crate::store) fn schedule_checkpoint(&mut self) {
        let Some(checkpoints) = &mut self.checkpoints else {
            return;
        };
        let changes = self.db.total_changes();
        if changes == checkpoints.changes {
            return;
        }
        checkpoints.changes = changes;
        if let Err(TrySendError::Disconnected(())) = checkpoints.worker.offer(()) {
            let _ = self.db.pragma_update(None, "wal_autocheckpoint", checkpoints.threshold);
            self.checkpoints = None;
        }
    }
}
