use super::super::action_worker::{SkillLookup, SkillRead};
use super::{McpCall, PeerReply, RequestOutcome, Service, mcp_result};
use crate::harness::InstructionChannel;
use crate::mcp::skills;

const UNAVAILABLE: &str = "Choose a personal skill listed for this session.";
const MAIN_SESSION: &str = "Only the main session that received the personal skill list can read it.";
const ENDED: &str = "The turn stopped or the session changed. Read the skill from an active turn.";

impl Service {
    pub(super) fn takes_personal_skills(&self, thread: &str) -> bool {
        self.ordinary_slot(thread)
            .and_then(|id| self.instance_config(id))
            .is_some_and(|instance| {
                instance.enabled && crate::factory::describe(instance.kind).instructions != InstructionChannel::Missing
            })
    }

    pub(super) fn read_personal_skill(&mut self, peer: u64, thread: String, call: &McpCall<'_>) -> RequestOutcome {
        let refuse = |reason: &str| RequestOutcome {
            reply: Some(mcp_result(false, reason.into(), None)),
            ..Default::default()
        };
        if call.meta_session.is_none()
            || self.recorded().follows_brief(&thread)
            || self.recorded().being_deleted(&thread)
        {
            return refuse(MAIN_SESSION);
        }
        let Ok((session, turn, None)) = self.request_caller(&thread, call) else {
            return refuse(MAIN_SESSION);
        };
        let Some((name, offset)) = skills::arguments(call.arguments) else {
            return refuse("Give a personal skill name and, to continue, its next byte offset.");
        };
        let Some(skill) = self
            .personal_skill(&thread, session, name)
            .filter(|_| self.takes_personal_skills(&thread))
            .cloned()
        else {
            return refuse(UNAVAILABLE);
        };
        let lookup = SkillLookup {
            peer,
            thread,
            auth: call.auth.into(),
            token: call.session.into(),
            session: session.into(),
            turn,
            skill,
            offset,
        };
        match self.pending_actions.read_skill(lookup) {
            Ok(()) => RequestOutcome::default(),
            Err(reason) => refuse(reason),
        }
    }

    pub(in crate::service) fn finish_personal_skill(&self, read: SkillRead) -> PeerReply {
        let lookup = read.lookup;
        let thread = &lookup.thread;
        let current = self.history_caller(thread, &lookup.auth, &lookup.token, &lookup.session, false);
        let message = if current != Some((lookup.turn, None))
            || self.recorded().follows_brief(thread)
            || self.recorded().being_deleted(thread)
            || !self.takes_personal_skills(thread)
            || self.personal_skill(thread, &lookup.session, lookup.skill.path.name()) != Some(&lookup.skill)
        {
            mcp_result(false, ENDED.into(), None)
        } else {
            match read.page {
                Ok(page) => mcp_result(true, page, None),
                Err(reason) => mcp_result(false, reason.into(), None),
            }
        };
        PeerReply {
            peer_id: lookup.peer,
            message,
            subscribe: None,
        }
    }
}
