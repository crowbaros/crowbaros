use super::super::decode::MainCaller;
use super::super::turns::TurnDispatch;
use super::{HarnessKey, McpCall, Service};

impl MainCaller {
    pub(in super::super) fn valid(&self, service: &Service, thread: &str) -> bool {
        let Some(HarnessKey::Thread(owner)) = service.mcp.authenticate(&self.auth) else {
            return false;
        };
        if owner != thread || !service.offers_main_tools(thread) {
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
        let TurnDispatch::PromptInFlight { session_id } = &active.dispatch else {
            return false;
        };
        let slot = service.slot_instance_id(&HarnessKey::Thread(thread.to_string()));
        let record = service.recorded();
        let Ok(Some(parent)) = record.meta(thread) else {
            return false;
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
            && parent.harness_instance == slot
            && parent.session_instance == slot
            && parent.cwd == active.cwd
            && parent.harness_session_id.as_ref() == Some(&self.session)
            && session_id == &self.session
            && harness.review_call_current(session_id, &self.evidence)
            && !harness.is_subagent_session(session_id)
            && harness.session_for_thread(thread) == Some(session_id.as_str())
            && harness.thread_for_session(session_id) == Some(thread)
    }
}

impl Service {
    pub(super) fn claim_main_call(
        &mut self,
        thread: &str,
        call: &McpCall<'_>,
        confirmed: Option<u64>,
    ) -> Option<Box<MainCaller>> {
        let evidence = call.meta_session?;
        let harness = self.thread_harness_mut(thread)?;
        if confirmed.is_none()
            && !harness.claim_review_call(evidence, call.tool, call.arguments, !call.session.is_empty())
        {
            return None;
        }
        let session = harness.session_for_thread(thread).map(str::to_owned)?;
        let turn = self.recorded().working_turn_number(thread)?;
        let caller = Box::new(MainCaller {
            turn,
            session,
            evidence: evidence.into(),
            auth: call.auth.into(),
            token: call.session.into(),
        });
        if confirmed.is_some_and(|number| number != turn) || !caller.valid(self, thread) {
            return None;
        }
        Some(caller)
    }
}
