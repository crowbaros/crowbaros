use super::*;
use crate::project::entries::group_id;
use rusqlite::params;
use rustix::fs::Dir;
use std::os::unix::ffi::OsStrExt;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Folder {
    pub(super) identity: String,
    pub(super) mode: u32,
    pub(super) group: u32,
    pub(super) ordinary: bool,
}

impl Folder {
    pub(super) fn read(dir: &File) -> Result<Self, Trouble> {
        let meta = dir.metadata()?;
        Ok(Self {
            identity: DirectoryIdentity::of(dir)?.0,
            mode: meta.mode() & 0o7777,
            group: group_id(&meta),
            ordinary: meta.uid() == crate::sys::current_uid() && meta.mode() & 0o4000 == 0 && plain(dir),
        })
    }

    fn private(&self) -> bool {
        self.ordinary && matches!(self.mode, 0o700 | 0o2700)
    }

    pub(super) fn made_here(&self, name: &str, made: &[Made]) -> bool {
        self.private()
            && made.iter().any(|entry| {
                entry.path == name && DirectoryIdentity::of(&entry.folder).is_ok_and(|id| id.0 == self.identity)
            })
    }
}

pub(super) fn stage(
    book: &Book,
    places: &Places<'_>,
    restore: &Restore<'_>,
    file: &Wanted,
    made: &mut Vec<Made>,
) -> Result<Option<Place>, Trouble> {
    let create = file.then.is_some().then_some(&mut *made);
    if !places.integration || file.now.is_some() && file.then.is_some() {
        return places.place(&file.path, create);
    }
    let mut parents = Vec::new();
    let place = places.walk(&file.path, create, |name, dir| {
        if !name.is_empty() {
            parents.push((name.to_owned(), Folder::read(dir)?));
        }
        Ok(())
    })?;
    let tx = book.conn.unchecked_transaction()?;
    for (name, folder) in parents {
        let mode = if file.then.is_none() {
            folder.ordinary.then_some(folder.mode)
        } else if folder.made_here(&name, made) {
            restore.folders.get(&name).copied()
        } else {
            None
        };
        tx.prepare_cached(
            "INSERT INTO restore_access(point,path,folder,identity,mode,group_id) VALUES (?1,?2,?3,?4,?5,?6)",
        )?
        .execute(params![
            restore.id,
            file.path,
            name,
            folder.identity,
            mode,
            folder.group
        ])?;
    }
    tx.commit()?;
    Ok(place)
}

pub(super) struct Saved {
    pub(super) identity: String,
    pub(super) mode: Option<u32>,
    pub(super) group: u32,
    pub(super) recreated: Option<String>,
}

impl Saved {
    fn same_folder(&self, now: &Folder) -> bool {
        self.identity == now.identity && self.group == now.group
    }

    fn matches(&self, now: &Folder) -> bool {
        self.same_folder(now) && (self.mode.is_none() || now.private())
    }

    fn can_finish(&self, now: &Folder) -> bool {
        self.matches(now) || self.same_folder(now) && now.ordinary && self.mode == Some(now.mode)
    }
}

pub(super) fn saved_folders(book: &Book, point: &str, path: &str) -> rusqlite::Result<BTreeMap<String, Saved>> {
    book.conn
        .prepare_cached(
            "SELECT a.folder,a.identity,a.mode,a.group_id,r.identity FROM restore_access a
             LEFT JOIN restore_recreated r USING(point,path,folder) WHERE a.point=?1 AND a.path=?2",
        )?
        .query_map([point, path], |row| {
            Ok((
                row.get(0)?,
                Saved {
                    identity: row.get(1)?,
                    mode: row.get(2)?,
                    group: row.get(3)?,
                    recreated: row.get(4)?,
                },
            ))
        })?
        .collect()
}

fn share_created(book: &Book, id: &str, path: &str, folder: &Path, dir: &File) -> Result<(), Trouble> {
    book.conn
        .prepare_cached(
            "INSERT OR REPLACE INTO restore_recreated(point,path,folder,identity)
             SELECT a.point,a.path,a.folder,?4 FROM points recovery
             JOIN restore_access old ON old.point=('apply-'||recovery.parent) AND old.path=?2 AND old.folder=?3
             JOIN restore_access a ON a.folder=old.folder AND a.identity=old.identity
                 AND a.group_id=old.group_id AND a.mode=old.mode
             JOIN points other ON other.id=a.point AND other.id=('apply-'||other.parent)
                 AND other.project=recovery.project AND other.scope=recovery.scope AND other.parent<>recovery.parent
             JOIN files f ON f.point=a.point AND f.path=a.path AND f.after AND f.digest IS NULL AND f.temporary IS NULL
             WHERE recovery.id=?1",
        )?
        .execute(params![id, path, folder.to_str(), DirectoryIdentity::of(dir)?.0])?;
    Ok(())
}

pub(super) fn recovered_folders(book: &Book, apply: &str) -> rusqlite::Result<BTreeMap<String, String>> {
    book.conn
        .prepare_cached(
            "SELECT a.folder,a.identity FROM restore_access a
         JOIN points p ON p.id=a.point
         JOIN restore_steps s ON s.point=a.point AND s.path=a.path
         JOIN files f ON f.point=a.point AND f.path=a.path
         WHERE p.parent=(SELECT parent FROM points WHERE id=?1) AND p.id<>?1
           AND s.written AND f.after AND f.temporary IS NULL AND f.digest IS NOT NULL
         ORDER BY p.number",
        )?
        .query_map([apply], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect()
}

pub(super) fn remove_unused(book: &Book, places: &Places<'_>, id: &str, apply: &str) -> Result<(), Trouble> {
    let mut cancelled = book.conn.prepare_cached(
        "SELECT DISTINCT a.path FROM restore_access a
         JOIN restore_steps s USING(point,path)
         JOIN files deletion ON deletion.point=?2 AND deletion.path=a.path AND deletion.after
         WHERE a.point=?1 AND a.mode IS NOT NULL AND NOT s.written AND deletion.digest IS NULL
           AND NOT EXISTS (SELECT 1 FROM files f WHERE f.point=a.point AND f.path=a.path)",
    )?;
    let remaining = book.changes(id)?;
    let mut unused = BTreeMap::new();
    for path in cancelled.query_map([id, apply], |row| row.get::<_, String>(0))? {
        let path = path?;
        let saved = saved_folders(book, id, &path)?;
        let mut parent = None;
        let mut same = true;
        let _ = places.walk(&path, None, |name, dir| {
            if !name.is_empty() {
                let now = Folder::read(dir)?;
                let recorded = saved.get(name);
                same &= recorded.is_some_and(|entry| entry.matches(&now));
                if same
                    && recorded.is_some_and(|entry| entry.mode.is_some())
                    && !remaining.iter().any(|file| Path::new(&file.path).starts_with(name))
                    && let Some(parent) = parent.take()
                    && let Some(part) = Path::new(name).file_name()
                {
                    unused.insert(
                        name.to_owned(),
                        Made {
                            parent,
                            folder: dir.try_clone()?,
                            name: part.to_owned(),
                            path: name.into(),
                        },
                    );
                }
            }
            parent = Some(dir.try_clone()?);
            Ok(())
        });
    }
    remove_empty(places, &unused.into_values().collect::<Vec<_>>());
    Ok(())
}

fn verified(
    places: &Places<'_>,
    change: &Change,
    step: &Progress,
    saved: &BTreeMap<String, Saved>,
) -> Option<Vec<(PathBuf, File, u32)>> {
    let mut folders = Vec::new();
    let mut same = true;
    let place = places
        .walk(&change.path, None, |name, dir| {
            if let Some(original) = saved.get(name) {
                let now = Folder::read(dir)?;
                same &= original.can_finish(&now);
                if let Some(mode) = original.mode {
                    folders.push((PathBuf::from(name), dir.try_clone()?, mode));
                }
            }
            Ok(())
        })
        .ok()??;
    let current = place.read(&place.name);
    (same
        && step.written
        && step.created.is_some()
        && progress::at(&place, &place.name).ok()? == step.created
        && current.matches(change.after)
        && current.group() == change.group)
        .then_some(folders)
}

fn only_restored(dir: &File, path: &Path, entries: &BTreeSet<PathBuf>) -> bool {
    let Ok(list) = Dir::read_from(dir) else { return false };
    let mut present = false;
    for entry in list {
        let Ok(item) = entry else { return false };
        let name = OsStr::from_bytes(item.file_name().to_bytes());
        if name == "." || name == ".." {
            continue;
        }
        if !entries.contains(&path.join(name)) {
            return false;
        }
        present = true;
    }
    present
}

pub(super) fn only_staged(
    places: &Places<'_>,
    guarded: &BTreeSet<&Path>,
    restore: &Restore<'_>,
    staged: &[Place],
    restored: &[String],
    made: &[Made],
) -> bool {
    if guarded.is_empty() {
        return true;
    }
    let mut entries = BTreeSet::new();
    let mut folders = BTreeMap::new();
    for folder in made {
        let path = Path::new(&folder.path);
        if let Some(parent) = path.parent().filter(|dir| guarded.contains(*dir)) {
            if !places.still_holds(&folder.parent, &folder.path) || !folder.in_place() {
                return false;
            }
            folders.insert(parent, &folder.parent);
            entries.insert(path.to_owned());
        }
    }
    for (index, (place, file)) in staged.iter().zip(&restore.wanted).enumerate() {
        let Some(parent) = Path::new(&file.path).parent().filter(|dir| guarded.contains(*dir)) else {
            continue;
        };
        let name = if restored.contains(&file.path) {
            place.name.clone()
        } else {
            restore.temporary(index).into()
        };
        if !places.still_holds(&place.folder, &file.path)
            || place.progress.created.is_none()
            || !matches!(progress::at(place, &name), Ok(id) if id == place.progress.created)
            || !place.read(&name).matches_file(file.then.as_ref())
        {
            return false;
        }
        folders.insert(parent, &place.folder);
        entries.insert(parent.join(name));
    }
    folders.len() == guarded.len()
        && folders
            .into_iter()
            .all(|(path, dir)| only_restored(dir, path, &entries))
}

pub(super) fn open_created(book: &Book, places: &Places<'_>, id: &str, done: &Done) -> Result<(), Trouble> {
    let mut collected = BTreeMap::new();
    let mut entries = BTreeSet::new();
    for change in book.changes(id)? {
        if change.before.is_some() || change.temporary.is_none() || !done.restored.contains(&change.path) {
            continue;
        }
        let saved = saved_folders(book, id, &change.path)?;
        if saved.values().any(|folder| folder.mode.is_some())
            && let Some(step) = Progress::load(book, id, &change.path)?
            && let Some(folders) = verified(places, &change, &step, &saved)
        {
            entries.insert(PathBuf::from(&change.path));
            for (path, folder, mode) in folders {
                collected.insert(path, (folder, mode, change.path.clone()));
            }
        }
    }
    for (path, (dir, mode, file)) in collected.into_iter().rev() {
        if only_restored(&dir, &path, &entries) {
            let now = Folder::read(&dir)?;
            if !now.ordinary {
                continue;
            }
            if now.mode != mode {
                if !now.private() {
                    continue;
                }
                fchmod(&dir, Mode::from_raw_mode(mode))?;
                if let Some(settlement) = &places.settlement {
                    settlement.record_edit();
                }
            }
            dir.sync_all()?;
            share_created(book, id, &file, &path, &dir)?;
            entries.insert(path);
        }
    }
    Ok(())
}
