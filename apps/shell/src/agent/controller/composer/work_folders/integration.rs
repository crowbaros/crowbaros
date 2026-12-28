use super::{
    AgentCommand, AgentEffect, AgentEvent, Composer, CopyResponse, FocusTarget, FolderPicker, Owner, ReviewCopies,
};
use crate::agent::controller::{IntegrationChoice as Choice, StagedGoal};
use crowbar_protocol::lever::{
    CopyComparison, GoalState, GoalWork, IntegrateCopies, IntegrationAction as Action, IntegrationGoal,
    IntegrationResult as View, ProjectScriptRun,
};
use std::sync::Arc;

#[derive(Clone, Default, Debug)]
pub(crate) struct Selection {
    pub(crate) copies: Vec<String>,
    pub(crate) selected: Vec<String>,
    pub(crate) view: Option<Arc<View>>,
    pub(crate) check: Option<Arc<ProjectScriptRun>>,
    pub(crate) needs_review: bool,
    previous: Option<Arc<View>>,
}

fn toggle(items: &mut Vec<String>, id: String, max: usize) -> bool {
    if let Some(index) = items.iter().position(|saved| *saved == id) {
        items.remove(index);
    } else if items.len() < max {
        items.push(id);
    } else {
        return false;
    }
    true
}

impl FolderPicker {
    fn goal_for(&self, action: &Action) -> Option<GoalWork> {
        if matches!(action, Action::History { .. }) {
            return None;
        }
        self.goal.as_ref().map(|scope| scope.work.clone()).or_else(|| {
            match self.integration.view.as_deref()? {
                View::Compared(view) => view.goal.as_deref(),
                View::Preview(view) => view.goal.as_deref(),
                View::Receipt(receipt) | View::Review { receipt, .. } => receipt.goal.as_deref(),
                _ => None,
            }
            .map(IntegrationGoal::work)
        })
    }

    pub(crate) fn integration_status(&self) -> Option<&'static str> {
        let AgentCommand::Integrate { request, .. } = self.pending.as_ref()? else {
            return None;
        };
        Some(match request.action {
            Action::Compare { .. } => "Comparing the copies…",
            Action::Preview { .. } => "Checking the selection…",
            Action::Apply { .. } => "Saving and applying changes…",
            Action::History { .. } | Action::Review { .. } | Action::Inspect { .. } => "Checking saved results…",
            Action::Recover { .. } => "Putting files back…",
            Action::Check { .. } => "Running the check…",
        })
    }

    pub(crate) fn integration_title(&self) -> Option<&'static str> {
        Some(match self.integration.view.as_deref()? {
            View::Compared(_) => "Choose changes",
            View::Preview(_) => "Review selected changes",
            View::Receipt(_) | View::Inspection { .. } => "Saved result",
            View::History { .. } => "Saved results",
            View::Review { .. } => "Check or recover files",
        })
    }

    pub(super) fn hear_integration(&mut self, event: &AgentEvent) -> Result<bool, String> {
        let Some(AgentCommand::Integrate { key, request }) = &self.pending else {
            return Ok(false);
        };
        let result = match event {
            AgentEvent::Disconnected => {
                self.review = None;
                self.integration = Selection::default();
                return Err("Connection lost. Check saved results when Lever reconnects.".into());
            }
            AgentEvent::CopiesChecked { key: seen, result } if seen == key => result,
            _ => return Ok(false),
        };
        let Ok(CopyResponse::Integration { view, check }) = result else {
            let reason = result
                .as_ref()
                .err()
                .cloned()
                .unwrap_or_else(|| "Check the copies again.".into());
            if request.action.changes_files() || matches!(request.action, Action::Preview { .. }) {
                self.review = None;
                self.integration = Selection::default();
            }
            return Err(reason);
        };
        let matches_goal = |goal: Option<&IntegrationGoal>| {
            request
                .goal
                .as_ref()
                .is_none_or(|work| goal.is_some_and(|link| link.work() == *work))
        };
        let valid = match (&request.action, view.as_ref()) {
            (Action::Compare { copies }, View::Compared(comparison)) => {
                matches_goal(comparison.goal.as_deref()) && comparison.sources.iter().map(|s| &s.copy).eq(copies)
            }
            (Action::Preview { selected, .. }, View::Preview(preview)) => {
                matches_goal(preview.goal.as_deref())
                    && matches!(self.integration.view.as_deref(), Some(View::Compared(comparison))
                    if comparison.destination == preview.destination && comparison.goal == preview.goal
                    && comparison.sources.iter().filter(|source| comparison.changes.iter().any(|change|
                        change.copy == source.copy && selected.contains(&change.id))).eq(&preview.sources))
            }
            (Action::Apply { selected, .. }, View::Receipt(receipt)) => {
                receipt.project == self.project
                    && matches_goal(receipt.goal.as_deref())
                    && matches!(self.integration.view.as_deref(), Some(View::Preview(preview))
                        if preview.destination == receipt.destination && preview.sources == receipt.sources)
                    && receipt.selected.len() == selected.len()
                    && receipt.selected.iter().all(|edit| selected.contains(&edit.id))
            }
            (Action::Recover { point, .. }, View::Receipt(receipt)) => {
                receipt.project == self.project && receipt.point == *point && matches_goal(receipt.goal.as_deref())
            }
            (
                Action::Review { point } | Action::Check { point, .. },
                View::Review {
                    receipt,
                    current,
                    check_current,
                    verified,
                    ..
                },
            ) => {
                receipt.project == self.project
                    && receipt.point == *point
                    && matches_goal(receipt.goal.as_deref())
                    && *verified == receipt.verified(*current, *check_current)
                    && match (&request.action, check) {
                        (Action::Review { .. }, None) => true,
                        (Action::Check { script, revision, .. }, Some(run)) => {
                            run.script_id == *script
                                && (receipt.checked_run(run, revision)
                                    || receipt.goal.is_none()
                                        && run.cwd == receipt.destination.path
                                        && run.status != crowbar_protocol::lever::ProjectScriptStatus::Succeeded)
                        }
                        _ => false,
                    }
            }
            (Action::History { .. }, View::History { receipts, .. }) => {
                receipts.iter().all(|receipt| receipt.project == self.project)
            }
            _ => false,
        };
        self.review = None;
        if !valid {
            self.integration = Selection::default();
            return Err("Lever’s result didn’t match this request. Review saved results.".into());
        }
        self.pending = None;
        let selection = &mut self.integration;
        selection.previous = matches!(**view, View::Preview(_))
            .then(|| selection.view.take())
            .flatten();
        if !matches!(**view, View::Preview(_)) {
            selection.selected.clear();
        }
        selection.view = Some(Arc::new((**view).clone()));
        selection.check = check.as_deref().cloned().map(Arc::new);
        selection.needs_review = false;
        Ok(true)
    }

    fn comparison(&self) -> Option<&CopyComparison> {
        match self.integration.view.as_deref()? {
            View::Compared(comparison) => Some(comparison),
            _ => None,
        }
    }

    fn selection_action(&self, choice: Choice) -> Option<Action> {
        if self.integration.needs_review && matches!(choice, Choice::Check { .. } | Choice::Recover { .. }) {
            return None;
        }
        let view = self.integration.view.as_deref();
        let copies = self.integration.copies.clone();
        let selected = self.integration.selected.clone();
        Some(match choice {
            Choice::Compare => {
                let review = self.review.as_ref()?;
                let copies = if matches!(review.target, ReviewCopies::Project { .. }) {
                    copies
                } else if !review.discard {
                    review.copies.iter().map(|row| row.copy.id.clone()).collect()
                } else {
                    return None;
                };
                if copies.is_empty()
                    || copies.len() > 3
                    || copies.iter().any(|id| {
                        !review
                            .copies
                            .iter()
                            .any(|row| &row.copy.id == id && row.copy.project == self.project && row.blocked.is_none())
                    })
                {
                    return None;
                }
                Action::Compare { copies }
            }
            Choice::Preview if self.comparison().is_some() && !selected.is_empty() => {
                Action::Preview { copies, selected }
            }
            Choice::Apply(preview)
                if matches!(view, Some(View::Preview(shown))
                if shown.digest.as_ref() == Some(&preview)) =>
            {
                Action::Apply {
                    copies,
                    selected,
                    preview,
                }
            }
            Choice::History(before)
                if before.is_none() || matches!(view, Some(View::History { before: next, .. }) if next == &before) =>
            {
                Action::History { before }
            }
            Choice::Review(point) => {
                let known = match view? {
                    View::History { receipts, .. } => receipts.iter().any(|receipt| receipt.point == point),
                    View::Receipt(receipt) | View::Review { receipt, .. } => receipt.point == point,
                    _ => false,
                };
                if !known {
                    return None;
                }
                Action::Review { point }
            }
            Choice::Recover { point, preview }
                if matches!(view, Some(View::Review { receipt, recovery, .. })
                if receipt.point == point && recovery.digest.as_ref() == Some(&preview)) =>
            {
                Action::Recover { point, preview }
            }
            Choice::Check {
                point,
                script,
                revision,
            } if matches!(view, Some(View::Review {
                receipt, current: true, checks, revision: shown, ..
            }) if receipt.point == point && *shown == revision && checks.iter().any(|s| s.id == script)
                && receipt.goal.as_ref().is_none_or(|goal| goal.state == GoalState::Open)) =>
            {
                Action::Check {
                    point,
                    script,
                    revision,
                }
            }
            _ => return None,
        })
    }
}

impl Composer {
    pub(in crate::agent::controller) fn invalidate_reviews(
        &mut self,
        owner: Option<(&str, &str)>,
        effects: &mut Vec<AgentEffect>,
    ) {
        for picker in &mut self.folders.pickers {
            if !picker.busy()
                && !picker.integration.needs_review
                && let Some(View::Review { receipt, .. }) = picker.integration.view.as_deref()
                && let Some(goal) = &receipt.goal
                && owner.is_none_or(|(project, thread)| project == picker.project && thread == goal.thread)
            {
                picker.integration.needs_review = true;
                effects.push(AgentEffect::NotifyDrawer);
            }
        }
    }

    pub(in crate::agent::controller) fn goal_copies(
        &mut self,
        thread: String,
        scope: StagedGoal,
        point: Option<String>,
        effects: &mut Vec<AgentEffect>,
    ) {
        let project = scope.project.clone();
        let mut picker = FolderPicker::new(Owner::Thread(thread), project.clone(), None, None);
        self.folders.next_review = self.folders.next_review.wrapping_add(1);
        let key = self.folders.next_review.to_string();
        let command = match point {
            Some(point) => AgentCommand::Integrate {
                key,
                request: Box::new(IntegrateCopies {
                    project,
                    goal: Some(scope.work.clone()),
                    action: Action::Review { point },
                }),
            },
            None => AgentCommand::ManageCopies {
                key,
                target: ReviewCopies::Project { project, before: None },
                confirmation: None,
            },
        };
        picker.goal = Some(scope);
        picker.managing = true;
        picker.request(command, effects);
        self.folders.keep(picker);
        effects.push(AgentEffect::Focus(FocusTarget::Surface));
    }

    pub(super) fn integrate(
        &mut self,
        choice: Choice,
        shown: Option<FolderPicker>,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        let Some(mut picker) = shown.filter(|picker| picker.managing) else {
            return false;
        };
        picker.error = None;
        match choice {
            Choice::Copy(id) => {
                let Some(review) = &picker.review else { return false };
                if !matches!(review.target, ReviewCopies::Project { .. })
                    || !review
                        .copies
                        .iter()
                        .any(|row| row.copy.id == id && row.blocked.is_none())
                    || !toggle(&mut picker.integration.copies, id, 3)
                {
                    return false;
                }
            }
            Choice::Keep(id) => {
                if !picker.comparison().is_some_and(|view| {
                    view.changes
                        .iter()
                        .any(|change| change.id == id && change.blocked.is_none())
                }) || !toggle(&mut picker.integration.selected, id, 64)
                {
                    return false;
                }
            }
            Choice::Reselect if picker.integration.previous.is_some() => {
                picker.integration.view = picker.integration.previous.take();
                effects.push(AgentEffect::Focus(FocusTarget::Surface));
            }
            choice => {
                let Some(action) = picker.selection_action(choice) else {
                    return false;
                };
                if let Action::Compare { copies } = &action {
                    picker.integration.copies.clone_from(copies);
                }
                self.folders.next_review = self.folders.next_review.wrapping_add(1);
                let request = IntegrateCopies {
                    project: picker.project.clone(),
                    goal: picker.goal_for(&action),
                    action,
                };
                picker.request(
                    AgentCommand::Integrate {
                        key: self.folders.next_review.to_string(),
                        request: Box::new(request),
                    },
                    effects,
                );
                effects.push(AgentEffect::Focus(FocusTarget::Surface));
            }
        }
        self.folders.keep(picker);
        effects.push(AgentEffect::NotifyDrawer);
        true
    }
}
