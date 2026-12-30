use super::*;

pub(super) struct Part<'a> {
    pub(super) member: Option<&'a Member>,
    pub(super) point: Point,
    pub(super) reported: Reported,
}

impl Part<'_> {
    pub(super) fn thread(&self) -> Option<&str> {
        self.member.map(|member| member.thread.as_str())
    }

    pub(super) fn other_threads(&self, path: &str) -> impl Iterator<Item = String> {
        self.reported
            .during
            .get(path)
            .into_iter()
            .chain(self.reported.since.get(path))
            .flatten()
            .filter(|thread| !thread.is_empty() && Some(thread.as_str()) != self.thread())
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
                member: Some(member),
                point,
                reported,
            });
        }
        Ok(parts)
    }

    fn receipt(
        book: &Book,
        job: &RecoveryJob,
        current: &[&Scope],
        restores: &[RecoveryRecord],
    ) -> Result<(Point, Scope), ProjectError> {
        for record in restores {
            if job.restore.as_ref().is_some_and(|id| *id != record.id) {
                continue;
            }
            let Some(point) = book.point(&record.id)? else { continue };
            let saved = if matches!(job.selection, RecoveryScope::Group { .. } | RecoveryScope::Thread) {
                restore::available_scope(&point.scope, current)
            } else {
                point.scope.clone()
            };
            if !saved.folders.is_empty() {
                return Ok((point, saved));
            }
        }
        Err(missing())
    }

    pub(super) fn open(book: &mut Book, job: &'a RecoveryJob) -> Result<Self, ProjectError> {
        let current = job.members.iter().map(|member| &member.scope).collect::<Vec<_>>();
        let mut parts = Self::parts(book, job, &current)?;
        let key = (!matches!(job.selection, RecoveryScope::Turn))
            .then(|| serde_json::json!((&job.thread, job.turn, &job.selection)).to_string());
        let mut ids: Vec<_> = parts.iter().map(|part| part.point.id.clone()).collect();
        let mut incomplete = job.incomplete || parts.len() != job.members.len();
        if incomplete && let Some(key) = &key {
            let retained = book
                .selection_parents(&job.project, key)
                .map_err(|error| storage(&error))?;
            for id in retained {
                if ids.contains(&id) {
                    continue;
                }
                restore::settle(book, &id, &current, &job.registered, None, &job.settlement)?;
                ids.push(id);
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
        let (parent, mut saved) = if job.restore.is_some() || parts.is_empty() {
            let (point, saved) = Self::receipt(book, job, &current, &restores)?;
            let parent = point.parent.clone().ok_or_else(missing)?;
            incomplete |= saved.folders.len() != point.scope.folders.len();
            if job.restore.is_some() {
                restores.retain(|record| record.id != point.id);
                parts = vec![Part {
                    member: None,
                    point,
                    reported: Reported::default(),
                }];
            }
            (parent, saved)
        } else {
            (
                parts[0].point.id.clone(),
                combine(parts.iter().map(|part| &part.point.scope))?,
            )
        };
        if let Some(key) = &key {
            ids.extend(
                book.receipts_with_kept_files(&job.project, key)
                    .map_err(|error| storage(&error))?,
            );
        }
        let kept = Self::kept(book, ids, &mut saved, &current, job.restore.is_none())?;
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

    fn kept(
        book: &Book,
        ids: Vec<String>,
        saved: &mut Scope,
        current: &[&Scope],
        reviewing_work: bool,
    ) -> Result<BTreeSet<String>, ProjectError> {
        let mut files = Vec::new();
        for id in ids {
            let beside = book.kept_beside(&id).map_err(|error| storage(&error))?;
            if beside.is_empty() {
                continue;
            }
            let Some(point) = book.point(&id)? else { continue };
            let root = point.base()?;
            for path in beside {
                let full = root.join(path);
                let Some(folder) = point.folder_at(&full) else { continue };
                if !saved.folders.contains(folder) {
                    if !reviewing_work
                        || point.parent.is_none()
                        || !current.iter().any(|scope| scope.folders.contains(folder))
                        || !restore::available(folder)
                    {
                        continue;
                    }
                    saved.folders.push(folder.clone());
                }
                files.push(full);
            }
        }
        let base = history::common_base(&saved.folders).ok_or_else(missing)?;
        Ok(files
            .iter()
            .filter_map(|file| file.strip_prefix(base).ok())
            .map(|name| name.to_string_lossy().into_owned())
            .collect())
    }

    pub(super) fn base(&self) -> Result<&Path, ProjectError> {
        history::common_base(&self.saved.folders).ok_or_else(missing)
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
        let base = self.base()?;
        for part in &self.parts {
            let point = &part.point;
            let root = point.base()?;
            let files = changes
                .iter()
                .filter(|(source, _)| source.latest == point.id || source.earlier.contains(&point.id));
            let modes = if files.clone().any(|(_, file)| file.now.is_none()) {
                book.folders(&point.id).map_err(|error| storage(&error))?
            } else {
                BTreeMap::new()
            };
            let (originals, fallback) = if let Some(parent) = &point.parent {
                let turn = book.point(parent)?.ok_or_else(missing)?;
                let fallback = if turn.scope.folders == point.scope.folders {
                    parent
                } else {
                    &point.id
                };
                (book.sources(&point.id).map_err(|error| storage(&error))?, fallback)
            } else {
                (BTreeMap::new(), &point.id)
            };
            for (source, file) in files {
                let full = base.join(&file.path);
                let local = full.strip_prefix(root).map_err(|_| missing())?;
                if source.latest == point.id {
                    let name = local.to_str().ok_or_else(missing)?;
                    if let Some(original) = originals.get(name) {
                        sources.insert(file.path.clone(), original.clone());
                    } else if *fallback != self.parent || base != root {
                        sources.insert(file.path.clone(), (fallback.clone(), name.to_owned()));
                    }
                }
                if file.now.is_none() {
                    for parent in local.ancestors().skip(1) {
                        if let Some(&mode) = parent.to_str().and_then(|path| modes.get(path))
                            && let Ok(relative) = root.join(parent).strip_prefix(base)
                        {
                            let name = relative.to_string_lossy().into_owned();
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
