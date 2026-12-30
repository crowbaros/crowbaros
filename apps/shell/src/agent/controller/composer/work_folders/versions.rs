use super::{AgentCommand, AgentEffect, Composer, Desk, FocusTarget, FolderAction, FolderPicker, Owner};
use crowbar_protocol::lever::{IntegrationResult, VersionReview, VersionsRequest};

#[derive(Clone, Debug)]
pub(crate) struct VersionPicker {
    pub(crate) thread: String,
    pub(crate) group: String,
    pub(crate) review: Option<Box<VersionReview>>,
    pub(crate) selected: Vec<String>,
    pub(crate) saved: bool,
}

impl VersionPicker {
    pub(super) fn new(thread: String, group: String) -> Self {
        Self {
            thread,
            group,
            review: None,
            selected: Vec::new(),
            saved: false,
        }
    }

    pub(super) fn read(&self) -> VersionsRequest {
        VersionsRequest {
            thread: self.thread.clone(),
            group: self.group.clone(),
            review: None,
            selected: None,
        }
    }

    pub(crate) fn changed(&self) -> bool {
        self.review.as_ref().is_some_and(|review| {
            review.can_choose()
                && review.versions.iter().any(|row| {
                    let chosen = row.alternative.chosen.is_some();
                    chosen != self.selected.contains(&row.task) || chosen && !review.current(row)
                })
        })
    }

    pub(crate) fn chosen(&self) -> Option<&VersionReview> {
        let review = self.review.as_deref()?;
        (review.goal.is_some() && !self.changed() && review.chosen_copies().is_some()).then_some(review)
    }

    pub(super) fn matches(&self, view: &IntegrationResult) -> bool {
        let IntegrationResult::Compared(comparison) = view else {
            return false;
        };
        let Some(review) = self.chosen() else { return false };
        let Some(goal) = &review.goal else { return false };
        comparison
            .goal
            .as_ref()
            .is_some_and(|link| link.thread == goal.thread && link.work() == goal.work())
            && comparison.sources.len() == self.selected.len()
            && comparison.sources.iter().all(|source| {
                let Some(version) = &source.version else { return false };
                version.group == review.group
                    && review.versions.iter().any(|row| {
                        row.task == version.task
                            && source.copy == row.copy.copy_id
                            && source.folder.identity == row.alternative.working_identity
                            && source.folder.path == row.copy.copy_path
                            && source.thread.as_ref() == row.child.as_ref().map(|child| &child.thread)
                            && version.basis == row.alternative.basis
                            && version.decision == row.alternative.decision
                            && Some(&version.chosen) == row.alternative.chosen.as_ref()
                    })
            })
    }

    pub(super) fn accept(&mut self, request: &VersionsRequest, review: &VersionReview) -> bool {
        if !review.answers(request)
            || request.selected.is_some() && self.review.as_ref().is_none_or(|before| !review.updates_choice(before))
        {
            return false;
        }
        self.selected.clear();
        if review.chosen_copies().is_some() {
            self.selected.extend(
                review
                    .versions
                    .iter()
                    .filter(|row| review.current(row))
                    .map(|row| row.task.clone()),
            );
        }
        self.review = Some(Box::new(review.clone()));
        self.saved = request.selected.is_some();
        true
    }

    fn toggle(&mut self, digest: &str, task: String) -> bool {
        if !self.review.as_ref().is_some_and(|review| {
            review.can_choose()
                && review.review == digest
                && review.versions.iter().any(|row| row.task == task && row.can_choose())
        }) {
            return false;
        }
        if self.selected.contains(&task) {
            self.selected.retain(|id| id != &task);
        } else {
            self.selected.push(task);
        }
        self.saved = false;
        true
    }
}

impl Composer {
    pub(in crate::agent::controller) fn version_unavailable(&mut self, state: &super::AgentState) {
        let key = self.active_key(state);
        if let Some(picker) = self.folders.pickers.iter_mut().find(|picker| picker.shown(state, &key)) {
            picker.error =
                Some("This version’s thread is unavailable. Check again. Your choice and copies were kept.".into());
        }
    }

    pub(in crate::agent::controller) fn leave_versions(&mut self, thread: String) {
        self.folders.close(&Owner::Thread(thread));
    }

    pub(super) fn version_action(
        &mut self,
        action: FolderAction,
        shown: Option<FolderPicker>,
        desk: &Desk<'_>,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        let state = &desk.state;
        let Some(parent) = state
            .open_thread_summary()
            .filter(|_| !state.in_side() && !state.list_view())
        else {
            return false;
        };
        let mut picker = if let FolderAction::Compare { thread, group } = &action {
            if shown.is_some() || thread != &parent.thread {
                return false;
            }
            let Some(project) = state
                .tasks()
                .filter(|task| task.group == *group)
                .find_map(|task| task.alternative().map(|version| &version.project))
            else {
                return false;
            };
            let mut picker = FolderPicker::new(Owner::Thread(parent.thread.clone()), project.clone(), None, None);
            picker.versions = Some(VersionPicker::new(thread.clone(), group.clone()));
            picker
        } else if let Some(picker) = shown {
            picker
        } else {
            return false;
        };
        if picker.owner != Owner::Thread(parent.thread.clone())
            || parent.project.as_ref().is_some_and(|id| id != &picker.project)
        {
            return false;
        }
        let Some(versions) = picker.versions.as_mut() else {
            return false;
        };
        let request = match action {
            FolderAction::Compare { .. } | FolderAction::RefreshVersions => versions.read(),
            FolderAction::ToggleVersion { review, task } => {
                if !versions.toggle(&review, task) {
                    return false;
                }
                picker.error = None;
                self.folders.keep(picker);
                effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
                return true;
            }
            FolderAction::SaveVersions { review }
                if versions.changed() && versions.review.as_ref().is_some_and(|r| r.review == review) =>
            {
                VersionsRequest {
                    review: Some(review),
                    selected: Some(versions.selected.clone()),
                    ..versions.read()
                }
            }
            _ => return false,
        };
        picker.managing = true;
        self.folders.next_review = self.folders.next_review.wrapping_add(1);
        let key = self.folders.next_review.to_string();
        picker.request(AgentCommand::Versions { key, request }, effects);
        self.folders.keep(picker);
        effects.push(AgentEffect::Focus(FocusTarget::Surface));
        true
    }
}
