use super::{AssignmentChoices, Proposed, in_system_copy, take_retry};
use crate::service::proposed::Place;
use crate::store::{DelegateGroup, DelegatePlan, RefusedLimit, Replacement, StandingChoice};
use crowbar_protocol::lever::Assignment;
use std::collections::{BTreeMap, BTreeSet};

fn take_chain<'a>(remaining: &mut Vec<&'a StandingChoice>, choice: &'a StandingChoice) -> Vec<&'a str> {
    let mut chain = vec![choice];
    let mut taken = Vec::new();
    while let Some(link) = chain.pop() {
        taken.push(link.task.as_str());
        remaining.retain(|&other| {
            let linked = link.retried_by(other) || other.retried_by(link);
            if linked {
                chain.push(other);
            }
            !linked
        });
    }
    taken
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

fn take_replacement<'a>(
    remaining: &mut Vec<&'a StandingChoice>,
    request: &DelegateGroup,
    index: usize,
    member: &Proposed,
) -> Option<&'a StandingChoice> {
    let assignment = &request.assignments[index];
    if let Some(child) = &assignment.continue_child
        && let Some(at) = remaining.iter().position(|item| {
            item.retry_available()
                && item.child.as_ref().is_some_and(|source| &source.thread == child)
                && choice_match(item, assignment, member) == Some(ChoiceMatch::Placement)
        })
    {
        return Some(remaining.remove(at));
    }
    take_retry(remaining, request, index, Some(member))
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
        let chain = take_chain(available, item);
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

pub(super) fn bind(
    request: &mut DelegateGroup,
    members: &[Proposed],
    choices: &AssignmentChoices,
    starts: &[usize],
    refused: &[usize],
) {
    let chosen = &choices.evidence.saved;
    let mut remaining = choices.candidates(chosen);
    let retired = StandingChoice::replaced_in_place;
    remaining.retain(|item| item.remote.is_none() && request.replaces.contains(&item.task));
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
    let mut kept = Vec::new();
    let mut unmatched = Vec::new();
    for &index in refused {
        if request.assignments[index].continue_child.is_some()
            && let Some(item) = take_replacement(&mut remaining, request, index, &members[index])
        {
            kept.push((index, item, take_chain(&mut remaining, item)));
        } else {
            unmatched.push(index);
        }
    }
    let mut claim = |indices: &[usize], was_refused: bool| {
        let mut claimed = Vec::new();
        let mut changed = Vec::new();
        for &index in indices {
            if let Some(item) = take_replacement(&mut remaining, request, index, &members[index]) {
                claimed.push((index, item, take_chain(&mut remaining, item)));
            } else {
                changed.push(index);
            }
        }
        let order = [ChoiceMatch::Placement, ChoiceMatch::Role, ChoiceMatch::Target];
        for (spare, by) in [true, false].into_iter().flat_map(|spare| order.map(|by| (spare, by))) {
            if changed.is_empty() || was_refused && !spare {
                break;
            }
            let reserved = if was_refused || unmatched.is_empty() || by == ChoiceMatch::Placement {
                BTreeMap::new()
            } else {
                let current: Vec<_> = remaining.iter().copied().filter(|item| !retired(item)).collect();
                reserve_for_refusals(&current, request, members, &unmatched, by)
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
                        !(retired(item) && (was_refused || by != ChoiceMatch::Placement))
                            && (was_refused || by == ChoiceMatch::Placement || !ordinary_limit(item))
                            && matching(item, index) == Some(by)
                            && (!spare || !reserved.contains_key(item.task.as_str()))
                    })
                    .min_by_key(|(_, item)| {
                        (
                            reserved.get(item.task.as_str()),
                            item.system_copy != system_copy,
                            !item.retry_available(),
                            retired(item),
                            item.target.access.limited() != was_refused,
                        )
                    });
                let Some((at, _)) = best else { return true };
                let item = remaining.swap_remove(at);
                claimed.push((index, item, take_chain(&mut remaining, item)));
                false
            });
        }
        claimed
    };
    let started = claim(starts, false);
    kept.extend(claim(&unmatched, true));
    for (index, item, chain) in &started {
        let index = *index;
        let in_place = !item.system_copy && matching(item, index) == Some(ChoiceMatch::Placement);
        for &task in chain {
            request
                .replacements
                .insert(task.to_owned(), Replacement { index, in_place });
        }
    }
    let mut protected: BTreeSet<_> = kept.iter().flat_map(|(_, _, chain)| chain.iter().copied()).collect();
    protected.extend(
        remaining
            .iter()
            .filter(|item| {
                retired(item)
                    || ordinary_limit(item)
                    || starts
                        .iter()
                        .any(|&index| matching(item, index) == Some(ChoiceMatch::Placement))
                    || !item.system_copy
                        && item.target.access.limited()
                        && refused.iter().any(|&index| same_role(item, index))
            })
            .map(|item| item.task.as_str()),
    );
    request.replaces.retain(|task| !protected.contains(task.as_str()));
    for &index in refused {
        let standing = remaining
            .iter()
            .filter(|item| protected.contains(item.task.as_str()))
            .map(|&item| (None, item));
        let shared = started
            .iter()
            .filter(|(start, item, _)| !same_role(item, *start))
            .map(|(_, item, _)| (None, *item));
        let limits = kept
            .iter()
            .map(|(owner, item, _)| (Some(*owner), *item))
            .chain(standing)
            .chain(shared)
            .filter(|(_, item)| !retired(item) && same_role(item, index) && item.target.access.limited());
        let access = limits
            .clone()
            .map(|(_, item)| item.target.access)
            .reduce(super::narrower);
        if let Some((_, limit)) = limits
            .filter(|(_, item)| Some(item.target.access) == access)
            .min_by_key(|(owner, item)| (item.replaced, *owner != Some(index)))
        {
            request.unapproved.insert(
                index,
                Some(RefusedLimit {
                    target: limit.target.clone(),
                    kept: Some(limit.task.clone()),
                }),
            );
        }
    }
}

impl AssignmentChoices {
    pub(in crate::service::delegation) fn admit_replacements(
        &self,
        request: &mut DelegateGroup,
        plans: &[DelegatePlan],
        reviewed: Option<&AssignmentChoices>,
    ) -> bool {
        for (index, plan) in plans.iter().enumerate() {
            if matches!(plan, DelegatePlan::Refused { .. }) {
                request.unapproved.entry(index).or_default();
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
                && let Some(source) = self.evidence.saved.iter().find(|choice| &choice.task == task)
                && source.target.access.limited()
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
                });
            }
            false
        });
        if !self.check_refused_limits(request, reviewed) {
            return false;
        }
        for (task, limit) in &self.evidence.limits.ordinary {
            if let Some(source) = self.kept_choice(limit, &request.replaces)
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
                self.evidence
                    .saved
                    .iter()
                    .any(|source| Some(&source.task) == limit.kept.as_ref() && source.supports_limit(&limit.target))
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
        for held in request.unapproved.values_mut() {
            let Some(task) = held.as_mut().and_then(|limit| limit.kept.as_mut()) else {
                continue;
            };
            let Some(source) = self.evidence.saved.iter().find(|choice| &choice.task == task) else {
                return false;
            };
            if source.replaced {
                if !reviewed.is_some_and(|review| review.was_replaced(task))
                    && self
                        .evidence
                        .saved
                        .iter()
                        .any(|choice| !choice.replaced && request.replaces.contains(&choice.task))
                {
                    return false;
                }
                if source.replaced_in_place() {
                    *held = None;
                } else if !source.system_copy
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
