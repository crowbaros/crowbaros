//! MCP tool socket auth/session tokens and project-folder actions
//! (`list-dirs`, `make-project`, and `mcp-call`).

mod actions;
mod caller;
mod decisions;
mod discussion;
mod goals;
mod guidance;
mod harnesses;
mod images;
mod launch;
mod make_project;
mod notes;
mod project_actions;
mod removal;
mod secrets;
mod skills;
mod task_workspace;
mod tasks;
mod thread_request;
mod thread_search;

use super::decode::McpCall;
use super::delegation::Card;
use super::instances::{ProjectCaller, ProjectCheck};
use super::proposed::AllowedWork;
use super::record::ReadScope;
use super::secrets::boottime;
use super::shares::{CaptureSite, PendingInputOp};
use super::thread_recordings::RecordingCaller;
use super::wire::{Broadcast, PeerReply, RequestOutcome, error_outcome, mcp_result};
use super::{HarnessKey, Service};
use crate::fulcrum;
use crate::log::Log;
use crate::mcp::{self, McpServerSpec};
use crate::project::ProjectTarget;
use crate::sys;
use crowbar_protocol::lever::{ErrorCode, ProjectCapabilityRule, Reply as WireReply};
pub(super) use decisions::AnswerPlace;
use serde_json::{Value, json};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
pub(super) use tasks::{stale_caller, task_reply};

const ELSEWHERE: &str = "elsewhere";
const IN_SYSTEM_COPY: &str = "in-system-copy";

const NOT_A_HELPERS_PROJECT: &str = "Only the main thread can be made into a project, not a subagent.";

enum Confirmation {
    Removal(Box<removal::Pending>),
    Secret(Box<secrets::PendingSecret>),
    Thread(thread_request::PendingThread),
    Search(Box<thread_search::Pending>),
    Note(notes::PendingNote),
    Action(Box<ConfirmedAction>),
    Image(Box<images::PendingImage>),
    Launch(Box<launch::PendingLaunch>),
    Project(Box<project_actions::PendingProjectAction>),
}

impl Confirmation {
    fn deadline(&self) -> Option<Duration> {
        match self {
            Self::Secret(held) => Some(held.deadline),
            Self::Thread(held) => Some(held.deadline),
            Self::Search(held) => Some(held.deadline),
            Self::Note(held) => Some(held.deadline),
            Self::Removal(_) | Self::Action(_) | Self::Image(_) | Self::Launch(_) | Self::Project(_) => None,
        }
    }
}

struct Approval {
    turn: u64,
    arrived: Instant,
    work: Option<AllowedWork>,
    workspace: Option<Box<task_workspace::Reviewed>>,
}

#[cfg(any(test, feature = "test-support"))]
impl Service {
    /// Makes every call that waits for the person's answer older.
    pub fn age_confirmations_for_test(&mut self, by: Duration) {
        for confirmation in self.mcp.confirmations.values_mut() {
            if let Confirmation::Secret(held) = confirmation {
                held.deadline = held.deadline.saturating_sub(by);
                held.expires = held.expires.saturating_sub(by);
            }
            if let Confirmation::Action(held) = confirmation
                && let Some(earlier) = held.approval.arrived.checked_sub(by)
            {
                held.approval.arrived = earlier;
            }
        }
        for held in self.mcp.deferred_secrets.values_mut() {
            held.expires = held.expires.saturating_sub(by);
        }
    }
}

struct ConfirmedAction {
    approval: Approval,
    auth: String,
    session: String,
    meta: Option<String>,
    tool: String,
    arguments: Value,
}

struct ActionReview {
    action: Box<ConfirmedAction>,
    title: String,
    detail: String,
    answers: Vec<(String, String)>,
}

fn mcp_error(text: &str) -> RequestOutcome {
    RequestOutcome {
        reply: Some(mcp_result(false, text.to_string(), None)),
        ..Default::default()
    }
}

pub(super) struct McpTools {
    discussions: HashMap<u64, Box<super::decode::DiscussionCall>>,
    waiting_lists: HashMap<u64, String>,
    image_checks: HashMap<u64, images::ImageCheck>,
    lookups: HashMap<u64, harnesses::Lookup>,
    searches: HashMap<u64, thread_search::Job>,
    launches: HashMap<u64, launch::PendingLaunch>,
    actions: HashMap<u64, actions::Action>,
    project_actions: HashMap<u64, project_actions::PendingProjectAction>,
    project_runs: HashMap<u64, project_actions::ActiveRun>,
    handoff_reviews: HashMap<u64, ActionReview>,
    confirmations: HashMap<u64, Confirmation>,
    deferred_secrets: BTreeMap<String, Box<secrets::PendingSecret>>,
    integrations: project_actions::Integrations,
    removals: removal::Removals,
    disconnected: Vec<u64>,
    /// Path to this `crowbar-lever` executable resolved once at startup so
    /// spawning `mcp-bridge` still works if the binary is replaced on disk.
    self_exe: PathBuf,
    /// Private Unix socket served to `crowbar-lever mcp-bridge` subprocesses.
    tool_socket: PathBuf,
    /// Per-harness authentication tokens given to MCP bridges spawned by each
    /// thread's harness process.
    harness_auth: BTreeMap<HarnessKey, String>,
    /// Maps each opaque per-session MCP token to its owning Lever thread ID.
    sessions: HashMap<String, String>,
}

impl McpTools {
    pub(super) fn new(tool_socket: PathBuf) -> Self {
        let self_exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("/usr/local/bin/crowbar-lever"));
        Self {
            discussions: HashMap::new(),
            self_exe,
            tool_socket,
            waiting_lists: HashMap::new(),
            image_checks: HashMap::new(),
            lookups: HashMap::new(),
            searches: HashMap::new(),
            launches: HashMap::new(),
            actions: HashMap::new(),
            project_actions: HashMap::new(),
            project_runs: HashMap::new(),
            handoff_reviews: HashMap::new(),
            confirmations: HashMap::new(),
            deferred_secrets: BTreeMap::new(),
            integrations: project_actions::Integrations::default(),
            removals: removal::Removals::default(),
            disconnected: Vec::new(),
            harness_auth: BTreeMap::new(),
            sessions: HashMap::new(),
        }
    }

    pub(super) fn disconnect(&mut self, peer: u64) -> Option<crate::wayland::AllowanceCheck> {
        self.integrations.disconnect(peer);
        self.removals.disconnect(peer);
        self.discussions.remove(&peer);
        self.waiting_lists.remove(&peer);
        self.image_checks.remove(&peer);
        self.lookups.remove(&peer);
        self.searches.remove(&peer);
        self.launches.remove(&peer);
        self.handoff_reviews.remove(&peer);
        self.project_actions.remove(&peer);
        if let Some(active) = self.project_runs.get_mut(&peer)
            && !active.detach_check()
        {
            self.project_runs.remove(&peer);
        }
        let mut removed = self.actions.remove(&peer);
        let allowances = removed.as_mut().and_then(actions::Action::take_allowances);
        if removed.is_some_and(|action| action.confirming()) || self.confirmations.remove(&peer).is_some() {
            self.disconnected.push(peer);
        }
        allowances
    }

    pub(super) fn secret_disconnected_id(&self, peer_id: u64) -> Option<String> {
        match self.confirmations.get(&peer_id) {
            Some(Confirmation::Secret(held)) => Some(held.id.clone()),
            _ => None,
        }
    }

    pub(super) fn take_disconnected(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.disconnected)
    }

    pub(super) fn decline(
        &mut self,
        peer_id: u64,
    ) -> Option<(super::wire::PeerReply, Option<crate::wayland::AllowanceCheck>)> {
        let allowances = if self.confirmations.remove(&peer_id).is_none() {
            self.actions.remove(&peer_id)?.take_allowances()
        } else {
            None
        };
        Some((
            super::wire::PeerReply {
                peer_id,
                subscribe: None,
                message: mcp_result(false, "The action was stopped.".into(), None),
            },
            allowances,
        ))
    }

    /// Registers a per-harness MCP auth token for `key` and returns the
    /// spawn-time shared MCP server spec (for thread harnesses; `Probe` needs
    /// no MCP server).
    pub(super) fn register_harness(
        &mut self,
        key: &HarnessKey,
        action_permissions: Vec<crate::actions::ActionPermission>,
    ) -> Option<McpServerSpec> {
        let HarnessKey::Thread(tid) = key else {
            return None;
        };
        let auth = sys::random_hex(16);
        self.sessions.retain(|_, owner| owner != tid);
        self.harness_auth.insert(key.clone(), auth.clone());
        Some(
            McpServerSpec::crowbar(self.self_exe.clone(), &self.tool_socket, &auth, "")
                .with_action_permissions(action_permissions),
        )
    }

    pub(super) fn remove_harness(&mut self, key: &HarnessKey) {
        self.harness_auth.remove(key);
        if let HarnessKey::Thread(tid) = key {
            self.forget_thread(tid);
        }
    }

    pub(super) fn forget_thread(&mut self, thread_id: &str) {
        self.sessions.retain(|_, tid| tid != thread_id);
    }

    /// Builds the harness-agnostic MCP server configuration for `thread_id`,
    /// minting a per-session token bound to `thread_id` while keeping that
    /// thread's harness-lifetime auth secret in the bridge's environment.
    pub(super) fn servers_for_thread(
        &mut self,
        thread_id: &str,
        action_permissions: Vec<crate::actions::ActionPermission>,
    ) -> Vec<McpServerSpec> {
        let key = HarnessKey::Thread(thread_id.to_string());
        let Some(auth) = self.harness_auth.get(&key).cloned() else {
            return Vec::new();
        };
        let session_token = match self.sessions.iter().find(|(_, tid)| tid.as_str() == thread_id) {
            Some((tok, _)) => tok.clone(),
            None => {
                let tok = sys::random_hex(16);
                self.sessions.insert(tok.clone(), thread_id.to_string());
                tok
            }
        };
        let exe = self.self_exe.clone();
        vec![
            McpServerSpec::crowbar(exe, &self.tool_socket, &auth, &session_token)
                .with_action_permissions(action_permissions),
        ]
    }

    /// Authenticates `auth` in constant time across active harness tokens and
    /// returns the owning [`HarnessKey`].
    pub(super) fn authenticate(&self, auth: &str) -> Option<HarnessKey> {
        if auth.is_empty() {
            return None;
        }
        let mut matched: Option<HarnessKey> = None;
        for (key, expected) in &self.harness_auth {
            if !expected.is_empty() && constant_time_eq(auth.as_bytes(), expected.as_bytes()) {
                matched = Some(key.clone());
            }
        }
        matched
    }

    pub(super) fn owns_bridge(&self, key: &HarnessKey, auth: &str, token: &str) -> bool {
        let Some(thread) = key.thread_id() else {
            return false;
        };
        self.harness_auth
            .get(key)
            .is_some_and(|secret| !secret.is_empty() && constant_time_eq(auth.as_bytes(), secret.as_bytes()))
            && (token.is_empty() || self.thread_for_session_token(token) == Some(thread))
    }

    pub(super) fn thread_for_session_token(&self, token: &str) -> Option<&str> {
        self.sessions.get(token).map(String::as_str)
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

impl Service {
    pub(super) fn check_wait_request(&mut self, thread: &str, arguments: &Value) -> Result<(), String> {
        if !mcp::has_wait_trigger(arguments) {
            return Err("Set 'on' to 'time' or the event to wait for.".into());
        }
        let public = super::requests::task_scope(self.secret_files(), thread, arguments)
            && arguments.get("note").is_none_or(|note| {
                let shares = self.share_cards();
                super::requests::public_fields(note, &|text| {
                    mcp::visible_wait_note(text) && !shares.note_contains_share(thread, text)
                })
            });
        if !public {
            return Err("Leave secrets, private files and shared content out of the wait's note.".into());
        }
        Ok(())
    }

    pub(super) fn next_confirmation_expiry(&self) -> Option<Duration> {
        let deadlines = self.mcp.confirmations.values().filter_map(Confirmation::deadline);
        deadlines
            .chain(self.mcp.deferred_secrets.values().map(|held| held.expires))
            .min()
            .map(|at| at.saturating_sub(boottime()).min(Duration::from_secs(60)))
    }

    pub(super) fn expire_confirmations(&mut self, log: &mut Log) -> Vec<Broadcast> {
        let now = boottime();
        let mut events = self.expire_private_requests(now, log);
        let due = |held: &Confirmation| match held {
            Confirmation::Action(action) if action.tool == mcp::TOOL_DELEGATE => action
                .arguments
                .get("paired")
                .and_then(Value::as_str)
                .is_some_and(|offer| !self.handoff_open(offer)),
            _ => held.deadline().is_some_and(|at| at <= now),
        };
        let held = self.mcp.confirmations.iter();
        let expired: Vec<_> = held.filter_map(|(&peer, held)| due(held).then_some(peer)).collect();
        for peer in expired {
            match self.mcp.confirmations.get(&peer) {
                Some(Confirmation::Secret(_)) => self.defer_secret(peer),
                Some(Confirmation::Thread(_)) => events.extend(self.expire_thread_request(peer, log)),
                Some(Confirmation::Search(_)) => events.extend(self.withdraw_search(peer, log)),
                Some(Confirmation::Note(_)) => events.extend(self.expire_note(peer, log)),
                Some(Confirmation::Action(_)) => events.extend(self.withdraw_requests(
                    |waiting| waiting.target == super::turns::RequestTarget::Bridge(peer),
                    log,
                )),
                _ => {}
            }
        }
        events
    }

    pub(super) fn restricted_bridge(&self, thread: &str) -> bool {
        self.limited_slot(thread).is_some() || !matches!(self.recorded().read_only_thread(thread), Ok(None))
    }

    fn limited_tools(&self, thread: &str) -> &'static [&'static str] {
        let open = self.limited_slot(thread).filter(|(id, _, stale)| {
            !stale
                && self
                    .instance_config(id)
                    .is_some_and(|instance| instance.enabled && crate::factory::can_collaborate(instance.kind))
        });
        open.map_or(&[], |(_, session, _)| session.tools())
    }

    fn limited_giver(&self, thread: &str) -> bool {
        self.limited_tools(thread).contains(&mcp::TOOL_DELEGATE) && self.may_have_delegates(thread)
    }

    fn collaborator(&self, thread: &str) -> bool {
        self.limited_giver(thread)
            || self.limited_tools(thread).contains(&mcp::TOOL_TASK_MESSAGE)
                && matches!(self.recorded().read_only_thread(thread), Ok(Some((source, _))) if !source.independent)
    }

    pub(super) fn takes_task_calls(&self, thread: &str) -> bool {
        self.offers_main_tools(thread)
            || self.limited_giver(thread)
                && self
                    .thread_harness(thread)
                    .is_some_and(|h| h.task_calls_ready() == std::task::Poll::Ready(true))
    }

    /// Handles `op: "mcp-list-tools"` from `crowbar-lever mcp-bridge` over
    /// Lever's private tool Unix socket, returning all dynamic OS action tools
    /// discovered from `crowbar describe`.
    pub(super) fn handle_mcp_list_tools(&mut self, peer_id: u64, auth: String) -> RequestOutcome {
        let Some(owner) = self.mcp.authenticate(&auth) else {
            return error_outcome(ErrorCode::Unauthorized, "MCP bridge authentication failed.");
        };
        if let HarnessKey::Thread(thread) = &owner
            && let Some(tools) = self.assignment_tools(thread)
        {
            return RequestOutcome {
                reply: Some(WireReply::McpTools { tools, complete: true }.into()),
                ..Default::default()
            };
        }
        if let HarnessKey::Thread(thread) = &owner
            && (self
                .thread_harness(thread)
                .is_some_and(|h| h.task_calls_ready().is_pending())
                || (matches!(self.recorded().read_only_thread(thread), Ok(None))
                    && self.capabilities().provider_keys_busy()))
        {
            self.mcp.waiting_lists.insert(peer_id, auth);
            return RequestOutcome {
                reply: None,
                subscribe: None,
                broadcasts: Vec::new(),
            };
        }
        if let HarnessKey::Thread(thread) = &owner
            && self.has_project_capabilities()
        {
            let check = images::ImageCheck::List {
                thread: thread.clone(),
                auth,
            };
            if matches!(self.recorded().read_only_thread(thread), Ok(None)) && self.start_image_check(peer_id, check) {
                return RequestOutcome::default();
            }
            return self.mcp_tool_list(owner, Err(()));
        }
        self.mcp_tool_list(owner, Ok(None))
    }

    fn kept_from(&self, tool: &str, thread: &str) -> Option<Cow<'static, str>> {
        let ordinary = matches!(self.recorded().read_only_thread(thread), Ok(None));
        if mcp::reaches_past_the_child(tool) {
            let refused = self.began_as_delegate(thread)
                || matches!(tool, mcp::TOOL_LAUNCH_THREAD | mcp::TOOL_INTEGRATE_TASK)
                    && !self.may_have_delegates(thread);
            return (ordinary && refused).then(|| self.cannot_reach(thread).into());
        }
        let refused = match tool {
            _ if mcp::DISCUSSION_TOOLS.contains(&tool) => ordinary && !self.may_discuss(thread),
            mcp::TOOL_DELEGATE | mcp::TOOL_DELEGATE_TARGETS => !self.may_delegate(thread),
            mcp::TOOL_TASK_RESULT | mcp::TOOL_CANCEL_TASK | mcp::TOOL_TASK_WORKSPACE | mcp::TOOL_REMOVE_TASK_COPIES => {
                !self.may_have_delegates(thread)
            }
            _ => false,
        };
        refused.then(|| self.cannot_delegate(thread))
    }

    fn assignment_tools(&self, thread: &str) -> Option<Vec<Value>> {
        self.restricted_bridge(thread).then(|| {
            let tools = self.limited_tools(thread);
            if tools == mcp::SYSTEM_COPY_TOOLS {
                return tools
                    .iter()
                    .filter_map(|name| self.actions.copy_action(name))
                    .map(crate::actions::ActionTool::to_mcp_tool_json)
                    .collect();
            }
            mcp::limited_tool_definitions(tools)
        })
    }

    fn task_tools(&self, thread: &str) -> Vec<Value> {
        if self.may_delegate(thread) {
            mcp::task_tool_definitions()
        } else if self.may_have_delegates(thread) && self.recorded().has_given_work(thread) != Ok(false) {
            mcp::limited_tool_definitions(&[
                mcp::TOOL_TASK_RESULT,
                mcp::TOOL_CANCEL_TASK,
                mcp::TOOL_INTEGRATE_TASK,
                mcp::TOOL_TASK_WORKSPACE,
                mcp::TOOL_REMOVE_TASK_COPIES,
            ])
        } else {
            Vec::new()
        }
    }

    fn thread_tools(&mut self, thread: &str, limit: Result<Option<ProjectCapabilityRule>, ()>) -> Vec<Value> {
        self.refresh_actions();
        let mut tools = self.actions.mcp_tool_definitions();
        if self.takes_personal_skills(thread) {
            tools.push(mcp::skills::definition());
        }
        if self.offers_main_tools(thread) {
            let child = self.began_as_delegate(thread);
            tools.extend(
                self.task_tools(thread)
                    .into_iter()
                    .filter(|tool| !child || tool["name"] != mcp::TOOL_INTEGRATE_TASK),
            );
            if self.may_discuss(thread) {
                tools.extend(mcp::discussion_tool_definitions());
            }
            if !child {
                if self.recorded().is_goal_conversation(thread) {
                    mcp::goals::offer(&mut tools);
                }
                if self.may_have_delegates(thread) {
                    tools.push(mcp::launch_tool_definition());
                }
                tools.extend(mcp::thread_action_definitions());
                tools.push(mcp::update_project_tool());
                tools.push(mcp::run_project_script_tool());
            }
        }
        if let Ok(limit) = limit
            && matches!(self.recorded().read_only_thread(thread), Ok(None))
            && self.settings_file_unchanged()
            && let crate::image_gen::deferral::ImageToolPolicy::Expose {
                steer_to_lever_backend,
                target_label,
            } = self.image_tool_policy_for_thread(thread, limit.as_ref())
        {
            let steer = steer_to_lever_backend.then_some(target_label.as_str());
            tools.push(mcp::generate_image_tool_definition(steer));
        }
        tools
    }

    fn mcp_tool_list(&mut self, owner: HarnessKey, limit: Result<Option<ProjectCapabilityRule>, ()>) -> RequestOutcome {
        let tools = if let HarnessKey::Thread(thread) = owner {
            self.thread_tools(&thread, limit)
        } else {
            self.refresh_actions();
            self.actions.mcp_tool_definitions()
        };
        RequestOutcome {
            reply: Some(WireReply::McpTools { tools, complete: false }.into()),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    pub(super) fn finish_tool_lists(&mut self, replies: &mut Vec<PeerReply>) {
        if self.mcp.waiting_lists.is_empty() {
            return;
        }
        for (peer_id, auth) in std::mem::take(&mut self.mcp.waiting_lists) {
            if let Some(message) = self.handle_mcp_list_tools(peer_id, auth).reply {
                replies.push(PeerReply {
                    peer_id,
                    message,
                    subscribe: None,
                });
            }
        }
    }

    /// Handles `op: "mcp-call"` from `crowbar-lever mcp-bridge` over Lever's
    /// private tool Unix socket.
    pub(super) fn handle_mcp_call(&mut self, peer_id: u64, call: McpCall<'_>, log: &mut Log) -> RequestOutcome {
        if matches!(self.mcp.confirmations.get(&peer_id), Some(Confirmation::Removal(_)))
            || self.mcp.searches.contains_key(&peer_id)
            || self.mcp.integrations.active(peer_id)
            || self.mcp.removals.active(peer_id)
        {
            return RequestOutcome {
                reply: Some(mcp_result(false, "This request is already waiting.".into(), None)),
                ..Default::default()
            };
        }
        self.dispatch_bridge_call(peer_id, call, None, log)
    }

    pub(super) fn finish_confirmation(
        &mut self,
        peer: u64,
        request_id: &str,
        answer: &str,
        log: &mut Log,
    ) -> Option<Vec<Broadcast>> {
        let accepted = answer != "no";
        if self.mcp.actions.contains_key(&peer) {
            return self.answer_thread_action(peer, accepted);
        }
        let held = self.mcp.confirmations.remove(&peer)?;
        let mut result = match held {
            Confirmation::Search(pending) => self.answer_search(peer, request_id, *pending, answer == "once", log)?,
            Confirmation::Removal(pending) if answer == "once" => self.approve_removal(peer, *pending, log),
            Confirmation::Image(image) if accepted => self.approve_image(peer, request_id, *image, log),
            Confirmation::Project(action) if accepted => self.approve_project_action(peer, *action),
            Confirmation::Launch(launch) if accepted => self.approve_launch(peer, *launch),
            Confirmation::Action(mut held) if accepted => {
                if let Some(work) = &mut held.approval.work {
                    work.elsewhere = match answer {
                        ELSEWHERE => work.elsewhere.take(),
                        IN_SYSTEM_COPY => work.system_copy.take(),
                        _ => None,
                    };
                }
                self.dispatch_bridge_call(
                    peer,
                    McpCall {
                        auth: &held.auth,
                        session: &held.session,
                        meta_session: held.meta.as_deref(),
                        tool: &held.tool,
                        arguments: &held.arguments,
                    },
                    Some(held.approval),
                    log,
                )
            }
            _ => RequestOutcome {
                reply: Some(mcp_result(false, "The action was declined or stopped.".into(), None)),
                subscribe: None,
                broadcasts: vec![],
            },
        };
        if let Some(message) = result.reply.take() {
            self.reply_later(super::wire::PeerReply {
                peer_id: peer,
                message,
                subscribe: None,
            });
        }
        Some(result.broadcasts)
    }

    pub(super) fn checked_handoff_review(
        &mut self,
        peer: u64,
        thread: &str,
        checked: Result<(), RequestOutcome>,
        log: &mut Log,
    ) -> RequestOutcome {
        let Some(review) = self.mcp.handoff_reviews.remove(&peer) else {
            return task_reply(stale_caller());
        };
        if let Err(outcome) = checked {
            return self.receipt_reply(peer, outcome);
        }
        if !super::requests::public_scope(self.secret_files(), thread, &review.action.arguments) {
            return mcp_error("The action cannot be shown for confirmation.");
        }
        self.ask_action_review(peer, thread, None, review, log)
    }

    fn ask_action_review(
        &mut self,
        peer: u64,
        thread: &str,
        subagent: Option<&str>,
        review: ActionReview,
        log: &mut Log,
    ) -> RequestOutcome {
        if !super::requests::can_record_scope(&review.detail)
            || self.mcp.confirmations.contains_key(&peer)
            || self.pending_thread_calls().any(|other| other == peer)
        {
            return mcp_error("The action cannot be shown for confirmation.");
        }
        let request = crate::store::NewRequest {
            thread_id: thread,
            turn_number: review.action.approval.turn,
            act: None,
            subagent,
            kind: "other",
            title: &review.title,
            detail: Some(&review.detail),
            path: None,
            answers: &review.answers,
            questions: &[],
        };
        let proposed_goal = review
            .action
            .approval
            .work
            .as_ref()
            .and_then(|work| work.goal.as_ref())
            .map(|goal| goal.goal.as_str());
        let event = match self.record().request_for_goal(
            &request,
            super::turns::RequestTarget::Bridge(peer),
            proposed_goal,
            log,
        ) {
            Ok(event) => event,
            Err((_, message)) => return mcp_error(message),
        };
        self.mcp.confirmations.insert(peer, Confirmation::Action(review.action));
        RequestOutcome {
            broadcasts: vec![event],
            ..Default::default()
        }
    }

    fn dispatch_bridge_call(
        &mut self,
        peer_id: u64,
        call: McpCall<'_>,
        approval: Option<Approval>,
        log: &mut Log,
    ) -> RequestOutcome {
        self.process_bridge_call(peer_id, call, approval, None, log)
    }

    fn process_bridge_call(
        &mut self,
        peer_id: u64,
        call: McpCall<'_>,
        approval: Option<Approval>,
        resumed: Option<(&super::decode::MainCaller, &crate::agent_home::Roster)>,
        log: &mut Log,
    ) -> RequestOutcome {
        let confirmed = approval.as_ref().map(|approval| approval.turn);
        let McpCall {
            auth,
            session,
            meta_session,
            tool,
            arguments,
        } = call;
        let Some(HarnessKey::Thread(owner_tid)) = self.mcp.authenticate(auth) else {
            return mcp_error("MCP bridge authentication failed.");
        };
        if self
            .thread_harness(&owner_tid)
            .is_some_and(crate::harness::Harness::requires_session_token)
            && self.mcp.thread_for_session_token(session) != Some(owner_tid.as_str())
        {
            return mcp_error("The tool session has ended.");
        }
        if tool.is_empty() {
            return mcp_error("Missing tool name.");
        }
        if let Some(reason) = self.kept_from(tool, &owner_tid) {
            return mcp_error(&reason);
        }

        if self.activity_can_confirm_prompt(&owner_tid)
            && let Ok((_, turn, _)) = self.request_caller(&owner_tid, &call)
        {
            self.record().private_prompt_accepted(&owner_tid, turn, log);
        }
        if self.limited_tools(&owner_tid) == mcp::SYSTEM_COPY_TOOLS {
            if !mcp::SYSTEM_COPY_TOOLS.contains(&tool) {
                return mcp_error("Only run, changes and apply for the assigned system copy are available.");
            }
            let Some(caller) = self.claim_main_call(&owner_tid, &call, None) else {
                return mcp_error("Only the verified delegate can use this system copy.");
            };
            if !super::requests::task_scope(self.secret_files(), &owner_tid, arguments) {
                return mcp_error("Keep private input and shares out of system copy tools.");
            }
            return self.call_in_system_copy(&owner_tid, caller, peer_id, tool, arguments, log);
        }
        if mcp::DISCUSSION_TOOLS.contains(&tool) {
            return self.start_discussion(peer_id, &owner_tid, &call);
        }
        if self.restricted_bridge(&owner_tid)
            && !(self.limited_tools(&owner_tid).contains(&tool) && self.limited_giver(&owner_tid))
        {
            return mcp_error(match tool {
                mcp::TOOL_READ_THREAD | mcp::TOOL_LIST_THREADS | mcp::TOOL_WAIT_THREAD => {
                    crate::thread_read::UNAVAILABLE
                }
                mcp::TOOL_GENERATE_IMAGE => images::RESTRICTED,
                mcp::TOOL_REQUEST_THREAD => thread_request::RESTRICTED,
                mcp::TOOL_KEEP_NOTE => notes::RESTRICTED,
                _ => "This tool is unavailable to a read-only assignment.",
            });
        }

        if tool == mcp::TOOL_PROJECT_GOAL {
            return self.agent_goal(&owner_tid, &call, log);
        }
        if tool == mcp::TOOL_INTEGRATE_TASK {
            return self.agent_integrate_task(peer_id, owner_tid, &call);
        }
        if tool == mcp::TOOL_REMOVE_TASK_COPIES {
            return self.agent_remove_copies(peer_id, &owner_tid, &call);
        }
        if tool == mcp::TOOL_REQUEST_SECRET {
            return self.request_secret(peer_id, owner_tid, &call, log);
        }
        if tool == mcp::TOOL_LIST_THREADS && arguments.get("search").is_some() {
            return self.search_threads(peer_id, &owner_tid, &call, log);
        }
        if tool == mcp::TOOL_REQUEST_THREAD {
            return self.request_thread(peer_id, &owner_tid, &call, log);
        }
        if tool == mcp::TOOL_KEEP_NOTE {
            return self.suggest_note(peer_id, &owner_tid, &call, log);
        }
        if tool == mcp::TOOL_READ_PERSONAL_SKILL {
            return self.read_personal_skill(peer_id, owner_tid, &call);
        }
        if matches!(tool, mcp::TOOL_UPDATE_PROJECT | mcp::TOOL_RUN_PROJECT_SCRIPT) {
            return self.agent_change_project(peer_id, owner_tid, &call);
        }
        if tool == mcp::TOOL_LAUNCH_THREAD {
            return self.launch_from_bridge(peer_id, owner_tid, &call);
        }
        if mcp::THREAD_ACTIONS.contains(&tool) {
            return self.thread_action(peer_id, &owner_tid, &call);
        }
        let task = if mcp::is_task_tool(tool) {
            match self.task_call(&owner_tid, &call, approval, resumed) {
                Ok(task) => Some(task),
                Err(err) => return self.receipt_reply(peer_id, err),
            }
        } else {
            None
        };
        let (thread_id, caller_session_id, is_subagent) = if let Some((caller, _)) = &task {
            (owner_tid, Some(caller.session.clone()), false)
        } else if tool == mcp::TOOL_SET_WAIT {
            let Ok((session, _, subagent)) = self.request_caller(&owner_tid, &call) else {
                return mcp_error("Could not identify the calling thread for this tool call.");
            };
            (owner_tid, Some(session.to_owned()), subagent.is_some())
        } else if tool == mcp::TOOL_MAKE_PROJECT && meta_session == Some(mcp::OTHER_AGENT) {
            return mcp_error(NOT_A_HELPERS_PROJECT);
        } else if let Some(sid) = meta_session {
            let Some(harness) = self.thread_harness(&owner_tid) else {
                return mcp_error("No active harness session for this tool call.");
            };
            let sid = if tool == mcp::TOOL_READ_THREAD && arguments.get("thread_id").is_some() {
                let Some(session) = harness.ordinary_read_session(&owner_tid, sid, arguments) else {
                    return mcp_error("Could not identify the calling thread for this tool call.");
                };
                session
            } else {
                sid
            };
            let is_subagent = harness.is_subagent_session(sid);
            let tid = if is_subagent {
                self.recorded().thread_of_subagent_session(&owner_tid, sid)
            } else {
                harness
                    .thread_for_session(sid)
                    .filter(|&tid| tid == owner_tid)
                    .map(str::to_string)
            };
            match tid {
                Some(tid) => (tid, Some(sid.to_string()), is_subagent),
                None => return mcp_error("Could not identify the calling thread for this tool call."),
            }
        } else {
            match self.mcp.thread_for_session_token(session) {
                Some(tid) if tid == owner_tid => {
                    let sid = self
                        .thread_harness(tid)
                        .and_then(|h| h.session_for_thread(tid))
                        .map(str::to_string);
                    (tid.to_string(), sid, false)
                }
                _ => return mcp_error("Could not identify the calling thread for this tool call."),
            }
        };

        if self.recorded().being_deleted(&thread_id) {
            return mcp_error("The calling thread is being deleted.");
        }
        if is_subagent && tool == mcp::TOOL_MAKE_PROJECT {
            return mcp_error(NOT_A_HELPERS_PROJECT);
        }

        let caller_session = caller_session_id.as_deref();
        let Some(harness) = self.thread_harness(&thread_id) else {
            return mcp_error("No active harness session for this tool call.");
        };
        let confirmation = harness.bridge_requires_confirmation();
        if confirmation.is_some() {
            if self.mcp.thread_for_session_token(session) != Some(thread_id.as_str()) {
                return mcp_error("The tool session has ended.");
            }
            if meta_session.is_none() {
                return mcp_error("Could not identify the calling thread for this tool call.");
            }
        }
        if is_subagent
            && let Err(message) =
                self.recorded()
                    .tool_caller(&thread_id, true, caller_session, "This turn was stopped.")
        {
            return mcp_error(&message);
        }
        if tool == mcp::TOOL_SET_WAIT {
            if let Err(message) = super::later::parse_wait_note(arguments) {
                return mcp_error(&message);
            }
            if let Err(message) = self.check_wait_request(&thread_id, arguments) {
                return mcp_error(&message);
            }
        }
        if tool == mcp::TOOL_GENERATE_IMAGE {
            return self.agent_generate_image(peer_id, thread_id, caller_session, is_subagent, &call, log);
        }
        if !mcp::is_builtin_tool(tool) {
            self.refresh_actions();
        }
        if confirmation.is_some() || task.is_some() {
            let changes = matches!(
                tool,
                mcp::TOOL_SET_WAIT
                    | mcp::TOOL_END_WAIT
                    | mcp::TOOL_MAKE_PROJECT
                    | mcp::TOOL_CANCEL_TASK
                    | mcp::TOOL_TASK_WORKSPACE
            ) || self.actions.get(tool).is_some_and(|a| a.mutates && !a.needs_root);
            let proposal = match &task {
                Some((_, tasks::TaskTool::Give(proposal))) if confirmed.is_none() => Some(proposal),
                _ => None,
            };
            let card = proposal.and_then(|proposal| self.assignment_card(proposal));
            if ((confirmation == Some(true) && changes) || card.is_some()) && confirmed.is_none() {
                let (turn, subagent) =
                    match self
                        .recorded()
                        .tool_caller(&thread_id, is_subagent, caller_session, "This turn was stopped.")
                    {
                        Ok(caller) => caller,
                        Err(msg) => return mcp_error(&msg),
                    };
                if tool == mcp::TOOL_SET_WAIT
                    && arguments["on"] == "time"
                    && let Err(message) = self.recorded().check_time_wait(&thread_id, turn)
                {
                    return mcp_error(&message);
                }
                if !super::requests::public_scope(self.secret_files(), &thread_id, arguments) {
                    return mcp_error("The action cannot be shown for confirmation.");
                }
                let (card, workspace) = match &task {
                    Some((caller, tasks::TaskTool::Workspace(selection, _))) => {
                        let review = match self.review_workspace(&thread_id, caller, selection, log) {
                            Ok(review) => review,
                            Err(outcome) => return task_reply(outcome),
                        };
                        (Some(selection.card()), Some(review))
                    }
                    _ => (card, None),
                };
                let arrived = task.as_ref().map_or_else(Instant::now, |(caller, _)| caller.arrived);
                let Card {
                    title,
                    detail,
                    replaces,
                    elsewhere,
                    system_copy,
                } = card.unwrap_or_else(|| Card {
                    title: tool.to_owned(),
                    detail: arguments.to_string(),
                    replaces: Vec::new(),
                    elsewhere: None,
                    system_copy: None,
                });
                let allow = if proposal.is_some_and(|work| work.unreviewed) {
                    "Allow for this thread"
                } else {
                    "Allow once"
                };
                let mut answers = vec![("once".into(), allow.into()), ("no".into(), "Decline".into())];
                if let Some(elsewhere) = &elsewhere {
                    answers.insert(1, (ELSEWHERE.into(), elsewhere.label.into()));
                }
                if system_copy.is_some() {
                    answers.insert(
                        answers.len() - 1,
                        (IN_SYSTEM_COPY.into(), "Allow in a system copy".into()),
                    );
                }
                let work = proposal.map(|proposal| {
                    let offer = |members| self.offered_placement(proposal, members, &replaces);
                    AllowedWork {
                        choices: proposal.review(),
                        goal: proposal.request.goal.clone(),
                        inherited_goal: proposal.request.inherited_goal,
                        text: proposal.work.clone(),
                        definition_blobs: proposal.definition_blobs(),
                        shown: offer(proposal.members.clone()),
                        elsewhere: elsewhere.map(|elsewhere| offer(elsewhere.members)),
                        system_copy: system_copy.map(offer),
                    }
                });
                if detail.len() > 16 * 1024 {
                    return mcp_error(if work.is_some() {
                        "Shorten the briefs so the person can read them, or give the work one at a time."
                    } else {
                        "Shorten the request. The complete arguments must fit in 16 KiB of JSON for confirmation."
                    });
                }
                let review = ActionReview {
                    title,
                    detail,
                    answers,
                    action: Box::new(ConfirmedAction {
                        approval: Approval {
                            turn,
                            arrived,
                            work,
                            workspace,
                        },
                        auth: auth.into(),
                        session: session.into(),
                        meta: meta_session.map(str::to_string),
                        tool: tool.into(),
                        arguments: arguments.clone(),
                    }),
                };
                if let Some((caller, tasks::TaskTool::Give(proposal))) = task
                    && proposal.request.is_outgoing()
                {
                    let check = ProjectCheck::Handoff {
                        folders: self.folder_rules(proposal.parent.cwd),
                        caller,
                        request: Box::new(proposal.request),
                    };
                    let outcome = self.check_project_folders(peer_id, check);
                    if outcome.reply.is_none() {
                        self.mcp.handoff_reviews.insert(peer_id, review);
                    }
                    return self.receipt_reply(peer_id, outcome);
                }
                return self.ask_action_review(peer_id, &thread_id, subagent.as_deref(), review, log);
            }
        }

        if let Some((caller, op)) = task {
            return self.run_task_tool(peer_id, &thread_id, caller, op, log);
        }
        match tool {
            mcp::TOOL_MAKE_PROJECT => {
                let turn = match self.recorded().tool_caller(
                    &thread_id,
                    false,
                    None,
                    "This turn was stopped; cannot make the thread into a project.",
                ) {
                    Ok((turn, _)) if confirmed.is_none_or(|expected| expected == turn) => turn,
                    Ok(_) => return mcp_error("This permission belonged to an earlier turn."),
                    Err(msg) => return mcp_error(&msg),
                };
                let Some(args_obj) = arguments.as_object() else {
                    return mcp_error("make_project arguments must be a JSON object.");
                };
                let Some(name) = args_obj.get("name").and_then(Value::as_str) else {
                    return mcp_error("make_project requires a string 'name' argument.");
                };
                let place = match args_obj.get("place") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(s)) => Some(s.as_str()),
                    Some(_) => return mcp_error("make_project 'place' must be a string."),
                };
                let target = ProjectTarget::Named {
                    name: name.into(),
                    place: place.map(str::to_owned),
                };
                let caller = ProjectCaller {
                    auth: auth.into(),
                    turn,
                    token: session.into(),
                    session: caller_session_id,
                };
                self.start_make_project(peer_id, thread_id, target, Some(caller), log)
            }
            mcp::TOOL_WAIT_THREAD => {
                self.handle_mcp_wait_thread(peer_id, &thread_id, caller_session, is_subagent, &call)
            }
            mcp::TOOL_READ_THREAD | mcp::TOOL_LIST_THREADS | mcp::TOOL_FIND_NOTES => {
                let Some((turn, _)) =
                    caller_session.and_then(|sid| self.history_caller(&thread_id, auth, session, sid, is_subagent))
                else {
                    return mcp_error(crate::thread_read::UNAVAILABLE);
                };
                if tool == mcp::TOOL_FIND_NOTES {
                    return self.find_notes(&thread_id, turn, &call);
                }
                let result = if tool == mcp::TOOL_READ_THREAD {
                    let scope = if is_subagent || arguments.get("thread_id").and_then(Value::as_str).is_none() {
                        ReadScope::Ordinary
                    } else if self.can_read_search(&thread_id, turn, &call) {
                        ReadScope::Searched
                    } else if matches!(self.request_caller(&thread_id, &call), Ok((_, current, None)) if current == turn)
                    {
                        ReadScope::Chosen
                    } else {
                        ReadScope::Ordinary
                    };
                    self.record().read_thread_mcp(&thread_id, turn, arguments, scope)
                } else {
                    self.recorded()
                        .list_threads_mcp(&thread_id, arguments)
                        .map(|text| (text, Vec::new()))
                };
                match result {
                    Ok((text, broadcasts)) => RequestOutcome {
                        reply: Some(mcp_result(true, text, None)),
                        subscribe: None,
                        broadcasts,
                    },
                    Err(msg) => mcp_error(&msg),
                }
            }
            mcp::TOOL_LIST_PROJECTS => {
                self.agent_list_projects(peer_id, thread_id, caller_session_id, is_subagent, &call)
            }
            mcp::TOOL_LIST_HARNESSES => {
                self.list_harnesses(peer_id, thread_id, caller_session_id, is_subagent, &call, log)
            }
            mcp::TOOL_WORK_LIMITS => {
                let (turn, _) =
                    match self
                        .recorded()
                        .tool_caller(&thread_id, is_subagent, caller_session, "This turn was stopped.")
                    {
                        Ok(owner) => owner,
                        Err(message) => return mcp_error(&message),
                    };
                if !(arguments.is_null() || arguments.as_object().is_some_and(serde_json::Map::is_empty)) {
                    return mcp_error("work_limits takes no arguments.");
                }
                let Ok(limits) = self.work_limits(&thread_id, turn) else {
                    return mcp_error("Could not check this turn’s limits.");
                };
                RequestOutcome {
                    reply: Some(tasks::tool_json(&limits)),
                    ..Default::default()
                }
            }
            mcp::TOOL_DESKTOP_CONTEXT => {
                if let Err(msg) = self.record().desktop_caller(&thread_id, is_subagent, caller_session) {
                    return mcp_error(&msg);
                }
                match arguments {
                    Value::Null => {}
                    Value::Object(map) if map.is_empty() => {}
                    Value::Object(_) => return mcp_error("desktop_context takes no arguments."),
                    _ => return mcp_error("desktop_context arguments must be a JSON object."),
                }
                let Some(snapshot) = self.fetch_fulcrum_snapshot() else {
                    return mcp_error("Desktop context is not available right now.");
                };
                let closed = self.windows_closed_while_idle(&thread_id);
                RequestOutcome {
                    reply: Some(mcp_result(
                        true,
                        fulcrum::format_desktop_context_json(&snapshot, Some(&thread_id), closed),
                        None,
                    )),
                    subscribe: None,
                    broadcasts: Vec::new(),
                }
            }
            mcp::TOOL_READ_CLIPBOARD
            | mcp::TOOL_READ_SELECTION
            | mcp::TOOL_CAPTURE_WINDOW
            | mcp::TOOL_CAPTURE_DISPLAY
            | mcp::TOOL_CAPTURE
            | mcp::TOOL_READ_TREE => {
                let (turn, subagent_id) = match self.record().desktop_caller(&thread_id, is_subagent, caller_session) {
                    Ok(caller) => caller,
                    Err(msg) => return mcp_error(&msg),
                };
                let (target, fresh) = match tool {
                    mcp::TOOL_READ_CLIPBOARD | mcp::TOOL_READ_SELECTION => match arguments {
                        Value::Null => (None, false),
                        Value::Object(map) if map.is_empty() => (None, false),
                        Value::Object(map) => {
                            if map.keys().any(|k| k != "source") {
                                return mcp_error(&format!("{tool} only accepts the optional 'source' argument."));
                            }
                            let src = match map.get("source") {
                                None | Some(Value::Null) => None,
                                Some(Value::String(s)) if s == "person" => None,
                                Some(Value::String(s)) if s == "agent" => Some("agent".to_string()),
                                _ => return mcp_error(&format!("{tool} 'source' must be 'person' or 'agent'.")),
                            };
                            (src, false)
                        }
                        _ => return mcp_error(&format!("{tool} arguments must be a JSON object.")),
                    },
                    mcp::TOOL_CAPTURE_WINDOW | mcp::TOOL_CAPTURE => {
                        let Some(map) = arguments.as_object() else {
                            return mcp_error(&format!("{tool} arguments must be a JSON object."));
                        };
                        if map.keys().any(|k| !matches!(k.as_str(), "id" | "fresh")) {
                            return mcp_error(&format!("{tool} only accepts the 'id' and optional 'fresh' arguments."));
                        }
                        let Some(id) = map
                            .get("id")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        else {
                            return mcp_error(&format!("{tool} requires a non-empty string 'id' argument."));
                        };
                        let fresh = match map.get("fresh") {
                            None | Some(Value::Null) => false,
                            Some(Value::Bool(b)) => *b,
                            _ => return mcp_error(&format!("{tool} 'fresh' must be a boolean.")),
                        };
                        (Some(id.to_string()), fresh)
                    }
                    mcp::TOOL_READ_TREE => {
                        let Some(map) = arguments.as_object() else {
                            return mcp_error("read_tree arguments must be a JSON object.");
                        };
                        if map.keys().any(|k| k != "id") {
                            return mcp_error("read_tree only accepts the 'id' argument.");
                        }
                        let Some(id) = map
                            .get("id")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        else {
                            return mcp_error("read_tree requires a non-empty string 'id' argument.");
                        };
                        (Some(id.to_string()), false)
                    }
                    mcp::TOOL_CAPTURE_DISPLAY => {
                        let Some(map) = arguments.as_object() else {
                            return mcp_error("capture_display arguments must be a JSON object.");
                        };
                        if map.keys().any(|k| !matches!(k.as_str(), "name" | "fresh")) {
                            return mcp_error(
                                "capture_display only accepts the 'name' and optional 'fresh' arguments.",
                            );
                        }
                        let Some(name) = map
                            .get("name")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        else {
                            return mcp_error("capture_display requires a non-empty string 'name' argument.");
                        };
                        let fresh = match map.get("fresh") {
                            None | Some(Value::Null) => false,
                            Some(Value::Bool(b)) => *b,
                            _ => return mcp_error("capture_display 'fresh' must be a boolean."),
                        };
                        (Some(name.to_string()), fresh)
                    }
                    other => return mcp_error(&format!("Unknown share tool: {other}")),
                };
                let site = CaptureSite {
                    peer_id,
                    thread_id: &thread_id,
                    turn,
                    subagent_id: subagent_id.as_deref(),
                };
                self.handle_mcp_share_tool(site, tool, target, fresh)
            }
            mcp::TOOL_ACT_ON_TREE
            | mcp::TOOL_CLICK
            | mcp::TOOL_DOUBLE_CLICK
            | mcp::TOOL_DRAG
            | mcp::TOOL_SCROLL
            | mcp::TOOL_TYPE
            | mcp::TOOL_KEY
            | mcp::TOOL_ZOOM => {
                let (turn, subagent_id) = match self.record().desktop_caller(&thread_id, is_subagent, caller_session) {
                    Ok(caller) => caller,
                    Err(msg) => return mcp_error(&msg),
                };
                let op = match parse_input_tool_args(tool, arguments) {
                    Ok(op) => op,
                    Err(msg) => {
                        let broadcasts = if tool == mcp::TOOL_ZOOM {
                            Vec::new()
                        } else {
                            self.record_failed_input_parse_act(&thread_id, turn, subagent_id.as_deref(), tool, &msg)
                        };
                        let mut outcome = mcp_error(&msg);
                        outcome.broadcasts = broadcasts;
                        return outcome;
                    }
                };
                self.handle_mcp_input_tool(peer_id, &thread_id, turn, subagent_id, tool, op)
            }
            mcp::TOOL_START_RECORDING | mcp::TOOL_STOP_RECORDING => {
                let turn = match self.record().desktop_caller(&thread_id, is_subagent, caller_session) {
                    Ok((turn, _)) => turn,
                    Err(msg) => return mcp_error(&msg),
                };
                if tool == mcp::TOOL_STOP_RECORDING {
                    return self.stop_recording(peer_id, &thread_id, turn);
                }
                let caller = RecordingCaller {
                    peer: peer_id,
                    thread: &thread_id,
                    turn,
                };
                self.start_recording(caller, arguments, log)
            }
            mcp::TOOL_WAIT => {
                let (turn, subagent_id) =
                    match self
                        .recorded()
                        .tool_caller(&thread_id, is_subagent, caller_session, "This turn was stopped.")
                    {
                        Ok(caller) => caller,
                        Err(msg) => return mcp_error(&msg),
                    };
                self.handle_mcp_wait_tool(peer_id, &thread_id, turn, subagent_id, arguments)
            }
            mcp::TOOL_READ_TERMINAL => {
                let (turn, subagent_id) = match self.record().desktop_caller(&thread_id, is_subagent, caller_session) {
                    Ok(caller) => caller,
                    Err(msg) => return mcp_error(&msg),
                };
                let (id, scope) = match super::terminal::parse_read_terminal_args(arguments) {
                    Ok(parsed) => parsed,
                    Err(msg) => return mcp_error(&msg),
                };
                self.handle_mcp_read_terminal(peer_id, &thread_id, turn, subagent_id, id, scope)
            }
            mcp::TOOL_SET_WAIT | mcp::TOOL_LIST_WAITS | mcp::TOOL_END_WAIT => {
                let (turn, _) = match self.recorded().tool_caller(
                    &thread_id,
                    is_subagent,
                    caller_session,
                    "The person stopped this thread. No wait is set until their next message.",
                ) {
                    Ok((turn, _)) if confirmed.is_some_and(|expected| expected != turn) => {
                        return mcp_error("This permission belonged to an earlier turn.");
                    }
                    Ok(caller) => caller,
                    Err(msg) => return mcp_error(&msg),
                };
                match tool {
                    mcp::TOOL_SET_WAIT => self.handle_mcp_set_wait(&thread_id, turn, arguments, log),
                    mcp::TOOL_LIST_WAITS => self.handle_mcp_list_waits(&thread_id, turn, log),
                    _ => self.handle_mcp_end_wait(&thread_id, arguments, log),
                }
            }
            mcp::TOOL_RUN_AS_ROOT | mcp::TOOL_RUN_AS_ROOT_IN_ORDER => {
                let turn =
                    match self
                        .recorded()
                        .tool_caller(&thread_id, is_subagent, caller_session, "This turn was stopped.")
                    {
                        Ok((turn, _)) => turn,
                        Err(msg) => return mcp_error(&msg),
                    };
                let acts = if tool == mcp::TOOL_RUN_AS_ROOT {
                    super::root_asks::parse_command(arguments).map(|act| vec![act])
                } else {
                    super::root_asks::parse_list(arguments)
                };
                match acts {
                    Ok(acts) => self.begin_root_ask(peer_id, &thread_id, turn, acts, Instant::now(), log),
                    Err(msg) => mcp_error(&msg),
                }
            }
            other => {
                let Some(action) = self.actions.get(other).cloned() else {
                    return mcp_error(&format!("Unknown tool: {other}"));
                };
                let caller = if matches!(action.thing.as_str(), "windows" | "workspaces") {
                    self.record().desktop_caller(&thread_id, is_subagent, caller_session)
                } else {
                    self.recorded()
                        .tool_caller(&thread_id, is_subagent, caller_session, "This turn was stopped.")
                };
                let turn = match caller {
                    Ok((turn, _)) => turn,
                    Err(msg) => return mcp_error(&msg),
                };
                // Root-mutating actions gate on an interactive root ask over the Agent's surface (#566).
                if action.needs_root && action.mutates && !action.prepared {
                    let args = match arguments {
                        Value::Null => json!({}),
                        Value::Object(_) => arguments.clone(),
                        _ => return mcp_error(&format!("{} arguments must be a JSON object.", action.tool_name)),
                    };
                    let act = crowbar_ipc::root_helper::RootAct::Action {
                        thing: action.thing.clone(),
                        act: action.act.clone(),
                        args,
                    };
                    return self.begin_root_ask(peer_id, &thread_id, turn, vec![act], Instant::now(), log);
                }
                let Some(bin) = self.actions.binary().map(Path::to_path_buf) else {
                    return mcp_error("The crowbar command is not configured.");
                };
                if !matches!(arguments, Value::Null | Value::Object(_)) {
                    return mcp_error(&format!("{} arguments must be a JSON object.", action.tool_name));
                }
                let Ok(cgroup_dir) = self.helper_group(&thread_id) else {
                    return mcp_error("Could not confirm this thread’s control group.");
                };
                let wayland_display = self.thread_wayland_socket(&thread_id, log);
                self.sync_fulcrum_wayland_generation();
                self.pending_actions.spawn(super::ActionInvocationRequest {
                    target: super::action_worker::ActionTarget::Bridge(peer_id),
                    thread_id,
                    turn: Some(turn),
                    bin,
                    action,
                    arguments: arguments.clone(),
                    cgroup_dir,
                    wayland_display,
                });
                RequestOutcome {
                    reply: None,
                    subscribe: None,
                    broadcasts: Vec::new(),
                }
            }
        }
    }
}

fn parse_input_tool_args(tool: &str, arguments: &Value) -> Result<PendingInputOp, String> {
    let map = arguments
        .as_object()
        .ok_or_else(|| format!("{tool} arguments must be a JSON object."))?;
    let id = map
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("{tool} requires a non-empty string 'id' argument."))?
        .to_string();
    if id.len() > 64 {
        return Err(format!("{tool} 'id' exceeds 64 bytes."));
    }
    if !super::coords::is_valid_window_id(&id) {
        let guidance = if tool == mcp::TOOL_ZOOM {
            "Zoom targets an open app window; call desktop_context to find a window ID and capture(id=\"0x...\") first."
        } else {
            "Input tools only target open app windows, not displays or bare desktop space; call desktop_context to find a window ID first."
        };
        return Err(format!(
            "{id:?} is not a window ID (window IDs look like \"0x5\" from desktop_context). {guidance}"
        ));
    }

    let parse_i32 = |key: &str| -> Result<i32, String> {
        let v = map
            .get(key)
            .and_then(Value::as_i64)
            .ok_or_else(|| format!("{tool} requires an integer '{key}' argument."))?;
        i32::try_from(v).map_err(|_| format!("{tool} '{key}' is out of range."))
    };
    let parse_opt_i32 = |key: &str, default: i32| -> Result<i32, String> {
        match map.get(key) {
            None | Some(Value::Null) => Ok(default),
            Some(val) => {
                let v = val
                    .as_i64()
                    .ok_or_else(|| format!("{tool} '{key}' must be an integer."))?;
                i32::try_from(v).map_err(|_| format!("{tool} '{key}' is out of range."))
            }
        }
    };
    let parse_button = || -> Result<String, String> {
        match map.get("button") {
            None | Some(Value::Null) => Ok("left".to_string()),
            Some(Value::String(s)) if matches!(s.as_str(), "left" | "right" | "middle") => Ok(s.clone()),
            _ => Err(format!("{tool} 'button' must be 'left', 'right', or 'middle'.")),
        }
    };
    let parse_wait_ms = || -> Result<Option<u64>, String> {
        match map.get("wait_ms") {
            None | Some(Value::Null) => Ok(None),
            Some(val) => {
                let v = val
                    .as_u64()
                    .filter(|&ms| ms <= 5000)
                    .ok_or_else(|| format!("{tool} 'wait_ms' must be an integer between 0 and 5000."))?;
                Ok(Some(v))
            }
        }
    };
    let parse_capture = || -> Result<bool, String> {
        match map.get("capture") {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Bool(b)) => Ok(*b),
            _ => Err(format!("{tool} 'capture' must be a boolean.")),
        }
    };
    let check_allowed = |allowed: &[&str]| -> Result<(), String> {
        if let Some(extra) = map.keys().find(|k| !allowed.contains(&k.as_str())) {
            return Err(format!("{tool} does not accept the '{extra}' argument."));
        }
        Ok(())
    };

    match tool {
        mcp::TOOL_ACT_ON_TREE => {
            check_allowed(&["id", "revision", "command", "node", "action", "wait_ms", "capture"])?;
            let revision = map
                .get("revision")
                .and_then(Value::as_str)
                .filter(|r| r.len() == 32 && r.bytes().all(|ch| ch.is_ascii_hexdigit()))
                .ok_or("Use a revision from read_tree for this window.")?;
            let (command, node, action) = match (map.get("command"), map.get("node"), map.get("action")) {
                (Some(Value::String(command)), None, None)
                    if !command.is_empty()
                        && command.len()
                            <= fulcrum_wire::protocol::crowbar_app_tree_v1::crowbar_app_tree_v1::limit::COMMAND_BYTES
                                as usize
                        && !command.chars().any(char::is_control) =>
                {
                    (command.clone(), 0, 0)
                }
                (None, Some(node), Some(Value::String(name))) => {
                    let node = node
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .filter(|n| *n != 0)
                        .ok_or("Use a positive control ID from read_tree.")?;
                    let action = crate::tree::vocab::action_bit(name)
                        .ok_or("Use an action offered for this control by read_tree.")?;
                    (String::new(), node, action)
                }
                _ => return Err("Give either one command name or a node and action from read_tree.".into()),
            };
            Ok(PendingInputOp::Tree {
                id,
                revision: revision.to_owned(),
                command,
                node,
                action,
                wait_ms: parse_wait_ms()?,
                capture: parse_capture()?,
            })
        }
        mcp::TOOL_CLICK | mcp::TOOL_DOUBLE_CLICK => {
            check_allowed(&["id", "x", "y", "button", "wait_ms", "capture"])?;
            Ok(PendingInputOp::Click {
                id,
                x: parse_i32("x")?,
                y: parse_i32("y")?,
                button: parse_button()?,
                count: if tool == mcp::TOOL_DOUBLE_CLICK { 2 } else { 1 },
                wait_ms: parse_wait_ms()?,
                capture: parse_capture()?,
            })
        }
        mcp::TOOL_DRAG => {
            check_allowed(&["id", "from_x", "from_y", "to_x", "to_y", "button", "wait_ms", "capture"])?;
            Ok(PendingInputOp::Drag {
                id,
                from_x: parse_i32("from_x")?,
                from_y: parse_i32("from_y")?,
                to_x: parse_i32("to_x")?,
                to_y: parse_i32("to_y")?,
                button: parse_button()?,
                wait_ms: parse_wait_ms()?,
                capture: parse_capture()?,
            })
        }
        mcp::TOOL_SCROLL => {
            check_allowed(&["id", "x", "y", "dx", "dy", "wait_ms", "capture"])?;
            let dx = parse_opt_i32("dx", 0)?;
            let dy = parse_opt_i32("dy", 0)?;
            if dx == 0 && dy == 0 {
                return Err("scroll requires a non-zero 'dx' or 'dy' argument.".to_string());
            }
            if !(-100..=100).contains(&dx) || !(-100..=100).contains(&dy) {
                return Err("scroll 'dx' and 'dy' must be between -100 and 100.".to_string());
            }
            Ok(PendingInputOp::Scroll {
                id,
                x: parse_i32("x")?,
                y: parse_i32("y")?,
                dx,
                dy,
                wait_ms: parse_wait_ms()?,
                capture: parse_capture()?,
            })
        }
        mcp::TOOL_TYPE => {
            check_allowed(&["id", "text", "wait_ms", "capture"])?;
            let text = map
                .get("text")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "type requires a non-empty string 'text' argument.".to_string())?
                .to_string();
            if text.len() > 2048 {
                return Err("type 'text' exceeds 2048 bytes per call; split longer text into chunks.".to_string());
            }
            if serde_json::to_string(&text).map_or(usize::MAX, |s| s.len()) > 3584 {
                return Err(
                    "type 'text' is too large after JSON escaping for Fulcrum's 4096-byte frame limit; split into smaller chunks."
                        .to_string(),
                );
            }
            Ok(PendingInputOp::Type {
                id,
                text,
                wait_ms: parse_wait_ms()?,
                capture: parse_capture()?,
            })
        }
        mcp::TOOL_KEY => {
            check_allowed(&["id", "key", "wait_ms", "capture"])?;
            let key = map
                .get("key")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "key requires a non-empty string 'key' argument.".to_string())?
                .to_string();
            if key.len() > 128 {
                return Err("key 'key' exceeds 128 bytes.".to_string());
            }
            Ok(PendingInputOp::Key {
                id,
                key,
                wait_ms: parse_wait_ms()?,
                capture: parse_capture()?,
            })
        }
        mcp::TOOL_ZOOM => {
            check_allowed(&["id", "x", "y", "width", "height"])?;
            let x = parse_i32("x")?;
            let y = parse_i32("y")?;
            let width = parse_i32("width")?;
            let height = parse_i32("height")?;
            if x < 0 || y < 0 || width <= 0 || height <= 0 {
                return Err("zoom requires non-negative 'x'/'y' and positive 'width'/'height'.".to_string());
            }
            Ok(PendingInputOp::Zoom {
                id,
                x,
                y,
                width,
                height,
            })
        }
        other => Err(format!("Unknown input tool: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_tree_act_takes_a_revision_and_one_exact_command_or_one_numbered_control_act() {
        use crate::tree::vocab;
        let parse = |args: Value| parse_input_tool_args(mcp::TOOL_ACT_ON_TREE, &args);
        let revision = "0123456789abcdef0123456789abcdef";
        let mut args =
            json!({"id":"0x5", "revision": revision, "command":"notes::Save", "wait_ms": 5000, "capture": true});
        assert!(
            matches!(parse(args.clone()), Ok(PendingInputOp::Tree {command, node:0, action:0, wait_ms:Some(5000), capture:true, ..}) if command == "notes::Save")
        );
        args["revision"] = json!("old");
        assert!(parse(args).is_err());
        for action in vocab::action_names(vocab::INVOKABLE) {
            let op = parse(json!({"id":"0x5", "revision":revision, "node":u32::MAX, "action":action})).unwrap();
            let PendingInputOp::Tree {
                node: u32::MAX,
                action: bit,
                command,
                ..
            } = op
            else {
                panic!()
            };
            assert!(command.is_empty() && bit.is_power_of_two());
            assert_eq!(vocab::action_names(bit), [action]);
        }
        for mut choice in [
            json!({}),
            json!({"command":""}),
            json!({"command":"two\ncommands"}),
            json!({"command":"x".repeat(3073)}),
            json!({"command":"notes::Save", "node":1}),
            json!({"command":"a", "action":"click"}),
            json!({"command":"a", "node":2, "action":"click"}),
            json!({"node":1}),
            json!({"action":"click"}),
            json!({"node":0, "action":"click"}),
            json!({"node":4294967296_u64, "action":"click"}),
            json!({"node":1, "action":"set_value"}),
            json!({"node":1, "action":"Click"}),
            json!({"node":1, "action":"click", "x":0}),
            json!({"command":"a", "wait_ms":5001}),
        ] {
            choice["id"] = json!("0x5");
            choice["revision"] = json!(revision);
            assert!(parse(choice.clone()).is_err(), "{choice}");
        }
    }

    #[test]
    fn parse_input_tool_args_rejects_display_names_and_bare_hex_prefix_across_all_input_tools() {
        let cases = [
            (mcp::TOOL_ACT_ON_TREE, json!({ "id": "HDMI-A-2", "command":"Save" })),
            (mcp::TOOL_CLICK, json!({ "id": "HDMI-A-2", "x": 10, "y": 20 })),
            (mcp::TOOL_TYPE, json!({ "id": "HDMI-A-2", "text": "hi" })),
            (mcp::TOOL_KEY, json!({ "id": "DP-1", "key": "Return" })),
            (mcp::TOOL_TYPE, json!({ "id": "0x", "text": "hi" })),
            (mcp::TOOL_KEY, json!({ "id": "0xZZ", "key": "Return" })),
            (
                mcp::TOOL_ZOOM,
                json!({ "id": "HDMI-A-2", "x": 0, "y": 0, "width": 50, "height": 50 }),
            ),
        ];
        for (tool, args) in cases {
            let err = parse_input_tool_args(tool, &args).unwrap_err();
            assert!(
                err.contains("not a window ID"),
                "{tool} with {args} should reject non-window ID cleanly, got: {err}"
            );
        }
        assert!(parse_input_tool_args(mcp::TOOL_TYPE, &json!({ "id": "0x2a", "text": "ok" })).is_ok());
        assert!(parse_input_tool_args(mcp::TOOL_KEY, &json!({ "id": "0x2a", "key": "Return" })).is_ok());
    }
}
