use super::{AssignmentChoices, Proposed};
use crate::service::proposed::Place;
use crate::store::{DelegateGroup, DelegatePlan, RefusedLimit, Replacement, StandingChoice};

pub(super) fn bind(request: &mut DelegateGroup, members: &[Proposed], review: &AssignmentChoices) {
    for (index, member) in members.iter().enumerate() {
        let choice = &request.assignments[index];
        let Some(task) = &choice.replaces_task else { continue };
        let Some(place) = member.place() else { continue };
        if request.retries.contains_key(&index) {
            continue;
        }
        let chain = review.evidence.retry_chain(task);
        let in_place = chain
            .first()
            .is_some_and(|source| !source.system_copy && *place != Place::SystemCopy && source.same_role(choice));
        for source in chain {
            request.replaces.push(source.task.clone());
            request
                .replacements
                .insert(source.task.clone(), Replacement { index, in_place });
        }
    }
    for index in request.unapproved.keys().copied().collect::<Vec<_>>() {
        let limit = review.refused_limit(request, index);
        request.unapproved.insert(index, limit);
    }
}

impl AssignmentChoices {
    fn refused_limit(&self, request: &DelegateGroup, index: usize) -> Option<RefusedLimit> {
        let choice = &request.assignments[index];
        let limits = self.evidence.saved.iter().filter(|item| {
            !item.system_copy
                && item.remote.is_none()
                && !item.replaced_in_place()
                && item.target.access.limited()
                && item.same_role(choice)
                && request
                    .replacements
                    .get(&item.task)
                    .is_none_or(|next| !item.same_role(&request.assignments[next.index]))
        });
        let access = limits.clone().map(|item| item.target.access).reduce(super::narrower)?;
        let limit = limits
            .filter(|item| item.target.access == access)
            .min_by_key(|item| (item.replaced, Some(&item.task) != choice.replaces_task.as_ref()))?;
        Some(RefusedLimit {
            target: limit.target.clone(),
            kept: Some(limit.task.clone()),
            requested: choice.replaces_task.clone(),
        })
    }

    pub(in crate::service::delegation) fn admit_replacements(
        &self,
        request: &mut DelegateGroup,
        plans: &[DelegatePlan],
        reviewed: Option<&AssignmentChoices>,
    ) -> bool {
        for (index, plan) in plans.iter().enumerate() {
            if matches!(plan, DelegatePlan::Refused { .. }) {
                if !request.unapproved.contains_key(&index) {
                    let displaced = reviewed
                        .and_then(|review| review.refused_limit(request, index))
                        .filter(|limit| {
                            self.evidence.saved.iter().any(|item| {
                                Some(&item.task) == limit.kept.as_ref()
                                    && (item.replaced || request.replaces.contains(&item.task))
                            })
                        });
                    request.unapproved.insert(index, displaced);
                }
                request.retries.remove(&index);
            }
        }
        request.replaces.retain(|task| {
            let Some(&Replacement { index, in_place }) = request.replacements.get(task) else {
                return true;
            };
            let Some(held) = request.unapproved.get_mut(&index) else {
                return true;
            };
            if in_place
                && request.assignments[index].replaces_task.as_ref() == Some(task)
                && let Some(source) = self.evidence.saved.iter().find(|choice| &choice.task == task)
                && source.target.access.limited()
                && held
                    .as_ref()
                    .is_none_or(|limit| limit.target.access.exceeds(source.target.access))
                && !request.evidence.as_ref().is_some_and(|confirmed| {
                    confirmed
                        .limits
                        .ordinary
                        .iter()
                        .any(|(_, limit)| limit.kept.as_ref() == Some(task))
                })
            {
                *held = Some(RefusedLimit {
                    target: source.target.clone(),
                    kept: Some(task.clone()),
                    requested: request.assignments[index].replaces_task.clone(),
                });
            }
            false
        });
        request
            .replacements
            .retain(|_, member| !request.unapproved.contains_key(&member.index));
        if !self.check_refused_limits(request, reviewed) {
            return false;
        }
        for (task, limit) in &self.evidence.limits.ordinary {
            if let Some(own) = self.evidence.surviving_limit(limit, |id| {
                request
                    .replacements
                    .get(id)
                    .is_some_and(|replacement| replacement.in_place)
            }) {
                request.replaces.retain(|id| id != task);
                request.replacements.remove(task);
                request.reassigned_limits.push((task.clone(), own));
            } else if let Some(source) = self.kept_choice(limit, &request.replaces)
                && !source.replaced
                && let Some(Replacement { in_place: false, .. }) = request.replacements.get(&source.task)
                && let Some(reader) = self.remaining_reader(source, &request.replaces)
            {
                let mut moved = limit.clone();
                moved.kept = Some(reader.task.clone());
                request.reassigned_limits.push((task.clone(), moved));
            }
        }
        request
            .unapproved
            .values()
            .flatten()
            .chain(request.reassigned_limits.iter().map(|(_, limit)| limit))
            .all(|limit| {
                limit
                    .kept
                    .as_deref()
                    .and_then(|task| self.evidence.limit_source(task))
                    .is_some_and(|source| source.supports_limit(&limit.target))
            })
    }

    fn remaining_reader(&self, source: &StandingChoice, replaces: &[String]) -> Option<&StandingChoice> {
        self.evidence.saved.iter().find(|choice| {
            !choice.replaced
                && !choice.system_copy
                && choice.remote.is_none()
                && !replaces.contains(&choice.task)
                && choice.target == source.target
        })
    }

    pub(super) fn check_refused_limits(
        &self,
        request: &mut DelegateGroup,
        reviewed: Option<&AssignmentChoices>,
    ) -> bool {
        let mut retired = Vec::new();
        for (&index, held) in &mut request.unapproved {
            let Some(task) = held.as_mut().and_then(|limit| limit.kept.as_mut()) else {
                continue;
            };
            let Some(source) = self.evidence.saved.iter().find(|choice| &choice.task == task) else {
                return false;
            };
            if source.replaced {
                if source.replaced_in_place() {
                    if !reviewed.is_some_and(|review| self.same_grant(review, task)) {
                        return false;
                    }
                    retired.push(index);
                    continue;
                }
                if !reviewed.is_some_and(|review| review.was_replaced(task))
                    && self
                        .evidence
                        .saved
                        .iter()
                        .any(|choice| !choice.replaced && request.replaces.contains(&choice.task))
                {
                    return false;
                }
                if !source.system_copy
                    && let Some(reader) = self.remaining_reader(source, &request.replaces)
                {
                    task.clone_from(&reader.task);
                }
            } else if !source.system_copy
                && request.replaces.contains(task)
                && matches!(
                    request.replacements.get(task),
                    Some(Replacement { in_place: false, .. })
                )
                && let Some(reader) = self.remaining_reader(source, &request.replaces)
            {
                task.clone_from(&reader.task);
            }
        }
        for index in retired {
            let current = self.refused_limit(request, index);
            request.unapproved.insert(index, current);
        }
        true
    }

    pub(super) fn reconcile_limits(&self, request: &mut DelegateGroup) {
        for (task, limit) in &self.evidence.limits.ordinary {
            if !request.replaces.contains(task)
                && let Some(choice) = self.kept_choice(limit, &request.replaces)
                && let Some(&Replacement { index, in_place: true }) = request.replacements.get(&choice.task)
            {
                request
                    .replacements
                    .insert(task.clone(), Replacement { index, in_place: false });
                request.replaces.push(task.clone());
            }
        }
    }
}
