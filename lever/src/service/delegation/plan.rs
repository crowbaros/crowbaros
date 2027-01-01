use super::super::delegate_access::{FORBIDS_CHILD, MUST_ASK, continued, continued_mode, give, opened, same_harness};
use super::super::instances::{AssignmentCheck, CopyOrders, ProjectResult};
use super::super::proposed::{AssignmentChoices, Given, Place, Proposed};
use super::super::wire::RequestOutcome;
use super::copies::{Taken, not_made};
use super::ordinary::{CHANGED, Giving};
use super::place::{ONLY_READS, chosen_place, still_possible};
use super::refusal::{Refusal, UNVERIFIED, denied};
use super::selection::{ChosenTargets, in_system_copy};
use super::{
    CatalogDirectory, CheckedFolder, DelegatePlan, DelegateRequester, DelegateStatus, FolderFingerprint, ProjectError,
    Service, ThreadMeta, factory, refused, storage, told_to_agent,
};
use crate::store::{ChosenCopy, CopyRoot, DelegateGroup};
use crowbar_protocol::lever::{
    Assignment, DelegateAccess, DelegateModel, HarnessInstanceConfig, LaunchWorkspace, ProjectDelegation, Teammate,
    mode_can_write, same_access,
};

pub(super) const UNREVIEWED: &str = "This harness has no Auto mode. Nothing will review this delegate’s work.";
const CHOICE_CHANGED: &str =
    "Lever couldn’t confirm the person’s choice of delegate. Nothing was sent. Give the work again.";
const BUSY: &str = "This child is busy. Wait for it to finish or start fresh.";
const GIVEN_UPWARD: &str = "A thread can’t give work to itself or to a thread above it. Start a fresh one.";
const NOT_CONTINUED: &str =
    "Choose an idle child of this parent with the same folder, harness, Model and effort, or start fresh.";
const CANNOT_WRITE: &str = "This assignment names files to change, and a delegate here could only read.";
const CANNOT_EXCHANGE: &str =
    "This harness can’t exchange messages with read-only access. Give it the parent’s access or leave messages off.";
const CALLER_UNPROVEN: &str = "This harness can’t prove which session is calling, so it can’t exchange messages.";
const HAS_LESS: &str = "This child has less access than this thread.";
const ASKED_FOR_LESS: &str = "The Agent asked for less access than was chosen for this target.";
const KEEPS_ITS_MESSAGES: &str = "This child can’t change how it exchanges messages. Start a fresh one.";

pub(in crate::service) enum DelegatePlans {
    CheckBindings,
    Copies(CopyOrders, usize),
    Ready(Vec<DelegatePlan>, Option<FolderFingerprint>, u8),
}

fn takes_files(choice: &Assignment, can_write: bool) -> Result<(), Refusal> {
    if can_write || choice.files.is_empty() {
        Ok(())
    } else {
        Err(denied(CANNOT_WRITE))
    }
}

pub(super) struct Planning<'a> {
    pub(super) request: Option<&'a DelegateGroup>,
    pub(super) limits: Vec<&'a ProjectDelegation>,
    pub(super) directory: CatalogDirectory<'a>,
    pub(super) folder: &'a CheckedFolder,
    pub(super) result: &'a ProjectResult,
    pub(super) bindings_checked: bool,
}

fn offers(
    status: DelegateStatus,
    detail: Option<&str>,
    models: &[DelegateModel],
    model: &str,
    effort: &str,
) -> Result<(), Refusal> {
    let unavailable = |reason: &str| Err(Refusal::Unavailable(reason.to_owned()));
    if status != DelegateStatus::Available {
        return match detail {
            Some(detail) => unavailable(detail),
            None => Err(Refusal::Status(status)),
        };
    }
    let Some(offered) = models.iter().find(|offered| offered.id == model) else {
        return unavailable("This harness does not offer the requested Model in the parent’s folder.");
    };
    if offered
        .efforts
        .as_ref()
        .is_some_and(|levels| levels.iter().any(|level| level == effort))
    {
        Ok(())
    } else {
        unavailable("That effort is unavailable for this task. Check the available targets.")
    }
}

fn starting(
    requester: &DelegateRequester,
    request: &DelegateGroup,
    proposed: &[Proposed],
) -> Result<usize, RequestOutcome> {
    let mut count = 0;
    let mut denials: Vec<&str> = Vec::new();
    let mut unavailable = Vec::new();
    for (index, (member, choice)) in proposed.iter().zip(&request.assignments).enumerate() {
        match member {
            Proposed::Start { .. } => count += 1,
            Proposed::Refused {
                reason,
                unavailable: true,
                ..
            } => unavailable.push(format!("Assignment {} ({}): {reason}", index + 1, choice.instance)),
            Proposed::Refused { reason, .. } if !denials.contains(&reason.as_str()) => denials.push(reason),
            Proposed::Refused { .. } => {}
        }
    }
    if count > 0 && ((!request.alternatives && request.team.is_none()) || count == request.assignments.len()) {
        return Ok(count);
    }
    let denials = denials.join("\n");
    if unavailable.is_empty() {
        return Err(refused(&denials));
    }
    if denials.is_empty() {
        return Err(requester.unavailable(&unavailable.join("\n")));
    }
    let unavailable = unavailable.join("\n");
    let unavailable = match requester {
        DelegateRequester::Person => unavailable.as_str(),
        DelegateRequester::Agent { models_unread } => told_to_agent(&unavailable, models_unread),
    };
    Err(refused(&format!("{denials}\n{unavailable}")))
}

impl Service {
    pub(super) fn check_read_only_brief(&self, request: &DelegateGroup) -> Result<(), RequestOutcome> {
        if self.recorded().protected_brief(request).map_err(storage)? {
            return Err(refused(
                "This turn used project notes. Read-only delegates cannot receive a brief from it. Give the work in a separate message without notes.",
            ));
        }
        Ok(())
    }

    pub(super) fn propose_for_person(
        &self,
        parent: &ThreadMeta,
        request: &DelegateGroup,
    ) -> Result<Vec<Proposed>, RequestOutcome> {
        self.propose_with_targets(
            &DelegateRequester::Person,
            parent,
            request,
            None,
            ChosenTargets::default(),
        )
    }

    fn check_proposal(
        &self,
        requester: &DelegateRequester,
        parent: &ThreadMeta,
        check: &mut AssignmentCheck,
    ) -> Result<(Vec<Proposed>, Option<AssignmentChoices>), RequestOutcome> {
        let request = &mut *check.request;
        let selection = match requester {
            DelegateRequester::Person => None,
            DelegateRequester::Agent { .. } => Some(self.assignment_selection(request)?),
        };
        let targets = selection.as_ref().map_or_default(AssignmentChoices::targets);
        let proposed = self.propose_with_targets(requester, parent, request, Some(&check.proposed), targets)?;
        let changed = |(now, shown): (&Proposed, &Proposed)| matches!(now, Proposed::Start { .. }) && now != shown;
        if proposed.len() != check.proposed.len() || proposed.iter().zip(&check.proposed).any(changed) {
            return Err(refused(CHANGED));
        }
        if selection
            .as_ref()
            .is_some_and(|choices| !choices.selection_current(request, &check.proposed, check.reviewed.as_deref()))
        {
            return Err(refused(CHOICE_CHANGED));
        }
        Ok((proposed, selection))
    }

    pub(super) fn propose_with_targets(
        &self,
        requester: &DelegateRequester,
        parent: &ThreadMeta,
        request: &DelegateGroup,
        shown: Option<&[Proposed]>,
        mut targets: ChosenTargets<'_>,
    ) -> Result<Vec<Proposed>, RequestOutcome> {
        if request.team.is_some() && request.team_offer.is_none() {
            return Err(refused("Check the team before giving it work."));
        }
        let needed = request.assignments.len();
        if request.alternatives
            && let Some(budget) = self.project_budget(&request.thread)?
            && budget.available() < needed
        {
            let next = if usize::from(budget.limit) < needed {
                "Choose fewer versions or check this project’s limit."
            } else {
                "Try again when enough places are free."
            };
            return Err(refused(&format!(
                "This project has {} of {} places free. The {needed} versions need to start together. Nothing was sent. {next}",
                budget.available(),
                budget.limit
            )));
        }
        let giving = self.giving(&request.thread, parent)?;
        let mut proposed = Vec::with_capacity(needed);
        for (index, choice) in request.assignments.iter().enumerate() {
            let shown = shown.and_then(|shown| shown.get(index));
            let place = shown.and_then(Proposed::place);
            let (chosen, retry) = targets.access(request, index, place);
            let mut member = match self.propose_one(&giving, parent, request, (index, place), chosen) {
                Ok(Proposed::Start {
                    given: Given::Limited(access, Some(why)),
                    ..
                }) if matches!(requester, DelegateRequester::Person) => {
                    return Err(refused(&format!(
                        "{why} Nothing was sent. Give an access this harness offers, such as {}, to go on.",
                        access.id()
                    )));
                }
                Ok(member) => member,
                Err(refusal) => refusal.recorded(choice.access.or(chosen))?,
            };
            member.refuse_after(&choice.after, &proposed);
            if member.place().is_some() {
                targets.start(retry);
            }
            if place.is_none()
                && let (Proposed::Refused { access, .. }, Some(limit)) = (&mut member, chosen)
                && access.exceeds(limit)
            {
                *access = limit;
            }
            proposed.push(member);
        }
        if shown.is_none() {
            self.choose_places(parent, request, &mut proposed)?;
        }
        starting(requester, request, &proposed)?;
        Ok(proposed)
    }

    fn return_mode(
        &self,
        child: &str,
        giving: &Giving<'_>,
        inst: &HarnessInstanceConfig,
        needed: Option<&str>,
        forbidden: &[String],
    ) -> Result<String, Refusal> {
        let mut link = self.child_link(child)?;
        if factory::is_auto(&giving.mode)
            && factory::auto_mode(inst.kind).is_none()
            && super::super::thread_access::acts_freely(&link.own_mode)
            && link.instance == inst.id
        {
            link.parent_allows_unreviewed = true;
        }
        let held = self.held_mode(&link, &self.troubles_above(&link))?;
        let mode = continued_mode(&link.own_mode, held, needed).map_err(denied)?;
        if forbidden.contains(&mode) {
            return Err(denied(FORBIDS_CHILD));
        }
        Ok(mode)
    }

    fn check_model_mode(&self, instance: &str, cwd: &str, model: &str, mode: &str) -> Result<(), Refusal> {
        if factory::is_auto(mode)
            && let Some(reason) = self.auto_unavailable(instance, cwd, Some(model))
        {
            return Err(Refusal::Access(reason.to_owned()));
        }
        Ok(())
    }

    fn propose_one(
        &self,
        giving: &Giving<'_>,
        parent: &ThreadMeta,
        request: &DelegateGroup,
        (member, shown): (usize, Option<&Place>),
        chosen: Option<DelegateAccess>,
    ) -> Result<Proposed, Refusal> {
        let choice = &request.assignments[member];
        self.delegate_permission(&choice.instance, Some(&[]))
            .map_err(Refusal::Status)?;
        let inst = self
            .instance_config(&choice.instance)
            .ok_or_else(|| Refusal::Unavailable("There is no such harness.".into()))?;
        if !inst.enabled {
            return Err(Refusal::Status(DelegateStatus::Off));
        }
        let earlier = match &choice.continue_child {
            Some(child) if self.review_reserved(child, self.slot(request, member)) => return Err(denied(BUSY)),
            Some(child) => {
                let access = self.idle_child(&request.thread, child)?;
                if !self.recorded().same_member(request, choice).map_err(storage)? {
                    return Err(denied(crate::store::DIFFERENT_MEMBER));
                }
                Some((child, access))
            }
            None => None,
        };
        let asked = match earlier {
            Some((_, saved)) => Some(continued(saved, choice.access).map_err(denied)?),
            None => choice.access.or(chosen),
        };
        let offer = self.read_only_offer(inst, &parent.cwd);
        let forbidden = self.delegate_policy(giving, inst, &parent.cwd);
        let given = give(
            Some(&giving.giver()),
            same_harness(giving.instance, inst),
            inst.kind,
            asked,
            offer,
            if earlier.is_some() { &[] } else { &forbidden },
        )
        .map_err(|reason| {
            if offer.is_err() && asked != Some(DelegateAccess::Parent) {
                Refusal::Unavailable(reason)
            } else {
                Refusal::Access(reason)
            }
        })?;
        let system_copy = in_system_copy(choice, shown);
        let given = if system_copy {
            if earlier.is_some()
                || request.messages
                || request.alternatives
                || request.fleet.is_some()
                || !choice.files.is_empty()
                || !given.writes()
                || chosen.is_some_and(DelegateAccess::limited)
            {
                return Err(denied(super::system::REQUIRES_WRITE));
            }
            let access = self.system_copy_access(giving, inst, &parent.cwd).map_err(denied)?;
            Given::Limited(access, None)
        } else {
            given
        };
        let given = match given {
            Given::Limited(access, why) => {
                self.check_read_only_brief(request)?;
                takes_files(choice, false)?;
                if request.messages && !factory::can_collaborate(inst.kind) {
                    return Err(Refusal::Request(refused(CANNOT_EXCHANGE)));
                }
                if let Some((child, _)) = earlier {
                    let session = self.recorded().limited_session(child, &inst.id);
                    if session.is_ok_and(|session| session.is_some_and(|s| s.collaborate != request.messages)) {
                        return Err(denied(KEEPS_ITS_MESSAGES));
                    }
                }
                Given::Limited(access, why)
            }
            Given::Parent(mode) => {
                if request.messages && self.callers_unknown(None, inst).is_some() {
                    return Err(Refusal::Request(refused(CALLER_UNPROVEN)));
                }
                let mode = match earlier {
                    Some((child, _)) => {
                        let needed = (choice.access == Some(DelegateAccess::Parent)).then_some(mode.as_str());
                        self.return_mode(child, giving, inst, needed, &forbidden)?
                    }
                    None => mode,
                };
                self.check_model_mode(&inst.id, &parent.cwd, &choice.model, &mode)?;
                takes_files(choice, mode_can_write(&mode))?;
                Given::Parent(mode)
            }
        };
        if choice.role.is_some() {
            let role = request
                .role(choice)
                .ok_or_else(|| denied("Check the saved role and try again."))?;
            let project = self.recorded().delegation_project(&request.thread).map_err(storage)?;
            if self.definition_context(&choice.instance, project) != role.context {
                return Err(denied("The project or role scope changed. Choose the role again."));
            }
            let mode = match &given {
                Given::Parent(mode) => mode.as_str(),
                Given::Limited(..) => "",
            };
            if let Some(reason) = role.offer.requires.refusal(given.access(), mode) {
                return Err(denied(format!("{}. {reason}", role.offer.name)));
            }
        }
        if system_copy {
            return Ok(Proposed::Start {
                given,
                chosen: None,
                less: None,
                place: Place::SystemCopy,
            });
        }
        let writes = given.writes();
        let copied = || {
            let copied = self.copied_folder(&request.thread, parent, &giving.mode, None)?;
            Ok(copied.root().to_owned())
        };
        let place = match (earlier, shown) {
            (Some((child, _)), _) => {
                let place = self.own_place(child)?;
                if choice.workspace.is_some() {
                    if self.recorded().has_alternative(child).map_err(storage)? {
                        return Err(denied(
                            "This version keeps its starting files for comparison. Omit workspace to revise it or start a new copy.",
                        ));
                    }
                    if !writes {
                        return Err(denied(ONLY_READS));
                    }
                    if !matches!(&place, Place::Own(copy) if copy.git.as_ref().is_some_and(|git| git.base_revision.is_some()))
                    {
                        return Err(denied(
                            "This child has no copy with a Git commit to update. Start a fresh child in a new copy.",
                        ));
                    }
                }
                place
            }
            (None, Some(shown)) => still_possible(shown, writes, copied)?,
            (None, None) if request.alternatives && choice.workspace.is_none() => {
                chosen_place(Some(&LaunchWorkspace::Copy(Box::default())), writes, copied)?
            }
            (None, None) => chosen_place(choice.workspace.as_ref(), writes, copied)?,
        };
        let gets = given.access();
        let less = match &given {
            _ if chosen.is_some_and(|chosen| chosen.exceeds(gets)) => Some(ASKED_FOR_LESS),
            Given::Parent(mode) if factory::is_auto(&giving.mode) && super::super::thread_access::acts_freely(mode) => {
                Some(UNREVIEWED)
            }
            Given::Parent(mode)
                if !same_access(&giving.mode, mode) && !(factory::is_auto(&giving.mode) && factory::is_auto(mode)) =>
            {
                Some(HAS_LESS)
            }
            _ => None,
        };
        Ok(Proposed::Start {
            given,
            chosen: chosen.filter(|chosen| asked != Some(*chosen) && gets.exceeds(*chosen)),
            less,
            place,
        })
    }

    fn own_place(&self, child: &str) -> Result<Place, Refusal> {
        match self.recorded().thread_copy(child) {
            Ok(copy) => Ok(copy.map_or(Place::Folder, Place::Own)),
            Err(ProjectError::Storage(error)) => Err(Refusal::Request(storage(error))),
            Err(error) => Err(denied(error.message())),
        }
    }

    pub(in crate::service) fn plan_delegates(
        &self,
        check: &mut AssignmentCheck,
        requester: &DelegateRequester,
        parent: &ThreadMeta,
        result: &ProjectResult,
        folder: &CheckedFolder,
    ) -> Result<DelegatePlans, RequestOutcome> {
        let request = &*check.request;
        if request.is_outgoing() {
            if matches!(requester, DelegateRequester::Agent { .. }) {
                let Some(review) = check.reviewed.as_deref() else {
                    return Err(refused(MUST_ASK));
                };
                self.check_handoff(request)?;
                let choices = self.assignment_selection(request)?;
                if !choices.covers_card(review, request, &request.replaces) {
                    return Err(refused(CHOICE_CHANGED));
                }
                check.request.evidence = Some(choices.evidence);
            }
            return self.plan_outgoing(&check.request, parent, &check.folders, result);
        }
        if let Some(crate::store::FleetGroup::Incoming { id, .. }) = &request.fleet
            && let Some(goal) = &id.goal
            && self.linked_task_copy(&request.thread, &goal.place, result)? != goal.copy
        {
            return Err(refused(
                "The selected copy changed. Inspect the assignment destination again.",
            ));
        }
        if request.fleet.is_some() && !self.allows_paired_work(&request.thread) {
            return Err(refused("The destination thread stopped. Start no new work there."));
        }
        let (mut proposed, selection) = self.check_proposal(requester, parent, check)?;
        let request = &*check.request;
        let freely = self.parent_acts_freely(&request.thread, parent);
        if self.needs_unreviewed_consent(&request.thread, parent, &proposed)?
            && !(check.allowed && request.allow_unreviewed.as_ref() == Some(&parent.mode))
        {
            return Err(refused(
                "This delegate needs Full access without review. Ask the Agent in this thread to give the work, or choose read-only access.",
            ));
        }
        if !check.allowed && proposed.iter().any(|member| member.needs_the_person(freely)) {
            return Err(refused(CHANGED));
        }
        if check.prepared
            && !check.allowed
            && matches!(requester, DelegateRequester::Agent { .. })
            && self.asks_before_delegating()
        {
            return Err(refused(MUST_ASK));
        }
        let planning = Planning {
            request: Some(request),
            limits: self.delegate_project_limits(&parent.cwd, &check.folders, result.matches())?,
            directory: self.delegate_directory(Some(&request.thread), &parent.cwd, result)?,
            folder,
            result,
            bindings_checked: check.targets.is_some(),
        };
        let budget = self.checked_project_budget(&request.thread, planning.directory)?;
        let mut places = budget.map_or(usize::MAX, |capacity| capacity.available());
        let until = self.time_for_copies(check);
        let mut orders = Vec::new();
        let mut plans = Vec::new();
        let mut targets = std::collections::BTreeSet::new();
        for (index, choice) in request.assignments.iter().enumerate() {
            let (earlier, rest) = proposed.split_at_mut(index);
            let member = &mut rest[0];
            member.refuse_after(&choice.after, earlier);
            let why = member.why();
            if let Proposed::Start { given, place, .. } = member {
                let planned = self.plan_delegate(&planning, choice, given).and_then(|mut plan| {
                    if *place == Place::SystemCopy {
                        plan.place_in_system_copy().map_err(denied)?;
                    }
                    if places == 0 && (request.fleet.is_some() || request.messages || choice.continue_child.is_some()) {
                        return Err(Refusal::Request(refused(
                            "This project has too few places to start this group. Wait for a place or give fresh tasks without messages.",
                        )));
                    }
                    if places == 0 || !choice.after.is_empty() {
                        return Ok(DelegatePlan::Waits {
                            access: plan.access(),
                            mode: plan.mode(),
                            tools: plan.tools(),
                            allowed: check.allowed,
                            why,
                            copy: self.later_copy(check, index, parent, place, &plan, result)?,
                        });
                    }
                    match (self.taken(check, index, place, result)?, &mut plan) {
                        (Taken::Folder, _) => {}
                        (Taken::Copy(taken), DelegatePlan::Parent { copy, .. }) => *copy = Some(taken),
                        (Taken::ToMake(options, update), DelegatePlan::Parent { .. }) => {
                            let order = self
                                .copy_order(&request.thread, parent, folder, (choice, &options), until, None)
                                .map(|mut order| {
                                    order.update = update;
                                    order
                                });
                            orders.push((index, order));
                        }
                        _ => return Err(denied(ONLY_READS)),
                    }
                    Ok(plan)
                });
                match planned {
                    Ok(plan @ DelegatePlan::Waits { .. }) => {
                        plans.push(plan);
                        continue;
                    }
                    Ok(mut plan) => {
                        places -= 1;
                        plan.explain(why);
                        if self.binding_needed(choice, &plan) {
                            targets.insert(choice.instance.clone());
                        }
                        plans.push(plan);
                        continue;
                    }
                    Err(refusal) => {
                        *member = refusal.recorded(Some(given.chosen_access(place)))?;
                    }
                }
            }
            if let Proposed::Refused { access, reason, .. } = member {
                let chosen_mode = match &check.proposed[index] {
                    Proposed::Start {
                        given: Given::Parent(mode),
                        ..
                    } if !access.limited() => Some(mode.clone()),
                    _ => None,
                };
                let selected = matches!(requester, DelegateRequester::Person) || request.retries.contains_key(&index);
                let system_copy = !access.limited()
                    && (selected && in_system_copy(choice, None)
                        || check.allowed && check.proposed[index].place() == Some(&Place::SystemCopy));
                plans.push(DelegatePlan::Refused {
                    access: *access,
                    system_copy,
                    chosen_mode,
                    reason: reason.clone(),
                });
            }
        }
        let count = starting(requester, request, &proposed)?;
        self.require_room(&request.thread, Some(request), count)?;
        let catalog = planning.directory.fingerprint();
        if let Some((original, expected)) = &mut check.targets {
            if original == folder && !targets.is_subset(expected) {
                expected.extend(targets);
                return Ok(DelegatePlans::CheckBindings);
            }
            if original != folder || !result.bindings_current(self, &targets) {
                return Err(requester.unavailable(UNVERIFIED));
            }
        } else if !targets.is_empty() {
            check.targets = Some((folder.clone(), targets));
            return Ok(DelegatePlans::CheckBindings);
        }
        if !orders.is_empty() {
            return Ok(DelegatePlans::Copies(orders, count));
        }
        if !request.matching_alternatives(&plans) {
            return Err(refused(
                "The versions didn’t start alike. No brief was sent. Check the starting point and exclusions, then try again when the project is still.",
            ));
        }
        let limit = budget.map_or_else(|| self.assignment_limit(None), |capacity| capacity.limit);
        if let Some(choices) = selection {
            if !choices.admit_replacements(&mut check.request, &plans, check.reviewed.as_deref()) {
                return Err(refused(CHOICE_CHANGED));
            }
            check.request.evidence = Some(choices.evidence);
        }
        Ok(DelegatePlans::Ready(plans, catalog, limit))
    }

    fn later_copy(
        &self,
        check: &AssignmentCheck,
        index: usize,
        parent: &ThreadMeta,
        place: &Place,
        plan: &DelegatePlan,
        result: &ProjectResult,
    ) -> Result<Option<Box<ChosenCopy>>, Refusal> {
        match (place, plan) {
            (Place::Folder | Place::SystemCopy, _) => Ok(None),
            (Place::Copy { options, why, .. }, DelegatePlan::Parent { .. }) => {
                let choice = &check.request.assignments[index];
                let project = match self.taken(check, index, place, result)? {
                    Taken::Copy(taken) => taken.copy.source,
                    Taken::ToMake(_, None) => {
                        self.copy_ready(&check.request.thread, parent, (choice, options), None)
                            .map_err(|error| not_made(error.message(), why.is_some()))?
                            .copied
                            .source
                    }
                    _ => return Err(denied(UNVERIFIED)),
                };
                let managed = result.checked_copy.as_ref().map(|(copy, _)| copy.working.clone());
                Ok(Some(Box::new(ChosenCopy {
                    options: (**options).clone(),
                    why: why.clone(),
                    root: CopyRoot { project, managed },
                })))
            }
            _ => Err(denied(ONLY_READS)),
        }
    }

    pub(super) fn binding_needed(&self, choice: &Assignment, plan: &DelegatePlan) -> bool {
        let verification = self.limited_verification(&choice.instance);
        plan.access().limited()
            && (verification == Some(factory::LimitedVerification::Store)
                || verification.is_some() && choice.continue_child.is_none())
    }

    fn check_ordinary_model(
        &self,
        inst: &HarnessInstanceConfig,
        directory: CatalogDirectory<'_>,
        limits: Option<&[&ProjectDelegation]>,
        model: &str,
        effort: &str,
        mode: &str,
    ) -> Result<(), Refusal> {
        self.check_model_mode(&inst.id, directory.cwd.unwrap_or_default(), model, mode)?;
        let (status, models) = self.ordinary_models(inst, directory, limits);
        offers(status, None, &models, model, effort)
    }

    pub(super) fn plan_delegate(
        &self,
        planning: &Planning<'_>,
        choice: &Assignment,
        given: &Given,
    ) -> Result<DelegatePlan, Refusal> {
        let inst = self
            .instance_config(&choice.instance)
            .ok_or_else(|| Refusal::Unavailable("There is no such harness.".into()))?;
        let name = inst.name.clone();
        match given {
            Given::Limited(access, _) => {
                let target = self.read_only_target(inst, planning.directory, Some(&planning.limits));
                offers(
                    target.status,
                    target.detail.as_deref(),
                    &target.models,
                    &choice.model,
                    &choice.effort,
                )?;
                if let Some(child) = &choice.continue_child {
                    return self.continue_limited(planning, choice, inst, child, *access, name);
                }
                Ok(DelegatePlan::Limited {
                    tools: crate::store::DelegateTools::for_harness(factory::can_collaborate(inst.kind)),
                    child: format!("t-{}", crate::sys::random_hex(6)),
                    name,
                    access: *access,
                    continuation_key: if self.limited_verification(&choice.instance).is_some() {
                        planning.result.first_assignment_key(self, &choice.instance)
                    } else {
                        self.continuation_key_for_instance(&choice.instance)
                            .filter(|key| factory::private_limited_store(key))
                    },
                    session_id: None,
                    why: None,
                })
            }
            Given::Parent(mode) => {
                self.check_ordinary_model(
                    inst,
                    planning.directory,
                    Some(&planning.limits),
                    &choice.model,
                    &choice.effort,
                    mode,
                )?;
                if let Some(child) = &choice.continue_child {
                    return self.continue_ordinary(planning, choice, child, mode, name);
                }
                Ok(DelegatePlan::Parent {
                    child: format!("t-{}", crate::sys::random_hex(6)),
                    name,
                    own_mode: mode.clone(),
                    mode: mode.clone(),
                    session_id: None,
                    why: None,
                    copy: None,
                })
            }
        }
    }

    fn child_link(&self, child: &str) -> Result<crate::store::SideLink, Refusal> {
        self.recorded()
            .delegate_link(child)
            .map_err(storage)?
            .ok_or_else(|| denied(NOT_CONTINUED))
    }

    pub(in crate::service) fn can_update_copy(
        &self,
        parent: &str,
        child: &str,
        copy: &crowbar_protocol::lever::ProjectCopy,
    ) -> bool {
        let record = self.recorded();
        self.idle_child(parent, child).is_ok()
            && record
                .thread_copy(child)
                .is_ok_and(|found| found.as_deref() == Some(copy))
            && record.copy_threads(copy).is_ok_and(|users| {
                users.iter().all(|user| {
                    let id = &user.thread;
                    id == child
                        || !(self.thread_busy(id)
                            || self.has_work_to_stop(id)
                            || self.checking_thread_send(id)
                            || self.pending_discovery_send(id)
                            || self.checking_automatic_start(id)
                            || self.session_wait(id).is_some()
                            || record.holds_work(id)
                            || record.task_pending(id)
                            || record.has_moved_command(id))
                })
            })
    }

    pub(super) fn idle_child(&self, parent: &str, child: &str) -> Result<DelegateAccess, Refusal> {
        let record = self.recorded();
        if child == parent
            || record
                .threads_above(parent)
                .map_err(storage)?
                .iter()
                .any(|id| id == child)
        {
            return Err(denied(GIVEN_UPWARD));
        }
        let task = record
            .task_for_child(child)
            .map_err(storage)?
            .filter(|(of, task)| of == parent && !task.independent && task.system_copy.is_none())
            .map(|(_, task)| task)
            .ok_or_else(|| denied(NOT_CONTINUED))?;
        if self.machine_turns_stopped(child)
            || record.being_deleted(child)
            || record.archived(child).map_err(storage)?
        {
            return Err(denied(NOT_CONTINUED));
        }
        if task.ended.is_none()
            || record.assignment_paused(child).map_err(storage)?
            || !self.free_for_assignment(child)
            || record.return_waits_for_work(child)
        {
            return Err(denied(BUSY));
        }
        Ok(task.access)
    }

    fn session_free(&self, instance: &str, child: &str, session: &str) -> bool {
        !self.recorded().holds_old_session(child)
            && !self.session_owned_or_loading_elsewhere(instance, child, session)
            && !self.session_disputed(instance, session)
    }

    pub(super) fn returning_teammate(
        &self,
        parent: &str,
        directory: CatalogDirectory<'_>,
        limits: Option<&[&ProjectDelegation]>,
        giving: &Giving<'_>,
        mut member: Teammate,
    ) -> Option<Teammate> {
        let cwd = directory.cwd?;
        let child = &member.child;
        if self.idle_child(parent, child).ok()? != member.access {
            return None;
        }
        self.own_place(child).ok()?;
        let inst = self.instance_config(&member.target.instance)?;
        let meta = self.recorded().meta(child).ok()??;
        if meta.has_pending_move() || !self.session_free(&inst.id, child, meta.harness_session_id.as_deref()?) {
            return None;
        }
        if member.access.limited() {
            if member.messages && !factory::can_collaborate(inst.kind)
                || !self.can_resume_limited(inst, meta.session_continuation_key.as_deref()?)
            {
                return None;
            }
        } else {
            give(
                Some(&giving.giver()),
                same_harness(giving.instance, inst),
                inst.kind,
                Some(member.access),
                self.read_only_offer(inst, cwd),
                &[],
            )
            .ok()?;
            let forbidden = self.delegate_policy(giving, inst, cwd);
            let mode = self.return_mode(child, giving, inst, None, &forbidden).ok()?;
            self.check_ordinary_model(
                inst,
                directory,
                limits,
                &member.target.model,
                &member.target.effort,
                &mode,
            )
            .ok()?;
            member.mode = Some(mode);
        }
        Some(member)
    }

    fn can_resume_limited(&self, inst: &HarnessInstanceConfig, saved: &str) -> bool {
        !saved.is_empty()
            && (factory::limited_verification(inst.kind) == Some(factory::LimitedVerification::Store)
                || self
                    .continuation_key_for_instance(&inst.id)
                    .is_some_and(|configured| factory::can_resume_limited(inst.kind, &configured, saved)))
    }

    fn continue_limited(
        &self,
        planning: &Planning<'_>,
        choice: &Assignment,
        inst: &HarnessInstanceConfig,
        child: &str,
        access: DelegateAccess,
        name: String,
    ) -> Result<DelegatePlan, Refusal> {
        let record = self.recorded();
        let unavailable = || denied(NOT_CONTINUED);
        let continuation_key = record
            .meta(child)
            .map_err(storage)?
            .filter(|meta| !meta.has_pending_move())
            .and_then(|meta| meta.session_continuation_key)
            .filter(|key| self.can_resume_limited(inst, key))
            .ok_or_else(unavailable)?;
        if factory::limited_verification(inst.kind) == Some(factory::LimitedVerification::Store)
            && planning.bindings_checked
        {
            self.confirm_child_binding(child, &inst.id, Some(&continuation_key), planning.result)?;
        }
        let request = planning.request.ok_or_else(unavailable)?;
        let session_id = record
            .limited_session_id(request, choice, planning.folder, &continuation_key)
            .map_err(storage)?
            .filter(|session| self.session_free(&inst.id, child, session))
            .ok_or_else(unavailable)?;
        record
            .limited_session(child, &inst.id)
            .map_err(super::session_error)?
            .filter(|session| !session.system_copy && session.access == access)
            .ok_or_else(unavailable)?;
        Ok(DelegatePlan::Limited {
            tools: crate::store::DelegateTools::for_harness(factory::can_collaborate(inst.kind)),
            child: child.into(),
            name,
            access,
            continuation_key: Some(continuation_key),
            session_id: Some(session_id),
            why: None,
        })
    }

    fn continue_ordinary(
        &self,
        planning: &Planning<'_>,
        choice: &Assignment,
        child: &str,
        mode: &str,
        name: String,
    ) -> Result<DelegatePlan, Refusal> {
        let record = self.recorded();
        let request = planning.request.ok_or_else(|| denied(NOT_CONTINUED))?;
        let session_id = record
            .ordinary_session_id(&request.thread, choice, planning.folder)
            .map_err(storage)?
            .filter(|session| self.session_free(&choice.instance, child, session))
            .ok_or_else(|| denied(NOT_CONTINUED))?;
        Ok(DelegatePlan::Parent {
            child: child.into(),
            name,
            mode: mode.to_owned(),
            own_mode: self.child_link(child)?.own_mode,
            session_id: Some(session_id),
            why: None,
            copy: None,
        })
    }

    pub(super) fn limited_choice(
        &self,
        choice: (&str, &str, &str),
        saved: DelegateAccess,
        directory: CatalogDirectory<'_>,
        limits: &[&ProjectDelegation],
    ) -> Result<String, RequestOutcome> {
        let (instance, model, effort) = choice;
        self.delegate_permission(instance, Some(limits))
            .map_err(|status| refused(status.label()))?;
        let inst = self
            .instance_config(instance)
            .ok_or_else(|| refused("There is no such harness."))?;
        let target = self.read_only_target(inst, directory, Some(limits));
        let choice = |outcome| match outcome {
            Err(Refusal::Access(reason) | Refusal::Unavailable(reason)) => Err(refused(&reason)),
            Err(Refusal::Status(status)) => Err(refused(status.label())),
            Err(Refusal::Request(outcome)) => Err(outcome),
            Ok(()) => Ok(()),
        };
        choice(offers(
            target.status,
            target.detail.as_deref(),
            &target.models,
            model,
            effort,
        ))?;
        let offer = self
            .read_only_offer(inst, directory.cwd.unwrap_or_default())
            .map_err(refused)?;
        if opened(inst.kind, offer, saved).is_err() {
            return Err(refused(crate::harness::task_failure::CHANGED));
        }
        Ok(inst.name.clone())
    }
}
