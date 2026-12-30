use super::super::proposed::{Given, Place, Proposed};
use super::super::thread_access::{acts_freely, has_auto};
use super::choice::Elsewhere;
use super::{Service, ThreadMeta};
use crate::store::{DelegateGroup, FleetGroup, StandingChoice};
use crowbar_protocol::lever::{
    Assignment, DelegationWhen, HANDOFF_TITLE, SavedChoice, SavedMember, TurnDelegate, full_mode_name, mode_description,
};
use std::fmt::Write as _;

pub(in crate::service) struct Proposal {
    pub(in crate::service) request: DelegateGroup,
    pub(in crate::service) members: Vec<Proposed>,
    pub(in crate::service) work: String,
    pub(in crate::service) parent: ThreadMeta,
    pub(in crate::service) allowed: bool,
    pub(in crate::service) unreviewed: bool,
    freely: bool,
    selection: Result<Selection, String>,
}

enum Selection {
    Current(Box<TurnDelegate>),
    Earlier(Vec<StandingChoice>),
}

impl Proposal {
    pub(in crate::service) fn definition_blobs(&self) -> Vec<Option<String>> {
        self.request
            .team_offer
            .iter()
            .map(|team| team.blob.clone())
            .chain(self.request.roles.iter().map(|role| role.offer.blob.clone()))
            .collect()
    }
}

pub(in crate::service) struct Card {
    pub(in crate::service) title: String,
    pub(in crate::service) detail: String,
    pub(in crate::service) replaces: Vec<String>,
    pub(in crate::service) elsewhere: Option<Elsewhere>,
}

struct Replaced {
    requested: String,
    proposed: String,
    tasks: Vec<String>,
}

fn target_names(assignments: &[Assignment]) -> String {
    let targets = assignments
        .iter()
        .map(|choice| format!("{} · {} · {}", choice.instance, choice.model, choice.effort))
        .collect::<Vec<_>>()
        .join(", ");
    match assignments.len() {
        1 => targets,
        count => format!("{count} assignments ({targets})"),
    }
}

fn requested_label(target: &TurnDelegate) -> String {
    let mut label = target.label();
    if let Some(saved) = &target.saved {
        for member in &saved.members {
            if member.continue_child.is_none()
                && let Some(mode) = &member.mode
            {
                let _ = write!(label, "\n{} · {}", member.role, full_mode_name(mode));
            }
        }
    }
    label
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

impl Proposal {
    fn matches_member(&self, pick: &SavedMember, index: usize) -> bool {
        let choice = &self.request.assignments[index];
        pick.matches(choice)
            && pick.mode.as_ref().is_none_or(|mode| {
                matches!(&self.members[index], Proposed::Start {given: Given::Parent(actual), ..} if actual == mode)
            })
            && self.request.role(choice).is_some_and(|role| {
                role.offer.source.as_ref().map(|source| &source.selected) == pick.source.as_ref()
                    && pick.blob == role.offer.blob
            })
    }

    fn matches_choice(&self, target: &TurnDelegate) -> bool {
        match &target.saved {
            Some(saved) => {
                matches_team(saved, &self.request)
                    && saved.members.len() == self.request.assignments.len()
                    && saved
                        .members
                        .iter()
                        .enumerate()
                        .all(|(index, pick)| self.matches_member(pick, index))
            }
            None => self.request.assignments.len() == 1 && self.matches_retry(target, 0),
        }
    }

    fn matches_retry(&self, target: &TurnDelegate, index: usize) -> bool {
        let request = &self.request;
        let choice = &request.assignments[index];
        match &target.saved {
            Some(saved) => {
                saved.messages == request.messages
                    && (request.team.is_none() || matches_team(saved, request))
                    && matches!(saved.members.as_slice(), [pick] if self.matches_member(pick, index))
            }
            None => {
                request.team.is_none()
                    && choice.role.is_none()
                    && target.matches_assignment(&choice.instance, &choice.model, &choice.effort)
            }
        }
    }

    fn retry_tasks(&self, chosen: &[StandingChoice]) -> Option<Vec<String>> {
        if chosen.iter().any(|choice| choice.remote.is_some()) {
            return None;
        }
        let mut remaining: Vec<_> = chosen.iter().filter(|item| !item.retried).collect();
        (0..self.request.assignments.len())
            .map(|index| {
                let prior = remaining
                    .iter()
                    .find(|item| self.matches_retry(&item.target, index))?
                    .task
                    .clone();
                remaining.retain(|item| !self.matches_retry(&item.target, index));
                Some(prior)
            })
            .collect()
    }
}

fn starts_after(after: &[u32]) -> Option<String> {
    let positions = std::collections::BTreeSet::from_iter(after);
    let named: Vec<_> = positions.iter().map(ToString::to_string).collect();
    match named.as_slice() {
        [] => None,
        [one] => Some(format!(
            "Starts after {one} has succeeded, without asking again, and gets its result."
        )),
        _ => Some(format!(
            "Starts after {} have succeeded, without asking again, and gets their results.",
            named.join(" and ")
        )),
    }
}

impl Service {
    pub(in crate::service) fn proposal(
        &self,
        parent: ThreadMeta,
        request: DelegateGroup,
        shown: Option<&[Proposed]>,
    ) -> Result<Proposal, super::RequestOutcome> {
        let record = self.recorded();
        let selection = record
            .turn_delegate(&request.thread, request.turn)
            .and_then(|current| match current {
                Some(target) => Ok(Selection::Current(Box::new(target))),
                None => record
                    .standing_choices(&request.thread, request.turn)
                    .map(Selection::Earlier),
            });
        if let Some(FleetGroup::Handoff { assignment, .. }) = &request.fleet {
            self.check_handoff(&request)?;
            self.check_paired_parent(&parent, &request.thread, request.turn, assignment.work.access)?;
            return Ok(Proposal {
                selection,
                work: assignment.handoff_detail(&request.thread, request.purpose.as_deref(), request.goal.as_ref()),
                members: Vec::new(),
                parent,
                request,
                unreviewed: false,
                freely: false,
                allowed: false,
            });
        }
        let members = self.propose(&self.agent_of(&request.thread), &parent, &request, shown)?;
        let unreviewed = self.needs_unreviewed_consent(&request.thread, &parent, &members)?;
        let mut work = self.describe_work(&parent, &request, &members);
        if unreviewed {
            work.insert_str(0, "Nothing will review the work of delegates with Full access. Allow this for harnesses without Auto while this thread stays in Auto?\n\n");
        }
        let mut proposal = Proposal {
            selection,
            work,
            unreviewed,
            freely: self.parent_acts_freely(&request.thread, &parent),
            allowed: false,
            parent,
            request,
            members,
        };
        if let Ok(Selection::Earlier(chosen)) = &proposal.selection
            && proposal.request.replaces.is_empty()
        {
            proposal.request.retries = proposal.retry_tasks(chosen).unwrap_or_default();
        }
        Ok(proposal)
    }

    pub(super) fn asks_before_delegating(&self) -> bool {
        self.delegation_settings()
            .is_none_or(|settings| settings.when != DelegationWhen::WheneverUseful)
    }

    fn auto_parent(&self, thread: &str, parent: &ThreadMeta) -> bool {
        self.instance_config(parent.session_owner())
            .is_some_and(|instance| has_auto(instance.kind, &self.access_now(thread, &parent.mode)))
    }

    pub(super) fn needs_unreviewed_consent(
        &self,
        thread: &str,
        parent: &ThreadMeta,
        members: &[Proposed],
    ) -> Result<bool, super::RequestOutcome> {
        Ok(self.auto_parent(thread, parent)
            && members.iter().any(|member| {
                matches!(member,
                Proposed::Start { given: Given::Parent(mode), .. } if acts_freely(mode))
            })
            && !self.recorded().allows_unreviewed(thread).map_err(super::storage)?)
    }

    pub(super) fn parent_acts_freely(&self, thread: &str, parent: &ThreadMeta) -> bool {
        acts_freely(&self.access_now(thread, &parent.mode))
            || self.auto_parent(thread, parent)
            || matches!(self.recorded().read_only_thread(thread), Ok(Some(_)))
    }

    fn describe_work(&self, parent: &ThreadMeta, request: &DelegateGroup, members: &[Proposed]) -> String {
        let mut text = String::new();
        if let Some(team) = &request.team_offer {
            let _ = writeln!(text, "Team {} · {}\n", team.name, team.source_label());
        }
        if let Some(target) = &request.goal {
            let _ = writeln!(text, "Goal {} · Revision {}\n", target.goal, target.expected_revision);
        }
        if request.alternatives {
            text.push_str("Try each version in its own copy from the same starting files. Choosing a version leaves the project unchanged.\n\n");
        }
        if request.messages {
            text.push_str(if members.len() == 1 {
                "This delegate can exchange messages with this thread.\n\n"
            } else {
                "They can exchange messages with each other and this thread.\n\n"
            });
        }
        if request.earlier_turns {
            text.push_str("Each also gets the text of this thread’s recent turns.\n\n");
        }
        let separate = members.iter().filter_map(Proposed::place).any(Place::separate);
        for (index, (choice, member)) in request.assignments.iter().zip(members).enumerate() {
            if index > 0 {
                text.push_str("\n\n");
            }
            if members.len() > 1 {
                let _ = write!(text, "{}. ", index + 1);
            }
            let name = self
                .instance_config(&choice.instance)
                .map_or(choice.instance.as_str(), |instance| instance.name.as_str());
            let _ = writeln!(text, "{name} · {} · {}", choice.model, choice.effort);
            if let Some(role) = request.role(choice) {
                let _ = write!(text, "Role {} · {}", role.offer.name, role.offer.source_label());
                let _ = writeln!(text, "\n{}\n", role.text);
            }
            let (given, chosen, place) = match member {
                Proposed::Refused { reason, .. } => {
                    let _ = write!(text, "Won’t start: {reason}");
                    continue;
                }
                Proposed::Start {
                    given, chosen, place, ..
                } => (given, chosen, place),
            };
            let (access, allows) = match given {
                Given::Parent(mode) => (full_mode_name(mode), mode_description(mode)),
                Given::Limited(access, _) => (access.label().to_owned(), access.description().to_owned()),
            };
            let place = place.line(&parent.cwd, separate, !choice.after.is_empty());
            let _ = write!(text, "{place}");
            if choice.continue_child.is_some()
                && let Some(id) = choice.workspace.as_ref().and_then(|place| place.update_revision())
            {
                let _ = write!(
                    text,
                    "\nUpdates the copy to commit {id} and keeps ignored build output."
                );
            }
            let _ = write!(text, "\nAccess: {access}\n{allows}");
            if let Some(why) = member.why() {
                let _ = write!(text, "\n{why}");
            }
            if let Some(chosen) = chosen {
                let _ = write!(text, "\nThis is more than you chose for it: {}", chosen.label());
            }
            if let Some(order) = starts_after(&choice.after) {
                let _ = write!(text, "\n{order}");
            }
            let _ = write!(text, "\n\n{}", choice.brief);
            for (label, extra) in [
                ("Context", &choice.context),
                ("Done when", &choice.done_when),
                ("Stop when", &choice.stop_when),
            ] {
                if let Some(extra) = extra {
                    let _ = write!(text, "\n\n{label}: {extra}");
                }
            }
            if !choice.files.is_empty() {
                let _ = write!(text, "\n\nExpected to change: {}", choice.files.join(", "));
            }
            if let Some(child) = &choice.continue_child {
                let _ = write!(text, "\n\nContinues child {child}");
            }
        }
        text
    }

    pub(in crate::service) fn assignment_card(&self, proposal: &Proposal) -> Option<Card> {
        let request = &proposal.request;
        let replaced = self.replaced_choice(proposal);
        let asks_first = self.asks_before_delegating();
        let access_asks = proposal
            .members
            .iter()
            .any(|member| member.needs_the_person(proposal.freely));
        let unread = replaced.is_err();
        let replaced = replaced.unwrap_or_default();
        if !(request.is_outgoing() || asks_first || unread || proposal.unreviewed || access_asks || replaced.is_some())
        {
            return None;
        }
        let starting = proposal
            .members
            .iter()
            .filter(|member| matches!(member, Proposed::Start { .. }))
            .count();
        let (mut detail, replaces) = match replaced {
            Some(choice) => (
                format!(
                    "Requested: {}\nProposed: {}\n\n{}",
                    choice.requested, choice.proposed, proposal.work
                ),
                choice.tasks,
            ),
            None => (proposal.work.clone(), Vec::new()),
        };
        if request.is_outgoing() {
            return Some(Card {
                title: HANDOFF_TITLE.into(),
                detail,
                replaces,
                elsewhere: None,
            });
        }
        if let Some(revision) = request.roles.iter().find_map(|role| role.revision.as_ref()) {
            let _ = write!(detail, "\n\nAgent’s home · Revision {revision}");
        }
        if !request.messages
            && !request.alternatives
            && request.assignments.iter().any(|item| item.continue_child.is_none())
            && let Ok(Some(budget)) = self.project_budget(&request.thread)
            && budget.available() < starting
        {
            detail
                .push_str("\n\nTasks without a project place will wait. Lever checks access again when a place opens.");
            if proposal
                .members
                .iter()
                .any(|member| matches!(member.place(), Some(Place::Copy { .. })))
            {
                detail.push_str(" Lever makes a waiting task’s copy when it starts.");
            }
        }
        Some(Card {
            title: crowbar_protocol::lever::give_work_title(starting),
            detail,
            replaces,
            elsewhere: self.elsewhere(&proposal.parent, request, &proposal.members),
        })
    }

    fn replaced_choice(&self, proposal: &Proposal) -> Result<Option<Replaced>, String> {
        let request = &proposal.request;
        let (thread, turn) = (request.thread.as_str(), request.turn);
        let other_group = || {
            self.recorded()
                .turn_has_other_group(thread, turn, &request.key)
                .unwrap_or(true)
                || self.has_pending_assign(thread, turn, &request.key)
        };
        let chosen = match proposal.selection.as_ref().map_err(Clone::clone)? {
            Selection::Earlier(chosen) => chosen,
            Selection::Current(requested) => {
                let exact = !request.is_outgoing() && proposal.matches_choice(requested);
                let already_assigned = other_group();
                if exact && !already_assigned {
                    return Ok(None);
                }
                let mut proposed = target_names(&request.assignments);
                if already_assigned && request.assignments.len() == 1 {
                    proposed.insert_str(0, "additional assignment: ");
                }
                return Ok(Some(Replaced {
                    requested: requested_label(requested),
                    proposed,
                    tasks: Vec::new(),
                }));
            }
        };
        let retry = !request.is_outgoing() && !request.retries.is_empty()
            && if request.roles.is_empty() {
                !other_group()
            } else {
                !self.has_pending_retry(request)
            };
        if chosen.is_empty() || retry {
            return Ok(None);
        }
        let mut requested = Vec::new();
        let mut tasks = Vec::new();
        for choice in chosen {
            let mut target = choice.target.clone();
            if let Some(remote) = &choice.remote {
                target.name = format!("{} · {}", target.instance, remote.location());
            } else if let Some(instance) = self.instance_config(&target.instance) {
                target.name.clone_from(&instance.name);
            }
            let label = requested_label(&target);
            if !requested.contains(&label) {
                requested.push(label);
            }
            tasks.push(choice.task.clone());
        }
        Ok(Some(Replaced {
            requested: requested.join(", "),
            proposed: target_names(&request.assignments),
            tasks,
        }))
    }
}
