use super::{AgentCommand, AgentEffect, Composer, FocusTarget, FolderPicker, Owner, ReviewCopies, VersionPicker};
use crate::agent::controller::{GoalCopies, IntegrationChoice as Choice, StagedGoal};
use crowbar_protocol::lever::{
    CopyComparison, GoalState, GoalWork, IntegrateCopies, IntegrationAction as Action, IntegrationGoal,
    IntegrationNotice, IntegrationReceipt, IntegrationResult as View, ProjectScriptRun, ProjectScriptStatus,
};
use std::sync::Arc;

#[derive(Clone, Default, Debug)]
pub(crate) struct Selection {
    pub(crate) copies: Vec<String>,
    pub(crate) selected: Vec<String>,
    pub(crate) view: Option<Arc<View>>,
    pub(crate) check: Option<Arc<ProjectScriptRun>>,
    pub(crate) needs_review: bool,
    refresh_goal: bool,
    pending_notice: Option<IntegrationNotice>,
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

impl Selection {
    fn saved(&self, point: &str) -> Option<&IntegrationReceipt> {
        match self.view.as_deref()? {
            View::History { receipts, .. } => receipts.iter().find(|receipt| receipt.point == point),
            View::Receipt(receipt) | View::Review { receipt, .. } if receipt.point == point => Some(receipt),
            _ => None,
        }
    }

    fn same_application(&self, receipt: &IntegrationReceipt) -> bool {
        self.saved(&receipt.point).is_none_or(|old| {
            old.destination == receipt.destination
                && match (&old.goal, &receipt.goal) {
                    (None, None) => true,
                    (Some(a), Some(b)) => {
                        a.thread == b.thread
                            && a.goal == b.goal
                            && a.revision == b.revision
                            && a.current_revision <= b.current_revision
                    }
                    _ => false,
                }
        })
    }

    pub(super) fn changed(&mut self) {
        self.needs_review = true;
        self.refresh_goal = true;
    }

    fn matches_notice(&self, notice: &IntegrationNotice) -> bool {
        match notice {
            IntegrationNotice::Run(id) => self.check.as_ref().is_some_and(|run| run.run_id == *id),
            IntegrationNotice::Review(id) => {
                self.check.is_none()
                    && matches!(self.view.as_deref(), Some(View::Review { review_id: Some(saved), .. }) if saved.as_ref() == id)
            }
        }
    }

    fn own_notice(&mut self, pending: Option<&Action>, notice: &IntegrationNotice) -> bool {
        match (pending, notice) {
            (Some(Action::Check { .. }), IntegrationNotice::Run(_))
            | (Some(Action::Review { .. }), IntegrationNotice::Review(_)) => {
                self.pending_notice.get_or_insert_with(|| notice.clone()) == notice
            }
            (None, _) => self.matches_notice(notice),
            _ => false,
        }
    }

    pub(super) fn failed(&mut self, request: &IntegrateCopies, run: Option<&ProjectScriptRun>) {
        if !matches!(request.action, Action::Review { .. } | Action::Check { .. }) {
            *self = Self::default();
            return;
        }
        self.changed();
        self.pending_notice = None;
        let Action::Check {
            point,
            script,
            revision,
        } = &request.action
        else {
            return;
        };
        self.check = run
            .filter(|run| {
                matches!(self.view.as_deref(), Some(View::Review { receipt, revision: shown, .. })
                if receipt.project == request.project && receipt.point == *point && shown == revision
                    && run.project == receipt.project && run.cwd == receipt.destination.path
                    && run.script_id == *script && !run.setup && run.status.finished())
            })
            .cloned()
            .map(Arc::new);
    }

    pub(super) fn accept(&mut self, request: &IntegrateCopies, view: &View, check: Option<&ProjectScriptRun>) -> bool {
        let matches_goal = |goal: Option<&IntegrationGoal>| {
            request
                .goal
                .as_ref()
                .is_none_or(|work| goal.is_some_and(|link| link.work() == *work))
        };
        let valid = match (&request.action, view) {
            (Action::Compare { copies }, View::Compared(comparison)) => {
                matches_goal(comparison.goal.as_deref()) && comparison.sources.iter().map(|s| &s.copy).eq(copies)
            }
            (Action::Preview { selected, .. }, View::Preview(preview)) => {
                matches_goal(preview.goal.as_deref())
                    && matches!(self.view.as_deref(), Some(View::Compared(comparison))
                    if comparison.destination == preview.destination && comparison.goal == preview.goal
                    && comparison.sources.iter().filter(|source| comparison.changes.iter().any(|change|
                        change.copy == source.copy && selected.contains(&change.id))).eq(&preview.sources))
            }
            (Action::Apply { selected, .. }, View::Receipt(receipt)) => {
                receipt.project == request.project
                    && request.goal.as_ref().is_none_or(|work| {
                        receipt
                            .goal
                            .as_ref()
                            .is_some_and(|link| link.goal == work.goal && link.revision == work.expected_revision)
                    })
                    && matches!(self.view.as_deref(), Some(View::Preview(preview))
                        if preview.destination == receipt.destination && preview.sources == receipt.sources)
                    && receipt.selected.len() == selected.len()
                    && receipt.selected.iter().all(|edit| selected.contains(&edit.id))
            }
            (Action::Recover { point, .. }, View::Receipt(receipt)) => {
                receipt.project == request.project
                    && receipt.point == *point
                    && self.same_application(receipt)
                    && request.goal.as_ref().is_none_or(|work| {
                        receipt.goal.as_ref().is_some_and(|link| {
                            link.goal == work.goal && link.current_revision >= work.expected_revision
                        })
                    })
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
                receipt.project == request.project
                    && receipt.point == *point
                    && self.same_application(receipt)
                    && matches_goal(receipt.goal.as_deref())
                    && *verified == receipt.verified(*current, *check_current)
                    && match (&request.action, check) {
                        (Action::Review { .. }, None) => true,
                        (Action::Check { script, revision, .. }, Some(run)) => {
                            run.script_id == *script
                                && (receipt.checked_run(run, revision)
                                    || !*verified
                                        && run.project == request.project
                                        && run.cwd == receipt.destination.path
                                        && !run.setup
                                        && run.status.finished()
                                        && run.status != ProjectScriptStatus::Succeeded)
                        }
                        _ => false,
                    }
            }
            (Action::History { .. }, View::History { receipts, .. }) => {
                receipts.iter().all(|receipt| receipt.project == request.project)
            }
            _ => false,
        };
        if !valid {
            return false;
        }
        self.previous = matches!(view, View::Preview(_)).then(|| self.view.take()).flatten();
        if !matches!(view, View::Preview(_)) {
            self.selected.clear();
        }
        self.view = Some(Arc::new(view.clone()));
        self.check = check.cloned().map(Arc::new);
        let unrelated = self
            .pending_notice
            .take()
            .is_some_and(|notice| !self.matches_notice(&notice));
        self.needs_review = matches!(view, View::Review { .. }) && (self.needs_review || unrelated);
        self.refresh_goal = self.needs_review && (self.refresh_goal || unrelated);
        true
    }
}

impl FolderPicker {
    fn goal_for(&self, action: &Action) -> Option<GoalWork> {
        if matches!(action, Action::History { .. })
            || matches!(action, Action::Review { .. })
                && (self.integration.refresh_goal
                    || !matches!(self.integration.view.as_deref(), Some(View::Review { .. })))
        {
            return None;
        }
        if let Some(versions) = &self.versions {
            return versions.chosen()?.goal.as_ref().map(|goal| goal.work());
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
            Choice::Chosen(digest) => {
                let review = self.versions.as_ref()?.chosen()?;
                if review.review != digest || view.is_some() {
                    return None;
                }
                Action::Compare {
                    copies: review.chosen_copies()?,
                }
            }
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
                let saved = self.integration.saved(&point)?;
                if self
                    .goal
                    .as_ref()
                    .is_some_and(|scope| saved.goal.as_ref().is_none_or(|link| link.goal != scope.work.goal))
                {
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
        notice: Option<&IntegrationNotice>,
        effects: &mut Vec<AgentEffect>,
    ) {
        for picker in &mut self.folders.pickers {
            let pending = match &picker.pending {
                Some(AgentCommand::Integrate { request, .. }) => Some(&request.action),
                _ => None,
            };
            let saved = match picker.integration.view.as_deref() {
                Some(View::Review { receipt, .. }) => Some(receipt),
                _ => match pending {
                    Some(Action::Review { point }) => picker.integration.saved(point),
                    _ => continue,
                },
            };
            if let Some((project, thread)) = owner {
                let conversation = saved
                    .and_then(|receipt| receipt.goal.as_ref().map(|goal| &goal.thread))
                    .or_else(|| match &picker.owner {
                        Owner::Thread(id) if picker.goal.is_some() => Some(id),
                        _ => None,
                    });
                if project != picker.project || conversation.is_some_and(|id| id != thread) {
                    continue;
                }
            }
            if notice.is_some_and(|notice| picker.integration.own_notice(pending, notice)) {
                continue;
            }
            picker.integration.needs_review = true;
            picker.integration.refresh_goal |= owner.is_some();
            effects.push(AgentEffect::NotifyDrawer);
        }
    }

    pub(in crate::agent::controller) fn goal_copies(
        &mut self,
        thread: String,
        scope: StagedGoal,
        choice: GoalCopies,
        effects: &mut Vec<AgentEffect>,
    ) {
        let project = scope.project.clone();
        let mut picker = FolderPicker::new(Owner::Thread(thread), project.clone(), None, None);
        self.folders.next_review = self.folders.next_review.wrapping_add(1);
        let key = self.folders.next_review.to_string();
        let command = match choice {
            GoalCopies::Versions { thread, group } => {
                let versions = VersionPicker::new(thread, group);
                let request = versions.read();
                picker.versions = Some(versions);
                AgentCommand::Versions { key, request }
            }
            GoalCopies::Result(point) => AgentCommand::Integrate {
                key,
                request: Box::new(IntegrateCopies {
                    project,
                    goal: Some(scope.work.clone()),
                    action: Action::Review { point },
                }),
            },
            GoalCopies::Project => AgentCommand::ManageCopies {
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
                if matches!(request.action, Action::Review { .. } | Action::Check { .. }) {
                    picker.integration.needs_review = false;
                    picker.integration.pending_notice = None;
                }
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
