use super::super::history::{Contents, Large, Scope, Snapshot, changed_paths, common_base};
use super::super::{Folder, ProjectError};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest as _, Sha256};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(crate) const MAX_POINTS: i64 = 32;
const MAX_KEPT: i64 = 1 << 30;
const MIN_FREE: u64 = 512 << 20;
const BUSY_TIME: Duration = Duration::from_secs(4);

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
    staged INTEGER NOT NULL DEFAULT 0,
    ended INTEGER NOT NULL DEFAULT 0,
    interrupted INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS points_by_parent ON points(parent);
CREATE TABLE IF NOT EXISTS copy_coverage (
    point TEXT PRIMARY KEY REFERENCES points(id) ON DELETE CASCADE,
    partial INTEGER NOT NULL,
    omissions TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS prepared_copies (
    point TEXT PRIMARY KEY REFERENCES points(id) ON DELETE CASCADE,
    paths BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS turn_ends (
    point TEXT PRIMARY KEY REFERENCES points(id) ON DELETE CASCADE,
    through INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS restore_selections (
    point TEXT PRIMARY KEY REFERENCES points(id) ON DELETE CASCADE,
    selection TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS restore_sources (
    point TEXT NOT NULL REFERENCES points(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    member TEXT NOT NULL REFERENCES points(id) ON DELETE CASCADE,
    local TEXT NOT NULL,
    PRIMARY KEY(point,path)
) WITHOUT ROWID;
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
CREATE INDEX IF NOT EXISTS files_by_digest ON files(digest);
CREATE TABLE IF NOT EXISTS restore_steps (
    point TEXT NOT NULL REFERENCES points(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    original BLOB,
    created BLOB,
    written INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(point,path)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS restore_folders (
    point TEXT NOT NULL,
    path TEXT NOT NULL,
    identity TEXT NOT NULL,
    PRIMARY KEY(point,path),
    FOREIGN KEY(point,path) REFERENCES restore_steps(point,path) ON DELETE CASCADE
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS restore_access (
    point TEXT NOT NULL,
    path TEXT NOT NULL,
    folder TEXT NOT NULL,
    identity TEXT NOT NULL,
    mode INTEGER,
    group_id INTEGER NOT NULL,
    PRIMARY KEY(point,path,folder),
    FOREIGN KEY(point,path) REFERENCES restore_steps(point,path) ON DELETE CASCADE
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS restore_recreated (
    point TEXT NOT NULL,
    path TEXT NOT NULL,
    folder TEXT NOT NULL,
    identity TEXT NOT NULL,
    PRIMARY KEY(point,path,folder),
    FOREIGN KEY(point,path,folder) REFERENCES restore_access(point,path,folder) ON DELETE CASCADE
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS restore_groups (
    point TEXT NOT NULL REFERENCES points(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    group_id INTEGER NOT NULL,
    PRIMARY KEY(point,path)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS restore_kept (
    parent TEXT NOT NULL REFERENCES points(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    PRIMARY KEY(parent,path)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS integrations (
    number INTEGER PRIMARY KEY AUTOINCREMENT,
    project TEXT NOT NULL,
    point TEXT NOT NULL UNIQUE REFERENCES points(id) ON DELETE CASCADE,
    preview TEXT NOT NULL UNIQUE,
    receipt TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS integrations_by_project ON integrations(project,number);
CREATE TABLE IF NOT EXISTS copy_git_starts (
    point TEXT PRIMARY KEY NOT NULL REFERENCES points(id) ON DELETE CASCADE,
    files TEXT NOT NULL
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS copy_applications (
    copy TEXT PRIMARY KEY NOT NULL,
    start TEXT NOT NULL REFERENCES points(id) ON DELETE CASCADE,
    point TEXT NOT NULL REFERENCES integrations(point) ON DELETE CASCADE,
    revision TEXT NOT NULL,
    evidence TEXT NOT NULL
) WITHOUT ROWID;";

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
    pub(super) group: Option<u32>,
}

pub(super) struct Point {
    pub(super) id: String,
    pub(super) at: i64,
    pub(super) parent: Option<String>,
    pub(super) scope: Scope,
    pub(super) missing: BTreeSet<PathBuf>,
    pub(super) partial: bool,
    pub(super) stopped: bool,
    /// Whether a restore had every file ready, so that it may have begun to
    /// swap them in.
    pub(super) staged: bool,
    pub(super) ended: bool,
}

impl Point {
    pub(super) fn base(&self) -> Result<&Path, ProjectError> {
        common_base(&self.scope.folders).ok_or_else(|| lost("The saved project folder is missing."))
    }

    pub(super) fn folder_at(&self, full: &Path) -> Option<&Folder> {
        self.scope
            .folders
            .iter()
            .filter(|folder| full.starts_with(&folder.path))
            .max_by_key(|folder| folder.path.len())
    }

    pub(super) fn covered_by(&self, scope: &Scope, full: &Path) -> bool {
        self.folder_at(full)
            .is_some_and(|folder| scope.folders.contains(folder))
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
    pub(crate) fn new(before: &Snapshot, mut after: Snapshot) -> Self {
        let mut large = after.take_large();
        let changed: Vec<_> = changed_paths(before, &after).into_iter().map(Path::to_owned).collect();
        let changes = changed
            .into_iter()
            .filter_map(|path| {
                let left = after
                    .files
                    .remove(&path)
                    .filter(|file| !matches!(file, Contents::WatcherProbe(_)));
                let left = left.map(|contents| {
                    let entry = entry(&after, &path, &contents);
                    let bytes = contents.into_text().map(String::into_bytes);
                    Left {
                        entry,
                        bytes: bytes.or_else(|| large.remove(&entry.digest)),
                    }
                });
                Some((path.into_os_string().into_string().ok()?, left))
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

/// The database of recovery points.
pub(super) struct Book {
    pub(super) conn: Connection,
    pub(super) expired_integrations: Vec<String>,
    pub(super) free: fn(&Path) -> Option<u64>,
    folder: PathBuf,
}

fn free_space(folder: &Path) -> Option<u64> {
    let stat = rustix::fs::statvfs(folder).ok()?;
    Some(stat.f_bavail.saturating_mul(stat.f_frsize))
}

fn has_contents(conn: &Connection, digest: &Digest) -> rusqlite::Result<bool> {
    conn.prepare_cached("SELECT EXISTS(SELECT 1 FROM contents WHERE digest=?1)")?
        .query_row([digest], |row| row.get(0))
}

fn connect(path: &Path) -> rusqlite::Result<Connection> {
    let until = Instant::now() + BUSY_TIME;
    loop {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(until.saturating_duration_since(Instant::now()))?;
        match conn.execute_batch(
            "PRAGMA auto_vacuum=INCREMENTAL; PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
             PRAGMA foreign_keys=ON; PRAGMA secure_delete=ON;",
        ) {
            Err(error)
                if error.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy) && Instant::now() < until =>
            {
                drop(conn);
                std::thread::sleep(Duration::from_millis(10));
            }
            result => {
                result?;
                conn.busy_timeout(BUSY_TIME)?;
                conn.execute_batch(SCHEMA)?;
                return Ok(conn);
            }
        }
    }
}

impl Book {
    pub(super) fn open(path: &Path) -> Result<Self, ProjectError> {
        if let Err(error) = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(path)
            && error.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(ProjectError::Storage(format!(
                "Could not open the saved recovery points: {error}"
            )));
        }
        Ok(Self::from_connection(
            path,
            connect(path).map_err(|error| storage(&error))?,
        ))
    }

    pub(super) fn read_only(path: &Path) -> Result<Option<Self>, ProjectError> {
        if !path.try_exists()? {
            return Ok(None);
        }
        let conn =
            Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|error| storage(&error))?;
        conn.busy_timeout(BUSY_TIME).map_err(|error| storage(&error))?;
        Ok(Some(Self::from_connection(path, conn)))
    }

    fn from_connection(path: &Path, conn: Connection) -> Self {
        Self {
            conn,
            expired_integrations: Vec::new(),
            free: free_space,
            folder: path.parent().unwrap_or(Path::new(".")).to_owned(),
        }
    }

    pub(super) fn has(&self, digest: &Digest) -> rusqlite::Result<bool> {
        has_contents(&self.conn, digest)
    }

    pub(super) fn save_start(&mut self, start: &Start) -> Result<(), ProjectError> {
        self.save_start_with_evidence(start, None, None)
    }

    pub(super) fn save_start_with_evidence(
        &mut self,
        start: &Start,
        paths: Option<Digest>,
        git: Option<&str>,
    ) -> Result<(), ProjectError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| storage(&error))?;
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
            let bytes = if bytes.is_some() && has_contents(&tx, &entry.digest).map_err(|error| storage(&error))? {
                None
            } else {
                bytes
            };
            size += bytes.map_or(0, <[u8]>::len) as u64;
            files.push((name, entry, bytes));
        }
        if (self.free)(&self.folder).is_some_and(|free| free < size.saturating_add(MIN_FREE)) {
            return Err(ProjectError::Storage(
                "There is too little free space to keep the files from before a turn.".into(),
            ));
        }
        let save = |tx: rusqlite::Transaction<'_>| -> rusqlite::Result<()> {
            NewPoint {
                id: &start.point,
                project: &start.project,
                parent: None,
                at: start.at,
                scope: &start.scope,
                missing: named(&snapshot.skipped),
                partial: snapshot.is_partial(),
                stopped: snapshot.is_stopped(),
            }
            .insert(&tx)?;
            if let Some(files) = git {
                tx.execute(
                    "INSERT INTO copy_git_starts(point, files) VALUES (?1, ?2)",
                    params![start.point, files],
                )?;
            }
            if let Some(paths) = paths {
                tx.execute(
                    "INSERT INTO prepared_copies(point,paths) VALUES (?1,?2)",
                    params![start.point, paths],
                )?;
            }
            tx.execute(
                "INSERT INTO copy_coverage(point,partial,omissions) VALUES (?1,?2,?3)",
                params![
                    start.point,
                    snapshot.is_partial(),
                    serde_json::json!(snapshot.omissions).to_string()
                ],
            )?;
            for (path, mode) in &snapshot.folders {
                if let Some(path) = path.to_str() {
                    keep_folder(&tx, &start.point, path, *mode)?;
                }
            }
            for (path, entry, bytes) in &files {
                insert_file(&tx, &start.point, false, path, Some(*entry), None)?;
                if let Some(bytes) = bytes {
                    keep(&tx, &entry.digest, bytes)?;
                }
            }
            tx.commit()
        };
        save(tx).map_err(|error| storage(&error))
    }

    pub(super) fn save_end(&mut self, point: &str, ending: &Ending) -> Result<(), ProjectError> {
        let save = |conn: &mut Connection| -> rusqlite::Result<()> {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let missing = serde_json::json!(named(&ending.missing)).to_string();
            let known = tx.execute(
                "UPDATE points SET ended=1,partial=?2,missing=?3 WHERE id=?1 AND ended=0",
                params![point, ending.partial, missing],
            )?;
            if known == 0 {
                return Ok(());
            }
            tx.execute(
                "INSERT INTO turn_ends(point,through) SELECT ?1,max(number) FROM points",
                [point],
            )?;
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

    pub(super) fn expired_links(&self, points: &[String]) -> Result<Vec<String>, ProjectError> {
        let mut query = self.conn.prepare(
            "SELECT value FROM json_each(?1) WHERE NOT EXISTS (SELECT 1 FROM integrations WHERE point=value)",
        )?;
        Ok(query
            .query_map([serde_json::json!(points).to_string()], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub(super) fn prune(&self, live: &BTreeSet<String>) -> Result<(), ProjectError> {
        let mut obsolete = Vec::new();
        let mut query = self
            .conn
            .prepare("SELECT id FROM points WHERE parent IS NULL AND id NOT IN (SELECT point FROM integrations)")?;
        for row in query.query_map([], |row| row.get::<_, String>(0))? {
            let id = row?;
            if let Some((copy, _)) = id.split_once(':')
                && copy.starts_with("c-")
                && (live.contains(copy) || super::super::copies::present(&self.folder.join("copies"), copy))
            {
                continue;
            }
            if !live.contains(&id) {
                obsolete.push(id);
            }
        }
        drop(query);
        self.conn.execute(
            "DELETE FROM points WHERE id IN (SELECT value FROM json_each(?1))",
            [serde_json::json!(obsolete).to_string()],
        )?;
        self.drop_unused().map_err(|error| storage(&error))
    }

    pub(super) fn retain(&self) -> Result<(), ProjectError> {
        self.retain_within(MAX_POINTS, MAX_KEPT)
            .map_err(|error| storage(&error))
    }

    pub(super) fn retain_within(&self, points: i64, bytes: i64) -> rusqlite::Result<()> {
        const UNFINISHED: &str = "SELECT parent FROM points WHERE parent IS NOT NULL AND NOT ended
            UNION ALL SELECT s.member FROM points p JOIN restore_sources s ON s.point=p.id WHERE NOT p.ended";
        self.conn.execute(
            &format!(
                "DELETE FROM points WHERE number IN (SELECT number FROM
                (SELECT number,row_number() OVER (PARTITION BY project ORDER BY number DESC) AS place
                 FROM points WHERE parent IS NULL AND id NOT LIKE 'c-%'
                   AND id NOT IN (SELECT point FROM integrations)) WHERE place>?1)
             AND id NOT IN ({UNFINISHED})"
            ),
            [points],
        )?;
        self.drop_unused()?;
        while self.conn.query_row(
            "SELECT coalesce(sum(length(data)),0)>?1 FROM contents
             WHERE EXISTS(SELECT 1 FROM files f JOIN points p ON p.id=f.point
               WHERE f.digest=contents.digest AND p.id NOT LIKE 'c-%'
                 AND coalesce(p.parent,p.id) NOT IN (SELECT point FROM integrations))",
            [bytes],
            |row| row.get(0),
        )? {
            let dropped = self.conn.execute(
                &format!(
                    "DELETE FROM points WHERE number=(SELECT min(number) FROM points WHERE parent IS NULL
                 AND id NOT LIKE 'c-%' AND id NOT IN (SELECT point FROM integrations) AND id NOT IN ({UNFINISHED}))
                 AND number<(SELECT max(number) FROM points WHERE parent IS NULL AND id NOT LIKE 'c-%'
                              AND id NOT IN (SELECT point FROM integrations))"
                ),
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
                "SELECT id,at,parent,scope,missing,partial,stopped,ended,staged FROM points WHERE id=?1",
                [id],
                |row| {
                    Ok((
                        (row.get(0)?, row.get(1)?, row.get(2)?),
                        (row.get::<_, String>(3)?, row.get::<_, String>(4)?),
                        (row.get(5)?, row.get(6)?, row.get(7)?, row.get(8)?),
                    ))
                },
            )
            .optional()
            .map_err(|error| storage(&error))?;
        row.map(
            |((id, at, parent), (scope, missing), (partial, stopped, ended, staged))| {
                let unreadable = |_| ProjectError::Storage("A saved recovery point could not be read.".into());
                Ok(Point {
                    id,
                    at,
                    parent,
                    scope: serde_json::from_str(&scope).map_err(unreadable)?,
                    missing: serde_json::from_str(&missing).map_err(unreadable)?,
                    partial,
                    stopped,
                    staged,
                    ended,
                })
            },
        )
        .transpose()
    }

    /// What a finished turn or an earlier restore changed.
    pub(super) fn changes(&self, point: &str) -> rusqlite::Result<Vec<Change>> {
        self.conn
            .prepare_cached(
                "SELECT a.path,b.digest,b.mode,a.digest,a.mode,a.temporary,g.group_id FROM files a
                 LEFT JOIN files b ON b.point=a.point AND b.after=0 AND b.path=a.path
                 LEFT JOIN restore_groups g ON g.point=a.point AND g.path=a.path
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
                    group: row.get(6)?,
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

    pub(super) fn later_points(&self, point: &str) -> rusqlite::Result<BTreeSet<String>> {
        self.conn
            .prepare_cached(
                "SELECT p.id FROM turn_ends e JOIN points p ON p.number>e.through
             JOIN points first ON first.id=e.point WHERE e.point=?1 AND p.parent IS NULL AND p.project=first.project",
            )?
            .query_map([point], |row| row.get(0))?
            .collect()
    }

    /// The permissions of the folders there were before a turn.
    pub(super) fn folders(&self, point: &str) -> rusqlite::Result<BTreeMap<String, u32>> {
        self.conn
            .prepare_cached("SELECT path,mode FROM files WHERE point=?1 AND after=0 AND digest IS NULL")?
            .query_map([point], |row| Ok((row.get(0)?, row.get(1)?)))?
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

    pub(super) fn kept_beside(&self, parent: &str) -> rusqlite::Result<Vec<String>> {
        self.conn
            .prepare_cached("SELECT path FROM restore_kept WHERE parent=?1 ORDER BY path")?
            .query_map([parent], |row| row.get(0))?
            .collect()
    }

    pub(super) fn receipts_with_kept_files(&self, project: &str, selection: &str) -> rusqlite::Result<Vec<String>> {
        self.conn
            .prepare_cached(
                "SELECT DISTINCT k.parent FROM restore_kept k JOIN restore_selections s ON s.point=k.parent
                 JOIN points p ON p.id=k.parent WHERE p.project=?1 AND s.selection=?2",
            )?
            .query_map([project, selection], |row| row.get(0))?
            .collect()
    }

    pub(super) fn sources(&self, point: &str) -> rusqlite::Result<BTreeMap<String, (String, String)>> {
        self.conn
            .prepare_cached("SELECT path,member,local FROM restore_sources WHERE point=?1")?
            .query_map([point], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?))))?
            .collect()
    }

    pub(super) fn selection_parents(&self, project: &str, selection: &str) -> rusqlite::Result<Vec<String>> {
        self.conn
            .prepare_cached(
                "SELECT DISTINCT p.parent FROM restore_selections s JOIN points p ON p.id=s.point
                 WHERE p.project=?1 AND s.selection=?2",
            )?
            .query_map([project, selection], |row| row.get(0))?
            .collect()
    }

    pub(super) fn restores(
        &self,
        points: &[String],
        selection: Option<&str>,
    ) -> rusqlite::Result<Vec<(String, i64, u32, bool)>> {
        self.conn
            .prepare_cached(
                "SELECT id,at,(SELECT count(*) FROM files WHERE point=points.id AND after=1 AND temporary IS NULL),
                        interrupted OR NOT ended
                 FROM points LEFT JOIN restore_selections s ON s.point=points.id
                 WHERE parent IN (SELECT value FROM json_each(?1)) AND s.selection IS ?2 ORDER BY number DESC LIMIT 32",
            )?
            .query_map(params![serde_json::json!(points).to_string(), selection], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect()
    }
}

fn named(paths: &BTreeSet<PathBuf>) -> BTreeSet<Cow<'_, str>> {
    paths.iter().map(|path| path.to_string_lossy()).collect()
}

pub(super) struct NewPoint<'a> {
    pub(super) id: &'a str,
    pub(super) project: &'a str,
    pub(super) parent: Option<&'a str>,
    pub(super) at: i64,
    pub(super) scope: &'a Scope,
    pub(super) missing: BTreeSet<Cow<'a, str>>,
    pub(super) partial: bool,
    pub(super) stopped: bool,
}

impl NewPoint<'_> {
    pub(super) fn insert(&self, conn: &Connection) -> rusqlite::Result<()> {
        let scope =
            serde_json::to_string(self.scope).map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))?;
        conn.execute(
            "INSERT INTO points(id,project,parent,at,scope,missing,partial,stopped) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                self.id,
                self.project,
                self.parent,
                self.at,
                scope,
                serde_json::json!(&self.missing).to_string(),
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

pub(super) fn keep_folder(conn: &Connection, point: &str, path: &str, mode: u32) -> rusqlite::Result<()> {
    conn.prepare_cached("INSERT INTO files(point,after,path,mode) VALUES (?1,0,?2,?3)")?
        .execute(params![point, path, mode])?;
    Ok(())
}

pub(super) fn keep(conn: &Connection, digest: &Digest, bytes: &[u8]) -> rusqlite::Result<()> {
    conn.prepare_cached("INSERT INTO contents(digest,data) VALUES (?1,?2) ON CONFLICT DO NOTHING")?
        .execute(params![digest, bytes])?;
    Ok(())
}
