use super::super::proposed::{Given, Proposed};
use super::super::thread_access::acts_freely;
use super::{ReviewRequester, Service, ThreadMeta};
use crate::store::ReviewGroup;
use crowbar_protocol::lever::{AccessMode, Assignment, DelegationWhen, TurnDelegate, mode_description, mode_name};
use std::fmt::Write as _;

pub(in crate::service) struct Proposal {
    pub(in crate::service) request: ReviewGroup,
    pub(in crate::service) members: Vec<Proposed>,
    pub(in crate::service) work: String,
    pub(in crate::service) cwd: String,
    pub(in crate::service) allowed: bool,
    freely: bool,
}

pub(in crate::service) struct Card {
    pub(in crate::service) title: String,
    pub(in crate::service) detail: String,
    pub(in crate::service) replaces: Vec<String>,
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

pub(super) fn access_name(mode: &str) -> String {
    AccessMode::parse(mode).map_or_else(|| mode_name(mode, &[]), AccessMode::display_name)
}

fn same_target(target: &TurnDelegate, choice: &Assignment) -> bool {
    target.matches_assignment(&choice.instance, &choice.model, &choice.effort)
}

impl Service {
    pub(in crate::service) fn proposal(
        &self,
        parent: ThreadMeta,
        request: ReviewGroup,
    ) -> Result<Proposal, super::RequestOutcome> {
        let members = self.propose(&ReviewRequester::Agent, &parent, &request)?;
        Ok(Proposal {
            work: self.describe_work(&parent, &request, &members),
            freely: self.parent_acts_freely(&request.thread, &parent),
            allowed: false,
            cwd: parent.cwd,
            request,
            members,
        })
    }

    pub(super) fn asks_before_delegating(&self) -> bool {
        !self
            .delegation_settings()
            .is_some_and(|settings| settings.when == DelegationWhen::WheneverUseful)
    }

    pub(super) fn parent_acts_freely(&self, thread: &str, parent: &ThreadMeta) -> bool {
        acts_freely(&self.access_now(thread, &parent.mode))
    }

    fn describe_work(&self, parent: &ThreadMeta, request: &ReviewGroup, members: &[Proposed]) -> String {
        let mut text = String::new();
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
            let (given, chosen) = match member {
                Proposed::Refused { reason, .. } => {
                    let _ = write!(text, "Won’t start: {reason}");
                    continue;
                }
                Proposed::Start { given, chosen } => (given, chosen),
            };
            let (access, allows, why) = match given {
                Given::Parent(mode) => (access_name(mode), mode_description(mode), None),
                Given::Limited(access, why) => (access.label().to_owned(), access.description().to_owned(), *why),
            };
            let _ = write!(text, "{}\nAccess: {access}\n{allows}", parent.cwd);
            if let Some(why) = why {
                let _ = write!(text, "\n{why}");
            }
            if let Some(chosen) = chosen {
                let _ = write!(text, "\nThis is more than you chose for it: {}", chosen.label());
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
        let replaced = self.replaced_choice(request);
        let asks_first = self.asks_before_delegating();
        let access_asks = proposal
            .members
            .iter()
            .any(|member| member.needs_the_person(proposal.freely));
        let unread = replaced.is_err();
        let replaced = replaced.unwrap_or_default();
        if !(asks_first || unread || access_asks || replaced.is_some()) {
            return None;
        }
        let starting = proposal
            .members
            .iter()
            .filter(|member| matches!(member, Proposed::Start { .. }))
            .count();
        let title = crate::mcp::work_approval_title(starting);
        let (detail, replaces) = match replaced {
            Some(choice) => (
                format!(
                    "Requested: {}\nProposed: {}\n\n{}",
                    choice.requested, choice.proposed, proposal.work
                ),
                choice.tasks,
            ),
            None => (proposal.work.clone(), Vec::new()),
        };
        Some(Card {
            title,
            detail,
            replaces,
        })
    }

    fn replaced_choice(&self, request: &ReviewGroup) -> Result<Option<Replaced>, String> {
        let (thread, turn) = (request.thread.as_str(), request.turn);
        if let Some(requested) = self.recorded().turn_delegate(thread, turn)? {
            let exact = matches!(request.assignments.as_slice(), [choice] if same_target(&requested, choice));
            let already_assigned = self
                .recorded()
                .turn_has_other_review(thread, turn, &request.key)
                .unwrap_or(true)
                || self.has_pending_review_assign(thread, turn, &request.key);
            if exact && !already_assigned {
                return Ok(None);
            }
            let mut proposed = target_names(&request.assignments);
            if already_assigned && request.assignments.len() == 1 {
                proposed.insert_str(0, "additional assignment: ");
            }
            return Ok(Some(Replaced {
                requested: requested.label(),
                proposed,
                tasks: Vec::new(),
            }));
        }
        let chosen = self.recorded().standing_choices(thread, turn)?;
        let kept = request
            .assignments
            .iter()
            .all(|choice| chosen.iter().any(|(_, target)| same_target(target, choice)));
        if chosen.is_empty() || kept {
            return Ok(None);
        }
        let mut requested = Vec::new();
        let mut tasks = Vec::new();
        for (task, mut target) in chosen {
            if let Some(instance) = self.instance_config(&target.instance) {
                target.name.clone_from(&instance.name);
            }
            let label = target.label();
            if !requested.contains(&label) {
                requested.push(label);
            }
            tasks.push(task);
        }
        Ok(Some(Replaced {
            requested: requested.join(", "),
            proposed: target_names(&request.assignments),
            tasks,
        }))
    }
}
