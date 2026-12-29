use super::{Broadcast, Log, RequestOutcome, Service, WaitRecord, error_outcome, store_failed};
use crate::project::FolderFingerprint;
use crate::service::SendClient;
use crate::service::decode::SendRequest;
use crate::service::instances::{DirectoryRequest, ProjectCheck};
use crate::service::wire::default_cwd;
use crate::store::{ThreadMeta, TurnRecord};
use crowbar_protocol::lever::{ErrorCode, FailureCause, SendRetry, Switches};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Serialize, Deserialize, PartialEq)]
pub(super) struct RetryPlan {
    pub(super) retry: SendRetry,
    started: i64,
    instance: String,
    model: Option<String>,
    mode: String,
    cwd: String,
    folder: Option<FolderFingerprint>,
    effort: Option<String>,
    switches: Switches,
}

pub(super) fn plan(record: &WaitRecord) -> Option<RetryPlan> {
    if record.kind != "time" || record.repeat {
        return None;
    }
    let mut spec: Value = serde_json::from_str(&record.spec).ok()?;
    serde_json::from_value(spec.get_mut("retry")?.take()).ok()
}

fn refused(message: &str) -> RequestOutcome {
    error_outcome(ErrorCode::Refused, message)
}

impl Service {
    fn retry_plan(
        &self,
        thread: &str,
        turn: &TurnRecord,
        retry: &SendRetry,
        folder: Option<FolderFingerprint>,
    ) -> Result<RetryPlan, RequestOutcome> {
        let storage = |error: String| error_outcome(ErrorCode::StorageError, &error);
        let record = self.recorded();
        let Some(ThreadMeta {
            harness_instance,
            model,
            mode,
            cwd,
            effort,
            switches,
            pending_move: None,
            ..
        }) = record.meta(thread).map_err(storage)?
        else {
            return Err(refused("Finish choosing this thread’s harness before setting a time."));
        };
        if !turn.failure.as_ref().is_some_and(|failure| {
            failure.cause == FailureCause::UsageLimit
                && failure.instance.as_ref() == Some(&harness_instance)
                && retry.at.is_some()
                && retry.move_to.is_none()
                && failure.resets_at == retry.at
        }) {
            return Err(refused("Choose the reset time on the unanswered message."));
        }
        if record
            .task_parent(thread)
            .map_err(storage)?
            .is_some_and(|parent| !parent.independent)
            || record.held_link(thread).map_err(storage)?.is_some()
        {
            return Err(refused(
                "Retry in the attached thread so Lever can check its parent’s access.",
            ));
        }
        if record.archived(thread).map_err(storage)?
            || record.being_deleted(thread)
            || record.stop_pending(Some(thread))
            || self.machine_turns_stopped(thread)
        {
            return Err(refused("This thread is stopped or unavailable. Nothing was scheduled."));
        }
        Ok(RetryPlan {
            retry: retry.clone(),
            started: turn.started,
            instance: harness_instance,
            model,
            mode,
            cwd,
            folder,
            effort,
            switches,
        })
    }

    pub(in crate::service) fn schedule_retry(
        &mut self,
        thread: &str,
        turn: &TurnRecord,
        retry: &SendRetry,
        client: SendClient,
        request: &SendRequest,
        log: &mut Log,
    ) -> RequestOutcome {
        let plan = match self.retry_plan(thread, turn, retry, request.catalog_folder) {
            Ok(plan) => plan,
            Err(outcome) => return outcome,
        };
        if request.expected_mode.as_ref().is_some_and(|mode| *mode != plan.mode) {
            return refused("Access changed. Check this thread before setting a time.");
        }
        if !self.free_for_retry(thread) {
            return refused("Wait for this thread’s work to finish before setting a time.");
        }
        if let Some(folder) = plan.folder {
            if let Err((code, message)) = self.select_session_folder(thread, &plan.instance, &plan.cwd, folder, log) {
                return error_outcome(code, &message);
            }
        } else if plan.cwd != default_cwd() || self.has_project_capabilities() {
            let reserved = match self.recorded().reserved_project_folders() {
                Ok(folders) => folders,
                Err(error) => return error_outcome(error.code(), error.message()),
            };
            if !reserved.is_empty() || self.has_project_capabilities() {
                return self.check_project_folders(
                    client.peer_id,
                    ProjectCheck::Destination {
                        client,
                        request: Box::new(DirectoryRequest::Send(Box::new(request.clone()))),
                        cwd: plan.cwd,
                        reserved,
                    },
                );
            }
        }
        let note = format!("Send the unanswered message from turn {} again once.", turn.turn);
        let arguments = json!({"on":"time", "at":retry.at, "note":note});
        self.keep_wait(thread, turn.turn, &arguments, Some(plan), log)
    }

    pub(super) fn free_for_retry(&self, thread: &str) -> bool {
        !self.updating_review(thread)
            && !self.machine_turns_stopped(thread)
            && !self.thread_busy(thread)
            && !self.loading_history(thread)
            && !self.captures.has_work_for_thread(thread)
            && !self.turns.has_pending_steer(thread)
            && !self.turns.has_waiting_request(thread)
            && !self.recorded().has_work_beside_a_turn(thread)
            && !self.recorded().task_pending(thread)
    }

    pub(in crate::service) fn wait_request(
        &self,
        wait: &WaitRecord,
        text: &str,
        folder: Option<FolderFingerprint>,
    ) -> Result<SendRequest, RequestOutcome> {
        let Some(saved) = plan(wait) else {
            return SendRequest::to_thread(&wait.thread_id, text);
        };
        if saved.retry.at.is_none() || saved.retry.at != wait.next_at {
            return Err(refused("Check the reset time and choose Retry."));
        }
        let thread = &wait.thread_id;
        let turn = self.recorded().retried_turn(Some(thread), &saved.retry)?;
        if saved.folder != folder {
            return Err(refused("The working folder changed. Check it and choose Retry."));
        }
        if self.retry_plan(thread, &turn, &saved.retry, folder)? != saved {
            return Err(refused("The thread’s settings changed. Check them and choose Retry."));
        }
        if crate::factory::is_auto(&saved.mode)
            && let Some(reason) = self.auto_unavailable(&saved.instance, &saved.cwd, saved.model.as_deref())
        {
            return Err(refused(reason));
        }
        let mut request = SendRequest::to_thread_with_attachments(thread, &turn.message, turn.images, turn.documents)?;
        request.sent_by = self
            .recorded()
            .sent_by(thread, turn.turn)
            .map_err(|error| error_outcome(ErrorCode::StorageError, &error))?;
        request.origin = turn.origin;
        request.retry = Some(saved.retry);
        if let Some(delegate) = &turn.delegate {
            let (cwd, check) = self.check_send_delegate_preflight(Some(thread), None)?;
            if check {
                return Err(refused("Check the delegate’s folder and access, then choose Retry."));
            }
            request.resolved_delegate =
                Some(self.resolve_send_delegate(&crate::service::delegation::DelegateCheck {
                    thread: Some(thread),
                    cwd: &cwd,
                    parent_instance: None,
                    parent_mode: None,
                    delegate: &crate::service::ops::exact_delegate(delegate),
                    folders: None,
                    result: None,
                })?);
        }
        Ok(request)
    }

    pub(in crate::service) fn end_scheduled_retries(&mut self, thread: &str, log: &mut Log) -> Vec<Broadcast> {
        self.load_later_waits(log);
        if !self
            .later
            .live
            .values()
            .any(|wait| wait.retry && wait.thread_id == thread)
        {
            return Vec::new();
        }
        let mut events = Vec::new();
        match self.store.waits(Some(thread)) {
            Ok(waits) => {
                for wait in waits.into_iter().filter(|wait| plan(wait).is_some()) {
                    if let Ok(ended) = self.end_later_wait(wait, "superseded", log) {
                        events.extend(ended);
                    }
                }
            }
            Err(error) => store_failed(log, &error),
        }
        events
    }

    pub(in crate::service) fn retry_not_sent(
        &mut self,
        wait: &WaitRecord,
        message: &str,
        events: &mut Vec<Broadcast>,
        log: &mut Log,
    ) -> bool {
        let Some(saved) = plan(wait) else { return false };
        let thread = &wait.thread_id;
        let Ok(ended) = self.end_later_wait(wait.clone(), "refused", log) else {
            self.later
                .start_retry
                .insert(wait.id.clone(), std::time::Instant::now() + super::START_RETRY);
            return true;
        };
        events.extend(ended);
        if matches!(self.recorded().latest_turn(thread), Ok(Some((turn, ..))) if turn == saved.retry.turn) {
            let note = format!("Lever couldn’t send the message at the reset time. {message}");
            events.extend(self.record().note(thread, saved.retry.turn, "{}", &note, true, log));
        }
        true
    }
}
