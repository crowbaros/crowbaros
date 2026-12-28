use super::super::ProjectPanel;
use super::{AgentCommand, AgentEffect, GoalsPanel, ProjectFormState};
use crate::agent::types::CopyResponse;
use crowbar_protocol::lever::{GoalWork, IntegrateCopies, IntegrationAction, IntegrationResult};
use std::fmt::Write;

impl GoalsPanel {
    pub(super) fn cancel_inspection(&mut self, effects: &mut Vec<AgentEffect>) {
        if let Some(key) = self.inspection.take() {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::CancelIntegration(key)));
        }
        self.destination = None;
    }

    pub(super) fn inspect(&mut self, effects: &mut Vec<AgentEffect>) {
        self.cancel_inspection(effects);
        let Some(goal) = self.current().filter(|_| self.can_change() && self.edit.is_none()) else {
            return;
        };
        let Some(saved) = self
            .status
            .get(&goal.goal)
            .and_then(|status| status.integration.as_ref())
        else {
            return;
        };
        let request = IntegrateCopies {
            project: self.project.clone(),
            goal: Some(GoalWork {
                goal: goal.goal.clone(),
                expected_revision: goal.revision,
            }),
            action: IntegrationAction::Inspect {
                point: saved.point.clone(),
            },
        };
        self.serial = self.serial.wrapping_add(1);
        let key = format!("goal-result-{}-{}", self.session, self.serial);
        self.inspection = Some(key.clone());
        self.destination = Some("Checking the destination…".into());
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::Integrate {
            key,
            request: Box::new(request),
        }));
    }

    fn summary(&self, result: &CopyResponse) -> Option<String> {
        let goal = self.current()?;
        let saved = self.status.get(&goal.goal)?.integration.as_ref()?;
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
            || receipt.point != saved.point
            || linked.thread != self.thread
            || linked.goal != goal.goal
            || linked.revision != saved.revision
            || linked.current_revision != goal.revision
            || linked.state != goal.state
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
        Some(lines.join("\n"))
    }
}

impl ProjectFormState {
    pub(in crate::agent::controller) fn goal_files_edited(&mut self, effects: &mut Vec<AgentEffect>) {
        if let ProjectPanel::Goals(panel) = &mut self.panel
            && panel.destination.is_some()
        {
            panel.cancel_inspection(effects);
            panel.destination = Some("Review the result to check the current files.".into());
            effects.push(AgentEffect::NotifyDrawer);
        }
    }

    pub(in crate::agent::controller) fn goal_inspected(
        &mut self,
        key: &str,
        result: Result<CopyResponse, String>,
        effects: &mut Vec<AgentEffect>,
    ) {
        if let ProjectPanel::Goals(panel) = &mut self.panel
            && panel.inspection.as_deref() == Some(key)
        {
            panel.inspection = None;
            panel.destination = Some(
                result
                    .ok()
                    .and_then(|result| panel.summary(&result))
                    .unwrap_or_else(|| "Couldn’t verify the destination. Review the saved result.".into()),
            );
            effects.push(AgentEffect::NotifyDrawer);
        }
    }
}
