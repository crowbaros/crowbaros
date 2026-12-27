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

    pub(super) fn made_here(&self, name: &str, made: &[Made]) -> bool {
        self.ordinary
            && matches!(self.mode, 0o700 | 0o2700)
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
}

pub(super) fn saved_folders(book: &Book, point: &str, path: &str) -> rusqlite::Result<BTreeMap<String, Saved>> {
    book.conn
        .prepare_cached("SELECT folder,identity,mode,group_id FROM restore_access WHERE point=?1 AND path=?2")?
        .query_map([point, path], |row| {
            Ok((
                row.get(0)?,
                Saved {
                    identity: row.get(1)?,
                    mode: row.get(2)?,
                    group: row.get(3)?,
                },
            ))
        })?
        .collect()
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
                same &= now.identity == original.identity && now.group == original.group;
                if let Some(mode) = original.mode {
                    same &= now.ordinary && matches!(now.mode, 0o700 | 0o2700);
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
            entries.insert(PathBuf::from(change.path));
            for (path, folder, mode) in folders {
                collected.insert(path, (folder, mode));
            }
        }
    }
    for (path, (dir, mode)) in collected.into_iter().rev() {
        if only_restored(&dir, &path, &entries) {
            fchmod(&dir, Mode::from_raw_mode(mode))?;
            dir.sync_all()?;
            entries.insert(path);
        }
    }
    Ok(())
}
