use super::Service;
use crowbar_protocol::lever::{DELIVERY_DEADLINE, ResourceBudget, ResourceLimit, TURN_RESUMPTION, TurnTiming};
use serde::Serialize;
use std::fmt::Write as _;

#[derive(Serialize)]
pub(in crate::service) struct WorkLimits {
    #[serde(flatten)]
    timing: TurnTiming,
    #[serde(skip_serializing_if = "Option::is_none")]
    deadline_behavior: Option<&'static str>,
    resumption: &'static str,
    shared_project: Option<SharedBudget>,
}

#[derive(Serialize)]
struct SharedBudget {
    budget: Option<ResourceBudget>,
    cpu_applied: Option<bool>,
    memory_applied: Option<bool>,
    memory_remaining_bytes: Option<u64>,
}

fn status(applied: Option<bool>) -> &'static str {
    match applied {
        Some(true) => "applied",
        Some(false) => "not applied",
        None => "enforcement unknown",
    }
}

impl WorkLimits {
    pub(in crate::service) fn prompt(&self, assigned: bool) -> Option<String> {
        let shared = self.shared_project.as_ref();
        let budget = shared.and_then(|project| project.budget);
        if !assigned && self.timing.deadline.is_none() && budget.unwrap_or_default() == ResourceBudget::default() {
            return None;
        }
        let mut text = self.timing.description();
        if let Some(behavior) = self.deadline_behavior {
            let _ = write!(text, ". {behavior}");
        } else {
            text.push('.');
        }
        if let Some(project) = shared {
            if let Some(budget) = budget {
                let cpu = budget.cpu_label();
                let memory = budget.memory_label();
                let applied = status(project.cpu_applied);
                let memory_applied = status(project.memory_applied);
                let _ = write!(
                    text,
                    " Shared project limits. CPU {cpu} ({applied}, 100% is one core). Memory {memory} ({memory_applied})."
                );
                if let Some(bytes) = project.memory_remaining_bytes {
                    let _ = write!(text, " {} KiB left across the project at dispatch.", bytes / 1024);
                }
            } else {
                text.push_str(" Project limits unknown.");
            }
        } else {
            text.push_str(" No project limits.");
        }
        let _ = write!(text, " {}", self.resumption);
        Some(text)
    }
}

impl Service {
    pub(in crate::service) fn work_limits(&self, thread: &str, turn: u64) -> Result<WorkLimits, String> {
        let timing = self
            .recorded()
            .turn_timing(thread, turn)?
            .ok_or("Could not find this turn.")?;
        let shared_project = self.cgroups.placed_project(thread).map(|id| {
            let budget = self.project_budgets().map(|budgets| budgets.for_project(id));
            let report = self.cgroups.resources_for_thread(thread, id, budget);
            let memory_remaining_bytes = match (budget, report.memory_applied, report.memory_bytes) {
                (
                    Some(ResourceBudget {
                        memory_mib: ResourceLimit::Maximum(mib),
                        ..
                    }),
                    Some(true),
                    Some(current),
                ) => Some((u64::from(mib) << 20).saturating_sub(current)),
                _ => None,
            };
            SharedBudget {
                budget,
                cpu_applied: report.cpu_applied,
                memory_applied: report.memory_applied,
                memory_remaining_bytes,
            }
        });
        Ok(WorkLimits {
            deadline_behavior: timing.deadline.is_some().then_some(DELIVERY_DEADLINE),
            timing,
            resumption: TURN_RESUMPTION,
            shared_project,
        })
    }
}
