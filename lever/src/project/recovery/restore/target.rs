use super::*;
use crate::project::entries::group_id;
use rusqlite::params;
use rustix::fs::Dir;

#[derive(Debug, PartialEq, Eq)]
struct Folder {
    identity: String,
    mode: u32,
    group: u32,
    ordinary: bool,
}

impl Folder {
    fn read(dir: &File) -> Result<Self, Trouble> {
        let meta = dir.metadata()?;
        Ok(Self {
            identity: DirectoryIdentity::of(dir)?.0,
            mode: meta.mode() & 0o7777,
            group: group_id(&meta),
            ordinary: meta.uid() == crate::sys::current_uid() && meta.mode() & 0o4000 == 0 && plain(dir),
        })
    }

    fn made_here(&self, name: &str, made: &[Made]) -> bool {
        self.ordinary
            && matches!(self.mode, 0o700 | 0o2700)
            && made.iter().any(|entry| {
                entry.path == name && DirectoryIdentity::of(&entry.folder).is_ok_and(|id| id.0 == self.identity)
            })
    }
}

pub(super) fn deletion(book: &Book, places: &Places<'_>, point: &str, path: &str) -> Result<Option<Place>, Trouble> {
    let tx = book.conn.unchecked_transaction()?;
    let place = places.walk(path, None, |name, dir| {
        if !name.is_empty() {
            let folder = Folder::read(dir)?;
            tx.prepare_cached(
                "INSERT INTO restore_access(point,path,folder,identity,mode,group_id) VALUES (?1,?2,?3,?4,?5,?6)",
            )?
            .execute(params![
                point,
                path,
                name,
                folder.identity,
                folder.ordinary.then_some(folder.mode),
                folder.group
            ])?;
        }
        Ok(())
    })?;
    tx.commit()?;
    Ok(place)
}

struct Saved {
    identity: String,
    mode: Option<u32>,
    group: u32,
}

fn saved_folders(book: &Book, point: &str, path: &str) -> rusqlite::Result<BTreeMap<String, Saved>> {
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

fn empty(place: &Place) -> bool {
    Dir::read_from(&place.folder).is_ok_and(|mut entries| {
        entries.all(|entry| entry.is_ok_and(|item| matches!(item.file_name().to_bytes(), b"." | b"..")))
    })
}

#[derive(Debug, Default)]
pub(in crate::project::recovery) struct Target {
    parents: BTreeMap<String, Folder>,
    file: Option<progress::Identity>,
    create: BTreeMap<String, (u32, u32)>,
    recreated: bool,
}

impl Target {
    fn observe(places: &Places<'_>, path: &str) -> Option<(Self, Option<Place>)> {
        let mut target = Self::default();
        let place = places
            .walk(path, None, |name, dir| {
                target.parents.insert(name.into(), Folder::read(dir)?);
                Ok(())
            })
            .ok()?;
        if let Some(place) = &place {
            target.file = progress::at(place, &place.name).ok()?;
        }
        Some((target, place))
    }

    fn restore_parents(
        &mut self,
        path: &str,
        place: Option<&Place>,
        inherited: Option<u32>,
        saved: &BTreeMap<String, Saved>,
    ) -> bool {
        let path = Path::new(path);
        for parent in path.ancestors().skip(1).take_while(|p| !p.as_os_str().is_empty()) {
            let Some(name) = parent.to_str() else { return false };
            let Some(original) = saved.get(name) else { return false };
            if let Some(now) = self.parents.get(name) {
                if original.identity == now.identity {
                    continue;
                }
                if path.parent() != Some(parent)
                    || !now.ordinary
                    || now.group != original.group
                    || !place.is_some_and(empty)
                {
                    return false;
                }
                self.recreated = true;
            } else {
                let Some(mode) = original.mode else { return false };
                if inherited != Some(original.group) {
                    return false;
                }
                self.create.insert(name.into(), (mode, original.group));
            }
        }
        true
    }

    pub(in crate::project::recovery) fn review(
        places: &Places<'_>,
        book: &Book,
        point: &str,
        change: &Change,
    ) -> rusqlite::Result<Option<Self>> {
        let path = &change.path;
        let Some((mut target, place)) = Self::observe(places, path) else {
            return Ok(None);
        };
        let step = Progress::load(book, point, path)?;
        let created = step.as_ref().and_then(|step| step.created);
        let finished = change.temporary.is_none() && step.as_ref().is_some_and(|step| step.written);
        let parent = Path::new(path).parent().and_then(Path::to_str);
        let saved = step.as_ref().and_then(|step| step.folder.as_ref());
        let same = parent
            .and_then(|name| target.parents.get(name))
            .is_some_and(|folder| saved.is_none_or(|id| *id == folder.identity));
        if !same {
            if !finished || target.file.is_some() {
                return Ok(None);
            }
            if change.before.is_some()
                && (change.after.is_some()
                    || !target.restore_parents(
                        path,
                        place.as_ref(),
                        places.inherited_group(path),
                        &saved_folders(book, point, path)?,
                    ))
            {
                return Ok(None);
            }
        }
        if let Some(file) = target.file
            && created != Some(file)
        {
            if change.before.is_none() {
                if !change
                    .group
                    .is_some_and(|group| created == Some(file.with_group(group)))
                {
                    return Ok(None);
                }
            } else if !finished && matches!(created, Some(progress::Identity::Local(_))) {
                return Ok(None);
            }
        }
        Ok(Some(target))
    }

    pub(in crate::project::recovery) fn original_folder(&self) -> bool {
        !self.recreated && self.create.is_empty()
    }

    pub(in crate::project::recovery) fn modes(&self) -> impl Iterator<Item = (String, u32)> + '_ {
        self.create.iter().map(|(path, (mode, _))| (path.clone(), *mode))
    }

    pub(in crate::project::recovery) fn matches(
        &self,
        places: &Places<'_>,
        path: &str,
        staged: Option<&[Made]>,
    ) -> bool {
        let Some((now, place)) = Self::observe(places, path) else {
            return false;
        };
        if self.file != now.file
            || self
                .parents
                .iter()
                .any(|(name, folder)| now.parents.get(name) != Some(folder))
        {
            return false;
        }
        let Some(made) = staged else {
            return now.parents.len() == self.parents.len() && (!self.recreated || place.as_ref().is_some_and(empty));
        };
        self.create.keys().all(|name| now.parents.contains_key(name))
            && now.parents.iter().all(|(name, folder)| {
                self.parents.contains_key(name)
                    || folder.made_here(name, made)
                        && self.create.get(name).is_none_or(|(_, group)| *group == folder.group)
            })
    }
}
