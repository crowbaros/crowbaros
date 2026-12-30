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
            Some(Stopping) => {
                "Stop unconfirmed. Reconnect with the original pairing. If it was removed, check the assigned machine."
            }
            Some(OutcomeUnknown) => "Local wait closed. Work may still be running on the assigned machine.",
            Some(LocalDecision) => "Answer on the assigned machine. A reply here cannot approve this request.",
            Some(Question) => "Answer on the assigned machine or use fleet decide.",
            Some(Refused) => "Check the folder, target and access on the assigned machine.",
            Some(Done) if self.view.notice().is_some() => "Check the assignment on its own machine.",
            Some(Done) => "Review the answer. Nothing was verified in the local project by this assignment.",
            Some(Stopped) => "The assignment stopped. Check what took effect.",
            Some(Failed | Interrupted) => "Check the assigned thread before trying again.",
            _ => "Reconnect to check the assignment or request Stop.",
        }
    }

    pub fn details(&self) -> Vec<String> {
        let FleetTaskView::Outgoing {
            machine,
            thread,
            goal,
            child,
            check,
            limits,
            ..
        } = &self.view
        else {
            return vec![self.view.details()];
        };
        let mut lines = vec![format!("Goal revision {} on {}", self.revision, self.origin.name)];
        if let Some(goal) = goal {
            lines.push(goal.location());
        }
        if let Some(check) = check {
            lines.push(format!("{} on {}", check.label(), machine.name));
        } else if self.view.status() == Some(FleetTaskState::Done) && self.view.notice().is_none() {
            lines.push("No test command confirmed for this assignment.".into());
        }
        if let Some(text) = &self.excerpt {
            lines.push(format!("Answer from {} · {text}", machine.name));
        }
        lines.push(self.next().into());
        lines.push(format!(
            "{} · {} · {} · {}",
            self.instance,
            self.model,
            self.effort,
            self.access.description()
        ));
        if let Some(limits) = limits {
            lines.push(format!("Target at last contact · {}", limits.status.label()));
        }
        lines.push(format!("Goal owner · {} · {}", self.origin.name, self.origin.id.0));
        lines.push(format!("Assignment owner · {} · {}", machine.name, machine.id.0));
        if let Some(goal) = goal {
            lines.push(format!("Project {} · Goal {}", goal.project, goal.goal));
            lines.push(format!("Linked project {}", goal.place.project));
        }
        lines.push(format!("Offered thread {thread}"));
        if let Some(child) = child {
            lines.push(format!(
                "Child on {} · {} · Turn {}",
                machine.name, child.thread, child.turn
            ));
        }
        lines
    }
}
