use super::super::action_worker::{SkillLookup, SkillRead};
use super::{McpCall, PeerReply, RequestOutcome, Service, mcp_result};
use crate::harness::InstructionChannel;
use serde_json::json;

const UNAVAILABLE: &str = "Choose a personal skill listed for this session.";
const ENDED: &str = "The turn stopped or the session changed. Read the skill from an active turn.";

impl Service {
    pub(super) fn takes_personal_skills(&self, thread: &str) -> bool {
        self.ordinary_slot(thread)
            .and_then(|id| self.instance_config(id))
            .is_some_and(|instance| {
                instance.enabled && crate::factory::describe(instance.kind).instructions != InstructionChannel::Missing
            })
    }

    pub(super) fn read_personal_skill(
        &mut self,
        peer: u64,
        thread: String,
        session: Option<String>,
        is_subagent: bool,
        call: &McpCall<'_>,
    ) -> RequestOutcome {
        let refuse = |reason: &str| RequestOutcome {
            reply: Some(mcp_result(false, reason.into(), None)),
            ..Default::default()
        };
        let Some(session) = session else {
            return refuse(ENDED);
        };
        let Some((turn, subagent)) = self.history_caller(&thread, call.auth, call.session, &session, is_subagent)
        else {
            return refuse(ENDED);
        };
        let Some(name) = call
            .arguments
            .as_object()
            .filter(|args| args.len() == 1)
            .and_then(|args| args.get("name")?.as_str())
        else {
            return refuse("Give just the name of a personal skill.");
        };
        let Some(skill) = self
            .personal_skill(&thread, name)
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
            session,
            turn,
            subagent,
            skill,
        };
        match self.pending_actions.read_skill(lookup) {
            Ok(()) => RequestOutcome::default(),
            Err(reason) => refuse(reason),
        }
    }

    pub(in crate::service) fn finish_personal_skill(&self, read: SkillRead) -> PeerReply {
        let lookup = read.lookup;
        let thread = &lookup.thread;
        let current = self.history_caller(
            thread,
            &lookup.auth,
            &lookup.token,
            &lookup.session,
            lookup.subagent.is_some(),
        );
        let message = if current != Some((lookup.turn, lookup.subagent))
            || self.recorded().follows_brief(thread)
            || self.recorded().being_deleted(thread)
            || !self.takes_personal_skills(thread)
            || self.personal_skill(thread, lookup.skill.path.name()) != Some(&lookup.skill)
        {
            mcp_result(false, ENDED.into(), None)
        } else if let Some(text) = read.text {
            mcp_result(true, json!({"path":lookup.skill.path,"text":text}).to_string(), None)
        } else {
            mcp_result(
                false,
                "Could not read this version of the skill. Check the Agent's home.".into(),
                None,
            )
        };
        PeerReply {
            peer_id: lookup.peer,
            message,
            subscribe: None,
        }
    }
}
