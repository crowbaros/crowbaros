//! Recovery points: what a project held when a turn began and what the turn
//! left, kept so that the person can put the turn's files back without losing
//! what anyone did since.

pub(crate) mod integration;
mod keep;
mod keeper;
mod merge;
mod restore;
mod selection;
#[cfg(test)]
mod tests;

pub(crate) use keep::{Ending, MAX_POINTS, Start};
pub(crate) use keeper::{Keeper, KeeperNotice};

use super::ProjectError;
use super::history::{self, Scope, TimeLimits};
use crowbar_protocol::lever::{
    ChangeKind, RecoveredFiles, RecoveryConflict, RecoveryEffect, RecoveryFile, RecoveryOutcome, RecoveryPreview,
    RecoveryRecord, RecoveryScope,
};
use keep::{Book, Digest, Entry, Point, lost, storage};
use restore::{Found, Now, Places, Restore, Wanted};
use selection::Selection;
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const MAX_FILES: usize = 1000;
const MAX_NOT_COVERED: usize = 64;
const MAX_MERGED: usize = 512 * 1024;
const LOOK_LIMITS: TimeLimits = TimeLimits::new(Duration::from_secs(3), Duration::from_secs(1));

/// Who reported edits, by the real path a file had then. Later edits include
/// those of the turn's own thread. A thread that was deleted has no name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Reported {
    pub(crate) own: BTreeSet<String>,
    pub(crate) during: BTreeMap<String, BTreeSet<String>>,
    pub(crate) since: BTreeMap<String, BTreeSet<String>>,
    pub(crate) other_acts: u32,
    pub(crate) effects: Vec<RecoveryEffect>,
}

/// Reads who reported edits, away from the thread that serves requests.
pub(crate) type ReadReports = Arc<dyn Fn(&BTreeSet<String>) -> Result<Reported, ProjectError> + Send + Sync>;

#[derive(Clone)]
pub(crate) enum Act {
    Preview,
    Restore { digest: String, include: BTreeSet<String> },
}

#[derive(Default)]
pub(crate) struct Settlement {
    files: AtomicBool,
    receipt: AtomicBool,
}

impl Settlement {
    pub(crate) fn files_edited(&self) -> bool {
        self.files.load(Ordering::Relaxed)
    }

    pub(crate) fn receipt_changed(&self) -> bool {
        self.receipt.load(Ordering::Relaxed)
    }

    fn record_edit(&self) {
        self.files.store(true, Ordering::Relaxed);
    }

    fn record_receipt_change(&self) {
        self.receipt.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone)]
pub(crate) struct Member {
    pub(crate) thread: String,
    pub(crate) turn: u64,
    pub(crate) point: String,
    pub(crate) scope: Scope,
    pub(crate) reports: ReadReports,
}

#[derive(Clone)]
pub(crate) struct RecoveryJob {
    pub(crate) keeper: Keeper,
    pub(crate) settlement: Arc<Settlement>,
    pub(crate) thread: String,
    pub(crate) turn: u64,
    pub(crate) project: String,
    pub(crate) selection: RecoveryScope,
    pub(crate) members: Vec<Member>,
    pub(crate) incomplete: bool,
    pub(crate) restore: Option<String>,
    pub(crate) registered: Vec<String>,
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
    Prepared(Found),
}

struct Planned {
    shown: RecoveryFile,
    now: Option<Entry>,
    group: Option<u32>,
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

fn text(bytes: Vec<u8>) -> Option<String> {
    String::from_utf8(bytes)
        .ok()
        .filter(|text| text.len() <= MAX_MERGED && !text.contains('\0'))
}

impl Then {
    fn entry(&self) -> Option<Entry> {
        match self {
            Self::Kept(entry) => *entry,
            Self::Prepared(found) => Some(found.entry),
            Self::Joined(text, mode) => Some(Entry {
                digest: Sha256::digest(text).into(),
                mode: *mode,
            }),
        }
    }

    fn materialize(self, book: &Book) -> Result<Option<Found>, ProjectError> {
        let Some(entry) = self.entry() else {
            return Ok(None);
        };
        let bytes = match self {
            Self::Kept(_) => book
                .contents(&entry.digest)
                .map_err(|error| storage(&error))?
                .ok_or_else(|| lost("The earlier contents could not be read. Nothing was changed."))?,
            Self::Joined(text, _) => text.into_bytes(),
            Self::Prepared(found) => return Ok(Some(found)),
        };
        Ok(Some(Found {
            bytes,
            entry,
            group: None,
        }))
    }
}

impl Candidate {
    fn texts(&self, book: &Book) -> Result<Option<(String, String)>, ProjectError> {
        let (Some(before), Some(after)) = (self.before, self.after.flatten()) else {
            return Ok(None);
        };
        let read = |entry: Entry| {
            book.contents(&entry.digest)
                .map(|bytes| bytes.and_then(text))
                .map_err(|error| storage(&error))
        };
        Ok(read(after)?.zip(read(before)?))
    }
}

impl RecoveryJob {
    pub(crate) fn restores(&self) -> bool {
        matches!(self.act, Act::Restore { .. })
    }

    fn candidates(
        &self,
        book: &Book,
        point: &Point,
        current: &Scope,
    ) -> Result<(Vec<Candidate>, bool, BTreeSet<String>), ProjectError> {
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
            ..current.clone()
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

    fn uncertain(&self, part: &selection::Part<'_>, path: &str, file: &Candidate) -> Option<RecoveryConflict> {
        if file.after.is_none() {
            Some(RecoveryConflict::Interrupted)
        } else if part
            .reported
            .during
            .get(path)
            .is_some_and(|threads| !threads.is_empty())
        {
            Some(RecoveryConflict::Shared)
        } else if self.restore.is_none() && !part.reported.own.contains(path) {
            Some(RecoveryConflict::Unattributed)
        } else {
            None
        }
    }

    fn step(
        &self,
        book: &Book,
        places: &Places<'_>,
        part: &selection::Part<'_>,
        full: &str,
        now: &Now,
        file: Candidate,
    ) -> Result<Planned, ProjectError> {
        let kept = file
            .before
            .map_or(Ok(true), |before| book.has(&before.digest))
            .map_err(|error| storage(&error))?;
        let who = self.uncertain(part, full, &file);
        let mut lines = Vec::new();
        let mut selected = None;
        if self.restore.is_none()
            && let RecoveryScope::Change { line, .. } = self.selection
        {
            if let Some((after, before)) = file.texts(book)?
                && let Some(hunks) = merge::split(&after, &before)
            {
                if hunks.len() > 1 {
                    lines.extend(hunks.iter().take(64).map(|hunk| hunk.line));
                }
                if let Some(line) = line
                    && let Some(hunk) = hunks.into_iter().find(|hunk| hunk.line == line)
                {
                    let mut desired = after.clone();
                    desired.replace_range(hunk.bytes, &hunk.replacement);
                    selected = Some((after, desired));
                }
            }
            if line.is_some() && selected.is_none() {
                return Err(ProjectError::Invalid(
                    "Choose the first line of a change in this file’s preview.".into(),
                ));
            }
        }
        let left = file.after.flatten().map(|after| after.mode);
        let mode = now
            .entry()
            .map(|now| now.mode)
            .filter(|mode| selected.is_some() || Some(*mode) != left);
        let before = file.before.map(|before| Entry {
            mode: mode.unwrap_or(before.mode),
            ..before
        });
        let mut then = Then::Kept(before);
        let (outcome, conflict) = if now.holds(file.before) || file.after == Some(file.before) {
            (RecoveryOutcome::Unchanged, None)
        } else if matches!(now, Now::Unusable)
            || now
                .group()
                .is_some_and(|group| places.inherited_group(&file.path) != Some(group))
        {
            (RecoveryOutcome::Conflict, Some(RecoveryConflict::Unavailable))
        } else if !kept {
            (RecoveryOutcome::Conflict, Some(RecoveryConflict::NotKept))
        } else {
            let as_left = match file.after {
                Some(after) => now.holds(after),
                None => {
                    part.reported.since.get(full).is_none_or(BTreeSet::is_empty)
                        && part.reported.during.get(full).is_none_or(BTreeSet::is_empty)
                }
            };
            let settled = |outcome| match who {
                Some(conflict) => (RecoveryOutcome::Conflict, Some(conflict)),
                None => (outcome, None),
            };
            if as_left && selected.is_none() {
                settled(RecoveryOutcome::Restores)
            } else {
                let texts = match selected {
                    Some(pair) => Some(pair),
                    None => file.texts(book)?,
                };
                let result = match (now, texts) {
                    (Now::File(found), Some((after, desired))) => {
                        text(found.bytes.clone()).and_then(|current| merge::merge(&after, &current, &desired))
                    }
                    _ => None,
                };
                match result {
                    Some(text)
                        if now
                            .entry()
                            .is_some_and(|now| now.digest == Digest::from(Sha256::digest(&text))) =>
                    {
                        (RecoveryOutcome::Unchanged, None)
                    }
                    Some(text) => {
                        then = Then::Joined(text, before.map_or(0o600, |before| before.mode));
                        settled(if as_left {
                            RecoveryOutcome::Restores
                        } else {
                            RecoveryOutcome::KeepsLaterEdits
                        })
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
                lines,
                threads: part.other_threads(full).collect(),
            },
            now: now.entry(),
            group: now.group(),
            then,
        })
    }

    fn planned(
        &self,
        book: &Book,
        places: &Places<'_>,
        rules: &mut restore::PreviewRules,
        path: &str,
        full: &str,
        mut steps: Vec<(&selection::Part<'_>, Candidate)>,
    ) -> Result<Planned, ProjectError> {
        if steps.iter().any(|(part, _)| part.reported.own.contains(full)) {
            steps.retain(|(part, _)| part.reported.own.contains(full));
        }
        let mut now = places.preview(path, rules);
        let original = now.entry();
        let group = now.group();
        let combined = steps.len() > 1;
        let mut threads = BTreeSet::new();
        let mut keeps = false;
        let mut changed = false;
        let mut steps = steps.into_iter().peekable();
        while let Some((part, mut file)) = steps.next() {
            if combined && self.uncertain(part, full, &file).is_none() {
                while let Some((earlier, prior)) = steps.next_if(|(earlier, prior)| {
                    prior.after == Some(file.before) && self.uncertain(earlier, full, prior).is_none()
                }) {
                    threads.extend(earlier.other_threads(full));
                    file.before = prior.before;
                }
            }
            let mut plan = self.step(book, places, part, full, &now, file)?;
            threads.extend(plan.shown.threads);
            keeps |= plan.shown.outcome == RecoveryOutcome::KeepsLaterEdits;
            changed |= plan.shown.outcome != RecoveryOutcome::Unchanged;
            if plan.shown.conflict.is_some() || steps.peek().is_none() {
                plan.shown.threads = threads.into_iter().collect();
                if plan.shown.conflict.is_none() && changed {
                    if plan.shown.outcome == RecoveryOutcome::Unchanged {
                        plan.then = match now {
                            Now::File(found) => Then::Prepared(found),
                            _ => Then::Kept(None),
                        };
                    }
                    plan.shown.outcome = if original == plan.then.entry() {
                        RecoveryOutcome::Unchanged
                    } else if keeps {
                        RecoveryOutcome::KeepsLaterEdits
                    } else {
                        RecoveryOutcome::Restores
                    };
                }
                if combined && plan.shown.conflict.is_none() {
                    plan.shown.kind = match (original, plan.then.entry()) {
                        (Some(_), None) => ChangeKind::Added,
                        (None, Some(_)) => ChangeKind::Deleted,
                        _ => ChangeKind::Modified,
                    };
                }
                plan.now = original;
                plan.group = group;
                return Ok(plan);
            }
            if plan.shown.outcome != RecoveryOutcome::Unchanged {
                now = plan.then.materialize(book)?.map_or(Now::Absent, Now::File);
            }
        }
        Err(lost("No file changes were kept for this selection."))
    }

    fn plan(&self, book: &Book, selection: &Selection<'_>, places: &Places<'_>) -> Result<Plan, ProjectError> {
        let base = selection.base()?;
        let mut candidates = BTreeMap::<String, Vec<_>>::new();
        let mut incomplete = selection.incomplete;
        let mut missing = BTreeSet::new();
        let mut other_acts = 0u32;
        let mut effects = Vec::new();
        let mut hash = Sha256::new();
        hash.update(format!(
            "{:?}",
            (&self.thread, self.turn, &self.selection, &self.project, &self.restore)
        ));
        for part in &selection.parts {
            let point = &part.point;
            hash.update(format!(
                "{:?}",
                (&part.member.thread, part.member.turn, &point.id, &point.scope.folders)
            ));
            let prefix = selection.prefix(point)?;
            let (files, partial, mut skipped) = self.candidates(book, point, &part.member.scope)?;
            incomplete |= partial;
            skipped.extend(book.kept_beside(&part.member.point).map_err(|error| storage(&error))?);
            let relative = |path: &str| prefix.join(path).to_string_lossy().into_owned();
            missing.extend(skipped.iter().map(|path| relative(path)));
            for mut file in files {
                file.path = relative(&file.path);
                if let RecoveryScope::Change { path, .. } = &self.selection
                    && *path != file.path
                {
                    continue;
                }
                candidates.entry(file.path.clone()).or_default().push((part, file));
            }
            other_acts = other_acts.saturating_add(part.reported.other_acts);
            effects.extend(part.reported.effects.iter().take(8 - effects.len()).cloned());
        }
        if candidates.is_empty() && matches!(self.selection, RecoveryScope::Change { .. }) {
            return Err(ProjectError::Invalid(
                "Choose a file listed in this turn’s preview.".into(),
            ));
        }
        let mut rules = restore::PreviewRules::default();
        let mut files = Vec::with_capacity(candidates.len());
        for (path, steps) in candidates {
            let full = base.join(&path);
            let file = self.planned(book, places, &mut rules, &path, &full.to_string_lossy(), steps)?;
            hash.update(format!("{:?}", (&file.shown, file.now, file.group, file.then.entry())));
            files.push(file);
        }
        files.sort_by_key(|file| match (file.shown.outcome, file.shown.conflict) {
            (RecoveryOutcome::Restores | RecoveryOutcome::KeepsLaterEdits, _) => 0,
            (_, Some(conflict)) if conflict.can_be_included() => 1,
            (RecoveryOutcome::Conflict, _) => 2,
            (RecoveryOutcome::Unchanged, _) => 3,
        });
        let more = files.len().saturating_sub(MAX_FILES) as u32;
        files.truncate(MAX_FILES);
        hash.update(format!(
            "{:?}",
            (incomplete, &missing, more, &selection.restores, other_acts, &effects)
        ));
        let preview = RecoveryPreview {
            thread: self.thread.clone(),
            turn: self.turn,
            scope: self.selection.clone(),
            turns: selection.parts.len() as u32,
            restore: self.restore.clone(),
            at: selection
                .parts
                .iter()
                .map(|part| part.point.at)
                .min()
                .unwrap_or_default(),
            folders: selection
                .saved
                .folders
                .iter()
                .map(|folder| folder.path.clone())
                .collect(),
            base: base.to_string_lossy().into_owned(),
            digest: hash.finalize()[..16].iter().map(|byte| format!("{byte:02x}")).collect(),
            stale: false,
            files: files.iter().map(|file| file.shown.clone()).collect(),
            more,
            incomplete,
            not_covered_count: missing.len() as u32,
            not_covered: missing.into_iter().take(MAX_NOT_COVERED).collect(),
            other_acts,
            effects,
            restores: selection.restores.clone(),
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
                    Now::File(found) if Some(found.entry) == file.now && found.group == file.group => Some(found),
                    Now::Absent if file.now.is_none() => None,
                    _ => return Err(changed()),
                };
                let then = file.then.materialize(book)?;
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
        let selection = Selection::open(&mut book, &self)?;
        let places = Places::open(
            selection.base()?,
            &selection.saved,
            &selection.current,
            &self.registered,
        )?;
        let plan = self.plan(&book, &selection, &places)?;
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
                parent: &selection.parent,
                at: self.now,
                scope: &selection.saved,
                folders: selection.folders(&book)?,
                wanted,
            };
            done = restore.run(&mut book, &places, selection.key.as_deref())?;
        }
        Ok(Recovery::Done(Box::new(RecoveredFiles {
            thread: self.thread,
            turn: self.turn,
            scope: self.selection,
            restore: (!done.restored.is_empty()).then_some(id),
            restored: done.restored,
            left: done.left,
        })))
    }
}
