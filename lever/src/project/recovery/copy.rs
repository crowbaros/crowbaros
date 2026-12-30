use super::super::copies::{ReadSaved, SavedBook, SavedFile, SavedFiles, relative, unavailable};
use super::keep::{Book, MAX_POINTS, storage};
use super::{Keeper, ProjectError, Scope, lost};
use crowbar_protocol::lever::{CopyExclusion, CopyFolder, ProjectCopy};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

type Result<T> = std::result::Result<T, ProjectError>;
type Counts = BTreeMap<CopyExclusion, u64>;

fn incomplete() -> ProjectError {
    lost("Lever didn’t keep all the files for this recovery point. Choose another starting point.")
}

#[derive(PartialEq, Eq)]
pub(crate) struct SavedStart {
    pub(crate) point: String,
    pub(crate) scope: Scope,
    pub(crate) registered: Vec<String>,
}

fn includes(scope: &Scope, root: &CopyFolder) -> bool {
    scope
        .folders
        .iter()
        .any(|folder| root.is(&folder.path, &folder.identity))
        && !scope.excluded_identities.contains(&root.identity)
        && !Path::new(&root.path)
            .ancestors()
            .any(|path| scope.excluded.contains(path))
}

fn boundaries<'a>(scope: &'a Scope, root: &Path) -> BTreeSet<&'a Path> {
    scope
        .excluded
        .iter()
        .map(PathBuf::as_path)
        .chain(scope.folders.iter().map(|folder| Path::new(&folder.path)))
        .filter(|path| *path != root && path.starts_with(root))
        .collect()
}

pub(in crate::project) fn available(state: &Path, project: &str, root: &CopyFolder) -> Result<Vec<String>> {
    let path = Keeper::file(state);
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    conn.busy_timeout(std::time::Duration::from_millis(100))?;
    let complete = if conn.table_exists(None, "copy_coverage")? {
        "LEFT JOIN copy_coverage c ON c.point=p.id WHERE NOT coalesce(c.partial,p.partial)"
    } else {
        "WHERE NOT p.partial"
    };
    let mut query = conn.prepare(&format!(
        "SELECT p.id,p.scope FROM points p {complete}
           AND p.project=?1 AND p.parent IS NULL AND NOT p.stopped
           AND p.id NOT LIKE 'c-%' AND p.id NOT IN (SELECT point FROM integrations)
         ORDER BY p.number DESC LIMIT ?2"
    ))?;
    let rows = query.query_map(params![project, MAX_POINTS], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut selected = Vec::new();
    for row in rows {
        let (id, scope) = row?;
        if serde_json::from_str(&scope).is_ok_and(|scope| includes(&scope, root)) {
            selected.push(id);
        }
    }
    Ok(selected)
}

impl SavedStart {
    pub(crate) fn retained<'a>(
        &self,
        keeper: &'a Keeper,
        project: &str,
        deadline: Instant,
    ) -> Result<MutexGuard<'a, ()>> {
        let until = deadline.min(Instant::now() + Duration::from_secs(2));
        let guard = loop {
            let now = Instant::now();
            if now >= deadline {
                return Err(ProjectError::Cancelled);
            }
            match keeper.restoring.try_lock() {
                Ok(guard) => break guard,
                Err(TryLockError::WouldBlock) if now < until => {
                    std::thread::sleep((until - now).min(Duration::from_millis(10)));
                }
                Err(TryLockError::WouldBlock) => {
                    return Err(lost("Lever is using recovery points. Try again shortly."));
                }
                Err(TryLockError::Poisoned(_)) => return Err(unavailable()),
            }
        };
        let book = keeper.read_only()?.ok_or_else(unavailable)?;
        let retained = book.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM points WHERE id=?1 AND project=?2 AND parent IS NULL AND NOT stopped)",
            params![self.point, project],
            |row| row.get::<_, bool>(0),
        )?;
        if !retained {
            return Err(unavailable());
        }
        Ok(guard)
    }

    pub(crate) fn confirm(&self, current: &Self, root: &CopyFolder) -> Result<()> {
        if self.point != current.point || !includes(&current.scope, root) {
            return Err(unavailable());
        }
        let path = Path::new(&root.path);
        if boundaries(&self.scope, path) != boundaries(&current.scope, path) {
            return Err(lost("The folders in this project changed. Try again."));
        }
        Ok(())
    }

    pub(crate) fn reader(self: Arc<Self>, keeper: Keeper) -> ReadSaved {
        Arc::new(move |project, root| self.read(&keeper, project, root))
    }

    pub(in crate::project) fn read(&self, keeper: &Keeper, project: &str, root: &CopyFolder) -> Result<SavedFiles> {
        if !keeper.settled() {
            return Err(lost("Lever is still saving recovery points. Try again shortly."));
        }
        let book = keeper.read_only()?.ok_or_else(unavailable)?;
        book.conn.execute_batch("BEGIN DEFERRED")?;
        let point = book.point(&self.point)?.ok_or_else(unavailable)?;
        if !includes(&point.scope, root) || !includes(&self.scope, root) || point.parent.is_some() {
            return Err(unavailable());
        }
        let coverage = if book.conn.table_exists(None, "copy_coverage")? {
            "SELECT coalesce(c.partial,p.partial),c.omissions FROM points p
             LEFT JOIN copy_coverage c ON c.point=p.id WHERE p.id=?1 AND p.project=?2"
        } else {
            "SELECT partial,NULL FROM points WHERE id=?1 AND project=?2"
        };
        let (partial, counts) = book
            .conn
            .query_row(coverage, params![self.point, project], |row| {
                Ok((row.get::<_, bool>(0)?, row.get::<_, Option<String>>(1)?))
            })
            .optional()?
            .ok_or_else(unavailable)?;
        if partial || point.stopped {
            return Err(incomplete());
        }
        let base = point.base()?;
        let selected = Path::new(&root.path);
        let prefix = selected.strip_prefix(base).map_err(|_| unavailable())?;
        let before = boundaries(&point.scope, selected);
        let now = boundaries(&self.scope, selected);
        let within = |full: &Path| full.starts_with(selected) && !full.ancestors().any(|dir| before.contains(dir));
        let mut folders = book.folders(&self.point)?;
        if folders.remove(prefix.to_str().ok_or_else(unavailable)?).is_none() {
            return Err(incomplete());
        }
        let files = book.starting(&self.point)?;
        let mut entries = BTreeMap::new();
        let mut separated = 0;
        let all = folders
            .into_keys()
            .map(|name| (name, None))
            .chain(files.into_iter().map(|(name, file)| (name, Some(file))));
        for (name, file) in all {
            let path = Path::new(&name);
            let full = base.join(path);
            if within(&full) && !full.ancestors().skip(1).any(|dir| now.contains(dir)) {
                if !relative(&name) {
                    return Err(incomplete());
                }
                if now.contains(full.as_path()) {
                    separated += 1;
                    continue;
                }
                let relative = path.strip_prefix(prefix).map_err(|_| incomplete())?;
                let entry = file.map(|file| SavedFile {
                    digest: file.digest,
                    executable: file.mode & 0o100 != 0,
                });
                entries.insert(relative.to_owned(), entry);
            }
        }
        let mut omissions = if let Some(counts) = counts {
            let mut counts: BTreeMap<PathBuf, Counts> = serde_json::from_str(&counts).map_err(|_| incomplete())?;
            counts.remove(Path::new(&root.path)).unwrap_or_default()
        } else {
            let skipped = point.missing.iter().filter(|path| within(&base.join(path))).count() as u64;
            Counts::from([(CopyExclusion::NotKept, skipped)])
        };
        if separated > 0 {
            *omissions.entry(CopyExclusion::NotKept).or_default() += separated;
        }
        Ok(SavedFiles {
            entries,
            omissions,
            outside: self
                .registered
                .iter()
                .chain(&self.scope.excluded_identities)
                .chain(&point.scope.excluded_identities)
                .chain(point.scope.folders.iter().map(|folder| &folder.identity))
                .cloned()
                .collect(),
            separate: now
                .into_iter()
                .filter_map(|dir| dir.strip_prefix(selected).ok().map(Path::to_owned))
                .collect(),
            book: Box::new(book),
        })
    }
}

impl SavedBook for Book {
    fn bytes(&self, digest: &[u8; 32]) -> Result<Vec<u8>> {
        self.contents(digest)
            .map_err(|error| storage(&error))?
            .ok_or_else(incomplete)
    }

    fn prepared(&self, copy: &ProjectCopy) -> Result<[u8; 32]> {
        if !self.conn.table_exists(None, "prepared_copies")? {
            return Err(incomplete());
        }
        self.conn
            .query_row(
                "SELECT c.paths FROM prepared_copies c JOIN points p ON p.id=c.point
             WHERE c.point=?1 AND p.project=?2",
                params![super::integration::start_id(copy), copy.project],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(incomplete)
    }
}
