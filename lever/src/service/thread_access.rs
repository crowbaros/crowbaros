use super::Service;
use super::decode::MainCaller;
use super::instances::{ProjectScope, ScopeCheck, ScopeStart, VerifiedScope};
use super::wire::{ReplyFrame, RequestOutcome, error_outcome, mcp_result, thread_receipt};
use crate::harness::{FULL_ACCESS, Harness};
use crate::project::FolderFingerprint;
use crate::store::{QueuedFolder, ThreadMeta};
use crate::wayland::AllowanceCheck;
use crowbar_protocol::lever::ErrorCode;
use crowbar_protocol::lever::{AccessMode, HarnessInstanceConfig, HarnessKind, InstanceState, WriteScope, same_access};
use std::task::Poll;
use std::time::{Duration, Instant};

const SCOPE_RETRY_DELAY: Duration = Duration::from_millis(25);
const SCOPE_RETRY_BUDGET: Duration = Duration::from_secs(10);

pub(super) fn unavailable() -> RequestOutcome {
    error_outcome(
        ErrorCode::Unauthorized,
        "Choose another independent thread in this project. Check the project and folder in the drawer.",
    )
}

pub(super) fn stale() -> RequestOutcome {
    error_outcome(
        ErrorCode::Refused,
        "The caller, destination or permissions changed. Check the thread and try again.",
    )
}

pub(super) fn waits_for_person() -> RequestOutcome {
    error_outcome(
        ErrorCode::Refused,
        "This thread waits for the person. Its last turn did not finish, and messages are queued behind it. Ask the person to go on there first.",
    )
}

fn uncovered() -> RequestOutcome {
    error_outcome(
        ErrorCode::Refused,
        "Fulcrum could not confirm that this thread covers the destination’s root and share allowances.",
    )
}

pub(super) fn parent_unavailable() -> RequestOutcome {
    error_outcome(
        ErrorCode::Working,
        "The parent can’t take a message right now. The message was not sent. Check the parent and try again.",
    )
}

pub(super) fn parent_stopped() -> RequestOutcome {
    error_outcome(
        ErrorCode::Refused,
        "The person stopped the parent. It takes no messages until they write there. The message was not sent.",
    )
}

pub(super) fn checking_instances() -> RequestOutcome {
    error_outcome(
        ErrorCode::Working,
        "Lever is still checking harness sign-in. Try again shortly.",
    )
}

pub(super) fn checking_instances_timed_out() -> RequestOutcome {
    error_outcome(
        ErrorCode::Working,
        "Lever did not finish checking harness sign-in in time. Try again.",
    )
}

pub(super) enum InstanceReadiness {
    Ready,
    Checking,
    Unavailable(RequestOutcome),
}

pub(super) enum PermissionError {
    Unavailable,
    AskPerson,
    Other(RequestOutcome),
}

pub(super) fn live_mode(service: &Service, thread: &str, meta: &ThreadMeta) -> bool {
    live_session(service, thread, meta) && !service.thread_harness(thread).is_some_and(Harness::is_planning)
}

pub(super) fn live_session(service: &Service, thread: &str, meta: &ThreadMeta) -> bool {
    checked_live_session(service, thread, meta).unwrap_or(false)
}

pub(super) fn checked_live_session(service: &Service, thread: &str, meta: &ThreadMeta) -> Result<bool, String> {
    let Some(harness) = service.thread_harness(thread) else {
        return Ok(meta.working_turn.is_none());
    };
    let Some(instance) = service.task_slot(thread) else {
        return Ok(false);
    };
    if instance != meta.harness_instance {
        return Ok(false);
    }
    let Some(sid) = harness.session_for_thread(thread) else {
        return Ok(meta.working_turn.is_none());
    };
    Ok(meta.harness_session_id.as_deref() == Some(sid)
        && meta.session_instance.as_ref() == Some(&meta.harness_instance)
        && harness.thread_for_session(sid) == Some(thread)
        && !harness.is_subagent_session(sid)
        && harness.session_current_mode(sid) == Some(meta.mode.as_str())
        && !service.session_disputed(instance, sid)
        && !service.session_owned_or_loading_elsewhere(instance, thread, sid)
        && service.check_task_session(instance, thread, sid)?)
}

pub(super) fn writable_mode(mode: &str) -> bool {
    matches!(mode, "ask-first" | "accept-edits" | "auto" | "full-access")
        || AccessMode::parse(mode).is_some_and(|mode| mode.writes != WriteScope::ReadOnly)
}

pub(super) fn writable_turn(service: &Service, thread: &str, turn: u64) -> Option<String> {
    let recorded = service.recorded();
    let meta = recorded.meta(thread).ok()??;
    (writable_mode(&meta.mode)
        && recorded.read_only_thread(thread).ok()?.is_none()
        && !recorded.being_deleted(thread)
        && !service.session_change_pending(thread)
        && meta.working_turn == Some(turn)
        && recorded.working_mode(thread, turn)? == meta.mode
        && live_mode(service, thread, &meta))
    .then_some(meta.mode)
}

pub(super) fn acts_freely(mode: &str) -> bool {
    same_access(mode, FULL_ACCESS)
}

pub(super) fn has_full_access(kind: HarnessKind, mode: &str) -> bool {
    acts_freely(mode) && kind.configured_access() == AccessMode::parse(mode).is_some()
}

pub(super) fn has_auto(kind: HarnessKind, mode: &str) -> bool {
    crate::factory::auto_mode(kind) == Some(mode)
}

pub(super) fn auto_covers(kind: HarnessKind, mode: &str) -> bool {
    match crate::factory::auto_mode(kind) {
        Some(auto) => within(mode, auto),
        None => matches!(mode, "plan" | "ask-first"),
    }
}

impl Service {
    pub(super) fn in_auto(&self, thread: &str, mode: &str) -> bool {
        self.ordinary_slot(thread)
            .and_then(|slot| self.instance_config(slot))
            .is_some_and(|source| has_auto(source.kind, mode))
    }
}

pub(super) fn within(mode: &str, current: &str) -> bool {
    match (AccessMode::parse(mode), AccessMode::parse(current)) {
        (Some(next), Some(prior)) => next.within(prior),
        (None, None) => match current {
            "plan" => mode == "plan",
            "ask-first" => matches!(mode, "plan" | "ask-first"),
            "accept-edits" | "auto" => mode == current || matches!(mode, "plan" | "ask-first"),
            "full-access" => crowbar_protocol::lever::canonical_mode_name(mode).is_some(),
            _ => false,
        },
        _ => false,
    }
}

#[derive(Clone)]
pub(super) struct ThreadPermit {
    pub(super) owner: String,
    pub(super) caller: Box<MainCaller>,
    pub(super) mode: String,
    pub(super) target: String,
    pub(super) link: String,
    pub(super) scope: ProjectScope,
    pub(super) asks: bool,
    pub(super) uncovered: bool,
    pub(super) instance: HarnessInstanceConfig,
    pub(super) alias: Option<String>,
    pub(super) send: bool,
    pub(super) sent_input: Option<crate::store::NoteInput>,
    pub(super) verified: Option<VerifiedScope>,
    pub(super) session: Option<String>,
    pub(super) message: Option<String>,
    pub(super) target_mode: String,
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
    pub(super) live_model: Option<String>,
    pub(super) live_effort: Option<String>,
}

impl ThreadPermit {
    pub(super) fn to_idle_launch(&self, service: &Service) -> bool {
        let record = service.recorded();
        let Ok(Some(meta)) = record.meta(&self.target) else {
            return false;
        };
        meta.latest_turn.is_none()
            && meta.harness_session_id.is_none()
            && meta.harness_instance == self.instance.id
            && within(&self.target_mode, &meta.mode)
            && record
                .pending_launch_folder(&self.target, &meta.cwd, &self.instance.id, &meta.mode)
                .is_ok_and(|folder| folder.is_some_and(|folder| folder.access_matches))
    }

    pub(super) fn expected_model(&self) -> Option<&str> {
        self.model.as_deref().or(self.live_model.as_deref())
    }

    pub(super) fn accepts_model(&self, model: Option<&str>) -> bool {
        model == self.model.as_deref() || model == self.expected_model()
    }

    pub(super) fn expected_effort(&self) -> Option<&str> {
        self.effort.as_deref().or_else(|| {
            self.live_effort
                .as_deref()
                .filter(|_| self.expected_model() == self.live_model.as_deref())
        })
    }

    pub(super) fn to_parent(&self) -> bool {
        self.scope.project.is_none()
    }

    pub(super) fn waits_for_parent(&self) -> bool {
        self.to_parent() && self.caller.queued()
    }

    pub(super) fn side_to_tell(&self, service: &Service) -> Option<(String, u64)> {
        let (side, turn) = (&self.owner, self.caller.turn);
        let told = self.waits_for_parent()
            && !service.recorded().being_deleted(side)
            && matches!(service.recorded().turn_state(side, turn), Ok(Some(_)));
        told.then(|| (side.clone(), turn))
    }

    fn caller_current(&self, service: &Service) -> bool {
        if self.to_parent() {
            self.caller.reaches_parent(service, &self.owner, &self.target)
        } else {
            self.caller.action_mode(service, &self.owner).as_ref() == Some(&self.mode)
        }
    }

    fn not_covered(&mut self) -> PermissionError {
        if self.to_parent() {
            self.uncovered = true;
            PermissionError::AskPerson
        } else {
            PermissionError::Other(uncovered())
        }
    }

    pub(super) fn bind_queue(&mut self, service: &Service) -> bool {
        let parent = self.to_parent().then_some(self.target.as_str());
        self.caller.bind_queue(service, &self.owner, parent)
    }

    pub(super) fn folder(&self, service: &Service) -> Option<FolderFingerprint> {
        let checked = FolderFingerprint::checked(&self.verified.as_ref()?.destination);
        let in_project = self.scope.in_copy()
            || !self.to_parent()
            || service
                .recorded()
                .stored_project(&self.target, &self.scope.destination)
                .is_ok_and(|project| project.is_some());
        in_project.then_some(checked)
    }

    pub(super) fn receipt(&self, reply: &ReplyFrame) -> ReplyFrame {
        let queued = if self.to_parent() {
            "It reaches the parent when its current turn ends. It is dropped if the person stops this Side or the parent, or Lever restarts first. If it can’t be delivered for another reason, a note in this Side says so."
        } else {
            "Lever drops this message if the calling turn ends before delivery."
        };
        thread_receipt(reply, &self.link, queued)
    }

    pub(super) fn steered(&self, turn: u64) -> ReplyFrame {
        let value = serde_json::json!({
            "thread_id": self.target, "link": self.link, "delivered": "steered", "turn": turn, "state": "working"
        });
        mcp_result(true, value.to_string(), None)
    }

    pub(super) fn can_report(&self, service: &Service) -> bool {
        if !self.caller_current(service) {
            return false;
        }
        let current = if self.waits_for_parent() {
            self.scope.queued_copies_match(service, &self.owner, &self.target)
        } else {
            service.project_scope(&self.owner, &self.target).as_ref() == Some(&self.scope)
        };
        current
            && self
                .verified
                .as_ref()
                .is_none_or(|check| check.matches(service, &self.owner, &self.target, &self.scope))
    }

    pub(super) fn base_current(&self, service: &Service) -> bool {
        let record = service.recorded();
        self.can_report(service)
            && record.message_notes_visible(&self.target, self.sent_input)
            && (self.waits_for_parent() && !self.scope.in_copy()
                || service.project_settings_current(self.scope.revision))
            && service.instance_config(&self.instance.id) == Some(&self.instance)
            && !record.being_deleted(&self.target)
            && !record.stop_pending(Some(&self.target))
            && record.read_only_thread(&self.target).is_ok_and(|r| r.is_none())
            && service.limited_slot(&self.target).is_none()
            && !service.session_change_pending(&self.target)
            && service.pending_share_alias(&self.target) == self.alias
            && (self.to_parent()
                || service
                    .delegation_settings()
                    .is_some_and(|settings| !settings.disabled.contains(&self.instance.id)))
            && (!self.send || service.allows_machine_turns(&self.target))
    }

    pub(super) fn instance_readiness(&self, service: &Service) -> InstanceReadiness {
        if !self.send {
            return InstanceReadiness::Ready;
        }
        if !self.instance.enabled {
            return InstanceReadiness::Unavailable(error_outcome(
                ErrorCode::InstanceOff,
                "This harness is switched off. Enable it in Lever Settings and try again.",
            ));
        }
        if service.any_free_models_stale_for(&self.instance.id) {
            return InstanceReadiness::Unavailable(error_outcome(
                ErrorCode::Working,
                "The harness settings are changing. Try again shortly.",
            ));
        }
        if service.checking_instances() {
            return InstanceReadiness::Checking;
        }
        match service
            .instance_status(&self.instance)
            .state
            .for_work(self.instance.kind)
        {
            InstanceState::CheckingSignIn => InstanceReadiness::Checking,
            InstanceState::SignInUnknown => {
                InstanceReadiness::Unavailable(error_outcome(ErrorCode::Refused, crate::probe::SIGN_IN_UNKNOWN))
            }
            InstanceState::Ready | InstanceState::SignedIn => InstanceReadiness::Ready,
            InstanceState::NotSignedIn => InstanceReadiness::Unavailable(error_outcome(
                ErrorCode::Refused,
                "This harness is not signed in. Sign in through Lever Settings and try again.",
            )),
            InstanceState::Locked => InstanceReadiness::Unavailable(error_outcome(
                ErrorCode::Locked,
                "This harness is locked until the keyring is unlocked. Unlock it and try again.",
            )),
            InstanceState::Off => InstanceReadiness::Unavailable(error_outcome(
                ErrorCode::InstanceOff,
                "This harness is switched off. Enable it in Lever Settings and try again.",
            )),
            InstanceState::NotInstalled => InstanceReadiness::Unavailable(error_outcome(
                ErrorCode::NotInstalled,
                "This harness is not installed. Check Lever Settings or list_harnesses.",
            )),
            InstanceState::UnsupportedVersion => InstanceReadiness::Unavailable(error_outcome(
                ErrorCode::UnsupportedVersion,
                "This harness is an unsupported version. Check Lever Settings or list_harnesses.",
            )),
        }
    }

    pub(super) fn accepts_queue(
        &self,
        service: &Service,
        meta: &ThreadMeta,
        queued: &crate::store::QueuedRecord,
    ) -> bool {
        if self.verified.is_none() {
            return false;
        }
        let folder = self.folder(service);
        let same_folder = match (service.recorded().queued_folder(&queued.id), &folder) {
            (Ok(None), None) => true,
            (Ok(Some(QueuedFolder::Checked(saved))), Some(folder)) => saved == *folder,
            _ => false,
        };
        same_folder
            && (!crate::factory::describe(self.instance.kind).models_follow_cwd
                || folder.is_none_or(|folder| {
                    service.automatic_folder_matches(&self.target, &self.instance.id, &meta.cwd, folder, Some(folder))
                }))
            && self.accepts_target(service, meta)
            && self.session == meta.harness_session_id
            && self.model == meta.model
            && self.effort == meta.effort
            && self.accepts_model(
                service
                    .model_for_message(&self.instance.id, &meta.cwd, None, meta.model.clone())
                    .as_deref(),
            )
            && queued.requires_caller
            && self.message.as_ref() == Some(&queued.text)
            && !queued.from_person
            && !queued.from_surface
            && !queued.had_shares
            && queued.documents.is_empty()
            && queued.images.is_empty()
    }

    pub(super) fn accepts_target(&self, service: &Service, meta: &ThreadMeta) -> bool {
        if self.to_parent() && !within(&self.mode, &service.access_now(&self.target, &meta.mode)) {
            return false;
        }
        self.session
            .as_ref()
            .is_none_or(|session| meta.harness_session_id.as_ref() == Some(session))
            && meta.harness_instance == self.instance.id
            && meta.cwd == self.scope.destination
            && (!self.instance.kind.configured_access()
                || service
                    .recorded()
                    .source_access(&self.target, &meta.cwd)
                    .unwrap_or(false))
            && !meta.needs_history
            && !meta.has_pending_move()
            && meta.mode == self.target_mode
            && self
                .model
                .as_ref()
                .is_none_or(|model| meta.model.as_ref() == Some(model))
            && self
                .effort
                .as_ref()
                .is_none_or(|effort| meta.effort.as_ref() == Some(effort))
            && if self.to_parent() {
                live_session(service, &self.target, meta)
            } else {
                live_mode(service, &self.target, meta)
            }
            && service.thread_harness(&self.target).is_none_or(|harness| {
                harness.session_for_thread(&self.target).is_none_or(|session| {
                    self.expected_model()
                        .is_none_or(|model| harness.session_current_model(session) == Some(model))
                        && self.expected_effort().is_none_or(|effort| {
                            harness.session_effort(session).is_some_and(|selector| {
                                selector.current == effort && (effort.is_empty() || selector.offers(effort))
                            })
                        })
                })
            })
    }
}

#[derive(Default)]
pub(super) struct PermissionCheck {
    folders: Option<ScopeCheck>,
    probe_gen: Option<(u64, u64)>,
    retry_at: Option<Instant>,
    retry_deadline: Option<Instant>,
    waiting_for_instances: bool,
    waited_for_instances: bool,
    allowances: Option<AllowanceCheck>,
}

impl PermissionCheck {
    pub(super) fn started(&self) -> bool {
        self.folders.is_some() || self.waiting_for_instances || self.retry_at.is_some()
    }

    pub(super) fn waiting_for_instances(&self) -> bool {
        self.waiting_for_instances
    }

    pub(super) fn take_waited_for_instances(&mut self) -> bool {
        std::mem::take(&mut self.waited_for_instances)
    }

    pub(super) fn take_allowances(&mut self) -> Option<AllowanceCheck> {
        self.allowances.take()
    }

    pub(super) fn cancel(&mut self, service: &mut Service) {
        if let Some(check) = self.allowances.take() {
            service.cancel_thread_allowances(check);
        }
    }

    fn probe_changed(&self, service: &Service) -> bool {
        self.probe_gen
            .is_some_and(|recorded| recorded != service.instance_probe_generation())
    }

    pub(super) fn wait(&self, service: &Service) -> Option<Duration> {
        if self.probe_changed(service) {
            Some(Duration::ZERO)
        } else if let Some(check) = &self.allowances {
            Some(service.thread_allowance_wait(check))
        } else if self.waiting_for_instances {
            (!service.checking_instances()).then_some(Duration::ZERO)
        } else if let Some(at) = self.retry_at {
            if service.has_scope_check_room() {
                Some(Duration::ZERO)
            } else {
                Some(at.saturating_duration_since(Instant::now()))
            }
        } else if self.folders.as_ref().is_some_and(|check| check.get().is_none()) {
            None
        } else {
            Some(Duration::ZERO)
        }
    }

    fn check_readiness(&mut self, service: &mut Service, permit: &ThreadPermit) -> Poll<Result<(), RequestOutcome>> {
        match permit.instance_readiness(service) {
            InstanceReadiness::Ready => Poll::Ready(Ok(())),
            InstanceReadiness::Checking => {
                self.cancel(service);
                self.folders = None;
                self.probe_gen = None;
                self.retry_at = None;
                self.retry_deadline = None;
                self.waiting_for_instances = true;
                self.waited_for_instances = true;
                Poll::Pending
            }
            InstanceReadiness::Unavailable(err) => Poll::Ready(Err(err)),
        }
    }

    pub(super) fn poll(
        &mut self,
        service: &mut Service,
        permit: &mut ThreadPermit,
    ) -> Poll<Result<(), PermissionError>> {
        let outcome = self.poll_inner(service, permit);
        if matches!(outcome, Poll::Ready(Err(_))) {
            self.cancel(service);
        }
        outcome
    }

    fn poll_inner(&mut self, service: &mut Service, permit: &mut ThreadPermit) -> Poll<Result<(), PermissionError>> {
        if !permit.base_current(service) {
            return Poll::Ready(Err(PermissionError::Other(stale())));
        }
        if self.probe_changed(service) {
            self.cancel(service);
            self.folders = None;
            self.probe_gen = None;
            self.retry_at = None;
            self.retry_deadline = None;
        }
        if self.wait(service) != Some(Duration::ZERO) {
            return Poll::Pending;
        }
        self.waiting_for_instances = false;
        self.retry_at = None;
        if self.folders.is_none() {
            let probe_gen = permit.send.then(|| service.instance_probe_generation());
            match service.check_scope(&permit.scope, &permit.owner, &permit.target) {
                ScopeStart::Started(check) => {
                    self.folders = Some(check);
                    self.probe_gen = probe_gen;
                    self.retry_deadline = None;
                    return Poll::Pending;
                }
                ScopeStart::Busy(err) => {
                    let now = Instant::now();
                    let deadline = *self.retry_deadline.get_or_insert(now + SCOPE_RETRY_BUDGET);
                    if now >= deadline {
                        self.retry_deadline = None;
                        return Poll::Ready(Err(PermissionError::Other(err)));
                    }
                    self.retry_at = Some((now + SCOPE_RETRY_DELAY).min(deadline));
                    return Poll::Pending;
                }
                ScopeStart::Failed(err) => {
                    self.retry_deadline = None;
                    return Poll::Ready(Err(PermissionError::Other(err)));
                }
            }
        }
        let Some(result) = self.folders.as_ref().and_then(|check| check.get()) else {
            return Poll::Pending;
        };
        let verified = result.as_ref().ok_or(PermissionError::Unavailable)?;
        if permit.verified.as_ref().is_some_and(|initial| initial != verified)
            || !verified.matches(service, &permit.owner, &permit.target, &permit.scope)
            || (!permit.to_parent() || permit.scope.in_copy()) && !verified.permits(&permit.instance.id)
        {
            return Poll::Ready(Err(PermissionError::Unavailable));
        }
        permit.verified.get_or_insert_with(|| verified.clone());
        if !permit.base_current(service) {
            return Poll::Ready(Err(PermissionError::Other(stale())));
        }
        if permit.asks && (!permit.to_parent() || permit.uncovered || permit.caller.queued()) {
            return self.finish(service, permit);
        }
        let Some(check) = &self.allowances else {
            match self.check_readiness(service, permit) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Ok(())) => {}
                Poll::Ready(Err(err)) => return Poll::Ready(Err(PermissionError::Other(err))),
            }
            self.allowances = match service.check_thread_allowances(&permit.owner, &permit.target) {
                None => return Poll::Ready(Err(permit.not_covered())),
                check => check,
            };
            return Poll::Pending;
        };
        let allowed = std::task::ready!(service.poll_thread_allowances(check));
        self.allowances = None;
        if !allowed {
            return Poll::Ready(Err(permit.not_covered()));
        }
        self.finish(service, permit)
    }

    fn finish(&mut self, service: &mut Service, permit: &ThreadPermit) -> Poll<Result<(), PermissionError>> {
        if !permit.base_current(service) {
            return Poll::Ready(Err(PermissionError::Other(stale())));
        }
        if permit.to_parent() && !permit.asks && permit.caller.asks_before_parent(service, &permit.owner) {
            return Poll::Ready(Err(PermissionError::AskPerson));
        }
        match self.check_readiness(service, permit) {
            Poll::Pending => return Poll::Pending,
            Poll::Ready(Ok(())) => {}
            Poll::Ready(Err(err)) => return Poll::Ready(Err(PermissionError::Other(err))),
        }
        if permit.send
            && !permit.instance.sensitive_env.is_empty()
            && service.resolve_harness_config(&permit.instance.id).is_err()
        {
            return Poll::Ready(Err(PermissionError::Other(uncovered())));
        }
        Poll::Ready(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::within;

    #[test]
    fn a_mode_must_be_known_comparable_and_no_wider() {
        for (new, prior) in [
            ("plan", "ask-first"),
            ("ask-first", "accept-edits"),
            ("ask-first", "auto"),
            ("accept-edits", "full-access"),
            ("auto", "full-access"),
            ("workspace-write+no-tmp", "workspace-write"),
            ("read-only", "workspace-write"),
            ("workspace-write", "unrestricted"),
        ] {
            assert!(within(new, prior));
            assert!(within(new, new));
            assert!(!within(prior, new));
        }
        for (new, prior) in [
            ("configured", "configured"),
            ("accept-edits", "auto"),
            ("auto", "accept-edits"),
            ("ask-first", "read-only"),
            ("unrestricted", "full-access"),
            ("workspace-write+network", "workspace-write"),
            ("workspace-write+automatic", "workspace-write"),
            ("workspace-write", "workspace-write+no-tmpdir"),
            ("workspace-write+never", "workspace-write"),
        ] {
            assert!(!within(new, prior));
        }
    }
}
