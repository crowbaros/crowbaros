use super::super::decode::MainCaller;
use super::super::requests;
use super::{ErrorCode, Log, McpCall, RequestOutcome, Service, error_outcome, task_reply, tasks};
use crate::mcp::goals::Request;
use crate::project::ProjectError;
use crowbar_protocol::lever::{GOAL_VERSION, GoalActor, GoalRevision, GoalWork, ProjectGoals};
use serde::Serialize;
use serde_json::{Value, json};

const MAIN: &str = "Route work only from the live main session answering the person in the project conversation.";
const INPUT: &str = "Choose list, add or correct. Each change needs a key and wording. Correct also needs the goal and current revision.";

#[derive(Serialize)]
#[serde(tag = "reply", rename = "goal-changed")]
struct GoalReceipt {
    version: u8,
    project: String,
    thread: String,
    key: String,
    goal: Value,
    replayed: bool,
    pending_stops: Vec<String>,
    unmatched_helpers: u32,
}

fn failed(error: ProjectError) -> RequestOutcome {
    error_outcome(error.code(), error.message())
}

fn details(thread: &str, goal: &GoalRevision) -> Value {
    let routes: Vec<_> = goal
        .routes
        .iter()
        .map(|route| {
            let mut item = json!(route);
            item["link"] = json!(route.link());
            item
        })
        .collect();
    json!({
        "link":crowbar_protocol::lever::goal_link(thread, &goal.goal),
        "goal":goal.goal,"revision":goal.revision,"state":goal.state,"text":goal.text,
        "turn":goal.turn,"changed_turn":goal.changed_turn,"done_when":goal.done_when,"stop_when":goal.stop_when,
        "actor":goal.actor,"change":goal.change,"scope":goal.scope,"routes":routes,"earlier_routes":goal.earlier_routes,
    })
}

impl Service {
    pub(in crate::service) fn goal_confirmations(&self) -> impl Iterator<Item = (u64, &GoalWork)> {
        self.proposed_assignments().map(|(peer, goal, _)| (peer, goal))
    }

    fn proposed_assignments(&self) -> impl Iterator<Item = (u64, &GoalWork, bool)> {
        self.mcp.confirmations.iter().filter_map(|(&peer, held)| {
            let super::Confirmation::Action(held) = held else {
                return None;
            };
            let work = held.approval.work.as_ref()?;
            Some((peer, work.goal.as_ref()?, work.inherited_goal))
        })
    }

    pub(in crate::service) fn withdraw_goal_assignments(
        &mut self,
        thread: &str,
        goal: &GoalRevision,
        log: &mut Log,
    ) -> Vec<super::Broadcast> {
        let edit = goal.change == crowbar_protocol::lever::GoalChangeKind::Edit;
        let peers: Vec<_> = self
            .proposed_assignments()
            .filter_map(|(peer, work, inherited)| (work.goal == goal.goal && !(edit && inherited)).then_some(peer))
            .collect();
        self.withdraw_requests(
            |waiting| waiting.thread_id == thread &&
                matches!(waiting.target, super::super::turns::RequestTarget::Bridge(peer) if peers.contains(&peer)),
            log,
        )
    }

    pub(super) fn may_route_work(&self, thread: &str) -> Result<(), RequestOutcome> {
        if self
            .thread_harness(thread)
            .is_none_or(crate::harness::Harness::is_planning)
            || self.turns.working_turn(thread).is_none_or(|turn| turn.mode == "plan")
        {
            return Err(error_outcome(
                ErrorCode::Refused,
                "Leave goals unchanged while planning.",
            ));
        }
        Ok(())
    }

    pub(super) fn goal_caller(
        &self,
        thread: &str,
        caller: &MainCaller,
    ) -> Result<(String, Option<GoalWork>), RequestOutcome> {
        if caller.live_main_mode(self, thread).is_none()
            || self.session_change_pending(thread)
            || self.began_as_delegate(thread)
            || !self.may_have_delegates(thread)
            || self.recorded().goal_closed(thread, caller.turn)
        {
            return Err(error_outcome(ErrorCode::Unauthorized, MAIN));
        }
        self.recorded().routing_source(thread, caller.turn).map_err(failed)
    }

    pub(super) fn agent_goal(&mut self, thread: &str, call: &McpCall<'_>, log: &mut Log) -> RequestOutcome {
        let Some(caller) = self.claim_main_call(thread, call, None) else {
            return task_reply(self.not_main(thread, MAIN));
        };
        let (project, target) = match self.goal_caller(thread, &caller) {
            Ok(source) => source,
            Err(error) => return task_reply(error),
        };
        let request = Request::parse(call.arguments);
        if let Some(Request::List { after }) = request {
            let query = ProjectGoals {
                version: GOAL_VERSION,
                project,
                thread: thread.into(),
                goal: None,
                source_turn: None,
                after,
                request: None,
            };
            let page = match self.recorded().goal_instructions(&query) {
                Ok(page) => page,
                Err(error) => return task_reply(failed(error)),
            };
            return RequestOutcome {
                reply: Some(tasks::tool_json(&json!({
                    "project":page.project, "thread":thread, "turn":caller.turn, "target":target,
                    "goals":page.goals.iter().map(|row| details(thread, row)).collect::<Vec<_>>(), "next":page.next
                }))),
                ..Default::default()
            };
        }
        let Some(change) = request.and_then(|request| request.change(project, thread, caller.turn)) else {
            return task_reply(error_outcome(ErrorCode::InvalidRequest, INPUT));
        };
        if let Err(error) = self.may_route_work(thread) {
            return task_reply(error);
        }
        let public = requests::task_scope(self.secret_files(), thread, call.arguments) && {
            let cards = self.share_cards();
            requests::public_fields(call.arguments, &|text| !cards.note_contains_share(thread, text))
        };
        if !public {
            return task_reply(error_outcome(
                ErrorCode::Refused,
                "Leave private input and shares out of project goals.",
            ));
        }
        let (saved, stop) = match self
            .record()
            .change_goal(&change, false, GoalActor::Agent, Some(caller.turn))
        {
            Ok(saved) => saved,
            Err(error) => return task_reply(failed(error)),
        };
        let broadcasts = self.publish_goal_change(&saved, stop, log);
        RequestOutcome {
            reply: Some(tasks::tool_json(&GoalReceipt {
                version: saved.version,
                project: saved.project,
                thread: saved.thread,
                key: saved.key,
                goal: details(thread, &saved.goal),
                replayed: saved.replayed,
                pending_stops: saved.pending_stops,
                unmatched_helpers: saved.unmatched_helpers,
            })),
            broadcasts,
            subscribe: None,
        }
    }
}
