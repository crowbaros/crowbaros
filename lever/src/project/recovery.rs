//! Recovery points: what a project held when a turn began and what the turn
//! left, kept so that the person can put the turn's files back without losing
//! what anyone did since.

mod keep;
mod keeper;
mod merge;
mod restore;
#[cfg(test)]
mod tests;

pub(crate) use keep::{Ending, Start};
pub(crate) use keeper::Keeper;

use super::ProjectError;
use super::history::{self, Scope, TimeLimits};
use crowbar_protocol::lever::{
    ChangeKind, RecoveredFiles, RecoveryConflict, RecoveryFile, RecoveryOutcome, RecoveryPreview, RecoveryRecord,
};
use keep::{Book, Digest, Entry, Point, lost, storage};
use restore::{Found, Now, Places, Restore, Wanted};
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsString;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const MAX_LINKS: usize = 40;
const MAX_FILES: usize = 1000;
const MAX_NOT_COVERED: usize = 64;
const MAX_MERGED: usize = 512 * 1024;
const LOOK_LIMITS: TimeLimits = TimeLimits::new(Duration::from_secs(3), Duration::from_secs(1));

/// Who reported edits, by full path. Later edits include those of the turn's
/// own thread.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Reported {
    pub(crate) own: BTreeSet<String>,
    pub(crate) during: BTreeMap<String, BTreeSet<String>>,
    pub(crate) since: BTreeMap<String, BTreeSet<String>>,
    pub(crate) other_acts: u32,
}

/// Reported edits by the real path of each file.
#[derive(Default)]
struct Edits {
    own: BTreeSet<String>,
    during: BTreeMap<String, BTreeSet<String>>,
    since: BTreeMap<String, BTreeSet<String>>,
    /// Other threads whose edit of a file with this name was reported through
    /// a link that has changed, so that it can have been any file so named.
    unsure: BTreeMap<OsString, BTreeSet<String>>,
}

impl Edits {
    /// Names every file by its real path, since a thread can work through a
    /// link to the folder. Only files with one of the `names` are kept.
    fn new(reported: Reported, names: &BTreeSet<OsString>, began: i64) -> Self {
        let mut folders: HashMap<PathBuf, Option<PathBuf>> = HashMap::new();
        let mut real = |path: &str| -> Option<(OsString, Option<String>)> {
            let path = Path::new(path);
            let (parent, name) = (path.parent()?, path.file_name()?);
            if !names.contains(name) {
                return None;
            }
            let folder = folders
                .entry(parent.to_owned())
                .or_insert_with(|| real_folder(parent, began));
            let real = folder
                .as_ref()
                .and_then(|folder| folder.join(name).to_str().map(str::to_owned));
            Some((name.to_owned(), real))
        };
        let mut edits = Self {
            own: reported.own.iter().filter_map(|path| real(path)?.1).collect(),
            ..Self::default()
        };
        for (paths, by_thread) in [(reported.during, &mut edits.during), (reported.since, &mut edits.since)] {
            for (path, threads) in paths {
                match real(&path) {
                    Some((_, Some(path))) => by_thread.entry(path).or_default().extend(threads),
                    Some((name, None)) => edits.unsure.entry(name).or_default().extend(threads),
                    None => {}
                }
            }
        }
        edits
    }
}

/// Follows the links in a folder's path, or returns none when one was made or
/// changed since the turn began: it may have led elsewhere.
fn real_folder(folder: &Path, began: i64) -> Option<PathBuf> {
    let (mut real, mut rest) = (PathBuf::new(), folder.to_owned());
    let mut links = 0;
    loop {
        let mut parts = rest.components();
        let Some(part) = parts.next() else {
            return Some(real);
        };
        let next = real.join(part);
        let after = parts.as_path().to_owned();
        match next.symlink_metadata() {
            Ok(meta) if meta.is_symlink() => {
                links += 1;
                if meta.ctime() >= began || links > MAX_LINKS {
                    return None;
                }
                rest = next.read_link().ok()?.join(after);
            }
            _ if part == Component::ParentDir => {
                real.pop();
                rest = after;
            }
            _ => {
                real = next;
                rest = after;
            }
        }
    }
}

/// Reads who reported edits, away from the thread that serves requests.
pub(crate) type ReadReports = Arc<dyn Fn() -> Result<Reported, ProjectError> + Send + Sync>;

#[derive(Clone)]
pub(crate) enum Act {
    Preview,
    Restore { digest: String, include: BTreeSet<String> },
}

#[derive(Clone)]
pub(crate) struct RecoveryJob {
    pub(crate) keeper: Keeper,
    pub(crate) thread: String,
    pub(crate) turn: u64,
    pub(crate) project: String,
    pub(crate) point: String,
    pub(crate) restore: Option<String>,
    pub(crate) scope: Scope,
    pub(crate) registered: Vec<String>,
    pub(crate) reports: ReadReports,
    pub(crate) act: Act,
    pub(crate) now: i64,
}

pub(crate) enum Recovery {
    Preview(Box<RecoveryPreview>),
    Done(Box<RecoveredFiles>),
}

enum Then {
    Kept(Option<Entry>),
    Joined(String, u32),
}

struct Planned {
    shown: RecoveryFile,
    now: Option<Entry>,
    then: Then,
}

struct Plan {
    files: Vec<Planned>,
    preview: RecoveryPreview,
}

struct Candidate {
    path: String,
    before: Option<Entry>,
    after: Option<Option<Entry>>,
}

fn joined(book: &Book, now: &Found, before: Entry, after: Entry) -> rusqlite::Result<Option<String>> {
    let text = |bytes: Vec<u8>| {
        String::from_utf8(bytes)
            .ok()
            .filter(|text| text.len() <= MAX_MERGED && !text.contains('\0'))
    };
    let (Some(before), Some(after)) = (book.contents(&before.digest)?, book.contents(&after.digest)?) else {
        return Ok(None);
    };
    Ok((|| {
        merge::merge(&text(after)?, &text(now.bytes.clone())?, &text(before)?)
    })())
}

impl RecoveryJob {
    pub(crate) fn restores(&self) -> bool {
        matches!(self.act, Act::Restore { .. })
    }

    fn candidates(&self, book: &Book, point: &Point) -> Result<(Vec<Candidate>, bool, BTreeSet<String>), ProjectError> {
        let mut missing: BTreeSet<_> = point
            .missing
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        if point.ended || point.parent.is_some() {
            let changes = book.changes(&point.id).map_err(|error| storage(&error))?;
            let candidates = changes
                .into_iter()
                .map(|change| Candidate {
                    path: change.path,
                    before: change.before,
                    after: Some(change.after),
                })
                .collect();
            return Ok((candidates, point.partial, missing));
        }
        let main = point.scope.folders.first();
        let scope = Scope {
            cwd: main.map_or_default(|folder| folder.path.clone()),
            folders: point.scope.folders.clone(),
            ..self.scope.clone()
        };
        let now = history::capture(&scope, &self.registered, LOOK_LIMITS);
        let before = book.starting(&point.id).map_err(|error| storage(&error))?;
        let covered = |path: &str| {
            let path = Path::new(path);
            now.covers(path) && !path.ancestors().any(|part| point.missing.contains(part))
        };
        let mut candidates: BTreeMap<String, Candidate> = BTreeMap::new();
        for (path, entry) in &before {
            let same = match now.files.get(Path::new(path)) {
                Some(contents) => contents.digest() == entry.digest,
                None => now.is_stopped(),
            };
            if !same && covered(path) {
                let (path, before) = (path.clone(), Some(*entry));
                candidates.insert(
                    path.clone(),
                    Candidate {
                        path,
                        before,
                        after: None,
                    },
                );
            }
        }
        for path in now.files.keys().filter_map(|path| path.to_str()) {
            if !point.stopped && !before.contains_key(path) && covered(path) {
                let path = path.to_owned();
                candidates.insert(
                    path.clone(),
                    Candidate {
                        path,
                        before: None,
                        after: None,
                    },
                );
            }
        }
        missing.extend(now.skipped.iter().map(|path| path.to_string_lossy().into_owned()));
        Ok((
            candidates.into_values().collect(),
            point.partial || now.is_partial(),
            missing,
        ))
    }

    fn planned(
        &self,
        book: &Book,
        (places, base): (&Places<'_>, &Path),
        reported: &Edits,
        file: Candidate,
    ) -> rusqlite::Result<Planned> {
        let now = places.look(&file.path);
        let full = base.join(&file.path).to_string_lossy().into_owned();
        let named = |by: &BTreeMap<String, BTreeSet<String>>| by.get(&full).cloned().unwrap_or_default();
        let (mut during, since) = (named(&reported.during), named(&reported.since));
        let unsure = Path::new(&file.path)
            .file_name()
            .and_then(|name| reported.unsure.get(name));
        during.extend(unsure.into_iter().flatten().cloned());
        let kept = file.before.map_or(Ok(true), |before| book.has(&before.digest))?;
        let who = if file.after.is_none() {
            Some(RecoveryConflict::Interrupted)
        } else if !during.is_empty() {
            Some(RecoveryConflict::Shared)
        } else if self.restore.is_none() && !reported.own.contains(&full) {
            Some(RecoveryConflict::Unattributed)
        } else {
            None
        };
        let left = file.after.flatten().map(|after| after.mode);
        let mode = now.entry().map(|now| now.mode).filter(|mode| Some(*mode) != left);
        let before = file.before.map(|before| Entry {
            mode: mode.unwrap_or(before.mode),
            ..before
        });
        let mut then = Then::Kept(before);
        let (outcome, conflict) = if matches!(now, Now::Unusable) {
            (RecoveryOutcome::Conflict, Some(RecoveryConflict::Unavailable))
        } else if now.holds(file.before) {
            (RecoveryOutcome::Unchanged, None)
        } else if !kept {
            (RecoveryOutcome::Conflict, Some(RecoveryConflict::NotKept))
        } else {
            let as_left = match file.after {
                Some(after) => now.holds(after),
                None => since.is_empty() && during.is_empty(),
            };
            let settled = |outcome| match who {
                Some(conflict) => (RecoveryOutcome::Conflict, Some(conflict)),
                None => (outcome, None),
            };
            if as_left {
                settled(RecoveryOutcome::Restores)
            } else {
                let text = match (&now, file.before, file.after.flatten()) {
                    (Now::File(now), Some(before), Some(after)) => joined(book, now, before, after)?,
                    _ => None,
                };
                match text {
                    Some(text)
                        if now
                            .entry()
                            .is_some_and(|now| now.digest == Digest::from(Sha256::digest(&text))) =>
                    {
                        (RecoveryOutcome::Unchanged, None)
                    }
                    Some(text) => {
                        then = Then::Joined(text, before.map_or(0o600, |before| before.mode));
                        settled(RecoveryOutcome::KeepsLaterEdits)
                    }
                    None => (RecoveryOutcome::Conflict, Some(RecoveryConflict::ChangedSince)),
                }
            }
        };
        let kind = match (file.before, file.after) {
            (None, _) => ChangeKind::Added,
            (Some(_), Some(None)) => ChangeKind::Deleted,
            (Some(_), None) if matches!(now, Now::Absent) => ChangeKind::Deleted,
            _ => ChangeKind::Modified,
        };
        Ok(Planned {
            shown: RecoveryFile {
                path: file.path,
                kind,
                outcome,
                conflict,
                threads: during
                    .union(&since)
                    .filter(|thread| **thread != self.thread)
                    .cloned()
                    .collect(),
            },
            now: now.entry(),
            then,
        })
    }

    fn plan(&self, book: &Book, point: &Point, places: &Places<'_>) -> Result<Plan, ProjectError> {
        let base = point.base()?;
        let (candidates, incomplete, missing) = self.candidates(book, point)?;
        let (reported, other_acts) = if self.restore.is_some() {
            (Edits::default(), 0)
        } else {
            let names = candidates.iter().filter_map(|file| Path::new(&file.path).file_name());
            let names = names.map(ToOwned::to_owned).collect();
            let reported = (self.reports)()?;
            let other_acts = reported.other_acts;
            (Edits::new(reported, &names, point.at), other_acts)
        };
        let mut files = candidates
            .into_iter()
            .map(|file| self.planned(book, (places, base), &reported, file))
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| storage(&error))?;
        files.sort_by_key(|file| match (file.shown.outcome, file.shown.conflict) {
            (RecoveryOutcome::Restores | RecoveryOutcome::KeepsLaterEdits, _) => 0,
            (_, Some(conflict)) if conflict.can_be_included() => 1,
            (RecoveryOutcome::Conflict, _) => 2,
            (RecoveryOutcome::Unchanged, _) => 3,
        });
        let more = files.len().saturating_sub(MAX_FILES) as u32;
        files.truncate(MAX_FILES);
        let mut hash = Sha256::new();
        hash.update(&point.id);
        for file in &files {
            let then = match &file.then {
                Then::Kept(entry) => entry.map(|entry| entry.digest),
                Then::Joined(text, _) => Some(Sha256::digest(text).into()),
            };
            hash.update(format!("{:?}", (&file.shown, file.now, then)));
        }
        let restores = book.restores(&self.point).map_err(|error| storage(&error))?;
        let preview = RecoveryPreview {
            thread: self.thread.clone(),
            turn: self.turn,
            restore: self.restore.clone(),
            at: point.at,
            folders: point.scope.folders.iter().map(|folder| folder.path.clone()).collect(),
            base: base.to_string_lossy().into_owned(),
            digest: hash.finalize()[..16].iter().map(|byte| format!("{byte:02x}")).collect(),
            stale: false,
            files: files.iter().map(|file| file.shown.clone()).collect(),
            more,
            incomplete,
            not_covered_count: missing.len() as u32,
            not_covered: missing.into_iter().take(MAX_NOT_COVERED).collect(),
            other_acts,
            restores: restores
                .into_iter()
                .map(|(id, at, files, interrupted)| RecoveryRecord {
                    id,
                    at,
                    files,
                    interrupted,
                })
                .collect(),
        };
        Ok(Plan { files, preview })
    }

    fn wanted(&self, book: &Book, places: &Places<'_>, plan: Plan) -> Result<Vec<Wanted>, ProjectError> {
        let Act::Restore { include, .. } = &self.act else {
            return Ok(Vec::new());
        };
        for path in include {
            let shown = plan
                .files
                .iter()
                .map(|file| &file.shown)
                .find(|file| file.path == *path);
            let allowed = shown.is_some_and(|file| file.conflict.is_none_or(RecoveryConflict::can_be_included));
            if !allowed {
                return Err(ProjectError::Invalid(format!(
                    "{path} can’t be put back from here. Look at the preview again. Nothing was changed."
                )));
            }
        }
        let chosen = |file: &Planned| match file.shown.outcome {
            RecoveryOutcome::Restores | RecoveryOutcome::KeepsLaterEdits => true,
            RecoveryOutcome::Unchanged => false,
            RecoveryOutcome::Conflict => include.contains(&file.shown.path),
        };
        let changed = || lost("A file changed while Lever was reading it. Look again. Nothing was changed.");
        plan.files
            .into_iter()
            .filter(chosen)
            .map(|file| {
                let now = match places.look(&file.shown.path) {
                    Now::File(found) if Some(found.entry) == file.now => Some(found),
                    Now::Absent if file.now.is_none() => None,
                    _ => return Err(changed()),
                };
                let then = match file.then {
                    Then::Kept(None) => None,
                    Then::Kept(Some(entry)) => {
                        let bytes = book
                            .contents(&entry.digest)
                            .map_err(|error| storage(&error))?
                            .ok_or_else(|| lost("The earlier contents could not be read. Nothing was changed."))?;
                        Some(Found { bytes, entry })
                    }
                    Then::Joined(text, mode) => Some(Found {
                        entry: Entry {
                            digest: Sha256::digest(&text).into(),
                            mode,
                        },
                        bytes: text.into_bytes(),
                    }),
                };
                Ok(Wanted {
                    path: file.shown.path,
                    now,
                    then,
                })
            })
            .collect()
    }

    pub(crate) fn run(self) -> Result<Recovery, ProjectError> {
        if !self.keeper.settled() {
            return Err(lost("Lever is still keeping this turn’s files. Try again shortly."));
        }
        let restoring = self.keeper.restoring.clone();
        let _restoring = restoring.lock();
        let mut book = self.keeper.open()?;
        restore::settle(&mut book, &self.point, &self.scope, &self.registered)?;
        let missing = || lost("The files from before this turn were not kept, or are no longer kept.");
        let wanted_point = self.restore.as_deref().unwrap_or(&self.point);
        let point = book.point(wanted_point)?.ok_or_else(missing)?;
        if self.restore.is_some() && point.parent.as_deref() != Some(&self.point) {
            return Err(missing());
        }
        let places = Places::open(point.base()?, &point.scope, &self.scope, &self.registered)?;
        let plan = self.plan(&book, &point, &places)?;
        let Act::Restore { digest, .. } = &self.act else {
            return Ok(Recovery::Preview(Box::new(plan.preview)));
        };
        if *digest != plan.preview.digest {
            return Ok(Recovery::Preview(Box::new(RecoveryPreview {
                stale: true,
                ..plan.preview
            })));
        }
        let wanted = self.wanted(&book, &places, plan)?;
        let mut done = restore::Done::default();
        let id = crate::sys::random_hex(12);
        if !wanted.is_empty() {
            let restore = Restore {
                id: id.clone(),
                project: &self.project,
                parent: &self.point,
                at: self.now,
                scope: &point.scope,
                folders: book.folders(&self.point).map_err(|error| storage(&error))?,
                wanted,
            };
            done = restore.run(&mut book, &places)?;
        }
        Ok(Recovery::Done(Box::new(RecoveredFiles {
            thread: self.thread,
            turn: self.turn,
            restore: (!done.restored.is_empty()).then_some(id),
            restored: done.restored,
            left: done.left,
        })))
    }
}
