mod compare;
mod journal;
mod older;
#[cfg(test)]
mod tests;

use super::keep::{Book, Entry, NewPoint, lost};
use super::restore::{self, Found, Now, Places, Restore, Wanted};
use super::{Keeper, LOOK_LIMITS, MAX_MERGED, ProjectError, Scope, Settlement, Start, history, merge};
use crate::project::actions::ActionProject;
use crate::project::{Folder, copies};
use crowbar_protocol::lever::{
    ChangeKind, CopyChange, CopyComparison, CopyFolder, INTEGRATION_STALE, IntegrationAction, IntegrationFile,
    IntegrationGoal, IntegrationPreview, IntegrationReceipt, IntegrationResult, IntegrationSource, IntegrationState,
    ProjectCopy, ProjectScriptRun, UpdateProject,
};
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

pub(crate) use journal::{Application, Check};

type Result<T> = std::result::Result<T, ProjectError>;
const NO_START: &str = "Lever didn’t keep the starting files of this copy. Keep the copy and compare it by hand.";
const NO_POINT: &str = "Choose a recovery point from this project’s history.";
const NO_SELECTION: &str = "Choose one or more changes from the comparison.";
const PERSON: &str = "This selection needs the person. Review the copies in the drawer or terminal.";
const CONFLICT: &str =
    "The edits overlap. Keep the files as they are and choose a different change or revise the copy.";
const UNAVAILABLE: &str = "This file is missing, protected, linked or outside the folders Lever can check.";
const MAX_CHANGES: usize = 256;
const MAX_SELECTED: usize = 64;
const MAX_DETAILS: usize = 256 * 1024;
pub(crate) const RECENT_APPLICATIONS: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Assignment {
    pub(crate) task: String,
    pub(crate) point: String,
    pub(crate) expected: Vec<String>,
    pub(crate) reported: BTreeSet<String>,
    pub(crate) parent: String,
    pub(crate) turn_id: i64,
    pub(crate) automatic: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VersionInput {
    pub(crate) selection: crowbar_protocol::lever::SelectedVersion,
    pub(crate) paths: copies::version::StartingPaths,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Source {
    pub(crate) copy: ProjectCopy,
    pub(crate) version: Option<Box<VersionInput>>,
    pub(crate) thread: Option<String>,
    pub(crate) first_turn: Option<String>,
    pub(crate) assignment: Option<Assignment>,
    pub(crate) other_acts: u32,
    pub(crate) turn_watermark: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Plan {
    pub(crate) project: ActionProject,
    pub(crate) goal: Option<Box<IntegrationGoal>>,
    pub(crate) goal_points: Vec<String>,
    pub(crate) registered: Vec<String>,
    pub(crate) sources: Vec<Source>,
    pub(crate) parent: Option<String>,
    pub(crate) protected: BTreeSet<&'static str>,
}

pub(crate) struct SelectedCopy {
    pub(crate) copy: String,
    pub(crate) task: String,
    pub(crate) path: String,
    pub(crate) through_turn: i64,
}

pub(crate) struct Completed {
    pub(crate) result: IntegrationResult,
    pub(crate) selected: Vec<SelectedCopy>,
}

pub(crate) struct Job {
    pub(crate) keeper: Keeper,
    pub(crate) settlement: Arc<Settlement>,
    pub(crate) cancelled: Arc<AtomicBool>,
    pub(crate) plan: Plan,
    pub(crate) action: IntegrationAction,
    pub(crate) reports: Vec<(usize, super::ReadReports)>,
    pub(crate) at: i64,
}

fn scope(folder: &CopyFolder) -> Scope {
    Scope {
        cwd: folder.path.clone(),
        folders: vec![Folder {
            path: folder.path.clone(),
            identity: folder.identity.clone(),
        }],
        excluded: BTreeSet::new(),
        excluded_identities: BTreeSet::new(),
    }
}

fn fingerprint(value: impl std::fmt::Debug) -> String {
    let mut hash = Sha256::new();
    hash.update(format!("{value:?}"));
    format!("{:x}", hash.finalize())
}

pub(crate) fn start_id(copy: &ProjectCopy) -> String {
    let revision = copy.git.as_ref().map(|git| (&git.base_revision, &git.start_revision));
    format!("{}:{}", copy.id, fingerprint((&copy.working.identity, revision)))
}

pub(crate) fn remember(state: &Path, copy: &ProjectCopy, folder: &CopyFolder, paths: Option<[u8; 32]>) -> Result<()> {
    let mut book = Book::open(&Keeper::file(state))?;
    let point = start_id(copy);
    if book.point(&point)?.is_some() {
        return Ok(());
    }
    copies::verify(folder)?;
    let mut snapshot = history::capture(&scope(folder), &[], LOOK_LIMITS);
    let git = if copy.git.is_some() && folder != &copy.working {
        copies::removal::git_files(folder)
            .ok()
            .and_then(|files| serde_json::to_string(&files).ok())
    } else {
        None
    };
    copies::verify(folder)?;
    let large = snapshot.take_large();
    book.save_start_with_evidence(
        &Start {
            point,
            project: copy.project.clone(),
            at: copy.created_at,
            scope: scope(&copy.working),
            snapshot: Arc::new(snapshot),
            large,
        },
        paths,
        git.as_deref(),
    )
}

fn git_at_start(book: &Book, copy: &ProjectCopy) -> Option<copies::removal::GitFiles> {
    if copy.git.is_none() {
        return Some(BTreeMap::new());
    }
    let stored: String = book
        .conn
        .query_row(
            "SELECT files FROM copy_git_starts WHERE point=?1",
            [start_id(copy)],
            |row| row.get(0),
        )
        .ok()?;
    serde_json::from_str(&stored).ok()
}

pub(crate) fn inspect_copies(
    keeper: Option<&Keeper>,
    plan: &copies::removal::Plan,
    automatic: bool,
    harnesses: &[(u32, u64)],
) -> copies::removal::Inspection {
    let book = std::cell::LazyCell::new(|| keeper?.open().ok());
    let check = copies::removal::Check::new(automatic, harnesses);
    let mut inspection = plan.inspect(&check, |copy| git_at_start(book.as_ref()?, copy));
    inspection.check_git();
    inspection
}

fn stale() -> ProjectError {
    ProjectError::Changed(INTEGRATION_STALE)
}

fn missing() -> ProjectError {
    ProjectError::Invalid(NO_POINT.into())
}

fn contents(now: Now) -> Result<Option<Found>> {
    match now {
        Now::File(file) => Ok(Some(file)),
        Now::Absent => Ok(None),
        Now::Unusable => Err(lost(UNAVAILABLE)),
    }
}

fn kept(book: &Book, entry: Option<Entry>) -> Result<Option<Found>> {
    entry
        .map(|entry| {
            let bytes = book.contents(&entry.digest)?.ok_or_else(|| lost(NO_START))?;
            Ok(Found {
                entry,
                bytes,
                group: None,
            })
        })
        .transpose()
}

fn entry(found: Option<&Found>) -> Option<Entry> {
    found.map(|file| file.entry)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Version {
    entry: Option<Entry>,
    group: Option<u32>,
}

impl Version {
    fn of(file: Option<&Found>) -> Self {
        Self {
            entry: entry(file),
            group: file.and_then(|file| file.group),
        }
    }

    fn observed(now: &Now) -> Self {
        Self {
            entry: now.entry(),
            group: now.group(),
        }
    }

    fn matches(self, now: &Now) -> bool {
        now.matches(self.entry) && self.group == now.group()
    }
}

fn group_for_addition(places: &Places<'_>, path: &str, now: Option<&Found>, then: Option<&mut Found>) -> Result<()> {
    if now.is_none()
        && let Some(added) = then
        && added.group.is_none()
    {
        added.group = Some(places.inherited_group(path).ok_or_else(|| lost(restore::GROUP))?);
    }
    Ok(())
}

fn text(found: &Found) -> Option<&str> {
    if found.bytes.len() > MAX_MERGED {
        return None;
    }
    let value = std::str::from_utf8(&found.bytes).ok()?;
    (!value
        .chars()
        .any(|c| UpdateProject::unsafe_character(c) && !matches!(c, '\r' | '\n' | '\t')))
    .then_some(value)
}

fn changed(bytes: Vec<u8>, mode: u32) -> Found {
    let digest = Sha256::digest(&bytes).into();
    Found {
        group: None,
        bytes,
        entry: Entry { digest, mode },
    }
}

fn join(base: Option<&Found>, incoming: Option<&Found>, current: Option<&Found>) -> Result<Option<Found>> {
    let digest = |file: Option<&Found>| entry(file).map(|entry| entry.digest);
    if digest(incoming) == digest(current) || digest(incoming) == digest(base) {
        return Ok(current.cloned());
    }
    if digest(current) == digest(base) {
        let mut result = incoming.cloned();
        if let (Some(file), Some(destination)) = (&mut result, current) {
            file.entry.mode = destination.entry.mode;
            file.group = destination.group;
        }
        return Ok(result);
    }
    if let (Some(base), Some(incoming), Some(current)) = (base, incoming, current)
        && let (Some(base), Some(incoming), Some(original)) = (text(base), text(incoming), text(current))
        && let Some(merged) = merge::merge(base, incoming, original)
    {
        let mut merged = changed(merged.into_bytes(), current.entry.mode);
        merged.group = current.group;
        return Ok(Some(merged));
    }
    Err(lost(CONFLICT))
}

fn preview(
    destination: &CopyFolder,
    mut files: Vec<IntegrationFile>,
    digest: String,
    places: &Places<'_>,
    planned: &[Wanted],
) -> IntegrationPreview {
    for file in &mut files {
        if file.conflict.is_none()
            && let Some(item) = planned.iter().find(|item| item.path == file.path)
        {
            if !places.keeps_layout(item, planned) {
                file.conflict = Some(restore::GIT_LAYOUT.into());
            } else if !places.keeps_group(item) {
                file.conflict = Some(restore::GROUP.into());
            }
        }
        if file.conflict.is_none() && !places.stays_visible(&file.path, planned) {
            file.conflict = Some(
                "The combined .gitignore rules would prevent recovery of this file. Review the rules and choose again."
                    .into(),
            );
        }
    }
    let ready = files.iter().any(|file| !file.unchanged) && files.iter().all(|file| file.conflict.is_none());
    IntegrationPreview {
        goal: None,
        destination: destination.clone(),
        sources: Vec::new(),
        other_acts: 0,
        files,
        digest: ready.then_some(digest),
    }
}

impl Plan {
    fn destination(&self) -> Result<&CopyFolder> {
        let first = self
            .sources
            .first()
            .ok_or_else(|| ProjectError::Invalid(NO_SELECTION.into()))?;
        let destination = &first.copy.source;
        if self
            .sources
            .iter()
            .any(|item| item.copy.source != *destination || item.copy.project != self.project.id)
        {
            return Err(lost("Choose copies made from the same project folder."));
        }
        self.owns(destination)?;
        Ok(destination)
    }

    fn owns(&self, destination: &CopyFolder) -> Result<()> {
        if !std::iter::once(&self.project.primary)
            .chain(&self.project.folders)
            .any(|root| root == destination)
        {
            return Err(stale());
        }
        copies::verify(destination)?;
        Ok(())
    }
}

fn sole_reporter(reports: &super::Reported, path: &str) -> bool {
    reports.own.contains(path) && !reports.since.contains_key(path) && !reports.during.contains_key(path)
}

impl Job {
    fn read_reports(&mut self) -> Result<()> {
        if self.plan.parent.is_some() && (self.plan.sources.len() != 1 || !matches!(self.reports.as_slice(), [(0, _)]))
        {
            return Err(lost(PERSON));
        }
        for (index, read) in &self.reports {
            let reports = read(&BTreeSet::new())?;
            let task = self.plan.sources[*index].assignment.as_mut().ok_or_else(stale)?;
            task.reported.retain(|path| sole_reporter(&reports, path));
        }
        Ok(())
    }

    fn reports_current(&self) -> bool {
        self.plan.parent.is_none()
            || self.reports.iter().all(|(index, read)| {
                self.plan.sources[*index].assignment.as_ref().is_some_and(|task| {
                    read(&BTreeSet::new())
                        .is_ok_and(|reports| task.reported.iter().all(|path| sole_reporter(&reports, path)))
                })
            })
    }

    pub(crate) fn perform(mut self, mut permit: impl FnMut(Option<&str>) -> bool) -> Result<Completed> {
        self.read_reports()?;
        if !self.keeper.settled() {
            return Err(lost("Lever is still saving the files. Try again shortly."));
        }
        let _lock = self
            .keeper
            .restoring
            .lock()
            .map_err(|_| lost("Restart Lever to review the saved files."))?;
        let mut book = self.keeper.open()?;
        let mut selected_copies = Vec::new();
        let result = match &self.action {
            IntegrationAction::Compare { .. } => {
                let comparison = compare::Comparison::read(&mut book, &self)?;
                Ok(IntegrationResult::Compared(comparison.shown))
            }
            IntegrationAction::Preview { selected, .. } | IntegrationAction::Apply { selected, .. } => {
                let selection = compare::Comparison::read(&mut book, &self)?.select(&book, &self.plan, selected)?;
                let IntegrationAction::Apply { preview, .. } = &self.action else {
                    return Ok(Completed {
                        result: IntegrationResult::Preview(selection.preview),
                        selected: Vec::new(),
                    });
                };
                if selection.preview.digest.as_ref() != Some(preview) {
                    return Err(stale());
                }
                self.apply(&mut book, selection, preview, &mut permit)
            }
            IntegrationAction::History { before } => journal::history(&book, &self.plan.project.id, before.as_deref()),
            IntegrationAction::Inspect { point } => self.inspect(&book, point, &mut selected_copies),
            IntegrationAction::Review { point } | IntegrationAction::Recover { point, .. } => {
                self.review(&mut book, point, &mut || permit(None))
            }
            IntegrationAction::Check { .. } => Err(missing()),
        };
        self.keeper.expired(book.expired_integrations);
        result.map(|result| Completed {
            result,
            selected: selected_copies,
        })
    }
}
