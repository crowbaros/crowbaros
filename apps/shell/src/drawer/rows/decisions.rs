// SPDX-License-Identifier: MIT

use crate::agent::controller::ProjectFormState;
use crowbar_protocol::lever::Decision;
use std::fmt::Write;

pub(crate) fn decision_context(decision: &Decision, projects: &ProjectFormState) -> String {
    let visible = decision.project.as_deref().and_then(|id| projects.get(id));
    let hidden = decision.project.is_some() && projects.received_projects && visible.is_none();
    if hidden || decision.project.is_some() && decision.project_name.is_none() {
        return "Project unavailable".into();
    }
    let mut label = visible.map_or_else(
        || decision.project_label().to_owned(),
        |project| super::project_name(project, &projects.saved),
    );
    if let Some(goal) = &decision.goal {
        if goal.text.is_empty() {
            let _ = write!(label, " · Goal {}", goal.goal);
        } else {
            let _ = write!(label, " · Goal · {} · {}", goal.text, goal.goal);
        }
    }
    label
}

pub(crate) fn decision_origin(decision: &Decision) -> String {
    let link = &decision.link;
    let (kind, id) = link.target.identity();
    format!(
        "{} {} · Turn {} · {kind} {id}",
        decision.origin.label(),
        link.thread,
        link.turn
    )
}

pub(crate) fn decision_title(decision: &Decision) -> String {
    format!("{} · {}", decision.link.target.status(), decision.reason.label())
}
