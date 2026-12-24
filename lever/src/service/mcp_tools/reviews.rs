use super::super::decode::MainCaller;
use super::super::delegation::{NO_ELIGIBLE_HARNESS, ReviewRequester, ReviewTargetsQuery};
use super::super::instances::ProjectCheck;
use super::super::wire::ReplyFrame;
use super::{Approval, McpCall, RequestOutcome, Service, WireReply, error_outcome, mcp, mcp_result};
use crate::log::Log;
use crate::store::{AssignmentKind, GroupStop, ReviewFolder, ReviewGroup, ReviewResult, TaskEvidence, TaskResultPage};
use crowbar_protocol::lever::{
    DelegationWhen, ErrorCode, ReviewAssignment, ReviewStatus, TaskChild, TaskKind, TaskReport, TaskState,
};
use serde::Serialize;
use serde_json::Value;
use std::fmt::Write as _;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Discovery {
    instance: Option<String>,
    #[serde(default)]
    desktop: bool,
    #[serde(default)]
    work: bool,
}

#[derive(Serialize)]
struct DiscoveryReply<'a> {
    #[serde(flatten)]
    choices: &'a WireReply,
    collaborators: Vec<&'a str>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Submission {
    key: String,
    purpose: Option<String>,
    assignments: Vec<ReviewAssignment>,
    research: Option<crate::store::Research>,
    desktop: Option<Desktop>,
    work: Option<crate::store::Work>,
    #[serde(default = "each_result")]
    report: TaskReport,
}

fn each_result() -> TaskReport {
    TaskReport::Each
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Desktop {}

#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum Cancel {
    Task(String),
    Group(String),
}

pub(super) enum ReviewTool {
    Targets {
        instance: Option<String>,
        desktop: bool,
        work: bool,
    },
    Give(ReviewGroup),
    Result {
        page: TaskResultPage,
        cwd: String,
    },
    Stop(TaskChild),
    StopGroup(GroupStop),
}

pub(super) enum ReviewAsk {
    No,
    DelegationPolicy,
    Work {
        detail: String,
        replaces: Vec<String>,
    },
    Substitution {
        requested: String,
        proposed: String,
        replaces: Vec<String>,
    },
}

fn proposed_targets(assignments: &[ReviewAssignment]) -> String {
    let targets = assignments
        .iter()
        .map(|a| format!("{} · {} · {}", a.instance, a.model, a.effort))
        .collect::<Vec<_>>()
        .join(", ");
    match assignments.len() {
        1 => targets,
        count => format!("{count} assignments ({targets})"),
    }
}

fn proposed_desktop(assignments: &[ReviewAssignment]) -> String {
    let targets = proposed_targets(assignments);
    format!("A desktop task with its own windows and input ({targets})")
}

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
    pub(in super::super) fn review_targets_reply(&self, mut outcome: RequestOutcome) -> RequestOutcome {
        let Some(choices @ WireReply::ReviewTargets { capacity, targets, .. }) =
            outcome.reply.as_ref().and_then(ReplyFrame::as_reply)
        else {
            return review_reply(outcome);
        };
        outcome.subscribe = None;
        if !targets.iter().any(|target| target.status == ReviewStatus::Available) {
            let message = if targets
                .iter()
                .any(|target| target.status == ReviewStatus::IncompatibleAccess)
            {
                "No harness can take this task with the current access. Use the parent thread or confirm compatible access there."
            } else {
                NO_ELIGIBLE_HARNESS
            };
            outcome.reply = Some(tool_json(&serde_json::json!({"targets": [], "message": message})));
            return outcome;
        }
        outcome.reply = Some(if capacity.is_some() {
            tool_json(&DiscoveryReply {
                choices,
                collaborators: targets
                    .iter()
                    .filter(|t| {
                        t.status == ReviewStatus::Available
                            && self
                                .instance_config(&t.instance)
                                .is_some_and(|config| crate::factory::can_collaborate(config.kind))
                    })
                    .map(|t| t.instance.as_str())
                    .collect(),
            })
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
            mcp::TOOL_REVIEW_TARGETS => {
                let Discovery {
                    instance,
                    desktop,
                    work,
                } = serde_json::from_value(args)
                    .map_err(|_| bad_request("Give an optional harness instance and one desktop or work flag."))?;
                if desktop && work {
                    return Err(bad_request("Ask for desktop or work choices, not both."));
                }
                if instance.as_ref().is_some_and(|id| id.trim().is_empty()) {
                    return Err(bad_request("Choose a harness instance or omit it."));
                }
                ReviewTool::Targets {
                    instance,
                    desktop,
                    work,
                }
            }
            mcp::TOOL_DELEGATE => {
                if let Some(desktop) = args.get("desktop")
                    && (!desktop.is_object() || args.get("research").is_some())
                {
                    return Err(bad_request(
                        "Give desktop as an empty object for one fresh desktop task. Omit research.",
                    ));
                }
                if let Some(work) = args.get("work")
                    && (!work.is_object()
                        || !work.get("reuse_child").is_none_or(Value::is_string)
                        || !work.get("files").is_none_or(|files| {
                            files.as_array().is_some_and(|files| files.iter().all(Value::is_string))
                        })
                        || args.get("research").is_some()
                        || args.get("desktop").is_some())
                {
                    return Err(bad_request(
                        "Give work as an object with an optional reuse_child and a list of files. Omit research and desktop.",
                    ));
                }
                if !args.is_object()
                    || !args.get("research").is_none_or(|value| {
                        super::super::decode::research_fields(value)
                            && value.get("collaborate").is_none_or(Value::is_boolean)
                            && value.get("inherit").is_none_or(Value::is_boolean)
                    })
                {
                    return Err(bad_request(
                        "Omit research for independent reviews. In research, use text for context and reuse_child and booleans for collaborate and inherit.",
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
                    desktop,
                    work,
                    report,
                } = serde_json::from_value(args).map_err(|_| {
                    bad_request(
                        "Give a key and one to three assignments, each with an instance, Model, effort and brief.",
                    )
                })?;
                if matches!(report, TaskReport::Other(_)) {
                    return Err(bad_request(
                        "Choose each or group for report, or omit it to hear each result.",
                    ));
                }
                let mut request = ReviewGroup {
                    report,
                    thread: thread.into(),
                    turn,
                    key,
                    purpose,
                    assignments,
                    replaces: approval.map_or_default(|approval| approval.replaces),
                    assignment: match (desktop, research, work) {
                        (Some(_), None, None) => AssignmentKind::Desktop,
                        (None, Some(options), None) => AssignmentKind::Research(options),
                        (None, None, Some(options)) => AssignmentKind::Work(options),
                        (None, None, None) => AssignmentKind::Review,
                        _ => return Err(bad_request("Choose one kind of assignment.")),
                    },
                };
                super::super::decode::validate_review(&request)?;
                self.admit_review(&request)?;
                if !super::super::requests::task_scope(self.secret_files(), thread, call.arguments) {
                    return Err(bad_request("Keep private input and shares out of assignments."));
                }
                if let crate::store::AssignmentKind::Research(research) = &mut request.assignment
                    && research.inherit
                {
                    let history = self
                        .recorded()
                        .research_history(thread, turn)
                        .map_err(|_| bad_request("Could not read the parent’s earlier turns."))?;
                    if !super::super::requests::task_scope(self.secret_files(), thread, &history) {
                        return Err(bad_request("Choose text without private input instead."));
                    }
                    research.history = Some(crate::format::escape_prompt_json(&history.to_string()));
                    super::super::decode::validate_review(&request)?;
                }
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
        if result.task.kind == crowbar_protocol::lever::TaskKind::Work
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

    pub(super) fn review_ask(&self, thread: &str, tool: &ReviewTool) -> ReviewAsk {
        let ReviewTool::Give(request) = tool else {
            return ReviewAsk::No;
        };
        let ask = self.assignment_ask(thread, request);
        if !request.is_work() {
            return ask;
        }
        let (mode, detail) = self.work_detail(thread, request);
        match ask {
            ReviewAsk::Substitution {
                requested,
                proposed,
                replaces,
            } => ReviewAsk::Work {
                detail: format!("Requested: {requested}\nProposed: {proposed}\n\n{detail}"),
                replaces,
            },
            ReviewAsk::No if super::caller::acts_freely(&mode) => ReviewAsk::No,
            _ => ReviewAsk::Work {
                detail,
                replaces: Vec::new(),
            },
        }
    }

    fn assignment_ask(&self, thread: &str, request: &ReviewGroup) -> ReviewAsk {
        match self.recorded().turn_delegate(thread, request.turn) {
            Ok(Some(requested)) => {
                if matches!(request.assignment, AssignmentKind::Desktop) {
                    return ReviewAsk::Substitution {
                        requested: requested.label(),
                        proposed: proposed_desktop(&request.assignments),
                        replaces: Vec::new(),
                    };
                }
                let exact_match = request.assignments.len() == 1
                    && request
                        .assignments
                        .first()
                        .is_some_and(|a| requested.matches_assignment(&a.instance, &a.model, &a.effort));
                let already_assigned = self
                    .recorded()
                    .turn_has_other_review(thread, request.turn, &request.key)
                    .unwrap_or(true)
                    || self.has_pending_review_assign(thread, request.turn, &request.key);
                if !exact_match || already_assigned {
                    let mut proposed = proposed_targets(&request.assignments);
                    if already_assigned && request.assignments.len() == 1 {
                        proposed.insert_str(0, "additional assignment: ");
                    }
                    return ReviewAsk::Substitution {
                        requested: requested.label(),
                        proposed,
                        replaces: Vec::new(),
                    };
                }
            }
            Ok(None) => match self.recorded().standing_choices(thread, request.turn) {
                Ok(chosen) => {
                    let desktop = matches!(request.assignment, AssignmentKind::Desktop);
                    let kept = request.assignments.iter().all(|a| {
                        chosen.iter().any(|(_, target, kind)| {
                            target.matches_assignment(&a.instance, &a.model, &a.effort)
                                && (!desktop || *kind == TaskKind::Desktop)
                        })
                    });
                    if !chosen.is_empty() && !kept {
                        let mut requested = Vec::new();
                        let mut replaces = Vec::new();
                        for (task, mut target, _) in chosen {
                            if let Some(instance) = self.instance_config(&target.instance) {
                                target.name.clone_from(&instance.name);
                            }
                            let label = target.label();
                            if !requested.contains(&label) {
                                requested.push(label);
                            }
                            replaces.push(task);
                        }
                        return ReviewAsk::Substitution {
                            requested: requested.join(", "),
                            replaces,
                            proposed: if desktop {
                                proposed_desktop(&request.assignments)
                            } else {
                                proposed_targets(&request.assignments)
                            },
                        };
                    }
                }
                Err(_) => return ReviewAsk::DelegationPolicy,
            },
            Err(_) => return ReviewAsk::DelegationPolicy,
        }
        if !self
            .delegation_settings()
            .is_some_and(|s| s.when == DelegationWhen::WheneverUseful)
        {
            return ReviewAsk::DelegationPolicy;
        }
        ReviewAsk::No
    }

    /// The parent's mode, and what the person reads before a child may change
    /// files.
    fn work_detail(&self, thread: &str, request: &ReviewGroup) -> (String, String) {
        let meta = self.recorded().meta(thread).ok().flatten();
        let mode = meta.as_ref().map_or("", |meta| meta.mode.as_str());
        let access = crowbar_protocol::lever::mode_name(mode, &[]);
        let folder = meta.as_ref().map_or("", |meta| meta.cwd.as_str());
        let mut detail = request
            .assignments
            .iter()
            .map(|choice| {
                let name = self
                    .instance_config(&choice.instance)
                    .map_or(choice.instance.as_str(), |instance| instance.name.as_str());
                format!(
                    "{name} · {} · {}\n{folder}\nAccess: {access}\n\n{}",
                    choice.model, choice.effort, choice.brief
                )
            })
            .collect::<String>();
        for (label, text) in request
            .assignments
            .iter()
            .flat_map(|choice| [("Done when", &choice.done_when), ("Stop when", &choice.stop_when)])
        {
            if let Some(text) = text {
                let _ = write!(detail, "\n\n{label}: {text}");
            }
        }
        if !request.expected_files().is_empty() {
            let _ = write!(
                detail,
                "\n\nExpected to change: {}",
                request.expected_files().join(", ")
            );
        }
        if let Some(child) = request.reuse_child() {
            let _ = write!(detail, "\n\nContinues child {child}");
        }
        (mode.to_owned(), detail)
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
            ReviewTool::Targets {
                instance,
                desktop,
                work,
            } => {
                let outcome = self.handle_review_targets(
                    peer,
                    ReviewTargetsQuery {
                        desktop,
                        work,
                        thread: Some(thread),
                        cwd: None,
                        parent_instance: None,
                        parent_mode: None,
                        instance: instance.as_deref(),
                    },
                    Some(caller),
                );
                return self.review_targets_reply(outcome);
            }
            ReviewTool::Give(request) => self.handle_review(peer, request, Some(caller)),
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
