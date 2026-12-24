use super::super::decode::MainCaller;
use super::super::delegation::{NO_ELIGIBLE_HARNESS, Proposal, ReviewRequester, TargetsQuery, takes_work};
use super::super::instances::{ProjectCheck, TargetList};
use super::super::wire::ReplyFrame;
use super::{Approval, McpCall, RequestOutcome, Service, WireReply, error_outcome, mcp, mcp_result};
use crate::log::Log;
use crate::store::{GroupStop, ReviewFolder, ReviewGroup, ReviewResult, TaskEvidence, TaskResultPage};
use crowbar_protocol::lever::{ErrorCode, ReviewStatus, TaskChild, TaskState};
use serde::Serialize;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Discovery {
    instance: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum Cancel {
    Task(String),
    Group(String),
}

pub(super) enum ReviewTool {
    Targets { instance: Option<String> },
    Give(Box<Proposal>),
    Result { page: TaskResultPage, cwd: String },
    Stop(TaskChild),
    StopGroup(GroupStop),
}

const CHANGED_SINCE: &str = "The access or the work changed after the person allowed it. Give it again.";

fn bad_request(message: &str) -> RequestOutcome {
    error_outcome(ErrorCode::InvalidRequest, message)
}

pub(super) const STALE_REVIEW: &str = "A review tool needs the live main session and its current turn.";

pub(in super::super) fn stale_review_caller() -> RequestOutcome {
    error_outcome(ErrorCode::Unauthorized, STALE_REVIEW)
}

pub(super) fn tool_json(value: &impl Serialize) -> ReplyFrame {
    match serde_json::to_string(value) {
        Ok(text) => mcp_result(true, text, None),
        Err(_) => mcp_result(false, "Could not encode the review reply.".into(), None),
    }
}

pub(in super::super) fn review_reply(mut outcome: RequestOutcome) -> RequestOutcome {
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
            None => mcp_result(false, "Could not read the review reply.".into(), None),
        }
    });
    outcome.subscribe = None;
    outcome
}

impl Service {
    pub(in super::super) fn targets_reply(mut outcome: RequestOutcome) -> RequestOutcome {
        let Some(choices @ WireReply::DelegateTargets { capacity, targets, .. }) =
            outcome.reply.as_ref().and_then(ReplyFrame::as_reply)
        else {
            return review_reply(outcome);
        };
        outcome.subscribe = None;
        outcome.reply = Some(if !targets.iter().any(takes_work) {
            let message = if targets
                .iter()
                .any(|target| target.status == ReviewStatus::IncompatibleAccess)
            {
                "Lever can’t confirm this thread’s access, so no harness can take a task. Check its mode with the person or do the work here."
            } else {
                NO_ELIGIBLE_HARNESS
            };
            tool_json(&serde_json::json!({"targets": [], "message": message}))
        } else if capacity.is_some() {
            tool_json(choices)
        } else {
            mcp_result(false, "Could not check this thread’s task capacity.".into(), None)
        });
        outcome
    }

    pub(super) fn review_call(
        &mut self,
        thread: &str,
        call: &McpCall<'_>,
        approval: Option<Approval>,
    ) -> Result<(Box<MainCaller>, ReviewTool), RequestOutcome> {
        let confirmed = approval.as_ref().map(|approval| approval.turn);
        let Some(caller) = self.claim_main_call(thread, call, confirmed) else {
            return Err(self.not_main(thread, STALE_REVIEW));
        };
        let turn = caller.turn;
        let args = call.arguments.clone();
        let tool = match call.tool {
            mcp::TOOL_DELEGATE_TARGETS => {
                let Discovery { instance } =
                    serde_json::from_value(args).map_err(|_| bad_request("Give an optional harness instance."))?;
                if instance.as_ref().is_some_and(|id| id.trim().is_empty()) {
                    return Err(bad_request("Choose a harness instance or omit it."));
                }
                ReviewTool::Targets { instance }
            }
            mcp::TOOL_DELEGATE => {
                let mut args = args;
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
                let mut request: ReviewGroup = super::super::decode::delegate_request(args)?.into();
                let (allowed, replaces) = approval.map_or_default(|approval| (approval.work, approval.replaces));
                request.replaces = replaces;
                super::super::decode::validate_review(&request)?;
                let parent = self.admit_review(&request)?;
                if !super::super::requests::task_scope(self.secret_files(), thread, call.arguments) {
                    return Err(bad_request("Keep private input and shares out of assignments."));
                }
                self.add_earlier_turns(&mut request)?;
                let mut proposal = self.proposal(parent, request)?;
                if let Some(allowed) = allowed {
                    if allowed.text != proposal.work || allowed.members != proposal.members {
                        return Err(error_outcome(ErrorCode::Refused, CHANGED_SINCE));
                    }
                    proposal.allowed = true;
                }
                ReviewTool::Give(Box::new(proposal))
            }
            mcp::TOOL_TASK_RESULT => {
                let page = serde_json::from_value::<TaskResultPage>(args)
                    .ok()
                    .filter(|page| call.arguments.is_object() && !page.task.is_empty())
                    .ok_or_else(|| bad_request("Give a task ID and an optional byte offset from next_task_result."))?;
                let active = self.turns.working_turn(thread).ok_or_else(stale_review_caller)?;
                ReviewTool::Result {
                    page,
                    cwd: active.cwd.clone(),
                }
            }
            _ => match serde_json::from_value(args).map_err(|_| bad_request("Give one task ID or one group ID."))? {
                Cancel::Group(group) => {
                    ReviewTool::StopGroup(self.plan_group_stop(thread, &group, ReviewRequester::Agent)?)
                }
                Cancel::Task(task) => {
                    let result = self.lookup_task_result(thread, &TaskResultPage { task, offset: 0 })?;
                    if result.task.independent {
                        return Err(bad_request("This thread is independent. Only the person can stop it."));
                    }
                    let child = result
                        .task
                        .child
                        .filter(|_| result.task.ended.is_none())
                        .ok_or_else(|| bad_request("This task has already ended."))?;
                    ReviewTool::Stop(child)
                }
            },
        };
        Ok((caller, tool))
    }

    fn lookup_task_result(&self, thread: &str, page: &TaskResultPage) -> Result<ReviewResult, RequestOutcome> {
        self.recorded()
            .task_result(thread, page)
            .map_err(|_| error_outcome(ErrorCode::StorageError, "Could not look up this task."))?
            .ok_or_else(|| bad_request("There is no such task in this thread and folder."))
    }

    pub(in super::super) fn checked_task_result(
        &mut self,
        caller: &MainCaller,
        thread: &str,
        page: &TaskResultPage,
        folder: Option<&ReviewFolder>,
        log: &mut Log,
    ) -> RequestOutcome {
        let Some(active) = self.turns.working_turn(thread).filter(|_| caller.valid(self, thread)) else {
            return review_reply(stale_review_caller());
        };
        let turn = active.turn;
        let evidence = TaskEvidence::Result(&page.task);
        if !folder.is_some_and(|folder| {
            self.verify_task_recipient(thread, active, &caller.session, folder, evidence)
                .is_ok()
        }) {
            return review_reply(error_outcome(
                ErrorCode::Refused,
                "This session cannot receive task results.",
            ));
        }
        let mut result = match self.lookup_task_result(thread, page) {
            Ok(result) => result,
            Err(outcome) => return review_reply(outcome),
        };
        let available = match &result.task.child {
            Some(child) => self.recorded().review_available(thread, &child.thread),
            None => result.task.state == TaskState::Refused,
        };
        if !available {
            return review_reply(bad_request("This task’s child is unavailable."));
        }
        if !result.task.access.limited()
            && let Some(child) = &result.task.child
        {
            result.files = self.recorded().work_files(&child.thread, child.turn).ok();
        }
        if page.offset != 0 {
            let Some(answer) = &result.answer else {
                return review_reply(bad_request("This task has no completed answer to read."));
            };
            if answer.is_empty() {
                return review_reply(bad_request(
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
        if let Err(err) = self.record().result_read(thread, &page.task, turn, arrives) {
            crate::service::wire::store_failed(log, &err);
            return review_reply(error_outcome(ErrorCode::StorageError, "Could not look up this task."));
        }
        match self.lookup_task_result(thread, page) {
            Ok(now) => result.task.return_pending = now.task.return_pending,
            Err(outcome) => return review_reply(outcome),
        }
        RequestOutcome {
            reply: Some(tool_json(&result)),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    pub(super) fn run_review_tool(
        &mut self,
        peer: u64,
        thread: &str,
        caller: Box<MainCaller>,
        tool: ReviewTool,
        log: &mut Log,
    ) -> RequestOutcome {
        review_reply(match tool {
            ReviewTool::Targets { instance } => {
                let outcome = self.handle_targets(
                    peer,
                    TargetsQuery {
                        list: TargetList::Delegates,
                        thread: Some(thread),
                        cwd: None,
                        in_copy: false,
                        parent_instance: None,
                        parent_mode: None,
                        instance: instance.as_deref(),
                    },
                    Some(caller),
                );
                return Self::targets_reply(outcome);
            }
            ReviewTool::Give(proposal) => {
                let Proposal {
                    request,
                    members,
                    cwd,
                    allowed,
                    ..
                } = *proposal;
                self.check_assignment(peer, request, members, allowed, cwd, Some(caller))
            }
            ReviewTool::Stop(child) => self.cancel_review(child, log),
            ReviewTool::StopGroup(stop) => self.stop_group(stop, log),
            ReviewTool::Result { page, cwd } => self.check_project_folders(
                peer,
                ProjectCheck::Result {
                    caller,
                    thread: thread.into(),
                    page,
                    cwd,
                },
            ),
        })
    }
}
