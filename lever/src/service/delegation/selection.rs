mod replacements;

use super::super::proposed::{AssignmentChoices, Given, Place, Proposed};
use super::super::wire::RequestOutcome;
use super::{Service, storage};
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
    available: Vec<&'a StandingChoice>,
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
                entry.1.kept.as_ref().is_none_or(|task| !replaces.contains(task))
                    || self.evidence.limits.ordinary.contains(entry)
            })
            && replaces.iter().all(|id| {
                self.same_grant(review, id)
                    || self.evidence.limits.ordinary.iter().any(|entry| {
                        &entry.0 == id
                            && review
                                .evidence
                                .limits
                                .ordinary
                                .iter()
                                .all(|seen| seen.0 != entry.0 || seen == entry)
                            && self.kept_choice(&entry.1, replaces).is_some()
                    })
            })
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
            available: self
                .effective
                .iter()
                .filter(|item| item.remote.is_none() && !self.in_use.contains(&item.task))
                .collect(),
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
    ) -> (Option<DelegateAccess>, Option<usize>) {
        let choice = &request.assignments[index];
        let candidate = reservation_index(&self.available, request, index, place, None);
        let source = candidate.map(|at| self.available[at]);
        let copy_retry = source.is_some_and(|item| item.system_copy);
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
                    .find(|item| limit.kept.as_ref() == Some(&item.task))
                    .is_none_or(applies)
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
        let access = targets
            .filter(|target| !named || target.saved.is_none() || same_role(target))
            .filter_map(|target| target.chosen_access(choice))
            .reduce(narrower);
        (access, candidate)
    }

    pub(super) fn reserve(&mut self, candidate: Option<usize>, member: &Proposed) {
        if member.place().is_some()
            && let Some(at) = candidate
        {
            self.available.remove(at);
        }
    }
}

impl AssignmentChoices {
    pub(super) fn pending_retry(&self, retries: &BTreeMap<usize, String>) -> bool {
        retries.values().any(|task| self.in_use.contains(task))
    }

    pub(super) fn can_retry(&self, retries: &BTreeMap<usize, String>) -> bool {
        !retries.is_empty() && !self.pending_retry(retries)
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
        let retries = self.retries(request, shown);
        if !request.retries.is_empty() {
            return request.retries == retries
                && self.can_retry(&retries)
                && request.evidence.as_ref().is_some_and(|expected| {
                    retries.values().all(|id| {
                        let current = self.evidence.saved.iter().find(|item| &item.task == id);
                        let earlier = expected.saved.iter().find(|item| &item.task == id);
                        current.is_some() && current == earlier
                    })
                });
        }
        if reviewed.is_none() {
            return self.evidence.saved.is_empty();
        }
        retries.values().all(|task| request.replaces.contains(task))
    }
}

impl Service {
    pub(super) fn assignment_selection(&self, request: &DelegateGroup) -> Result<AssignmentChoices, RequestOutcome> {
        let mut choices = self
            .recorded()
            .assignment_choices(&request.thread, request.turn)
            .map_err(storage)?;
        choices.in_use.extend(self.pending_choices_for(request).cloned());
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

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ChoiceMatch {
    Target,
    Role,
    Placement,
}

fn choice_match(item: &StandingChoice, assignment: &Assignment, place: Option<&Place>) -> Option<ChoiceMatch> {
    item.target.chosen_access(assignment)?;
    Some(if item.role() != assignment.role.as_deref() {
        ChoiceMatch::Target
    } else if item.system_copy != in_system_copy(assignment, place) {
        ChoiceMatch::Role
    } else {
        ChoiceMatch::Placement
    })
}

fn return_owner(request: &DelegateGroup, source: &StandingChoice) -> Option<usize> {
    if source.system_copy {
        return None;
    }
    let child = &source.child.as_ref()?.thread;
    request
        .assignments
        .iter()
        .position(|choice| choice.continue_child.as_ref() == Some(child))
}

fn reservation_index(
    remaining: &[&StandingChoice],
    request: &DelegateGroup,
    index: usize,
    place: Option<&Place>,
    member: Option<&Proposed>,
) -> Option<usize> {
    let assignment = &request.assignments[index];
    if assignment.continue_child.is_some()
        && let Some(at) = remaining.iter().position(|item| {
            item.retry_available()
                && return_owner(request, item) == Some(index)
                && choice_match(item, assignment, place) == Some(ChoiceMatch::Placement)
        })
    {
        return Some(at);
    }
    retry_index(remaining, request, index, place, member)
}

fn matches_retry(request: &DelegateGroup, source: &StandingChoice, index: usize, proposed: Option<&Proposed>) -> bool {
    let target = &source.target;
    let choice = &request.assignments[index];
    let owner = return_owner(request, source);
    if owner.is_some_and(|owner| owner != index) {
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
                && (choice.continue_child.is_none() || owner == Some(index))
                && choice.access.is_none_or(|access| access == target.access)
                && match proposed {
                    Some(Proposed::Start { given, place, .. }) => given.chosen_access(place) == target.access,
                    Some(Proposed::Refused { access, .. }) => *access == target.access,
                    None => true,
                }
        }
    }
}

fn retry_index(
    remaining: &[&StandingChoice],
    request: &DelegateGroup,
    index: usize,
    place: Option<&Place>,
    member: Option<&Proposed>,
) -> Option<usize> {
    let system_copy = in_system_copy(&request.assignments[index], place);
    let matches = |item: &&StandingChoice| {
        item.retry_available() && item.system_copy == system_copy && matches_retry(request, item, index, member)
    };
    if let Some(expected) = request.retries.get(&index)
        && let Some(at) = remaining
            .iter()
            .position(|item| &item.task == expected && matches(item))
    {
        return Some(at);
    }
    remaining.iter().position(matches)
}

fn take_retry<'a>(
    remaining: &mut Vec<&'a StandingChoice>,
    request: &DelegateGroup,
    index: usize,
    member: Option<&Proposed>,
) -> Option<&'a StandingChoice> {
    let matched = retry_index(remaining, request, index, member.and_then(Proposed::place), member)?;
    Some(remaining.remove(matched))
}

fn starts_and_refusals(request: &DelegateGroup, members: &[Proposed]) -> (Vec<usize>, Vec<usize>) {
    let mut order: Vec<_> = (0..members.len()).collect();
    order.sort_by_key(|&index| request.assignments[index].continue_child.is_none());
    order.into_iter().partition(|&index| members[index].place().is_some())
}

impl AssignmentChoices {
    fn candidates<'a>(&self, choices: &'a [StandingChoice]) -> Vec<&'a StandingChoice> {
        let mut remaining: Vec<_> = choices.iter().collect();
        if !self.in_use.is_empty() {
            remaining.sort_by_key(|choice| self.in_use.contains(&choice.task));
        }
        remaining
    }

    pub(super) fn retries(&self, request: &DelegateGroup, members: &[Proposed]) -> BTreeMap<usize, String> {
        if request.is_outgoing()
            || self.evidence.saved.is_empty()
            || self.evidence.saved.iter().any(|item| item.remote.is_some())
        {
            return BTreeMap::new();
        }
        let mut remaining = self.candidates(&self.effective);
        if !request.replaces.is_empty() {
            remaining.sort_by_key(|choice| !request.replaces.contains(&choice.task));
        }
        let mut retries = BTreeMap::new();
        let (starts, refused) = starts_and_refusals(request, members);
        for index in starts.into_iter().chain(refused) {
            let member = &members[index];
            let Some(choice) = take_retry(&mut remaining, request, index, Some(member)) else {
                return BTreeMap::new();
            };
            if member.place().is_some() {
                retries.insert(index, choice.task.clone());
            }
        }
        retries
    }

    pub(super) fn apply(
        &self,
        request: &mut DelegateGroup,
        members: &[Proposed],
        reviewed: Option<&AssignmentChoices>,
    ) {
        let (starts, refused) = starts_and_refusals(request, members);
        request.unapproved = refused.iter().map(|&index| (index, None)).collect();
        if self.evidence.current.is_some() {
            request.message_choice.clone_from(&self.evidence.current);
        } else if request.replaces.is_empty() {
            request.retries = self.retries(request, members);
        } else {
            replacements::bind(request, members, reviewed.unwrap_or(self), &starts, &refused);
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
