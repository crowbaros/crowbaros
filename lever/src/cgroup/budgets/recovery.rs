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
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "IdentityFlags", into = "IdentityFlags")]
enum SavedIdentity {
    Recorded,
    Unverified,
    Vacant,
}

#[derive(Serialize, Deserialize)]
struct IdentityFlags {
    #[serde(default)]
    absent: bool,
    #[serde(default)]
    vacant: bool,
}

impl From<IdentityFlags> for SavedIdentity {
    fn from(flags: IdentityFlags) -> Self {
        match (flags.absent, flags.vacant) {
            (false, false) => Self::Recorded,
            (true, true) => Self::Vacant,
            _ => Self::Unverified,
        }
    }
}

impl From<SavedIdentity> for IdentityFlags {
    fn from(identity: SavedIdentity) -> Self {
        Self {
            absent: identity != SavedIdentity::Recorded,
            vacant: identity == SavedIdentity::Vacant,
        }
    }
}

pub(crate) enum CopyRelease {
    Thread,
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

enum Unresolved {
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
    standalone: bool,
    observed: Option<Arc<OpenDirectory>>,
    pending_vacancy: bool,
}

impl ReservedCopy {
    fn observe(&self, threads: &Directory) -> Option<Arc<OpenDirectory>> {
        valid(&self.owner).ok()?;
        let project = project_dir(&threads.path, &self.project).ok()?;
        let owner = Directory::identify(project.path.join(&self.owner)).ok()?;
        let group = if self.standalone {
            owner.open_verified()?
        } else {
            owner.with_verified_dir(|dir| Directory::identify(dir.join("project-action")).ok()?.open_verified())??
        };
        (owner.current() && project.current() && threads.current()).then(|| Arc::new(group))
    }

    fn vacant(&self, threads: &Directory) -> bool {
        if self.pending_vacancy {
            return false;
        }
        if let Some(group) = &self.observed {
            return group.vacant();
        }
        if valid(&self.owner).is_err() {
            return false;
        }
        let vacant = match project_dir(&threads.path, &self.project) {
            Ok(project) => {
                let path = project.path.join(&self.owner);
                let vacant = if self.standalone {
                    empty_or_missing(&path)
                } else {
                    match Directory::identify(path) {
                        Ok(owner) => owner.nested_action_vacant(),
                        Err(error) => error.kind() == io::ErrorKind::NotFound,
                    }
                };
                vacant && project.current()
            }
            Err(error) => error.kind() == io::ErrorKind::NotFound,
        };
        vacant && threads.current()
    }
}

impl SavedGroup {
    fn reservation(&self, owner: &str) -> Option<ReservedCopy> {
        Some(ReservedCopy {
            project: self.project.clone()?,
            copy: self.copy.clone()?,
            owner: owner.into(),
            standalone: self.standalone,
            observed: None,
            pending_vacancy: false,
        })
    }

    fn vacant(&self, threads: &Directory, id: &str) -> bool {
        let vacant = match self.locate(&threads.path, id) {
            Ok((project, dir)) => {
                GroupState::verified(&dir).vacant() && project.as_ref().is_none_or(Directory::current)
            }
            Err(Unresolved::Vacant) => true,
            Err(_) => false,
        };
        vacant && threads.current()
    }

    fn locate(&self, threads: &Path, id: &str) -> Result<(Option<Directory>, Directory), Unresolved> {
        valid(id)?;
        let project = self
            .project
            .as_deref()
            .map(|name| project_dir(threads, name))
            .transpose()?;
        let path = project.as_ref().map_or(threads, |dir| dir.path.as_path()).join(id);
        let same_project = project.as_ref().map(Directory::identity) == self.parent;
        match Directory::identify(path) {
            Ok(dir) => {
                let same_leaf = same_project && dir.identity() == self.leaf;
                if same_leaf && self.identity == SavedIdentity::Recorded {
                    Ok((project, dir))
                } else if (self.standalone || same_leaf || self.identity == SavedIdentity::Vacant)
                    && GroupState::verified(&dir).vacant()
                {
                    Err(Unresolved::Vacant)
                } else {
                    Err(Unresolved::Displaced)
                }
            }
            Err(error) if same_project => Err(error.into()),
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    && (self.standalone || self.identity == SavedIdentity::Vacant) =>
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
        })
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
        if let Some(mut reservation) = group.reservation(id) {
            reservation.observed = self.threads_dir().and_then(|threads| reservation.observe(&threads));
            self.groups.reserved_copies.push(reservation);
        }
    }

    fn retire_missing_leaves(&mut self) {
        let gone = self
            .groups
            .threads
            .extract_if(|_, leaf| missing(&leaf.dir.path) && !leaf.action_in_use())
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
            };
            self.remember_unverified_group(&id, &group);
            self.groups.placements.invalidate();
        }
    }

    pub(crate) fn confirm_vacancies(&mut self, mut save: impl FnMut(&str, &SavedGroup) -> bool) {
        if self.groups.unverified.is_empty() && self.groups.threads.is_empty() {
            return;
        }
        let Some(threads) = self.threads_dir() else { return };
        self.retire_missing_leaves();
        for (id, group) in &mut self.groups.unverified {
            if group.identity == SavedIdentity::Vacant || !group.vacant(&threads, id) {
                continue;
            }
            let vacant = SavedGroup {
                identity: SavedIdentity::Vacant,
                ..group.clone()
            };
            let saved = save(id, &vacant);
            for copy in self.groups.reserved_copies.iter_mut().filter(|copy| copy.owner == *id) {
                copy.pending_vacancy = !saved;
            }
            if saved {
                *group = vacant;
                self.groups.placements.invalidate();
            }
        }
    }

    pub(super) fn unverified_thread(&self, id: &str) -> bool {
        self.groups.unverified.get(id).is_some_and(|group| {
            group.identity != SavedIdentity::Vacant
                || self.threads_dir().is_none_or(|threads| !group.vacant(&threads, id))
        })
    }

    pub(in crate::cgroup) fn unverified_work(&self, id: &str) -> bool {
        self.groups
            .unverified
            .get(id)
            .is_some_and(|group| group.identity != SavedIdentity::Vacant)
    }

    pub(in crate::cgroup) fn saved_action_may_remain(&self, id: &str) -> bool {
        self.groups
            .unverified
            .get(id)
            .is_some_and(|group| group.identity != SavedIdentity::Vacant || group.copy.is_some())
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
            self.groups.reserved_copies.retain(|copy| {
                let kind = if copy.standalone {
                    CopyRelease::Standalone
                } else {
                    CopyRelease::Thread
                };
                if !copy.vacant(&threads) || !release(&copy.owner, &copy.copy, kind) {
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
        self.groups.reserved_copies.iter().any(|reservation| {
            reservation.project == project
                && reservation.copy == copy
                && self.threads_dir().is_none_or(|threads| !reservation.vacant(&threads))
        })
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
            let released =
                (!group.standalone && group.reservation(id).is_some_and(|r| r.vacant(threads))).then(|| SavedGroup {
                    copy: None,
                    ..group.clone()
                });
            let group = released.as_ref().unwrap_or(group);
            let (parent, dir) = match group.locate(&threads.path, id) {
                Ok(placement) => placement,
                Err(Unresolved::Unreadable) => {
                    self.remember_unverified_group(id, group);
                    continue;
                }
                Err(reason) => {
                    let displaced = matches!(reason, Unresolved::Displaced);
                    let observed = SavedGroup {
                        identity: if displaced && group.identity != SavedIdentity::Vacant {
                            SavedIdentity::Unverified
                        } else {
                            SavedIdentity::Vacant
                        },
                        ..group.clone()
                    };
                    if displaced || !group.standalone {
                        self.remember_unverified_group(id, &observed);
                    }
                    if group.standalone && (!displaced || group.copy.is_none()) {
                        updates.push((id.clone(), None));
                    } else if group.identity != observed.identity || released.is_some() {
                        updates.push((id.clone(), Some(observed)));
                    }
                    continue;
                }
            };
            if released.is_some() {
                updates.push((id.clone(), Some(group.clone())));
            }
            let empty = confirmed_empty(&dir.path);
            if group.standalone && empty {
                updates.push((id.clone(), None));
                continue;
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
