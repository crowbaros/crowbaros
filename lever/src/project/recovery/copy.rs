use super::keep::{Book, Entry, MAX_POINTS, storage};
use super::{Keeper, ProjectError, Scope, lost};
use crowbar_protocol::lever::{CopyExclusion, CopyFolder};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, ProjectError>;
type Counts = BTreeMap<CopyExclusion, u64>;

pub(crate) fn unavailable() -> ProjectError {
    lost("That recovery point is unavailable for this folder. Choose another starting point.")
}

fn incomplete() -> ProjectError {
    lost("Lever didn’t keep all the files for this recovery point. Choose another starting point.")
}

#[derive(PartialEq, Eq)]
pub(crate) struct SavedStart {
    pub(crate) point: String,
    pub(crate) scope: Scope,
    pub(crate) registered: Vec<String>,
}

pub(in crate::project) struct SavedFiles {
    book: Book,
    entries: BTreeMap<PathBuf, Option<Entry>>,
    pub(in crate::project) omissions: Counts,
}

fn includes(scope: &Scope, root: &CopyFolder) -> bool {
    scope
        .folders
        .iter()
        .any(|folder| root.is(&folder.path, &folder.identity))
}

pub(in crate::project) fn available(state: &Path, project: &str, root: &CopyFolder) -> Result<Vec<String>> {
    let path = Keeper::file(state);
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    conn.busy_timeout(std::time::Duration::from_millis(100))?;
    let mut query = conn.prepare(
        "SELECT p.id,p.scope FROM points p LEFT JOIN copy_coverage c ON c.point=p.id
         WHERE p.project=?1 AND p.parent IS NULL AND NOT p.stopped AND NOT coalesce(c.partial,p.partial)
           AND p.id NOT LIKE 'c-%' AND p.id NOT IN (SELECT point FROM integrations)
         ORDER BY p.number DESC LIMIT ?2",
    )?;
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
    pub(in crate::project) fn read(&self, keeper: &Keeper, project: &str, root: &CopyFolder) -> Result<SavedFiles> {
        if !keeper.settled() {
            return Err(lost("Lever is still saving recovery points. Try again shortly."));
        }
        let book = keeper.open()?;
        book.conn.execute_batch("BEGIN DEFERRED")?;
        let point = book.point(&self.point)?.ok_or_else(unavailable)?;
        if point.scope != self.scope || !includes(&point.scope, root) || point.parent.is_some() {
            return Err(unavailable());
        }
        let (partial, counts) = book
            .conn
            .query_row(
                "SELECT coalesce(c.partial,p.partial),c.omissions FROM points p
             LEFT JOIN copy_coverage c ON c.point=p.id WHERE p.id=?1 AND p.project=?2",
                params![self.point, project],
                |row| Ok((row.get::<_, bool>(0)?, row.get::<_, Option<String>>(1)?)),
            )
            .optional()?
            .ok_or_else(unavailable)?;
        if partial || point.stopped {
            return Err(incomplete());
        }
        let base = point.base()?;
        let prefix = Path::new(&root.path).strip_prefix(base).map_err(|_| unavailable())?;
        let within = |path: &Path| {
            let full = base.join(path);
            full.starts_with(&root.path)
                && !self.scope.excluded.iter().any(|other| full.starts_with(other))
                && !self.scope.folders.iter().any(|other| {
                    other.path != root.path
                        && Path::new(&other.path).starts_with(&root.path)
                        && full.starts_with(&other.path)
                })
        };
        let mut folders = book.folders(&self.point)?;
        if folders.remove(prefix.to_str().ok_or_else(unavailable)?).is_none() {
            return Err(incomplete());
        }
        let files = book.starting(&self.point)?;
        let mut entries = BTreeMap::new();
        let all = folders
            .into_keys()
            .map(|name| (name, None))
            .chain(files.into_iter().map(|(name, file)| (name, Some(file))));
        for (name, file) in all {
            let path = Path::new(&name);
            if within(path) {
                if !super::super::copies::relative(&name) {
                    return Err(incomplete());
                }
                let relative = path.strip_prefix(prefix).map_err(|_| incomplete())?;
                entries.insert(relative.to_owned(), file);
            }
        }
        let omissions = if let Some(counts) = counts {
            let mut counts: BTreeMap<PathBuf, Counts> = serde_json::from_str(&counts).map_err(|_| incomplete())?;
            counts.remove(Path::new(&root.path)).unwrap_or_default()
        } else {
            let skipped = point.missing.iter().filter(|path| within(path)).count() as u64;
            Counts::from([(CopyExclusion::NotKept, skipped)])
        };
        Ok(SavedFiles {
            book,
            entries,
            omissions,
        })
    }
}

impl SavedFiles {
    pub(in crate::project) fn paths(&self) -> impl Iterator<Item = (&Path, bool)> {
        self.entries.iter().map(|(path, file)| (path.as_path(), file.is_none()))
    }

    pub(in crate::project) fn file(&self, path: &Path) -> Result<(Vec<u8>, bool)> {
        let entry = self.entries.get(path).copied().flatten().ok_or_else(incomplete)?;
        let bytes = self
            .book
            .contents(&entry.digest)
            .map_err(|error| storage(&error))?
            .ok_or_else(incomplete)?;
        Ok((bytes, entry.mode & 0o100 != 0))
    }
}
