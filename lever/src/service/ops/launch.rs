use super::{
    Broadcast, ErrorCode, FolderRules, LaunchStart, Log, ProjectResult, RecordedTurn, RequestOutcome, SendOrigin,
    SendRequest, SendTarget, Service, TaskContext, ThreadChange, TurnDispatch, TurnFiles, WireReply, error_outcome,
    store_failed, thread_updated,
};
use crate::project::copies::CopyLimits;
use crate::project::{FolderFingerprint, ProjectError};
use crate::service::workspace::Workspace;
use crate::store::LaunchRecord;
use crowbar_protocol::lever::{ClientRequest, LaunchWorkspace, ThreadLaunch, ThreadState, thread_link};

impl Service {
    pub(super) fn launch_prompt(
        &mut self,
        origin: SendOrigin<'_>,
        target: &SendTarget,
        chose_mode: bool,
        request: &SendRequest,
    ) -> Result<Option<Box<LaunchStart>>, RequestOutcome> {
        if self.project_action_before_start(&target.thread_id) {
            return Err(error_outcome(
                ErrorCode::Working,
                "Wait for the project action to finish or stop it before sending the first message.",
            ));
        }
        let catalog_folder = request.catalog_folder;
        let (saved, revision, first, configured_access, project_baseline) = match origin {
            SendOrigin::Launch { record, revision } => (
                FolderFingerprint::checked(record.folders),
                revision,
                true,
                record.configured_access,
                record.project_baseline.map(str::to_owned),
            ),
            _ if target.new_thread => {
                if request.first_copy().is_none() {
                    return Ok(None);
                }
                let allowed = request
                    .copy_limits
                    .as_ref()
                    .ok_or_else(CopyLimits::unchecked)
                    .and_then(|limits| limits.permits(self.project_revision(), &target.instance_id))
                    .map_err(|error| error_outcome(error.code(), error.message()))?;
                if !allowed {
                    return Err(error_outcome(
                        ErrorCode::Refused,
                        &format!(
                            "{} is not allowed in this project’s folder. Choose another harness.",
                            target.harness_name
                        ),
                    ));
                }
                return Ok(Some(Box::new(LaunchStart {
                    independent: false,
                    project_baseline: None,
                    instance: target.instance_id.clone(),
                    cwd: target.cwd.clone(),
                    session: None,
                    fingerprint: catalog_folder,
                    revision: self.project_revision(),
                })));
            }
            _ => {
                let Some(folder) = self
                    .recorded()
                    .pending_launch_folder(&target.thread_id, &target.cwd, &target.instance_id, &target.mode)
                    .map_err(|_| error_outcome(ErrorCode::StorageError, "Cannot verify the original launch folder."))?
                else {
                    return Ok(None);
                };
                (
                    folder.saved,
                    self.folder_rules(target.cwd.clone()).revision,
                    folder.first,
                    folder.configured_access && !chose_mode,
                    None,
                )
            }
        };
        if first {
            self.confirm_group_vacancies();
            if self.cgroups.project_action_running(&target.thread_id) {
                return Err(error_outcome(
                    ErrorCode::Working,
                    "Lever could not confirm that the project action has stopped. Check for running commands before sending the first message.",
                ));
            }
        }
        if catalog_folder.is_some_and(|checked| saved != checked) {
            return Err(error_outcome(
                ErrorCode::ProjectError,
                "The launch folder changed. Restore the original folder before sending the message.",
            ));
        }
        let session = if first {
            let model = target
                .desired_model
                .clone()
                .ok_or_else(|| error_outcome(ErrorCode::InvalidModel, "Choose a Model before starting this thread."))?;
            Some(crate::harness::LaunchSession {
                mode: target.mode.clone(),
                model,
                effort: target.desired_effort.clone(),
                configured_access,
            })
        } else {
            None
        };
        Ok(Some(Box::new(LaunchStart {
            independent: matches!(origin, SendOrigin::Launch { .. }),
            project_baseline,
            instance: target.instance_id.clone(),
            cwd: target.cwd.clone(),
            session,
            fingerprint: Some(saved),
            revision,
        })))
    }

    pub(super) fn place_first_message(&self, request: &mut ClientRequest) -> Result<(), RequestOutcome> {
        let ClientRequest::Send {
            thread: None,
            project: Some(project),
            cwd: Some(cwd),
            workspace,
            ..
        } = request
        else {
            return Ok(());
        };
        let record = self.recorded();
        if let Some(LaunchWorkspace::ExistingCopy { id: Some(id), .. }) = &*workspace
            && record
                .managed_copy(project, id)
                .is_ok_and(|copy| copy.working.path == *cwd)
        {
            return Ok(());
        }
        let folder = if workspace.is_some() {
            cwd.clone()
        } else {
            match record.launch_project(Some(project), None) {
                Ok(found) => found.folder.path,
                Err(_) => return Ok(()),
            }
        };
        match self.resolve_workspace(project, &folder, workspace.as_ref())? {
            Workspace::Root(_) if workspace.is_none() => {}
            Workspace::Root(folder) => *cwd = folder,
            Workspace::Create(_) => {
                return Err(error_outcome(
                    ErrorCode::ProjectError,
                    "This project starts in separate copies. Choose a copy or the project folder before sending.",
                ));
            }
            Workspace::Managed(copy) => {
                if copy.source.path != *cwd {
                    return Err(error_outcome(
                        ErrorCode::ProjectError,
                        "This copy came from another project folder. Check the source.",
                    ));
                }
                cwd.clone_from(&copy.working.path);
                *workspace = Some(LaunchWorkspace::ExistingCopy {
                    id: Some(copy.id.clone()),
                    path: None,
                });
            }
        }
        Ok(())
    }

    pub(super) fn copy_receipt(
        &self,
        request: &SendRequest,
        target: &SendTarget,
        title: Option<&str>,
    ) -> Result<Option<ThreadLaunch>, ProjectError> {
        let (Some((project, id)), Some(title)) = (request.first_copy(), title) else {
            return Ok(None);
        };
        let copy = self.recorded().managed_copy(project, id)?;
        Ok(Some(ThreadLaunch {
            thread_id: target.thread_id.clone(),
            title: title.to_owned(),
            link: thread_link(&target.thread_id, title).unwrap_or_default(),
            project_id: Some(project.to_owned()),
            cwd: target.cwd.clone(),
            copy: Some(Box::new(copy.as_ref().into())),
            copy_start: Some(copy.start.clone()),
            copy_exclusions: copy.exclusions.iter().map(|e| (e.reason, e.count)).collect(),
            instance: target.instance_id.clone(),
            harness_name: target.harness_name.clone(),
            model: target.desired_model.clone().unwrap_or_default(),
            effort: target.desired_effort.clone(),
            switches: target.switches.clone(),
            mode: target.mode.clone(),
            state: ThreadState::Working,
            turn: Some(1),
        }))
    }

    pub(in super::super) fn start_independent_thread(
        &mut self,
        record: LaunchRecord<'_>,
        revision: u64,
        log: &mut Log,
    ) -> RequestOutcome {
        let receipt = record.receipt;
        let thread = &receipt.thread_id;
        let request;
        let prepared = if let Some(text) = &record.request.message {
            let catalog_folder = receipt
                .project_id
                .as_ref()
                .map(|_| FolderFingerprint::checked(record.folders));
            request = match SendRequest::for_launch(receipt, text, record.request.has_quotes, catalog_folder) {
                Ok(request) => request,
                Err(error) => return error,
            };
            let origin = SendOrigin::Launch {
                record: &record,
                revision,
            };
            let turn = match self.prepare_turn(origin, &request, None, Some(thread.clone()), log) {
                Ok(turn) => turn,
                Err(error) => return error,
            };
            let target = &turn.target;
            if !target.new_thread
                || target.thread_id != *thread
                || target.instance_id != receipt.instance
                || target.cwd != receipt.cwd
                || target.mode != receipt.mode
                || target.desired_model.as_ref() != Some(&receipt.model)
                || target.desired_effort != receipt.effort
            {
                return error_outcome(
                    ErrorCode::Refused,
                    "The starting choices changed. Check the launch and try again.",
                );
            }
            Some(turn)
        } else {
            None
        };
        if let Err(error) = self.record().begin_launch(record) {
            store_failed(log, &error);
            return error_outcome(
                ErrorCode::StorageError,
                "Could not save the new thread. No work started.",
            );
        }
        self.start_recorded_launch(record, prepared, log)
    }

    fn start_recorded_launch(
        &mut self,
        record: LaunchRecord<'_>,
        prepared: Option<super::PreparedTurn<'_>>,
        log: &mut Log,
    ) -> RequestOutcome {
        let receipt = record.receipt;
        let thread = &receipt.thread_id;
        let mut broadcasts = vec![thread_updated(
            thread,
            ThreadChange {
                title: Some(receipt.title.clone()),
                cwd: Some(receipt.cwd.clone()),
                instance: Some(receipt.instance.clone()),
                harness_name: Some(receipt.harness_name.clone()),
                mode: Some(receipt.mode.clone()),
                model: Some(receipt.model.clone()),
                effort: Some(receipt.effort.clone()),
                switches: Some(record.switches.clone()),
                ..Default::default()
            },
        )];
        let mut receipt = receipt.clone();
        if let Some(prepared) = prepared {
            let recorded = RecordedTurn {
                prepared,
                turn: 1,
                files: TurnFiles {
                    images: Vec::new(),
                    documents: Vec::new(),
                },
            };
            broadcasts.extend(self.launch_recorded_turn(recorded, log).broadcasts);
            if LaunchRecord::reports_turn_state(record.source.map(|(id, _)| id), receipt.project_id.as_deref())
                && let Ok(Some((1, state, _))) = self.recorded().latest_turn(thread)
            {
                receipt.state = (&state).into();
            }
        }
        RequestOutcome {
            reply: Some(WireReply::ThreadLaunched(receipt).into()),
            subscribe: None,
            broadcasts,
        }
    }

    pub(in super::super) fn checked_launch_prompt(
        &mut self,
        thread: &str,
        turn: u64,
        session: String,
        folders: &FolderRules,
        result: &ProjectResult,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let Some(active) = self.turns.working_turn(thread).filter(|active| {
            active.turn == turn
                && matches!(active.dispatch, TurnDispatch::CheckingFolder)
                && active.stop_asked.is_none()
        }) else {
            return Vec::new();
        };
        let Some(chosen) = &active.launch else {
            return Vec::new();
        };
        let instance = &chosen.instance;
        let record = self.recorded();
        let expected = chosen.session.as_ref();
        let checked = result.launch_folders().map(FolderFingerprint::checked);
        let correct_folder = record
            .pending_launch_folder(thread, &chosen.cwd, instance, &active.mode)
            .is_ok_and(|launch| {
                launch
                    .zip(result.launch_folders())
                    .is_some_and(|(launch, folders)| launch.saved == FolderFingerprint::checked(folders))
            })
            && result.folder().is_some_and(|folder| folder.cwd == chosen.cwd)
            && chosen.fingerprint.is_none_or(|chosen| Some(chosen) == checked)
            && record
                .copy_for_thread(thread)
                .is_ok_and(|current| current == result.checked_copy)
            && (result.checked_copy.is_none()
                || result
                    .launch_folders()
                    .is_some_and(|folders| record.catalog_folder_matches(thread, folders)));
        let settings_current = chosen.revision == folders.revision
            && self.session_catalog_folder(thread) == chosen.fingerprint
            && chosen.revision == self.project_revision()
            && result.launch_settings_current
            && folders.rules == self.project_delegation()
            && result.matches().is_some_and(|applies| {
                applies.len() == folders.rules.len()
                    && folders
                        .launch_instances(applies)
                        .is_none_or(|ids| ids.contains(instance))
            });
        if !correct_folder || !settings_current {
            if self.returning_to_goal(thread, active) {
                let hold = if correct_folder { "goal-access" } else { "goal-folder" };
                let reason = self.record().hold_goal_dispatch(thread, turn, hold);
                return self.fail_turn(thread, turn, reason, log);
            }
            return self.fail_turn(
                thread,
                turn,
                "The folder or its settings changed before sending. Check the destination.",
                log,
            );
        }
        if let Some(context) = active.task_context {
            if let Some(folder) = checked {
                self.confirm_session_folder(thread, folder);
            }
            if matches!(
                context,
                TaskContext::FollowUp(_) | TaskContext::Report(Some(_)) | TaskContext::Handoff(Some(_))
            ) || context == TaskContext::Report(None) && self.recheck_after_pause(thread)
            {
                return self.checked_task_prompt(thread, turn, folders, result, log);
            }
            return self.checked_parent_prompt(thread, turn, session, result.folder(), log);
        }
        let pending = active.move_commit.as_ref().filter(|pending| !pending.committed);
        let current = !active.unsaved
            && expected.is_none_or(|start| active.mode == start.mode)
            && active.cwd == chosen.cwd
            && !record.being_deleted(thread)
            && !record.stop_pending(Some(thread))
            && matches!(record.archived(thread), Ok(false))
            && record.meta(thread).ok().flatten().is_some_and(|meta| {
                meta.cwd == chosen.cwd
                    && meta.working_turn == Some(turn)
                    && meta.harness_instance == *instance
                    && meta.mode == active.mode
                    && match pending {
                        Some(pending) => {
                            pending.matches_session(&meta, instance, &session, self.configured_access(instance))
                        }
                        None => {
                            !meta.has_pending_move()
                                && meta.session_instance.as_ref() == Some(instance)
                                && meta.harness_session_id.as_ref() == Some(&session)
                        }
                    }
            })
            && self.ordinary_slot(thread) == Some(instance.as_str())
            && !self.session_disputed(instance, &session)
            && !self.session_owned_or_loading_elsewhere(instance, thread, &session)
            && self.task_session_available(instance, thread, &session)
            && self.thread_harness(thread).is_some_and(|h| {
                h.session_for_thread(thread) == Some(session.as_str())
                    && h.thread_for_session(&session) == Some(thread)
                    && !h.is_subagent_session(&session)
                    && (pending.is_none() || h.session_current_mode(&session) == Some(active.mode.as_str()))
                    && expected.is_none_or(|start| {
                        h.session_current_mode(&session) == Some(start.mode.as_str())
                            && h.session_current_model(&session) == Some(start.model.as_str())
                            && start.effort.as_ref().is_none_or(|effort| {
                                h.session_effort(&session)
                                    .is_some_and(|s| s.current == *effort && s.offers(effort))
                            })
                    })
            });
        if !current {
            if self.returning_to_goal(thread, active) {
                let reason = self.record().hold_goal_dispatch(thread, turn, "goal-access");
                return self.fail_turn(thread, turn, reason, log);
            }
            let message = if expected.is_some() {
                "The live session did not confirm the chosen harness, Model, effort and mode. The first message was withheld."
            } else {
                "The session no longer matches the thread in this copy. Check the destination."
            };
            return self.fail_turn(thread, turn, message, log);
        }
        if let Some(folder) = checked {
            self.confirm_session_folder(thread, folder);
        }
        let mut events = match self.commit_ready_move(thread, &session, log) {
            Ok(events) => events,
            Err(events) => return events,
        };
        events.extend(self.dispatch_checked_prompt(thread, session, None, log));
        events
    }
}
