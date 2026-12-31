use super::super::proposed::{Given, Place, Proposed, ReviewedChoices};
use super::super::record::AssignmentChoices;
use super::super::wire::RequestOutcome;
use super::{Service, storage};
use crate::store::{DelegateGroup, StandingChoice};
use crowbar_protocol::lever::{Assignment, DelegateAccess, LaunchWorkspace, SavedChoice, SavedMember, TurnDelegate};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn in_system_copy(choice: &Assignment, shown: Option<&Place>) -> bool {
    matches!(choice.workspace, Some(LaunchWorkspace::SystemCopy {})) || shown == Some(&Place::SystemCopy)
}

#[derive(Default)]
pub(super) struct ChosenTargets<'a> {
    limits: &'a [TurnDelegate],
    standing: &'a [StandingChoice],
    available: Vec<&'a StandingChoice>,
}

impl AssignmentChoices {
    pub(in crate::service) fn review(&self) -> Box<ReviewedChoices> {
        Box::new(ReviewedChoices {
            current: self.current.clone(),
            pending: self.pending.clone(),
        })
    }

    pub(in crate::service) fn matches_review(&self, review: &ReviewedChoices, replaces: &[String]) -> bool {
        self.current == review.current
            && review.pending.covers(&self.pending)
            && replaces
                .iter()
                .all(|id| self.saved.iter().any(|choice| &choice.task == id))
    }

    pub(super) fn targets(&self) -> ChosenTargets<'_> {
        let limits = match &self.current {
            Some((_, target)) => std::slice::from_ref(target.as_ref()),
            None => self.limits.as_slice(),
        };
        ChosenTargets {
            limits,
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
        let targets = self.limits.iter().chain(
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

fn replaced_choices<'a>(choices: &'a [StandingChoice], started: &[(usize, &'a StandingChoice)]) -> BTreeSet<&'a str> {
    let mut replaced = BTreeSet::new();
    for &(_, mut choice) in started {
        while replaced.insert(choice.task.as_str()) {
            let Some(prior) = choices.iter().find(|prior| prior.retried_by(choice)) else {
                break;
            };
            choice = prior;
        }
    }
    replaced
}

fn claimed_chain<'a>(chosen: &'a [StandingChoice], task: &'a str) -> BTreeSet<&'a str> {
    let mut chain = BTreeSet::from([task]);
    let mut current = Some(task);
    while let Some(id) = current {
        current = chosen
            .iter()
            .find(|retry| retry.task == id)
            .and_then(|retry| chosen.iter().find(|prior| prior.retried_by(retry)))
            .map(|prior| prior.task.as_str())
            .filter(|prior| chain.insert(prior));
    }
    let mut current = Some(task);
    while let Some(id) = current {
        current = chosen
            .iter()
            .find(|prior| prior.task == id)
            .and_then(|prior| chosen.iter().find(|retry| prior.retried_by(retry)))
            .map(|retry| retry.task.as_str())
            .filter(|retry| chain.insert(retry));
    }
    chain
}

fn remove_claimed_chain(remaining: &mut Vec<&StandingChoice>, chosen: &[StandingChoice], task: &str) {
    let chain = claimed_chain(chosen, task);
    remaining.retain(|item| !chain.contains(item.task.as_str()));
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
    let names = |item: &StandingChoice, assignment: &Assignment| {
        assignment.role.is_some()
            && item.role() == assignment.role.as_deref()
            && item.target.chosen_access(assignment).is_some()
    };
    let repeats_copy = starts.iter().any(|&index| {
        members[index].place() == Some(&Place::SystemCopy)
            && remaining.iter().any(|item| item.system_copy && item.retry_available())
    });
    let ordinary_limit = |item: &StandingChoice| repeats_copy && !item.system_copy && item.target.access.limited();
    let mut claim = |indices: &[usize]| {
        let mut claimed = Vec::new();
        let mut changed = Vec::new();
        for &index in indices {
            if let Some(item) = take_retry(&mut remaining, request, index, Some(&members[index])) {
                let task = item.task.as_str();
                claimed.push((index, item));
                remove_claimed_chain(&mut remaining, chosen, &task);
            } else {
                changed.push(index);
            }
        }
        for index in changed {
            let assignment = &request.assignments[index];
            let was_refused = refused.contains(&index);
            let expected_system_copy = in_system_copy(assignment, members[index].place());
            let keep_role = was_refused
                && chosen
                    .iter()
                    .any(|item| item.remote.is_none() && names(item, assignment));
            let matching = remaining
                .iter()
                .enumerate()
                .filter(|(_, item)| {
                    if ordinary_limit(item) && members[index].place() == Some(&Place::SystemCopy) {
                        return false;
                    }
                    if !was_refused && ordinary_limit(item) {
                        return members[index].place() != Some(&Place::SystemCopy)
                            && item.role() == assignment.role.as_deref()
                            && item.target.chosen_access(assignment).is_some();
                    }
                    item.target.chosen_access(assignment).is_some() && (!keep_role || names(item, assignment))
                })
                .min_by_key(|(_, item)| {
                    let reserved = request.assignments.iter().any(|other| names(item, other));
                    (
                        item.system_copy != expected_system_copy,
                        item.role() != assignment.role.as_deref(),
                        reserved,
                        !item.retry_available(),
                        item.target.access.limited() != was_refused,
                    )
                });
            if let Some((at, _)) = matching {
                let item = remaining.swap_remove(at);
                let task = item.task.as_str();
                claimed.push((index, item));
                remove_claimed_chain(&mut remaining, chosen, &task);
            }
        }
        claimed
    };
    let started = claim(starts);
    let kept = claim(refused);
    let replaced = replaced_choices(chosen, &started);
    let kept_chains = kept.iter().fold(BTreeSet::new(), |mut chains, (_, item)| {
        chains.extend(claimed_chain(chosen, item.task.as_str()));
        chains
    });
    let ordinary_limits = remaining
        .iter()
        .filter(|item| ordinary_limit(item) && !replaced.contains(item.task.as_str()));
    request
        .replaces
        .retain(|task| !kept_chains.contains(task.as_str()) && ordinary_limits.clone().all(|item| task != &item.task));
    for &index in refused {
        let choice = &request.assignments[index];
        let mut shared = started
            .iter()
            .filter(|(start, item)| names(item, choice) && !names(item, &request.assignments[*start]))
            .peekable();
        if shared.peek().is_some()
            && let Some((_, limit)) = shared
                .chain(&kept)
                .find(|(_, item)| names(item, choice) && item.target.access.limited())
        {
            request.unapproved.insert(index, Some(limit.target.clone()));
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
        } else if !refused.is_empty() || members.iter().any(|member| member.place() == Some(&Place::SystemCopy)) {
            keep_unassigned_choices(request, members, &self.saved, &starts, &refused);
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
