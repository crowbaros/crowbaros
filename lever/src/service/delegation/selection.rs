use super::super::proposed::{Given, Place, Proposed, ReviewedChoices};
use super::super::record::AssignmentChoices;
use super::super::wire::RequestOutcome;
use super::{Service, storage};
use crate::store::{DelegateGroup, RefusedLimit, StandingChoice};
use crowbar_protocol::lever::{Assignment, DelegateAccess, LaunchWorkspace, SavedChoice, SavedMember, TurnDelegate};
use std::collections::{BTreeMap, BTreeSet};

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
    pub(in crate::service) fn review(&self) -> Box<ReviewedChoices> {
        Box::new(ReviewedChoices {
            current: self.current.clone(),
            pending: self.pending.clone(),
            ordinary: self.limits.ordinary.clone(),
        })
    }

    pub(in crate::service) fn matches_review(&self, review: &ReviewedChoices, replaces: &[String]) -> bool {
        self.current == review.current
            && review.pending.covers(&self.pending)
            && review.ordinary.iter().all(|entry| {
                entry.1.kept.as_ref().is_none_or(|task| !replaces.contains(task))
                    || self.limits.ordinary.contains(entry)
            })
            && replaces.iter().all(|id| {
                self.saved.iter().any(|choice| &choice.task == id)
                    || self.limits.ordinary.iter().any(|entry| {
                        &entry.0 == id
                            && review.ordinary.contains(entry)
                            && self.kept_choice(&entry.1, replaces).is_some()
                    })
            })
    }

    fn kept_choice(&self, limit: &RefusedLimit, replaces: &[String]) -> Option<&StandingChoice> {
        let kept = limit.kept.as_ref()?;
        self.saved.iter().find(|choice| {
            &choice.task == kept
                && replaces.contains(kept)
                && !choice.system_copy
                && choice.remote.is_none()
                && choice.target == limit.target
        })
    }

    pub(super) fn targets(&self) -> ChosenTargets<'_> {
        let limits = match &self.current {
            Some((_, target)) => std::slice::from_ref(target.as_ref()),
            None => self.limits.report.as_slice(),
        };
        ChosenTargets {
            limits,
            ordinary_limits: &self.limits.ordinary,
            standing: &self.saved,
            available: self
                .saved
                .iter()
                .filter(|item| item.remote.is_none() && item.system_copy)
                .collect(),
        }
    }
}

impl ChosenTargets<'_> {
    pub(super) fn take_access(
        &mut self,
        service: &Service,
        request: &DelegateGroup,
        index: usize,
        shown: Option<&Proposed>,
    ) -> Option<DelegateAccess> {
        let choice = &request.assignments[index];
        let retry = in_system_copy(choice, shown.and_then(Proposed::place))
            && take_retry(&mut self.available, request, index, shown)
                .is_some_and(|item| !service.pending_choice(request, &item.task));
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
            .filter(|item| item.remote.is_none() && (!retry || item.system_copy));
        let ordinary = self
            .ordinary_limits
            .iter()
            .filter(|_| !retry)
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
            .reduce(|one, other| if one.exceeds(other) { other } else { one })
    }
}

impl Service {
    pub(super) fn can_retry(&self, request: &DelegateGroup, retries: &BTreeMap<usize, String>) -> bool {
        !request.is_outgoing() && !retries.is_empty() && !self.has_pending_retry(request, retries)
    }

    pub(super) fn selection_current(
        &self,
        choices: &AssignmentChoices,
        request: &DelegateGroup,
        proposed: &[Proposed],
        reviewed: Option<&ReviewedChoices>,
    ) -> bool {
        if request.message_choice != choices.current {
            return false;
        }
        if let Some(review) = reviewed {
            if !choices.matches_review(review, &request.replaces) {
                return false;
            }
        } else if !choices.pending.is_empty() {
            return false;
        }
        if let Some((_, requested)) = &choices.current {
            return reviewed.is_some() || !request.is_outgoing() && matches_choice(request, proposed, requested);
        }
        let retries = choices.retries(request, proposed);
        if !request.retries.is_empty() {
            return request.retries == retries && self.can_retry(request, &retries);
        }
        if reviewed.is_none() {
            return choices.saved.is_empty();
        }
        retries.values().all(|task| request.replaces.contains(task))
    }

    pub(super) fn assignment_selection(&self, request: &DelegateGroup) -> Result<AssignmentChoices, RequestOutcome> {
        self.recorded()
            .assignment_choices(&request.thread, request.turn)
            .map_err(storage)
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
        && pick.mode.as_ref().is_none_or(
            |mode| matches!(proposed, Some(Proposed::Start {given: Given::Parent(actual), ..}) if actual == mode),
        )
        && request.role(choice).is_some_and(|role| {
            role.offer.source.as_ref().map(|source| &source.selected) == pick.source.as_ref()
                && pick.blob == role.offer.blob
        })
}

fn matches_retry(request: &DelegateGroup, target: &TurnDelegate, index: usize, proposed: Option<&Proposed>) -> bool {
    let choice = &request.assignments[index];
    match &target.saved {
        Some(saved) => {
            let experiment = in_system_copy(choice, proposed.and_then(Proposed::place));
            saved.messages == request.messages
                && (request.team.is_none() || matches_team(saved, request))
                && matches!(saved.members.as_slice(), [pick]
                    if (pick.access.limited() || pick.mode.is_some() || experiment)
                        && matches_member(request, pick, index, proposed))
        }
        None => {
            request.team.is_none()
                && choice.role.is_none()
                && target.matches_assignment(&choice.instance, &choice.model, &choice.effort)
        }
    }
}

fn take_retry<'a>(
    remaining: &mut Vec<&'a StandingChoice>,
    request: &DelegateGroup,
    index: usize,
    member: Option<&Proposed>,
) -> Option<&'a StandingChoice> {
    let system_copy = in_system_copy(&request.assignments[index], member.and_then(Proposed::place));
    let matched = remaining.iter().position(|item| {
        item.retry_available() && item.system_copy == system_copy && matches_retry(request, &item.target, index, member)
    })?;
    Some(remaining.swap_remove(matched))
}

fn starts_and_refusals(members: &[Proposed]) -> (Vec<usize>, Vec<usize>) {
    (0..members.len()).partition(|&index| members[index].place().is_some())
}

fn take_chain<'a>(remaining: &mut Vec<&'a StandingChoice>, choice: &'a StandingChoice, taken: &mut BTreeSet<&'a str>) {
    let mut chain = vec![choice];
    while let Some(link) = chain.pop() {
        taken.insert(link.task.as_str());
        remaining.retain(|&other| {
            let linked = link.retried_by(other) || other.retried_by(link);
            if linked {
                chain.push(other);
            }
            !linked
        });
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ChoiceMatch {
    Target,
    Role,
    Placement,
}

fn choice_match(item: &StandingChoice, assignment: &Assignment, member: &Proposed) -> Option<ChoiceMatch> {
    item.target.chosen_access(assignment)?;
    Some(if item.role() != assignment.role.as_deref() {
        ChoiceMatch::Target
    } else if item.system_copy != in_system_copy(assignment, member.place()) {
        ChoiceMatch::Role
    } else {
        ChoiceMatch::Placement
    })
}

fn reserve_for_refusals<'a>(
    remaining: &[&'a StandingChoice],
    request: &DelegateGroup,
    members: &[Proposed],
    refused: &[usize],
    start: ChoiceMatch,
) -> BTreeMap<&'a str, ChoiceMatch> {
    let mut reserved = BTreeMap::new();
    let mut available = remaining.to_vec();
    let mut reserve = |available: &mut Vec<&'a StandingChoice>, item: &'a StandingChoice, by| {
        let mut chain = BTreeSet::new();
        take_chain(available, item, &mut chain);
        reserved.extend(chain.into_iter().map(|task| (task, by)));
    };
    let mut unmatched = Vec::new();
    for &index in refused {
        if let Some(item) = take_retry(&mut available, request, index, Some(&members[index])) {
            reserve(&mut available, item, ChoiceMatch::Placement);
        } else {
            unmatched.push(index);
        }
    }
    for by in [ChoiceMatch::Placement, ChoiceMatch::Role] {
        if by <= start || unmatched.is_empty() {
            break;
        }
        unmatched.retain(|&index| {
            let member = &members[index];
            let best = available
                .iter()
                .enumerate()
                .filter(|(_, item)| choice_match(item, &request.assignments[index], member) == Some(by))
                .min_by_key(|(_, item)| {
                    (
                        !item.retry_available(),
                        !item.target.access.limited(),
                        item.task.as_str(),
                    )
                });
            let Some((at, _)) = best else { return true };
            let item = available.swap_remove(at);
            reserve(&mut available, item, by);
            false
        });
    }
    reserved
}

fn keep_unassigned_choices(
    request: &mut DelegateGroup,
    members: &[Proposed],
    chosen: &[StandingChoice],
    starts: &[usize],
    refused: &[usize],
) {
    let mut remaining: Vec<_> = chosen
        .iter()
        .filter(|item| item.remote.is_none() && request.replaces.contains(&item.task))
        .collect();
    let matching =
        |item: &StandingChoice, index: usize| choice_match(item, &request.assignments[index], &members[index]);
    let same_role = |item: &StandingChoice, index: usize| {
        matches!(matching(item, index), Some(ChoiceMatch::Role | ChoiceMatch::Placement))
    };
    let repeats_copy = starts.iter().any(|&index| {
        members[index].place() == Some(&Place::SystemCopy)
            && remaining
                .iter()
                .any(|item| item.retry_available() && matching(item, index) == Some(ChoiceMatch::Placement))
    });
    let ordinary_limit = |item: &StandingChoice| repeats_copy && !item.system_copy && item.target.access.limited();
    let mut claim = |indices: &[usize], was_refused: bool| {
        let mut claimed = Vec::new();
        let mut taken = BTreeSet::new();
        let mut changed = Vec::new();
        for &index in indices {
            if let Some(item) = take_retry(&mut remaining, request, index, Some(&members[index])) {
                take_chain(&mut remaining, item, &mut taken);
                claimed.push((index, item));
            } else {
                changed.push(index);
            }
        }
        let order = [ChoiceMatch::Placement, ChoiceMatch::Role, ChoiceMatch::Target];
        for (spare, by) in [true, false].into_iter().flat_map(|spare| order.map(|by| (spare, by))) {
            if changed.is_empty() || was_refused && !spare {
                break;
            }
            let reserved = if was_refused || refused.is_empty() || by == ChoiceMatch::Placement {
                BTreeMap::new()
            } else {
                reserve_for_refusals(&remaining, request, members, refused, by)
            };
            changed.retain(|&index| {
                let assignment = &request.assignments[index];
                let system_copy = in_system_copy(assignment, members[index].place());
                if was_refused
                    && by == ChoiceMatch::Target
                    && assignment.role.is_some()
                    && chosen
                        .iter()
                        .any(|item| item.remote.is_none() && same_role(item, index))
                {
                    return true;
                }
                let best = remaining
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| {
                        (was_refused || by == ChoiceMatch::Placement || !ordinary_limit(item))
                            && matching(item, index) == Some(by)
                            && (!spare || !reserved.contains_key(item.task.as_str()))
                    })
                    .min_by_key(|(_, item)| {
                        (
                            reserved.get(item.task.as_str()),
                            item.system_copy != system_copy,
                            !item.retry_available(),
                            item.target.access.limited() != was_refused,
                        )
                    });
                let Some((at, _)) = best else { return true };
                let item = remaining.swap_remove(at);
                take_chain(&mut remaining, item, &mut taken);
                claimed.push((index, item));
                false
            });
        }
        (claimed, taken)
    };
    let (started, _) = claim(starts, false);
    let (kept, mut protected) = claim(refused, true);
    protected.extend(
        remaining
            .iter()
            .filter(|item| ordinary_limit(item))
            .map(|item| item.task.as_str()),
    );
    request.replaces.retain(|task| !protected.contains(task.as_str()));
    for &index in refused {
        let mut shared = started
            .iter()
            .filter(|(start, item)| same_role(item, index) && !same_role(item, *start))
            .peekable();
        if shared.peek().is_some()
            && let Some((owner, limit)) = shared
                .chain(&kept)
                .filter(|(_, item)| same_role(item, index) && item.target.access.limited())
                .min_by_key(|(owner, _)| *owner != index)
        {
            let kept = (*owner == index).then(|| limit.task.clone());
            request.unapproved.insert(
                index,
                Some(RefusedLimit {
                    target: limit.target.clone(),
                    kept,
                }),
            );
        }
    }
}

impl AssignmentChoices {
    pub(super) fn retries(&self, request: &DelegateGroup, members: &[Proposed]) -> BTreeMap<usize, String> {
        if self.saved.is_empty() || self.saved.iter().any(|item| item.remote.is_some()) {
            return BTreeMap::new();
        }
        let mut remaining: Vec<_> = self.saved.iter().collect();
        let mut retries = BTreeMap::new();
        let (starts, refused) = starts_and_refusals(members);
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

    pub(super) fn apply(&self, request: &mut DelegateGroup, members: &[Proposed]) {
        let (starts, refused) = starts_and_refusals(members);
        request.unapproved = refused.iter().map(|&index| (index, None)).collect();
        if self.current.is_some() {
            request.message_choice.clone_from(&self.current);
        } else if request.replaces.is_empty() {
            request.retries = self.retries(request, members);
        } else {
            if !refused.is_empty() || members.iter().any(|member| member.place() == Some(&Place::SystemCopy)) {
                keep_unassigned_choices(request, members, &self.saved, &starts, &refused);
            }
            for (task, limit) in &self.limits.ordinary {
                if let Some(choice) = self.kept_choice(limit, &request.replaces)
                    && starts.iter().any(|&index| {
                        let member = &members[index];
                        matches!(member, Proposed::Start { chosen: Some(access), .. } if *access == limit.target.access)
                            && choice_match(choice, &request.assignments[index], member) == Some(ChoiceMatch::Placement)
                    })
                {
                    request.replaces.push(task.clone());
                }
            }
        }
    }
}

pub(super) fn matches_choice(request: &DelegateGroup, members: &[Proposed], target: &TurnDelegate) -> bool {
    match &target.saved {
        Some(saved) => {
            matches_team(saved, request)
                && saved.members.len() == request.assignments.len()
                && saved
                    .members
                    .iter()
                    .enumerate()
                    .all(|(index, pick)| matches_member(request, pick, index, members.get(index)))
        }
        None => request.assignments.len() == 1 && matches_retry(request, target, 0, members.first()),
    }
}
