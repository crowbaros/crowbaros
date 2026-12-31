use super::super::OpenDirectory;
use super::{
    ActionCopy, ActionLeaf, CgroupManager, Directory, GroupState, Leaf, Project, confirmed_empty, ipc_cgroup, valid,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct SavedGroup {
    project: Option<String>,
    standalone: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    copy: Option<String>,
    leaf: (u64, u64),
    parent: Option<(u64, u64)>,
    #[serde(flatten)]
    identity: SavedIdentity,
    #[serde(skip)]
    pending_observation: bool,
    #[serde(skip)]
    repopulated: bool,
    #[serde(skip)]
    interrupted_vacancy: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "IdentityFlags", into = "IdentityFlags")]
enum SavedIdentity {
    Recorded,
    Unverified,
    InterruptedDrain,
    InterruptedVacancy,
    Drained,
    Vacant,
}

impl SavedIdentity {
    fn vacant(self) -> bool {
        matches!(self, Self::Drained | Self::Vacant)
    }

    fn previously_drained(self) -> bool {
        matches!(self, Self::Drained | Self::InterruptedDrain | Self::InterruptedVacancy)
    }

    fn after(self, observation: Unresolved) -> Self {
        match observation {
            Unresolved::Drained => Self::Drained,
            Unresolved::Vacant => Self::Vacant,
            Unresolved::Displaced
                if self.vacant() || matches!(self, Self::InterruptedDrain | Self::InterruptedVacancy) =>
            {
                Self::Vacant
            }
            Unresolved::Repopulated if self == Self::Vacant || self == Self::InterruptedVacancy => Self::Vacant,
            Unresolved::Repopulated | Unresolved::Displaced => Self::Unverified,
            Unresolved::Unreadable => self,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct IdentityFlags {
    #[serde(default)]
    absent: Option<bool>,
    #[serde(default)]
    vacant: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recovering: Option<u8>,
}

impl From<IdentityFlags> for SavedIdentity {
    fn from(flags: IdentityFlags) -> Self {
        match (flags.absent, flags.vacant, flags.recovering) {
            (None | Some(false), false, None) => Self::Recorded,
            (Some(true), true, _) => Self::Vacant,
            (Some(false), true, None) => Self::Drained,
            (Some(false), true, Some(2)) => Self::InterruptedVacancy,
            (Some(false), true, Some(_)) => Self::InterruptedDrain,
            _ => Self::Unverified,
        }
    }
}

impl From<SavedIdentity> for IdentityFlags {
    fn from(identity: SavedIdentity) -> Self {
        Self {
            absent: Some(matches!(identity, SavedIdentity::Unverified | SavedIdentity::Vacant)),
            vacant: identity.vacant()
                || matches!(
                    identity,
                    SavedIdentity::InterruptedDrain | SavedIdentity::InterruptedVacancy
                ),
            recovering: match identity {
                SavedIdentity::InterruptedDrain => Some(1),
                SavedIdentity::InterruptedVacancy => Some(2),
                _ => None,
            },
        }
    }
}

pub(crate) enum CopyRelease {
    Thread,
    RecoveredThread,
    AbsentThread,
    Standalone,
}

impl Directory {
    pub(super) fn nested_action_vacant(&self) -> bool {
        missing(&self.path)
            || self
                .with_verified_dir(|dir| empty_or_missing(&dir.join("project-action")))
                .is_some_and(|vacant| vacant && self.current())
    }

    pub(super) fn contains_only(&self, known: impl Fn(&fs::DirEntry) -> bool) -> bool {
        self.current()
            && fs::read_to_string(self.path.join("cgroup.procs")).is_ok_and(|s| s.trim().is_empty())
            && fs::read_dir(&self.path).is_ok_and(|mut entries| {
                entries.all(|entry| {
                    let Ok(entry) = entry else { return false };
                    entry.file_type().is_ok_and(|kind| kind.is_file())
                        || confirmed_empty(&entry.path())
                        || known(&entry)
                        || (missing(&entry.path()) && self.current())
                })
            })
    }
}

fn missing(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
}

pub(super) fn empty_or_missing(path: &Path) -> bool {
    GroupState::read(path).vacant()
}

#[derive(Clone)]
pub(super) struct InterruptedAction {
    owner: Directory,
    action: Directory,
    next: Instant,
    delay: Duration,
}

impl InterruptedAction {
    fn finished(&self) -> bool {
        matches!(self.owner.check_identity(), Ok(false))
            || matches!(
                GroupState::verified(&self.action),
                GroupState::Empty | GroupState::Missing | GroupState::Displaced
            )
    }

    fn stop(&self) -> bool {
        if self.finished() {
            return true;
        }
        self.action
            .with_verified_dir(|path| {
                if !self.owner.current() {
                    return false;
                }
                if super::super::write_cgroup_file(&path.join("cgroup.kill"), "1\n").is_ok() {
                    return true;
                }
                super::super::kill_cgroup_procs_fallback(path, &[]);
                self.finished()
            })
            .unwrap_or(false)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Unresolved {
    Drained,
    Repopulated,
    Vacant,
    Displaced,
    Unreadable,
}

impl From<io::Error> for Unresolved {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::NotFound => Self::Vacant,
            io::ErrorKind::NotADirectory => Self::Displaced,
            _ => Self::Unreadable,
        }
    }
}

fn project_dir(threads: &Path, project: &str) -> io::Result<Directory> {
    valid(project)?;
    let base = Directory::identify(threads.join(ipc_cgroup::PROJECT_GROUPS_DIR_NAME))?;
    Directory::identify(base.path.join(project))
}

#[derive(Clone)]
pub(super) struct ReservedCopy {
    project: String,
    copy: String,
    owner: String,
    parent: Option<(u64, u64)>,
    leaf: (u64, u64),
    standalone: bool,
    observed: Option<Arc<OpenDirectory>>,
    pending_vacancy: bool,
}

impl ReservedCopy {
    fn observe(&mut self, threads: &Directory) -> Option<bool> {
        if let Some(group) = &self.observed {
            return Some(group.vacant());
        }
        valid(&self.owner).ok()?;
        let project = project_dir(&threads.path, &self.project).ok()?;
        if Some(project.identity()) != self.parent {
            return None;
        }
        let owner = match Directory::identify(project.path.join(&self.owner)) {
            Ok(owner) => owner,
            Err(error) if self.standalone && error.kind() == io::ErrorKind::NotFound => {
                return (project.current() && threads.current()).then_some(true);
            }
            Err(_) => return None,
        };
        if owner.identity() != self.leaf {
            return None;
        }
        let opened = owner.open_verified()?;
        if !project.current() || !threads.current() {
            return None;
        }
        let action = if self.standalone {
            opened
        } else {
            match Directory::identify(opened.path.join("project-action")) {
                Ok(action) => action.open_verified()?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Some(true),
                Err(_) => return None,
            }
        };
        let vacant = action.vacant();
        self.observed = Some(Arc::new(action));
        Some(vacant)
    }
}

impl SavedGroup {
    pub(crate) fn repopulated(&self) -> bool {
        self.repopulated
    }

    pub(crate) fn interrupted_vacancy(&self) -> bool {
        self.interrupted_vacancy
    }

    pub(crate) fn repopulated_from(&self, next: &Self) -> bool {
        self.identity.previously_drained() && next.identity == SavedIdentity::Unverified
    }

    fn interrupted_drain(&self) -> bool {
        matches!(
            self.identity,
            SavedIdentity::InterruptedDrain | SavedIdentity::InterruptedVacancy
        ) && self.copy.is_none()
    }

    fn reservation(&self, owner: &str) -> Option<ReservedCopy> {
        Some(ReservedCopy {
            project: self.project.clone()?,
            copy: self.copy.clone()?,
            owner: owner.into(),
            parent: self.parent,
            leaf: self.leaf,
            standalone: self.standalone,
            observed: None,
            pending_vacancy: false,
        })
    }

    fn observation(&self, threads: &Directory, id: &str) -> Unresolved {
        let observed = match self.locate(&threads.path, id) {
            Ok((project, dir)) if project.as_ref().is_none_or(Directory::current) => match GroupState::verified(&dir) {
                GroupState::Empty => Unresolved::Drained,
                GroupState::Missing => Unresolved::Vacant,
                _ => Unresolved::Unreadable,
            },
            Err(reason) => reason,
            _ => Unresolved::Unreadable,
        };
        if threads.current() {
            observed
        } else {
            Unresolved::Unreadable
        }
    }

    fn project_dir(&self, threads: &Path, id: &str) -> io::Result<Option<Directory>> {
        valid(id)?;
        self.project
            .as_deref()
            .map(|name| project_dir(threads, name))
            .transpose()
    }

    fn matches(&self, project: Option<&Directory>, dir: &Directory) -> bool {
        project.map(Directory::identity) == self.parent && dir.identity() == self.leaf
    }

    fn locate(&self, threads: &Path, id: &str) -> Result<(Option<Directory>, Directory), Unresolved> {
        let project = self.project_dir(threads, id)?;
        let path = project.as_ref().map_or(threads, |dir| dir.path.as_path()).join(id);
        let same_project = project.as_ref().map(Directory::identity) == self.parent;
        match Directory::identify(path) {
            Ok(dir) => {
                let same_leaf = self.matches(project.as_ref(), &dir);
                if same_leaf && self.identity == SavedIdentity::Recorded {
                    return Ok((project, dir));
                }
                if !(same_leaf || self.standalone && self.copy.is_none() || self.identity.vacant()) {
                    return Err(Unresolved::Displaced);
                }
                match GroupState::verified(&dir) {
                    GroupState::Empty if same_leaf && self.identity != SavedIdentity::Vacant => {
                        Err(Unresolved::Drained)
                    }
                    GroupState::Empty | GroupState::Missing => Err(Unresolved::Vacant),
                    GroupState::Populated if same_leaf && self.identity.previously_drained() => {
                        Err(Unresolved::Repopulated)
                    }
                    GroupState::Unavailable if same_leaf && self.identity.previously_drained() => {
                        Err(Unresolved::Unreadable)
                    }
                    _ => Err(Unresolved::Displaced),
                }
            }
            Err(error) if same_project => Err(error.into()),
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    && (self.standalone && self.copy.is_none() || self.identity.vacant()) =>
            {
                Err(Unresolved::Vacant)
            }
            Err(_) => Err(Unresolved::Displaced),
        }
    }
}

impl CgroupManager {
    fn end_interrupted_action(&mut self, owner: Directory, action: Directory) {
        let delay = Duration::from_millis(100);
        let pending = InterruptedAction {
            owner,
            action,
            next: Instant::now() + delay,
            delay,
        };
        if !pending.stop() {
            self.groups.interrupted.push(pending);
        }
    }

    pub(super) fn recovered_action_ready(&mut self, thread: &Path) -> bool {
        self.groups
            .interrupted
            .retain(|pending| pending.owner.path != thread || !pending.finished());
        !self
            .groups
            .interrupted
            .iter()
            .any(|pending| pending.owner.path == thread)
    }

    pub(in crate::cgroup) fn next_action_retry(&self) -> Option<Instant> {
        self.groups.interrupted.iter().map(|action| action.next).min()
    }

    pub(in crate::cgroup) fn retry_interrupted_actions(&mut self, now: Instant) {
        self.groups.interrupted.retain_mut(|action| {
            if action.next > now {
                return true;
            }
            if action.stop() {
                return false;
            }
            action.delay = (action.delay * 2).min(Duration::from_secs(30));
            action.next = now + action.delay;
            true
        });
    }

    pub(crate) fn saved_group(&self, owner: &str) -> Option<SavedGroup> {
        let (project, standalone, copy, leaf) = if let Some(leaf) = self.groups.threads.get(owner) {
            (
                leaf.project.clone(),
                false,
                leaf.action_copy.as_ref().map(|copy| copy.id.clone()),
                leaf.dir.clone(),
            )
        } else {
            let action = self.groups.actions.get(owner)?;
            (
                Some(action.project.clone()),
                true,
                action.copy.as_ref().map(|copy| copy.id.clone()),
                action.placement.upgrade()?.as_ref().clone(),
            )
        };
        let parent = if let Some(id) = &project {
            let dir = &self.groups.projects.get(id)?.dir;
            if !dir.current() {
                return None;
            }
            Some(dir.identity())
        } else {
            None
        };
        leaf.current().then_some(SavedGroup {
            project,
            standalone,
            copy,
            leaf: leaf.identity(),
            parent,
            identity: SavedIdentity::Recorded,
            pending_observation: false,
            repopulated: false,
            interrupted_vacancy: false,
        })
    }

    fn group_to_record(&mut self, owner: &str) -> Result<SavedGroup, String> {
        let group = self.saved_group(owner).ok_or("Could not verify the control group.")?;
        if !self.groups.reserved_copies.is_empty() {
            let threads = self.threads_dir();
            for copy in self
                .groups
                .reserved_copies
                .iter_mut()
                .filter(|copy| copy.owner == owner)
            {
                if copy.pending_vacancy
                    || copy.standalone
                    || group.standalone
                    || group.project.as_ref() != Some(&copy.project)
                    || group.parent != copy.parent
                    || group.leaf != copy.leaf
                    || threads.as_ref().and_then(|dir| copy.observe(dir)) != Some(true)
                {
                    return Err("Could not verify the control group.".into());
                }
            }
        }
        Ok(group)
    }

    pub(crate) fn record_group(
        &mut self,
        owner: &str,
        save: impl FnOnce(&SavedGroup) -> Result<(), String>,
    ) -> Result<(), String> {
        if let Err(error) = self.group_to_record(owner).and_then(|group| save(&group)) {
            if let Some(prior) = self.groups.threads.get_mut(owner).and_then(|leaf| leaf.prior.take()) {
                self.groups.threads.remove(owner);
                self.groups.unverified.insert(owner.to_owned(), *prior);
                self.groups.placements.invalidate();
            }
            return Err(error);
        }
        if let Some(leaf) = self.groups.threads.get_mut(owner) {
            leaf.recovered = false;
            self.groups.reserved_copies.retain(|copy| copy.owner != owner);
            if leaf.prior.take().is_some() {
                let placement = super::Placement::new(leaf.project.as_deref());
                self.groups.assign(owner, placement);
            }
        }
        Ok(())
    }

    pub(crate) fn action_ended(&self, project: &str, run: &str) -> bool {
        if let Some(action) = self.groups.actions.get(run) {
            return action.project == project && !action.in_use();
        }
        let Some(group) = self.groups.projects.get(project) else {
            return false;
        };
        if !group.dir.current() || valid(run).is_err() {
            return false;
        }
        let path = group.dir.path.join(run);
        empty_or_missing(&path)
    }

    fn remember_unverified_group(&mut self, id: &str, group: &SavedGroup) {
        if !group.standalone {
            self.groups.unverified.insert(id.into(), group.clone());
        }
        self.remember_reserved_copy(id, group);
    }

    fn remember_reserved_copy(&mut self, id: &str, group: &SavedGroup) {
        if let Some(mut reservation) = group.reservation(id) {
            if self
                .groups
                .reserved_copies
                .iter()
                .any(|copy| copy.owner == id && copy.copy == reservation.copy)
            {
                return;
            }
            if let Some(threads) = self.threads_dir() {
                reservation.observe(&threads);
            }
            self.groups.reserved_copies.push(reservation);
        }
    }

    fn retire_drained_leaves(&mut self) {
        let gone = self
            .groups
            .threads
            .extract_if(|_, leaf| {
                (missing(&leaf.dir.path) || leaf.recovered && GroupState::verified(&leaf.dir).vacant())
                    && !leaf.action_in_use()
            })
            .collect::<Vec<_>>();
        for (id, leaf) in gone {
            let parent = leaf
                .project
                .as_ref()
                .and_then(|name| self.groups.projects.get(name))
                .map(|project| project.dir.identity());
            let group = SavedGroup {
                project: leaf.project,
                standalone: false,
                copy: leaf.action_copy.map(|copy| copy.id.clone()),
                leaf: leaf.dir.identity(),
                parent,
                identity: SavedIdentity::Unverified,
                pending_observation: false,
                repopulated: false,
                interrupted_vacancy: false,
            };
            self.remember_unverified_group(&id, &group);
            self.clear_empty_retirement(&id);
            self.groups.placements.invalidate();
        }
    }

    pub(crate) fn confirm_vacancies(&mut self, mut save: impl FnMut(&str, &SavedGroup) -> bool) {
        if self.groups.unverified.is_empty() && self.groups.threads.is_empty() {
            return;
        }
        let Some(threads) = self.threads_dir() else { return };
        self.retire_drained_leaves();
        for (id, group) in &mut self.groups.unverified {
            let observation = group.observation(&threads, id);
            if group.interrupted_drain()
                && group.pending_observation
                && observation == Unresolved::Repopulated
                && !group.repopulated
            {
                group.identity = SavedIdentity::Vacant;
                group.pending_observation = false;
                self.groups.placements.invalidate();
                continue;
            }
            let identity = if group.identity == SavedIdentity::Vacant {
                SavedIdentity::Vacant
            } else {
                group.identity.after(observation)
            };
            if group.identity.previously_drained() && observation == Unresolved::Repopulated {
                group.repopulated = true;
            }
            if identity == group.identity && !group.pending_observation {
                continue;
            }
            if !identity.vacant() || group.identity.vacant() || group.interrupted_drain() {
                let prior = group.identity;
                let interrupted = group.interrupted_drain() && identity.vacant();
                group.interrupted_vacancy = interrupted;
                group.identity = identity;
                group.pending_observation = !save(id, group);
                if group.pending_observation && interrupted {
                    group.identity = if prior == SavedIdentity::InterruptedVacancy {
                        SavedIdentity::InterruptedVacancy
                    } else {
                        SavedIdentity::InterruptedDrain
                    };
                } else {
                    group.interrupted_vacancy = false;
                }
                self.groups.placements.invalidate();
                continue;
            }
            let reservation = self.groups.reserved_copies.iter_mut().find(|copy| copy.owner == *id);
            if reservation
                .as_ref()
                .is_some_and(|copy| copy.observed.as_ref().is_some_and(|action| !action.vacant()))
            {
                continue;
            }
            let vacant = SavedGroup {
                identity,
                pending_observation: false,
                repopulated: false,
                interrupted_vacancy: false,
                copy: None,
                ..group.clone()
            };
            if save(id, &vacant) {
                *group = vacant;
                self.groups.reserved_copies.retain(|copy| copy.owner != *id);
                self.groups.placements.invalidate();
            } else if let Some(copy) = reservation {
                copy.pending_vacancy = true;
            }
        }
    }

    pub(crate) fn retry_unsaved_vacancies(
        &mut self,
        before: &HashMap<String, SavedGroup>,
        saved: &HashMap<String, SavedGroup>,
        updates: Vec<(String, Option<SavedGroup>)>,
    ) {
        for (id, observed) in &mut self.groups.unverified {
            if saved.get(id).is_some_and(SavedGroup::interrupted_drain)
                && observed.identity != SavedIdentity::InterruptedDrain
            {
                observed.pending_observation = true;
            }
        }
        for (id, update) in updates {
            let Some(prior) = before.get(&id) else { continue };
            let vacancy_cleared = update
                .as_ref()
                .is_some_and(|next| !prior.identity.vacant() && next.identity.vacant());
            if prior.interrupted_drain() && vacancy_cleared {
                self.remember_unverified_group(&id, prior);
                continue;
            }
            if self
                .groups
                .unverified
                .get(&id)
                .is_some_and(|group| group.pending_observation)
            {
                continue;
            }
            let copy_cleared = update
                .as_ref()
                .is_some_and(|next| prior.copy.is_some() && next.copy.is_none());
            let pending =
                update.is_none() && prior.standalone && prior.copy.is_some() || copy_cleared || vacancy_cleared;
            if pending {
                let verified_owner =
                    copy_cleared && self.groups.threads.get(&id).is_some_and(|leaf| leaf.dir.current());
                if verified_owner {
                    self.remember_reserved_copy(&id, prior);
                } else {
                    self.remember_unverified_group(&id, prior);
                }
            }
        }
    }

    pub(in crate::cgroup) fn vacated_leaf(&self, id: &str) -> Option<Directory> {
        let group = self.groups.unverified.get(id)?;
        if group.identity != SavedIdentity::Drained {
            return None;
        }
        let threads = self.threads_dir()?;
        let project = group.project_dir(&threads.path, id).ok()?;
        let parent = project.as_ref().unwrap_or(&threads);
        let dir = Directory::identify(parent.path.join(id)).ok()?;
        (group.matches(project.as_ref(), &dir) && parent.current() && threads.current()).then_some(dir)
    }

    fn old_reappeared(&self, id: &str, group: &SavedGroup) -> bool {
        matches!(group.identity, SavedIdentity::InterruptedVacancy)
            && !group.repopulated
            && self
                .threads_dir()
                .is_some_and(|threads| group.observation(&threads, id) == Unresolved::Repopulated)
    }

    pub(in crate::cgroup) fn saved_action_may_remain(&self, id: &str) -> Option<bool> {
        let group = self.groups.unverified.get(id)?;
        if self.old_reappeared(id, group) {
            return Some(false);
        }
        if !group.identity.vacant() || group.copy.is_some() {
            return Some(true);
        }
        let occupied = self.threads_dir().is_some_and(|threads| {
            let owner = match &group.project {
                Some(name) => project_dir(&threads.path, name),
                None => Ok(threads),
            };
            owner.is_ok_and(|parent| {
                valid(id).is_ok()
                    && Directory::identify(parent.path.join(id)).is_ok_and(|leaf| !leaf.nested_action_vacant())
            })
        });
        Some(occupied)
    }

    pub(super) fn unverified_thread(&self, id: &str) -> bool {
        self.groups.unverified.get(id).is_some_and(|group| {
            !self.old_reappeared(id, group)
                && (!group.identity.vacant()
                    || self.threads_dir().is_none_or(|threads| {
                        !matches!(
                            group.observation(&threads, id),
                            Unresolved::Drained | Unresolved::Vacant
                        )
                    }))
        })
    }

    pub(in crate::cgroup) fn unverified_work(&self, id: &str) -> bool {
        self.groups
            .unverified
            .get(id)
            .is_some_and(|group| !self.old_reappeared(id, group) && !group.identity.vacant())
            || self
                .vacated_leaf(id)
                .is_some_and(|dir| GroupState::verified(&dir) == GroupState::Populated)
    }

    fn threads_dir(&self) -> Option<Directory> {
        self.root_dir
            .as_ref()
            .and_then(|root| Directory::identify(root.join(ipc_cgroup::THREADS_DIR_NAME)).ok())
    }

    pub(crate) fn release_drained_copies(&mut self, mut release: impl FnMut(&str, &str, CopyRelease) -> bool) {
        for (thread, leaf) in &mut self.groups.threads {
            if let Some(copy) = &leaf.action_copy
                && !leaf.action_in_use()
            {
                let kind = if matches!(leaf.dir.check_identity(), Ok(false)) {
                    CopyRelease::AbsentThread
                } else {
                    CopyRelease::Thread
                };
                if release(thread, &copy.id, kind) {
                    leaf.action_copy = None;
                }
            }
        }
        self.groups.actions.retain(|run, action| {
            action
                .copy
                .as_ref()
                .map(|copy| copy.id.as_str())
                .is_none_or(|copy| action.in_use() || !release(run, copy, CopyRelease::Standalone))
        });
        if !self.groups.reserved_copies.is_empty()
            && let Some(threads) = self.threads_dir()
        {
            self.groups.reserved_copies.retain_mut(|copy| {
                if copy.pending_vacancy || copy.observe(&threads) != Some(true) {
                    return true;
                }
                let kind =
                    if copy.standalone {
                        CopyRelease::Standalone
                    } else if !self.groups.unverified.contains_key(&copy.owner)
                        && self.groups.threads.get(&copy.owner).is_some_and(|leaf| {
                            leaf.recovered && leaf.dir.identity() == copy.leaf && leaf.dir.current()
                        })
                        && self
                            .groups
                            .projects
                            .get(&copy.project)
                            .is_some_and(|project| Some(project.dir.identity()) == copy.parent && project.dir.current())
                    {
                        CopyRelease::RecoveredThread
                    } else {
                        CopyRelease::Thread
                    };
                if !release(&copy.owner, &copy.copy, kind) {
                    return true;
                }
                if let Some(group) = self.groups.unverified.get_mut(&copy.owner) {
                    group.copy = None;
                }
                false
            });
        }
    }

    pub(super) fn copy_reserved(&self, project: &str, copy: &str) -> bool {
        self.groups
            .reserved_copies
            .iter()
            .any(|reservation| reservation.project == project && reservation.copy == copy)
    }

    pub(crate) fn recover_work(
        &mut self,
        known: &HashSet<String>,
        saved: &HashMap<String, SavedGroup>,
    ) -> Vec<(String, Option<SavedGroup>)> {
        let threads = self.threads_dir();
        if threads.is_some() {
            for id in known.iter().filter(|id| !saved.contains_key(*id)) {
                self.end_legacy_project_action(id);
            }
        }
        let mut updates = Vec::new();
        for (id, group) in saved {
            let recorded = if group.standalone {
                id.starts_with("a-") && !known.contains(id) && group.project.is_some()
            } else {
                known.contains(id)
            };
            if !recorded {
                if !group.standalone && !known.contains(id) {
                    updates.push((id.clone(), None));
                }
                continue;
            }
            if group.standalone && group.identity != SavedIdentity::Recorded && group.copy.is_none() {
                updates.push((id.clone(), None));
                continue;
            }
            let Some(threads) = &threads else {
                self.remember_unverified_group(id, group);
                continue;
            };
            let (parent, dir) = match group.locate(&threads.path, id) {
                Ok(placement) => placement,
                Err(Unresolved::Unreadable) => {
                    self.remember_unverified_group(id, group);
                    continue;
                }
                Err(reason) => {
                    let mut observed = SavedGroup {
                        identity: group.identity.after(reason),
                        ..group.clone()
                    };
                    if observed.identity.vacant()
                        || group.reservation(id).and_then(|mut copy| copy.observe(threads)) == Some(true)
                    {
                        observed.copy = None;
                    }
                    if observed.copy.is_some() || !group.standalone {
                        self.remember_unverified_group(id, &observed);
                    }
                    if group.standalone && observed.copy.is_none() {
                        updates.push((id.clone(), None));
                    } else if group.identity != observed.identity || group.copy != observed.copy {
                        updates.push((id.clone(), Some(observed)));
                    }
                    continue;
                }
            };
            let empty = GroupState::verified(&dir) == GroupState::Empty;
            if group.standalone && empty {
                updates.push((id.clone(), None));
                continue;
            }
            let mut group = group.clone();
            if !group.standalone && group.copy.is_some() && dir.nested_action_vacant() {
                group.copy = None;
                updates.push((id.clone(), Some(group.clone())));
            }
            if let (Some(project), Some(parent)) = (&group.project, parent) {
                if group.standalone {
                    self.end_interrupted_action(parent.clone(), dir.clone());
                }
                self.groups
                    .projects
                    .entry(project.clone())
                    .or_insert_with(|| Project::new(parent));
            }
            if group.standalone {
                if let Some(project) = &group.project {
                    let action_copy = group.copy.clone().map(ActionCopy::new);
                    if let Some(copy) = &action_copy
                        && let Some(held) = dir.open_verified()
                    {
                        let _ = copy.group.set(Arc::new(held));
                    }
                    self.groups.actions.insert(
                        id.clone(),
                        ActionLeaf {
                            project: project.clone(),
                            copy: action_copy,
                            dir,
                            placement: Default::default(),
                        },
                    );
                }
                continue;
            }
            let action_copy = group.copy.clone().map(ActionCopy::new);
            if let Ok(action) = Directory::identify(dir.path.join("project-action")) {
                if let Some(copy) = &action_copy
                    && let Some(held) = action.open_verified()
                {
                    let _ = copy.group.set(Arc::new(held));
                }
                self.end_interrupted_action(dir.clone(), action);
            }
            self.groups
                .assigned
                .insert(id.clone(), super::Placement::new(group.project.as_deref()));
            self.groups.threads.insert(
                id.clone(),
                Leaf {
                    prior: None,
                    recovered: true,
                    project: group.project.clone(),
                    dir,
                    action_copy,
                    action_placement: Default::default(),
                },
            );
            if !empty {
                self.retire(id, None);
            }
        }
        updates
    }
}
