use super::super::HarnessKey;
use super::super::wire::{Broadcast, RequestOutcome, ThreadChange, error_outcome, thread_updated};
use super::{Service, answer};
use crate::log::Log;
use crate::project::{CheckedMove, FolderJob, ProjectError, RecoveredFolder};
use crate::store::ThreadMeta;
use crowbar_protocol::lever::{ErrorCode, MoveToProject, RecoverProjectFolder, Reply};
use std::path::Path;

impl Service {
    pub(in super::super) fn project_session(&self, thread: &str, meta: &ThreadMeta) -> Option<String> {
        meta.harness_session_id.clone().filter(|s| !s.is_empty()).or_else(|| {
            self.thread_harness(thread)
                .and_then(|h| h.session_for_thread(thread))
                .map(str::to_owned)
        })
    }

    fn idle_for_move(&self, thread: &str, recovering_folder: bool, log: &mut Log) -> Result<ThreadMeta, ProjectError> {
        if !recovering_folder && self.recorded().child_thread(thread)? {
            return Err(ProjectError::Invalid(
                "A child thread stays in the folder it was given. Start a fresh thread to work elsewhere.".into(),
            ));
        }
        if !recovering_folder
            && self
                .recorded()
                .has_attached_side(thread)
                .map_err(ProjectError::Storage)?
        {
            return Err(ProjectError::Invalid(
                "Archive its Side or make it independent before moving this conversation.".into(),
            ));
        }
        let meta = self
            .project_thread(thread, None, recovering_folder, log)
            .map_err(|(_, text)| ProjectError::Invalid(text))?;
        if self.project_action_before_start(thread) || self.cgroups.project_action_running(thread) {
            return Err(ProjectError::Invalid(
                "Wait for the project action to finish or stop it before moving this thread.".into(),
            ));
        }
        if self.session_wait(thread).is_some() {
            return Err(ProjectError::Invalid(
                "Stop the Claude Code jobs in this thread or wait for them to finish before moving it.".into(),
            ));
        }
        if self.has_work_to_stop(thread)
            || self.waiting_on_person(thread)
            || self.checking_automatic_start(thread)
            || self.checking_thread_send(thread)
            || self.recorded().stop_pending(Some(thread))
            || self
                .recorded()
                .next_queued(thread)
                .map_err(ProjectError::Storage)?
                .is_some()
        {
            return Err(ProjectError::Invalid(
                "Finish the thread’s requests and queued messages before moving it.".into(),
            ));
        }
        if meta.has_pending_move() && !recovering_folder {
            return Err(ProjectError::Invalid(
                "Finish changing the thread’s harness before moving it.".into(),
            ));
        }
        Ok(meta)
    }

    pub(in super::super) fn handle_recover_project_folder(
        &mut self,
        peer: u64,
        request: Box<RecoverProjectFolder>,
    ) -> RequestOutcome {
        self.record().save_endings();
        let paths = match self.recorded().recovery_paths(&request) {
            Ok(paths) => paths,
            Err(error) => return error_outcome(ErrorCode::ProjectError, error.message()),
        };
        match self.recorded().reserved_project_folders() {
            Ok(roots) => self.check_folders(peer, FolderJob::Recover(request, roots, paths)),
            Err(error) => error_outcome(ErrorCode::ProjectError, error.message()),
        }
    }

    pub(super) fn apply_project_recovery(
        &mut self,
        request: RecoverProjectFolder,
        recovered: &RecoveredFolder,
        log: &mut Log,
    ) -> Result<RequestOutcome, ProjectError> {
        let mut threads = self.recorded().recovery_threads(&request, recovered)?;
        for thread in &mut threads {
            let meta = self.idle_for_move(&thread.id, true, log)?;
            thread.session = self.project_session(&thread.id, &meta);
            thread.turn = meta.latest_turn;
        }
        let held = self.record().recover_project_folder(&request, recovered, &threads)?;
        let mut broadcasts = self.moved_waits(&held);
        for thread in threads {
            broadcasts.extend(self.moved_thread(&thread.id, thread.turn, thread.cwd, log));
        }
        self.schedule_project_matches();
        let mut result = self.project_saved(Some(request.project))?;
        result.broadcasts.extend(broadcasts);
        Ok(result)
    }

    pub(in super::super) fn handle_move_to_project(
        &mut self,
        peer: u64,
        request: Box<MoveToProject>,
        log: &mut Log,
    ) -> RequestOutcome {
        let to = Path::new(&request.to.cwd);
        if request.from == request.to
            || !to.is_absolute()
            || to.parent().is_none()
            || request.to.cwd.contains(char::is_control)
        {
            return error_outcome(
                ErrorCode::ProjectError,
                "Choose a different destination for this thread.",
            );
        }
        self.record().save_endings();
        if let Err(error) = self.idle_for_move(&request.thread, false, log) {
            return error_outcome(ErrorCode::ProjectError, error.message());
        }
        let record = self.recorded();
        let returning = match record.copy_for_move(&request) {
            Ok(copy) => copy,
            Err(error) => return error_outcome(ErrorCode::ProjectError, error.message()),
        };
        match record.reserved_project_folders() {
            Ok(roots) => self.check_folders(peer, FolderJob::Move(request, roots, returning)),
            Err(error) => error_outcome(ErrorCode::ProjectError, error.message()),
        }
    }

    pub(super) fn apply_project_move(
        &mut self,
        request: MoveToProject,
        checked: &CheckedMove,
        returning: Option<&crate::project::CopyReturn>,
        log: &mut Log,
    ) -> Result<RequestOutcome, ProjectError> {
        let meta = self.idle_for_move(&request.thread, false, log)?;
        let session = self.project_session(&request.thread, &meta);
        let held = self
            .record()
            .move_to_project(&request, checked, returning, session.as_deref())?;
        let mut broadcasts = self.moved_waits(&held);
        broadcasts.extend(self.moved_thread(&request.thread, meta.latest_turn, request.to.cwd, log));
        Ok(RequestOutcome {
            broadcasts,
            ..answer(Reply::ProjectSaved {
                project: request.to.project,
            })
        })
    }

    fn moved_thread(&mut self, thread: &str, turn: Option<u64>, cwd: String, log: &mut Log) -> Vec<Broadcast> {
        self.revoke_moved_shares(thread);
        self.forget_thread_file_scopes(thread);
        self.forget_thread_commands(thread);
        self.retire_session_for_move(thread, turn, false);
        self.stop_harness_slot(&HarnessKey::Thread(thread.into()), "after a project folder change", log);
        let mut broadcasts = self.cancel_suggestions(Some(thread));
        broadcasts.push(thread_updated(
            thread,
            ThreadChange {
                cwd: Some(cwd),
                ..ThreadChange::default()
            },
        ));
        broadcasts
    }
}
