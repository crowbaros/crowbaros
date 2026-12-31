use super::super::RequestSender;
use super::super::decode::{MainCaller, MainProof};
use super::super::thread_access::acts_freely;
use super::super::turns::TurnDispatch;
use super::{ErrorCode, HarnessKey, McpCall, RequestOutcome, Service, error_outcome};
use crowbar_protocol::lever::{AccessMode, WriteScope};

pub(super) const STALE: &str = "This action requires the live main session and its current access.";

impl MainCaller {
    pub(super) fn live_main_mode(&self, service: &Service, thread: &str) -> Option<String> {
        if !self.valid(service, thread)
            || service.history_caller(thread, &self.auth, &self.token, &self.session, false) != Some((self.turn, None))
            || service.recorded().agent_history_access(thread, thread).is_none()
        {
            return None;
        }
        let active = service.turns.working_turn(thread)?;
        let slot = service.ordinary_slot(thread)?;
        let meta = service.recorded().meta(thread).ok()??;
        let session = &self.session;
        (meta.mode == active.mode
            && service.thread_harness(thread)?.session_current_mode(session) == Some(meta.mode.as_str())
            && !service.session_disputed(slot, session)
            && !service.session_owned_or_loading_elsewhere(slot, thread, session)
            && service.task_session_available(slot, thread, session))
        .then_some(meta.mode)
    }

    fn verified_mode(&self, service: &Service, thread: &str) -> Option<String> {
        let peer = match self.proof {
            MainProof::Call { process, .. } => process?,
            MainProof::Queued(process) => process,
        };
        if !matches!(service.classify_sender(Some(peer)), RequestSender::Thread(owner) if owner == thread)
            || crate::sys::start_time(peer.pid) != peer.start_time
            || !service.allows_machine_turns(thread)
            || service.session_change_pending(thread)
        {
            return None;
        }
        let mode = self.live_main_mode(service, thread)?;
        let harness = service.thread_harness(thread)?;
        let instance = service.instance_config(service.ordinary_slot(thread)?)?;
        if instance.kind.configured_access() != harness.bridge_requires_confirmation().is_some()
            || instance.kind.configured_access()
                && !service
                    .recorded()
                    .source_access(thread, &service.turns.working_turn(thread)?.cwd)
                    .ok()?
        {
            return None;
        }
        Some(mode)
    }

    pub(in super::super) fn queued(&self) -> bool {
        matches!(self.proof, MainProof::Queued(_))
    }

    pub(in super::super) fn asks_before_parent(&self, service: &Service, side: &str) -> bool {
        !self.queued()
            && !matches!(service.recorded().meta(side), Ok(Some(meta)) if {
                let mode = service.access_now(side, &meta.mode);
                acts_freely(&mode) || service.in_auto(side, &mode)
            })
    }

    pub(in super::super) fn reaches_parent(&self, service: &Service, side: &str, parent: &str) -> bool {
        let record = service.recorded();
        let Ok(Some(link)) = record.side_link(side) else {
            return false;
        };
        if link.parent != parent {
            return false;
        }
        if !self.queued() {
            return !link.independent && self.verified_mode(service, side).is_some();
        }
        !record.being_deleted(side) && matches!(record.turn_state(side, self.turn), Ok(Some(_)))
    }

    pub(in super::super) fn action_mode(&self, service: &Service, thread: &str) -> Option<String> {
        let mode = self.verified_mode(service, thread)?;
        let harness = service.thread_harness(thread)?;
        if harness.is_planning() {
            return None;
        }
        match mode.as_str() {
            "ask-first" | "accept-edits" | "auto" | "full-access"
                if harness.bridge_requires_confirmation().is_none() =>
            {
                Some(mode)
            }
            _ if AccessMode::parse(&mode).is_some_and(|m| m.writes != WriteScope::ReadOnly)
                && harness.bridge_requires_confirmation() == Some(!acts_freely(&mode)) =>
            {
                Some(mode)
            }
            _ => None,
        }
    }

    pub(in super::super) fn bind_queue(&mut self, service: &Service, thread: &str, parent: Option<&str>) -> bool {
        let current = |caller: &Self| match parent {
            Some(parent) => caller.reaches_parent(service, thread, parent),
            None => caller.action_mode(service, thread).is_some(),
        };
        let Some(harness) = service.thread_harness(thread) else {
            return false;
        };
        let (Some(pid), Some(started)) = (harness.pid(), harness.start_time()) else {
            return false;
        };
        if !matches!(self.proof, MainProof::Call { .. }) || !current(self) {
            return false;
        }
        self.proof = MainProof::Queued(crate::channel::PeerProcess {
            pid,
            start_time: Some(started),
        });
        current(self)
    }

    pub(in super::super) fn valid(&self, service: &Service, thread: &str) -> bool {
        (service.offers_main_tools(thread)
            || service.limited_giver(thread) && self.limited_bridge_ready(service, thread))
            && self.current(service, thread)
    }

    fn limited_bridge_ready(&self, service: &Service, thread: &str) -> bool {
        !self.token.is_empty()
            && service
                .thread_harness(thread)
                .is_some_and(|h| h.task_calls_ready() == std::task::Poll::Ready(true))
    }

    pub(in crate::service) fn system_copy_valid(&self, service: &Service, thread: &str) -> bool {
        matches!(self.proof, MainProof::Call { .. })
            && service.limited_tools(thread) == crate::mcp::SYSTEM_COPY_TOOLS
            && self.limited_bridge_ready(service, thread)
            && self.current(service, thread)
    }

    pub(super) fn discussion_valid(&self, service: &Service, thread: &str) -> bool {
        matches!(self.proof, MainProof::Call { .. })
            && (service.offers_main_tools(thread)
                || service.collaborator(thread) && self.limited_bridge_ready(service, thread))
            && self.current(service, thread)
    }

    fn current(&self, service: &Service, thread: &str) -> bool {
        let Some(HarnessKey::Thread(owner)) = service.mcp.authenticate(&self.auth) else {
            return false;
        };
        if owner != thread {
            return false;
        }
        let Some(harness) = service.thread_harness(thread) else {
            return false;
        };
        if (harness.bridge_requires_confirmation().is_some() || !self.token.is_empty())
            && service.mcp.thread_for_session_token(&self.token) != Some(thread)
        {
            return false;
        }
        let Some(active) = service.turns.working_turn(thread) else {
            return false;
        };
        let slot = service.slot_instance_id(&HarnessKey::Thread(thread.to_string()));
        let record = service.recorded();
        let Ok(Some(parent)) = record.meta(thread) else {
            return false;
        };
        let session_id = match &active.dispatch {
            TurnDispatch::PromptInFlight { session_id } => session_id,
            TurnDispatch::HarnessStarted {
                session_id,
                report_from: Some(source),
                ..
            } => {
                let Some(request) = harness.reporting_request() else {
                    return false;
                };
                if request.turn != *source
                    || request.cwd != active.cwd
                    || request.mode != active.mode
                    || parent.mode != request.mode
                    || harness.session_current_mode(session_id) != Some(&request.mode)
                    || service.session_change_pending(thread)
                    || !service.project_settings_current(request.revision)
                    || !matches!(record.side_parent(thread), Ok(None))
                    || !matches!(
                        record.turn_state(thread, *source),
                        Ok(Some(crowbar_protocol::lever::TurnState::Done))
                    )
                {
                    return false;
                }
                session_id
            }
            _ => return false,
        };
        self.turn == active.turn
            && !active.unsaved
            && active.stop_asked.is_none()
            && !record.stop_pending(Some(thread))
            && !record.being_deleted(thread)
            && !record.stop_stands(thread)
            && !parent.has_pending_move()
            && matches!(record.archived(thread), Ok(false))
            && parent.working_turn == Some(self.turn)
            && slot.as_ref() == Some(&parent.harness_instance)
            && parent.session_instance == slot
            && parent.cwd == active.cwd
            && parent.harness_session_id.as_ref() == Some(&self.session)
            && session_id == &self.session
            && match &self.proof {
                MainProof::Call { evidence, .. } => harness.task_call_current(session_id, evidence),
                MainProof::Queued(process) => {
                    harness.pid() == Some(process.pid) && harness.start_time() == process.start_time
                }
            }
            && !harness.is_subagent_session(session_id)
            && harness.session_for_thread(thread) == Some(session_id.as_str())
            && harness.thread_for_session(session_id) == Some(thread)
    }
}

impl Service {
    /// The refusal for a call [`Self::claim_main_call`] did not accept.
    pub(super) fn not_main(&self, thread: &str, otherwise: &str) -> RequestOutcome {
        if self.turns.harness_turn(thread).is_some() {
            let Some(request) = self
                .thread_harness(thread)
                .and_then(crate::harness::Harness::reporting_request)
            else {
                return error_outcome(ErrorCode::Unauthorized, crate::mcp::UNVERIFIED_REPORT);
            };
            if !self.project_settings_current(request.revision) {
                return error_outcome(
                    ErrorCode::Unauthorized,
                    "Lever can’t confirm the settings that applied when this background work started. Check Lever Settings and ask the person to continue if blocked.",
                );
            }
        }
        let unknown = self
            .thread_harness(thread)
            .and_then(crate::harness::Harness::callers_unknown);
        error_outcome(ErrorCode::Unauthorized, unknown.unwrap_or(otherwise))
    }

    pub(super) fn claim_main_call(
        &mut self,
        thread: &str,
        call: &McpCall<'_>,
        confirmed: Option<u64>,
    ) -> Option<Box<MainCaller>> {
        let harness = self.thread_harness_mut(thread)?;
        let Some(evidence) = call.meta_session.filter(|id| !id.is_empty()) else {
            harness.caller_not_named();
            return None;
        };
        if confirmed.is_none()
            && !harness.claim_task_call(evidence, call.tool, call.arguments, !call.session.is_empty())
        {
            return None;
        }
        let session = harness.session_for_thread(thread).map(str::to_owned)?;
        let turn = self.recorded().working_turn_number(thread)?;
        let caller = Box::new(MainCaller {
            proof: MainProof::Call {
                process: self.peers.request_process(),
                evidence: evidence.into(),
            },
            turn,
            session,
            auth: call.auth.into(),
            token: call.session.into(),
            arrived: std::time::Instant::now(),
        });
        let valid = if crate::mcp::SYSTEM_COPY_TOOLS.contains(&call.tool)
            && self.limited_tools(thread) == crate::mcp::SYSTEM_COPY_TOOLS
        {
            confirmed.is_none() && caller.system_copy_valid(self, thread)
        } else if crate::mcp::DISCUSSION_TOOLS.contains(&call.tool) {
            confirmed.is_none() && caller.discussion_valid(self, thread)
        } else {
            caller.valid(self, thread)
        };
        if confirmed.is_some_and(|number| number != turn) || !valid {
            return None;
        }
        Some(caller)
    }
}

pub(in super::super) struct Source {
    pub(super) thread: String,
    pub(super) caller: Box<MainCaller>,
    pub(super) identity: Option<crate::project::FolderFingerprint>,
    pub(super) cwd: String,
    pub(super) mode: String,
}

impl Source {
    pub(super) fn in_auto(&self, service: &Service) -> bool {
        service.in_auto(&self.thread, &self.mode)
            && self.caller.action_mode(service, &self.thread).as_ref() == Some(&self.mode)
    }

    pub(super) fn can_integrate(&self, service: &Service) -> bool {
        match self.needs_approval(service) {
            Ok(false) => acts_freely(&self.mode),
            Ok(true) => self.in_auto(service),
            Err(_) => false,
        }
    }

    pub(super) fn needs_approval(&self, service: &Service) -> Result<bool, RequestOutcome> {
        let stale = || error_outcome(ErrorCode::Unauthorized, STALE);
        let thread = &self.thread;
        let active = service.turns.working_turn(thread).ok_or_else(stale)?;
        let harness = service.thread_harness(thread).ok_or_else(stale)?;
        if active.cwd != self.cwd || self.caller.live_main_mode(service, thread).as_ref() != Some(&self.mode) {
            return Err(stale());
        }
        if self.identity.is_none()
            && harness.session_process_cwd().is_none()
            && service
                .recorded()
                .stored_project(thread, &self.cwd)
                .map_err(|error| error_outcome(error.code(), "Could not verify the calling project."))?
                .is_some()
        {
            return Err(error_outcome(
                ErrorCode::Refused,
                "The calling session started before its project folder was checked. Try again in the next turn.",
            ));
        }
        let access = AccessMode::parse(&self.mode);
        if self.mode == "plan" || harness.is_planning() || access.is_some_and(|m| m.writes == WriteScope::ReadOnly) {
            return Err(error_outcome(
                ErrorCode::InvalidMode,
                "Plan and read-only sessions cannot launch threads or change or run project actions.",
            ));
        }
        match self.mode.as_str() {
            "ask-first" | "accept-edits" | "auto" => Ok(true),
            "full-access" => Ok(harness.bridge_requires_confirmation() == Some(true)),
            mode if acts_freely(mode) && harness.bridge_requires_confirmation() == Some(false) => Ok(false),
            _ if access.is_some() => Ok(true),
            _ => Err(stale()),
        }
    }
}

impl Service {
    pub(super) fn main_source(&mut self, thread: String, call: &McpCall<'_>) -> Option<Source> {
        let caller = self.claim_main_call(&thread, call, None)?;
        let active = self.turns.working_turn(&thread)?;
        Some(Source {
            identity: self.session_catalog_folder(&thread),
            thread,
            caller,
            cwd: active.cwd.clone(),
            mode: active.mode.clone(),
        })
    }
}
