use super::budgets::{EndingGroup, Origin};
use super::{CgroupManager, ProcessOwners};
use crate::sys;
use crowbar_protocol::lever::{ActivityProcess, ActivityThread, ProcessRole, ProjectBudgets, ProjectResources};
use std::collections::{BTreeMap, HashMap, HashSet};

pub(crate) struct Inspection {
    pub(crate) groups: CgroupManager,
    pub(crate) owners: HashMap<String, ProcessOwners>,
}

struct Sample {
    started: u64,
    parent: u32,
    process: ActivityProcess,
}

impl Inspection {
    pub(crate) fn placements(&self) -> &super::PlacementWatch {
        &self.groups.groups.placements
    }

    pub(crate) fn measure(&self, threads: &mut [ActivityThread]) {
        if !self.placements().current() {
            return;
        }
        self.groups.forget_exited_processes();
        let mut seen = HashSet::new();
        let empty = ProcessOwners::default();
        for thread in threads {
            let id = &thread.thread;
            let owners = self.owners.get(id).unwrap_or(&empty);
            let mut members = HashMap::new();
            let mut earlier = HashMap::new();
            let mut pids = self.groups.thread_children(id, None, &[], |pid, group, birth| {
                if let Some(ending) = self.groups.ending_groups.get(&(group, birth))
                    && ending.thread == *id
                    && let Some(started) = sys::start_time(pid)
                {
                    earlier.insert(pid, (started, ending));
                }
            });
            for (&(pid, started), group) in &self.groups.ending_groups {
                if group.thread == *id && sys::start_time(pid) == Some(started) {
                    earlier.insert(pid, (started, group));
                    pids.push(pid);
                }
            }
            for (&(pid, started), child) in &self.groups.ending_children {
                if !child.signalled && child.belongs_to(id) && sys::start_time(pid) == Some(started) {
                    pids.push(pid);
                }
            }
            for pid in pids {
                if !seen.contains(&pid)
                    && let Some(sample) = self.sample(pid, id, owners, earlier.remove(&pid))
                {
                    members.insert(pid, sample);
                    seen.insert(pid);
                }
            }
            if !members.is_empty()
                && let Some(action) = self.groups.leaf_dir(id).map(|dir| dir.join("project-action"))
                && action.symlink_metadata().is_ok_and(|metadata| metadata.is_dir())
            {
                let mut pids = Vec::new();
                super::collect_cgroup_pids(&action, &mut pids);
                for pid in pids {
                    if let Some(sample) = members.get_mut(&pid)
                        && matches!(sample.process.role, ProcessRole::Other | ProcessRole::Command)
                        && sys::start_time(pid) == Some(sample.started)
                    {
                        sample.process.role = ProcessRole::ProjectAction;
                        sample.process.turn = None;
                        sample.process.helper = None;
                    }
                }
            }
            let mut servers = HashSet::new();
            for (&pid, sample) in &members {
                let mut child = sample;
                for _ in 0..members.len() {
                    if child.process.role == ProcessRole::McpServer {
                        servers.insert(pid);
                        break;
                    }
                    if matches!(child.process.role, ProcessRole::Command | ProcessRole::ProjectAction) {
                        break;
                    }
                    let Some(parent) = members.get(&child.parent) else {
                        break;
                    };
                    if parent.started > child.started {
                        break;
                    }
                    child = parent;
                }
            }
            let background = if self.groups.retired(id) {
                self.groups.background(id, owners.harness, &[])
            } else {
                Default::default()
            };
            let survivors = &background.workers;
            thread.retired = background.protects_copy();
            thread.working |= thread.retired && background.count().is_none();
            thread.session_processes = members.iter().any(|(&pid, sample)| {
                !survivors.contains(&(pid, sample.started))
                    && (servers.contains(&pid)
                        || sample.process.role == ProcessRole::Command
                        || (sample.process.role == ProcessRole::Other
                            && owners.first_prompt.is_some_and(|began| sample.started >= began)))
            });
            thread.processes = members
                .into_values()
                .map(|mut sample| {
                    if servers.contains(&sample.process.pid) {
                        sample.process.role = ProcessRole::McpServer;
                        sample.process.turn = None;
                        sample.process.helper = None;
                    }
                    sample.process
                })
                .collect();
            thread.processes.sort_by_key(|process| process.pid);
        }
    }

    pub(crate) fn projects(
        &self,
        threads: &[ActivityThread],
        budgets: Option<&ProjectBudgets>,
        setups: Vec<crowbar_protocol::lever::ActivitySetup>,
    ) -> Vec<ProjectResources> {
        let report = |project: &str| self.groups.resources(project, budgets.map(|b| b.for_project(project)));
        let mut projects = BTreeMap::new();
        let mut listed = HashSet::new();
        let mut seen = HashSet::new();
        for thread in threads {
            listed.insert(thread.thread.as_str());
            if let Some(id) = &thread.project {
                let entry = projects.entry(id.clone()).or_insert_with(|| report(id));
                entry.name.clone_from(&thread.project_name);
            }
            for process in &thread.processes {
                seen.insert(process.pid);
                if let Some(project) = &process.project {
                    projects.entry(project.clone()).or_insert_with(|| report(project));
                }
            }
        }
        for (owner, project) in self.groups.fallback_projects() {
            if listed.contains(owner) {
                projects.entry(project.to_string()).or_insert_with(|| report(&project));
            }
        }
        let owners = ProcessOwners::default();
        for mut setup in setups {
            if self.groups.placed_project(&setup.thread) != Some(setup.project.as_str()) {
                continue;
            }
            for pid in self.groups.thread_child_pids(&setup.thread, None, &[]) {
                if !seen.contains(&pid)
                    && let Some(mut sample) = self.sample(pid, &setup.thread, &owners, None)
                {
                    sample.process.role = ProcessRole::ProjectAction;
                    setup.processes.push(sample.process);
                    seen.insert(pid);
                }
            }
            projects
                .entry(setup.project.clone())
                .or_insert_with(|| report(&setup.project))
                .setups
                .push(setup);
        }
        for (run, project, dir) in self.groups.action_groups() {
            let mut members = Vec::new();
            super::collect_cgroup_pids(&dir, &mut members);
            for pid in members {
                if !seen.contains(&pid)
                    && let Some(mut sample) = self.sample(pid, run, &owners, None)
                {
                    sample.process.role = ProcessRole::ProjectAction;
                    sample.process.project = Some(project.into());
                    projects
                        .entry(project.to_owned())
                        .or_insert_with(|| report(project))
                        .actions
                        .push(sample.process);
                    seen.insert(pid);
                }
            }
        }
        projects.into_values().collect()
    }

    fn belongs(&self, mut pid: u32, mut started: u64, thread: &str) -> bool {
        match self.groups.identified_thread(pid) {
            Ok(Some(owner)) => return owner == thread,
            Err(_) => return false,
            Ok(None) => {}
        }
        if !self.groups.fallback_groups.contains_key(thread) {
            return false;
        }
        let mut seen = HashSet::new();
        while seen.insert(pid) {
            let Some((parent, _, session)) = sys::parent_group_session(pid) else {
                return false;
            };
            let ancestor = if parent == std::process::id() && session != pid {
                sys::live_session(session).filter(|&(leader, _)| leader == session)
            } else {
                sys::start_time(parent).map(|birth| (parent, birth))
            };
            let Some((parent, birth)) = ancestor else {
                return false;
            };
            if parent <= 1 || birth > started {
                return false;
            }
            match self.groups.identified_thread(parent) {
                Ok(Some(owner)) => return owner == thread,
                Err(_) => return false,
                Ok(None) => {}
            }
            pid = parent;
            started = birth;
        }
        false
    }

    fn sample(
        &self,
        pid: u32,
        thread: &str,
        owners: &ProcessOwners,
        earlier: Option<(u64, &EndingGroup)>,
    ) -> Option<Sample> {
        let fd = sys::PidFd::open(pid).ok()?;
        let started = sys::start_time(pid)?;
        if !self.belongs(pid, started, thread) {
            return None;
        }
        let name = sys::process_command(pid)
            .filter(|name| !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b)));
        let args = sys::command_arguments(pid);
        let owner = owners.commands.get(&(pid, started));
        let role = if owners.harness == Some((pid, started)) || self.groups.ending_group(thread, pid, started) {
            ProcessRole::Harness
        } else if args.shared_server {
            ProcessRole::McpServer
        } else if sys::is_harness_helper(name.as_deref(), &args, owners.terminal) {
            ProcessRole::Bridge
        } else if owner.is_some() {
            ProcessRole::Command
        } else {
            ProcessRole::Other
        };
        let (parent, _, _) = sys::parent_group_session(pid)?;
        let (cpu_ms, resident_bytes) = sys::process_resources(pid).unwrap_or_default();
        if fd.has_exited() || !self.belongs(pid, started, thread) {
            return None;
        }
        let ending = earlier.and_then(|(birth, group)| (birth == started).then_some(group));
        let (project, project_unknown) = match self.groups.process_project(thread, (pid, started), ending) {
            Origin::Known(project) => (project, false),
            Origin::Unknown => (None, true),
        };
        Some(Sample {
            started,
            parent,
            process: ActivityProcess {
                pid,
                project,
                project_unknown,
                name,
                role,
                turn: owner.map(|(turn, _)| *turn),
                helper: owner.and_then(|(_, helper)| helper.clone()),
                cpu_ms,
                resident_bytes,
            },
        })
    }
}
