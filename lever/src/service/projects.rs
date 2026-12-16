use super::Service;
use super::instances::ProjectCheck;
use super::wire::{Broadcast, PROJECTS_SUBSCRIPTION, RequestOutcome, error_outcome, store_failed};
use crate::log::Log;
use crate::project::{CheckedFolders, FolderJob, ProjectError};
use crowbar_protocol::lever::{DirectoryIdentity, ErrorCode, Event, Reply};

fn answer(reply: Reply) -> RequestOutcome {
    RequestOutcome {
        reply: Some(reply.into()),
        subscribe: None,
        broadcasts: Vec::new(),
    }
}

impl Service {
    pub(super) fn handle_projects(&self, watch: bool) -> RequestOutcome {
        match self.recorded().projects() {
            Ok(projects) => RequestOutcome {
                subscribe: watch.then(|| PROJECTS_SUBSCRIPTION.to_string()),
                ..answer(Reply::Projects {
                    home: Some(super::wire::default_cwd()),
                    projects,
                })
            },
            Err(error) => error_outcome(error.code(), error.message()),
        }
    }

    pub(super) fn handle_open_project(
        &mut self,
        peer: u64,
        path: String,
        create: bool,
        expected_identity: Option<DirectoryIdentity>,
        project: Option<String>,
    ) -> RequestOutcome {
        if create && expected_identity.is_some() {
            return error_outcome(
                ErrorCode::ProjectError,
                "Open the cloned folder without creating a new one.",
            );
        }
        let reserved = match self.recorded().reserved_project_folders() {
            Ok(paths) => paths,
            Err(error) => return error_outcome(ErrorCode::ProjectError, error.message()),
        };
        let job = if create {
            FolderJob::Create { path, reserved }
        } else {
            FolderJob::Open {
                path,
                expected_identity,
                project,
                reserved,
            }
        };
        self.check_folders(peer, job)
    }

    pub(super) fn handle_project_choice(
        &mut self,
        peer: u64,
        thread: String,
        project: Option<String>,
    ) -> RequestOutcome {
        match self.recorded().meta(&thread) {
            Ok(Some(meta)) => self.check_folders(
                peer,
                FolderJob::Choose {
                    thread,
                    cwd: meta.cwd,
                    project,
                },
            ),
            Ok(None) => error_outcome(ErrorCode::ProjectError, "This thread no longer exists."),
            Err(error) => error_outcome(ErrorCode::ProjectError, &error),
        }
    }

    pub(super) fn check_folders(&mut self, peer: u64, job: FolderJob) -> RequestOutcome {
        self.check_project_folders(peer, ProjectCheck::Folders(job))
    }

    pub(super) fn match_known_projects(&mut self, log: &mut Log) {
        let Some(deferred) = self.take_project_matches() else {
            return;
        };
        match self.recorded().pending_project_folders(&deferred) {
            Ok(paths) if !paths.is_empty() => {
                self.start_project_check(None, ProjectCheck::Folders(FolderJob::Match(paths.into())));
            }
            Ok(_) => {}
            Err(error) => store_failed(log, error.message()),
        }
    }

    pub(super) fn checked_folders(
        &mut self,
        result: Option<Result<CheckedFolders, ProjectError>>,
        log: &mut Log,
    ) -> RequestOutcome {
        let Some(result) = result else {
            return error_outcome(
                ErrorCode::ProjectError,
                "Lever could not check the folder in time. Try again.",
            );
        };
        match result.and_then(|checked| self.apply_folders(checked)) {
            Ok(outcome) => outcome,
            Err(error) => {
                if let ProjectError::Storage(message) = &error {
                    store_failed(log, message);
                }
                error_outcome(ErrorCode::ProjectError, error.message())
            }
        }
    }

    fn apply_folders(&mut self, checked: CheckedFolders) -> Result<RequestOutcome, ProjectError> {
        let project = match checked {
            CheckedFolders::Listing(listing) => return Ok(answer(Reply::Dirs(listing))),
            CheckedFolders::Opened(folder, project) => {
                let id = self.record().open_project(&folder, project.as_deref())?;
                self.schedule_project_matches();
                Some(id)
            }
            CheckedFolders::Choice {
                thread,
                cwd,
                folders,
                project,
            } => {
                self.record()
                    .choose_project(&thread, &cwd, &folders, project.as_deref())?;
                project
            }
            CheckedFolders::Matches(paths) => {
                let changed = self.record().match_projects(paths)?;
                self.schedule_project_matches();
                if !changed {
                    return Ok(answer(Reply::Ok));
                }
                None
            }
        };
        let projects = self.recorded().projects()?;
        Ok(RequestOutcome {
            broadcasts: vec![Broadcast {
                thread_id: PROJECTS_SUBSCRIPTION.to_string(),
                message: Event::Projects { projects }.into(),
            }],
            ..answer(Reply::ProjectSaved { project })
        })
    }
}
