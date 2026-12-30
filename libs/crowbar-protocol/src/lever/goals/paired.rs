use crate::lever::{DelegateAccess, FleetMachine, FleetTaskState, FleetTaskView};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedGoalTask {
    pub origin: FleetMachine,
    pub revision: u64,
    pub view: FleetTaskView,
    pub instance: String,
    pub model: String,
    pub effort: String,
    pub access: DelegateAccess,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
}

impl PairedGoalTask {
    pub fn next(&self) -> &'static str {
        use FleetTaskState::*;
        match self.view.status() {
            Some(Unsent) => "Saved here. Send to the selected machine or stop this goal.",
            Some(Unconfirmed) => "No confirmation. Check the original assignment before sending more work.",
            Some(Stopping) => "Stop unconfirmed. Reconnect to check what took effect.",
            Some(OutcomeUnknown) => "Local wait closed. Work may still be running on the assigned machine.",
            Some(LocalDecision) => "Answer on the assigned machine. A reply here cannot approve this request.",
            Some(Question) => "Answer on the assigned machine or use fleet decide.",
            Some(Refused) => "Check the folder, target and access on the assigned machine.",
            Some(Done) => "Review the answer. Nothing was verified in the local project by this assignment.",
            Some(Stopped) => "The assignment stopped. Check what took effect.",
            Some(Failed | Interrupted) => "Check the assigned thread before trying again.",
            _ => "Reconnect to check the assignment or request Stop.",
        }
    }

    pub fn details(&self) -> Vec<String> {
        let mut lines = vec![
            format!(
                "Goal revision {} · {} · {}",
                self.revision, self.origin.name, self.origin.id.0
            ),
            self.view.details(),
            format!(
                "{} · {} · {} · {}",
                self.instance,
                self.model,
                self.effort,
                self.access.description()
            ),
        ];
        if let FleetTaskView::Outgoing { check, machine, .. } = &self.view {
            if let Some(text) = &self.excerpt {
                lines.push(format!("Answer from {} · {text}", machine.name));
            }
            if check.is_none() && self.view.status() == Some(FleetTaskState::Done) {
                lines.push("No test command confirmed for this assignment.".into());
            }
        }
        lines.push(self.next().into());
        lines
    }
}
