use super::*;

pub(super) struct Part<'a> {
    pub(super) member: &'a Member,
    pub(super) point: Point,
    pub(super) reported: Reported,
}

impl Part<'_> {
    pub(super) fn other_threads(&self, path: &str) -> impl Iterator<Item = String> {
        self.reported
            .during
            .get(path)
            .into_iter()
            .chain(self.reported.since.get(path))
            .flatten()
            .filter(|thread| !thread.is_empty() && **thread != self.member.thread)
            .cloned()
    }
}

pub(super) struct Selection<'a> {
    pub(super) parts: Vec<Part<'a>>,
    pub(super) current: Vec<&'a Scope>,
    pub(super) saved: Scope,
    parent: String,
    key: Option<String>,
    pub(super) kept: BTreeSet<String>,
    pub(super) restores: Vec<RecoveryRecord>,
    pub(super) incomplete: bool,
}

pub(super) struct Journal<'a> {
    pub(super) key: Option<&'a str>,
    pub(super) folders: BTreeMap<String, u32>,
    pub(super) sources: BTreeMap<String, (String, String)>,
}

fn combine<'a>(mut scopes: impl Iterator<Item = &'a Scope>) -> Result<Scope, ProjectError> {
    let mut scope = scopes.next().ok_or_else(missing)?.clone();
    for other in scopes {
        for folder in &other.folders {
            if !scope.folders.contains(folder) {
                scope.folders.push(folder.clone());
            }
        }
        scope.excluded.extend(other.excluded.iter().cloned());
        scope
            .excluded_identities
            .extend(other.excluded_identities.iter().cloned());
    }
    Ok(scope)
}

fn missing() -> ProjectError {
    lost("The files from before this work were not kept, or are no longer kept.")
}

impl<'a> Selection<'a> {
    fn parts(book: &mut Book, job: &'a RecoveryJob, current: &[&Scope]) -> Result<Vec<Part<'a>>, ProjectError> {
        let mut parts = Vec::new();
        let partial = matches!(job.selection, RecoveryScope::Group { .. } | RecoveryScope::Thread);
        let mut available = BTreeMap::new();
        for member in &job.members {
            let Some(point) = book.point(&member.point)? else {
                continue;
            };
            if let Some(folder) = point
                .scope
                .folders
                .iter()
                .find(|folder| !member.scope.folders.contains(folder))
            {
                if partial {
                    continue;
                }
                return Err(lost(&format!(
                    "{} no longer belongs to this thread’s project. Nothing was changed.",
                    folder.path
                )));
            }
            if partial
                && point.scope.folders.iter().any(|folder| {
                    !*available
                        .entry((folder.path.clone(), folder.identity.clone()))
                        .or_insert_with(|| restore::available(folder))
                })
            {
                continue;
            }
            restore::settle(book, &point.id, current, &job.registered, None, &job.settlement)?;
            let reported = if job.restore.is_none() {
                (member.reports)(&book.later_points(&point.id).map_err(|error| storage(&error))?)?
            } else {
                Reported::default()
            };
            parts.push(Part {
                member,
                point,
                reported,
            });
        }
        Ok(parts)
    }

    pub(super) fn open(book: &mut Book, job: &'a RecoveryJob) -> Result<Self, ProjectError> {
        let current = job.members.iter().map(|member| &member.scope).collect::<Vec<_>>();
        let mut parts = Self::parts(book, job, &current)?;
        let key = (!matches!(job.selection, RecoveryScope::Turn))
            .then(|| serde_json::json!((&job.thread, job.turn, &job.selection)).to_string());
        let mut ids: Vec<_> = parts.iter().map(|part| part.point.id.clone()).collect();
        if job.incomplete
            && let Some(key) = &key
        {
            let interrupted = book
                .interrupted_parents(&job.project, key)
                .map_err(|error| storage(&error))?;
            for id in interrupted {
                if ids.contains(&id) {
                    continue;
                }
                let Some(parent) = book.point(&id)? else { continue };
                if parent
                    .scope
                    .folders
                    .iter()
                    .all(|folder| current.iter().any(|scope| scope.folders.contains(folder)))
                {
                    restore::settle(book, &id, &current, &job.registered, None, &job.settlement)?;
                    ids.push(id);
                }
            }
        }
        let mut restores: Vec<_> = book
            .restores(&ids, key.as_deref())
            .map_err(|error| storage(&error))?
            .into_iter()
            .map(|(id, at, files, interrupted)| RecoveryRecord {
                id,
                at,
                files,
                interrupted,
            })
            .collect();
        let incomplete = job.incomplete || parts.len() != job.members.len();
        if let Some(id) = &job.restore {
            let index = restores
                .iter()
                .position(|record| record.id == *id)
                .ok_or_else(missing)?;
            restores.remove(index);
            let point = book.point(id)?.ok_or_else(missing)?;
            if let Some(index) = parts
                .iter()
                .position(|part| Some(&part.point.id) == point.parent.as_ref())
            {
                parts.swap(0, index);
            }
            parts.truncate(1);
            parts.first_mut().ok_or_else(missing)?.point = point;
        }
        let first = &parts.first().ok_or_else(missing)?.point;
        let parent = first.parent.as_ref().unwrap_or(&first.id).clone();
        let saved = combine(parts.iter().map(|part| &part.point.scope))?;
        let base = history::common_base(&saved.folders).ok_or_else(missing)?;
        let mut kept = BTreeSet::new();
        for id in ids {
            let beside = book.kept_beside(&id).map_err(|error| storage(&error))?;
            if !beside.is_empty()
                && let Some(point) = book.point(&id)?
            {
                let root = point.base()?;
                for path in beside {
                    if let Ok(name) = root.join(path).strip_prefix(base) {
                        kept.insert(name.to_string_lossy().into_owned());
                    }
                }
            }
        }
        Ok(Self {
            parts,
            saved,
            current,
            parent,
            key,
            kept,
            restores,
            incomplete,
        })
    }

    pub(super) fn base(&self) -> Result<&Path, ProjectError> {
        history::common_base(&self.saved.folders).ok_or_else(missing)
    }

    pub(super) fn prefix<'p>(&self, point: &'p Point) -> Result<&'p Path, ProjectError> {
        point.base()?.strip_prefix(self.base()?).map_err(|_| missing())
    }

    pub(super) fn restore(
        &self,
        book: &mut Book,
        places: &Places<'_>,
        job: &RecoveryJob,
        id: &str,
        changes: Vec<(Sources, Wanted)>,
    ) -> Result<restore::Done, ProjectError> {
        let mut folders = BTreeMap::new();
        let mut sources = BTreeMap::new();
        for part in &self.parts {
            let point = &part.point;
            let prefix = self.prefix(point)?;
            let files = changes
                .iter()
                .filter(|(source, _)| source.latest == point.id || source.earlier.contains(&point.id));
            let modes = if files.clone().any(|(_, file)| file.now.is_none()) {
                book.folders(&point.id).map_err(|error| storage(&error))?
            } else {
                BTreeMap::new()
            };
            if point.parent.is_some() {
                sources = book.sources(&point.id).map_err(|error| storage(&error))?;
            }
            for (source, file) in files {
                let local = Path::new(&file.path).strip_prefix(prefix).map_err(|_| missing())?;
                if source.latest == point.id
                    && point.parent.is_none()
                    && (point.id != self.parent || !prefix.as_os_str().is_empty())
                {
                    sources.insert(
                        file.path.clone(),
                        (point.id.clone(), local.to_string_lossy().into_owned()),
                    );
                }
                if file.now.is_none() {
                    for parent in local.ancestors().skip(1) {
                        if let Some(&mode) = parent.to_str().and_then(|path| modes.get(path)) {
                            let name = prefix.join(parent).to_string_lossy().into_owned();
                            folders.entry(name).and_modify(|saved| *saved &= mode).or_insert(mode);
                        }
                    }
                }
            }
        }
        let wanted: Vec<_> = changes.into_iter().map(|(_, file)| file).collect();
        let journal = Journal {
            key: self.key.as_deref(),
            folders: places.folders_before_removal(&wanted)?,
            sources,
        };
        Restore {
            id: id.to_owned(),
            project: &job.project,
            parent: &self.parent,
            at: job.now,
            scope: &self.saved,
            folders,
            wanted,
        }
        .run(book, places, Some(&journal))
    }
}
