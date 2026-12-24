use super::super::delegate_access::{continued, continued_mode, give, opened, reopened, same_harness};
use super::super::instances::{AssignmentCheck, ProjectResult};
use super::super::proposed::{Given, Proposed};
use super::super::wire::{ReplyFrame, RequestOutcome};
use super::work::{CHANGED, Giving};
use super::{
    CatalogDirectory, FolderFingerprint, NO_ELIGIBLE_HARNESS, ReviewFolder, ReviewPlan, ReviewRequester, ReviewStatus,
    Service, ThreadMeta, factory, refused, require_capacity, storage,
};
use crate::store::ReviewGroup;
use crowbar_protocol::lever::{
    Assignment, DelegateAccess, ErrorCode, HarnessInstanceConfig, ProjectDelegation, ReviewModel, TurnDelegate,
    mode_can_write,
};

const BUSY: &str = "This child is busy. Wait for it to finish or start fresh.";
const NOT_CONTINUED: &str =
    "Choose an idle child of this parent with the same folder, harness, Model and effort, or start fresh.";
const CANNOT_WRITE: &str = "This assignment names files to change, and a delegate here could only read.";
const CANNOT_EXCHANGE: &str =
    "This harness can’t exchange messages with read-only access. Give it the parent’s access or leave messages off.";
const CALLER_UNPROVEN: &str = "This harness can’t prove which session is calling, so it can’t exchange messages.";
const KEEPS_ITS_MESSAGES: &str = "This child can’t change how it exchanges messages. Start a fresh one.";

pub(in crate::service) enum ReviewPlans {
    CheckBindings,
    Ready(Vec<ReviewPlan>, Option<FolderFingerprint>),
}

enum Refusal {
    Access(String),
    Unavailable(String),
    Request(RequestOutcome),
}

impl From<RequestOutcome> for Refusal {
    fn from(outcome: RequestOutcome) -> Self {
        let reply = outcome.reply.as_ref();
        match reply
            .and_then(ReplyFrame::refusal_code)
            .zip(reply.and_then(ReplyFrame::refusal_message))
        {
            Some((ErrorCode::Refused, reason)) => Self::Access(reason.to_owned()),
            _ => Self::Request(outcome),
        }
    }
}

impl Refusal {
    fn recorded(self, asked: Option<DelegateAccess>) -> Result<Proposed, RequestOutcome> {
        let (reason, unavailable) = match self {
            Self::Access(reason) => (reason, false),
            Self::Unavailable(reason) => (reason, true),
            Self::Request(outcome) => return Err(outcome),
        };
        Ok(Proposed::Refused {
            access: asked.unwrap_or(DelegateAccess::Parent),
            reason,
            unavailable,
        })
    }
}

fn denied(reason: impl Into<String>) -> Refusal {
    Refusal::Access(reason.into())
}

fn takes_files(choice: &Assignment, can_write: bool) -> Result<(), Refusal> {
    if can_write || choice.files.is_empty() {
        Ok(())
    } else {
        Err(denied(CANNOT_WRITE))
    }
}

struct Planning<'a> {
    request: &'a ReviewGroup,
    limits: Vec<&'a ProjectDelegation>,
    directory: CatalogDirectory<'a>,
    folder: &'a ReviewFolder,
    result: &'a ProjectResult,
    bindings_checked: bool,
}

fn offers(
    status: ReviewStatus,
    reason: &str,
    models: &[ReviewModel],
    model: &str,
    effort: &str,
) -> Result<(), Refusal> {
    let unavailable = |reason: &str| Err(Refusal::Unavailable(reason.to_owned()));
    if status != ReviewStatus::Available {
        return unavailable(reason);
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
    requester: &ReviewRequester,
    request: &ReviewGroup,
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
    if count > 0 {
        return Ok(count);
    }
    let denials = denials.join("\n");
    if unavailable.is_empty() {
        return Err(refused(&denials));
    }
    if denials.is_empty() {
        return Err(requester.unavailable(&unavailable.join("\n")));
    }
    let unavailable = match requester {
        ReviewRequester::Person => unavailable.join("\n"),
        ReviewRequester::Agent => NO_ELIGIBLE_HARNESS.to_owned(),
    };
    Err(refused(&format!("{denials}\n{unavailable}")))
}

impl Service {
    pub(in crate::service) fn propose(
        &self,
        requester: &ReviewRequester,
        parent: &ThreadMeta,
        request: &ReviewGroup,
    ) -> Result<Vec<Proposed>, RequestOutcome> {
        let giving = self.giving(&request.thread, parent)?;
        let chosen = match requester {
            ReviewRequester::Person => Vec::new(),
            ReviewRequester::Agent => self.chosen_targets(request)?,
        };
        let proposed = request
            .assignments
            .iter()
            .map(|choice| {
                let chosen = chosen
                    .iter()
                    .find(|target| target.matches_assignment(&choice.instance, &choice.model, &choice.effort))
                    .map(|target| target.access);
                match self.propose_one(&giving, parent, request, choice, chosen) {
                    Ok(Proposed::Start {
                        given: Given::Limited(access, Some(why)),
                        ..
                    }) if matches!(requester, ReviewRequester::Person) => Err(refused(&format!(
                        "{why} Nothing was sent. Give an access this harness offers, such as {}, to go on.",
                        access.id()
                    ))),
                    Ok(proposed) => Ok(proposed),
                    Err(refusal) => refusal.recorded(choice.access.or(chosen)),
                }
            })
            .collect::<Result<Vec<_>, _>>()?;
        starting(requester, request, &proposed)?;
        Ok(proposed)
    }

    fn chosen_targets(&self, request: &ReviewGroup) -> Result<Vec<TurnDelegate>, RequestOutcome> {
        let record = self.recorded();
        if let Some(target) = record.turn_delegate(&request.thread, request.turn).map_err(storage)? {
            return Ok(vec![target]);
        }
        Ok(record
            .standing_choices(&request.thread, request.turn)
            .map_or_default(|choices| choices.into_iter().map(|(_, target)| target).collect()))
    }

    fn propose_one(
        &self,
        giving: &Giving<'_>,
        parent: &ThreadMeta,
        request: &ReviewGroup,
        choice: &Assignment,
        chosen: Option<DelegateAccess>,
    ) -> Result<Proposed, Refusal> {
        self.review_permission(&choice.instance, Some(&[]))
            .map_err(|status| Refusal::Unavailable(status.label().into()))?;
        let inst = self
            .instance_config(&choice.instance)
            .ok_or_else(|| Refusal::Unavailable("There is no such harness.".into()))?;
        if !inst.enabled {
            return Err(Refusal::Unavailable(ReviewStatus::Off.label().into()));
        }
        let earlier = match &choice.continue_child {
            Some(child) => Some((child, self.idle_child(&request.thread, child)?)),
            None => None,
        };
        let asked = match earlier {
            Some((_, saved)) => Some(continued(saved, choice.access).map_err(denied)?),
            None => choice.access.or(chosen),
        };
        let offer = self.read_only_offer(inst, &parent.cwd);
        let given = give(
            Some(&giving.giver()),
            same_harness(giving.instance, inst),
            inst.kind,
            asked,
            offer,
        )
        .map_err(|reason| {
            if offer.is_err() && asked != Some(DelegateAccess::Parent) {
                Refusal::Unavailable(reason)
            } else {
                Refusal::Access(reason)
            }
        })?;
        let given = match given {
            Given::Limited(access, why) => {
                takes_files(choice, false)?;
                if request.messages && !factory::can_collaborate(inst.kind) {
                    return Err(Refusal::Request(refused(CANNOT_EXCHANGE)));
                }
                let access = match earlier {
                    Some((child, saved)) => {
                        let session = self.recorded().review_session(child, &inst.id);
                        if session.is_ok_and(|session| session.is_some_and(|s| s.collaborate != request.messages)) {
                            return Err(denied(KEEPS_ITS_MESSAGES));
                        }
                        reopened(inst.kind, saved)
                    }
                    None => access,
                };
                Given::Limited(access, why)
            }
            Given::Parent(mode) => {
                if request.messages && self.callers_unknown(None, inst).is_some() {
                    return Err(Refusal::Request(refused(CALLER_UNPROVEN)));
                }
                let mode = match earlier {
                    Some((child, _)) => {
                        let link = self.child_link(child)?;
                        let needed = (choice.access == Some(DelegateAccess::Parent)).then_some(mode.as_str());
                        continued_mode(&link.own_mode, self.held_mode(&link)?, needed).map_err(denied)?
                    }
                    None => mode,
                };
                takes_files(choice, mode_can_write(&mode))?;
                Given::Parent(mode)
            }
        };
        let gets = match &given {
            Given::Parent(_) => DelegateAccess::Parent,
            Given::Limited(access, _) => *access,
        };
        Ok(Proposed::Start {
            given,
            chosen: chosen.filter(|chosen| asked != Some(*chosen) && gets.exceeds(*chosen)),
        })
    }

    pub(in crate::service) fn plan_delegates(
        &self,
        check: &mut AssignmentCheck,
        requester: &ReviewRequester,
        parent: &ThreadMeta,
        result: &ProjectResult,
        folder: &ReviewFolder,
    ) -> Result<ReviewPlans, RequestOutcome> {
        let request = &*check.request;
        let mut proposed = self.propose(requester, parent, request)?;
        let changed = |(now, shown): (&Proposed, &Proposed)| matches!(now, Proposed::Start { .. }) && now != shown;
        if proposed.len() != check.proposed.len() || proposed.iter().zip(&check.proposed).any(changed) {
            return Err(refused(CHANGED));
        }
        let freely = self.parent_acts_freely(&request.thread, parent);
        if !check.allowed
            && (self.asks_before_delegating() || proposed.iter().any(|member| member.needs_the_person(freely)))
        {
            return Err(refused(CHANGED));
        }
        let planning = Planning {
            request,
            limits: self.review_project_limits(&parent.cwd, &check.folders, result.matches())?,
            directory: self.review_directory(Some(&request.thread), &parent.cwd, result)?,
            folder,
            result,
            bindings_checked: check.targets.is_some(),
        };
        let mut plans = Vec::new();
        let mut targets = std::collections::BTreeSet::new();
        for (choice, member) in request.assignments.iter().zip(&mut proposed) {
            if let Proposed::Start { given, .. } = member {
                match self.plan_delegate(&planning, choice, given) {
                    Ok(plan) => {
                        let verification = self.review_verification(&choice.instance);
                        if plan.access().limited()
                            && (verification == Some(factory::ReviewVerification::Store)
                                || verification.is_some() && choice.continue_child.is_none())
                        {
                            targets.insert(choice.instance.clone());
                        }
                        plans.push(plan);
                        continue;
                    }
                    Err(refusal) => {
                        *member = refusal.recorded(Some(match given {
                            Given::Parent(_) => DelegateAccess::Parent,
                            Given::Limited(access, _) => *access,
                        }))?;
                    }
                }
            }
            if let Proposed::Refused { access, reason, .. } = member {
                plans.push(ReviewPlan::Refused {
                    access: *access,
                    reason: reason.clone(),
                });
            }
        }
        let count = starting(requester, request, &proposed)?;
        require_capacity(self.review_capacity(&request.thread)?, count)?;
        let catalog = planning.directory.folders.map(FolderFingerprint::checked);
        if let Some((original, expected)) = &check.targets {
            if original != folder || !targets.is_subset(expected) || !result.bindings_current(self, &targets) {
                return Err(
                    requester.unavailable("The folder or sign-in could not be verified. Check the assignment again.")
                );
            }
        } else if !targets.is_empty() {
            check.targets = Some((folder.clone(), targets));
            return Ok(ReviewPlans::CheckBindings);
        }
        Ok(ReviewPlans::Ready(plans, catalog))
    }

    fn plan_delegate(
        &self,
        planning: &Planning<'_>,
        choice: &Assignment,
        given: &Given,
    ) -> Result<ReviewPlan, Refusal> {
        let inst = self
            .instance_config(&choice.instance)
            .ok_or_else(|| Refusal::Unavailable("There is no such harness.".into()))?;
        let name = inst.name.clone();
        match given {
            Given::Limited(access, _) => {
                let target = self.read_only_target(inst, planning.directory, Some(&planning.limits));
                offers(
                    target.status,
                    target.reason(),
                    &target.models,
                    &choice.model,
                    &choice.effort,
                )?;
                if let Some(child) = &choice.continue_child {
                    return self.continue_limited(planning, choice, inst, child, *access, name);
                }
                Ok(ReviewPlan::Limited {
                    child: format!("t-{}", crate::sys::random_hex(6)),
                    name,
                    access: *access,
                    continuation_key: if self.review_verification(&choice.instance).is_some() {
                        planning.result.first_assignment_key(self, &choice.instance)
                    } else {
                        self.continuation_key_for_instance(&choice.instance)
                            .filter(|key| factory::private_review_store(key))
                    },
                    session_id: None,
                })
            }
            Given::Parent(mode) => {
                let (status, models) = self.ordinary_models(inst, planning.directory, Some(&planning.limits));
                offers(status, status.label(), &models, &choice.model, &choice.effort)?;
                if let Some(child) = &choice.continue_child {
                    return self.continue_ordinary(planning, choice, child, mode, name);
                }
                Ok(ReviewPlan::Parent {
                    child: format!("t-{}", crate::sys::random_hex(6)),
                    name,
                    own_mode: mode.clone(),
                    mode: mode.clone(),
                    session_id: None,
                })
            }
        }
    }

    fn child_link(&self, child: &str) -> Result<crate::store::SideLink, Refusal> {
        self.recorded()
            .work_link(child)
            .map_err(storage)?
            .ok_or_else(|| denied(NOT_CONTINUED))
    }

    fn idle_child(&self, parent: &str, child: &str) -> Result<DelegateAccess, Refusal> {
        let record = self.recorded();
        let task = record
            .task_for_child(child)
            .map_err(storage)?
            .filter(|(of, task)| of == parent && !task.independent)
            .map(|(_, task)| task)
            .ok_or_else(|| denied(NOT_CONTINUED))?;
        if self.machine_turns_stopped(child)
            || record.being_deleted(child)
            || record.archived(child).map_err(storage)?
        {
            return Err(denied(NOT_CONTINUED));
        }
        if !self.free_for_machine_turn(child) || record.return_waits_for_work(child) {
            return Err(denied(BUSY));
        }
        Ok(task.access)
    }

    fn session_free(&self, instance: &str, child: &str, session: &str) -> bool {
        !self.recorded().holds_old_session(child)
            && !self.session_owned_or_loading_elsewhere(instance, child, session)
            && !self.session_disputed(instance, session)
    }

    fn continue_limited(
        &self,
        planning: &Planning<'_>,
        choice: &Assignment,
        inst: &HarnessInstanceConfig,
        child: &str,
        access: DelegateAccess,
        name: String,
    ) -> Result<ReviewPlan, Refusal> {
        let record = self.recorded();
        let unavailable = || denied(NOT_CONTINUED);
        let continuation_key = record
            .meta(child)
            .map_err(storage)?
            .filter(|meta| !meta.has_pending_move())
            .and_then(|meta| meta.session_continuation_key)
            .filter(|key| !key.is_empty())
            .ok_or_else(unavailable)?;
        if factory::review_verification(inst.kind) == Some(factory::ReviewVerification::Store) {
            if planning.bindings_checked {
                self.confirm_child_binding(child, &inst.id, Some(&continuation_key), planning.result)?;
            }
        } else {
            let configured = self.continuation_key_for_instance(&inst.id).ok_or_else(unavailable)?;
            if !factory::can_resume_review(inst.kind, &configured, &continuation_key) {
                return Err(unavailable());
            }
        }
        let session_id = record
            .research_session(planning.request, choice, planning.folder, &continuation_key)
            .map_err(storage)?
            .filter(|session| self.session_free(&inst.id, child, session))
            .ok_or_else(unavailable)?;
        let access = record
            .review_session(child, &inst.id)
            .map_err(storage)?
            .map(|session| session.access)
            .filter(|saved| reopened(inst.kind, *saved) == access)
            .ok_or_else(unavailable)?;
        Ok(ReviewPlan::Limited {
            child: child.into(),
            name,
            access,
            continuation_key: Some(continuation_key),
            session_id: Some(session_id),
        })
    }

    fn continue_ordinary(
        &self,
        planning: &Planning<'_>,
        choice: &Assignment,
        child: &str,
        mode: &str,
        name: String,
    ) -> Result<ReviewPlan, Refusal> {
        let record = self.recorded();
        let session_id = record
            .work_session(&planning.request.thread, choice, planning.folder)
            .map_err(storage)?
            .filter(|session| self.session_free(&choice.instance, child, session))
            .ok_or_else(|| denied(NOT_CONTINUED))?;
        Ok(ReviewPlan::Parent {
            child: child.into(),
            name,
            mode: mode.to_owned(),
            own_mode: self.child_link(child)?.own_mode,
            session_id: Some(session_id),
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
        self.review_permission(instance, Some(limits))
            .map_err(|status| refused(status.label()))?;
        let inst = self
            .instance_config(instance)
            .ok_or_else(|| refused("There is no such harness."))?;
        let target = self.read_only_target(inst, directory, Some(limits));
        let choice = |outcome| match outcome {
            Err(Refusal::Access(reason) | Refusal::Unavailable(reason)) => Err(refused(&reason)),
            Err(Refusal::Request(outcome)) => Err(outcome),
            Ok(()) => Ok(()),
        };
        choice(offers(target.status, target.reason(), &target.models, model, effort))?;
        let offer = self
            .read_only_offer(inst, directory.cwd.unwrap_or_default())
            .map_err(refused)?;
        opened(inst.kind, offer, saved).map_err(|_| refused(crate::harness::review_failure::CHANGED))?;
        Ok(inst.name.clone())
    }
}
