mod replacements;

use super::super::proposed::{AssignmentChoices, Given, Place, Proposed};
use super::super::wire::RequestOutcome;
use super::{Service, refused, storage};
use crate::store::{DelegateGroup, RefusedLimit, StandingChoice};
use crowbar_protocol::lever::{Assignment, DelegateAccess, LaunchWorkspace, SavedChoice, SavedMember, TurnDelegate};
use std::collections::BTreeMap;

pub(super) fn in_system_copy(choice: &Assignment, shown: Option<&Place>) -> bool {
    matches!(choice.workspace, Some(LaunchWorkspace::SystemCopy {})) || shown == Some(&Place::SystemCopy)
}

#[derive(Default)]
pub(super) struct ChosenTargets<'a> {
    limits: &'a [TurnDelegate],
    ordinary_limits: &'a [(String, RefusedLimit)],
    standing: &'a [StandingChoice],
    effective: &'a [StandingChoice],
}

impl AssignmentChoices {
    pub(in crate::service) fn review(&self) -> Box<AssignmentChoices> {
        Box::new(self.clone())
    }

    fn was_replaced(&self, id: &str) -> bool {
        self.evidence.saved.iter().any(|item| item.task == id && item.replaced)
    }

    pub(super) fn same_grant(&self, review: &AssignmentChoices, id: &str) -> bool {
        let current = self.evidence.saved.iter().find(|item| item.task == id);
        let earlier = review.evidence.saved.iter().find(|item| item.task == id);
        current.zip(earlier).is_some_and(|(a, b)| a.same_grant(b))
    }

    pub(super) fn covers_card(&self, review: &AssignmentChoices, request: &DelegateGroup, replaces: &[String]) -> bool {
        let unrelated = |item: &StandingChoice| {
            item.parent_turn < self.evidence.source
                && review.evidence.saved.is_empty()
                && !request.is_outgoing()
                && !request.assignments.iter().any(|choice| {
                    item.target
                        .matches_assignment(&choice.instance, &choice.model, &choice.effort)
                })
        };
        self.matches_review(review, replaces)
            && (self.evidence.parent_mode == review.evidence.parent_mode
                || request.assignments.iter().all(|choice| choice.replaces_task.is_none()))
            && self
                .evidence
                .saved
                .iter()
                .all(|item| review.evidence.saved.iter().any(|seen| seen.same_authority(item)) || unrelated(item))
    }

    pub(in crate::service) fn matches_review(&self, review: &AssignmentChoices, replaces: &[String]) -> bool {
        self.evidence.source == review.evidence.source
            && self.evidence.current == review.evidence.current
            && self.evidence.limits.report == review.evidence.limits.report
            && review.pending.covers(&self.pending)
            && review.evidence.limits.ordinary.iter().all(|entry| {
                entry.1.replacement_source().is_none_or(|task| !replaces.contains(task))
                    || self.evidence.limits.ordinary.contains(entry)
            })
            && replaces.iter().all(|id| {
                self.same_grant(review, id)
                    || self.evidence.limits.ordinary.iter().any(|entry| {
                        &entry.0 == id
                            && self.matches_limit(review, entry)
                            && entry.1.replacement_source().is_some_and(|task| replaces.contains(task))
                    })
            })
    }

    fn matches_limit(&self, review: &AssignmentChoices, (id, current): &(String, RefusedLimit)) -> bool {
        let Some((_, seen)) = review.evidence.limits.ordinary.iter().find(|(task, _)| task == id) else {
            return true;
        };
        if seen == current {
            return true;
        }
        let replacement_in_place = |task: &String| {
            self.evidence
                .saved
                .iter()
                .find(|item| &item.task == task && item.replaced)
                .map(StandingChoice::replaced_in_place)
        };
        seen.kept.as_ref().is_some_and(|task| self.same_grant(review, task))
            && (current.transferred_from(seen)
                || self
                    .evidence
                    .surviving_limit(seen, replacement_in_place)
                    .is_some_and(|next| next.same_source(current)))
    }

    fn kept_choice(&self, limit: &RefusedLimit, replaces: &[String]) -> Option<&StandingChoice> {
        let kept = limit.kept.as_ref()?;
        self.evidence
            .saved
            .iter()
            .find(|choice| &choice.task == kept && replaces.contains(kept) && choice.supports_limit(&limit.target))
    }

    pub(super) fn targets(&self) -> ChosenTargets<'_> {
        let limits = match &self.evidence.current {
            Some((_, target)) => std::slice::from_ref(target.as_ref()),
            None => self.evidence.limits.report.as_slice(),
        };
        ChosenTargets {
            limits,
            ordinary_limits: &self.evidence.limits.ordinary,
            standing: &self.evidence.saved,
            effective: &self.effective,
        }
    }
}

fn narrower(one: DelegateAccess, other: DelegateAccess) -> DelegateAccess {
    if one.exceeds(other) { other } else { one }
}

impl ChosenTargets<'_> {
    pub(super) fn access(
        &self,
        request: &DelegateGroup,
        index: usize,
        place: Option<&Place>,
    ) -> Option<DelegateAccess> {
        let choice = &request.assignments[index];
        let source = self.effective.iter().find(|item| {
            choice.replaces_task.as_ref() == Some(&item.task)
                && item.system_copy == in_system_copy(choice, place)
                && item.same_role(choice)
        });
        let copy_retry = source.is_some_and(|item| item.system_copy && matches_retry(request, item, index, None));
        let applies = |item: &StandingChoice| source.is_none_or(|next| item.applies_to(next));
        let same_role = |target: &TurnDelegate| {
            target.saved.as_ref().is_some_and(|saved| {
                saved.members.iter().any(|member| {
                    choice.role.as_ref() == Some(&member.role)
                        && member.target.matches(&choice.instance, &choice.model, &choice.effort)
                })
            })
        };
        let standing = self
            .standing
            .iter()
            .filter(|item| item.remote.is_none() && (!copy_retry || item.system_copy) && applies(item));
        let ordinary = self
            .ordinary_limits
            .iter()
            .filter(|_| !copy_retry)
            .filter(|(_, limit)| {
                self.standing
                    .iter()
                    .find(|item| limit.replacement_source() == Some(&item.task))
                    .is_none_or(|item| {
                        applies(item)
                            && source.is_none_or(|next| {
                                choice.role.is_none() || item.role().is_some() || item.same_member(next)
                            })
                    })
            })
            .map(|(_, limit)| &limit.target);
        let targets = self.limits.iter().chain(ordinary).chain(
            standing
                .clone()
                .filter(|item| {
                    choice.role.is_none()
                        || item.target.saved.is_some()
                        || !standing
                            .clone()
                            .any(|other| !item.same_member(other) && same_role(&other.target))
                })
                .map(|item| &item.target),
        );
        let named = targets.clone().any(same_role);
        targets
            .filter(|target| !named || target.saved.is_none() || same_role(target))
            .filter_map(|target| target.chosen_access(choice))
            .reduce(narrower)
    }
}

impl AssignmentChoices {
    fn available(&self, choice: &Assignment) -> bool {
        let Some(id) = &choice.replaces_task else {
            return true;
        };
        !self.in_use.contains(id) && self.evidence.saved.iter().any(|item| item.available_for(choice))
    }

    pub(super) fn selection_current(
        &self,
        request: &mut DelegateGroup,
        shown: &[Proposed],
        reviewed: Option<&AssignmentChoices>,
    ) -> bool {
        if request.message_choice != self.evidence.current {
            return false;
        }
        if let Some(review) = reviewed {
            if !self.check_refused_limits(request, reviewed) {
                return false;
            }
            self.reconcile_limits(request);
            if !self.covers_card(review, request, &request.replaces) {
                return false;
            }
        } else if !self.pending.is_empty() {
            return false;
        }
        if let Some((_, requested)) = &self.evidence.current {
            return reviewed.is_some() || !request.is_outgoing() && matches_choice(request, shown, requested);
        }
        if request.retries != self.retries(request, shown) {
            return false;
        }
        if reviewed.is_none() && !self.evidence.saved.is_empty() && !self.only_retries(request, shown) {
            return false;
        }
        request.evidence.as_ref().is_some_and(|expected| {
            request
                .assignments
                .iter()
                .filter_map(|choice| choice.replaces_task.as_ref())
                .all(|id| {
                    let current = self.evidence.saved.iter().find(|item| &item.task == id);
                    let earlier = expected.saved.iter().find(|item| &item.task == id);
                    expected.parent_mode == self.evidence.parent_mode && current.is_some() && current == earlier
                })
        })
    }
}

impl Service {
    pub(super) fn assignment_selection(&self, request: &DelegateGroup) -> Result<AssignmentChoices, RequestOutcome> {
        let mut choices = self
            .recorded()
            .assignment_choices(&request.thread, request.turn)
            .map_err(storage)?;
        choices.in_use.extend(self.pending_choices_for(request).cloned());
        if !request.assignments.iter().all(|choice| choices.available(choice)) {
            return Err(refused(
                "The original task is unavailable for this assignment. Check the task in this thread. \
                 If the choice has ended, omit replaces_task and give the work as new. Earlier refusals still apply.",
            ));
        }
        Ok(choices)
    }
}

fn matches_team(saved: &SavedChoice, request: &DelegateGroup) -> bool {
    saved.team == request.team
        && saved.messages == request.messages
        && saved.team_source.as_ref()
            == request
                .team_offer
                .as_ref()
                .and_then(|team| team.source.as_ref())
                .map(|source| &source.selected)
        && saved.team_blob.as_ref() == request.team_offer.as_ref().and_then(|team| team.blob.as_ref())
}

fn matches_member(request: &DelegateGroup, pick: &SavedMember, index: usize, proposed: Option<&Proposed>) -> bool {
    let choice = &request.assignments[index];
    pick.matches(choice)
        && pick.mode.as_ref().is_none_or(|mode| {
            proposed.is_none_or(
                |member| matches!(member, Proposed::Start {given: Given::Parent(actual), ..} if actual == mode),
            )
        })
        && request.role(choice).is_some_and(|role| {
            role.offer.source.as_ref().map(|source| &source.selected) == pick.source.as_ref()
                && pick.blob == role.offer.blob
        })
}

fn matches_unnamed(request: &DelegateGroup, target: &TurnDelegate, choice: &Assignment) -> bool {
    request.team.is_none()
        && choice.role.is_none()
        && target.matches_assignment(&choice.instance, &choice.model, &choice.effort)
}

fn matches_retry(request: &DelegateGroup, source: &StandingChoice, index: usize, proposed: Option<&Proposed>) -> bool {
    let target = &source.target;
    let choice = &request.assignments[index];
    if let Some(Proposed::Start { given, place, .. }) = proposed
        && given.chosen_access(place) != target.access
    {
        return false;
    }
    match &target.saved {
        Some(saved) => {
            let start = match proposed {
                Some(Proposed::Refused { .. }) if choice.continue_child.is_some() => None,
                Some(Proposed::Start {
                    place: Place::SystemCopy,
                    ..
                }) if source.system_copy => None,
                other => other,
            };
            saved.messages == request.messages
                && (request.team.is_none() || matches_team(saved, request))
                && matches!(saved.members.as_slice(), [pick]
                    if (pick.access.limited() || pick.mode.is_some() || source.system_copy)
                        && matches_member(request, pick, index, start))
        }
        None => {
            matches_unnamed(request, target, choice)
                && source.refused_child.is_none()
                && (!source.system_copy || choice.continue_child.is_none())
                && choice.access.is_none_or(|access| access == target.access)
                && !matches!(proposed, Some(Proposed::Refused { access, .. }) if *access != target.access)
        }
    }
}

impl AssignmentChoices {
    fn exact_retry(&self, request: &DelegateGroup, index: usize, member: &Proposed) -> Option<&StandingChoice> {
        let choice = &request.assignments[index];
        let task = choice.replaces_task.as_ref()?;
        self.effective.iter().find(|item| {
            &item.task == task
                && item.system_copy == in_system_copy(choice, member.place())
                && matches_retry(request, item, index, Some(member))
        })
    }

    pub(super) fn only_retries(&self, request: &DelegateGroup, members: &[Proposed]) -> bool {
        !members.is_empty()
            && !self.evidence.saved.iter().any(|item| item.remote.is_some())
            && members
                .iter()
                .enumerate()
                .all(|(index, member)| self.exact_retry(request, index, member).is_some())
    }

    pub(super) fn retries(&self, request: &DelegateGroup, members: &[Proposed]) -> BTreeMap<usize, String> {
        members
            .iter()
            .enumerate()
            .filter_map(|(index, member)| {
                member.place()?;
                Some((index, self.exact_retry(request, index, member)?.task.clone()))
            })
            .collect()
    }

    pub(super) fn apply(
        &self,
        request: &mut DelegateGroup,
        members: &[Proposed],
        reviewed: Option<&AssignmentChoices>,
    ) {
        request.unapproved = members
            .iter()
            .enumerate()
            .filter(|(_, member)| member.place().is_none())
            .map(|(index, _)| (index, None))
            .collect();
        if self.evidence.current.is_some() {
            request.message_choice.clone_from(&self.evidence.current);
            return;
        }
        request.retries = self.retries(request, members);
        if let Some(review) = reviewed {
            replacements::bind(request, members, review, self);
            self.reconcile_limits(request);
        }
    }
}

pub(super) fn matches_choice(request: &DelegateGroup, members: &[Proposed], target: &TurnDelegate) -> bool {
    match &target.saved {
        Some(saved) => {
            matches_team(saved, request)
                && saved.members.len() == request.assignments.len()
                && saved.members.len() == members.len()
                && saved
                    .members
                    .iter()
                    .enumerate()
                    .all(|(index, pick)| matches_member(request, pick, index, members.get(index)))
        }
        None => matches!(request.assignments.as_slice(), [choice] if matches_unnamed(request, target, choice)
            && choice.access.is_none_or(|access| !access.exceeds(target.access))),
    }
}
