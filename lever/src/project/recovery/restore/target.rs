use super::access::{Folder, Saved, recovered_folders, saved_folders};
use super::*;
use rustix::fs::Dir;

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
    empty_parent: Option<String>,
    recreated: bool,
    pub(in crate::project::recovery) changed_group: bool,
}

impl Target {
    fn observe(places: &Places<'_>, path: &str) -> Option<Self> {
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
        Some(target)
    }

    fn restore_parents(
        &mut self,
        places: &Places<'_>,
        path: &str,
        saved: &BTreeMap<String, Saved>,
        recovered: &BTreeMap<String, String>,
    ) -> bool {
        let Some(parent_place) = places.nearest(path) else {
            return false;
        };
        let inherited = parent_place.inherited_group();
        let path = Path::new(path);
        for parent in path.ancestors().skip(1).take_while(|p| !p.as_os_str().is_empty()) {
            let Some(name) = parent.to_str() else { return false };
            let Some(original) = saved.get(name) else {
                if !saved.is_empty() {
                    return false;
                }
                let Some(group) = inherited else { return false };
                if let Some(now) = self.parents.get(name) {
                    if !now.ordinary || now.group != group {
                        return false;
                    }
                    if recovered.get(name) == Some(&now.identity) {
                        continue;
                    }
                    if self.create.is_empty() {
                        return false;
                    }
                    self.empty_parent.get_or_insert_with(|| name.into());
                } else {
                    self.create.insert(name.into(), (0o700, group));
                }
                continue;
            };
            if let Some(now) = self.parents.get(name) {
                if original.identity == now.identity {
                    continue;
                }
                if !now.ordinary || now.group != original.group {
                    return false;
                }
                if recovered.get(name) == Some(&now.identity) || original.recreated.as_ref() == Some(&now.identity) {
                    continue;
                }
                if path.parent() != Some(parent) {
                    return false;
                }
                self.empty_parent = Some(name.into());
            } else {
                let Some(mode) = original.mode else { return false };
                if inherited != Some(original.group) {
                    return false;
                }
                self.create.insert(name.into(), (mode, original.group));
            }
        }
        self.empty_parent.is_none() || empty(&parent_place)
    }

    pub(in crate::project::recovery) fn review(
        places: &Places<'_>,
        book: &Book,
        point: &str,
        change: &Change,
    ) -> rusqlite::Result<Option<Self>> {
        let path = &change.path;
        let Some(mut target) = Self::observe(places, path) else {
            return Ok(None);
        };
        let step = Progress::load(book, point, path)?;
        let created = step.as_ref().and_then(|step| step.created);
        let finished = match &step {
            Some(step) if !step.written || change.temporary.is_some() => return Ok(None),
            Some(_) => true,
            None => book.conn.query_row(
                "SELECT ended AND staged AND NOT interrupted FROM points WHERE id=?1",
                [point],
                |row| row.get::<_, bool>(0),
            )?,
        };
        let parent = Path::new(path).parent().and_then(Path::to_str);
        let saved = step.as_ref().and_then(|step| step.folder.as_ref());
        let same = parent
            .and_then(|name| target.parents.get(name))
            .is_some_and(|folder| saved.is_none_or(|id| *id == folder.identity));
        if !same {
            if !finished || target.file.is_some() {
                return Ok(None);
            }
            target.recreated = true;
            if change.before.is_some()
                && (change.after.is_some()
                    || !target.restore_parents(
                        places,
                        path,
                        &saved_folders(book, point, path)?,
                        &recovered_folders(book, point)?,
                    ))
            {
                return Ok(None);
            }
        }
        if change.before.is_none()
            && let Some(file) = target.file
            && created != Some(file)
        {
            if !file.only_group_changed(created) {
                return Ok(None);
            }
            target.changed_group = true;
        }
        Ok(Some(target))
    }

    pub(in crate::project::recovery) fn can_check(&self) -> bool {
        !self.recreated && self.create.is_empty() && !self.changed_group
    }

    pub(in crate::project::recovery) fn modes(&self) -> impl Iterator<Item = (String, u32)> + '_ {
        self.create.iter().map(|(path, (mode, _))| (path.clone(), *mode))
    }

    pub(super) fn guarded(&self) -> impl Iterator<Item = &Path> {
        self.empty_parent.iter().chain(self.create.keys()).map(Path::new)
    }

    fn accepts(&self, name: &str, folder: &Folder, made: &[Made]) -> bool {
        if let Some(saved) = self.parents.get(name) {
            return folder == saved;
        }
        folder.made_here(name, made) && self.create.get(name).is_none_or(|(_, group)| *group == folder.group)
    }

    pub(super) fn can_create(&self, name: &str, dir: &File, made: &[Made]) -> bool {
        let Some(parent) = Path::new(name).parent().and_then(Path::to_str) else {
            return false;
        };
        self.create.contains_key(name) && Folder::read(dir).is_ok_and(|folder| self.accepts(parent, &folder, made))
    }

    pub(in crate::project::recovery) fn matches(
        &self,
        places: &Places<'_>,
        path: &str,
        staged: Option<&[Made]>,
    ) -> bool {
        let Some(now) = Self::observe(places, path) else {
            return false;
        };
        if self.changed_group
            || self.file != now.file
            || self
                .parents
                .iter()
                .any(|(name, folder)| now.parents.get(name) != Some(folder))
        {
            return false;
        }
        let Some(made) = staged else {
            return now.parents.len() == self.parents.len()
                && (self.empty_parent.is_none() || places.nearest(path).as_ref().is_some_and(empty));
        };
        self.create.keys().all(|name| now.parents.contains_key(name))
            && now
                .parents
                .iter()
                .all(|(name, folder)| self.accepts(name, folder, made))
    }
}
