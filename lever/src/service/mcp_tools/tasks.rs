use super::super::decode::MainCaller;
use super::super::delegation::{CHECKING_SIGN_IN, NO_ELIGIBLE_HARNESS, Proposal, TargetsQuery, has_delegate_choice};
use super::super::instances::ProjectCheck;
use super::super::proposed::RoleCall;
use super::super::turns::WorkingTurn;
use super::super::wire::ReplyFrame;
use super::{Approval, McpCall, RequestOutcome, Service, WireReply, error_outcome, mcp, mcp_result};
use crate::log::Log;
use crate::probe::SIGN_IN_UNKNOWN;
use crate::store::{CheckedFolder, DelegateGroup, GroupStop, TaskEvidence, TaskResult, TaskResultPage, TaskStop};
use crowbar_protocol::lever::{
    DelegateOutcome, DelegateStatus, DelegateTarget, ErrorCode, FleetTaskState, FleetTaskView, FleetWork, TaskState,
    TaskSummary,
};
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Discovery {
    instance: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Handoff {
    key: String,
    paired: String,
    purpose: Option<String>,
    assignments: [FleetWork; 1],
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum Cancel {
    Task(String),
    Group(String),
}

#[derive(Serialize)]
struct TaskAdvice<'a> {
    #[serde(flatten)]
    outcome: &'a WireReply,
    message: &'a str,
}

fn stop_reply(mut outcome: RequestOutcome, thread: &str, tasks: Result<Vec<TaskSummary>, String>) -> RequestOutcome {
    let Some(reply @ WireReply::Ok) = outcome.reply.as_ref().and_then(ReplyFrame::as_reply) else {
        return task_reply(outcome);
    };
    let message = match tasks {
        Err(_) => "Stop saved. Check the assignments before reporting what stopped.".into(),
        Ok(tasks) => {
            let threads: BTreeSet<_> = tasks
                .iter()
                .flat_map(|task| task.pending_stop_threads(thread))
                .collect();
            if threads.is_empty() {
                return task_reply(outcome);
            }
            let parents = threads.into_iter().collect::<Vec<_>>().join(", ");
            if tasks.iter().any(|task| {
                matches!(
                    task.fleet.as_deref(),
                    Some(FleetTaskView::Outgoing { handoff: true, .. })
                )
            }) {
                format!(
                    "Stop is pending on the assigned machine. Lever sends it through the open handoff route. If disconnected, ask the person to reopen the route or use fleet sync in {parents}."
                )
            } else {
                format!(
                    "Stop on a paired machine is pending. Ask the person to use fleet sync for each pending task in {parents}."
                )
            }
        }
    };
    outcome.reply = Some(tool_json(&TaskAdvice {
        outcome: reply,
        message: &message,
    }));
    outcome
}

pub(super) enum TaskTool {
    ReadRoles(Box<DelegateGroup>, Box<RoleCall>),
    Targets {
        instance: Option<String>,
    },
    Give(Box<Proposal>),
    Result {
        page: TaskResultPage,
        cwd: String,
    },
    Workspace(
        super::task_workspace::Selection,
        Option<Box<super::task_workspace::Reviewed>>,
    ),
    Stop(TaskStop),
    StopWaiting(String),
    StopGroup(GroupStop),
}

const CHANGED_SINCE: &str = "The access or the work changed after the person allowed it. Give it again.";

const ITS_ANSWER_ON_HOLD: &str =
    " The answer to this task waits for the person, because work given under it was interrupted.";

const NOT_THIS_TURN: &str = " Your answer to the parent still waits for the person, because this turn doesn’t answer the task and interrupted work under it is on hold.";

const ACCESS_UNCONFIRMED: &str = "Lever can’t confirm this thread’s access, so no harness can take a task. Check its mode with the person or do the work here.";

fn unavailable_message<'a>(targets: &'a [DelegateTarget], models_unread: &'static str) -> &'a str {
    let incompatible = targets
        .iter()
        .find(|target| target.status == DelegateStatus::IncompatibleAccess);
    if incompatible.is_some_and(|target| target.detail.is_none()) {
        ACCESS_UNCONFIRMED
    } else if targets
        .iter()
        .any(|target| target.status == DelegateStatus::CheckingSignIn)
    {
        CHECKING_SIGN_IN
    } else if let Some(reason) = incompatible.and_then(|target| target.detail.as_deref()) {
        reason
    } else if targets
        .iter()
        .any(|target| target.status == DelegateStatus::CatalogUnknown)
    {
        models_unread
    } else if targets
        .iter()
        .any(|target| target.status == DelegateStatus::SignInUnknown)
    {
        SIGN_IN_UNKNOWN
    } else {
        NO_ELIGIBLE_HARNESS
    }
}

fn bad_request(message: &str) -> RequestOutcome {
    error_outcome(ErrorCode::InvalidRequest, message)
}

pub(super) const STALE_CALLER: &str = "Lever couldn’t verify this call from the live main session on its current turn. Native helpers should return their findings to the main session. If background work reported and you’re blocked, ask the person to continue.";

pub(in super::super) fn stale_caller() -> RequestOutcome {
    error_outcome(ErrorCode::Unauthorized, STALE_CALLER)
}

pub(super) fn tool_json(value: &impl Serialize) -> ReplyFrame {
    match serde_json::to_string(value) {
        Ok(text) => mcp_result(true, text, None),
        Err(_) => mcp_result(false, "Could not encode the reply.".into(), None),
    }
}

pub(in super::super) fn task_reply(mut outcome: RequestOutcome) -> RequestOutcome {
    outcome.reply = outcome.reply.map(|reply| {
        if let Some(reason) = reply.refusal_message() {
            let message = match reply.refusal_code() {
                Some(ErrorCode::NoInstance) => NO_ELIGIBLE_HARNESS,
                Some(ErrorCode::StorageError) => "Lever could not read or save this request. Try again later.",
                _ => reason,
            };
            return mcp_result(false, message.into(), None);
        }
        match reply.as_reply() {
            Some(value) => tool_json(value),
            None => mcp_result(false, "Could not read the reply.".into(), None),
        }
    });
    outcome.subscribe = None;
    outcome
}

impl Service {
    pub(in super::super) fn receipt_reply(&mut self, peer: u64, mut outcome: RequestOutcome) -> RequestOutcome {
        let mut prompts = Vec::new();
        if let Some(WireReply::Delegated(receipt)) = outcome.reply.as_ref().and_then(ReplyFrame::as_reply) {
            let mut receipt = receipt.clone();
            if let [member] = receipt.tasks.as_mut_slice()
                && let DelegateOutcome::Paired { fleet, .. } = &mut member.outcome
            {
                let saved = self
                    .recorded()
                    .group_tasks(&receipt.thread, &receipt.group)
                    .ok()
                    .and_then(|group| group.into_iter().find(|task| task.id == member.task))
                    .and_then(|task| task.fleet);
                let message = if let Some(saved) = saved {
                    *fleet = saved;
                    match fleet.status() {
                        Some(FleetTaskState::Unsent) => "Saved here. Ask the person to send it with fleet sync.",
                        Some(FleetTaskState::Unconfirmed)
                            if matches!(fleet.as_ref(), FleetTaskView::Outgoing { child: None, .. }) =>
                        {
                            "Delivery is unconfirmed. Do not send a second assignment. Ask the person to check the owner first. If the brief never arrived, fleet sync can send the brief and start work."
                        }
                        Some(FleetTaskState::Unconfirmed) => {
                            "Delivery is unconfirmed. Do not send a second assignment. Ask the person to check with fleet sync."
                        }
                        Some(FleetTaskState::LocalDecision) => "A decision waits on the assigned machine.",
                        Some(FleetTaskState::Question) => "Ask the person to check the question with fleet decide.",
                        Some(FleetTaskState::Refused) => "The destination refused this assignment.",
                        Some(FleetTaskState::Stopping) => "Stop is pending. Only the assigned machine can confirm it.",
                        _ => "Keep the task ID for Stop or task_result. The assigned machine confirms the outcome.",
                    }
                } else {
                    "Saved here. Lever could not confirm the outcome. Ask the person to check the assignment."
                };
                outcome.reply = Some(tool_json(&TaskAdvice {
                    outcome: &WireReply::Delegated(receipt),
                    message,
                }));
                outcome.subscribe = None;
                return outcome;
            }
            let mut members = None;
            for member in &mut receipt.tasks {
                if let DelegateOutcome::Started { child, mode, .. } = &member.outcome
                    && crowbar_protocol::lever::is_auto_mode(mode)
                {
                    let group = members.get_or_insert_with(|| {
                        self.recorded()
                            .group_tasks(&receipt.thread, &receipt.group)
                            .unwrap_or_default()
                    });
                    let Some(turn) = group
                        .iter()
                        .find(|task| task.id == member.task)
                        .and_then(|task| task.child.as_ref())
                        .filter(|bound| bound.thread == *child)
                        .map(|child| child.turn)
                    else {
                        outcome.reply = Some(mcp_result(
                            false,
                            "Could not verify that the delegate accepted Auto.".into(),
                            None,
                        ));
                        return outcome;
                    };
                    prompts.push((child.clone(), turn));
                }
                if let DelegateOutcome::Refused { refusal } = &mut member.outcome {
                    if refusal == DelegateStatus::CatalogUnknown.label() {
                        self.models_unread(&receipt.thread).clone_into(refusal);
                    } else if refusal == DelegateStatus::CheckingSignIn.label() {
                        CHECKING_SIGN_IN.clone_into(refusal);
                    } else if refusal == DelegateStatus::SignInUnknown.label() {
                        SIGN_IN_UNKNOWN.clone_into(refusal);
                    }
                }
            }
            outcome.reply = Some(WireReply::Delegated(receipt).into());
        }
        if prompts.is_empty() {
            task_reply(outcome)
        } else {
            outcome.subscribe = None;
            self.await_auto(peer, true, prompts, outcome)
        }
    }

    pub(in super::super) fn targets_reply(
        &self,
        thread: &str,
        include_paired: bool,
        mut outcome: RequestOutcome,
    ) -> RequestOutcome {
        let models_unread = self.models_unread(thread);
        let Some(mut choices @ WireReply::DelegateTargets { .. }) =
            outcome.reply.as_ref().and_then(ReplyFrame::as_reply).cloned()
        else {
            return task_reply(outcome);
        };
        let WireReply::DelegateTargets {
            capacity,
            targets,
            saved,
            ..
        } = &mut choices
        else {
            return task_reply(outcome);
        };
        for target in &mut *targets {
            let limited = target.read_only.as_mut();
            for (status, detail) in std::iter::once((target.status, &mut target.detail))
                .chain(limited.map(|limited| (limited.status, &mut limited.detail)))
            {
                match status {
                    DelegateStatus::CheckingSignIn => *detail = Some(CHECKING_SIGN_IN.to_owned()),
                    DelegateStatus::SignInUnknown => *detail = Some(SIGN_IN_UNKNOWN.to_owned()),
                    DelegateStatus::CatalogUnknown => *detail = Some(models_unread.to_owned()),
                    _ => {}
                }
            }
        }
        outcome.subscribe = None;
        let local = has_delegate_choice(targets, saved.as_deref());
        let paired = if include_paired {
            self.paired_targets(thread)
        } else {
            Vec::new()
        };
        outcome.reply = Some(if !paired.is_empty() && capacity.is_some() {
            if !local {
                targets.clear();
            }
            let mut reply = serde_json::json!(choices);
            reply["paired"] = serde_json::json!(paired);
            tool_json(&reply)
        } else if !local {
            let message = unavailable_message(targets, models_unread);
            tool_json(&serde_json::json!({"targets": [], "message": message}))
        } else if capacity.is_some() {
            tool_json(&choices)
        } else {
            mcp_result(false, "Could not check this thread’s task capacity.".into(), None)
        });
        outcome
    }

    pub(super) fn task_call(
        &mut self,
        thread: &str,
        call: &McpCall<'_>,
        approval: Option<Approval>,
        resumed: Option<(&MainCaller, &crate::agent_home::Roster)>,
    ) -> Result<(Box<MainCaller>, TaskTool), RequestOutcome> {
        let confirmed = approval.as_ref().map(|approval| approval.turn);
        let mut caller = match resumed {
            Some((caller, _)) if caller.valid(self, thread) => Box::new(caller.clone()),
            Some(_) => return Err(stale_caller()),
            None => self
                .claim_main_call(thread, call, confirmed)
                .ok_or_else(|| self.not_main(thread, STALE_CALLER))?,
        };
        if let Some(approval) = &approval {
            caller.arrived = approval.arrived;
        }
        let turn = caller.turn;
        let args = call.arguments.clone();
        let tool = match call.tool {
            mcp::TOOL_DELEGATE_TARGETS => {
                let Discovery { instance } =
                    serde_json::from_value(args).map_err(|_| bad_request("Give an optional harness instance."))?;
                if instance.as_ref().is_some_and(|id| id.trim().is_empty()) {
                    return Err(bad_request("Choose a harness instance or omit it."));
                }
                TaskTool::Targets { instance }
            }
            mcp::TOOL_DELEGATE => {
                let mut args = args;
                let mut goal = args
                    .as_object_mut()
                    .and_then(|fields| fields.remove("goal"))
                    .map(|goal| {
                        goal.is_object()
                            .then(|| serde_json::from_value::<crowbar_protocol::lever::GoalWork>(goal).ok())
                            .flatten()
                            .ok_or_else(|| bad_request("Give the project goal and its current revision."))
                    })
                    .transpose()?;
                let inherited = goal.is_none();
                if goal.is_some()
                    || (self
                        .turns
                        .working_turn(thread)
                        .is_some_and(WorkingTurn::carries_persons_goals)
                        && matches!(
                            self.recorded().goal_turn(thread, turn),
                            Ok(crate::store::GoalTurn::Open)
                        )
                        && !self.began_as_delegate(thread))
                {
                    let (_, chosen) = self.goal_caller(thread, &caller)?;
                    goal = goal.or(chosen);
                }
                let mut request = if args.get("paired").is_some() {
                    if !args["assignments"][0].is_object() {
                        return Err(bad_request(
                            "Give the assignment as one object in the assignments list.",
                        ));
                    }
                    let Handoff {
                        key,
                        paired,
                        purpose,
                        assignments: [work],
                    } = serde_json::from_value(args).map_err(|_| {
                        bad_request(
                            "Give one offered read-only assignment, with no history, files, workspace or other tasks.",
                        )
                    })?;
                    let fleet = self.handoff_assignment(thread, &key, paired, work)?;
                    DelegateGroup::for_fleet(thread.into(), turn, key, purpose, fleet)
                } else {
                    if let Some(fields) = args.as_object_mut() {
                        let named = [
                            fields.insert("thread".into(), thread.into()),
                            fields.insert("turn".into(), turn.into()),
                        ];
                        if named.iter().any(Option::is_some) {
                            return Err(bad_request(
                                "The work comes from this thread’s current turn. Omit thread and turn.",
                            ));
                        }
                    }
                    super::super::decode::delegate_request(args)?.into()
                };
                request.inherited_goal = inherited && goal.is_some();
                request.goal = goal;
                request.replaces = approval.as_ref().map_or_default(|approval| approval.replaces.clone());
                super::super::decode::validate_group(&request)?;
                let parent = self.admit_group(&request, false)?;
                if !super::super::requests::task_scope(self.secret_files(), thread, call.arguments) {
                    return Err(bad_request("Keep private input and shares out of assignments."));
                }
                if request.assignments.iter().any(|choice| choice.role.is_some()) {
                    if self.restricted_bridge(thread) {
                        return Err(bad_request("A read-only assignment cannot give out personal roles."));
                    }
                    let Some((_, roster)) = resumed else {
                        return Ok((
                            caller,
                            TaskTool::ReadRoles(
                                Box::new(request),
                                Box::new(RoleCall {
                                    arguments: call.arguments.clone(),
                                    meta: call.meta_session.map(str::to_owned),
                                    work: approval.and_then(|approval| approval.work),
                                }),
                            ),
                        ));
                    };
                    self.apply_roles(&mut request, roster)?;
                }
                let allowed = approval.and_then(|approval| approval.work);
                self.add_earlier_turns(&mut request)?;
                let shown = allowed.as_ref().map(|allowed| allowed.shown.members.as_slice());
                let mut proposal = self.proposal(parent, request, shown)?;
                let approved = if let Some(allowed) = allowed {
                    if allowed.goal != proposal.request.goal
                        || allowed.text != proposal.work
                        || allowed.definition_blobs != proposal.definition_blobs()
                        || allowed.shown.members != proposal.members
                    {
                        return Err(error_outcome(ErrorCode::Refused, CHANGED_SINCE));
                    }
                    Some(allowed.elsewhere.unwrap_or(allowed.shown))
                } else {
                    None
                };
                if !proposal.bind_choices(approved) {
                    return Err(error_outcome(ErrorCode::Refused, CHANGED_SINCE));
                }
                if proposal.allowed
                    && proposal.unreviewed
                    && self.needs_unreviewed_consent(thread, &proposal.parent, &proposal.members)?
                {
                    proposal.request.allow_unreviewed = Some(proposal.parent.mode.clone());
                }
                TaskTool::Give(Box::new(proposal))
            }
            mcp::TOOL_TASK_WORKSPACE => {
                let selection = super::task_workspace::Selection::parse(args)
                    .ok_or_else(|| bad_request("Give the task, action and current numbered workspace. Visit and Bring here also need a window ID."))?;
                let reviewed = approval
                    .map(|a| {
                        a.workspace
                            .ok_or_else(|| bad_request("The workspace approval is no longer available."))
                    })
                    .transpose()?;
                TaskTool::Workspace(selection, reviewed)
            }
            mcp::TOOL_TASK_RESULT => {
                let page = serde_json::from_value::<TaskResultPage>(args)
                    .ok()
                    .filter(|page| call.arguments.is_object() && !page.task.is_empty())
                    .ok_or_else(|| bad_request("Give a task ID and an optional byte offset from next_task_result."))?;
                let active = self.turns.working_turn(thread).ok_or_else(stale_caller)?;
                TaskTool::Result {
                    page,
                    cwd: active.cwd.clone(),
                }
            }
            _ => match serde_json::from_value(args).map_err(|_| bad_request("Give one task ID or one group ID."))? {
                Cancel::Group(group) => {
                    self.check_task_cancel(thread, &group, None)?;
                    TaskTool::StopGroup(self.plan_group_stop(thread, &group, self.agent_of(thread))?)
                }
                Cancel::Task(task) => {
                    let result = self.lookup_task_result(thread, &TaskResultPage { task, offset: 0 })?;
                    self.check_task_cancel(thread, &result.task.group, Some(&result.task.id))?;
                    if result.task.independent {
                        return Err(bad_request("This thread is independent. Only the person can stop it."));
                    }
                    if (result.task.ended.is_none() || result.task.can_stop_group())
                        && matches!(
                            result.task.fleet.as_deref(),
                            Some(FleetTaskView::Outgoing {
                                handoff: true,
                                independent: false,
                                ..
                            })
                        )
                    {
                        let stop = self.plan_group_stop(thread, &result.task.group, self.agent_of(thread))?;
                        return Ok((caller, TaskTool::StopGroup(stop)));
                    }
                    if let Some(state) = result.task.fleet.as_deref().and_then(FleetTaskView::status) {
                        match state {
                            FleetTaskState::Stopping => {
                                return Err(bad_request(
                                    "Stop is pending. Ask the person to use fleet sync to check with the assigned machine.",
                                ));
                            }
                            FleetTaskState::OutcomeUnknown => {
                                return Err(bad_request(
                                    "The local wait ended. Work may still be running on the assigned machine.",
                                ));
                            }
                            _ if result.task.ended.is_none() => {
                                return Err(bad_request(
                                    "This paired assignment is still open. Ask the person to use fleet stop for this task.",
                                ));
                            }
                            _ => (),
                        }
                    }
                    if result.task.waits_to_start() {
                        return Ok((caller, TaskTool::StopWaiting(result.task.id)));
                    }
                    let child = result
                        .task
                        .child
                        .filter(|_| result.task.ended.is_none())
                        .ok_or_else(|| bad_request("This task has already ended."))?;
                    let stop = self.recorded().task_to_stop(&result.task.id, child);
                    TaskTool::Stop(stop.map_err(|err| error_outcome(ErrorCode::StorageError, &err))?)
                }
            },
        };
        Ok((caller, tool))
    }

    fn check_task_cancel(&self, parent: &str, group: &str, task: Option<&str>) -> Result<(), RequestOutcome> {
        if self
            .recorded()
            .cancel_would_end_pause(parent, group, task)
            .map_err(|err| error_outcome(ErrorCode::StorageError, &err))?
        {
            return Err(bad_request(
                "The person paused this work. Only they can resume or stop it.",
            ));
        }
        Ok(())
    }

    fn lookup_task_result(&self, thread: &str, page: &TaskResultPage) -> Result<TaskResult, RequestOutcome> {
        Self::task_page(self.recorded().task_result(thread, page))
    }

    fn task_page(page: Result<Option<TaskResult>, String>) -> Result<TaskResult, RequestOutcome> {
        page.map_err(|_| error_outcome(ErrorCode::StorageError, "Could not look up this task."))?
            .ok_or_else(|| bad_request("There is no such task in this thread and folder."))
    }

    pub(in super::super) fn checked_task_result(
        &mut self,
        caller: &MainCaller,
        thread: &str,
        page: &TaskResultPage,
        folder: Option<&CheckedFolder>,
        log: &mut Log,
    ) -> RequestOutcome {
        let Some(active) = self.turns.working_turn(thread).filter(|_| caller.valid(self, thread)) else {
            return task_reply(stale_caller());
        };
        let turn = active.turn;
        let evidence = TaskEvidence::Result(&page.task);
        if !folder.is_some_and(|folder| {
            self.verify_task_recipient(thread, active, &caller.session, folder, evidence)
                .is_ok()
        }) {
            return task_reply(error_outcome(
                ErrorCode::Refused,
                "This session cannot receive task results.",
            ));
        }
        let mut result = match self.lookup_task_result(thread, page) {
            Ok(result) => result,
            Err(outcome) => return task_reply(outcome),
        };
        if result.task.group_paused() && result.task.ended.is_some() {
            return task_reply(error_outcome(
                ErrorCode::Refused,
                "This group is paused. Its results will be available after the person resumes it.",
            ));
        }
        let available = match &result.task.child {
            Some(child) => self.recorded().delegate_available(thread, &child.thread),
            None => {
                result.task.state == TaskState::Refused
                    || result.task.unstarted()
                    || matches!(result.task.fleet.as_deref(), Some(FleetTaskView::Outgoing { .. }))
            }
        };
        if !available {
            return task_reply(bad_request("This task’s child is unavailable."));
        }
        if !result.task.access.limited()
            && let Some(child) = &result.task.child
        {
            result.files = self.recorded().task_files(&child.thread, child.turn).ok();
        }
        if page.offset != 0 && result.note.is_none() {
            let Some(answer) = &result.answer else {
                return task_reply(bad_request("This task has no completed answer to read."));
            };
            if answer.is_empty() {
                return task_reply(bad_request(
                    "This offset does not start a character in the assigned answer.",
                ));
            }
        }
        let comparing = result
            .task
            .child
            .as_ref()
            .is_some_and(|child| self.recorded().comparing_turn(&child.thread, child.turn));
        let arrives = result.task.ended.is_some() && !comparing;
        let ended = match self.record().result_read(thread, &page.task, turn, arrives) {
            Ok(ended) => ended,
            Err(err) => {
                crate::service::wire::store_failed(log, &err);
                return task_reply(error_outcome(ErrorCode::StorageError, "Could not look up this task."));
            }
        };
        match Self::task_page(self.record().receive_result_page(thread, turn, page)) {
            Ok(mut now) => {
                now.files = result.files;
                result = now;
            }
            Err(outcome) => {
                let mut outcome = task_reply(outcome);
                outcome.broadcasts.extend(ended);
                return outcome;
            }
        }
        match self.note_on_result(thread, turn, &result, page.offset == 0) {
            Ok(Some(note)) => {
                result.note = Some(match result.note {
                    Some(reason) => format!("{reason} {note}"),
                    None => note,
                });
            }
            Ok(None) => {}
            Err(err) => crate::service::wire::store_failed(log, &err),
        }
        RequestOutcome {
            reply: Some(tool_json(&result)),
            subscribe: None,
            broadcasts: ended,
        }
    }

    fn note_on_result(
        &self,
        thread: &str,
        turn: u64,
        result: &TaskResult,
        first_page: bool,
    ) -> Result<Option<String>, String> {
        let record = self.recorded();
        let task = &result.task;
        let child = task.child.as_ref().filter(|_| task.ended.is_none());
        let mut note = String::new();
        if let Some(child) = child
            && !record.results_to_read(&child.thread)?.is_empty()
        {
            note.push_str(ITS_ANSWER_ON_HOLD);
        }
        note.push_str(&self.own_answer_on_hold(thread, turn)?);
        if first_page
            && task.ended.is_some()
            && let Some(parent) = record.meta(thread)?
        {
            note.push_str(&self.guidance_on_copies(&parent.cwd, std::slice::from_ref(result))?);
        }
        Ok(Some(note.trim_start().to_owned()).filter(|note| !note.is_empty()))
    }

    pub(in super::super) fn own_answer_on_hold(&self, thread: &str, turn: u64) -> Result<String, String> {
        let record = self.recorded();
        let unread = record.results_to_read(thread)?;
        Ok(if unread.is_empty() || record.is_assigned_turn(thread, turn)? {
            self.answer_on_hold(thread)?
        } else {
            NOT_THIS_TURN.into()
        })
    }

    pub(in crate::service) fn checked_roles(
        &mut self,
        peer: u64,
        mut request: DelegateGroup,
        bridge: Option<(Box<MainCaller>, Box<RoleCall>)>,
        result: &super::super::instances::ProjectResult,
        log: &mut Log,
    ) -> RequestOutcome {
        let roster = match &result.roster {
            Some(Ok(roster)) => roster,
            failed => {
                let reason = match failed {
                    Some(Err(error)) => &error.message,
                    _ => "Lever couldn’t check saved roles. Try again.",
                };
                let outcome = error_outcome(ErrorCode::Refused, reason);
                return if bridge.is_some() { task_reply(outcome) } else { outcome };
            }
        };
        if let Some((caller, call)) = bridge {
            return self.process_bridge_call(
                peer,
                McpCall {
                    auth: &caller.auth,
                    session: &caller.token,
                    meta_session: call.meta.as_deref(),
                    tool: mcp::TOOL_DELEGATE,
                    arguments: &call.arguments,
                },
                call.work.map(|work| Approval {
                    turn: caller.turn,
                    arrived: caller.arrived,
                    work: Some(work),
                    workspace: None,
                    replaces: request.replaces,
                }),
                Some((&caller, roster)),
                log,
            );
        }
        if let Err(outcome) = self.apply_roles(&mut request, roster) {
            return outcome;
        }
        self.give_persons_work(peer, request)
    }

    pub(super) fn run_task_tool(
        &mut self,
        peer: u64,
        thread: &str,
        caller: Box<MainCaller>,
        tool: TaskTool,
        log: &mut Log,
    ) -> RequestOutcome {
        let outcome = match tool {
            TaskTool::ReadRoles(request, call) => self.read_roles(peer, *request, Some((caller, call))),
            TaskTool::Targets { instance } => {
                let outcome = self.handle_targets(
                    peer,
                    TargetsQuery {
                        thread: Some(thread),
                        project: None,
                        cwd: None,
                        parent_instance: None,
                        parent_mode: None,
                        instance: instance.as_deref(),
                    },
                    Some(caller),
                );
                return self.targets_reply(
                    thread,
                    instance.is_none() && self.project_delegation().is_empty(),
                    outcome,
                );
            }
            TaskTool::Give(proposal) => {
                let Proposal {
                    request,
                    members,
                    parent,
                    allowed,
                    ..
                } = *proposal;
                self.check_assignment(peer, request, members, allowed, parent.cwd, Some(caller))
            }
            TaskTool::Workspace(selection, reviewed) => {
                self.task_workspace(peer, thread, &caller, &selection, reviewed.as_deref(), log)
            }
            TaskTool::Stop(stop) => {
                let child = stop.child.clone();
                let outcome = self.cancel_delegate(stop, log);
                let tasks = self.recorded().task_for_child(&child.thread).map(|row| {
                    row.filter(|(parent, task)| parent == thread && task.child.as_ref() == Some(&child))
                        .map(|(_, task)| task)
                        .into_iter()
                        .collect()
                });
                return stop_reply(outcome, thread, tasks);
            }
            TaskTool::StopWaiting(task) => self.stop_waiting_task(&task),
            TaskTool::StopGroup(stop) => {
                let group = stop.group.clone();
                let outcome = self.stop_group(stop, log);
                return stop_reply(outcome, thread, self.recorded().group_tasks(thread, &group));
            }
            TaskTool::Result { page, cwd } => self.check_project_folders(
                peer,
                ProjectCheck::Result {
                    caller,
                    thread: thread.into(),
                    page,
                    cwd,
                },
            ),
        };
        self.receipt_reply(peer, outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::lever::MODEL_WITHOUT_AUTO;
    use serde_json::json;

    #[test]
    fn a_model_without_auto_does_not_hide_another_harness_still_checking_sign_in() {
        let mut incompatible: DelegateTarget = serde_json::from_value(json!({
            "instance":"one", "name":"One", "status":"incompatible-access",
            "detail":MODEL_WITHOUT_AUTO, "models":[]
        }))
        .unwrap();
        let pending: DelegateTarget = serde_json::from_value(json!({
            "instance":"two", "name":"Two", "status":"checking-sign-in", "models":[]
        }))
        .unwrap();
        assert_eq!(
            unavailable_message(std::slice::from_ref(&incompatible), "unread"),
            MODEL_WITHOUT_AUTO
        );
        for detail in [Some(MODEL_WITHOUT_AUTO), None] {
            incompatible.detail = detail.map(str::to_owned);
            let expected = if detail.is_some() {
                "Lever is checking sign-in. Try again shortly."
            } else {
                ACCESS_UNCONFIRMED
            };
            let mut targets = [incompatible.clone(), pending.clone()];
            for _ in 0..2 {
                assert_eq!(unavailable_message(&targets, "unread"), expected);
                targets.reverse();
            }
        }
    }
}
