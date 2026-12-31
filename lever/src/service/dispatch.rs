//! What a peer asks of the service and what follows a peer's going: each
//! request is routed to the part of the service that answers it, above every
//! one of those parts.

mod activity;
mod fleet;
mod search;
use super::decode::{self, McpCall, SendRequest, ThreadEnd};
use super::delegation::TargetsQuery;
use super::shares::ShareAnswer;
use super::titles::refused_for_thread;
use super::wire::{self, error_outcome, guidance_refused, refusal_about};
use super::{RequestSender, SendCaller, SendClient, Service};
use crate::channel::PeerProcess;
use crate::log::Log;
use crate::project::FolderJob;
use crowbar_protocol::lever::{
    ClientRequest, DefinitionKind, DelegateOutcome, ErrorCode, Event as WireEvent, GuidanceTarget, Reply as WireReply,
    TextName,
};
use serde_json::Value;
use std::collections::HashMap;

/// Owns the service's peer bookkeeping: connected surface peers, deferred
/// replies and broadcasts waiting to leave for other peers, the process
/// that sent the request currently in hand, and the `seq` of the last event
/// sent.
#[derive(Default)]
pub(super) struct PeerState {
    surface_peers: HashMap<u64, Option<String>>,
    searches: search::Searches,
    inspections: Vec<activity::Inspection>,
    fleet: crate::fleet::Fleet,
    linked: fleet::Projects,
    paired_threads: HashMap<u64, crowbar_protocol::lever::PairedThreadsRequest>,
    task_contacts: HashMap<u64, fleet::TaskContact>,
    handoffs: fleet::Handoffs,
    awaiting_auto: Vec<AutoReceipt>,
    pending_replies: Vec<wire::PeerReply>,
    pending_broadcasts: Vec<wire::Broadcast>,
    request_sender: Option<RequestSender>,
    request_process: Option<PeerProcess>,
    /// The `seq` of the last event Lever sent.
    event_seq: std::cell::Cell<u64>,
}

struct AutoReceipt {
    reply: wire::PeerReply,
    bridge: bool,
    prompts: Vec<(String, u64)>,
}

fn refuse_member(message: &mut wire::ReplyFrame, thread: &str, reason: String) -> Option<String> {
    if let wire::ReplyFrame::Reply(reply) = message
        && let WireReply::Delegated(receipt) = reply.as_mut()
        && receipt.tasks.len() > 1
        && let Some(member) = receipt
            .tasks
            .iter_mut()
            .find(|member| matches!(&member.outcome,DelegateOutcome::Started{child,..} if child==thread))
    {
        member.outcome = DelegateOutcome::Refused { refusal: reason };
        return None;
    }
    Some(reason)
}

impl PeerState {
    pub(super) fn await_auto(
        &mut self,
        peer_id: u64,
        bridge: bool,
        prompts: Vec<(String, u64)>,
        mut outcome: wire::RequestOutcome,
    ) -> wire::RequestOutcome {
        if !prompts.is_empty()
            && let Some(message) = outcome.reply.take()
        {
            self.awaiting_auto.push(AutoReceipt {
                reply: wire::PeerReply {
                    peer_id,
                    message,
                    subscribe: outcome.subscribe.take(),
                },
                bridge,
                prompts,
            });
        }
        outcome
    }

    pub(super) fn settle_auto_receipts(&mut self, turns: &super::turns::TurnTracker, store: &crate::store::Store) {
        for mut held in std::mem::take(&mut self.awaiting_auto) {
            let mut refusal = None;
            held.prompts
                .retain(|(thread, turn)| match turns.working_prompt(thread, *turn) {
                    Some(active) => !matches!(active.dispatch, super::turns::TurnDispatch::PromptInFlight { .. }),
                    None => {
                        if let Err(reason) = store.auto_dispatch(thread, *turn) {
                            refusal = refuse_member(&mut held.reply.message, thread, reason);
                        }
                        false
                    }
                });
            if let Some(reason) = refusal {
                held.reply.message = if held.bridge {
                    wire::mcp_result(false, reason, None)
                } else {
                    wire::error_reply(ErrorCode::Refused, &reason)
                };
            } else if !held.prompts.is_empty() {
                self.awaiting_auto.push(held);
                continue;
            } else if held.bridge && matches!(held.reply.message.as_reply(), Some(WireReply::Delegated(_))) {
                let outcome = super::mcp_tools::task_reply(wire::RequestOutcome {
                    reply: Some(held.reply.message),
                    ..Default::default()
                });
                let Some(message) = outcome.reply else { continue };
                held.reply.message = message;
            }
            self.keep_reply(held.reply);
        }
    }
}

impl PeerState {
    pub(super) fn peer_fds(&self) -> impl Iterator<Item = std::os::fd::RawFd> {
        self.searches
            .fds()
            .chain(self.fleet.fds())
            .chain(self.inspections.iter().map(activity::Inspection::fd))
    }

    pub(super) fn event_seq(&self) -> u64 {
        self.event_seq.get()
    }

    pub(super) fn next_event_seq(&self) -> u64 {
        let seq = self.event_seq.get() + 1;
        self.event_seq.set(seq);
        seq
    }

    pub(super) fn has_surface(&self) -> bool {
        !self.surface_peers.is_empty()
    }

    fn note_surface_peer(&mut self, peer_id: u64) -> bool {
        if let std::collections::hash_map::Entry::Vacant(slot) = self.surface_peers.entry(peer_id) {
            slot.insert(None);
            return true;
        }
        false
    }

    pub(super) fn drawer_shows(&self, thread: &str) -> bool {
        self.surface_peers.values().any(|view| view.as_deref() == Some(thread))
    }

    fn forget_surface_peer(&mut self, peer_id: u64) -> bool {
        self.surface_peers.remove(&peer_id).is_some()
    }

    pub(super) fn keep_reply(&mut self, reply: wire::PeerReply) {
        self.pending_replies.push(reply);
    }

    pub(super) fn keep_replies(&mut self, replies: impl IntoIterator<Item = wire::PeerReply>) {
        self.pending_replies.extend(replies);
    }

    pub(super) fn take_replies(&mut self) -> Vec<wire::PeerReply> {
        std::mem::take(&mut self.pending_replies)
    }

    pub(super) fn keep_broadcasts(&mut self, broadcasts: impl IntoIterator<Item = wire::Broadcast>) {
        self.pending_broadcasts.extend(broadcasts);
    }

    pub(super) fn take_broadcasts(&mut self) -> Vec<wire::Broadcast> {
        std::mem::take(&mut self.pending_broadcasts)
    }

    pub(super) fn request_sender(&self) -> Option<&RequestSender> {
        self.request_sender.as_ref()
    }

    pub(super) fn request_process(&self) -> Option<PeerProcess> {
        self.request_process
    }
}

impl Service {
    /// Handles a request from the process `pid`, when Lever knows which
    /// process sent it (`SO_PEERCRED`).
    pub(super) fn answer_request_from(
        &mut self,
        peer_id: u64,
        is_person: bool,
        is_tool: bool,
        peer: Option<PeerProcess>,
        value: &Value,
        log: &mut Log,
    ) -> wire::RequestOutcome {
        let sender = self.classify_sender(peer);
        self.peers.request_process = peer;
        self.answer_request_as(peer_id, is_person, is_tool, sender, value, log)
    }

    pub(super) fn answer_request_as(
        &mut self,
        peer_id: u64,
        is_person: bool,
        is_tool: bool,
        sender: RequestSender,
        value: &Value,
        log: &mut Log,
    ) -> wire::RequestOutcome {
        self.peers.request_sender = Some(sender);
        let mut outcome = self.handle_op(peer_id, is_person, is_tool, value, log);
        if !is_person
            && !is_tool
            && matches!(value["op"].as_str(), Some("send" | "ask-side"))
            && outcome.reply.as_ref().is_some_and(wire::ReplyFrame::is_error)
            && let Some(key) = value.get("draft_key").and_then(|key| decode::draft_key(key).ok())
        {
            outcome.reply = outcome.reply.map(|reply| reply.for_draft(Some(key)));
        }
        self.peers.request_sender = None;
        self.peers.request_process = None;
        outcome.broadcasts.extend(self.check_private_recipients(None, log));
        outcome.broadcasts.extend(self.keep_sides_within_parents(log));
        outcome.broadcasts.extend(self.take_deferred_broadcasts());
        if outcome.broadcasts.iter().any(|broadcast| {
            matches!(&broadcast.message, wire::EventFrame::Event(event) if matches!(event.as_ref(), WireEvent::Instances(_)))
        }) {
            outcome.broadcasts.extend(self.capability_broadcast_if_changed());
        }
        outcome.broadcasts.extend(self.drain_queues(&[], log));
        outcome.broadcasts.extend(self.send_held_prompts(log));
        outcome.broadcasts.extend(self.private_receipts(log));
        self.tell_threads_above(&mut outcome.broadcasts, log);
        self.refresh_idle_timers();
        outcome.broadcasts.extend(self.activity_changed(log));
        outcome
    }

    fn handle_op(
        &mut self,
        peer_id: u64,
        is_person: bool,
        is_tool: bool,
        value: &Value,
        log: &mut Log,
    ) -> wire::RequestOutcome {
        let Some(op) = value.as_object().and_then(|o| o.get("op")).and_then(Value::as_str) else {
            return error_outcome(
                ErrorCode::InvalidRequest,
                "Expected a JSON object with a string op field.",
            );
        };

        if is_tool {
            if !matches!(op, "mcp-list-tools" | "mcp-call") {
                return error_outcome(
                    ErrorCode::Unsupported,
                    "This request is not supported on the tool socket.",
                );
            }
        } else {
            if !is_person {
                let is_new_surface = self.peers.note_surface_peer(peer_id);
                self.maybe_reconnect_fulcrum(is_new_surface);
            }
            if !taken_from_a_client(op, is_person) {
                return error_outcome(ErrorCode::Unsupported, "This request is not supported.");
            }
        }

        if matches!(
            op,
            "mcp-servers" | "change-mcp-servers" | "check-mcp-server" | "preview-mcp-servers" | "import-mcp-servers"
        ) && !matches!(self.peers.request_sender(), Some(RequestSender::Person))
        {
            return error_outcome(ErrorCode::Unauthorized, "Only the person can manage MCP servers.");
        }
        if op == "instance-access" && self.request_from_thread() {
            return error_outcome(
                ErrorCode::Unauthorized,
                "Only the person can check or change harness access.",
            );
        }
        let capability_settings = capability_operation(op);
        if capability_settings && self.request_from_thread() {
            return error_outcome(
                ErrorCode::Unauthorized,
                "Only the person can read or change capability settings.",
            );
        }
        let request = decode::request(op, value);
        let writes_settings = match &request {
            Ok(request) => decode::writes_settings(request),
            Err(_) => decode::unread_frame_writes_settings(op),
        };
        if !is_tool
            && writes_settings
            && let Some(outcome) = self.refuse_if_settings_error(is_person)
        {
            return outcome;
        }
        if capability_settings
            && writes_settings
            && (!self.settings_file_unchanged()
                || request
                    .as_ref()
                    .is_ok_and(|request| !self.capabilities().matches_edit(request)))
        {
            return error_outcome(
                ErrorCode::Refused,
                "Lever settings changed. Check the current settings before trying again.",
            );
        }
        let outcome = match request {
            Ok(request) => self.handle(peer_id, is_person, request, value, log),
            Err(outcome) => outcome,
        };
        match op {
            "project-goals" | "change-goal" => {
                let mut outcome = outcome;
                let field = if op == "change-goal" { "key" } else { "request" };
                if let Some(key) = value[field].as_str().filter(|s| crate::project::copies::valid_id(s)) {
                    outcome.reply = outcome.reply.map(|reply| reply.for_request(key.to_owned()));
                }
                outcome
            }
            "archive" | "delete" => {
                let mut outcome = outcome;
                if let Some(thread) = value.get("thread").and_then(Value::as_str) {
                    outcome.reply = outcome.reply.map(|reply| refusal_about(reply, thread));
                }
                outcome
            }
            "rename" | "regenerate-title" | "mark-unread" | "seen" | "transcript" | "finish-thread" => {
                refused_for_thread(outcome, value)
            }
            _ => outcome,
        }
    }

    fn refuse_thread_history(&self, request: &ClientRequest) -> Option<wire::RequestOutcome> {
        match request {
            ClientRequest::Answer { .. } | ClientRequest::AnswerSecret { .. } | ClientRequest::AnswerShare { .. } => {
                Some(error_outcome(
                    ErrorCode::Unauthorized,
                    "Only the person can answer a request.",
                ))
            }
            ClientRequest::Send {
                thread: Some(target), ..
            } if matches!(self.peers.request_sender(), Some(RequestSender::Thread(owner)) if owner == target)
                && self.recorded().agent_history_access(target, target).is_some() =>
            {
                None
            }
            ClientRequest::List { .. }
            | ClientRequest::Watch
            | ClientRequest::Waits { .. }
            | ClientRequest::EndWait { .. }
            | ClientRequest::Resume { .. }
            | ClientRequest::SearchHistory(_)
            | ClientRequest::OpenHistory { .. }
            | ClientRequest::ReadTurns { .. }
            | ClientRequest::ReadChanges { .. }
            | ClientRequest::ReadText { .. }
            | ClientRequest::ReadAttachment { .. }
            | ClientRequest::OpenGeneratedImage(_)
            | ClientRequest::ReadViewedImage(_)
            | ClientRequest::OpenViewedImage(_)
            | ClientRequest::OpenVideo(_)
            | ClientRequest::Tasks { .. }
            | ClientRequest::Transcript { .. }
            | ClientRequest::DelegateTargets { .. }
            | ClientRequest::Commands { thread: Some(_), .. }
            | ClientRequest::Send { .. }
            | ClientRequest::Unqueue { .. }
            | ClientRequest::Archive { .. }
            | ClientRequest::Delete { .. }
            | ClientRequest::Rename { .. }
            | ClientRequest::RegenerateTitle { .. }
            | ClientRequest::MarkUnread { .. }
            | ClientRequest::Seen { .. }
            | ClientRequest::DrawerThread { .. }
            | ClientRequest::SetModel { .. }
            | ClientRequest::SetEffort { .. }
            | ClientRequest::SetSwitch { .. }
            | ClientRequest::Stop { .. }
            | ClientRequest::StopCommand { .. }
            | ClientRequest::WithdrawTask { .. }
            | ClientRequest::PauseGroup { .. }
            | ClientRequest::ResumeGroup { .. }
            | ClientRequest::StopGroup { .. }
            | ClientRequest::StopAll => Some(error_outcome(ErrorCode::Refused, crate::thread_read::UNAVAILABLE)),
            _ => None,
        }
    }

    fn handle(
        &mut self,
        peer_id: u64,
        is_person: bool,
        request: ClientRequest,
        value: &Value,
        log: &mut Log,
    ) -> wire::RequestOutcome {
        let from_thread = self.request_from_thread();
        if matches!(
            request,
            ClientRequest::StopSubagent { .. } | ClientRequest::SteerSubagent { .. }
        ) && !matches!(self.peers.request_sender(), Some(RequestSender::Person))
        {
            return error_outcome(
                ErrorCode::Unauthorized,
                "Only the person can stop or message a subagent.",
            );
        }
        if matches!(
            request,
            ClientRequest::AskSide(_) | ClientRequest::SideParent { .. } | ClientRequest::PromoteSide { .. }
        ) && !matches!(self.peers.request_sender(), Some(RequestSender::Person))
        {
            return error_outcome(
                ErrorCode::Unauthorized,
                "Only the person can ask in Side or make it independent.",
            );
        }
        if (is_person || from_thread)
            && matches!(
                request,
                ClientRequest::Send {
                    conversation: None,
                    draft_key: Some(_),
                    ..
                } | ClientRequest::ResolveDraft { .. }
            )
        {
            return error_outcome(ErrorCode::Unauthorized, "Only the drawer can reconcile a draft.");
        }
        if matches!(
            request,
            ClientRequest::CapabilityStatus | ClientRequest::GenerateImage(_) | ClientRequest::CancelCapability(_)
        ) && !matches!(self.peers.request_sender(), Some(RequestSender::Person))
        {
            return error_outcome(
                ErrorCode::Unauthorized,
                "Only the person can invoke capability operations on this socket.",
            );
        }
        if matches!(request, ClientRequest::ForkThread(_))
            && !matches!(self.peers.request_sender(), Some(RequestSender::Person))
        {
            return error_outcome(ErrorCode::Unauthorized, "Only the person can fork a thread.");
        }
        if matches!(
            request,
            ClientRequest::ListProjects(_)
                | ClientRequest::InspectActivity { .. }
                | ClientRequest::Decisions { .. }
                | ClientRequest::OpenDecision { .. }
                | ClientRequest::OpenRequest { .. }
                | ClientRequest::Send {
                    conversation: Some(_),
                    ..
                }
                | ClientRequest::UpdateProject(_)
                | ClientRequest::ProjectGoals(_)
                | ClientRequest::OpenGoalSource(_)
                | ClientRequest::ChangeGoal(_)
                | ClientRequest::ProjectNotes(_)
                | ClientRequest::KeepNote(_)
                | ClientRequest::ForgetNote(_)
                | ClientRequest::RemoveProject { .. }
                | ClientRequest::FinishThread { .. }
                | ClientRequest::AnswerClosing { .. }
                | ClientRequest::PreviewProjectArchive { .. }
                | ClientRequest::ArchiveProject { .. }
                | ClientRequest::RestoreProject { .. }
                | ClientRequest::RunProjectScript(_)
                | ClientRequest::CancelProjectScript(_)
                | ClientRequest::ChooseForkCopy(_)
                | ClientRequest::CreateProjectCopy(_)
                | ClientRequest::ProjectCopies(_)
                | ClientRequest::IntegrateCopies(_)
                | ClientRequest::CopyStorage
                | ClientRequest::SetCopyRetention(_)
                | ClientRequest::ReviewCopies(_)
                | ClientRequest::Versions(_)
                | ClientRequest::RemoveCopies(_)
                | ClientRequest::CheckWorkFolder(_)
                | ClientRequest::PreviewRecoveryPoint(_)
                | ClientRequest::RestoreRecoveryPoint(_)
                | ClientRequest::CancelProjectCopy(_)
        ) && !matches!(self.peers.request_sender(), Some(RequestSender::Person))
        {
            return error_outcome(
                ErrorCode::Unauthorized,
                "Only the person can use project controls on this socket.",
            );
        }
        if matches!(request, ClientRequest::SetProjectStart(_))
            && !matches!(self.peers.request_sender(), Some(RequestSender::Person))
        {
            return error_outcome(
                ErrorCode::Unauthorized,
                "Only the person can choose project preferences.",
            );
        }
        if from_thread
            && match &request {
                ClientRequest::SetSwitch { .. } => true,
                ClientRequest::Send { switches, .. } => switches.as_ref().is_some_and(|asked| !asked.is_empty()),
                _ => false,
            }
        {
            return error_outcome(ErrorCode::Unauthorized, super::catalog::PERSON_SWITCHES);
        }
        if matches!(&request, ClientRequest::Send { secrets, .. } if !secrets.is_empty())
            && !matches!(self.peers.request_sender(), Some(RequestSender::Person))
        {
            return error_outcome(ErrorCode::Unauthorized, "Only the person can attach a secret.");
        }
        if from_thread && matches!(request, ClientRequest::Send { delegate: Some(_), .. }) {
            return error_outcome(
                ErrorCode::Unauthorized,
                "Only the person can name a delegate target on a message.",
            );
        }
        if from_thread
            && matches!(
                request,
                ClientRequest::Projects { .. }
                    | ClientRequest::Send {
                        expected_start: Some(_),
                        ..
                    }
                    | ClientRequest::Send { project: Some(_), .. }
                    | ClientRequest::MakeProject { .. }
                    | ClientRequest::OpenProject { .. }
                    | ClientRequest::AddProjectFolder { .. }
                    | ClientRequest::ChooseProject { .. }
                    | ClientRequest::RecoverProjectFolder(_)
                    | ClientRequest::MoveToProject(_)
            )
        {
            return error_outcome(ErrorCode::Unauthorized, "Only the person can manage projects.");
        }
        if from_thread && let Some(refusal) = self.refuse_thread_history(&request) {
            return refusal;
        }
        if let ClientRequest::Resume {
            thread,
            conversation: Some(project),
        } = &request
        {
            return self.resume_conversation(project, thread);
        }
        if let ClientRequest::Resume { thread, .. } = &request
            && let Err(error) = self.recorded().check_kept_copy(thread)
        {
            if error.code() == ErrorCode::StorageError {
                return error_outcome(error.code(), error.message());
            }
            return self.resume_from_store(thread);
        }
        if let ClientRequest::Send {
            thread: Some(thread), ..
        }
        | ClientRequest::Recheck { thread, .. } = &request
            && let Err(error) = self.recorded().check_kept_copy(thread)
        {
            return error_outcome(error.code(), error.message());
        }
        if matches!(request, ClientRequest::Waits { .. } | ClientRequest::EndWait { .. }) {
            self.load_later_waits(log);
        }
        if from_thread
            && matches!(
                request,
                ClientRequest::SetMode { .. }
                    | ClientRequest::RememberMode { .. }
                    | ClientRequest::SetDefaultMode { .. }
                    | ClientRequest::SetNewThread { .. }
            )
        {
            return error_outcome(ErrorCode::InvalidMode, "Only the person can choose access.");
        }
        if from_thread
            && match &request {
                ClientRequest::SetDelegation { .. } | ClientRequest::SetProjectDelegation { .. } => true,
                ClientRequest::RemoveInstance { id } => {
                    self.project_delegation().iter().any(|r| r.allowed.contains(id))
                }
                _ => false,
            }
        {
            return error_outcome(
                ErrorCode::Unauthorized,
                "Only the person can choose delegation settings.",
            );
        }
        if let ClientRequest::RegenerateTitle { thread } = &request
            && let Err((code, message)) = self.check_delegate_selection(thread, None, None, None, !from_thread)
        {
            return error_outcome(code, &message);
        }
        if !from_thread
            && let ClientRequest::Send {
                thread: Some(thread),
                conversation: None,
                ..
            }
            | ClientRequest::Recheck { thread, .. } = &request
        {
            self.keep_thread(thread);
        }
        match request {
            ClientRequest::Answer {
                thread,
                request,
                answer,
                responses,
            } => self.handle_answer(&thread, &request, &answer, responses, log),
            ClientRequest::AnswerSecret {
                thread,
                request,
                values,
            } => self.handle_secret_answer(&thread, &request, values, log),
            ClientRequest::AnswerShare {
                thread,
                request,
                answer,
            } => {
                let mut outcome = match self.handle_answer_share(peer_id, &thread, &request, &answer) {
                    ShareAnswer::Given(outcome) => outcome,
                    ShareAnswer::DrawWait(wait) => self.start_draw_wait(
                        wait.peer_id,
                        &thread,
                        wait.turn,
                        wait.subagent_id,
                        wait.op,
                        Some(wait.answer),
                    ),
                    ShareAnswer::Recording(request) => self.recording_share_answered(&request, &answer),
                };
                if outcome.reply.is_none() {
                    outcome
                        .broadcasts
                        .push(wire::thread_updated(&thread, wire::ThreadChange::default()));
                }
                outcome
            }
            ClientRequest::RememberMode {
                instance,
                cwd,
                model,
                mode,
            } => self.handle_remember_mode(&instance, cwd.as_deref(), model.as_deref(), &mode),
            ClientRequest::SetDefaultMode { mode } => self.handle_set_default_mode(&mode, log),
            ClientRequest::Watch => self.handle_watch(),
            ClientRequest::Status => self.handle_status(is_person),
            ClientRequest::RemoteStatus => {
                if !matches!(self.peers.request_sender(), Some(RequestSender::Person)) {
                    return error_outcome(ErrorCode::Unauthorized, "Only the person can read pending requests.");
                }
                let mut status = self.remote_status();
                status.harnesses = self.enabled_harness_infos();
                status.new_thread = self.new_thread_start().clone();
                status.default_instance = self.default_instance_id();
                wire::RequestOutcome {
                    reply: Some(crowbar_protocol::lever::Reply::RemoteStatus(status).into()),
                    ..wire::RequestOutcome::default()
                }
            }
            ClientRequest::List { watch, archived } => self.handle_list(watch, archived, !is_person && !from_thread),
            ClientRequest::FinishThread {
                thread,
                turns,
                finished,
            } => self.handle_finish_thread(&thread, turns, finished),
            ClientRequest::Archive { thread, .. } => self.handle_lifecycle(
                peer_id,
                &thread,
                ThreadEnd::Archive {
                    archived: value.get("archived"),
                },
                log,
            ),
            ClientRequest::Delete {
                thread,
                reviewed_archive,
            } => self.handle_lifecycle(peer_id, &thread, ThreadEnd::Delete { reviewed_archive }, log),
            ClientRequest::AnswerClosing { thread, revision, end } => {
                self.answer_closing(peer_id, &thread, &revision, end, log)
            }
            ClientRequest::Rename { thread, title } => self.handle_rename(&thread, &title, log),
            ClientRequest::RegenerateTitle { thread } => self.handle_regenerate_title(&thread, log),
            ClientRequest::MarkUnread { thread } => self.handle_set_unread(&thread, true),
            ClientRequest::Seen { thread } => self.handle_set_unread(&thread, false),
            ClientRequest::DrawerThread { thread } => {
                self.peers.surface_peers.insert(peer_id, thread);
                wire::RequestOutcome {
                    reply: Some(wire::ok_reply()),
                    ..Default::default()
                }
            }
            ClientRequest::Transcript { thread } => self.handle_transcript(&thread),
            ClientRequest::SetDelegation { expected, delegation } => {
                self.handle_set_delegation(expected, delegation, log)
            }
            ClientRequest::SetProjectDelegation { expected, projects } => {
                self.handle_set_project_delegation(peer_id, expected, projects, log)
            }
            ClientRequest::SetTitleModel { titles } => self.handle_set_title_model(titles, log),
            ClientRequest::PairedThreads(request) => self.handle_paired_threads(peer_id, *request, log),
            ClientRequest::LinkedProject(request) => self.handle_linked_project(peer_id, *request),
            ClientRequest::Fleet(request) => self.handle_fleet(peer_id, *request),
            ClientRequest::McpServers => self.manage_mcp(peer_id, super::instances::McpOperation::List),
            ClientRequest::PreviewMcpServers => self.manage_mcp(peer_id, super::instances::McpOperation::Preview),
            ClientRequest::ImportMcpServers(selection) => {
                self.manage_mcp(peer_id, super::instances::McpOperation::Import(selection))
            }
            ClientRequest::CheckMcpServer { server } => {
                self.manage_mcp(peer_id, super::instances::McpOperation::Check(server))
            }
            ClientRequest::ChangeMcpServers(change) => {
                self.manage_mcp(peer_id, super::instances::McpOperation::Change(change))
            }
            ClientRequest::AgentHome(request) => {
                if !matches!(self.peers.request_sender(), Some(RequestSender::Person)) {
                    return error_outcome(
                        ErrorCode::Unauthorized,
                        "Only the person can inspect or change definitions.",
                    );
                }
                let secrets = self.secret_files();
                if let crowbar_protocol::lever::AgentHomeRequest::Edit { path, text, .. } = &request
                    && match path.kind() {
                        DefinitionKind::Project => secrets.private_on_this_machine(text),
                        DefinitionKind::Role | DefinitionKind::Team => !secrets.public_definition(path, text),
                        _ => false,
                    }
                {
                    return error_outcome(ErrorCode::Refused, "Keep private values out of the Agent’s home.");
                }
                self.agent_home(peer_id, request)
            }
            ClientRequest::Guidance(target) => {
                if !matches!(self.peers.request_sender(), Some(RequestSender::Person)) {
                    return guidance_refused(target, ErrorCode::Unauthorized, "Only the person can inspect guidance.");
                }
                if !is_person && matches!(target, GuidanceTarget::Project(_)) {
                    return guidance_refused(target, ErrorCode::Unauthorized, "Ask about one thread.");
                }
                self.handle_guidance(peer_id, target)
            }
            ClientRequest::CapabilityStatus => self.capabilities().handle_capability_status(peer_id),
            ClientRequest::ThreadImageStatus { thread } => {
                let owner = match self.peers.request_sender() {
                    Some(RequestSender::Thread(owner)) => owner == &thread,
                    Some(RequestSender::Person) => true,
                    _ => false,
                };
                if !owner {
                    return error_outcome(ErrorCode::Unauthorized, "Check image generation in the calling thread.");
                }
                self.handle_thread_image_status(peer_id, &thread)
            }
            ClientRequest::ProjectCapabilityStatus(query) => match self.project_capability_folders(query) {
                Ok(folders) => {
                    self.check_project_folders(peer_id, super::instances::ProjectCheck::Capability(Box::new(folders)))
                }
                Err(outcome) => outcome,
            },
            ClientRequest::SetProjectCapabilities { expected, projects } => {
                self.handle_set_project_capabilities(peer_id, expected, projects)
            }
            ClientRequest::AddProvider { provider, api_key } => {
                self.capabilities().handle_add_provider(peer_id, provider, api_key, log)
            }
            ClientRequest::UpdateProvider { provider, .. } => {
                self.capabilities().handle_update_provider(peer_id, provider, log)
            }
            ClientRequest::RemoveProvider { id, .. } => self.capabilities().handle_remove_provider(peer_id, &id, log),
            ClientRequest::SetProviderSecret { provider, value, .. } => self
                .capabilities()
                .handle_set_provider_secret(peer_id, &provider, value),
            ClientRequest::RemoveProviderSecret { provider, .. } => {
                self.capabilities().handle_remove_provider_secret(peer_id, &provider)
            }
            ClientRequest::SetCapabilities { capabilities } => {
                self.capabilities().handle_set_capabilities(peer_id, capabilities, log)
            }
            ClientRequest::GenerateImage(request) => self.handle_generate_image(peer_id, request, log),
            ClientRequest::CancelCapability(request) => self.handle_cancel_capability(request, log),
            ClientRequest::MakeProject {
                thread,
                name,
                place,
                path,
            } => self.handle_make_project(peer_id, thread, name, place, path, log),
            ClientRequest::ListProjects(query) => self.list_projects(peer_id, is_person, query),
            ClientRequest::RemoveProject { project } => self.remove_project(&project),
            ClientRequest::PreviewProjectArchive { project, request } => {
                self.preview_project_archive(&project, request)
            }
            ClientRequest::ArchiveProject {
                project,
                revision,
                request,
            } => self.archive_project(peer_id, &project, &revision, request, log),
            ClientRequest::RestoreProject {
                project,
                archive,
                request,
            } => self.restore_project(&project, &archive, request),
            ClientRequest::UpdateProject(change) => self.update_project(peer_id, is_person, change),
            ClientRequest::ProjectGoals(query) => self.project_goals(query, log),
            ClientRequest::OpenGoalSource(query) => self.open_goal_source(&query, log),
            ClientRequest::ChangeGoal(request) => self.change_goal(&request, is_person, log),
            ClientRequest::ProjectNotes(query) => self.person_notes(query, log),
            ClientRequest::KeepNote(request) => self.keep_note(request, log),
            ClientRequest::ForgetNote(request) => self.forget_note(request, log),
            ClientRequest::RunProjectScript(request) => self.run_project_script(peer_id, is_person, request),
            ClientRequest::CancelProjectScript(request) => self.cancel_project_script(&request.run_id),
            ClientRequest::Projects { watch } => self.handle_projects(peer_id, watch),
            ClientRequest::ForkThread(request) => self.handle_fork(request),
            ClientRequest::ChooseForkCopy(request) => self.choose_fork_copy(peer_id, request),
            ClientRequest::CreateProjectCopy(request) => self.create_project_copy(peer_id, request, None),
            ClientRequest::ProjectCopies(request) => self.list_project_copies(peer_id, request),
            ClientRequest::IntegrateCopies(request) => self.integrate_copies(peer_id, is_person, request),
            ClientRequest::CopyStorage => self.copy_storage(peer_id),
            ClientRequest::SetCopyRetention(request) => self.handle_set_copy_retention(request),
            ClientRequest::ReviewCopies(request) => self.review_copies(peer_id, request, None),
            ClientRequest::Versions(request) => self.versions(peer_id, request),
            ClientRequest::RemoveCopies(request) => self.confirm_copy_removal(peer_id, &request.confirmation, log),
            ClientRequest::CheckWorkFolder(request) => self.check_work_folder(peer_id, &request),
            ClientRequest::PreviewRecoveryPoint(request) => self.preview_recovery_point(peer_id, request),
            ClientRequest::RestoreRecoveryPoint(request) => self.restore_recovery_point(peer_id, request),
            ClientRequest::CancelProjectCopy(request) => {
                let (mut outcome, cancelled) = self.cancel_project_copy(&request);
                if let Some(cancelled) = cancelled {
                    outcome
                        .broadcasts
                        .extend(self.cancel_opening_copy_launches(&request.project, &cancelled, log));
                }
                outcome
            }
            ClientRequest::OpenProject {
                path,
                create,
                expected_identity,
            } => self.handle_open_project(peer_id, path, create, expected_identity, None),
            ClientRequest::AddProjectFolder { project, path } => {
                self.handle_open_project(peer_id, path, false, None, Some(project))
            }
            ClientRequest::ChooseProject { thread, project } => self.handle_project_choice(peer_id, thread, project),
            ClientRequest::RecoverProjectFolder(request) => self.handle_recover_project_folder(peer_id, request),
            ClientRequest::MoveToProject(request) => self.handle_move_to_project(peer_id, request, log),
            ClientRequest::ListDirs { path, exact } => self.check_folders(peer_id, FolderJob::Browse { path, exact }),
            ClientRequest::ResolveDraft { key } => self.resolve_draft(key),
            ClientRequest::SetProjectStart(_)
            | ClientRequest::RecoverTasks(_)
            | ClientRequest::Send { .. }
            | ClientRequest::Resume { .. }
            | ClientRequest::Models { .. }
            | ClientRequest::Efforts { .. }
            | ClientRequest::SetModel { .. }
            | ClientRequest::SetMode { .. }
            | ClientRequest::SetEffort { .. }
            | ClientRequest::SetSwitch { .. } => {
                let client = SendClient {
                    peer_id,
                    caller: if from_thread {
                        SendCaller::Thread
                    } else {
                        SendCaller::Person
                    },
                    from_surface: !is_person,
                };
                self.route_in_directory(client, request, log)
            }
            ClientRequest::OpenGeneratedImage(request) => self.handle_open_generated_image(peer_id, request),
            ClientRequest::ReadViewedImage(request) => self.handle_read_viewed_image(peer_id, &request),
            ClientRequest::OpenViewedImage(request) => self.handle_open_viewed_image(peer_id, request),
            ClientRequest::OpenVideo(request) => self.handle_open_video(peer_id, request),
            ClientRequest::ReadAttachment { thread, id } => self.handle_read_attachment(&thread, &id),
            ClientRequest::Waits { thread, watch } => self.handle_waits(thread.as_deref(), watch, log),
            ClientRequest::EndWait { wait } => self.handle_end_wait(&wait, log),
            ClientRequest::Unqueue { thread, queued } => self.handle_unqueue(&thread, &queued, log),
            ClientRequest::SearchHistory(query) => {
                let path = self.recorded().history_path();
                self.peers.searches.start(peer_id, path, query)
            }
            ClientRequest::OpenHistory { request, link } => self.open_history(request, link, log),
            ClientRequest::InspectActivity { request, query } => self.inspect_activity(peer_id, request, query, log),
            ClientRequest::Decisions { .. } => self.list_decisions(log),
            ClientRequest::OpenDecision { link, .. } => self.open_decision(link, log),
            ClientRequest::OpenRequest { link } => self.handle_open_request(link, log),
            ClientRequest::TaskParent { .. } | ClientRequest::TaskEvidence { .. } | ClientRequest::Recheck { .. }
                if from_thread =>
            {
                error_outcome(
                    ErrorCode::Unauthorized,
                    "Only the drawer can open, check or recheck this task.",
                )
            }
            ClientRequest::AskSide(request) => self.handle_side(peer_id, request),
            ClientRequest::SideParent { thread } => self.handle_side_parent(thread, log),
            ClientRequest::PromoteSide { thread, parent } => self.promote_side(&thread, &parent),
            ClientRequest::TaskParent { thread } => self.handle_task_parent(thread, log),
            ClientRequest::Promote { .. } if from_thread => error_outcome(
                ErrorCode::Unauthorized,
                "Only the person can make a thread independent.",
            ),
            ClientRequest::Promote { thread, task } => self.handle_promote(&thread, &task),
            ClientRequest::TaskEvidence { thread } => self.handle_task_evidence(peer_id, thread),
            ClientRequest::Recheck {
                thread,
                task,
                text,
                has_quotes,
                ..
            } => {
                let mut request = match SendRequest::to_thread(&thread, &text) {
                    Ok(request) => request,
                    Err(outcome) => return outcome,
                };
                request.recheck = Some(task);
                request.has_quotes = has_quotes;
                let client = SendClient {
                    peer_id,
                    caller: SendCaller::Person,
                    from_surface: true,
                };
                self.send_from_client(client, &request, None, None, log)
            }
            ClientRequest::Tasks { thread, before, watch } => self.handle_tasks(&thread, before, watch),
            ClientRequest::ReadTurns { thread, before } => self.handle_read_turns(&thread, before),
            ClientRequest::ReadChanges { thread, turn, file } => self.handle_read_changes(thread, turn, file, log),
            ClientRequest::ReadText {
                thread,
                turn,
                text,
                act,
                thought,
                subagent,
                index,
                offset,
            } => self.handle_read_text(
                &thread,
                turn,
                TextName {
                    text,
                    act: act.as_deref(),
                    thought: thought.as_deref(),
                    subagent: subagent.as_deref(),
                    index,
                },
                offset,
            ),
            ClientRequest::Stop { thread, turn } => self.handle_stop(&thread, turn, log),
            ClientRequest::StopSubagent { thread, subagent, run } => {
                self.stop_one_subagent(&thread, &subagent, run, log)
            }
            ClientRequest::SteerSubagent {
                thread,
                subagent,
                run,
                text,
            } => self.steer_one_subagent(peer_id, &thread, &subagent, run, text),
            ClientRequest::StopCommand { thread, act } => self.handle_stop_command(&thread, &act),
            ClientRequest::WithdrawTask { thread, task } => self.withdraw_task(&thread, task),
            ClientRequest::PauseGroup { thread, group } => self.pause_group(&thread, &group),
            ClientRequest::ResumeGroup { thread, group } => self.resume_group(peer_id, thread, group),
            ClientRequest::StopGroup { thread, group } => {
                match self.plan_group_stop(&thread, &group, super::delegation::DelegateRequester::Person) {
                    Ok(stop) => self.stop_group(stop, log),
                    Err(outcome) => outcome,
                }
            }
            ClientRequest::StopAll => self.handle_stop_all(log),
            ClientRequest::LaunchThread(_) if !matches!(self.peers.request_sender(), Some(RequestSender::Person)) => {
                error_outcome(
                    ErrorCode::Unauthorized,
                    "Use launch_thread from a verified main session.",
                )
            }
            ClientRequest::LaunchThread(request) => self.handle_launch(peer_id, request, None),
            ClientRequest::Delegate(_) if from_thread => error_outcome(
                ErrorCode::Unauthorized,
                "Only the person can give a task from the terminal.",
            ),
            ClientRequest::Delegate(request) => self.handle_delegate(peer_id, request.into()),
            ClientRequest::DelegateTargets {
                thread,
                project,
                cwd,
                parent_instance,
                parent_mode,
                instance,
            } => self.handle_targets(
                peer_id,
                TargetsQuery {
                    thread: thread.as_deref(),
                    project: project.as_deref(),
                    cwd: cwd.as_deref(),
                    parent_instance: parent_instance.as_deref(),
                    parent_mode: parent_mode.as_deref(),
                    instance: instance.as_deref(),
                },
                None,
            ),
            ClientRequest::SetFreeModels { instance, enabled } => {
                self.handle_set_free_models(instance.as_deref(), enabled, log)
            }
            ClientRequest::Commands { thread, instance } => {
                self.handle_commands(thread.as_deref(), instance.as_deref(), log)
            }
            ClientRequest::Instances => self.handle_instances(peer_id, is_person),
            ClientRequest::CheckInstances { id } => self.handle_check_instances(peer_id, is_person, id.as_deref()),
            ClientRequest::AddInstance { instance, secrets } => self.handle_add_instance(instance, secrets, log),
            ClientRequest::UpdateInstance { instance } => self.handle_update_instance(instance, None, log),
            ClientRequest::InstanceAccess { id, change } => {
                super::instances::handle_instance_access(self, peer_id, id, change)
            }
            ClientRequest::InstanceRevision { instance } => self.handle_instance_revision(&instance),
            ClientRequest::UpdateInstanceIfUnchanged { instance, revision } => {
                self.handle_update_instance(instance, Some(&revision), log)
            }
            ClientRequest::RemoveInstance { id } => self.handle_remove_instance(&id, log),
            ClientRequest::ResetInstance { id } => self.handle_reset_instance(&id, log),
            ClientRequest::SetInstanceSecret {
                instance,
                name,
                value: secret,
            } => self.handle_set_instance_secret(&instance, &name, secret, log),
            ClientRequest::RemoveInstanceSecret { instance, name } => {
                self.handle_remove_instance_secret(&instance, &name, log)
            }
            ClientRequest::SetNewThread { new_thread } => {
                if let Some(mode) = new_thread
                    .mode
                    .as_deref()
                    .map(str::trim)
                    .filter(|mode| !mode.is_empty())
                    && let Some(id) = new_thread.instance.as_deref().map(str::trim)
                    && self.instance_config(id).is_some()
                    && let Err(outcome) = self.check_mode(Some(id), None, mode)
                {
                    return outcome;
                }
                self.handle_set_new_thread(new_thread, log)
            }
            ClientRequest::SetLastPick { last_pick } => self.handle_set_last_pick(last_pick, log),
            ClientRequest::TerminalText {
                scope,
                text,
                truncated,
                total_bytes,
            } => self.handle_terminal_text(&scope, &text, truncated, total_bytes),
            ClientRequest::Notified { app } => self.handle_notified(&app, log),
            ClientRequest::McpListTools { auth } => self.handle_mcp_list_tools(peer_id, auth),
            ClientRequest::McpCall {
                auth,
                session,
                meta_session,
                tool,
                arguments,
            } => self.handle_mcp_call(
                peer_id,
                McpCall {
                    auth: &auth,
                    session: &session,
                    meta_session: meta_session.as_deref(),
                    tool: &tool,
                    arguments: &arguments,
                },
                log,
            ),
        }
    }

    /// Drops any deferred replies waiting for a peer that has disconnected.
    /// An in-flight `session/set_config_option` RPC keeps its thread locked
    /// until the harness answers, with `peer_id` cleared so no reply is sent.
    pub fn on_peer_gone(&mut self, peer_id: u64) {
        self.peers.awaiting_auto.retain(|held| held.reply.peer_id != peer_id);
        self.peers.fleet.disconnect(peer_id);
        self.peers.linked.remove(peer_id);
        self.peers.paired_threads.remove(&peer_id);
        self.peers.task_contacts.remove(&peer_id);
        self.close_handoff_route(peer_id);
        self.peers.searches.cancel(peer_id);
        for job in &mut self.peers.inspections {
            job.cancel(peer_id);
        }
        let was_surface = self.peers.forget_surface_peer(peer_id);
        let withdrawn = self.withdraw_waiting_shares(|w| w.peer_id == peer_id, "The tool connection closed.");
        self.peers.keep_broadcasts(withdrawn);
        self.cancel_terminal_reads(|r| r.peer_id == peer_id, "The tool connection closed.", false);
        let cancelled_waits = self.cancel_waits_for_peer(peer_id, "The connection closed.");
        self.peers.keep_broadcasts(cancelled_waits);
        self.cancel_peer_work(peer_id, "The connection closed.");
        self.cancel_image_gen_for_peer(peer_id);
        if was_surface && !self.peers.has_surface() && self.any_share_waits() {
            let no_surface = self.withdraw_waiting_shares(
                |_| true,
                "The Agent's surface closed before the share request was answered.",
            );
            self.peers.keep_broadcasts(no_surface);
        }
        self.forget_peer(peer_id);
        self.refresh_idle_timers();
    }
}

fn capability_operation(op: &str) -> bool {
    matches!(
        op,
        "capability-status"
            | "add-provider"
            | "update-provider"
            | "remove-provider"
            | "set-provider-secret"
            | "remove-provider-secret"
            | "set-capabilities"
            | "project-capability-status"
            | "set-project-capabilities"
    )
}

/// Whether Lever takes `op` from a client on the socket it came by: the
/// surface socket, or the person socket when `is_person`. The tool socket's
/// requests are taken from neither.
fn taken_from_a_client(op: &str, is_person: bool) -> bool {
    match op {
        op if capability_operation(op) => is_person,
        "agent-home"
        | "mcp-servers"
        | "preview-mcp-servers"
        | "import-mcp-servers"
        | "change-mcp-servers"
        | "check-mcp-server"
        | "remote-status"
        | "fleet"
        | "delegate"
        | "set-project-delegation"
        | "set-project-start"
        | "copy-storage"
        | "set-copy-retention"
        | "set-delegation"
        | "set-title-model"
        | "thread-image-status"
        | "generate-image"
        | "cancel-capability"
        | "add-instance"
        | "update-instance"
        | "instance-access"
        | "instance-revision"
        | "update-instance-if-unchanged"
        | "remove-instance"
        | "reset-instance"
        | "set-instance-secret"
        | "remove-instance-secret"
        | "set-new-thread"
        | "terminal-text" => is_person,
        "notified"
        | "drawer-thread"
        | "ask-side"
        | "side-parent"
        | "open-decision"
        | "open-request"
        | "read-viewed-image"
        | "open-viewed-image"
        | "open-video"
        | "open-history"
        | "open-goal-source"
        | "task-parent"
        | "recheck"
        | "resolve-draft"
        | "open-generated-image" => !is_person,
        "mcp-list-tools" | "mcp-call" => false,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::lever::{DelegateAccess, DelegateMember, DelegateReceipt};

    #[test]
    fn a_late_refusal_keeps_the_other_members_and_their_order() {
        let receipt = DelegateReceipt {
            thread: "parent".into(),
            turn: 1,
            key: "index".into(),
            group: "review".into(),
            tasks: ["a", "b", "c"]
                .into_iter()
                .map(|child| DelegateMember {
                    task: format!("task-{child}"),
                    outcome: DelegateOutcome::Started {
                        system_copy: None,
                        child: child.into(),
                        access: DelegateAccess::Parent,
                        mode: "auto".into(),
                        why: None,
                        overlaps: Vec::new(),
                        copy: None,
                    },
                })
                .collect(),
        };
        for rejected in [vec![1], vec![2, 0], vec![0, 1, 2]] {
            let mut expected = receipt.clone();
            let mut frame = WireReply::Delegated(receipt.clone()).into();
            for index in rejected {
                let thread = ["a", "b", "c"][index];
                let reason = format!("Auto refused on {thread}");
                assert_eq!(refuse_member(&mut frame, thread, reason.clone()), None);
                expected.tasks[index].outcome = DelegateOutcome::Refused { refusal: reason };
            }
            assert_eq!(frame.as_reply(), Some(&WireReply::Delegated(expected)));
        }
    }
}
