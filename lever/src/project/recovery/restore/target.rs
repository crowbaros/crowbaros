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
        recovered: &BTreeMap<String, String>,
    ) -> bool {
        let path = Path::new(path);
        for parent in path.ancestors().skip(1).take_while(|p| !p.as_os_str().is_empty()) {
            let Some(name) = parent.to_str() else { return false };
            let Some(original) = saved.get(name) else { return false };
            if let Some(now) = self.parents.get(name) {
                if original.identity == now.identity {
                    continue;
                }
                if !now.ordinary || now.group != original.group {
                    return false;
                }
                if recovered.get(name) == Some(&now.identity) {
                    continue;
                }
                if path.parent() != Some(parent) || !place.is_some_and(empty) {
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
                        &recovered_folders(book, point)?,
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
