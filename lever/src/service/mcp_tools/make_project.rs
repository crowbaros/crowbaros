use super::super::delegation::check_review_change;
use super::super::instances::{ProjectCheck, ProjectMove};
use super::super::wire::{ThreadChange, store_failed, thread_updated};
use super::{
    Broadcast, HarnessKey, Log, ProjectCaller, ProjectTarget, RequestOutcome, Service, WireReply, error_outcome,
    mcp_result,
};
use crate::project::{PreparedProject, ProjectError};
use crate::store::ThreadMeta;
use crowbar_protocol::lever::ErrorCode;

impl ProjectCaller {
    fn current(&self, service: &Service, thread: &str) -> bool {
        if !matches!(service.mcp.authenticate(&self.auth), Some(HarnessKey::Thread(owner)) if owner == thread)
            || self
                .token
                .as_ref()
                .is_some_and(|token| service.mcp.thread_for_session_token(token) != Some(thread))
        {
            return false;
        }
        let Some(harness) = service.thread_harness(thread) else {
            return false;
        };
        harness.session_for_thread(thread) == self.session.as_deref()
            && service
                .recorded()
                .tool_caller(thread, false, None, "This turn was stopped.")
                .is_ok_and(|(turn, _)| turn == self.turn)
    }
}

fn refused(bridge: bool, code: ErrorCode, message: &str) -> RequestOutcome {
    if !bridge {
        return error_outcome(code, message);
    }
    RequestOutcome {
        reply: Some(mcp_result(false, message.into(), None)),
        subscribe: None,
        broadcasts: Vec::new(),
    }
}

impl Service {
    pub(in super::super) fn handle_make_project(
        &mut self,
        peer: u64,
        thread: String,
        name: Option<String>,
        place: Option<String>,
        path: Option<String>,
        log: &mut Log,
    ) -> RequestOutcome {
        let target = match (name, place, path) {
            (None, None, Some(path)) => ProjectTarget::Exact(path),
            (Some(name), place, None) => ProjectTarget::Named { name, place },
            (_, _, Some(_)) => {
                return error_outcome(
                    ErrorCode::InvalidRequest,
                    "Provide either path or name/place, not both.",
                );
            }
            _ => {
                return error_outcome(
                    ErrorCode::InvalidRequest,
                    "make-project requires a project name or folder path.",
                );
            }
        };
        self.record().save_endings();
        self.start_make_project(peer, thread, target, None, log)
    }

    fn project_thread(
        &self,
        thread: &str,
        caller: Option<&ProjectCaller>,
        log: &mut Log,
    ) -> Result<ThreadMeta, (ErrorCode, String)> {
        let record = self.recorded();
        if record.end_unsaved(thread) {
            return Err((
                ErrorCode::StorageError,
                "Lever is still saving how this thread's last turn ended.".into(),
            ));
        }
        let meta = record
            .meta(thread)
            .map_err(|err| {
                store_failed(log, &err);
                (ErrorCode::StorageError, err)
            })?
            .ok_or_else(|| (ErrorCode::NoThread, format!("There is no thread {thread}.")))?;
        if record.being_deleted(thread) || record.archived(thread).map_err(|err| (ErrorCode::StorageError, err))? {
            return Err((ErrorCode::Refused, "Choose a current thread to make a project.".into()));
        }
        if meta.needs_history {
            return Err((
                ErrorCode::Working,
                "Open this thread first so Lever imports its history before making it a project.".into(),
            ));
        }
        if let Some(caller) = caller {
            if !caller.current(self, thread) {
                return Err((
                    ErrorCode::Unauthorized,
                    "Only the current turn can make this thread a project.".into(),
                ));
            }
        } else if meta.working_turn.is_some()
            || self.thread_busy(thread)
            || record.session_at_work(thread)
            || self.pending_discovery_send(thread)
        {
            return Err((
                ErrorCode::Working,
                "Wait for the current turn, subagents, and requests to finish before making this thread a project."
                    .into(),
            ));
        }
        check_review_change(record, thread, Some(&meta))?;
        Ok(meta)
    }

    pub(super) fn start_make_project(
        &mut self,
        peer: u64,
        thread: String,
        target: ProjectTarget,
        caller: Option<ProjectCaller>,
        log: &mut Log,
    ) -> RequestOutcome {
        let bridge = caller.is_some();
        let expected = match self.project_thread(&thread, caller.as_ref(), log) {
            Ok(meta) => meta,
            Err((code, message)) => return refused(bridge, code, &message),
        };
        let reserved = match self.recorded().reserved_project_folders() {
            Ok(paths) => paths,
            Err(error) => return refused(bridge, error.code(), error.message()),
        };
        let outcome = self.check_project_folders(
            peer,
            ProjectCheck::Make(Box::new(ProjectMove {
                thread,
                target,
                reserved,
                caller,
                expected: (&expected).into(),
            })),
        );
        if bridge && let Some(reason) = outcome.reply.as_ref().and_then(|reply| reply.refusal_message()) {
            return refused(true, ErrorCode::Refused, reason);
        }
        outcome
    }

    pub(in super::super) fn checked_make_project(
        &mut self,
        pending: &ProjectMove,
        prepared: Option<Result<PreparedProject, ProjectError>>,
        log: &mut Log,
    ) -> RequestOutcome {
        let bridge = pending.caller.is_some();
        let thread = &pending.thread;
        let destination = match prepared {
            Some(Ok(folder)) => folder,
            Some(Err(error)) => return refused(bridge, error.code(), error.message()),
            None => {
                return refused(
                    bridge,
                    ErrorCode::ProjectError,
                    "Lever could not prepare the project in time. Check the folder before retrying.",
                );
            }
        };
        let unchanged = |code, message: &str| {
            if destination.created {
                refused(
                    bridge,
                    code,
                    &format!("{message} Lever created the folder but left the thread in place."),
                )
            } else {
                refused(bridge, code, message)
            }
        };
        let meta = match self.project_thread(thread, pending.caller.as_ref(), log) {
            Ok(meta) => meta,
            Err((code, message)) => return unchanged(code, &message),
        };
        if pending.expected != (&meta).into() {
            return unchanged(
                ErrorCode::Working,
                "The thread changed while Lever prepared the folder. Check the thread and try again.",
            );
        }
        let broadcasts = match self.apply_make_project(thread, &meta, &destination, bridge, log) {
            Ok(events) => events,
            Err((code, message)) => return unchanged(code, &message),
        };
        let PreparedProject { cwd, created, .. } = destination;
        let reply = if bridge {
            let status = if created {
                format!("Created project folder {cwd} and tied this thread to it.")
            } else {
                format!("Tied this thread to existing folder {cwd} without changing its contents.")
            };
            let text = format!(
                "{status} Subsequent turns will run in {cwd} automatically with the thread's conversation history preserved. If you run any command in this current turn, use {cwd} as the working directory."
            );
            mcp_result(true, text, None)
        } else {
            WireReply::ProjectMade {
                thread: thread.clone(),
                cwd,
                created,
            }
            .into()
        };
        RequestOutcome {
            reply: Some(reply),
            subscribe: None,
            broadcasts,
        }
    }

    fn apply_make_project(
        &mut self,
        thread_id: &str,
        meta: &ThreadMeta,
        destination: &PreparedProject,
        from_active_turn: bool,
        log: &mut Log,
    ) -> Result<Vec<Broadcast>, (ErrorCode, String)> {
        let old_session = meta.harness_session_id.clone().filter(|s| !s.is_empty()).or_else(|| {
            self.thread_harness(thread_id)
                .and_then(|h| h.session_for_thread(thread_id))
                .map(str::to_string)
        });

        let projects = self
            .record()
            .moved_to_project(thread_id, destination, meta, old_session.as_deref())
            .map_err(|err| {
                if let ProjectError::Storage(message) = &err {
                    store_failed(log, message);
                }
                (err.code(), err.message().to_owned())
            })?;
        self.schedule_project_matches();
        let mut broadcasts = vec![Broadcast {
            thread_id: super::super::wire::PROJECTS_SUBSCRIPTION.to_owned(),
            message: crowbar_protocol::lever::Event::Projects { projects }.into(),
        }];
        if destination.cwd == meta.cwd {
            return Ok(broadcasts);
        }
        self.forget_thread_file_scopes(thread_id);
        broadcasts.extend(self.cancel_suggestions(Some(thread_id)));
        self.retire_session_for_move(thread_id, meta.latest_turn, from_active_turn);

        broadcasts.push(thread_updated(
            thread_id,
            ThreadChange {
                cwd: Some(destination.cwd.clone()),
                ..ThreadChange::default()
            },
        ));
        Ok(broadcasts)
    }
}
