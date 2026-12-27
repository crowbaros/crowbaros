use super::super::ProjectError;
use super::super::history::{Contents, Large, Scope, Snapshot, changed_paths, common_base};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MAX_WAITING: usize = 16;
const MAX_POINTS: i64 = 32;
const MAX_KEPT: i64 = 1 << 30;
const MIN_FREE: u64 = 512 << 20;
const SETTLE_TIME: Duration = Duration::from_secs(4);

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS points (
    number INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    project TEXT NOT NULL,
    parent TEXT REFERENCES points(id) ON DELETE CASCADE,
    at INTEGER NOT NULL,
    scope TEXT NOT NULL,
    missing TEXT NOT NULL,
    partial INTEGER NOT NULL,
    stopped INTEGER NOT NULL,
    ended INTEGER NOT NULL DEFAULT 0,
    interrupted INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS points_by_parent ON points(parent);
CREATE TABLE IF NOT EXISTS contents (
    digest BLOB PRIMARY KEY NOT NULL,
    data BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS files (
    point TEXT NOT NULL REFERENCES points(id) ON DELETE CASCADE,
    after INTEGER NOT NULL,
    path TEXT NOT NULL,
    digest BLOB,
    mode INTEGER NOT NULL,
    temporary TEXT,
    PRIMARY KEY(point,after,path)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS files_by_digest ON files(digest);";

pub(crate) type Digest = [u8; 32];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    pub(super) digest: Digest,
    pub(super) mode: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Change {
    pub(super) path: String,
    pub(super) before: Option<Entry>,
    pub(super) after: Option<Entry>,
    pub(super) temporary: Option<String>,
}

pub(super) struct Point {
    pub(super) id: String,
    pub(super) at: i64,
    pub(super) parent: Option<String>,
    pub(super) scope: Scope,
    pub(super) missing: BTreeSet<PathBuf>,
    pub(super) partial: bool,
    pub(super) stopped: bool,
    pub(super) ended: bool,
}

impl Point {
    pub(super) fn base(&self) -> Result<&Path, ProjectError> {
        common_base(&self.scope.folders).ok_or_else(|| lost("The saved project folder is missing."))
    }
}

struct Left {
    entry: Entry,
    bytes: Option<Vec<u8>>,
}

/// Which files a turn left different, with the contents it left.
pub(crate) struct Ending {
    changes: Vec<(String, Option<Left>)>,
    missing: BTreeSet<PathBuf>,
    partial: bool,
}

impl Ending {
    pub(crate) fn new(before: &Snapshot, after: &mut Snapshot) -> Self {
        let mut large = after.take_large();
        let changes = changed_paths(before, after)
            .into_iter()
            .filter_map(|path| {
                let left = after
                    .files
                    .get(path)
                    .filter(|file| !matches!(file, Contents::WatcherProbe(_)));
                let left = left.map(|contents| {
                    let entry = entry(after, path, contents);
                    let bytes = contents.text().map(|text| text.as_bytes().to_vec());
                    Left {
                        entry,
                        bytes: bytes.or_else(|| large.remove(&entry.digest)),
                    }
                });
                Some((path.to_str()?.to_owned(), left))
            })
            .collect();
        Self {
            changes,
            missing: before.skipped.union(&after.skipped).cloned().collect(),
            partial: before.is_partial() || after.is_partial(),
        }
    }
}

fn entry(snapshot: &Snapshot, path: &Path, contents: &Contents) -> Entry {
    Entry {
        digest: contents.digest(),
        mode: snapshot.modes.get(path).copied().unwrap_or(0o644),
    }
}

/// The start of a turn, still to be saved.
pub(crate) struct Start {
    pub(crate) point: String,
    pub(crate) project: String,
    pub(crate) at: i64,
    pub(crate) scope: Scope,
    pub(crate) snapshot: Arc<Snapshot>,
    pub(crate) large: Large,
}

enum Task {
    Start(Box<Start>),
    End(String, Box<Ending>),
    Prune(BTreeSet<String>),
    Settled(SyncSender<()>),
}

/// Saves recovery points in their own database, in the order they came, away
/// from the thread that serves requests.
#[derive(Clone)]
pub(crate) struct Keeper {
    tasks: SyncSender<Task>,
    path: Arc<PathBuf>,
    pub(super) restoring: Arc<Mutex<()>>,
}

pub(super) fn lost(message: &str) -> ProjectError {
    ProjectError::Filesystem(message.into())
}

pub(super) fn storage(error: &rusqlite::Error) -> ProjectError {
    ProjectError::Storage(if error.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull) {
        "There is not enough free space to keep the current files. Nothing was changed.".into()
    } else {
        format!("Could not use the saved recovery points: {error}")
    })
}

impl From<rusqlite::Error> for Trouble {
    fn from(error: rusqlite::Error) -> Self {
        Self(storage(&error))
    }
}

pub(super) struct Trouble(pub(super) ProjectError);

impl From<ProjectError> for Trouble {
    fn from(error: ProjectError) -> Self {
        Self(error)
    }
}

impl From<Trouble> for ProjectError {
    fn from(trouble: Trouble) -> Self {
        trouble.0
    }
}

impl From<std::io::Error> for Trouble {
    fn from(error: std::io::Error) -> Self {
        Self(lost(&match error.kind() {
            std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded => {
                "There is not enough free space to put the files back. Nothing was changed.".into()
            }
            _ => format!("Could not put the files back. {error}"),
        }))
    }
}

impl From<rustix::io::Errno> for Trouble {
    fn from(error: rustix::io::Errno) -> Self {
        std::io::Error::from(error).into()
    }
}

impl Keeper {
    pub(crate) fn file(state: &Path) -> PathBuf {
        state.join("recovery.db")
    }

    pub(crate) fn start(state: &Path) -> Option<(Self, Receiver<String>)> {
        let path = Arc::new(Self::file(state));
        let (tasks, work) = mpsc::sync_channel(MAX_WAITING);
        let (failed, failures) = mpsc::channel();
        let restoring = Arc::new(Mutex::new(()));
        let (at, lock) = (path.clone(), restoring.clone());
        std::thread::Builder::new()
            .name("recovery-points".into())
            .spawn(move || {
                let mut book = None;
                let mut run = |task: Option<Task>| -> Result<(), ProjectError> {
                    let book = match &mut book {
                        Some(book) => book,
                        none => none.insert(Book::open(&at)?),
                    };
                    match task {
                        None => {
                            let _restoring = lock.lock();
                            super::restore::settle(book)
                        }
                        Some(Task::Start(start)) => book.save_start(&start),
                        Some(Task::End(point, ending)) => book.save_end(&point, &ending),
                        Some(Task::Prune(live)) => book.prune(&live),
                        Some(Task::Settled(_)) => Ok(()),
                    }
                };
                let report = |result: Result<(), ProjectError>| {
                    if let Err(error) = result {
                        let _ = failed.send(error.message().to_owned());
                    }
                };
                report(run(None));
                while let Ok(task) = work.recv() {
                    match task {
                        Task::Settled(done) => drop(done),
                        task => report(run(Some(task))),
                    }
                }
            })
            .ok()?;
        let keeper = Self { tasks, path, restoring };
        Some((keeper, failures))
    }

    fn send(&self, task: Task) -> bool {
        !matches!(
            self.tasks.try_send(task),
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_))
        )
    }

    pub(crate) fn save_start(&self, start: Start) -> bool {
        self.send(Task::Start(Box::new(start)))
    }

    pub(crate) fn save_end(&self, point: String, ending: Ending) -> bool {
        self.send(Task::End(point, Box::new(ending)))
    }

    /// Forgets every point whose turn is gone.
    pub(crate) fn prune(&self, live: BTreeSet<String>) -> bool {
        self.send(Task::Prune(live))
    }

    /// Waits until everything sent so far is saved.
    pub(crate) fn settled(&self) -> bool {
        let (done, wait) = mpsc::sync_channel(1);
        self.send(Task::Settled(done))
            && matches!(
                wait.recv_timeout(SETTLE_TIME),
                Err(mpsc::RecvTimeoutError::Disconnected)
            )
    }

    pub(super) fn open(&self) -> Result<Book, ProjectError> {
        Book::open(&self.path)
    }
}

/// The database of recovery points.
pub(super) struct Book {
    pub(super) conn: Connection,
    pub(super) free: fn(&Path) -> Option<u64>,
    folder: PathBuf,
}

fn free_space(folder: &Path) -> Option<u64> {
    let stat = rustix::fs::statvfs(folder).ok()?;
    Some(stat.f_bavail.saturating_mul(stat.f_frsize))
}

impl Book {
    pub(super) fn open(path: &Path) -> Result<Self, ProjectError> {
        std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .mode(0o600)
            .open(path)
            .map_err(|error| ProjectError::Storage(format!("Could not open the saved recovery points: {error}")))?;
        let open = || {
            let conn = Connection::open(path)?;
            conn.busy_timeout(SETTLE_TIME)?;
            conn.execute_batch(
                "PRAGMA auto_vacuum=INCREMENTAL; PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
                 PRAGMA foreign_keys=ON; PRAGMA secure_delete=ON;",
            )?;
            conn.execute_batch(SCHEMA)?;
            Ok(conn)
        };
        Ok(Self {
            conn: open().map_err(|error| storage(&error))?,
            free: free_space,
            folder: path.parent().unwrap_or(Path::new(".")).to_owned(),
        })
    }

    pub(super) fn has(&self, digest: &Digest) -> rusqlite::Result<bool> {
        self.conn
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM contents WHERE digest=?1)")?
            .query_row([digest], |row| row.get(0))
    }

    pub(super) fn save_start(&mut self, start: &Start) -> Result<(), ProjectError> {
        let snapshot = &start.snapshot;
        let mut files = Vec::new();
        let mut size = 0u64;
        for (path, contents) in &snapshot.files {
            if matches!(contents, Contents::WatcherProbe(_)) {
                continue;
            }
            let Some(name) = path.to_str() else { continue };
            let entry = entry(snapshot, path, contents);
            let bytes = match contents.text() {
                Some(text) => Some(text.as_bytes()),
                None => start.large.get(&entry.digest).map(Vec::as_slice),
            };
            let bytes = bytes.filter(|_| !self.has(&entry.digest).unwrap_or_default());
            size += bytes.map_or(0, <[u8]>::len) as u64;
            files.push((name, entry, bytes));
        }
        if (self.free)(&self.folder).is_some_and(|free| free < size.saturating_add(MIN_FREE)) {
            return Err(ProjectError::Storage(
                "There is too little free space to keep the files from before a turn.".into(),
            ));
        }
        let save = |conn: &mut Connection| -> rusqlite::Result<()> {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            NewPoint {
                id: &start.point,
                project: &start.project,
                parent: None,
                at: start.at,
                scope: &start.scope,
                missing: &snapshot.skipped,
                partial: snapshot.is_partial(),
                stopped: snapshot.is_stopped(),
            }
            .insert(&tx)?;
            for (path, entry, bytes) in &files {
                insert_file(&tx, &start.point, false, path, Some(*entry), None)?;
                if let Some(bytes) = bytes {
                    keep(&tx, &entry.digest, bytes)?;
                }
            }
            tx.commit()
        };
        save(&mut self.conn).map_err(|error| storage(&error))?;
        self.retain()
    }

    fn save_end(&mut self, point: &str, ending: &Ending) -> Result<(), ProjectError> {
        let save = |conn: &mut Connection| -> rusqlite::Result<()> {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let missing = serde_json::json!(&ending.missing).to_string();
            let known = tx.execute(
                "UPDATE points SET ended=1,partial=?2,missing=?3 WHERE id=?1 AND ended=0",
                params![point, ending.partial, missing],
            )?;
            if known == 0 {
                return Ok(());
            }
            for (path, left) in &ending.changes {
                insert_file(&tx, point, true, path, left.as_ref().map(|left| left.entry), None)?;
                if let Some(Left {
                    entry,
                    bytes: Some(bytes),
                }) = left
                {
                    keep(&tx, &entry.digest, bytes)?;
                }
            }
            tx.commit()
        };
        save(&mut self.conn).map_err(|error| storage(&error))
    }

    fn prune(&self, live: &BTreeSet<String>) -> Result<(), ProjectError> {
        self.conn
            .execute(
                "DELETE FROM points WHERE parent IS NULL AND id NOT IN (SELECT value FROM json_each(?1))",
                [serde_json::json!(live).to_string()],
            )
            .map_err(|error| storage(&error))?;
        self.drop_unused().map_err(|error| storage(&error))
    }

    fn retain(&self) -> Result<(), ProjectError> {
        self.retain_within(MAX_POINTS, MAX_KEPT)
            .map_err(|error| storage(&error))
    }

    pub(super) fn retain_within(&self, points: i64, bytes: i64) -> rusqlite::Result<()> {
        self.conn.execute(
            "DELETE FROM points WHERE number IN (SELECT number FROM
                (SELECT number,row_number() OVER (PARTITION BY project ORDER BY number DESC) AS place
                 FROM points WHERE parent IS NULL) WHERE place>?1)",
            [points],
        )?;
        self.drop_unused()?;
        while self.conn.query_row(
            "SELECT coalesce(sum(length(data)),0)>?1 FROM contents",
            [bytes],
            |row| row.get(0),
        )? {
            let dropped = self.conn.execute(
                "DELETE FROM points WHERE number=(SELECT min(number) FROM points WHERE parent IS NULL)
                 AND number<(SELECT max(number) FROM points WHERE parent IS NULL)",
                [],
            )?;
            if dropped == 0 {
                break;
            }
            self.drop_unused()?;
        }
        Ok(())
    }

    fn drop_unused(&self) -> rusqlite::Result<()> {
        self.conn.execute_batch(
            "DELETE FROM contents WHERE NOT EXISTS (SELECT 1 FROM files WHERE files.digest=contents.digest);
             PRAGMA incremental_vacuum;
             PRAGMA wal_checkpoint(TRUNCATE);",
        )
    }

    pub(super) fn point(&self, id: &str) -> Result<Option<Point>, ProjectError> {
        let row = self
            .conn
            .query_row(
                "SELECT id,at,parent,scope,missing,partial,stopped,ended FROM points WHERE id=?1",
                [id],
                |row| {
                    Ok((
                        (row.get(0)?, row.get(1)?, row.get(2)?),
                        (row.get::<_, String>(3)?, row.get::<_, String>(4)?),
                        (row.get(5)?, row.get(6)?, row.get(7)?),
                    ))
                },
            )
            .optional()
            .map_err(|error| storage(&error))?;
        row.map(|((id, at, parent), (scope, missing), (partial, stopped, ended))| {
            let unreadable = |_| ProjectError::Storage("A saved recovery point could not be read.".into());
            Ok(Point {
                id,
                at,
                parent,
                scope: serde_json::from_str(&scope).map_err(unreadable)?,
                missing: serde_json::from_str(&missing).map_err(unreadable)?,
                partial,
                stopped,
                ended,
            })
        })
        .transpose()
    }

    /// What a finished turn or an earlier restore changed.
    pub(super) fn changes(&self, point: &str) -> rusqlite::Result<Vec<Change>> {
        self.conn
            .prepare_cached(
                "SELECT a.path,b.digest,b.mode,a.digest,a.mode,a.temporary FROM files a
                 LEFT JOIN files b ON b.point=a.point AND b.after=0 AND b.path=a.path
                 WHERE a.point=?1 AND a.after=1 ORDER BY a.path",
            )?
            .query_map([point], |row| {
                let entry = |digest: Option<Digest>, mode: Option<u32>| {
                    Some(Entry {
                        digest: digest?,
                        mode: mode?,
                    })
                };
                Ok(Change {
                    path: row.get(0)?,
                    before: entry(row.get(1)?, row.get(2)?),
                    after: entry(row.get(3)?, row.get(4)?),
                    temporary: row.get(5)?,
                })
            })?
            .collect()
    }

    pub(super) fn starting(&self, point: &str) -> rusqlite::Result<BTreeMap<String, Entry>> {
        self.conn
            .prepare_cached("SELECT path,digest,mode FROM files WHERE point=?1 AND after=0 AND digest IS NOT NULL")?
            .query_map([point], |row| {
                Ok((
                    row.get(0)?,
                    Entry {
                        digest: row.get(1)?,
                        mode: row.get(2)?,
                    },
                ))
            })?
            .collect()
    }

    /// Contents as they were saved, or none when they were not kept or no
    /// longer match.
    pub(super) fn contents(&self, digest: &Digest) -> rusqlite::Result<Option<Vec<u8>>> {
        let data: Option<Vec<u8>> = self
            .conn
            .prepare_cached("SELECT data FROM contents WHERE digest=?1")?
            .query_row([digest], |row| row.get(0))
            .optional()?;
        Ok(data.filter(|data| Digest::from(Sha256::digest(data)) == *digest))
    }

    pub(super) fn restores(&self, point: &str) -> rusqlite::Result<Vec<(String, i64, u32, bool)>> {
        self.conn
            .prepare_cached(
                "SELECT id,at,(SELECT count(*) FROM files WHERE point=points.id AND after=1),interrupted
                 FROM points WHERE parent=?1 ORDER BY number DESC LIMIT 32",
            )?
            .query_map([point], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))?
            .collect()
    }
}

pub(super) struct NewPoint<'a> {
    pub(super) id: &'a str,
    pub(super) project: &'a str,
    pub(super) parent: Option<&'a str>,
    pub(super) at: i64,
    pub(super) scope: &'a Scope,
    pub(super) missing: &'a BTreeSet<PathBuf>,
    pub(super) partial: bool,
    pub(super) stopped: bool,
}

impl NewPoint<'_> {
    pub(super) fn insert(&self, conn: &Connection) -> rusqlite::Result<()> {
        conn.execute(
            "INSERT INTO points(id,project,parent,at,scope,missing,partial,stopped) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                self.id,
                self.project,
                self.parent,
                self.at,
                serde_json::json!(self.scope).to_string(),
                serde_json::json!(self.missing).to_string(),
                self.partial,
                self.stopped
            ],
        )?;
        Ok(())
    }
}

pub(super) fn insert_file(
    conn: &Connection,
    point: &str,
    after: bool,
    path: &str,
    entry: Option<Entry>,
    temporary: Option<&str>,
) -> rusqlite::Result<()> {
    conn.prepare_cached("INSERT INTO files(point,after,path,digest,mode,temporary) VALUES (?1,?2,?3,?4,?5,?6)")?
        .execute(params![
            point,
            after,
            path,
            entry.map(|entry| entry.digest),
            entry.map_or(0, |entry| entry.mode),
            temporary
        ])?;
    Ok(())
}

pub(super) fn keep(conn: &Connection, digest: &Digest, bytes: &[u8]) -> rusqlite::Result<()> {
    conn.prepare_cached("INSERT INTO contents(digest,data) VALUES (?1,?2) ON CONFLICT DO NOTHING")?
        .execute(params![digest, bytes])?;
    Ok(())
}
