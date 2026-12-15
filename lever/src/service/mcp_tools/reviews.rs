use super::super::decode::ReviewCaller;
use super::super::delegation::ReviewCapacity;
use super::super::instances::ProjectCheck;
use super::super::turns::TurnDispatch;
use super::super::wire::ReplyFrame;
use super::{HarnessKey, McpCall, RequestOutcome, Service, WireReply, error_outcome, mcp, mcp_result};
use crate::log::Log;
use crate::store::{ReviewFolder, ReviewGroup, ReviewResult, TaskEvidence, TaskResultPage};
use crowbar_protocol::lever::{DelegationWhen, ErrorCode, ReviewAssignment, TaskChild, TaskState};
use serde::Serialize;
use serde_json::Value;

impl ReviewCaller {
    pub(in super::super) fn valid(&self, service: &Service, thread: &str) -> bool {
        let Some(HarnessKey::Thread(owner)) = service.mcp.authenticate(&self.auth) else {
            return false;
        };
        if owner != thread || !service.offers_review_tools(thread) {
            return false;
        }
        let Some(harness) = service.thread_harness(thread) else {
            return false;
        };
        if (harness.bridge_requires_confirmation().is_some() || !self.token.is_empty())
            && service.mcp.thread_for_session_token(&self.token) != Some(thread)
        {
            return false;
        }
        let Some(active) = service.turns.working_turn(thread) else {
            return false;
        };
        let TurnDispatch::PromptInFlight { session_id } = &active.dispatch else {
            return false;
        };
        let slot = service.slot_instance_id(&HarnessKey::Thread(thread.to_string()));
        let record = service.recorded();
        let Ok(Some(parent)) = record.meta(thread) else {
            return false;
        };
        self.turn == active.turn
            && !active.unsaved
            && active.stop_asked.is_none()
            && !record.stop_pending(Some(thread))
            && !record.being_deleted(thread)
            && !record.stop_stands(thread)
            && !parent.has_pending_move()
            && matches!(record.archived(thread), Ok(false))
            && parent.working_turn == Some(self.turn)
            && parent.harness_instance == slot
            && parent.session_instance == slot
            && parent.cwd == active.cwd
            && parent.harness_session_id.as_ref() == Some(&self.session)
            && session_id == &self.session
            && harness.review_call_current(session_id, &self.evidence)
            && !harness.is_subagent_session(session_id)
            && harness.session_for_thread(thread) == Some(session_id.as_str())
            && harness.thread_for_session(session_id) == Some(thread)
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Discovery {
    instance: Option<String>,
}

#[derive(Serialize)]
struct DiscoveryReply<'a> {
    #[serde(flatten)]
    choices: &'a WireReply,
    capacity: ReviewCapacity,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Submission {
    key: String,
    purpose: Option<String>,
    assignments: Vec<ReviewAssignment>,
    research: Option<crate::store::Research>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Task {
    task: String,
}

pub(super) enum ReviewTool {
    Targets(Option<String>),
    Give(ReviewGroup),
    Result { page: TaskResultPage, cwd: String },
    Stop(TaskChild),
}

fn bad_request(message: &str) -> RequestOutcome {
    error_outcome(ErrorCode::InvalidRequest, message)
}

pub(in super::super) fn stale_review_caller() -> RequestOutcome {
    error_outcome(
        ErrorCode::Unauthorized,
        "A review tool needs the live main session and its current turn.",
    )
}

fn tool_json(value: &impl Serialize) -> ReplyFrame {
    match serde_json::to_string(value) {
        Ok(text) => mcp_result(true, text, None),
        Err(_) => mcp_result(false, "Could not encode the review reply.".into(), None),
    }
}

pub(in super::super) fn review_reply(mut outcome: RequestOutcome) -> RequestOutcome {
    outcome.reply = outcome.reply.map(|reply| {
        if let Some(reason) = reply.refusal_message() {
            return mcp_result(false, reason.into(), None);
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
    pub(in super::super) fn review_targets_reply(&self, mut outcome: RequestOutcome) -> RequestOutcome {
        let Some(choices @ WireReply::ReviewTargets { thread, .. }) =
            outcome.reply.as_ref().and_then(ReplyFrame::as_reply)
        else {
            return review_reply(outcome);
        };
        outcome.reply = Some(match self.review_capacity(thread) {
            Ok(capacity) => tool_json(&DiscoveryReply { choices, capacity }),
            Err(_) => mcp_result(false, "Could not check this thread’s task capacity.".into(), None),
        });
        outcome
    }

    pub(super) fn review_call(
        &mut self,
        thread: &str,
        call: &McpCall<'_>,
        confirmed: Option<u64>,
    ) -> Result<(Box<ReviewCaller>, ReviewTool), RequestOutcome> {
        let Some(evidence) = call.meta_session else {
            return Err(stale_review_caller());
        };
        let Some(harness) = self.thread_harness_mut(thread) else {
            return Err(stale_review_caller());
        };
        if confirmed.is_none()
            && !harness.claim_review_call(evidence, call.tool, call.arguments, !call.session.is_empty())
        {
            return Err(stale_review_caller());
        }
        let Some(session) = harness.session_for_thread(thread).map(str::to_owned) else {
            return Err(stale_review_caller());
        };
        let Some(turn) = self.recorded().working_turn_number(thread) else {
            return Err(stale_review_caller());
        };
        let caller = Box::new(ReviewCaller {
            turn,
            session,
            evidence: evidence.into(),
            auth: call.auth.into(),
            token: call.session.into(),
        });
        if confirmed.is_some_and(|number| number != turn) || !caller.valid(self, thread) {
            return Err(stale_review_caller());
        }
        let args = call.arguments.clone();
        let tool = match call.tool {
            mcp::TOOL_REVIEW_TARGETS => {
                let Discovery { instance } = serde_json::from_value(args)
                    .map_err(|_| bad_request("Give only the optional harness instance."))?;
                if instance.as_ref().is_some_and(|id| id.trim().is_empty()) {
                    return Err(bad_request("Choose a harness instance or omit it."));
                }
                ReviewTool::Targets(instance)
            }
            mcp::TOOL_DELEGATE => {
                if !args.is_object() || !args.get("research").is_none_or(super::super::decode::research_fields) {
                    return Err(bad_request(
                        "Use a research object with optional context and reuse_child, or omit it for independent reviews.",
                    ));
                }
                if !args
                    .get("assignments")
                    .and_then(Value::as_array)
                    .is_some_and(|values| values.iter().all(Value::is_object))
                {
                    return Err(bad_request("Give assignments as a list of objects."));
                }
                let Submission {
                    key,
                    purpose,
                    assignments,
                    research,
                } = serde_json::from_value(args).map_err(|_| {
                    bad_request(
                        "Give a key and one to three assignments, each with an instance, Model, effort and brief.",
                    )
                })?;
                let request = ReviewGroup {
                    thread: thread.into(),
                    turn,
                    key,
                    purpose,
                    assignments,
                    research,
                };
                super::super::decode::validate_review(&request)?;
                self.admit_review(&request)?;
                ReviewTool::Give(request)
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
            _ => {
                let Task { task } = serde_json::from_value(args).map_err(|_| bad_request("Give only a task ID."))?;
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
        &self,
        caller: &ReviewCaller,
        thread: &str,
        page: &TaskResultPage,
        folder: Option<&ReviewFolder>,
    ) -> RequestOutcome {
        let Some(active) = self.turns.working_turn(thread).filter(|_| caller.valid(self, thread)) else {
            return review_reply(stale_review_caller());
        };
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
        let result = match self.lookup_task_result(thread, page) {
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
        RequestOutcome {
            reply: Some(tool_json(&result)),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    pub(super) fn ask_for_review(&self, tool: &ReviewTool) -> bool {
        matches!(tool, ReviewTool::Give(_))
            && !self
                .delegation_settings()
                .is_some_and(|s| s.when == DelegationWhen::WheneverUseful)
    }

    pub(super) fn run_review_tool(
        &mut self,
        peer: u64,
        thread: &str,
        caller: Box<ReviewCaller>,
        tool: ReviewTool,
        log: &mut Log,
    ) -> RequestOutcome {
        review_reply(match tool {
            ReviewTool::Targets(instance) => {
                let outcome = self.handle_review_targets(peer, thread.to_string(), instance, Some(caller));
                return self.review_targets_reply(outcome);
            }
            ReviewTool::Give(request) => self.handle_review(peer, request, Some(caller)),
            ReviewTool::Stop(child) => self.cancel_review(child, log),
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
