use super::super::Service;
use super::super::wire::{RequestOutcome, error_outcome};
use crowbar_protocol::lever::{ErrorCode, ProjectDelegation};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

pub(in super::super) enum ProjectCheck {
    Review {
        thread: String,
        instance: Option<String>,
        cwd: String,
        rules: Vec<ProjectDelegation>,
    },
    Save {
        revision: u64,
        expected: Vec<ProjectDelegation>,
        projects: Vec<ProjectDelegation>,
    },
}

impl ProjectCheck {
    fn folders(&self) -> Vec<PathBuf> {
        match self {
            Self::Review { cwd, rules, .. } => std::iter::once(PathBuf::from(cwd))
                .chain(rules.iter().map(|r| PathBuf::from(&r.folder)))
                .collect(),
            Self::Save { expected, projects, .. } => projects
                .iter()
                .filter(|new| !expected.iter().any(|old| old.folder == new.folder))
                .map(|r| PathBuf::from(&r.folder))
                .collect(),
        }
    }
}

fn resolve(folders: Vec<PathBuf>) -> Option<Vec<PathBuf>> {
    folders
        .into_iter()
        .map(|path| {
            if !path.is_absolute() {
                return None;
            }
            path.canonicalize().ok().filter(|p| p.is_dir())
        })
        .collect()
}

pub(super) struct PendingProject {
    request: Option<(u64, ProjectCheck)>,
    deadline: Instant,
    wake: UnixStream,
    result: Receiver<Option<Vec<PathBuf>>>,
}

impl PendingProject {
    pub(super) fn forget(&mut self, peer: u64) {
        if self.request.as_ref().is_some_and(|(id, _)| *id == peer) {
            self.request = None;
        }
    }
}

impl Service {
    pub(in super::super) fn check_project_folders(&mut self, peer: u64, check: ProjectCheck) -> RequestOutcome {
        let pending = &mut self.instances.projects;
        if pending.len() >= 8
            || pending
                .iter()
                .any(|p| p.request.as_ref().is_some_and(|(id, _)| *id == peer))
        {
            return error_outcome(
                ErrorCode::Refused,
                "Project folders are being checked. Try again shortly.",
            );
        }
        let failed = || error_outcome(ErrorCode::ProjectError, "Lever could not check the project folders.");
        let Ok((wake, signal)) = UnixStream::pair() else {
            return failed();
        };
        let (tx, result) = mpsc::channel();
        let folders = check.folders();
        if std::thread::Builder::new()
            .spawn(move || {
                let _ = tx.send(resolve(folders));
                drop(signal);
            })
            .is_err()
        {
            return failed();
        }
        pending.push(PendingProject {
            request: Some((peer, check)),
            deadline: Instant::now() + Duration::from_secs(5),
            wake,
            result,
        });
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    pub(in super::super) fn project_check_fds(&self) -> impl Iterator<Item = RawFd> {
        self.instances.projects.iter().map(|p| p.wake.as_raw_fd())
    }

    pub(in super::super) fn next_project_check(&self) -> Option<Duration> {
        self.instances
            .projects
            .iter()
            .filter(|p| p.request.is_some())
            .map(|p| p.deadline.saturating_duration_since(Instant::now()))
            .min()
    }

    pub(in super::super) fn checked_projects(&mut self) -> Vec<(u64, ProjectCheck, Option<Vec<PathBuf>>)> {
        let mut ready = Vec::new();
        let now = Instant::now();
        self.instances.projects.retain_mut(|job| {
            let result = job.result.try_recv();
            let pending = matches!(result, Err(TryRecvError::Empty));
            if (!pending || now >= job.deadline)
                && let Some((peer, check)) = job.request.take()
            {
                let paths = if now < job.deadline {
                    result.ok().flatten()
                } else {
                    None
                };
                ready.push((peer, check, paths));
            }
            pending
        });
        ready
    }
}
