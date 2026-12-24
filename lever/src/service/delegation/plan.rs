use super::super::delegate_access::{Given, continued, continued_mode, give, opened, same_harness};
use super::super::instances::{AssignmentCheck, ProjectResult};
use super::super::wire::{ReplyFrame, RequestOutcome};
use super::work::Giving;
use super::{
    CatalogDirectory, FolderFingerprint, ReviewFolder, ReviewPlan, ReviewRequester, ReviewStatus, ReviewTarget,
    Service, ThreadMeta, factory, refused, require_capacity, storage,
};
use crate::store::ReviewGroup;
use crowbar_protocol::lever::{
    Assignment, DelegateAccess, ErrorCode, HarnessInstanceConfig, ProjectDelegation, TurnDelegate, mode_can_write,
};

const BUSY: &str = "This child is busy. Wait for it to finish or start fresh.";
const NOT_CONTINUED: &str =
    "Choose an idle child of this parent with the same folder, harness, Model and effort, or start fresh.";
const CANNOT_WRITE: &str = "This assignment names files to change, and a delegate here could only read.";
const CANNOT_EXCHANGE: &str =
    "This harness can’t exchange messages with read-only access. Give it the parent’s access or leave messages off.";
const NOT_AS_CHOSEN: &str =
    "The access asked for differs from what the person chose for this target. Check the available targets.";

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
    giving: Giving<'a>,
    chosen: Option<TurnDelegate>,
    limits: Vec<&'a ProjectDelegation>,
    directory: CatalogDirectory<'a>,
    folder: &'a ReviewFolder,
    result: &'a ProjectResult,
    bindings_checked: bool,
}

impl Planning<'_> {
    fn asked(&self, choice: &Assignment) -> Result<Option<DelegateAccess>, Refusal> {
        let chosen = self
            .chosen
            .as_ref()
            .filter(|target| target.matches_assignment(&choice.instance, &choice.model, &choice.effort))
            .map(|target| target.access);
        match (choice.access, chosen) {
            (None, chosen) => Ok(chosen),
            (Some(DelegateAccess::ReadOnly), Some(chosen)) if chosen.limited() => Ok(Some(chosen)),
            (Some(asked), Some(chosen))
                if asked.limited() && chosen.limited() && chosen != DelegateAccess::ReadOnly && asked != chosen =>
            {
                Err(denied(NOT_AS_CHOSEN))
            }
            (asked, _) => Ok(asked),
        }
    }
}

fn read_only_offer(target: &ReviewTarget) -> Result<DelegateAccess, &str> {
    match &target.capabilities {
        Some(offered) => Ok(offered.tools.into()),
        None => Err(target.reason()),
    }
}

fn offers<'a>(target: &'a ReviewTarget, model: &str, effort: &str) -> Result<&'a str, &'a str> {
    if target.status != ReviewStatus::Available {
        return Err(target.reason());
    }
    let offered = target
        .models
        .iter()
        .find(|offered| offered.id == model)
        .ok_or("This harness does not offer the requested Model in the parent’s folder.")?;
    if offered
        .efforts
        .as_ref()
        .is_some_and(|levels| levels.iter().any(|level| level == effort))
    {
        Ok(&target.name)
    } else {
        Err("That effort is unavailable for this task. Check the choices with crowbar-agent reviewers THREAD.")
    }
}

impl Service {
    pub(in crate::service) fn plan_delegates(
        &self,
        check: &mut AssignmentCheck,
        requester: ReviewRequester,
        parent: &ThreadMeta,
        result: &ProjectResult,
        folder: &ReviewFolder,
    ) -> Result<ReviewPlans, RequestOutcome> {
        let request = &*check.request;
        let planning = Planning {
            request,
            giving: self.giving(&request.thread, parent)?,
            chosen: match requester {
                ReviewRequester::Person => None,
                ReviewRequester::Agent => self
                    .recorded()
                    .turn_delegate(&request.thread, request.turn)
                    .map_err(storage)?,
            },
            limits: self.review_project_limits(&parent.cwd, &check.folders, result.matches())?,
            directory: self.review_directory(Some(&request.thread), &parent.cwd, result)?,
            folder,
            result,
            bindings_checked: check.targets.is_some(),
        };
        let mut plans = Vec::new();
        let mut targets = std::collections::BTreeSet::new();
        let mut denials = Vec::new();
        let mut unavailable = Vec::new();
        for (index, choice) in request.assignments.iter().enumerate() {
            self.review_permission(&choice.instance, Some(&planning.limits))
                .map_err(|status| requester.unavailable(status.label()))?;
            let reason = match self.plan_delegate(&planning, choice) {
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
                Err(Refusal::Request(outcome)) => return Err(outcome),
                Err(Refusal::Access(reason)) => {
                    denials.push(reason.clone());
                    reason
                }
                Err(Refusal::Unavailable(reason)) => {
                    unavailable.push(format!(
                        "{} {} ({}): {reason}",
                        request.kind.label(),
                        index + 1,
                        choice.instance
                    ));
                    reason
                }
            };
            let asked = planning.asked(choice).unwrap_or(choice.access);
            plans.push(ReviewPlan::Refused {
                access: asked.unwrap_or(DelegateAccess::Parent),
                reason,
            });
        }
        let count = plans.len() - denials.len() - unavailable.len();
        if count == 0 {
            if unavailable.is_empty() {
                return Err(refused(&denials.join("\n")));
            }
            unavailable.extend(denials);
            return Err(requester.unavailable(&unavailable.join("\n")));
        }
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

    fn plan_delegate(&self, planning: &Planning<'_>, choice: &Assignment) -> Result<ReviewPlan, Refusal> {
        let inst = self
            .instance_config(&choice.instance)
            .ok_or_else(|| Refusal::Unavailable("There is no such harness.".into()))?;
        let mut asked = planning.asked(choice)?;
        let needs_parent = asked == Some(DelegateAccess::Parent);
        let earlier = match &choice.continue_child {
            Some(child) => Some((child, self.idle_child(planning, child)?)),
            None => None,
        };
        if let Some((_, saved)) = earlier {
            asked = Some(continued(saved, asked).map_err(denied)?);
        }
        let read_only = self.review_target(inst, planning.directory, true, Some(&planning.limits));
        let offer = read_only_offer(&read_only);
        let given = give(
            Some(&planning.giving.giver()),
            same_harness(planning.giving.instance, inst),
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
        let named = |target: &ReviewTarget| {
            offers(target, &choice.model, &choice.effort)
                .map(str::to_owned)
                .map_err(|reason| Refusal::Unavailable(reason.to_owned()))
        };
        match given {
            Given::Limited(access, _) => {
                takes_files(choice, false)?;
                if planning.request.messages && !factory::can_collaborate(inst.kind) {
                    return Err(Refusal::Request(refused(CANNOT_EXCHANGE)));
                }
                let name = named(&read_only)?;
                match earlier {
                    Some((child, saved)) => self.continue_limited(planning, choice, inst, child, saved, name),
                    None => Ok(ReviewPlan::Limited {
                        child: format!("t-{}", crate::sys::random_hex(6)),
                        name,
                        access,
                        continuation_key: if self.review_verification(&choice.instance).is_some() {
                            planning.result.first_assignment_key(self, &choice.instance)
                        } else {
                            self.continuation_key_for_instance(&choice.instance)
                                .filter(|key| factory::private_review_store(key))
                        },
                        session_id: None,
                    }),
                }
            }
            Given::Parent(mode) => {
                let target = self.work_target(inst, planning.directory, Some(&planning.limits), Some(&mode));
                let name = named(&target)?;
                match earlier {
                    Some((child, _)) => {
                        let needed = needs_parent.then_some(mode.as_str());
                        self.continue_ordinary(planning, choice, child, needed, name)
                    }
                    None => {
                        takes_files(choice, mode_can_write(&mode))?;
                        Ok(ReviewPlan::Parent {
                            child: format!("t-{}", crate::sys::random_hex(6)),
                            name,
                            own_mode: mode.clone(),
                            mode,
                            session_id: None,
                        })
                    }
                }
            }
        }
    }

    fn idle_child(&self, planning: &Planning<'_>, child: &str) -> Result<DelegateAccess, Refusal> {
        let record = self.recorded();
        let task = record
            .task_for_child(child)
            .map_err(storage)?
            .filter(|(parent, task)| *parent == planning.request.thread && !task.independent)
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
        record
            .review_session(child, &inst.id)
            .map_err(storage)?
            .filter(|session| session.access == access)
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
        needed: Option<&str>,
        name: String,
    ) -> Result<ReviewPlan, Refusal> {
        let record = self.recorded();
        let session_id = record
            .work_session(&planning.request.thread, choice, planning.folder)
            .map_err(storage)?
            .filter(|session| self.session_free(&choice.instance, child, session))
            .ok_or_else(|| denied(NOT_CONTINUED))?;
        let link = record
            .work_link(child)
            .map_err(storage)?
            .ok_or_else(|| denied(NOT_CONTINUED))?;
        let mode = continued_mode(&link.own_mode, self.side_mode(&link)?, needed).map_err(denied)?;
        takes_files(choice, mode_can_write(&mode))?;
        Ok(ReviewPlan::Parent {
            child: child.into(),
            name,
            mode,
            own_mode: link.own_mode,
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
        let target = self.review_target(inst, directory, true, Some(limits));
        let name = offers(&target, model, effort).map_err(refused)?;
        let offer = read_only_offer(&target).map_err(refused)?;
        opened(inst.kind, offer, saved).map_err(|_| refused(crate::harness::review_failure::CHANGED))?;
        Ok(name.to_owned())
    }
}
