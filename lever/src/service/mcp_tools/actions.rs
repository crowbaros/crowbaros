use super::super::catalog::CatalogChoice;
use super::super::decode::SendRequest;
use super::super::instances::{ScopeCheck, ScopeStart};
use super::super::thread_access::{
    InstanceReadiness, PermissionCheck, PermissionError, ThreadPermit, checking_instances,
    checking_instances_timed_out, live_mode, live_session, parent_stopped, parent_unavailable, stale, unavailable,
    waits_for_person, within,
};
use super::super::thread_access::{acts_freely, auto_covers, has_auto};
use super::super::turns::RequestTarget;
use super::super::wire::{Effects, ReplyFrame, thread_failure as failure};
use super::super::{SendCaller, SendClient};
use super::{
    Broadcast, ErrorCode, Log, McpCall, PeerReply, RequestOutcome, Service, WireReply, error_outcome, mcp_result,
};
use crate::mcp::{Delivery, SEND_APPROVAL_TITLE, STOP_APPROVAL_TITLE, ThreadAction, unsafe_launch_character};
use crate::project::FolderFingerprint;
use crate::store::{NewRequest, ThreadMeta};
use crowbar_protocol::lever::{AccessMode, TurnState, thread_link};
use serde_json::json;
use std::fmt::Write;
use std::task::Poll;
use std::time::{Duration, Instant};

fn invalid(reason: &str) -> RequestOutcome {
    error_outcome(ErrorCode::InvalidRequest, reason)
}

fn message_to_parent(args: &ThreadAction, side: &str) -> Result<String, RequestOutcome> {
    let plain = [&args.instance, &args.model, &args.effort, &args.mode]
        .into_iter()
        .all(Option::is_none);
    args.message
        .as_deref()
        .filter(|_| plain && args.delivery != Delivery::Restart)
        .and_then(|message| {
            let link = thread_link(side, "Side")?;
            Some(format!(
                "Message from {link}, opened alongside this thread:\n\n{message}"
            ))
        })
        .ok_or_else(|| {
            invalid("Side can only send its parent a message. The person can stop or change the parent there.")
        })
}

enum Started {
    Action(Box<Action>),
    Settled(ReplyFrame),
}

#[derive(PartialEq, Eq)]
enum Ends {
    Nothing,
    BackgroundCommands(Vec<String>),
}

#[derive(PartialEq, Eq)]
struct Target {
    meta: ThreadMeta,
    launch_folder: Option<FolderFingerprint>,
    title: String,
    queue: Vec<String>,
    stopped: bool,
    children: Vec<String>,
    waits: Vec<String>,
    session_wait: Option<String>,
    subagents: Vec<String>,
    ends: Ends,
    steers: Vec<u64>,
    live_model: Option<String>,
    live_effort: Option<String>,
    access: Option<(String, String)>,
}

impl Target {
    fn read(service: &Service, id: &str, parent: bool) -> Option<Self> {
        let record = service.recorded();
        let meta = record.meta(id).ok()??;
        let instance = meta.harness_instance.as_str();
        if meta.working_turn != record.working_turn_number(id)
            || meta.has_pending_move()
            || meta.needs_history
            || record.end_unsaved(id)
            || !(if parent {
                live_session(service, id, &meta)
            } else {
                live_mode(service, id, &meta)
            })
            || service.discovery.has_pending_send(id)
        {
            return None;
        }
        let launch_folder = if meta.working_turn.is_none() && service.session_catalog_folder(id).is_none() {
            record
                .pending_launch_folder(id, &meta.cwd, instance, &meta.mode)
                .ok()?
                .map(|launch| launch.saved)
        } else {
            None
        };
        let live = service
            .thread_harness(id)
            .and_then(|harness| harness.session_for_thread(id).map(|sid| (harness, sid)));
        let live_model = live.and_then(|(harness, sid)| harness.session_current_model(sid));
        let live_effort = live
            .and_then(|(harness, sid)| harness.session_effort(sid))
            .map(|effort| effort.current.as_str());
        if meta.working_turn.is_some()
            && (meta.model.as_deref().is_some_and(|m| Some(m) != live_model)
                || meta.effort.as_deref().is_some_and(|e| Some(e) != live_effort))
        {
            return None;
        }
        let title = record.title(id).ok()??.0;
        let queue = record.queued(id).ok()?.into_iter().map(|(_, q)| q.id).collect();
        let children = record.attached_children(id, None).ok()?;
        let mut subagents: Vec<_> = service
            .turns
            .working_subagents()
            .filter(|sub| sub.thread_id == id)
            .map(|sub| sub.subagent_id.clone())
            .collect();
        subagents.sort_unstable();
        let steers = service
            .turns
            .pending_steers()
            .filter(|steer| steer.thread_id == id)
            .map(|steer| steer.steer)
            .collect();
        Some(Self {
            waits: service.active_wait_ids(id)?,
            session_wait: service.session_wait(id).map(|wait| wait.wait.clone()),
            live_model: live_model.map(str::to_owned),
            live_effort: live_effort.map(str::to_owned),
            access: record.access_config(id).ok()?,
            subagents,
            ends: Ends::Nothing,
            steers,
            launch_folder,
            meta,
            title,
            queue,
            stopped: service.machine_turns_stopped(id),
            children,
        })
    }

    fn ending_commands(mut self, service: &Service, id: &str) -> Self {
        self.ends = Ends::BackgroundCommands(service.turns.moved_command_calls(id));
        self
    }

    fn unchanged(&self, service: &Service, permit: &ThreadPermit) -> bool {
        let id = &permit.target;
        let now = Self::read(service, id, permit.to_parent()).map(|now| match self.ends {
            Ends::Nothing => now,
            Ends::BackgroundCommands(_) => now.ending_commands(service, id),
        });
        now.as_ref() == Some(self)
    }

    fn background_commands(&self) -> usize {
        match &self.ends {
            Ends::Nothing => 0,
            Ends::BackgroundCommands(commands) => commands.len(),
        }
    }
}

enum Stage {
    Checking(PermissionCheck),
    ExpiringCheck {
        folders: Option<ScopeCheck>,
        retry_at: Option<Instant>,
        expires: Instant,
    },
    Catalog,
    Confirming,
    Restarting,
    Starting(u64),
}

pub(super) struct Action {
    permit: ThreadPermit,
    target: Target,
    request: Option<SendRequest>,
    delivery: Delivery,
    choice: Option<CatalogChoice>,
    stage: Stage,
    approved: bool,
    initial_check: bool,
    started_during_check: bool,
    deadline: Instant,
}

impl Action {
    pub(super) fn sends_message(&self) -> bool {
        self.request.is_some()
    }

    pub(super) fn confirming(&self) -> bool {
        matches!(self.stage, Stage::Confirming)
    }

    pub(super) fn take_allowances(&mut self) -> Option<crate::wayland::AllowanceCheck> {
        match &mut self.stage {
            Stage::Checking(check) => check.take_allowances(),
            _ => None,
        }
    }

    fn cancel_check(&mut self, service: &mut Service) {
        if let Stage::Checking(check) = &mut self.stage {
            check.cancel(service);
        }
    }

    fn start(service: &mut Service, owner: &str, call: &McpCall<'_>) -> Result<Started, RequestOutcome> {
        let Some(caller) = service.claim_main_call(owner, call, None) else {
            return Err(service.not_main(owner, super::caller::STALE));
        };
        let mut args = ThreadAction::parse(call.tool, call.arguments).map_err(invalid)?;
        let to_parent = service
            .recorded()
            .side_parent(owner)
            .is_ok_and(|parent| parent.as_deref() == Some(args.thread_id.as_str()));
        let mode = if to_parent {
            caller
                .reaches_parent(service, owner, &args.thread_id)
                .then(|| service.turns.working_turn(owner).map(|active| active.mode.clone()))
                .flatten()
                .ok_or_else(stale)?
        } else {
            caller.action_mode(service, owner).ok_or_else(|| {
                error_outcome(
                    ErrorCode::Unauthorized,
                    "Only a live main thread outside Plan or read-only mode can manage another thread.",
                )
            })?
        };
        if args
            .message
            .as_deref()
            .is_some_and(|message| !super::super::requests::can_record_scope(message))
        {
            return Err(invalid("Send a plain message without attached shares."));
        }
        if to_parent {
            args.message = Some(message_to_parent(&args, owner)?);
            if let Some(reply) = service.sent_to_parent(owner, caller.turn, &args)? {
                return Ok(Started::Settled(reply));
            }
            if service.machine_turns_stopped(&args.thread_id) {
                return Err(parent_stopped());
            }
        }
        let thread = args.thread_id.as_str();
        if owner == thread {
            return Err(unavailable());
        }
        let scope = service.project_scope(owner, thread).ok_or_else(unavailable)?;
        let target = Target::read(service, thread, to_parent).ok_or_else(if to_parent {
            parent_unavailable
        } else {
            unavailable
        })?;
        let restarts = args.delivery == Delivery::Restart && target.meta.working_turn.is_some();
        let target = if args.message.is_none() || restarts {
            target.ending_commands(service, thread)
        } else {
            target
        };
        let prior = &target.meta;
        let current = prior.harness_instance.as_str();
        let id = args.instance.as_deref().unwrap_or(current);
        let instance = service
            .instance_config(id)
            .cloned()
            .ok_or_else(|| invalid("Choose an enabled instance from list_harnesses."))?;
        let carried = (id != current
            && service
                .instance_config(current)
                .is_some_and(|source| has_auto(source.kind, &prior.mode)))
        .then(|| crate::factory::auto_mode(instance.kind))
        .flatten();
        let target_mode = args.mode.as_deref().or(carried).unwrap_or(&prior.mode);
        let switched = args.instance.is_some() || args.model.is_some() || args.effort.is_some() || args.mode.is_some();
        let model_changed = current != id || args.model.as_ref().is_some_and(|m| Some(m) != prior.model.as_ref());
        let model = if !switched
            && args.message.is_some()
            && (prior.working_turn.is_none() || args.delivery == Delivery::Restart)
        {
            service.model_for_message(id, &prior.cwd, None, prior.model.clone())
        } else if current == id {
            args.model.clone().or_else(|| prior.model.clone())
        } else {
            args.model.clone()
        };
        let effort = args
            .effort
            .clone()
            .or_else(|| (!model_changed).then(|| prior.effort.clone()).flatten());
        let request = if let Some(message) = &args.message {
            let mut request = SendRequest::to_thread(thread, message)?;
            request.instance.clone_from(&args.instance);
            request.model.clone_from(&args.model);
            request.mode = (args.mode.is_some() || current != id).then(|| target_mode.to_owned());
            request.effort = args.effort;
            let source = service
                .recorded()
                .message_source(owner, caller.turn)
                .map_err(|err| error_outcome(ErrorCode::StorageError, &err))?
                .ok_or_else(stale)?;
            if !service.recorded().message_notes_visible(thread, source.input) {
                return Err(error_outcome(
                    ErrorCode::Refused,
                    "A project note used for this message changed or is unavailable.",
                ));
            }
            request.sent_by = Some(source);
            Some(request)
        } else {
            None
        };
        let choice = switched
            .then(|| CatalogChoice::new(id, &prior.cwd, model.as_deref(), effort.as_deref(), Some(target_mode)));
        let permit = ThreadPermit {
            owner: owner.into(),
            asks: to_parent && caller.asks_before_parent(service, owner),
            uncovered: false,
            caller,
            mode,
            target: thread.into(),
            link: thread_link(thread, &target.title).ok_or_else(unavailable)?,
            scope,
            instance,
            send: request.is_some(),
            sent_input: request.as_ref().and_then(|request| request.sent_by?.input),
            alias: service.pending_share_alias(thread),
            verified: None,
            target_mode: target_mode.into(),
            model,
            effort,
            live_model: target.live_model.clone().filter(|_| current == id),
            live_effort: target.live_effort.clone().filter(|_| current == id),
            session: prior.harness_session_id.clone().filter(|_| current == id),
            message: args.message,
        };
        if !permit.base_current(service) {
            return Err(if to_parent { parent_unavailable() } else { unavailable() });
        }
        Ok(Started::Action(Box::new(Self {
            permit,
            target,
            request,
            delivery: args.delivery,
            choice,
            stage: Stage::Checking(PermissionCheck::default()),
            approved: false,
            initial_check: true,
            started_during_check: service.checking_instances(),
            deadline: Instant::now() + Duration::from_secs(180),
        })))
    }

    fn check_send(&self, service: &Service) -> Result<(), RequestOutcome> {
        let Some(request) = &self.request else {
            return Ok(());
        };
        let target = &self.target;
        let prior = &target.meta;
        let instance = &self.permit.instance;
        let target_mode = &self.permit.target_mode;
        let id = instance.id.as_str();
        let thread = self.permit.target.as_str();
        let current = prior.harness_instance.as_str();
        let carries_auto = id != current
            && has_auto(instance.kind, target_mode)
            && service
                .instance_config(current)
                .is_some_and(|source| has_auto(source.kind, &prior.mode));
        let verified = || service.recorded().source_access(thread, &prior.cwd).unwrap_or(false);
        if !carries_auto && !within(target_mode, &prior.mode)
            || (id != current || target_mode != &prior.mode)
                && crate::factory::is_auto(target_mode)
                && !has_auto(instance.kind, target_mode)
            || instance.kind.configured_access() != AccessMode::parse(target_mode).is_some()
            || carries_auto && service.configured_access(current) && !verified()
            || instance.kind.configured_access()
                && if id == current {
                    !verified() && !self.permit.to_idle_launch(service)
                } else {
                    !carries_auto || prior.session_instance.is_none()
                }
        {
            return Err(error_outcome(
                ErrorCode::InvalidMode,
                "A send can only keep or tighten the destination’s existing access. Choose new access in the drawer.",
            ));
        }
        if self.choice.is_none()
            && (prior.working_turn.is_none() || self.delivery == Delivery::Restart)
            && service.model_for_message(id, &prior.cwd, None, prior.model.clone()) != self.permit.model
        {
            return Err(stale());
        }
        if prior.working_turn.is_some() && self.choice.is_some() && self.delivery != Delivery::Restart {
            return Err(error_outcome(
                ErrorCode::Working,
                "This thread is working. Wait or use restart to change the harness, Model, Effort or mode.",
            ));
        }
        if self.delivery == Delivery::Steer && service.steerable_turn(thread, false).is_none() {
            return Err(invalid("Steer needs an active turn that can take a message."));
        }
        if self.delivery == Delivery::Restart
            && (!target.steers.is_empty() || service.recorded().delegate_count(thread) != Ok(0))
        {
            return Err(invalid(
                "Wait for attached tasks and pending steering to finish before restarting.",
            ));
        }
        if self.delivery == Delivery::Restart && !target.queue.is_empty() {
            return Err(invalid(
                "A message is already queued. Let it run or remove it before restarting.",
            ));
        }
        if prior.working_turn.is_none() && !target.queue.is_empty() && service.recorded().queue_waits_for_person(thread)
        {
            return Err(waits_for_person());
        }
        if prior.working_turn.is_none() && id != current && service.recorded().has_work_beside_a_turn(thread) {
            return Err(error_outcome(
                ErrorCode::Working,
                "A subagent or background command of this thread still runs. Wait for it to end before changing the harness, or send without instance.",
            ));
        }
        if prior.working_turn.is_none() && service.turns.has_waiting_subagent_request(thread) {
            return Err(error_outcome(
                ErrorCode::Working,
                "A subagent of this thread waits for the person to answer a request. Try again after that.",
            ));
        }
        if prior.working_turn.is_none() && (!service.free_for_thread_message(thread) || !target.queue.is_empty()) {
            return Err(stale());
        }
        if prior.working_turn.is_some() && self.delivery != Delivery::Restart && service.turns.delivery_count() >= 64 {
            return Err(error_outcome(
                ErrorCode::Working,
                "Too many messages are awaiting delivery. Try again when the queue drains.",
            ));
        }
        service
            .check_delegate_selection(
                thread,
                request.instance.as_deref(),
                request.mode.as_deref(),
                None,
                false,
            )
            .map_err(|_| stale())?;
        if prior.working_turn.is_some()
            && !service.turns.working_turn(thread).is_some_and(|turn| {
                matches!(&turn.dispatch, super::super::turns::TurnDispatch::PromptInFlight{session_id}
                    if Some(session_id) == prior.harness_session_id.as_ref())
                    && turn.stop_asked.is_none()
                    && !turn.unsaved
            })
        {
            return Err(stale());
        }
        Ok(())
    }

    fn confirm(&self, service: &mut Service, peer: u64, log: &mut Log) -> Result<Broadcast, RequestOutcome> {
        let permit = &self.permit;
        let id = &permit.target;
        let project = &permit.scope;
        let target = &self.target;
        let count = |n: usize, name: &str| format!("{n} {name}{}", if n == 1 { "" } else { "s" });
        let harness = &permit.instance;
        let model = permit.expected_model().unwrap_or("Harness default");
        let effort = permit
            .expected_effort()
            .filter(|effort| !effort.is_empty())
            .unwrap_or("Harness default");
        let mode = &permit.target_mode;
        let switches = self.request.as_ref().map_or_default(|request| {
            let meta = &target.meta;
            let stays = request.instance.as_ref().is_none_or(|id| *id == meta.harness_instance);
            let keeps_model = request.model.is_none() || request.model == meta.model;
            let on = (stays && keeps_model).then(|| service.switches_on(meta).join(", "));
            on.unwrap_or_default()
        });
        let title = if permit.send {
            SEND_APPROVAL_TITLE
        } else {
            STOP_APPROVAL_TITLE
        };
        let (place, project_id) = match &project.project {
            Some((id, name)) => (format!("Project  {name} ({id})"), id.as_str()),
            None => ("Project  The parent of this Side".to_owned(), ""),
        };
        if [
            &target.title,
            &place,
            project_id,
            &project.destination,
            &harness.name,
            &harness.id,
            model,
            effort,
            mode,
            &switches,
        ]
        .into_iter()
        .any(|s| s.contains(unsafe_launch_character))
        {
            return Err(stale());
        }
        let mut detail = format!(
            "Thread  {} ({id})\n{place}\nFolder  {}\nHarness  {} ({})\nModel  {model}\nEffort  {effort}\nMode  {mode}",
            target.title, project.destination, harness.name, harness.id
        );
        if !switches.is_empty() {
            let _ = write!(detail, "\nSwitched on  {switches}");
        }
        if let Some(request) = &self.request {
            let description = match (target.meta.working_turn, self.delivery) {
                (None, _) => "Start a new turn",
                (_, Delivery::Steer) => "Steer the running turn",
                (_, Delivery::Queue) => "Queue behind the running turn",
                (_, Delivery::Restart) => {
                    "Stop the running turn, its subagents and its background commands, then start a new turn"
                }
                (_, Delivery::Auto) => "Steer if possible, otherwise queue",
            };
            let _ = write!(detail, "\nDelivery  {description}");
            if permit.uncovered {
                detail.push_str("\nAccess  The parent may have root or a Share that this Side doesn’t");
            }
            let _ = write!(detail, "\n\nMessage\n{}", request.text);
        } else {
            let _ = write!(
                detail,
                "\n\nStop the turn, {}, {} and {}. Drop {} and hold {} until the person's next message.",
                count(target.subagents.len(), "subagent"),
                count(target.background_commands(), "background command"),
                count(target.children.len(), "attached task"),
                count(target.queue.len() + target.steers.len(), "queued message"),
                count(target.waits.len(), "wait")
            );
            if target.session_wait.is_some() {
                detail.push_str(" This also ends all Claude Code jobs in this thread.");
            }
        }
        if detail.len() > 16 * 1024 || !super::super::requests::can_record_scope(&detail) {
            return Err(invalid(
                "The complete destination and message must fit on a 16 KiB Request.",
            ));
        }
        let answers = [("once".into(), "Allow once".into()), ("no".into(), "Decline".into())];
        service
            .record()
            .request_waits(
                &NewRequest {
                    thread_id: &permit.owner,
                    turn_number: permit.caller.turn,
                    act: None,
                    subagent: None,
                    kind: "other",
                    title,
                    detail: Some(&detail),
                    path: None,
                    answers: &answers,
                    questions: &[],
                },
                RequestTarget::Bridge(peer),
                log,
            )
            .map_err(|(code, message)| error_outcome(code, message))
    }
}

impl Action {
    fn waiting_for_instances(&self, service: &Service) -> bool {
        matches!(&self.stage, Stage::Checking(check) if check.waiting_for_instances())
            || (matches!(self.stage, Stage::Catalog) && service.checking_instances())
    }

    fn advance(
        &mut self,
        service: &mut Service,
        peer: u64,
        effects: &mut Effects,
        log: &mut Log,
    ) -> Poll<Result<Option<ReplyFrame>, RequestOutcome>> {
        let thread = &self.permit.target;
        if let Stage::ExpiringCheck {
            folders,
            retry_at,
            expires,
        } = &mut self.stage
        {
            if folders.is_none() {
                if !self.permit.base_current(service)
                    || !self.target.unchanged(service, &self.permit)
                    || Instant::now() >= *expires
                {
                    return Poll::Ready(Err(stale()));
                }
                if !service.has_scope_check_room() && retry_at.is_some_and(|at| Instant::now() < at) {
                    return Poll::Pending;
                }
                match service.check_scope(&self.permit.scope, &self.permit.owner, thread) {
                    ScopeStart::Started(check) => {
                        *folders = Some(check);
                        *retry_at = None;
                        return Poll::Pending;
                    }
                    ScopeStart::Busy(_) => {
                        *retry_at = Some((Instant::now() + Duration::from_millis(25)).min(*expires));
                        return Poll::Pending;
                    }
                    ScopeStart::Failed(_) => return Poll::Ready(Err(stale())),
                }
            }
            let Some(result) = folders.as_ref().and_then(|check| check.get()) else {
                if !self.permit.base_current(service)
                    || !self.target.unchanged(service, &self.permit)
                    || Instant::now() >= *expires
                {
                    return Poll::Ready(Err(stale()));
                }
                return Poll::Pending;
            };
            let Some(verified) = result.as_ref() else {
                return Poll::Ready(Err(unavailable()));
            };
            if self.permit.verified.as_ref().is_some_and(|initial| initial != verified)
                || !verified.matches(service, &self.permit.owner, thread, &self.permit.scope)
                || !verified.permits(&self.permit.instance.id)
                || self
                    .target
                    .launch_folder
                    .is_some_and(|expected| expected != FolderFingerprint::checked(&verified.destination))
            {
                return Poll::Ready(Err(unavailable()));
            }
            if !self.permit.base_current(service) || !self.target.unchanged(service, &self.permit) {
                return Poll::Ready(Err(stale()));
            }
            return Poll::Ready(Err(match self.permit.instance_readiness(service) {
                InstanceReadiness::Checking => checking_instances(),
                InstanceReadiness::Unavailable(err) => err,
                InstanceReadiness::Ready => checking_instances_timed_out(),
            }));
        }
        if Instant::now() >= self.deadline {
            if self.waiting_for_instances(service)
                && self.permit.base_current(service)
                && self.target.unchanged(service, &self.permit)
            {
                let expires = Instant::now() + Duration::from_secs(5);
                match service.check_scope(&self.permit.scope, &self.permit.owner, thread) {
                    ScopeStart::Started(check) => {
                        self.stage = Stage::ExpiringCheck {
                            folders: Some(check),
                            retry_at: None,
                            expires,
                        };
                        return Poll::Pending;
                    }
                    ScopeStart::Busy(_) => {
                        let retry_at = (Instant::now() + Duration::from_millis(25)).min(expires);
                        self.stage = Stage::ExpiringCheck {
                            folders: None,
                            retry_at: Some(retry_at),
                            expires,
                        };
                        return Poll::Pending;
                    }
                    ScopeStart::Failed(_) => {}
                }
            }
            return Poll::Ready(Err(stale()));
        }
        if let Stage::Starting(turn) = self.stage {
            return service.action_prompt_sent(thread, turn).map(|sent| {
                if !sent || !self.permit.can_report(service) {
                    return Err(stale());
                }
                let reply = WireReply::Sent {
                    thread: thread.clone(),
                    turn,
                    switches: Default::default(),
                }
                .into();
                Ok(Some(self.permit.receipt(&reply)))
            });
        }
        if matches!(self.stage, Stage::Restarting) {
            if service.recorded().working_turn_number(thread) == self.target.meta.working_turn {
                return Poll::Pending;
            }
            if service.recorded().has_work_beside_a_turn(thread) {
                return Poll::Pending;
            }
            if !service.free_for_machine_turn(thread)
                || !matches!(service.recorded().latest_turn(thread), Ok(Some((turn, TurnState::Stopped, _))) if Some(turn) == self.target.meta.working_turn)
            {
                return Poll::Ready(Err(stale()));
            }
            self.target.meta.working_turn = None;
            self.target.subagents.clear();
            self.target.ends = Ends::Nothing;
            self.stage = Stage::Checking(PermissionCheck::default());
        }
        if self.confirming() {
            if service.recorded().working_turn_number(&self.permit.owner) != Some(self.permit.caller.turn)
                || service.recorded().working_turn_number(thread) != self.target.meta.working_turn
            {
                return Poll::Ready(Err(stale()));
            }
            return Poll::Pending;
        }
        let mut refresh_model = false;
        if let Stage::Checking(check) = &mut self.stage {
            match check.poll(service, &mut self.permit) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Ok(())) => {
                    let initial = std::mem::take(&mut self.initial_check);
                    let waited = check.take_waited_for_instances();
                    refresh_model = initial && (self.started_during_check || waited);
                }
                Poll::Ready(Err(PermissionError::Unavailable)) => {
                    return Poll::Ready(Err(unavailable()));
                }
                Poll::Ready(Err(PermissionError::AskPerson)) if self.approved => {
                    return Poll::Ready(Err(stale()));
                }
                Poll::Ready(Err(PermissionError::AskPerson)) => {
                    self.permit.asks = true;
                    self.stage = Stage::Checking(PermissionCheck::default());
                    return Poll::Pending;
                }
                Poll::Ready(Err(PermissionError::Other(err))) => {
                    if self.permit.verified.as_ref().is_some_and(|verified| {
                        self.target
                            .launch_folder
                            .is_some_and(|expected| expected != FolderFingerprint::checked(&verified.destination))
                    }) {
                        return Poll::Ready(Err(unavailable()));
                    }
                    if !self.permit.base_current(service) || !self.target.unchanged(service, &self.permit) {
                        return Poll::Ready(Err(stale()));
                    }
                    return Poll::Ready(Err(err));
                }
            }
        } else {
            if !self.permit.base_current(service) || !self.target.unchanged(service, &self.permit) {
                return Poll::Ready(Err(stale()));
            }
            match self.permit.instance_readiness(service) {
                InstanceReadiness::Ready => {}
                InstanceReadiness::Checking => return Poll::Pending,
                InstanceReadiness::Unavailable(_) => {
                    self.stage = Stage::Checking(PermissionCheck::default());
                    return Poll::Pending;
                }
            }
        }
        let thread = &self.permit.target;
        if !self.target.unchanged(service, &self.permit) {
            return Poll::Ready(Err(stale()));
        }
        let verified = self.permit.verified.as_ref().ok_or_else(unavailable)?;
        if self
            .target
            .launch_folder
            .is_some_and(|expected| expected != FolderFingerprint::checked(&verified.destination))
        {
            return Poll::Ready(Err(unavailable()));
        }
        if let Some(request) = &mut self.request
            && let Some(folder) = self.permit.folder(service)
        {
            service.select_catalog_folder(&self.permit.instance.id, &self.target.meta.cwd, folder);
            request.catalog_folder = Some(folder);
        }
        if refresh_model
            && self.choice.is_none()
            && self.request.is_some()
            && (self.target.meta.working_turn.is_none() || self.delivery == Delivery::Restart)
        {
            self.permit.model = service.model_for_message(
                &self.permit.instance.id,
                &self.target.meta.cwd,
                None,
                self.target.meta.model.clone(),
            );
        }
        self.check_send(service)?;
        if let Some(choice) = &mut self.choice {
            if choice
                .validate(service, peer, Some(&verified.destination), log)?
                .is_pending()
            {
                self.stage = Stage::Catalog;
                return Poll::Pending;
            }
            if matches!(self.stage, Stage::Catalog) {
                self.stage = Stage::Checking(PermissionCheck::default());
                return Poll::Pending;
            }
            let instance = &self.permit.instance.id;
            let cwd = &self.target.meta.cwd;
            if self.permit.model.is_none()
                && let Some(model) = service.model_for_message(instance, cwd, None, None)
                && let Some(request) = self.request.as_mut()
            {
                if self.approved {
                    return Poll::Ready(Err(stale()));
                }
                request.model = Some(model.clone());
                self.permit.model = Some(model);
                *choice = CatalogChoice::new(
                    instance,
                    cwd,
                    self.permit.model.as_deref(),
                    self.permit.effort.as_deref(),
                    Some(&self.permit.target_mode),
                );
                self.stage = Stage::Checking(PermissionCheck::default());
                return Poll::Pending;
            }
        }
        if self.permit.send && service.offers_no_model(&self.permit.instance.id, &self.target.meta.cwd) {
            return Poll::Ready(Err(invalid("This harness offers no Model here. Check list_harnesses.")));
        }
        let covered = acts_freely(&self.permit.mode)
            || service.in_auto(&self.permit.owner, &self.permit.mode)
                && service
                    .instance_config(&self.target.meta.harness_instance)
                    .is_some_and(|instance| auto_covers(instance.kind, &self.target.meta.mode))
                && auto_covers(self.permit.instance.kind, &self.permit.target_mode);
        if !self.approved && (self.permit.asks || !covered) {
            effects.broadcasts.push(self.confirm(service, peer, log)?);
            self.stage = Stage::Confirming;
            return Poll::Pending;
        }
        let link = &self.permit.link;
        let Some(request) = &self.request else {
            let stopped = service.has_work_to_stop(thread)
                || !self.target.queue.is_empty()
                || !self.target.children.is_empty()
                || !self.target.waits.is_empty();
            let previous = service
                .recorded()
                .latest_turn(thread)
                .map_err(|_| stale())?
                .map(|(_, state, _)| state);
            let mut outcome = service.handle_stop(thread, None, log);
            effects.broadcasts.append(&mut outcome.broadcasts);
            if outcome
                .reply
                .as_ref()
                .is_none_or(|reply| reply.refusal_message().is_some())
            {
                return Poll::Ready(Err(outcome));
            }
            let state = if service.has_work_to_stop(thread) {
                "stopping"
            } else if stopped {
                "stopped"
            } else {
                previous.as_ref().map_or("idle", TurnState::as_str)
            };
            let value = json!({"thread_id":thread,"link":link,"stopped":stopped,"state":state});
            return Poll::Ready(Ok(Some(mcp_result(true, value.to_string(), None))));
        };
        if self.delivery == Delivery::Restart
            && let Some(turn) = self.target.meta.working_turn
        {
            effects.broadcasts.extend(service.stop_for_restart(thread, turn, log));
            self.stage = Stage::Restarting;
            return Poll::Pending;
        }
        let client = SendClient {
            peer_id: peer,
            caller: SendCaller::Action {
                steer_only: self.delivery == Delivery::Steer,
                deadline: self.deadline,
            },
            from_surface: false,
        };
        let mut outcome = service.send_to_thread(client, request, self.delivery, &self.permit, &self.target.meta, log);
        effects.broadcasts.append(&mut outcome.broadcasts);
        if let Some(turn) = outcome.reply.as_ref().and_then(ReplyFrame::sent_turn) {
            self.stage = Stage::Starting(turn);
            return Poll::Pending;
        }
        Poll::Ready(Ok(outcome.reply.map(|reply| self.permit.receipt(&reply))))
    }

    fn wait(&self, service: &Service) -> Duration {
        let limit = self.deadline.saturating_duration_since(Instant::now());
        let immediate = match &self.stage {
            Stage::Checking(check) => return check.wait(service).unwrap_or(limit).min(limit),
            Stage::ExpiringCheck {
                folders,
                retry_at,
                expires,
            } => {
                let remaining = expires.saturating_duration_since(Instant::now());
                return if folders.as_ref().is_some_and(|check| check.get().is_some()) {
                    Duration::ZERO
                } else if folders.is_none() {
                    if service.has_scope_check_room() {
                        Duration::ZERO
                    } else {
                        retry_at
                            .map_or(Duration::ZERO, |at| at.saturating_duration_since(Instant::now()))
                            .min(remaining)
                    }
                } else {
                    remaining
                };
            }
            Stage::Starting(turn) => service.action_prompt_sent(&self.permit.target, *turn).is_ready(),
            Stage::Restarting => {
                service.recorded().working_turn_number(&self.permit.target) != self.target.meta.working_turn
                    && !service.recorded().has_work_beside_a_turn(&self.permit.target)
            }
            Stage::Catalog | Stage::Confirming => false,
        };
        if immediate { Duration::ZERO } else { limit }
    }
}

impl Service {
    fn thread_action_slots(&self) -> impl Iterator<Item = Option<u64>> + '_ {
        self.mcp.actions.keys().copied().map(Some).chain(
            self.turns
                .pending_steers()
                .filter(|pending| matches!(pending.caller, SendCaller::Action { .. }))
                .map(|pending| pending.peer_id),
        )
    }

    pub(super) fn pending_thread_calls(&self) -> impl Iterator<Item = u64> + '_ {
        self.thread_action_slots().flatten()
    }

    pub(super) fn thread_action(&mut self, peer: u64, owner: &str, call: &McpCall<'_>) -> RequestOutcome {
        if self.thread_action_slots().count() >= 16
            || self.pending_thread_calls().any(|other| other == peer)
            || self.mcp.launches.contains_key(&peer)
            || self.mcp.confirmations.contains_key(&peer)
        {
            return RequestOutcome {
                reply: Some(mcp_result(
                    false,
                    "Thread actions are busy. Try again shortly.".into(),
                    None,
                )),
                ..Default::default()
            };
        }
        match Action::start(self, owner, call) {
            Ok(Started::Action(action)) => {
                self.mcp.actions.insert(peer, *action);
                RequestOutcome::default()
            }
            Ok(Started::Settled(reply)) => RequestOutcome {
                reply: Some(reply),
                ..Default::default()
            },
            Err(mut outcome) => {
                outcome.reply = outcome.reply.as_ref().map(failure);
                outcome
            }
        }
    }

    fn sent_to_parent(&self, side: &str, turn: u64, args: &ThreadAction) -> Result<Option<ReplyFrame>, RequestOutcome> {
        let parent = args.thread_id.as_str();
        let text = args.message.as_deref().unwrap_or_default();
        if self
            .mcp
            .actions
            .values()
            .any(|action| action.permit.owner == side && action.permit.message.as_deref() == Some(text))
        {
            return Err(error_outcome(
                ErrorCode::Working,
                "This message is already on its way. Wait for its answer.",
            ));
        }
        let failed = |err: String| error_outcome(ErrorCode::StorageError, &err);
        let Some(prior) = self
            .recorded()
            .prior_side_message(side, turn, parent, text)
            .map_err(failed)?
        else {
            return Ok(None);
        };
        let title = self.recorded().title(parent).map_err(failed)?.unwrap_or_default().0;
        let note = match (prior.state.as_str(), &prior.queued) {
            ("queued" | "going", Some(_)) => {
                "This message already waits behind the parent’s turn. It was not sent again."
            }
            ("steering" | "confirming" | "uncertain", Some(_)) => {
                "The parent may already have this message. It was not sent again. Check the parent with read_thread."
            }
            ("failed" | "interrupted", None) => {
                "The parent already got this message, but its turn did not finish. It was not sent again. The person can send it again in the parent."
            }
            _ => "The parent already has this message. It was not sent again.",
        };
        let value = json!({
            "thread_id": parent, "link": thread_link(parent, &title), "delivered": "already",
            "turn": prior.turn, "queued_id": prior.queued, "state": prior.state, "note": note
        });
        Ok(Some(mcp_result(true, value.to_string(), None)))
    }

    pub(super) fn answer_thread_action(&mut self, peer: u64, accepted: bool) -> Option<Vec<Broadcast>> {
        let action = self.mcp.actions.get_mut(&peer).filter(|action| action.confirming())?;
        if accepted {
            action.approved = true;
            action.stage = Stage::Checking(PermissionCheck::default());
        } else {
            self.mcp.actions.remove(&peer);
            self.reply_later(PeerReply {
                peer_id: peer,
                message: mcp_result(false, "The action was declined.".into(), None),
                subscribe: None,
            });
        }
        Some(Vec::new())
    }

    pub(in super::super) fn cancel_thread_actions(&mut self, log: &mut Log) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        for (peer_id, mut action) in std::mem::take(&mut self.mcp.actions) {
            action.cancel_check(self);
            if action.confirming() {
                broadcasts
                    .extend(self.withdraw_requests(|waiting| waiting.target == RequestTarget::Bridge(peer_id), log));
            }
            if action.choice.is_some() {
                self.cancel_catalog_lookup(peer_id);
            }
            self.reply_later(PeerReply {
                peer_id,
                message: mcp_result(false, "The action was stopped.".into(), None),
                subscribe: None,
            });
        }
        broadcasts
    }

    pub(in super::super) fn next_thread_action(&self) -> Option<Duration> {
        self.mcp.actions.values().map(|action| action.wait(self)).min()
    }

    /// Reports whether `peer`'s pending thread action is waiting on an instance probe.
    #[cfg(any(test, feature = "test-support"))]
    pub fn thread_action_waiting_for_instances_for_test(&self, peer: u64) -> bool {
        self.mcp
            .actions
            .get(&peer)
            .is_some_and(|action| action.waiting_for_instances(self))
    }

    /// Expires `peer`'s pending thread action deadline immediately.
    #[cfg(any(test, feature = "test-support"))]
    pub fn expire_thread_action_for_test(&mut self, peer: u64) -> bool {
        let Some(action) = self.mcp.actions.get_mut(&peer) else {
            return false;
        };
        action.deadline = Instant::now();
        true
    }

    pub(in super::super) fn advance_thread_actions(&mut self, effects: &mut Effects, log: &mut Log) {
        for (peer, mut action) in std::mem::take(&mut self.mcp.actions) {
            let reply = match action.advance(self, peer, effects, log) {
                Poll::Pending => {
                    self.mcp.actions.insert(peer, action);
                    continue;
                }
                Poll::Ready(Ok(reply)) => {
                    action.cancel_check(self);
                    reply
                }
                Poll::Ready(Err(err)) => {
                    action.cancel_check(self);
                    if action.confirming() {
                        effects.broadcasts.extend(
                            self.withdraw_requests(|waiting| waiting.target == RequestTarget::Bridge(peer), log),
                        );
                    }
                    err.reply.as_ref().map(failure)
                }
            };
            if action.choice.is_some() {
                self.cancel_catalog_lookup(peer);
            }
            if let Some(message) = reply {
                effects.replies.push(PeerReply {
                    peer_id: peer,
                    message,
                    subscribe: None,
                });
            }
        }
    }
}

impl super::McpTools {
    pub(in super::super) fn awaiting_prompt(&self, peer: u64, thread: &str, turn: u64) -> bool {
        self.actions.get(&peer).is_some_and(|action| {
            action.deadline > Instant::now()
                && action.permit.target == thread
                && matches!(action.stage, Stage::Starting(n) if n == turn)
        })
    }
}
