use super::super::decode::McpCall;
use super::super::wire::ReplyFrame;
use super::spec::MAX_ACTIVE_WAITS_PER_THREAD;
use super::{PeerReply, RequestOutcome, Service, mcp_result};
use crate::fulcrum::strip_share_fences;
use crate::mcp::{DEFAULT_THREAD_WAIT_MS, MAX_THREAD_WAIT_MS};
use crate::store::HistoryAccess;
use crowbar_protocol::lever::{ThreadState, thread_link};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

const UNAVAILABLE: &str = "This thread is unavailable.";
const BAD_INPUT: &str = "Give a thread_id and optionally timeout_ms from 0 to 180000.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments<'a> {
    thread_id: &'a str,
    #[serde(default = "default_timeout")]
    timeout_ms: u64,
}

fn default_timeout() -> u64 {
    DEFAULT_THREAD_WAIT_MS
}

#[derive(Serialize)]
struct Status<'a> {
    thread_id: &'a str,
    link: String,
    timed_out: bool,
    state: ThreadState,
    waiting_on_person: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    turn: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_answer_preview: Option<String>,
}

pub(super) struct ThreadWait {
    pub(super) peer_id: u64,
    pub(super) thread_id: String,
    pub(super) turn: u64,
    pub(super) deadline: Instant,
    auth: String,
    token: String,
    session: String,
    subagent: Option<String>,
    target: String,
    target_turn: Option<u64>,
    access: HistoryAccess,
}

impl ThreadWait {
    fn current(&self, service: &Service) -> bool {
        service
            .history_caller(
                &self.thread_id,
                &self.auth,
                &self.token,
                &self.session,
                self.subagent.is_some(),
            )
            .is_some_and(|(turn, subagent)| turn == self.turn && subagent == self.subagent)
            && service
                .recorded()
                .agent_history_access(&self.thread_id, &self.target)
                .as_ref()
                == Some(&self.access)
    }

    fn status(&self, service: &Service) -> Option<ReplyFrame> {
        let record = service.recorded();
        let active = record.working_turn_number(&self.target);
        let paused = active.is_none_or(|n| Some(n) == self.target_turn) && service.waiting_on_person(&self.target);
        let working = active.is_some() && active == self.target_turn && !paused;
        if working && self.target != self.thread_id && Instant::now() < self.deadline {
            return None;
        }
        let Some(result) = record.waited_turn(&self.target, self.target_turn) else {
            return Some(mcp_result(false, UNAVAILABLE.into(), None));
        };
        let Some(link) = thread_link(&self.target, &strip_share_fences(&result.title)) else {
            return Some(mcp_result(false, UNAVAILABLE.into(), None));
        };
        let status = Status {
            thread_id: &self.target,
            link,
            timed_out: working && self.target != self.thread_id,
            last_answer_preview: result
                .preview
                .filter(|_| result.state == ThreadState::Done)
                .map(|s| strip_share_fences(&s))
                .filter(|s| !s.is_empty()),
            state: result.state,
            waiting_on_person: paused,
            turn: result.turn,
        };
        Some(match serde_json::to_string(&status) {
            Ok(text) => mcp_result(true, text, None),
            Err(_) => mcp_result(false, UNAVAILABLE.into(), None),
        })
    }
}

impl Service {
    pub(in super::super) fn handle_mcp_wait_thread(
        &mut self,
        peer_id: u64,
        thread: &str,
        session: Option<&str>,
        is_subagent: bool,
        call: &McpCall<'_>,
    ) -> RequestOutcome {
        let response = |reply| RequestOutcome {
            reply,
            subscribe: None,
            broadcasts: Vec::new(),
        };
        let error = |text: &str| response(Some(mcp_result(false, text.into(), None)));
        let Some(args) = Arguments::deserialize(call.arguments).ok().filter(|a| {
            call.arguments.is_object()
                && a.timeout_ms <= MAX_THREAD_WAIT_MS
                && crowbar_ipc::cgroup::is_valid_thread_cgroup_name(a.thread_id)
        }) else {
            return error(BAD_INPUT);
        };
        let Some(session) = session else {
            return error(UNAVAILABLE);
        };
        let Some((turn, subagent)) = self.history_caller(thread, call.auth, call.session, session, is_subagent) else {
            return error(UNAVAILABLE);
        };
        let record = self.recorded();
        let Some(access) = record.agent_history_access(thread, args.thread_id) else {
            return error(UNAVAILABLE);
        };
        let wait = ThreadWait {
            peer_id,
            thread_id: thread.into(),
            turn,
            deadline: Instant::now() + Duration::from_millis(args.timeout_ms),
            auth: call.auth.into(),
            token: call.session.into(),
            session: session.into(),
            subagent,
            target: args.thread_id.into(),
            target_turn: record.working_turn_number(args.thread_id),
            access,
        };
        if let Some(reply) = wait.status(self) {
            return response(Some(reply));
        }
        if self.waits.count_for_thread(thread) >= MAX_ACTIVE_WAITS_PER_THREAD {
            return error(&format!(
                "Too many waits are already active on this thread (limit {MAX_ACTIVE_WAITS_PER_THREAD})."
            ));
        }
        self.waits.threads.push(wait);
        response(None)
    }

    pub(in super::super) fn finish_thread_waits(&mut self, replies: &mut Vec<PeerReply>) {
        let mut pending = std::mem::take(&mut self.waits.threads);
        pending.retain(|wait| {
            let message = if wait.current(self) {
                let Some(reply) = wait.status(self) else {
                    return true;
                };
                reply
            } else {
                mcp_result(false, UNAVAILABLE.into(), None)
            };
            replies.push(PeerReply {
                peer_id: wait.peer_id,
                message,
                subscribe: None,
            });
            false
        });
        self.waits.threads = pending;
    }
}
