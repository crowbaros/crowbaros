use super::{Confirmation, Service, mcp};
use crowbar_protocol::lever::DecisionReason;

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
}
