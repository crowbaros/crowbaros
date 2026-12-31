use super::super::proposed::{Given, Place, Proposed};
use super::super::record::StandingChoices;
use super::super::wire::RequestOutcome;
use super::{Service, storage};
use crate::store::{DelegateGroup, StandingChoice};
use crowbar_protocol::lever::{Assignment, DelegateAccess, LaunchWorkspace, SavedChoice, SavedMember, TurnDelegate};

pub(super) fn in_system_copy(choice: &Assignment, shown: Option<&Place>) -> bool {
    matches!(choice.workspace, Some(LaunchWorkspace::SystemCopy {})) || shown == Some(&Place::SystemCopy)
}

pub(super) enum Selection {
    Current(u64, Box<TurnDelegate>),
    Earlier {
        standing: StandingChoices,
        limits: Vec<TurnDelegate>,
    },
}

#[derive(Default)]
pub(super) struct ChosenTargets<'a> {
    limits: &'a [TurnDelegate],
    standing: &'a [StandingChoice],
    available: Vec<&'a StandingChoice>,
}

impl Selection {
    pub(super) fn targets(&self) -> ChosenTargets<'_> {
        match self {
            Self::Current(_, target) => ChosenTargets {
                limits: std::slice::from_ref(target.as_ref()),
                ..ChosenTargets::default()
            },
            Self::Earlier { standing, limits } => ChosenTargets {
                limits,
                standing: &standing.saved,
                available: standing
                    .saved
                    .iter()
                    .filter(|item| !standing.pending && item.remote.is_none() && item.system_copy)
                    .collect(),
            },
        }
    }
}

impl ChosenTargets<'_> {
    pub(super) fn take_access(
        &mut self,
        request: &DelegateGroup,
        index: usize,
        shown: Option<&Proposed>,
    ) -> Option<DelegateAccess> {
        let choice = &request.assignments[index];
        let retry = in_system_copy(choice, shown.and_then(Proposed::place))
            && take_retry(&mut self.available, request, index, shown).is_some();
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
    pub(super) fn assignment_selection(&self, request: &DelegateGroup) -> Result<Selection, RequestOutcome> {
        let record = self.recorded();
        if let Some((turn, target)) = record.turn_delegate(&request.thread, request.turn).map_err(storage)? {
            return Ok(Selection::Current(turn, Box::new(target)));
        }
        let standing = record
            .standing_choices(&request.thread, request.turn)
            .map_err(storage)?;
        let limits = record.report_limits(&request.thread, request.turn).map_err(storage)?;
        Ok(Selection::Earlier { standing, limits })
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
        !item.retried && item.system_copy == system_copy && matches_retry(request, &item.target, index, member)
    })?;
    Some(remaining.swap_remove(matched))
}

fn keep_refused(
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
    let mut claim = |indices: &[usize]| {
        let mut claimed = Vec::new();
        let mut changed = Vec::new();
        for &index in indices {
            if let Some(item) = take_retry(&mut remaining, request, index, Some(&members[index])) {
                claimed.push((index, item));
            } else {
                changed.push(index);
            }
        }
        for index in changed {
            let assignment = &request.assignments[index];
            let was_refused = refused.contains(&index);
            let keep_role = was_refused
                && chosen
                    .iter()
                    .any(|item| item.remote.is_none() && names(item, assignment));
            let matching = remaining
                .iter()
                .enumerate()
                .filter(|(_, item)| {
                    item.target.chosen_access(assignment).is_some() && (!keep_role || names(item, assignment))
                })
                .min_by_key(|(_, item)| {
                    let reserved = request.assignments.iter().any(|other| names(item, other));
                    (
                        item.role() != assignment.role.as_deref(),
                        reserved,
                        item.retried,
                        item.target.access.limited() != was_refused,
                    )
                });
            if let Some((at, _)) = matching {
                claimed.push((index, remaining.swap_remove(at)));
            }
        }
        claimed
    };
    let started = claim(starts);
    let kept = claim(refused);
    request
        .replaces
        .retain(|task| kept.iter().all(|(_, item)| task != &item.task));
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

impl Selection {
    pub(super) fn apply(&self, request: &mut DelegateGroup, members: &[Proposed]) {
        if let Self::Earlier { standing, .. } = self
            && request.replaces.is_empty()
        {
            let chosen = &standing.saved;
            if !standing.pending && chosen.iter().all(|item| item.remote.is_none()) {
                let mut remaining: Vec<_> = chosen.iter().collect();
                request.retries = members
                    .iter()
                    .enumerate()
                    .map(|(index, member)| {
                        take_retry(&mut remaining, request, index, Some(member)).map(|item| item.task.clone())
                    })
                    .collect::<Option<Vec<_>>>()
                    .unwrap_or_default();
            }
            return;
        }
        let (starts, refused): (Vec<_>, Vec<_>) =
            (0..members.len()).partition(|&index| members[index].place().is_some());
        request.unapproved = refused.iter().map(|&index| (index, None)).collect();
        match self {
            Self::Current(turn, target) => request.message_choice = Some((*turn, target.clone())),
            Self::Earlier { standing, .. } if !refused.is_empty() => {
                keep_refused(request, members, &standing.saved, &starts, &refused);
            }
            Self::Earlier { .. } => {}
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
