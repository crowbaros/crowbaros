//! Thread archive and delete lifecycle handlers.

mod archive;
mod waiting;

use super::action_worker::viewed_reply;
use super::closing::End;
use super::decode::ThreadEnd;
use super::turns::{DeleteTarget, PendingDelete};
use super::wire::{
    Broadcast, Effects, RequestOutcome, ThreadChange, error_outcome, error_reply, store_failed, thread_updated,
};
use super::{HarnessKey, Service};
use crate::log::{Event, Log};
use crate::project::ProjectError;
use crate::service::harness_gone::ProcessEnd;
use crate::store::FleetContact;
use crowbar_protocol::lever::{
    ChangeGoal, ErrorCode, Event as WireEvent, GeneratedImageLaunchStatus, GoalActor, ProjectGoals, Reply as WireReply,
    ViewedImageCopy, ViewedImageLaunch, ViewedImageRequest,
};
use serde_json::Value;
use std::collections::VecDeque;
use std::path::PathBuf;

/// What the name of a deleted thread's folder begins with while it is removed.
/// No thread ID begins with it.
const LEAVING: &str = ".deleted-";

/// Whether a thread ID names a directory of its own and nothing else: no
/// separator, no `.` or `..`, nothing hidden, nothing that is not printable.
fn is_plain_name(thread: &str) -> bool {
    !thread.is_empty()
        && thread.len() <= 128
        && !thread.starts_with('.')
        && thread
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn limited_cleanup_warning(previous: Option<&str>) -> String {
    let message = "Lever could not remove this thread’s private session folder. Its files may remain.";
    match previous {
        Some(warning) => format!("{warning} {message}"),
        None => message.to_owned(),
    }
}

fn goal_refused(error: ProjectError, log: &mut Log) -> RequestOutcome {
    if let ProjectError::Storage(why) = &error {
        store_failed(log, why);
        error_outcome(error.code(), "Could not read or save goals. Try again.")
    } else {
        error_outcome(error.code(), error.message())
    }
}

impl Service {
    fn busy_before_finish(&self, id: &str) -> bool {
        let record = self.recorded();
        self.has_work_to_stop(id)
            || self.thread_busy(id)
            || self.waiting_on_person(id)
            || self.checking_automatic_start(id)
            || self.checking_thread_send(id)
            || self.pending_discovery_send(id)
            || self.project_action_before_start(id)
            || self.integrating_goal(id)
            || self.untracked_project_action(id)
            || record.holds_work(id)
            || record.end_unsaved(id)
            || record.stop_pending(Some(id))
    }

    fn finish_blocker(&self, thread: &str) -> Result<Option<&'static str>, String> {
        let children = self.recorded().attached_children(thread, None)?;
        for id in std::iter::once(thread).chain(children.iter().map(String::as_str)) {
            if self.session_wait(id).is_some() {
                return Ok(Some(if id == thread {
                    "Stop the Claude Code jobs in this thread or wait for them to end first."
                } else {
                    "Stop the Claude Code jobs in the attached threads or wait for them to end first."
                }));
            }
            if self.busy_before_finish(id) {
                return Ok(Some("Wait for this thread and its attached work to finish first."));
            }
        }
        Ok(None)
    }

    fn conversation_idle(&mut self, thread: &str) -> Result<bool, ProjectError> {
        self.confirm_group_vacancies();
        self.finish_blocker(thread)
            .map(|reason| reason.is_none())
            .map_err(ProjectError::Storage)
    }

    pub(super) fn project_goals(&mut self, query: ProjectGoals, log: &mut Log) -> RequestOutcome {
        match self.conversation_idle(&query.thread).and_then(|idle| {
            self.recorded()
                .project_goals(&query, idle, self.goal_confirmations(), self.delegation_settings())
        }) {
            Ok(mut page) => {
                self.check_goal_files(&mut page);
                self.check_held_report_folder(Some(&query.thread), "", log);
                page.session_jobs = self.session_wait(&query.thread).is_some();
                self.integration_scope(&mut page);
                RequestOutcome {
                    reply: Some(WireReply::ProjectGoals(page).into()),
                    ..Default::default()
                }
            }
            Err(error) => goal_refused(error, log),
        }
    }

    pub(super) fn change_goal(&mut self, request: &ChangeGoal, terminal: bool, log: &mut Log) -> RequestOutcome {
        let actor = if terminal {
            GoalActor::Terminal
        } else {
            GoalActor::Drawer
        };
        let idle = match request.change {
            crowbar_protocol::lever::GoalChange::Finish { .. } | crowbar_protocol::lever::GoalChange::Reopen { .. } => {
                self.conversation_idle(&request.thread)
            }
            _ => Ok(false),
        };
        let (saved, stop) = match idle.and_then(|idle| self.record().change_goal(request, idle, actor, None)) {
            Ok(saved) => saved,
            Err(error) => return goal_refused(error, log),
        };
        let broadcasts = self.publish_goal_change(&saved, stop, log);
        RequestOutcome {
            reply: Some(WireReply::GoalChanged(Box::new(saved)).into()),
            broadcasts,
            subscribe: None,
        }
    }

    pub(super) fn handle_finish_thread(&mut self, thread: &str, turns: u64, finished: bool) -> RequestOutcome {
        self.confirm_group_vacancies();
        match self.finish_blocker(thread) {
            Ok(None) => {}
            Ok(Some(reason)) => return error_outcome(ErrorCode::Working, reason),
            Err(err) => return error_outcome(ErrorCode::StorageError, &err),
        }
        match self.record().finish_thread(thread, turns, finished) {
            Ok(true) => RequestOutcome {
                reply: Some(
                    WireReply::ThreadFinished {
                        thread: thread.into(),
                        turns,
                        finished,
                    }
                    .into(),
                ),
                broadcasts: vec![thread_updated(thread, ThreadChange::default())],
                subscribe: None,
            },
            Ok(false) => error_outcome(ErrorCode::Refused, "This thread changed. Check it again in Threads."),
            Err(err) => error_outcome(ErrorCode::StorageError, &err),
        }
    }

    pub(super) fn archive_effects(
        &mut self,
        thread: &str,
        archived: bool,
        children: &[String],
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        if archived {
            broadcasts.extend(self.close_private_requests(thread, None, "archived", log));
            self.cancel_checks(Some(thread), None);
            broadcasts.extend(self.stop_attached(children, log));
            self.turns.stop_pending_steers(thread, None);
            broadcasts.extend(self.drop_stopped_queue(thread, log));
            broadcasts.extend(self.end_title_runs_for(thread, log));
            broadcasts.extend(self.withdraw_waiting_shares(|w| w.thread_id == thread, "This thread was archived."));
            self.cancel_terminal_reads(|r| r.thread_id == thread, "This thread was archived.", true);
            broadcasts.extend(self.cancel_waits(|t, _, _| t == thread, "This thread was archived.", true));
            self.waits.drop_thread(thread);
            broadcasts.extend(self.hold_archived_waits(thread, log));
            self.withdraw_root_asks(thread, "This thread was archived.", log);
            let cancelled_actions = self.pending_actions.cancel_thread(thread, "This thread was archived.");
            self.reply_later_all(cancelled_actions);
            self.cancel_thread_captures(thread, "This thread was archived.");
            self.pending_actions.viewed().forget_thread(thread);
            self.cleanup_thread_shares(thread);
            let ended = self.end_thread_processes(thread, ProcessEnd::Archive, log);
            broadcasts.extend(ended.broadcasts);
            self.reply_later_all(ended.replies);
        }
        broadcasts.push(Broadcast {
            thread_id: thread.into(),
            message: WireEvent::Archived {
                thread: thread.to_string(),
                archived,
            }
            .into(),
        });
        broadcasts
    }

    pub(super) fn check_departure(&mut self, thread: &str, log: &mut Log) -> Result<(), ProjectError> {
        self.record().save_endings();
        self.idle_for_move(thread, false, log)?;
        if let Some(reason) = self.finish_blocker(thread).map_err(ProjectError::Storage)? {
            return Err(ProjectError::Refused(reason));
        }
        if self.session_change_pending(thread)
            || self.has_root_ask(thread)
            || self.may_have_root_ask(thread)
            || self.closings().of(thread).is_some()
            || self
                .recorded()
                .attached_fleet_work(thread)
                .map_err(ProjectError::Storage)?
                .is_some()
            || self
                .recorded()
                .in_archived_project(thread)
                .map_err(ProjectError::Storage)?
        {
            return Err(ProjectError::Refused(
                "Finish this thread’s requests and work on its own machine before moving it.",
            ));
        }
        self.check_departure_windows(thread)
    }

    pub(super) fn handle_lifecycle(
        &mut self,
        peer_id: u64,
        thread: &str,
        end: ThreadEnd<'_>,
        log: &mut Log,
    ) -> RequestOutcome {
        let meta = match self.recorded().meta(thread) {
            Ok(Some(meta)) => meta,
            Ok(None) => return error_outcome(ErrorCode::NoThread, "This thread no longer exists."),
            Err(e) => return error_outcome(ErrorCode::StorageError, &e),
        };
        if self.turns.deleting(thread) {
            return error_outcome(ErrorCode::Working, "This thread is being deleted.");
        }
        match self.recorded().in_archived_project(thread) {
            Ok(true) => return error_outcome(ErrorCode::Refused, "Restore the project before changing this thread."),
            Ok(false) => {}
            Err(err) => return error_outcome(ErrorCode::StorageError, &err),
        }
        let archive = match end {
            ThreadEnd::Archive { archived: None } => Some(true),
            ThreadEnd::Archive {
                archived: Some(Value::Bool(b)),
            } => Some(*b),
            ThreadEnd::Archive { .. } => {
                return error_outcome(ErrorCode::InvalidRequest, "Expected archived to be a boolean.");
            }
            ThreadEnd::Delete { .. } => None,
        };
        if archive != Some(true) {
            let unreviewed_delete = matches!(
                end,
                ThreadEnd::Delete {
                    reviewed_archive: false
                }
            );
            match self.recorded().departure(thread) {
                Ok(Some(departure)) if departure.pending() => {
                    return error_outcome(
                        ErrorCode::Refused,
                        "Check the move in Paired threads before changing this record.",
                    );
                }
                Ok(Some(departure)) if departure.abandoned && unreviewed_delete => {
                    let peer = departure.review.destination.pair.peer;
                    return error_outcome(
                        ErrorCode::ConfirmArchiveDelete,
                        &format!(
                            "This pairing was removed. {} ({}) may already have this thread. You can’t undo deleting the archive here.",
                            peer.name, peer.id.0
                        ),
                    );
                }
                Ok(Some(_)) if archive == Some(false) => {
                    return error_outcome(
                        ErrorCode::Refused,
                        "This thread moved. Open Paired threads to find its owner.",
                    );
                }
                Err(error) => return error_outcome(error.code(), error.message()),
                _ => (),
            }
        }
        let children = if archive == Some(false) {
            Vec::new()
        } else {
            match self.recorded().attached_children(thread, None) {
                Ok(children) => children,
                Err(err) => return error_outcome(ErrorCode::StorageError, &err),
            }
        };
        if archive == Some(false) {
            self.keep_thread(thread);
        } else if archive == Some(true)
            && let Some(waits) = self.wait_for_windows(peer_id, End::Archive(thread.into()), vec![thread.into()], log)
        {
            return waits;
        }
        if let Some(archived) = archive {
            if archived {
                self.stop_project_actions(Some(thread), None);
                self.cancel_chosen_integrations(thread);
                for child in &children {
                    self.cancel_chosen_integrations(child);
                }
            }
            if let Err(e) = self.record().archive(thread, archived, &children) {
                return error_outcome(ErrorCode::StorageError, &e);
            }
            self.flush_pending_session_reset(thread);
            let broadcasts = self.archive_effects(thread, archived, &children, log);
            let reply = if archived
                && (self.recorded().stop_pending(Some(thread))
                    || children.iter().any(|id| self.recorded().stop_pending(Some(id))))
            {
                error_reply(
                    ErrorCode::StorageError,
                    "The thread is archived. Lever is still trying to save the Stop for outstanding work.",
                )
            } else {
                WireReply::Archived {
                    thread: thread.into(),
                    archived,
                }
                .into()
            };
            return RequestOutcome {
                reply: Some(reply),
                subscribe: None,
                broadcasts,
            };
        }
        if !children.is_empty() {
            return error_outcome(
                ErrorCode::Working,
                "Make the attached children independent or delete them first.",
            );
        }
        match self.recorded().attached_fleet_work(thread) {
            Ok(Some(FleetContact::Unsent)) => {
                return error_outcome(
                    ErrorCode::Working,
                    "Stop the unsent assignment before deleting this thread.",
                );
            }
            Ok(Some(FleetContact::Contacted)) => {
                return error_outcome(
                    ErrorCode::Working,
                    "This thread has work on another machine. Check the result or end the wait before deleting it.",
                );
            }
            Ok(None) => {}
            Err(err) => return error_outcome(ErrorCode::StorageError, &err),
        }
        let assignment = match self.recorded().task_for_child(thread) {
            Ok(task) => task,
            Err(err) => return error_outcome(ErrorCode::StorageError, &err),
        };
        self.record().save_endings();
        if assignment.as_ref().is_some_and(|(_, task)| task.state.is_active())
            || self.thread_busy(thread)
            || self.turns.has_work_beside_a_turn(thread)
            || self.turns.has_session_request(thread)
            || self.turns.secrets().input_in_progress(thread)
            || self.turns.secrets().awaiting_input_delivery(thread)
                && (self.checking_automatic_start(thread) || self.ready_for_machine_turn(thread, false))
            || self.terminal_reads.has_work_for_thread(thread)
            || self.captures.has_work_for_thread(thread)
            || self.waits.has_work_for_thread(thread)
            || self.pending_actions.has_work_for_thread(thread)
            || self.has_harness_image_work_for_thread(thread)
            || self.turns.has_pending_steer(thread)
            || meta.working_turn.is_some()
            || self.recorded().end_unsaved(thread)
            || self.set_model_pending(thread)
        {
            return error_outcome(
                ErrorCode::Working,
                "Stop this thread and wait for it to finish before deleting it.",
            );
        }
        if let Some(waits) = self.wait_for_windows(peer_id, End::Delete(thread.into()), vec![thread.into()], log) {
            return waits;
        }
        let mut sessions: VecDeque<DeleteTarget> = VecDeque::new();
        match self.recorded().retired_sessions_with_keys(thread) {
            Ok(retired) => {
                for (inst_id, sid, ck) in retired {
                    let owned_by_other = self.session_owned_by_other(&inst_id, thread, &sid);
                    if !owned_by_other && !sessions.iter().any(|t| t.instance_id == inst_id && t.session_id == sid) {
                        sessions.push_back(DeleteTarget {
                            instance_id: inst_id,
                            session_id: sid,
                            continuation_key: ck,
                            retired: true,
                        });
                    }
                }
            }
            Err(e) => {
                store_failed(log, &e);
                return error_outcome(ErrorCode::StorageError, &e);
            }
        }
        if let Some(session) = meta.harness_session_id.as_deref().filter(|s| !s.is_empty()) {
            let session_inst = meta.session_owner();
            let active_ck = self.effective_session_continuation_key(&meta);
            let private_session = active_ck.as_deref().is_some_and(crate::factory::private_limited_store)
                && match self.recorded().read_only_thread(thread) {
                    Ok(link) => link.is_some(),
                    Err(err) => return error_outcome(ErrorCode::StorageError, &err),
                };
            let owned_by_other = self.session_owned_by_other(session_inst, thread, session);
            if !private_session
                && !owned_by_other
                && !sessions
                    .iter()
                    .any(|t| t.instance_id == session_inst && t.session_id == session)
            {
                sessions.push_back(DeleteTarget {
                    instance_id: session_inst.to_string(),
                    session_id: session.to_string(),
                    continuation_key: active_ck,
                    retired: false,
                });
            }
        }
        self.stop_project_actions(Some(thread), None);
        self.cancel_chosen_integrations(thread);
        let mut ended_titles = self.close_private_requests(thread, None, "deleted", log);
        self.secret_files().delete_inputs(thread);
        ended_titles.extend(self.private_receipts(log));
        ended_titles.extend(self.end_title_runs_for(thread, log));
        let mut outcome = self.delete_sessions_then_record(peer_id, thread, sessions, log);
        let said = std::mem::replace(&mut outcome.broadcasts, ended_titles);
        outcome.broadcasts.extend(said);
        outcome
    }

    /// Asks each harness instance that holds a session of `thread` to delete
    /// its sessions, where it can, and then deletes the thread's record.
    fn delete_sessions_then_record(
        &mut self,
        peer_id: u64,
        thread: &str,
        sessions: VecDeque<DeleteTarget>,
        log: &mut Log,
    ) -> RequestOutcome {
        if sessions.is_empty() {
            return self.delete_record(thread, None, log);
        }
        let initial_key = HarnessKey::Thread(thread.to_string());
        self.turns.push_pending_delete(PendingDelete {
            peers: vec![peer_id],
            thread: thread.into(),
            harness_key: initial_key,
            remaining: sessions,
            in_flight: None,
            warning: None,
        });
        self.pending_actions.videos().cancel(thread, None);
        let mut effects = self.advance_pending_delete(thread, log);
        if self.turns.pending_delete_position(thread).is_some() {
            self.publish_hidden_plans(crate::store::WaitPlanCheck::Sources, &mut effects.broadcasts, log);
        }
        RequestOutcome {
            reply: effects.replies.into_iter().next().map(|r| r.message),
            subscribe: None,
            broadcasts: effects.broadcasts,
        }
    }

    pub(super) fn delete_record(&mut self, thread: &str, warning: Option<&str>, log: &mut Log) -> RequestOutcome {
        let private_store = match self.recorded().meta(thread) {
            Ok(Some(meta)) => meta
                .session_continuation_key
                .as_deref()
                .is_some_and(crate::factory::private_limited_store),
            Ok(None) => false,
            Err(err) => return error_outcome(ErrorCode::StorageError, &err),
        };
        let private_session = private_store
            && match self.recorded().read_only_thread(thread) {
                Ok(link) => link.is_some(),
                Err(err) => return error_outcome(ErrorCode::StorageError, &err),
            };
        let ended_waits = self.end_thread_waits(thread, log);
        let tasks = match self.record().thread_deleted(thread) {
            Ok(tasks) => tasks,
            Err(e) => {
                let mut outcome = error_outcome(ErrorCode::StorageError, &e);
                outcome.broadcasts = ended_waits;
                return outcome;
            }
        };
        self.prune_recovery_points(log);
        self.flush_retired_allowances();
        self.waits.drop_thread(thread);
        self.withdraw_root_asks(thread, "This thread was deleted.", log);
        let cancelled_actions = self.pending_actions.cancel_thread(thread, "This thread was deleted.");
        self.pending_actions.viewed().forget_thread(thread);
        self.reply_later_all(cancelled_actions);
        self.cleanup_thread_shares(thread);
        self.mcp.forget_thread(thread);
        self.park_pending_fork_discard(&HarnessKey::Thread(thread.to_string()), Some(log));
        self.end_session_wait(thread);
        if let Some(h) = self.thread_harness_mut(thread) {
            h.forget_session(thread);
        }
        // End the harness and every process in the thread's cgroup/process group.
        let ended = self.end_thread_processes(thread, ProcessEnd::Delete, log);
        self.reply_later_all(ended.replies);
        self.remove_thread_files(thread, log);
        let warning = if private_session && let Err(err) = self.recorded().remove_limited_home(thread) {
            let _ = log.write(
                Event::Error,
                &format!("could not remove the private session folder of {thread}: {err}"),
            );
            Some(limited_cleanup_warning(warning))
        } else {
            warning.map(str::to_owned)
        };
        if let Some(att_dir) = self.recorded().attachments_dir(thread) {
            match std::fs::remove_dir_all(&att_dir) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    let _ = log.write(
                        Event::Error,
                        &format!(
                            "could not remove {}'s attachments at {}: {e}",
                            thread,
                            att_dir.display()
                        ),
                    );
                }
            }
        }
        self.forget_thread_commands(thread);
        let mut broadcasts = ended_waits;
        broadcasts.extend(ended.broadcasts);
        broadcasts.extend(tasks);
        broadcasts.push(Broadcast {
            thread_id: thread.into(),
            message: WireEvent::Deleted {
                thread: thread.to_string(),
                warning: warning.clone(),
            }
            .into(),
        });
        RequestOutcome {
            reply: Some(
                WireReply::Deleted {
                    thread: thread.to_string(),
                    warning,
                }
                .into(),
            ),
            subscribe: None,
            broadcasts,
        }
    }

    /// Sets where each thread's own files are kept (`--thread-files`).
    pub fn set_thread_files(&mut self, dir: PathBuf) {
        self.thread_files = Some(dir);
    }

    /// Removes what an earlier Lever left of the threads it was deleting when it
    /// ended.
    pub fn clear_deleted_files(&self, log: &mut Log) {
        let entries = self.thread_files.as_ref().map(std::fs::read_dir);
        for entry in entries.into_iter().flatten().flatten().flatten() {
            let left = entry.file_name().as_encoded_bytes().starts_with(LEAVING.as_bytes());
            if left && let Err(error) = std::fs::remove_dir_all(entry.path()) {
                let _ = log.write(
                    Event::Error,
                    &format!("could not remove {}: {error}", entry.path().display()),
                );
            }
        }
    }

    pub(super) fn handle_open_generated_image(
        &mut self,
        peer_id: u64,
        request: crowbar_protocol::lever::OpenGeneratedImage,
    ) -> RequestOutcome {
        let status = match self.recorded().generated_image_file(&request.thread, &request.id) {
            Ok(Some(file)) => {
                if self.pending_actions.launch_generated_image(peer_id, &request, file) {
                    return RequestOutcome::default();
                }
                GeneratedImageLaunchStatus::Unavailable
            }
            Ok(None) => GeneratedImageLaunchStatus::Missing,
            Err(_) => GeneratedImageLaunchStatus::Unavailable,
        };
        RequestOutcome {
            reply: Some(
                WireReply::GeneratedImageLaunch {
                    thread: request.thread,
                    id: request.id,
                    status,
                }
                .into(),
            ),
            ..RequestOutcome::default()
        }
    }

    pub(super) fn handle_read_viewed_image(&mut self, peer_id: u64, request: &ViewedImageRequest) -> RequestOutcome {
        let recorded = self.recorded();
        let state = recorded.state_dir().map(PathBuf::from);
        if let (Some(state), Ok(Some(files))) = (state, recorded.viewed_files(&request.thread, &request.id))
            && self
                .pending_actions
                .read_viewed_image(peer_id, request, state, files, self.sight(&request.thread, 0))
        {
            return RequestOutcome::default();
        }
        RequestOutcome {
            reply: Some(viewed_reply(request, ViewedImageCopy::Unavailable, false).into()),
            ..RequestOutcome::default()
        }
    }

    pub(super) fn handle_open_viewed_image(&mut self, peer_id: u64, request: ViewedImageRequest) -> RequestOutcome {
        let status = match self.recorded().viewed_files(&request.thread, &request.id) {
            Ok(Some(files)) => {
                if self.pending_actions.open_viewed_image(
                    peer_id,
                    &request,
                    files.originals,
                    self.sight(&request.thread, 0),
                ) {
                    return RequestOutcome::default();
                }
                GeneratedImageLaunchStatus::Unavailable
            }
            Ok(None) => GeneratedImageLaunchStatus::Missing,
            Err(_) => GeneratedImageLaunchStatus::Unavailable,
        };
        let ViewedImageRequest { thread, id } = request;
        RequestOutcome {
            reply: Some(WireReply::ViewedImageLaunch(ViewedImageLaunch { thread, id, status }).into()),
            ..RequestOutcome::default()
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_image_launcher_for_test(&mut self, socket: PathBuf) {
        self.pending_actions.set_image_launcher(socket);
    }

    /// Has stills made by the program named as Viewer in `folder`, which is
    /// stopped after `wait`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_viewer_for_test(&mut self, folder: PathBuf, wait: std::time::Duration) {
        self.pending_actions.videos().set_viewer(folder, wait);
    }

    pub(super) fn handle_read_attachment(&self, thread: &str, id: &str) -> RequestOutcome {
        match self.recorded().meta(thread) {
            Ok(Some(_)) => {}
            Ok(None) => return error_outcome(ErrorCode::NoThread, "This thread no longer exists."),
            Err(e) => return error_outcome(ErrorCode::StorageError, &e),
        }
        let Some(dir) = self.recorded().attachments_dir(thread) else {
            return error_outcome(ErrorCode::InvalidRequest, "Invalid thread ID.");
        };
        match crate::attachments::read_attachment(&dir, id) {
            Ok((mime_type, width, height, data_base64)) => RequestOutcome {
                reply: Some(
                    WireReply::Attachment {
                        id: id.to_string(),
                        mime_type,
                        width,
                        height,
                        data_base64,
                    }
                    .into(),
                ),
                subscribe: None,
                broadcasts: Vec::new(),
            },
            Err(e) => error_outcome(ErrorCode::InvalidRequest, &e),
        }
    }

    /// The folder of a thread's own recordings, which is made if it is not
    /// there. It goes with the thread's other files when the thread is deleted.
    pub(super) fn thread_recordings_folder(&self, thread: &str) -> Result<PathBuf, String> {
        let files = self
            .thread_files
            .as_ref()
            .filter(|_| crowbar_ipc::cgroup::is_valid_thread_cgroup_name(thread))
            .ok_or("this Lever keeps no files for threads")?;
        let folder = files.join(thread).join(crowbar_protocol::recorder::THREAD_FOLDER);
        crowbar_fs::ensure_dir(&folder, 0o700).map_err(|error| error.to_string())?;
        Ok(folder)
    }

    /// Removes a deleted thread's own files, such as its Chromium's profile, once its processes
    /// have ended. The folder gets another name first, so that nobody writes into it by the old one
    /// while it goes. A write that had found the folder by then can still add a file to it, so a
    /// folder that is not empty after all is removed again. A thread ID that is not a plain name
    /// is never joined to the path.
    fn remove_thread_files(&mut self, thread: &str, log: &mut Log) {
        let Some(dir) = self.thread_files.as_ref() else {
            return;
        };
        if !is_plain_name(thread) {
            return;
        }
        let mut path = dir.join(thread);
        let leaving = dir.join(format!("{LEAVING}{thread}"));
        if std::fs::rename(&path, &leaving).is_ok() {
            path = leaving;
        }
        let mut removed = std::fs::remove_dir_all(&path);
        for _ in 0..3 {
            if !matches!(&removed, Err(e) if e.kind() == std::io::ErrorKind::DirectoryNotEmpty) {
                break;
            }
            removed = std::fs::remove_dir_all(&path);
        }
        match removed {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                let _ = log.write(
                    Event::Error,
                    &format!("could not remove {}'s files at {}: {e}", thread, path.display()),
                );
            }
        }
    }

    pub(super) fn finish_delete(&mut self, thread: &str, result: Result<(), String>, log: &mut Log) -> Effects {
        let Some(i) = self.turns.pending_delete_position(thread) else {
            return Effects::default();
        };
        if result.is_ok() {
            if let Some(deleted) = self.turns.pending_delete_at_mut(i).in_flight.take() {
                let ck = deleted
                    .continuation_key
                    .or_else(|| self.continuation_key_for_instance(&deleted.instance_id));
                if let Err(err) = self.record().session_deleted_for_instance(
                    thread,
                    &deleted.instance_id,
                    &deleted.session_id,
                    ck.as_deref(),
                ) {
                    store_failed(log, &err);
                    let pending = self.turns.remove_pending_delete(i);
                    self.refresh_idle_timers();
                    return Effects {
                        broadcasts: Vec::new(),
                        replies: pending.replies(error_reply(ErrorCode::StorageError, &err)),
                    };
                }
            }
            return self.advance_pending_delete(thread, log);
        }
        if self
            .turns
            .pending_delete_at(i)
            .in_flight
            .as_ref()
            .is_some_and(|t| t.retired)
        {
            let _ = self.turns.pending_delete_at_mut(i).in_flight.take();
            let _ = log.write(Event::Error, "could not delete a retired harness session");
            let pending = self.turns.pending_delete_at_mut(i);
            if pending.warning.is_none() {
                pending.warning =
                    Some("Could not delete an earlier session on the harness; its copy may remain.".to_string());
            }
            return self.advance_pending_delete(thread, log);
        }
        let pending = self.turns.remove_pending_delete(i);
        let outcome = match result {
            Ok(()) => self.delete_record(thread, pending.warning.as_deref(), log),
            Err(e) => error_outcome(ErrorCode::HarnessError, &e),
        };
        self.refresh_idle_timers();
        Effects {
            broadcasts: outcome.broadcasts,
            replies: outcome.reply.map_or_default(|reply| pending.replies(reply)),
        }
    }

    fn advance_pending_delete(&mut self, thread: &str, log: &mut Log) -> Effects {
        loop {
            let Some(i) = self.turns.pending_delete_position(thread) else {
                return Effects::default();
            };
            if self.turns.pending_delete_at(i).in_flight.is_some() {
                return Effects::default();
            }
            let Some(target) = self.turns.pending_delete_at_mut(i).remaining.pop_front() else {
                let pending = self.turns.remove_pending_delete(i);
                let outcome = self.delete_record(thread, pending.warning.as_deref(), log);
                self.refresh_idle_timers();
                return Effects {
                    broadcasts: outcome.broadcasts,
                    replies: outcome.reply.map_or_default(|reply| pending.replies(reply)),
                };
            };
            let Some(dispatch_instance) =
                self.runnable_instance_for_continuation_key(&target.instance_id, target.continuation_key.as_deref())
            else {
                let msg = if target.retired {
                    "An earlier harness instance is off or removed; its session copy may remain."
                } else {
                    "This thread's harness is off or removed; its session copy may remain."
                };
                let pending = self.turns.pending_delete_at_mut(i);
                if pending.warning.is_none() {
                    pending.warning = Some(msg.to_string());
                }
                continue;
            };
            if self.session_owned_by_other(&dispatch_instance, thread, &target.session_id) {
                continue;
            }
            let thread_key = HarnessKey::Thread(thread.to_string());
            self.kill_departures_of(&thread_key, log);
            let harness_key = if self.harnesses.instance_of(&thread_key) == Some(dispatch_instance.as_str()) {
                thread_key
            } else {
                HarnessKey::Probe(dispatch_instance.clone())
            };
            if let Err(err) = self.ensure_harness(harness_key.clone(), &dispatch_instance, log) {
                if target.retired {
                    let _ = log.write(Event::Error, "could not start harness to delete a retired session");
                    let pending = self.turns.pending_delete_at_mut(i);
                    if pending.warning.is_none() {
                        pending.warning = Some(
                            "Could not delete an earlier session on the harness; its copy may remain.".to_string(),
                        );
                    }
                    continue;
                }
                let pending = self.turns.remove_pending_delete(i);
                self.refresh_idle_timers();
                return Effects {
                    broadcasts: Vec::new(),
                    replies: pending.replies(error_reply(ErrorCode::HarnessError, &err.message)),
                };
            }
            self.turns.pending_delete_at_mut(i).harness_key = harness_key.clone();
            let ready = self
                .harnesses
                .harness(&harness_key)
                .is_some_and(|h| h.is_initialized() && !h.has_background_archive());
            if !ready {
                self.turns.pending_delete_at_mut(i).remaining.push_front(target);
                return Effects::default();
            }
            let sid = target.session_id.clone();
            self.turns.pending_delete_at_mut(i).in_flight = Some(target);
            let sent = self
                .harnesses
                .harness_mut(&harness_key)
                .is_some_and(|h| h.delete_session(thread, &sid));
            if sent {
                return Effects::default();
            }
            if let Some(idx) = self.turns.pending_delete_position(thread) {
                let pending = self.turns.pending_delete_at_mut(idx);
                pending.in_flight = None;
                if pending.warning.is_none() {
                    pending.warning =
                        Some("The harness does not support session deletion; its copy may remain.".to_string());
                }
            }
        }
    }

    pub(super) fn dispatch_deletes_for(&mut self, key: &HarnessKey, log: &mut Log) -> Effects {
        let ready = self
            .harnesses
            .harness(key)
            .is_some_and(|h| h.is_initialized() && !h.has_background_archive());
        if !ready {
            return Effects::default();
        }
        let threads: Vec<String> = self
            .turns
            .pending_deletes_mut()
            .filter(|p| p.harness_key == *key && p.in_flight.is_none())
            .map(|p| p.thread.clone())
            .collect();
        let mut effects = Effects::default();
        for thread in threads {
            effects.extend(self.advance_pending_delete(&thread, log));
        }
        effects
    }
}

#[cfg(test)]
mod tests {
    use super::{is_plain_name, limited_cleanup_warning};

    #[test]
    fn a_delegate_cleanup_failure_keeps_both_warnings() {
        let original = "The harness has no Models.";
        let combined = limited_cleanup_warning(Some(original));
        assert!(combined.starts_with(original));
        assert!(combined.ends_with(&limited_cleanup_warning(None)));
    }

    #[test]
    fn only_a_plain_thread_id_names_a_directory() {
        for id in ["t-0123456789ab", "t_1", "thread.2"] {
            assert!(is_plain_name(id), "{id}");
        }
        for id in [
            "",
            ".",
            "..",
            ".hidden",
            "a/b",
            "../t-1",
            "t 1",
            "t\n1",
            &"t".repeat(129),
        ] {
            assert!(!is_plain_name(id), "{id:?}");
        }
    }
}
