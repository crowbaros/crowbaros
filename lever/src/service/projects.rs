mod moves;
mod notes;

use super::Service;
use super::instances::{CancelledCopy, CopyOrder, ProjectCheck};
use super::record::ProjectCatalog;
use super::wire::{
    Broadcast, PROJECTS_SUBSCRIPTION, RequestOutcome, ThreadChange, error_outcome, error_outcome_for_request,
    store_failed, thread_updated,
};
use crate::log::Log;
use crate::project::copies::{self, CopyPlan};
use crate::project::recovery::Recovery;
use crate::project::{CheckedFolders, FolderJob, FolderVisit, ProjectError};
use crowbar_protocol::lever::{
    CancelProjectCopy, CheckWorkFolder, ChooseForkCopy, CopyFolder, CreateProjectCopy, DirectoryIdentity, ErrorCode,
    Event, ForkThread, ProjectCopies, Reply, SetProjectStart,
};

fn answer(reply: Reply) -> RequestOutcome {
    RequestOutcome {
        reply: Some(reply.into()),
        subscribe: None,
        broadcasts: Vec::new(),
    }
}

impl Service {
    pub(super) fn handle_fork(&mut self, request: ForkThread) -> RequestOutcome {
        if !copies::valid_id(&request.key) || !copies::valid_id(&request.thread) {
            return error_outcome(ErrorCode::InvalidRequest, "Check the source thread and fork key.");
        }
        match self.record().fork_thread(&request) {
            Ok((thread, origin)) => RequestOutcome {
                broadcasts: vec![thread_updated(&thread, ThreadChange::default())],
                ..answer(Reply::Forked {
                    key: request.key,
                    thread,
                    origin,
                })
            },
            Err(error) => error_outcome_for_request(error.code(), error.message(), &request.key),
        }
    }

    pub(super) fn choose_fork_copy(&mut self, peer: u64, choice: ChooseForkCopy) -> RequestOutcome {
        if ![&choice.thread, &choice.project, &choice.copy]
            .into_iter()
            .all(|id| copies::valid_id(id))
        {
            return error_outcome(ErrorCode::InvalidRequest, "Check the fork, project and copy IDs.");
        }
        let record = self.recorded();
        let plan = match record.fork_choice(&choice) {
            Ok(plan) => plan,
            Err(error) => return error_outcome(ErrorCode::ProjectError, error.message()),
        };
        if self.copy_pending(&choice.project, &plan.copy.key) || self.checking_thread_send(&choice.thread) {
            return error_outcome(ErrorCode::ProjectError, "Wait for the copy or message to finish.");
        }
        match record.reserved_project_folders() {
            Ok(reserved) => self.check_folders(peer, FolderJob::ForkCopy(plan, reserved)),
            Err(error) => error_outcome(error.code(), error.message()),
        }
    }

    pub(super) fn create_project_copy(
        &mut self,
        peer: u64,
        request: CreateProjectCopy,
        launch: Option<crate::store::CopyLaunch>,
    ) -> RequestOutcome {
        if let Err(error) = copies::validate(&request) {
            return error_outcome(error.code(), error.message());
        }
        let busy = || {
            error_outcome(
                ErrorCode::Working,
                "This copy is still being made or cancelled. Try again shortly.",
            )
        };
        if self.copy_pending(&request.project, &request.key) {
            return busy();
        }
        match self.recorded().copy_plan(&request) {
            Ok(CopyPlan::New { source, state }) => self.start_copy(
                Some(peer),
                CopyOrder {
                    request,
                    source: source.into(),
                    state,
                    launch,
                    update: None,
                    until: None,
                },
            ),
            Ok(CopyPlan::Existing(_)) if launch.is_some() => busy(),
            Ok(CopyPlan::Existing(copy)) => {
                let saved = self.saved_copy_reader(&copy, None);
                self.check_folders(peer, FolderJob::ReopenCopy(copy, saved))
            }
            Err(error) => error_outcome(error.code(), error.message()),
        }
    }

    pub(super) fn list_project_copies(&mut self, peer: u64, mut request: ProjectCopies) -> RequestOutcome {
        match self.recorded().launch_project(Some(&request.project), None) {
            Ok(found) => request.project = found.id,
            Err(error @ ProjectError::Ambiguous) => return error_outcome(error.code(), error.message()),
            Err(_) => {}
        }
        if !copies::valid_id(&request.project)
            || request.id.iter().chain(&request.before).any(|id| !copies::valid_id(id))
        {
            return error_outcome(ErrorCode::InvalidRequest, "Check the project and copy IDs.");
        }
        let pending = self.pending_copy_keys(&request.project);
        let record = self.recorded();
        let page = record
            .project_copies(&request, &pending, true)
            .and_then(|page| record.copy_uses(&page).map(|uses| (page, uses)));
        match page {
            Ok((page, uses)) => self.check_folders(peer, FolderJob::InspectCopies(page, uses)),
            Err(error) => error_outcome(error.code(), error.message()),
        }
    }

    pub(super) fn check_work_folder(&mut self, peer: u64, request: &CheckWorkFolder) -> RequestOutcome {
        if !copies::valid_id(&request.project) {
            return error_outcome(ErrorCode::InvalidRequest, "Check the project ID.");
        }
        let record = self.recorded();
        let visit = record
            .launch_project(Some(&request.project), request.folder.as_deref())
            .and_then(|project| {
                let copy_by_default = project.starts_in_copies();
                let folder = CopyFolder {
                    path: project.folder.path,
                    identity: project.folder.identity,
                };
                let earlier = request.request_id.as_deref();
                Ok(FolderVisit {
                    state: record.state_dir().map(ToOwned::to_owned),
                    earlier: earlier
                        .map(|id| record.earlier_launch(&project.id, id))
                        .transpose()?
                        .flatten(),
                    setup: record.action_project(&project.id)?.setup_in(&folder),
                    project: project.id,
                    folder,
                    copy_by_default,
                    at_work: record.threads_writing().map_err(ProjectError::Storage)?,
                })
            });
        match visit {
            Ok(visit) => self.check_folders(peer, FolderJob::Visit(Box::new(visit))),
            Err(error) => error_outcome(error.code(), error.message()),
        }
    }

    pub(super) fn cancel_project_copy(
        &mut self,
        request: &CancelProjectCopy,
    ) -> (RequestOutcome, Option<CancelledCopy>) {
        if !copies::valid_id(&request.project) || !copies::valid_id(&request.key) {
            return (
                error_outcome(ErrorCode::InvalidRequest, "Check the project ID and copy request key."),
                None,
            );
        }
        if let Some(cancelled) = self.cancel_copy(&request.project, &request.key) {
            (answer(Reply::Ok), Some(cancelled))
        } else {
            (
                error_outcome(
                    ErrorCode::Refused,
                    "No matching copy can be cancelled. Check the project's copies.",
                ),
                None,
            )
        }
    }

    pub(super) fn remove_project(&mut self, project: &str) -> RequestOutcome {
        match self
            .record()
            .remove_project(project)
            .and_then(|()| self.project_saved(None))
        {
            Ok(outcome) => RequestOutcome {
                broadcasts: outcome.broadcasts,
                ..answer(Reply::Ok)
            },
            Err(error) => error_outcome(error.code(), error.message()),
        }
    }

    pub(super) fn handle_projects(&mut self, peer: u64, watch: bool) -> RequestOutcome {
        match self.recorded().projects() {
            Ok(ProjectCatalog { projects, hidden }) => RequestOutcome {
                subscribe: watch.then(|| {
                    self.watch_projects(peer);
                    PROJECTS_SUBSCRIPTION.to_string()
                }),
                ..answer(Reply::Projects {
                    home: Some(super::wire::default_cwd()),
                    hidden,
                    projects,
                })
            },
            Err(error) => error_outcome(error.code(), error.message()),
        }
    }

    pub(super) fn set_project_start(
        &mut self,
        change: SetProjectStart,
        folders: Option<&[crate::project::Folder]>,
    ) -> RequestOutcome {
        if let Err(outcome) = self.check_project_start(&change, folders) {
            return outcome;
        }
        match self.record().save_project_start(&change) {
            Ok(projects) => saved(Some(change.project), projects),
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
            let copies = match self.recorded().copies_directory() {
                Ok(path) => path,
                Err(error) => return error_outcome(error.code(), error.message()),
            };
            FolderJob::Create { path, reserved, copies }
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
        if let Some(deferred) = self.take_project_scan() {
            match self.recorded().project_paths() {
                Ok(mut paths) => {
                    paths.retain(|id, _| !deferred.contains(id));
                    if !paths.is_empty() {
                        self.start_project_check(None, ProjectCheck::Folders(FolderJob::availability(paths)));
                    }
                }
                Err(error) => store_failed(log, error.message()),
            }
            self.check_held_report_folder(None, "", log);
        }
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
        job: &FolderJob,
        result: Option<Result<CheckedFolders, ProjectError>>,
        log: &mut Log,
    ) -> RequestOutcome {
        if let FolderJob::Recovery(job) = job
            && (job.settlement.files_edited()
                || job.restores() && !matches!(&result, Some(Ok(CheckedFolders::Recovery(Recovery::Preview(_))))))
        {
            self.defer_broadcast(super::wire::files_edited(Some(job.thread.clone()), None));
        }
        let Some(result) = result else {
            return error_outcome(
                ErrorCode::ProjectError,
                "Lever could not check the folder in time. Try again.",
            );
        };
        match result.and_then(|checked| self.apply_folders(checked, log)) {
            Ok(outcome) => outcome,
            Err(error) => {
                if let ProjectError::Storage(message) = &error {
                    store_failed(log, message);
                }
                error_outcome(ErrorCode::ProjectError, error.message())
            }
        }
    }

    fn apply_folders(&mut self, checked: CheckedFolders, log: &mut Log) -> Result<RequestOutcome, ProjectError> {
        let project = match checked {
            CheckedFolders::Recovered(request, recovered) => {
                return self.apply_project_recovery(*request, &recovered, log);
            }
            CheckedFolders::Move(request, checked, returning) => {
                return self.apply_project_move(*request, &checked, returning.as_deref(), log);
            }
            CheckedFolders::Copies { copies, before } => return Ok(answer(Reply::ProjectCopies { copies, before })),
            CheckedFolders::Visited(mut folder, points) => {
                folder.recovery_points = self.recorded().copy_choices(&folder.project, &points)?;
                return Ok(answer(Reply::WorkFolder(folder)));
            }
            CheckedFolders::Recovery(Recovery::Preview(preview)) => {
                return Ok(answer(Reply::RecoveryPreview(preview)));
            }
            CheckedFolders::Recovery(Recovery::Done(done)) => return Ok(answer(Reply::RecoveredFiles(*done))),
            CheckedFolders::ReopenedCopy(copy) => return Ok(answer(Reply::ProjectCopy { copy })),
            CheckedFolders::ForkCopy(checked, folders) => {
                if self.checking_thread_send(&checked.choice.thread) {
                    return Err(ProjectError::Invalid("A message is already being sent.".into()));
                }
                let cwd = self.record().choose_fork_copy(&checked, &folders)?;
                let choice = checked.choice;
                let change = ThreadChange {
                    cwd: Some(cwd.clone()),
                    ..ThreadChange::default()
                };
                return Ok(RequestOutcome {
                    broadcasts: vec![thread_updated(&choice.thread, change)],
                    ..answer(Reply::ForkFolder {
                        thread: choice.thread,
                        cwd,
                        copy: (!choice.original).then_some(choice.copy),
                    })
                });
            }
            CheckedFolders::Listing(listing) => return Ok(answer(Reply::Dirs(listing))),
            CheckedFolders::Opened { folder, project } => {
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
            CheckedFolders::Availability(changes) => {
                if changes.is_empty() || !self.record().update_missing_projects(changes)? {
                    return Ok(answer(Reply::Ok));
                }
                self.schedule_project_matches();
                None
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
        self.project_saved(project)
    }

    fn project_saved(&self, project: Option<String>) -> Result<RequestOutcome, ProjectError> {
        let projects = self.recorded().projects()?;
        Ok(saved(project, projects))
    }
}

pub(super) fn saved(project: Option<String>, ProjectCatalog { projects, hidden }: ProjectCatalog) -> RequestOutcome {
    RequestOutcome {
        broadcasts: vec![Broadcast {
            thread_id: PROJECTS_SUBSCRIPTION.to_string(),
            message: Event::Projects { projects, hidden }.into(),
        }],
        ..answer(Reply::ProjectSaved { project })
    }
}
