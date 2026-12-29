use super::{Confirmation, Service, mcp};
use crowbar_protocol::lever::DecisionReason;

/// Where the person can answer a question from one of Lever's own tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::service) enum AnswerPlace {
    /// On a paired phone or in the drawer.
    Phone,
    /// In the drawer alone.
    Desktop,
}

impl Service {
    pub(in crate::service) fn bridge_decision_reason(&self, peer: u64) -> DecisionReason {
        match self.mcp.confirmations.get(&peer) {
            Some(Confirmation::Removal(_)) => DecisionReason::RemoveCopies,
            Some(Confirmation::Secret(_)) => DecisionReason::PrivateInput,
            Some(Confirmation::Search(_)) => DecisionReason::Request,
            Some(Confirmation::Thread(_)) => DecisionReason::ChooseThread,
            Some(Confirmation::Note(_)) => DecisionReason::KeepNote,
            Some(Confirmation::Image(_)) => DecisionReason::Image,
            Some(Confirmation::Launch(launch)) if launch.prepares_copy() => DecisionReason::PrepareCopy,
            Some(Confirmation::Launch(_)) => DecisionReason::Launch,
            Some(Confirmation::Project(action)) => action.decision_reason(),
            Some(Confirmation::Action(action)) => match action.tool.as_str() {
                mcp::TOOL_DELEGATE => DecisionReason::Assignment,
                mcp::TOOL_TASK_WORKSPACE => DecisionReason::TaskWorkspace,
                mcp::TOOL_CANCEL_TASK => DecisionReason::CancelTask,
                mcp::TOOL_SET_WAIT => DecisionReason::SetWait,
                mcp::TOOL_END_WAIT => DecisionReason::EndWait,
                mcp::TOOL_MAKE_PROJECT => DecisionReason::Project,
                _ => DecisionReason::Request,
            },
            None => match self.mcp.actions.get(&peer).filter(|action| action.confirming()) {
                Some(action) if action.sends_message() => DecisionReason::SendMessage,
                Some(_) => DecisionReason::StopThread,
                None => DecisionReason::Request,
            },
        }
    }

    /// Where the person can answer the question that the tool call from `peer` waits on.
    /// Only a kind named here as [`AnswerPlace::Phone`] reaches a paired phone, which shows
    /// a request's title, detail and answers and nothing that the drawer adds to them.
    pub(in crate::service) fn answer_place(&self, peer: u64) -> Option<AnswerPlace> {
        let Some(held) = self.mcp.confirmations.get(&peer) else {
            let action = self.mcp.actions.get(&peer)?;
            return action.confirming().then_some(AnswerPlace::Phone);
        };
        Some(match held {
            Confirmation::Removal(_) | Confirmation::Secret(_) | Confirmation::Search(_) | Confirmation::Image(_) => {
                AnswerPlace::Phone
            }
            Confirmation::Launch(launch) if launch.runs_setup() => AnswerPlace::Desktop,
            Confirmation::Launch(_) => AnswerPlace::Phone,
            Confirmation::Thread(_) | Confirmation::Note(_) => AnswerPlace::Desktop,
            Confirmation::Project(action) if action.is_a_phones() => AnswerPlace::Phone,
            Confirmation::Project(_) => AnswerPlace::Desktop,
            Confirmation::Action(action) => match action.tool.as_str() {
                mcp::TOOL_SET_WAIT | mcp::TOOL_END_WAIT | mcp::TOOL_CANCEL_TASK | mcp::TOOL_MAKE_PROJECT => {
                    AnswerPlace::Phone
                }
                _ => AnswerPlace::Desktop,
            },
        })
    }
}
