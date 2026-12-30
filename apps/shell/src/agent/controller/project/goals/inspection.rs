use crate::agent::types::CopyResponse;
use crowbar_protocol::lever::{
    GoalApplication, GoalRevision, GoalTask, GoalWork, IntegrateCopies, IntegrationAction, IntegrationResult,
};
use std::fmt::Write;

pub(super) struct Application<'a> {
    pub(super) project: &'a str,
    pub(super) thread: &'a str,
    pub(super) goal: &'a GoalRevision,
    pub(super) saved: &'a GoalApplication,
    pub(super) tasks: &'a [GoalTask],
}

impl Application<'_> {
    pub(super) fn request(&self) -> IntegrateCopies {
        IntegrateCopies {
            project: self.project.to_owned(),
            goal: Some(GoalWork {
                goal: self.goal.goal.clone(),
                expected_revision: self.goal.revision,
            }),
            action: IntegrationAction::Inspect {
                point: self.saved.point.clone(),
            },
        }
    }

    pub(super) fn summary(&self, result: &CopyResponse) -> Option<String> {
        let CopyResponse::Integration { view, check: None } = result else {
            return None;
        };
        let IntegrationResult::Inspection {
            receipt,
            current,
            check_current,
            verified,
        } = view.as_ref()
        else {
            return None;
        };
        let linked = receipt.goal.as_deref()?;
        if receipt.project != self.project
            || receipt.point != self.saved.point
            || linked.thread != self.thread
            || linked.goal != self.goal.goal
            || linked.revision != self.saved.revision
            || linked.current_revision != self.goal.revision
            || linked.state != self.goal.state
            || *verified != receipt.verified(*current, *check_current)
        {
            return None;
        }
        let mut lines = vec![
            receipt.destination_outcome(*current, *check_current).to_owned(),
            receipt.destination.path.clone(),
        ];
        if let Some(check) = &receipt.check {
            let mut label = format!("{} · {}", check.name, check.status.label());
            if let Some(revision) = check.goal_revision {
                let _ = write!(label, " · Goal revision {revision}");
            }
            lines.push(label);
        }
        if !self.tasks.is_empty() {
            lines.extend(
                receipt
                    .sources
                    .iter()
                    .map(|source| format!("From copy {}", source.copy)),
            );
        }
        lines.extend(
            receipt
                .sources
                .iter()
                .filter_map(|source| source.version.as_ref().map(|version| version.label())),
        );
        lines.extend(receipt.other_copy_labels(self.tasks));
        lines.extend(
            receipt
                .proposed_copies(self.tasks)
                .into_iter()
                .map(|copy| format!("Proposed in copy {copy}")),
        );
        Some(lines.join("\n"))
    }
}
