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
    pub(super) parent: String,
    pub(super) key: Option<String>,
    pub(super) restores: Vec<RecoveryRecord>,
    pub(super) incomplete: bool,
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
    pub(super) fn open(book: &mut Book, job: &'a RecoveryJob) -> Result<Self, ProjectError> {
        let current = job.members.iter().map(|member| &member.scope).collect::<Vec<_>>();
        let mut parts = Vec::new();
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
                return Err(lost(&format!(
                    "{} no longer belongs to this thread’s project. Nothing was changed.",
                    folder.path
                )));
            }
            restore::settle(book, &point.id, &current, &job.registered, None, &job.settlement)?;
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
        let key = (!matches!(job.selection, RecoveryScope::Turn))
            .then(|| serde_json::json!((&job.thread, job.turn, &job.selection)).to_string());
        let ids: Vec<_> = parts.iter().map(|part| part.point.id.as_str()).collect();
        let restores: Vec<_> = book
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
            if !restores.iter().any(|record| record.id == *id) {
                return Err(missing());
            }
            let point = book.point(id)?.ok_or_else(missing)?;
            parts.retain(|part| Some(&part.point.id) == point.parent.as_ref());
            parts.first_mut().ok_or_else(missing)?.point = point;
        }
        let parent = parts.first().ok_or_else(missing)?.member.point.clone();
        let saved = combine(parts.iter().map(|part| &part.point.scope))?;
        Ok(Self {
            parts,
            saved,
            current,
            parent,
            key,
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

    pub(super) fn folders(&self, book: &Book) -> Result<BTreeMap<String, u32>, ProjectError> {
        let mut folders = BTreeMap::new();
        for part in &self.parts {
            let prefix = self.prefix(&part.point)?;
            for (path, mode) in book.folders(&part.member.point).map_err(|error| storage(&error))? {
                folders.insert(prefix.join(path).to_string_lossy().into_owned(), mode);
            }
        }
        Ok(folders)
    }
}
