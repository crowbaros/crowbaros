use super::{AssignmentChoices, Proposed};
use crate::service::proposed::Place;
use crate::store::{DelegateGroup, DelegatePlan, RefusedLimit, Replacement, StandingChoice};

pub(super) fn bind(
    request: &mut DelegateGroup,
    members: &[Proposed],
    review: &AssignmentChoices,
    current: &AssignmentChoices,
) {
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
    current.bind_refusals(request, review);
}

impl AssignmentChoices {
    fn bind_refusals(&self, request: &mut DelegateGroup, review: &AssignmentChoices) {
        for index in request.unapproved.keys().copied().collect::<Vec<_>>() {
            let limit = review.refused_limit(request, index, self);
            request.unapproved.insert(index, limit);
        }
    }

    fn linked_limit(&self, request: &DelegateGroup, index: usize) -> Option<(&RefusedLimit, String)> {
        let task = request.assignments[index].replaces_task.as_ref()?;
        let (_, linked) = self
            .evidence
            .limits
            .ordinary
            .iter()
            .find(|(_, limit)| limit.replacement_source() == Some(task))?;
        let mut after = linked.clone();
        self.evidence
            .keep_narrowest_move(&mut after, &request.replacements, &request.assignments);
        Some((linked, after.kept?))
    }

    fn covered_by_retry(&self, request: &DelegateGroup, item: &StandingChoice, kept: &str) -> bool {
        item.task == kept
            || item.retry.is_some() && (request.replacements.contains_key(&item.task) || self.was_replaced(&item.task))
    }

    fn refused_limit(
        &self,
        request: &DelegateGroup,
        index: usize,
        current: &AssignmentChoices,
    ) -> Option<RefusedLimit> {
        let choice = &request.assignments[index];
        let moved = current
            .linked_limit(request, index)
            .map(|(_, kept)| kept)
            .filter(|kept| Some(kept) != choice.replaces_task.as_ref());
        let limits = self.evidence.saved.iter().filter(|item| {
            item.same_role(choice)
                && moved
                    .as_ref()
                    .is_none_or(|kept| !current.covered_by_retry(request, item, kept))
                && request
                    .replacements
                    .get(&item.task)
                    .is_none_or(|next| !item.same_role(&request.assignments[next.index]))
        });
        RefusedLimit::narrowest(limits, choice.replaces_task.as_ref(), |item| {
            (
                item.replaced || current.was_replaced(&item.task),
                request.replacements.contains_key(&item.task),
            )
        })
    }

    fn late_limit(&self, request: &DelegateGroup, index: usize, review: &AssignmentChoices) -> Option<RefusedLimit> {
        let choice = &request.assignments[index];
        let Some((linked, kept)) = self.linked_limit(request, index) else {
            return review.refused_limit(request, index, self);
        };
        let other_limits = self.evidence.saved.iter().filter(|item| {
            !self.covered_by_retry(request, item, &kept)
                && (item.replaced
                    || request.replaces.contains(&item.task)
                    || linked.target.access.exceeds(item.target.access))
                && item.same_role(choice)
                && request.replacements.get(&item.task).is_none_or(|next| !next.in_place)
        });
        RefusedLimit::narrowest(other_limits, choice.replaces_task.as_ref(), |item| {
            (item.replaced, request.replacements.contains_key(&item.task))
        })
    }

    pub(in crate::service::delegation) fn admit_replacements(
        &self,
        request: &mut DelegateGroup,
        plans: &[DelegatePlan],
        reviewed: Option<&AssignmentChoices>,
    ) -> bool {
        let proposed = request.replacements.len();
        request
            .replacements
            .retain(|_, member| !matches!(plans[member.index], DelegatePlan::Refused { .. }));
        request.replaces.retain(|task| request.replacements.contains_key(task));
        if request.replacements.len() != proposed
            && let Some(review) = reviewed
        {
            self.bind_refusals(request, review);
        }
        for (index, plan) in plans.iter().enumerate() {
            if matches!(plan, DelegatePlan::Refused { .. }) {
                if !request.unapproved.contains_key(&index) {
                    let limit = reviewed.and_then(|review| self.late_limit(request, index, review));
                    request.unapproved.insert(index, limit);
                }
                request.retries.remove(&index);
            }
        }
        if !self.check_refused_limits(request, reviewed) {
            return false;
        }
        for limit in request.unapproved.values_mut().flatten() {
            self.evidence.keep_displaced_reader(limit);
            for item in &self.evidence.saved {
                if !item.replaced
                    && Some(&item.task) != limit.kept.as_ref()
                    && item.target == limit.target
                    && let Some(Replacement { index, in_place: false }) = request.replacements.get(&item.task)
                {
                    self.evidence
                        .release_reader(limit, item, request.assignments[*index].replaces_task.as_deref());
                }
            }
            self.evidence
                .keep_narrowest_move(limit, &request.replacements, &request.assignments);
        }
        for (task, limit) in &self.evidence.limits.ordinary {
            if let Some(remaining) = self.evidence.surviving_limit(limit, |id| {
                request.replacements.get(id).map(|replacement| replacement.in_place)
            }) {
                request.replaces.retain(|id| id != task);
                request.replacements.remove(task);
                request.reassigned_limits.push((task.clone(), remaining));
                continue;
            }
            if request.replacements.contains_key(task) {
                continue;
            }
            let mut moved = limit.clone();
            if let Some(source) = self.kept_choice(limit, &request.replaces)
                && !source.replaced
                && let Some(Replacement { index, in_place: false }) = request.replacements.get(&source.task)
                && let Some(reader) = self.remaining_reader(source, &request.replaces)
            {
                moved.kept = Some(reader.task.clone());
                self.evidence
                    .release_reader(&mut moved, source, request.assignments[*index].replaces_task.as_deref());
            }
            self.evidence
                .keep_narrowest_move(&mut moved, &request.replacements, &request.assignments);
            if moved.kept != limit.kept {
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
                if !reviewed.is_some_and(|review| self.same_grant(review, task)) {
                    return false;
                }
                if source.replaced_in_place() {
                    retired.push(index);
                    continue;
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
            let current = self.refused_limit(request, index, self);
            request.unapproved.insert(index, current);
        }
        true
    }

    pub(super) fn reconcile_limits(&self, request: &mut DelegateGroup) {
        for (task, limit) in &self.evidence.limits.ordinary {
            if !request.replaces.contains(task)
                && let Some(source) = limit.replacement_source()
                && let Some(&Replacement { index, in_place: true }) = request.replacements.get(source)
            {
                request
                    .replacements
                    .insert(task.clone(), Replacement { index, in_place: false });
                request.replaces.push(task.clone());
            }
        }
    }
}
