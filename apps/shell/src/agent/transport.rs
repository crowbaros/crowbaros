// SPDX-License-Identifier: MIT
//! Lever Unix-socket transport adapter: handshake, bootstrap, reconnect backoff,
//! command writer, and runtime-directory persistence for active thread & picks.

mod drafts;
mod images;
mod project_actions;
pub(crate) use project_actions::ProjectActions;
#[cfg(test)]
pub(crate) use project_actions::tests::{check_then_lose_review, project_service, serve_actions};

use crate::agent::controller::{AgentController, DraftArchive};
use crowbar_ipc::frames::{FrameError, FramedStream, encode_frame};
use crowbar_protocol::lever::{ClientRequest, LEVER_SOCKET_ENV, Reply, ServerMessage, read_reply};
use drafts::DraftWriter;
pub(crate) use drafts::random_key;
use images::OriginalFile;
#[cfg(test)]
pub(super) use images::viewed_reads;
use project_actions::{CopyControl, IntegrationControl, LaunchControl};
use std::{
    collections::HashMap,
    io::{self, ErrorKind, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use super::types::{
    AgentCommand, AgentEvent, CatalogScope, DISCONNECTED, DelegateTargetsKey, ErrorCode, ResumedThread, StatusInfo,
    ThreadSource, calm_turn_error,
};
use super::wire::{
    MAX_FRAME, SURFACE_VERSION, agent_event_of_event, agent_event_of_reply, decode_server_message,
    frame_error_to_anyhow, read_agent_event, resumed_from_wire, status_from_wire,
};
use crate::channel::Sender;

const INITIAL_BACKOFF: Duration = Duration::from_millis(200);
const MAX_BACKOFF: Duration = Duration::from_secs(5);
/// Deadline for handshake + initial `status` / `list` / `resume` before
/// reporting `Connected` to the drawer.
pub(super) const INIT_DEADLINE: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub(crate) struct CommandSender {
    pub(crate) projects: ProjectActions,
    tx: mpsc::Sender<AgentCommand>,
    drafts: Option<DraftWriter>,
}

impl CommandSender {
    pub(crate) fn save_drafts(&self, drafts: Arc<DraftArchive>) {
        if let Some(writer) = &self.drafts {
            writer.queue(drafts);
        }
    }

    pub(crate) fn flush_drafts(&self) {
        if let Some(writer) = &self.drafts {
            writer.flush();
        }
    }

    pub(crate) fn dispatch(&self, command: AgentCommand) {
        let _ = self.tx.send(command);
    }

    #[cfg(any(test, feature = "gallery"))]
    pub(crate) fn capture_commands() -> (Self, mpsc::Receiver<AgentCommand>) {
        let (tx, rx) = mpsc::channel();
        (
            Self {
                tx,
                drafts: None,
                projects: ProjectActions::new(Path::new("/dev/null")),
            },
            rx,
        )
    }

    #[cfg(test)]
    pub(crate) fn select(&self, thread: Option<String>) {
        self.dispatch(AgentCommand::Select { thread });
    }

    #[cfg(test)]
    pub(crate) fn send_message(&self, thread: Option<String>, text: String, mode: Option<String>) {
        self.dispatch(AgentCommand::Send {
            secrets: Default::default(),
            goal: None,
            conversation: None,
            expected_mode: None,
            draft_key: None,
            request: None,
            project: None,
            workspace: None,
            thread,
            instance: None,
            text,
            has_quotes: false,
            mode,
            model: None,
            effort: None,
            switches: Default::default(),
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
        });
    }

    #[cfg(test)]
    pub(crate) fn stop_turn(&self, thread: String, turn: Option<u64>) {
        self.dispatch(AgentCommand::Stop { thread, turn });
    }
}

fn default_thread_state_path() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(|dir| PathBuf::from(dir).join("crowbaros-shell").join("active-thread"))
}

pub(super) fn load_saved_thread(path: Option<&Path>) -> Option<String> {
    let path = path?;
    let bytes = crowbar_fs::read_regular_bounded(path, 4096).ok()?;
    let raw = String::from_utf8(bytes).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub(super) fn save_active_thread(path: Option<&Path>, thread: Option<&str>) {
    let Some(path) = path else {
        return;
    };
    match thread {
        Some(tid) if !tid.trim().is_empty() => {
            let _ = crowbar_fs::write_private_atomic(path, format!("{tid}\n").as_bytes());
        }
        _ => {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn is_routine_connect_error(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| matches!(io.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused))
    })
}

/// Starts the background client for `CROWBAR_LEVER_SOCKET`, if configured.
pub(crate) fn start_from_env(events: Sender<AgentEvent>) -> (AgentController, Option<CommandSender>) {
    let Some(path) = std::env::var_os(LEVER_SOCKET_ENV).map(PathBuf::from) else {
        return (AgentController::new(false), None);
    };
    let (writer, drafts, seed) = DraftWriter::start(events.clone());
    let mut tx = start_with_stream_clone(
        path,
        events,
        INIT_DEADLINE,
        default_thread_state_path(),
        Some(&drafts),
        UnixStream::try_clone,
    );
    tx.drafts = Some(writer);
    (AgentController::restore(drafts, seed), Some(tx))
}

/// Starts the background client for a specific surface socket path.
#[cfg(test)]
pub(super) fn start(path: PathBuf, events: Sender<AgentEvent>) -> CommandSender {
    start_with_options(path, events, INIT_DEADLINE, None)
}

#[cfg(test)]
pub(super) fn start_with_options(
    path: PathBuf,
    events: Sender<AgentEvent>,
    init_deadline: Duration,
    state_path: Option<PathBuf>,
) -> CommandSender {
    start_with_stream_clone(path, events, init_deadline, state_path, None, UnixStream::try_clone)
}

#[derive(Default)]
struct CatalogLookup {
    scope: CatalogScope,
    peer: Option<UnixStream>,
}

impl CatalogLookup {
    fn select(&mut self, scope: &CatalogScope) {
        if self.scope != *scope {
            if let Some(peer) = self.peer.take() {
                let _ = peer.shutdown(std::net::Shutdown::Both);
            }
            self.scope.clone_from(scope);
        }
    }
}

fn catalog_reply(
    path: &Path,
    request: &ClientRequest,
    scope: &CatalogScope,
    active: &Mutex<CatalogLookup>,
) -> Option<AgentEvent> {
    let deadline = Instant::now() + Duration::from_secs(30);
    let peer = UnixStream::connect(path).ok()?;
    {
        let mut lookup = active.lock().ok()?;
        if lookup.scope != *scope {
            return None;
        }
        lookup.peer = Some(peer.try_clone().ok()?);
    }
    let mut stream = FramedStream::from_stream(peer, MAX_FRAME);
    stream.handshake_before(SURFACE_VERSION, deadline).ok()?;
    stream.write_frame_before(request, deadline).ok()?;
    let reply = read_reply(
        &mut stream,
        |stream| read_message_before(stream, deadline),
        |_, _| Ok(()),
    )
    .ok()?;
    match (request, &reply) {
        (ClientRequest::Models { instance, .. }, Reply::Models { offer, .. })
            if instance.is_none() || instance == &offer.instance => {}
        (
            ClientRequest::Efforts { instance, model, .. },
            Reply::Efforts {
                instance: source,
                model: offered,
                ..
            },
        ) if model == offered && (instance.is_none() || instance == source) => {}
        (_, Reply::Error { .. }) => {}
        _ => return None,
    }
    agent_event_of_reply(reply)
}

fn catalog_requests(path: PathBuf, events: Sender<AgentEvent>) -> impl Fn(CatalogScope, ClientRequest) {
    let (tx, rx) = mpsc::channel::<(CatalogScope, ClientRequest)>();
    let lookup = Arc::new(Mutex::new(CatalogLookup::default()));
    let active = lookup.clone();
    std::thread::spawn(move || {
        for (scope, request) in rx {
            if !active.lock().is_ok_and(|lookup| lookup.scope == scope) {
                continue;
            }
            let instance = match &request {
                ClientRequest::Models { instance, .. } | ClientRequest::Efforts { instance, .. } => instance.clone(),
                _ => continue,
            };
            let reply = catalog_reply(&path, &request, &scope, &active).unwrap_or_else(|| AgentEvent::Error {
                code: DISCONNECTED.into(),
                message: if scope.cwd.is_some() {
                    "Could not check choices for this folder. Try again."
                } else {
                    "Could not check what this harness offers. Try again."
                }
                .into(),
                request: None,
            });
            {
                let Ok(mut lookup) = active.lock() else { break };
                lookup.peer = None;
                if lookup.scope != scope {
                    continue;
                }
            }
            if events
                .send(AgentEvent::Catalog {
                    scope,
                    instance,
                    reply: Box::new(reply),
                })
                .is_err()
            {
                break;
            }
        }
    });
    move |scope, request| {
        if let Ok(mut lookup) = lookup.lock() {
            lookup.select(&scope);
        }
        let _ = tx.send((scope, request));
    }
}

#[derive(Default)]
struct DelegateTargetsLookup {
    key: DelegateTargetsKey,
    peer: Option<UnixStream>,
}

impl DelegateTargetsLookup {
    fn select(&mut self, key: &DelegateTargetsKey) {
        if self.key != *key {
            if let Some(peer) = self.peer.take() {
                let _ = peer.shutdown(std::net::Shutdown::Both);
            }
            self.key.clone_from(key);
        }
    }
}

fn delegate_targets_reply(
    path: &Path,
    request: &ClientRequest,
    key: &DelegateTargetsKey,
    active: &Mutex<DelegateTargetsLookup>,
) -> Option<AgentEvent> {
    let deadline = Instant::now() + Duration::from_secs(30);
    let peer = UnixStream::connect(path).ok()?;
    {
        let mut lookup = active.lock().ok()?;
        if lookup.key != *key {
            return None;
        }
        lookup.peer = Some(peer.try_clone().ok()?);
    }
    let mut stream = FramedStream::from_stream(peer, MAX_FRAME);
    stream.handshake_before(SURFACE_VERSION, deadline).ok()?;
    stream.write_frame_before(request, deadline).ok()?;
    let reply = read_reply(
        &mut stream,
        |stream| read_message_before(stream, deadline),
        |_, _| Ok(()),
    )
    .ok()?;
    match reply {
        Reply::DelegateTargets {
            saved,
            parent_mode,
            capacity,
            targets,
            ..
        } => Some(AgentEvent::DelegateTargets {
            saved,
            parent_mode,
            capacity,
            key: key.clone(),
            targets,
        }),
        Reply::Error { message, .. } => Some(AgentEvent::DelegateTargetsError {
            key: key.clone(),
            message,
        }),
        _ => None,
    }
}

fn delegate_targets_requests(path: PathBuf, events: Sender<AgentEvent>) -> impl Fn(DelegateTargetsKey, ClientRequest) {
    let (tx, rx) = mpsc::channel::<(DelegateTargetsKey, ClientRequest)>();
    let lookup = Arc::new(Mutex::new(DelegateTargetsLookup::default()));
    let active = lookup.clone();
    std::thread::spawn(move || {
        for (key, request) in rx {
            if !active.lock().is_ok_and(|lookup| lookup.key == key) {
                continue;
            }
            let Some(event) = delegate_targets_reply(&path, &request, &key, &active) else {
                if let Ok(mut lookup) = active.lock() {
                    lookup.peer = None;
                }
                continue;
            };
            {
                let Ok(mut lookup) = active.lock() else { break };
                lookup.peer = None;
                if lookup.key != key {
                    continue;
                }
            }
            if events.send(event).is_err() {
                break;
            }
        }
    });
    move |key, request| {
        if let Ok(mut lookup) = lookup.lock() {
            lookup.select(&key);
        }
        let _ = tx.send((key, request));
    }
}

fn subagent_reply(path: &Path, request: &ClientRequest) -> Option<Reply> {
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut stream = FramedStream::connect_before(path, MAX_FRAME, deadline).ok()?;
    stream.handshake_before(SURFACE_VERSION, deadline).ok()?;
    stream.write_frame_before(request, deadline).ok()?;
    read_reply(
        &mut stream,
        |stream| read_message_before(stream, deadline),
        |_, _| Ok(()),
    )
    .ok()
}

pub(super) fn start_with_stream_clone(
    path: PathBuf,
    events: Sender<AgentEvent>,
    init_deadline: Duration,
    state_path: Option<PathBuf>,
    drafts: Option<&DraftArchive>,
    mut clone_stream: impl FnMut(&UnixStream) -> io::Result<UnixStream> + Send + 'static,
) -> CommandSender {
    let (cmd_tx, cmd_rx) = mpsc::channel::<AgentCommand>();
    let writer: Arc<Mutex<Option<UnixStream>>> = Arc::new(Mutex::new(None));
    let prefer_draft = drafts.is_some_and(|d| d.active.is_some() || d.listed);
    let initial_thread = if prefer_draft {
        None
    } else if let Some(selection) = drafts.and_then(|d| d.history.selected.as_ref())
        && let Some(id) = selection.thread()
    {
        Some(ThreadSource::for_thread(
            id.to_owned(),
            selection.conversation().map(str::to_owned),
        ))
    } else {
        load_saved_thread(state_path.as_deref()).map(ThreadSource::Conversation)
    };
    let active_thread = Arc::new(Mutex::new(initial_thread));

    let projects = ProjectActions::new(&path);
    let launch_projects = projects.clone();
    let catalog = catalog_requests(path.clone(), events.clone());
    let delegate_targets = delegate_targets_requests(path.clone(), events.clone());
    let open_original = images::launches(path.clone(), events.clone());
    let read_viewed_image = images::viewed_reads(path.clone(), events.clone(), images::VIEWED_IMAGE_DEADLINE);
    let control_path = path.clone();
    let writer_for_cmds = writer.clone();
    let events_for_cmds = events.clone();
    let active_for_cmds = active_thread.clone();
    let path_for_cmds = state_path.clone();
    std::thread::spawn(move || {
        let mut launch = Arc::new(LaunchControl::default());
        let mut integrations: HashMap<String, std::sync::Weak<IntegrationControl>> = HashMap::new();
        let mut copies: HashMap<String, Arc<CopyControl>> = HashMap::new();
        for cmd in cmd_rx {
            let selection = match &cmd {
                AgentCommand::Select { thread } => Some(thread.clone().map(ThreadSource::Conversation)),
                AgentCommand::SelectConversation { thread, project } => Some(Some(ThreadSource::Project {
                    thread: thread.clone(),
                    project: project.clone(),
                })),
                AgentCommand::RememberThread(source) => Some(Some(source.clone())),
                _ => None,
            };
            if let Some(source) = selection
                && let Ok(mut active) = active_for_cmds.lock()
            {
                *active = source;
                save_active_thread(path_for_cmds.as_deref(), active.as_ref().map(ThreadSource::thread));
            }
            let op = match &cmd {
                AgentCommand::Fork(_) => "fork-thread",
                AgentCommand::PairedThreads { .. } => "paired-threads",
                AgentCommand::PairedGoal { .. } | AgentCommand::LinkedProject { .. } => "linked-project",
                AgentCommand::Launch(_) => "launch-thread",
                AgentCommand::Integrate { .. } | AgentCommand::CancelIntegration(_) => "integrate-copies",
                AgentCommand::ManageCopies {
                    confirmation: Some(_), ..
                } => "remove-copies",
                AgentCommand::ManageCopies { .. } => "review-copies",
                AgentCommand::Versions { .. } => "versions",
                AgentCommand::ProjectCopies(_) | AgentCommand::FindCopy { .. } => "project-copies",
                AgentCommand::CreateProjectCopy(_) => "create-project-copy",
                AgentCommand::CancelProjectCopy(_) => "cancel-project-copy",
                AgentCommand::CheckWorkFolder(_) => "check-work-folder",
                AgentCommand::ChooseForkCopy(_) => "choose-fork-copy",
                AgentCommand::Select { .. }
                | AgentCommand::SelectConversation { .. }
                | AgentCommand::LoadHistory(_) => "resume",
                AgentCommand::ResolveDraft { .. } => "resolve-draft",
                AgentCommand::RememberThread(_) => continue,
                AgentCommand::InspectActivity { .. } => "inspect-activity",
                AgentCommand::SearchHistory(_) => "search-history",
                AgentCommand::OpenHistory { .. } => "open-history",
                AgentCommand::OpenRequest(_) => "open-request",
                AgentCommand::OpenDecision(_) => "open-decision",
                AgentCommand::OpenGeneratedImage { .. } => "open-generated-image",
                AgentCommand::OpenViewedImage { .. } => "open-viewed-image",
                AgentCommand::OpenVideo { .. } => "open-video",
                AgentCommand::ReadViewedImage(_) => "read-viewed-image",
                AgentCommand::EarlierTurns { .. } => "read-turns",
                AgentCommand::SideParent { .. } => "side-parent",
                AgentCommand::PromoteSide { .. } => "promote-side",
                AgentCommand::TaskParent { .. } => "task-parent",
                AgentCommand::RecoverTasks(_) => "recover-tasks",
                AgentCommand::Promote { .. } => "promote",
                AgentCommand::TaskEvidence { .. } => "task-evidence",
                AgentCommand::Guidance { .. } => "guidance",
                AgentCommand::ReviewFiles { .. } => "review-files",
                AgentCommand::ReadChanges { .. } => "read-changes",
                AgentCommand::ReadMessage { .. }
                | AgentCommand::ReadAnswer { .. }
                | AgentCommand::ReadThought { .. }
                | AgentCommand::ReadAct { .. } => "read-text",
                AgentCommand::Lifecycle { .. } | AgentCommand::DeleteMovedArchive(_) => "lifecycle",
                AgentCommand::AnswerClosing { .. } => "answer-closing",
                AgentCommand::Rename { .. } => "rename",
                AgentCommand::RegenerateTitle { .. } => "regenerate-title",
                AgentCommand::MarkUnread { .. } => "mark-unread",
                AgentCommand::DrawerThread(_) => "drawer-thread",
                AgentCommand::Transcript { .. } => "transcript",
                AgentCommand::OpenProject { .. } => "open-project",
                AgentCommand::RemoveProject(_) => "remove-project",
                AgentCommand::PreviewProjectArchive { .. } => "preview-project-archive",
                AgentCommand::ArchiveProject { .. } => "archive-project",
                AgentCommand::RestoreProject { .. } => "restore-project",
                AgentCommand::FinishThread { .. } => "finish-thread",
                AgentCommand::RestoreThread(_) => "lifecycle",
                AgentCommand::UpdateProject(_) => "update-project",
                AgentCommand::ProjectGoals(_) => "project-goals",
                AgentCommand::OpenGoalSource(_) => "open-goal-source",
                AgentCommand::ChangeGoal(_) => "change-goal",
                AgentCommand::Notes(_) => "notes",
                AgentCommand::AddProjectFolder { .. } => "add-project-folder",
                AgentCommand::MoveToProject(_) => "move-to-project",
                AgentCommand::RecoverProjectFolder(_) => "recover-project-folder",
                AgentCommand::ChooseProject { .. } => "choose-project",
                AgentCommand::MakeProject { .. } => "make-project",
                AgentCommand::ListDirs { .. } => "list-dirs",
                AgentCommand::Send { .. }
                | AgentCommand::Retry { .. }
                | AgentCommand::AskSide(_)
                | AgentCommand::Recheck { .. } => "send",
                AgentCommand::ReadAttachment { .. } => "read-attachment",
                AgentCommand::SetModel { .. } => "set-model",
                AgentCommand::SetEffort { .. } => "set-effort",
                AgentCommand::SetSwitch { .. } => "set-switch",
                AgentCommand::FetchEfforts { .. } => "efforts",
                AgentCommand::FetchCommands { .. } => "commands",
                AgentCommand::FetchDelegateTargets { .. } => "delegate-targets",
                AgentCommand::ControlSubagent { .. } => "control-subagent",
                AgentCommand::Stop { .. }
                | AgentCommand::StopCommand { .. }
                | AgentCommand::StopGroup { .. }
                | AgentCommand::WithdrawTask { .. } => "stop",
                AgentCommand::GroupActivity { action, .. } => match action {
                    crowbar_protocol::lever::GroupAction::Pause => "pause-group",
                    crowbar_protocol::lever::GroupAction::Resume => "resume-group",
                },
                AgentCommand::StopAll => "stop-all",
                AgentCommand::Answer { .. } | AgentCommand::AnswerQuestion { .. } => "answer",
                AgentCommand::AnswerSecret { .. } => "answer-secret",
                AgentCommand::AnswerShare { .. } => "answer-share",
                AgentCommand::Unqueue { .. } => "unqueue",
                AgentCommand::SetMode { .. } => "set-mode",
                AgentCommand::RememberMode { .. } => "remember-mode",
                AgentCommand::SetDefaultMode { .. } => "set-default-mode",
                AgentCommand::SetLastPick { .. } => "set-last-pick",
                AgentCommand::SetFreeModels { .. } => "set-free-models",
                AgentCommand::FetchInstances => "instances",
                AgentCommand::FetchModes { .. } => "models",
                AgentCommand::RefreshStatus => "status",
                AgentCommand::EndWait { .. } => "end-wait",
                AgentCommand::Notified { .. } => "notified",
            };
            let request = match cmd {
                AgentCommand::Fork(request) => ClientRequest::ForkThread(request),
                AgentCommand::PairedThreads { serial, job } => {
                    let projects = launch_projects.clone();
                    let events = events_for_cmds.clone();
                    std::thread::spawn(move || {
                        let outcome = projects.paired(*job);
                        let _ = events.send(AgentEvent::PairedThreads { serial, outcome });
                    });
                    continue;
                }
                AgentCommand::PairedGoal {
                    serial,
                    request,
                    send_to,
                } => {
                    let projects = launch_projects.clone();
                    let events = events_for_cmds.clone();
                    std::thread::spawn(move || {
                        let result = projects.paired_goal(*request, send_to);
                        let event = crate::agent::types::GoalsEvent::Paired { serial, result };
                        let _ = events.send(AgentEvent::Goals(event));
                    });
                    continue;
                }
                AgentCommand::LinkedProject { serial, request } => {
                    let projects = launch_projects.clone();
                    let events = events_for_cmds.clone();
                    std::thread::spawn(move || {
                        let outcome = projects.linked(request);
                        let _ = events.send(AgentEvent::LinkedProject { serial, outcome });
                    });
                    continue;
                }
                AgentCommand::Launch(request) => {
                    let Some(key) = request.request_id.clone() else {
                        continue;
                    };
                    let projects = launch_projects.clone();
                    let events = events_for_cmds.clone();
                    launch = Arc::new(LaunchControl::default());
                    let control = launch.clone();
                    std::thread::spawn(move || {
                        let outcome = projects.launch(*request, &control, &events);
                        let _ = events.send(AgentEvent::LaunchFinished { key, outcome });
                    });
                    continue;
                }
                AgentCommand::Integrate { key, request } => {
                    let projects = launch_projects.clone();
                    let events = events_for_cmds.clone();
                    let control = Arc::new(IntegrationControl::default());
                    integrations.retain(|_, control| control.strong_count() > 0);
                    integrations.insert(key.clone(), Arc::downgrade(&control));
                    std::thread::spawn(move || {
                        let result = projects.integrate(*request, &control);
                        let _ = events.send(AgentEvent::CopiesChecked { key, result });
                    });
                    continue;
                }
                AgentCommand::CancelIntegration(key) => {
                    if let Some(control) = integrations.remove(&key).and_then(|saved| saved.upgrade()) {
                        control.stop();
                    }
                    continue;
                }
                AgentCommand::ManageCopies {
                    key,
                    target,
                    confirmation,
                } => {
                    let projects = launch_projects.clone();
                    let events = events_for_cmds.clone();
                    std::thread::spawn(move || {
                        let result = projects.manage_copies(target, confirmation);
                        let _ = events.send(AgentEvent::CopiesChecked { key, result });
                    });
                    continue;
                }
                AgentCommand::Versions { key, request } => {
                    let projects = launch_projects.clone();
                    let events = events_for_cmds.clone();
                    std::thread::spawn(move || {
                        let result = projects.versions(request);
                        let _ = events.send(AgentEvent::CopiesChecked { key, result });
                    });
                    continue;
                }
                AgentCommand::ProjectCopies(request) => ClientRequest::ProjectCopies(request),
                AgentCommand::FindCopy { project, copy } => {
                    let projects = launch_projects.clone();
                    let events = events_for_cmds.clone();
                    std::thread::spawn(move || {
                        if let Some(copy) = projects.find_copy(project, copy) {
                            let _ = events.send(AgentEvent::CopyFound(copy));
                        }
                    });
                    continue;
                }
                AgentCommand::CreateProjectCopy(request) => {
                    let projects = launch_projects.clone();
                    let events = events_for_cmds.clone();
                    let control = Arc::new(CopyControl::default());
                    copies.retain(|_, control| Arc::strong_count(control) > 1);
                    copies.insert(request.key.clone(), control.clone());
                    std::thread::spawn(move || {
                        let key = request.key.clone();
                        let made = projects.prepare_copy(request, &control);
                        let _ = events.send(AgentEvent::CopyFinished { key, made });
                    });
                    continue;
                }
                AgentCommand::CancelProjectCopy(request) => {
                    if let Some(control) = copies.get(&request.key).cloned() {
                        let projects = launch_projects.clone();
                        std::thread::spawn(move || projects.cancel_copy(request, &control));
                    }
                    continue;
                }
                AgentCommand::CheckWorkFolder(request) => {
                    let projects = launch_projects.clone();
                    let events = events_for_cmds.clone();
                    std::thread::spawn(move || {
                        let found = projects.work_folder(request.clone());
                        let _ = events.send(AgentEvent::WorkFolder { request, found });
                    });
                    continue;
                }
                AgentCommand::ChooseForkCopy(request) => ClientRequest::ChooseForkCopy(request),
                AgentCommand::EarlierTurns { thread, before } => ClientRequest::ReadTurns { thread, before },
                AgentCommand::SideParent { thread } => ClientRequest::SideParent { thread },
                AgentCommand::AskSide(request) => ClientRequest::AskSide(*request),
                AgentCommand::PromoteSide { thread, parent } => ClientRequest::PromoteSide { thread, parent },
                AgentCommand::TaskParent { thread } => ClientRequest::TaskParent { thread },
                AgentCommand::RecoverTasks(request) => ClientRequest::RecoverTasks(request),
                AgentCommand::Promote { thread, task } => ClientRequest::Promote { thread, task },
                AgentCommand::Recheck {
                    thread,
                    task,
                    text,
                    has_quotes,
                    request,
                } => ClientRequest::Recheck {
                    thread,
                    task,
                    text,
                    has_quotes,
                    request,
                },
                AgentCommand::TaskEvidence { thread } => ClientRequest::TaskEvidence { thread },
                AgentCommand::Guidance { thread } => {
                    ClientRequest::Guidance(crowbar_protocol::lever::GuidanceTarget::Thread(thread))
                }
                AgentCommand::ReviewFiles { serial, request } => {
                    let projects = launch_projects.clone();
                    let events = events_for_cmds.clone();
                    std::thread::spawn(move || {
                        let result = projects.review_files(*request);
                        let _ = events.send(AgentEvent::FilesReviewed { serial, result });
                    });
                    continue;
                }
                AgentCommand::ReadChanges { thread, turn, file } => ClientRequest::ReadChanges { thread, turn, file },
                AgentCommand::ReadMessage { thread, turn, offset } => ClientRequest::ReadText {
                    thread,
                    turn,
                    offset,
                    text: crowbar_protocol::lever::TurnText::Message,
                    act: None,
                    thought: None,
                    subagent: None,
                    index: None,
                },
                AgentCommand::ReadAnswer { thread, turn, offset } => ClientRequest::ReadText {
                    thread,
                    turn,
                    offset,
                    text: crowbar_protocol::lever::TurnText::Answer,
                    act: None,
                    thought: None,
                    subagent: None,
                    index: None,
                },
                AgentCommand::ReadThought {
                    thread,
                    turn,
                    thought,
                    offset,
                } => ClientRequest::ReadText {
                    thread,
                    turn,
                    offset,
                    text: crowbar_protocol::lever::TurnText::Thought,
                    act: None,
                    thought: Some(thought),
                    subagent: None,
                    index: None,
                },
                AgentCommand::ReadAct {
                    thread,
                    turn,
                    act,
                    subagent,
                    offset,
                } => ClientRequest::ReadText {
                    thread,
                    turn,
                    offset,
                    text: if subagent.is_some() {
                        crowbar_protocol::lever::TurnText::SubagentAct
                    } else {
                        crowbar_protocol::lever::TurnText::Act
                    },
                    act: Some(act),
                    thought: None,
                    subagent,
                    index: None,
                },
                AgentCommand::OpenGeneratedImage { request, started } => {
                    open_original(OriginalFile::Generated(request), started);
                    continue;
                }
                AgentCommand::OpenViewedImage { request, started } => {
                    open_original(OriginalFile::Viewed(request), started);
                    continue;
                }
                AgentCommand::OpenVideo { request, started } => {
                    open_original(OriginalFile::Video(request), started);
                    continue;
                }
                AgentCommand::ReadViewedImage(request) => {
                    read_viewed_image(request);
                    continue;
                }
                AgentCommand::InspectActivity { request, query } => ClientRequest::InspectActivity { request, query },
                AgentCommand::SearchHistory(query) => ClientRequest::SearchHistory(query),
                AgentCommand::OpenHistory { request, link } => ClientRequest::OpenHistory { request, link },
                AgentCommand::OpenRequest(link) => ClientRequest::OpenRequest { link },
                AgentCommand::OpenDecision(link) => ClientRequest::OpenDecision {
                    version: crowbar_protocol::lever::DECISION_VERSION,
                    link,
                },
                AgentCommand::RememberThread(_) | AgentCommand::Select { thread: None } => continue,
                AgentCommand::Select { thread: Some(thread) } | AgentCommand::LoadHistory(thread) => {
                    ClientRequest::Resume {
                        thread,
                        conversation: None,
                    }
                }
                AgentCommand::SelectConversation { thread, project } => ClientRequest::Resume {
                    thread,
                    conversation: Some(project),
                },
                AgentCommand::DeleteMovedArchive(thread) => ClientRequest::Delete {
                    thread,
                    reviewed_archive: true,
                },
                AgentCommand::Lifecycle { thread, delete } => {
                    if delete {
                        ClientRequest::Delete {
                            thread,
                            reviewed_archive: false,
                        }
                    } else {
                        ClientRequest::Archive { thread, archived: None }
                    }
                }
                AgentCommand::AnswerClosing { thread, revision, end } => {
                    ClientRequest::AnswerClosing { thread, revision, end }
                }
                AgentCommand::Rename { thread, title } => ClientRequest::Rename { thread, title },
                AgentCommand::RegenerateTitle { thread } => ClientRequest::RegenerateTitle { thread },
                AgentCommand::MarkUnread { thread, unread: true } => ClientRequest::MarkUnread { thread },
                AgentCommand::MarkUnread { thread, unread: false } => ClientRequest::Seen { thread },
                AgentCommand::DrawerThread(thread) => ClientRequest::DrawerThread { thread },
                AgentCommand::Transcript { thread } => ClientRequest::Transcript { thread },
                AgentCommand::OpenProject {
                    path,
                    create,
                    expected_identity,
                } => ClientRequest::OpenProject {
                    path,
                    create,
                    expected_identity,
                },
                AgentCommand::AddProjectFolder { project, path } => ClientRequest::AddProjectFolder { project, path },
                AgentCommand::MoveToProject(request) => ClientRequest::MoveToProject(request),
                AgentCommand::RecoverProjectFolder(request) => ClientRequest::RecoverProjectFolder(request),
                AgentCommand::ChooseProject { thread, project } => ClientRequest::ChooseProject { thread, project },
                AgentCommand::RemoveProject(project) => ClientRequest::RemoveProject { project },
                AgentCommand::PreviewProjectArchive { project, request } => ClientRequest::PreviewProjectArchive {
                    project,
                    request: Some(request),
                },
                AgentCommand::ArchiveProject {
                    project,
                    revision,
                    request,
                } => ClientRequest::ArchiveProject {
                    project,
                    revision,
                    request: Some(request),
                },
                AgentCommand::RestoreProject {
                    project,
                    archive,
                    request,
                } => ClientRequest::RestoreProject {
                    project,
                    archive,
                    request: Some(request),
                },
                AgentCommand::FinishThread {
                    thread,
                    turns,
                    finished,
                } => ClientRequest::FinishThread {
                    thread,
                    turns,
                    finished,
                },
                AgentCommand::RestoreThread(thread) => ClientRequest::Archive {
                    thread,
                    archived: Some(false),
                },
                AgentCommand::UpdateProject(change) => ClientRequest::UpdateProject(change),
                AgentCommand::ProjectGoals(query) => ClientRequest::ProjectGoals(query),
                AgentCommand::OpenGoalSource(query) => ClientRequest::OpenGoalSource(query),
                AgentCommand::ChangeGoal(change) => ClientRequest::ChangeGoal(change),
                AgentCommand::Notes(command) => command.into(),
                AgentCommand::MakeProject {
                    thread,
                    name,
                    place,
                    path,
                } => ClientRequest::MakeProject {
                    thread,
                    name,
                    place,
                    path,
                },
                AgentCommand::ListDirs { path, exact } => ClientRequest::ListDirs { path, exact },
                AgentCommand::ResolveDraft { key } => ClientRequest::ResolveDraft { key },
                AgentCommand::Retry {
                    conversation,
                    expected_mode,
                    workspace,
                    thread,
                    retry,
                    request,
                } => ClientRequest::Send {
                    secrets: Default::default(),
                    goal: None,
                    conversation,
                    expected_mode,
                    draft_key: None,
                    request,
                    expected_start: None,
                    thread: Some(thread),
                    retry: Some(retry),
                    project: None,
                    text: String::new(),
                    has_quotes: false,
                    cwd: None,
                    workspace: workspace.map(|place| place.workspace),
                    instance: None,
                    mode: None,
                    model: None,
                    effort: None,
                    switches: None,
                    shares: Vec::new(),
                    images: Vec::new(),
                    documents: Vec::new(),
                    delegate: None,
                },
                AgentCommand::Send {
                    goal,
                    conversation,
                    expected_mode,
                    draft_key,
                    request,
                    project,
                    workspace,
                    thread,
                    instance,
                    text,
                    has_quotes,
                    mode,
                    model,
                    effort,
                    switches,
                    shares,
                    images,
                    documents,
                    secrets,
                    delegate,
                } => ClientRequest::Send {
                    goal,
                    conversation,
                    expected_mode,
                    draft_key,
                    request,
                    expected_start: project.as_ref().map(|p| Box::new(p.start.clone())),
                    cwd: workspace
                        .as_ref()
                        .filter(|_| thread.is_none())
                        .map(|place| place.folder.clone())
                        .or_else(|| project.as_ref().map(|p| p.primary.clone())),
                    workspace: workspace.map(|place| place.workspace),
                    project: project.map(|p| p.id),
                    thread,
                    retry: None,
                    text,
                    has_quotes,
                    instance,
                    mode,
                    model,
                    effort,
                    switches,
                    shares,
                    images,
                    documents,
                    secrets,
                    delegate,
                },
                AgentCommand::ReadAttachment { thread, id } => ClientRequest::ReadAttachment { thread, id },
                AgentCommand::SetModel {
                    thread,
                    model,
                    instance,
                } => ClientRequest::SetModel {
                    thread,
                    model,
                    instance,
                },
                AgentCommand::SetEffort { thread, effort } => ClientRequest::SetEffort { thread, effort },
                AgentCommand::SetSwitch { thread, switch, on } => ClientRequest::SetSwitch { thread, switch, on },
                AgentCommand::FetchEfforts { instance, model, scope } => {
                    let request = ClientRequest::Efforts {
                        instance,
                        model,
                        cwd: scope.cwd.clone(),
                    };
                    catalog(scope, request);
                    continue;
                }
                AgentCommand::FetchCommands { thread, instance } => ClientRequest::Commands { thread, instance },
                AgentCommand::FetchDelegateTargets { key } => {
                    let threadless = key.thread.is_none();
                    let request = ClientRequest::DelegateTargets {
                        thread: key.thread.clone(),
                        project: threadless.then(|| key.project.clone()).flatten(),
                        cwd: threadless.then(|| key.cwd.clone()).flatten(),
                        parent_instance: threadless.then(|| key.parent_instance.clone()).flatten(),
                        parent_mode: threadless.then(|| key.parent_mode.clone()).flatten(),
                        instance: None,
                    };
                    delegate_targets(key, request);
                    continue;
                }
                AgentCommand::Answer {
                    thread,
                    request,
                    answer,
                } => ClientRequest::Answer {
                    thread,
                    request,
                    answer,
                    responses: None,
                },
                AgentCommand::AnswerQuestion {
                    thread,
                    request,
                    responses,
                } => ClientRequest::Answer {
                    thread,
                    request,
                    answer: "reply".into(),
                    responses: Some(responses),
                },
                AgentCommand::AnswerSecret {
                    thread,
                    request,
                    values,
                } => ClientRequest::AnswerSecret {
                    thread,
                    request,
                    values,
                },
                AgentCommand::AnswerShare {
                    thread,
                    request,
                    answer,
                } => ClientRequest::AnswerShare {
                    thread,
                    request,
                    answer,
                },
                AgentCommand::Unqueue { thread, queued } => ClientRequest::Unqueue { thread, queued },
                AgentCommand::SetMode { thread, mode } => ClientRequest::SetMode { thread, mode },
                AgentCommand::RememberMode {
                    instance,
                    cwd,
                    model,
                    mode,
                } => ClientRequest::RememberMode {
                    instance,
                    cwd,
                    model,
                    mode,
                },
                AgentCommand::SetDefaultMode { mode } => ClientRequest::SetDefaultMode { mode },
                AgentCommand::SetLastPick {
                    instance,
                    model,
                    effort,
                } => ClientRequest::SetLastPick {
                    last_pick: crowbar_protocol::lever::LastPick {
                        instance,
                        model,
                        effort,
                    },
                },
                AgentCommand::SetFreeModels { instance, enabled } => ClientRequest::SetFreeModels {
                    instance: Some(instance),
                    enabled,
                },
                AgentCommand::FetchInstances => ClientRequest::Instances,
                AgentCommand::FetchModes {
                    instance,
                    refresh,
                    scope,
                } => {
                    let include_hidden = scope
                        .hidden_project_model
                        .as_ref()
                        .is_some_and(|(id, _)| instance.as_ref() == Some(id));
                    let request = ClientRequest::Models {
                        instance,
                        cwd: scope.cwd.clone(),
                        refresh,
                        include_hidden,
                    };
                    catalog(scope, request);
                    continue;
                }
                AgentCommand::Stop { thread, turn } => ClientRequest::Stop { thread, turn },
                AgentCommand::ControlSubagent { target, text } => {
                    let message = text.is_some();
                    let path = control_path.clone();
                    let events = events_for_cmds.clone();
                    std::thread::spawn(move || {
                        let thread = target.thread.clone();
                        let subagent = target.id.clone();
                        let run = target.run;
                        let request = match text {
                            Some(text) => ClientRequest::SteerSubagent {
                                thread,
                                subagent,
                                run,
                                text,
                            },
                            None => ClientRequest::StopSubagent { thread, subagent, run },
                        };
                        let error = match subagent_reply(&path, &request) {
                            Some(Reply::Ok) => None,
                            Some(Reply::Error { message, .. }) => Some(message),
                            _ if message => Some(
                                "Delivery wasn’t confirmed. Check the subagent’s work before sending again.".into(),
                            ),
                            _ => Some("Couldn’t confirm Stop. Check this subagent’s status.".into()),
                        };
                        let _ = events.send(AgentEvent::SubagentControlled { target, message, error });
                    });
                    continue;
                }
                AgentCommand::StopCommand { thread, act } => ClientRequest::StopCommand { thread, act },
                AgentCommand::WithdrawTask { thread, task } => ClientRequest::WithdrawTask { thread, task },
                AgentCommand::StopGroup { thread, group } => ClientRequest::StopGroup { thread, group },
                AgentCommand::GroupActivity { thread, group, action } => action.request(thread, group),
                AgentCommand::StopAll => {
                    launch.stop();
                    ClientRequest::StopAll
                }
                AgentCommand::RefreshStatus => ClientRequest::Status,
                AgentCommand::EndWait { wait } => ClientRequest::EndWait { wait },
                AgentCommand::Notified { app } => ClientRequest::Notified { app },
            };
            let write_outcome = {
                let Ok(mut guard) = writer_for_cmds.lock() else {
                    break;
                };
                match guard.as_mut() {
                    Some(stream) => match request.write_to(stream) {
                        Ok(()) => Some(Ok(())),
                        Err(e) => {
                            log::warn!("Agent surface socket write failed: {e}");
                            if let Some(dead) = guard.take() {
                                let _ = dead.shutdown(std::net::Shutdown::Both);
                            }
                            Some(Err(e))
                        }
                    },
                    None => None,
                }
            };
            if !matches!(write_outcome, Some(Ok(()))) {
                if let ClientRequest::ReadChanges { thread, turn, file } = request {
                    let _ = events_for_cmds.send(AgentEvent::Changes {
                        thread,
                        turn,
                        file,
                        files: None,
                        diff: None,
                    });
                    continue;
                }
                let request_id = match request {
                    ClientRequest::PreviewProjectArchive { request, .. }
                    | ClientRequest::ArchiveProject { request, .. }
                    | ClientRequest::RestoreProject { request, .. } => request,
                    ClientRequest::ForkThread(request) => Some(request.key),
                    ClientRequest::RecoverTasks(request) => Some(request.group),
                    ClientRequest::AnswerShare { request, .. } | ClientRequest::AnswerSecret { request, .. } => {
                        Some(request)
                    }
                    ClientRequest::ResolveDraft { key } => Some(key),
                    ClientRequest::Send { draft_key, request, .. } => draft_key.or(request),
                    ClientRequest::AskSide(request) => Some(request.draft_key),
                    ClientRequest::Recheck { request, .. } => request,
                    ClientRequest::Resume { thread, .. } => Some(thread),
                    _ => None,
                };
                match op {
                    "lifecycle" | "answer-closing" | "make-project" | "list-dirs" | "rename" | "regenerate-title"
                    | "transcript" | "read-attachment" | "open-project" | "add-project-folder" | "choose-project"
                    | "update-project" | "remove-project" | "finish-thread" => {
                        let _ = events_for_cmds.send(AgentEvent::Error {
                            code: DISCONNECTED.into(),
                            message: "The Agent is not reachable right now.".into(),
                            request: None,
                        });
                    }
                    "stop" => {
                        let _ = events_for_cmds.send(AgentEvent::Error {
                            code: DISCONNECTED.into(),
                            message: "Could not send Stop — the Agent is not reachable right now.".into(),
                            request: None,
                        });
                    }
                    "send"
                    | "resume"
                    | "fork-thread"
                    | "preview-project-archive"
                    | "archive-project"
                    | "restore-project"
                    | "recover-tasks"
                    | "project-copies"
                    | "choose-fork-copy"
                    | "answer"
                    | "answer-secret"
                    | "answer-share"
                    | "set-mode"
                    | "remember-mode"
                    | "set-default-mode"
                    | "set-free-models"
                    | "models"
                    | "set-model"
                    | "set-effort"
                    | "set-switch"
                    | "efforts"
                    | "end-wait"
                    | "resolve-draft" => {
                        let _ = events_for_cmds.send(AgentEvent::Error {
                            code: DISCONNECTED.into(),
                            message: "The Agent is not reachable right now.".into(),
                            request: request_id,
                        });
                    }
                    _ => {}
                }
            }
        }
    });

    std::thread::spawn(move || {
        let mut backoff = INITIAL_BACKOFF;
        let mut skipped_resume: Option<(String, SkipResumeReason)> = None;
        let mut last_bootstrap_warn: Option<String> = None;
        let mut allow_list_fallback = !prefer_draft && active_thread.lock().ok().is_none_or(|g| g.is_none());
        loop {
            let existing_thread = active_thread.lock().ok().and_then(|g| g.clone());
            match connect_and_bootstrap(
                &path,
                existing_thread.as_ref(),
                allow_list_fallback,
                skipped_resume.as_ref().map(|(t, r)| (t.as_str(), *r)),
                init_deadline,
            ) {
                Ok(BootstrapResult {
                    mut stream,
                    status,
                    resumed,
                    preserved_thread,
                    resume_error,
                }) => {
                    backoff = INITIAL_BACKOFF;
                    last_bootstrap_warn = None;
                    let _ = stream.write_all(&encode_frame(&ClientRequest::List {
                        watch: true,
                        archived: false,
                    }));
                    let _ = stream.write_all(&encode_frame(&ClientRequest::Waits {
                        thread: None,
                        watch: true,
                    }));
                    let _ = stream.write_all(&encode_frame(&ClientRequest::Projects { watch: true }));
                    if matches!(skipped_resume, Some((_, SkipResumeReason::TimedOut))) {
                        skipped_resume = None;
                    }
                    let Ok(write_half) = clone_stream(&stream) else {
                        std::thread::sleep(backoff);
                        continue;
                    };
                    allow_list_fallback = false;
                    let mut retry_resume = preserved_thread.clone();
                    let mut resubscribing = None;
                    let _ = write_half.set_write_timeout(Some(Duration::from_secs(5)));
                    let current_tid = resumed
                        .as_ref()
                        .map(|r| r.thread.clone())
                        .or_else(|| preserved_thread.clone());
                    if let Ok(mut active) = active_thread.lock() {
                        if *active != existing_thread {
                            continue;
                        }
                        if active.as_ref().map(ThreadSource::thread) != current_tid.as_deref() {
                            *active = current_tid.clone().map(ThreadSource::Conversation);
                        }
                        save_active_thread(state_path.as_deref(), current_tid.as_deref());
                        if let Ok(mut guard) = writer.lock() {
                            *guard = Some(write_half);
                        }
                    }
                    log::info!("SHELL agent-socket connected=true");
                    if events
                        .send(AgentEvent::Connected {
                            status,
                            resumed,
                            preserved_thread,
                            resume_error,
                        })
                        .is_err()
                    {
                        break;
                    }
                    loop {
                        match read_agent_event(&mut stream) {
                            Ok(Some(mut event)) => {
                                if let AgentEvent::Resumed(r) = &event
                                    && resubscribing.as_deref() == Some(r.thread.as_str())
                                {
                                    resubscribing = None;
                                    event = AgentEvent::Recovered(r.clone());
                                }
                                match &event {
                                    AgentEvent::Sent { thread, .. } => {
                                        skipped_resume = None;
                                        if let Ok(mut guard) = active_thread.lock() {
                                            *guard = Some(ThreadSource::Conversation(thread.clone()));
                                        }
                                        save_active_thread(state_path.as_deref(), Some(thread.as_str()));
                                    }
                                    AgentEvent::Lifecycle { thread, .. } => {
                                        if let Ok(mut active) = active_thread.lock()
                                            && active.as_ref().map(ThreadSource::thread) == Some(thread)
                                        {
                                            *active = None;
                                            save_active_thread(state_path.as_deref(), None);
                                        }
                                    }
                                    AgentEvent::Recovered(r) | AgentEvent::Resumed(r) => {
                                        let Ok(active) = active_thread.lock() else {
                                            continue;
                                        };
                                        if active.as_ref().map(ThreadSource::thread) != Some(r.thread.as_str()) {
                                            continue;
                                        }
                                        skipped_resume = None;
                                    }
                                    AgentEvent::Error {
                                        code: ErrorCode::Working,
                                        ..
                                    } => {
                                        if let Some(thread) = retry_resume.take()
                                            && let Ok(active) = active_thread.lock()
                                            && let Some(source) = &*active
                                            && !matches!(source, ThreadSource::History(_))
                                            && source.thread() == thread
                                            && let Ok(mut guard) = writer.lock()
                                            && let Some(stream) = guard.as_mut()
                                        {
                                            if stream
                                                .write_all(&encode_frame(&ClientRequest::Resume {
                                                    thread: thread.clone(),
                                                    conversation: match source {
                                                        ThreadSource::Project { project, .. } => Some(project.clone()),
                                                        _ => None,
                                                    },
                                                }))
                                                .is_ok()
                                            {
                                                resubscribing = Some(thread);
                                            } else {
                                                let _ = stream.shutdown(std::net::Shutdown::Both);
                                            }
                                        }
                                    }
                                    AgentEvent::Error {
                                        code: ErrorCode::NoThread,
                                        request,
                                        ..
                                    } => {
                                        if let Ok(mut active) = active_thread.lock()
                                            && request
                                                .as_deref()
                                                .is_none_or(|id| active.as_ref().map(ThreadSource::thread) == Some(id))
                                        {
                                            *active = None;
                                            save_active_thread(state_path.as_deref(), None);
                                        }
                                    }
                                    AgentEvent::EndRefused { thread, code, .. } => {
                                        if let Ok(mut active) = active_thread.lock()
                                            && refusal_ends_open_thread(
                                                thread,
                                                code,
                                                active.as_ref().map(ThreadSource::thread),
                                            )
                                        {
                                            *active = None;
                                            save_active_thread(state_path.as_deref(), None);
                                        }
                                    }
                                    _ => {}
                                }
                                if events.send(event).is_err() {
                                    return;
                                }
                            }
                            Ok(None) => {}
                            Err(e) => {
                                log::info!("SHELL agent-socket connected=false reason={e}");
                                break;
                            }
                        }
                    }
                    if let Ok(mut guard) = writer.lock() {
                        *guard = None;
                    }
                    if events.send(AgentEvent::Disconnected).is_err() {
                        break;
                    }
                }
                Err(BootstrapError::ResumeFrameTooLong { thread, bytes }) => {
                    log::warn!(
                        "Agent thread {thread} resume reply exceeded {MAX_FRAME} bytes ({bytes} bytes); reconnecting without restoring its history"
                    );
                    skipped_resume = Some((thread, SkipResumeReason::TooLong));
                    if let Ok(mut guard) = active_thread.lock() {
                        *guard = None;
                    }
                    save_active_thread(state_path.as_deref(), None);
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                Err(BootstrapError::ResumeTimedOut { thread }) => {
                    log::warn!(
                        "Timed out restoring Agent thread {thread}; reconnecting while keeping thread selection"
                    );
                    skipped_resume = Some((thread, SkipResumeReason::TimedOut));
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                Err(BootstrapError::Fatal(err)) => {
                    if !is_routine_connect_error(&err) {
                        let msg = err.to_string();
                        if last_bootstrap_warn.as_deref() != Some(msg.as_str()) {
                            log::warn!("Agent surface bootstrap failed: {msg}");
                            last_bootstrap_warn = Some(msg);
                        }
                    }
                }
            }
            std::thread::sleep(backoff);
            backoff = (backoff * 2).min(MAX_BACKOFF);
        }
    });

    CommandSender {
        projects,
        tx: cmd_tx,
        drafts: None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SkipResumeReason {
    TooLong,
    TimedOut,
}

enum ResumeOutcome {
    Resumed(Box<ResumedThread>),
    NotFound,
    RecoverableError(String),
}

enum ResumeError {
    TooLong(usize),
    TimedOut,
    Fatal(anyhow::Error),
}

enum BootstrapError {
    ResumeFrameTooLong { thread: String, bytes: usize },
    ResumeTimedOut { thread: String },
    Fatal(anyhow::Error),
}

struct BootstrapResult {
    stream: UnixStream,
    status: StatusInfo,
    resumed: Option<Box<ResumedThread>>,
    preserved_thread: Option<String>,
    resume_error: Option<String>,
}

const PREVIOUS_THREAD_UNAVAILABLE: &str = "Could not load the previous thread right now. Try again in a moment.";

fn bootstrap_error_copy(code: &ErrorCode, message: &str) -> String {
    if *code == ErrorCode::StorageError {
        PREVIOUS_THREAD_UNAVAILABLE.into()
    } else {
        calm_turn_error(message)
    }
}

fn resume_thread_before(
    stream: &mut FramedStream,
    selection: &ThreadSource,
    deadline: Instant,
) -> Result<ResumeOutcome, ResumeError> {
    let thread_id = selection.thread();
    let mut request = match selection {
        ThreadSource::Conversation(thread) => ClientRequest::Resume {
            thread: thread.clone(),
            conversation: None,
        },
        ThreadSource::Project { thread, project } => ClientRequest::Resume {
            thread: thread.clone(),
            conversation: Some(project.clone()),
        },
        ThreadSource::History(link) => ClientRequest::OpenHistory {
            request: 0,
            link: link.clone(),
        },
        ThreadSource::Returned(_) => ClientRequest::List {
            watch: false,
            archived: false,
        },
    };
    loop {
        if let Err(e) = stream.write_frame_before(&request, deadline) {
            return Err(match e {
                FrameError::TimedOut => ResumeError::TimedOut,
                other => ResumeError::Fatal(frame_error_to_anyhow(other)),
            });
        }
        return match read_bootstrap_reply(stream, deadline) {
            Ok(Reply::List { threads }) if matches!(request, ClientRequest::List { .. }) => {
                let Some(row) = threads.into_iter().find(|row| row.thread == thread_id && !row.archived) else {
                    return Ok(ResumeOutcome::NotFound);
                };
                request = ClientRequest::OpenHistory {
                    request: 0,
                    link: crowbar_protocol::lever::HistoryLink {
                        thread: row.thread,
                        project: row.project,
                        point: None,
                        position: None,
                    },
                };
                continue;
            }
            Ok(Reply::HistorySource { request: 0, source, .. })
                if matches!(request, ClientRequest::OpenHistory { .. }) =>
            {
                Ok(match source {
                    Some(record) if record.thread == thread_id => {
                        ResumeOutcome::Resumed(Box::new(resumed_from_wire(*record)))
                    }
                    _ if matches!(selection, ThreadSource::Returned(_)) => {
                        ResumeOutcome::RecoverableError(PREVIOUS_THREAD_UNAVAILABLE.into())
                    }
                    _ => ResumeOutcome::NotFound,
                })
            }
            Ok(Reply::Resumed(r))
                if matches!(selection, ThreadSource::Conversation(_) | ThreadSource::Project { .. }) =>
            {
                Ok(ResumeOutcome::Resumed(Box::new(resumed_from_wire(*r))))
            }
            Ok(Reply::Error {
                code: ErrorCode::NoThread,
                thread: None,
                ..
            }) => Ok(ResumeOutcome::NotFound),
            Ok(Reply::Error {
                code,
                message,
                thread: None,
                ..
            }) => {
                log::warn!("Lever could not resume thread {thread_id} ({code}): {message}");
                Ok(ResumeOutcome::RecoverableError(bootstrap_error_copy(&code, &message)))
            }
            Err(NoReply::Frame(FrameError::TooLong { len, .. })) => Err(ResumeError::TooLong(len)),
            Err(NoReply::Frame(FrameError::TimedOut)) => Err(ResumeError::TimedOut),
            other => Err(ResumeError::Fatal(not_the_reply("resume", other))),
        };
    }
}

/// Why the reply to a request made at bootstrap was not read: the frame did
/// not come, was not JSON, or was a message that is no reply, given as the
/// event it would have been to the Agent's state.
enum NoReply {
    Frame(FrameError),
    Invalid(anyhow::Error),
    Other(Option<Box<AgentEvent>>),
}

fn read_message_before(stream: &mut FramedStream, deadline: Instant) -> Result<ServerMessage, NoReply> {
    let bytes = stream.read_frame_bytes_before(deadline).map_err(NoReply::Frame)?;
    decode_server_message(&bytes)
        .map_err(NoReply::Invalid)?
        .ok_or(NoReply::Other(None))
}

/// Reads the reply to a request made at bootstrap. Nothing else may come
/// before it: an event, or a message the shell does not know, ends the wait.
fn read_bootstrap_reply(stream: &mut FramedStream, deadline: Instant) -> Result<Reply, NoReply> {
    read_reply(
        stream,
        |stream| read_message_before(stream, deadline),
        |_, event| Err(NoReply::Other(agent_event_of_event(event).map(Box::new))),
    )
}

/// The error for a bootstrap request, named by `asked`, that got `read` and
/// not the reply it waits for.
fn not_the_reply(asked: &str, read: Result<Reply, NoReply>) -> anyhow::Error {
    let other = match read {
        Ok(reply) => agent_event_of_reply(reply).map(Box::new),
        Err(NoReply::Frame(err)) => return frame_error_to_anyhow(err),
        Err(NoReply::Invalid(err)) => return err,
        Err(NoReply::Other(other)) => other,
    };
    anyhow::anyhow!("Unexpected {asked} reply from Lever: {other:?}")
}

fn connect_and_bootstrap(
    path: &Path,
    existing_thread: Option<&ThreadSource>,
    allow_list_fallback: bool,
    skip_resume: Option<(&str, SkipResumeReason)>,
    init_deadline: Duration,
) -> Result<BootstrapResult, BootstrapError> {
    let deadline = Instant::now() + init_deadline;
    let raw = UnixStream::connect(path).map_err(|e| BootstrapError::Fatal(e.into()))?;
    let mut stream = FramedStream::from_stream(raw, MAX_FRAME);

    stream
        .handshake_before(SURFACE_VERSION, deadline)
        .map_err(|e| BootstrapError::Fatal(frame_error_to_anyhow(e)))?;

    stream
        .write_frame_before(&ClientRequest::Status, deadline)
        .map_err(|e| BootstrapError::Fatal(frame_error_to_anyhow(e)))?;
    let status = match read_bootstrap_reply(&mut stream, deadline) {
        Ok(Reply::Status(status)) => status_from_wire(status),
        other => return Err(BootstrapError::Fatal(not_the_reply("initial status", other))),
    };

    let mut resumed = None;
    let mut preserved_thread = None;
    let mut resume_error = None;
    if matches!(skip_resume, Some((_, SkipResumeReason::TooLong))) {
        resume_error = Some(
            "Could not load the previous thread's history because it is too large. Start a new thread or inspect it from a terminal."
                .into(),
        );
    } else if let Some(selection) = existing_thread {
        let tid = selection.thread().to_owned();
        match skip_resume {
            Some((skipped, SkipResumeReason::TimedOut))
                if skipped == tid && matches!(selection, ThreadSource::History(_)) =>
            {
                resume_error = Some("Could not reopen that search result in time.".into());
            }
            Some((skipped, SkipResumeReason::TimedOut)) if skipped == tid => {
                preserved_thread = Some(tid);
                resume_error = Some(
                    "Timed out loading the previous thread's history. Your thread is kept — send a message to continue."
                        .into(),
                );
            }
            _ => match resume_thread_before(&mut stream, selection, deadline) {
                Ok(ResumeOutcome::Resumed(r)) => resumed = Some(r),
                Ok(ResumeOutcome::NotFound) => {}
                Ok(ResumeOutcome::RecoverableError(msg)) => {
                    if !matches!(selection, ThreadSource::History(_)) {
                        preserved_thread = Some(tid);
                    }
                    resume_error = Some(msg);
                }
                Err(ResumeError::TooLong(bytes)) => {
                    return Err(BootstrapError::ResumeFrameTooLong { thread: tid, bytes });
                }
                Err(ResumeError::TimedOut) => {
                    return Err(BootstrapError::ResumeTimedOut { thread: tid });
                }
                Err(ResumeError::Fatal(e)) => return Err(BootstrapError::Fatal(e)),
            },
        }
    } else if allow_list_fallback {
        stream
            .write_frame_before(
                &ClientRequest::List {
                    watch: false,
                    archived: false,
                },
                deadline,
            )
            .map_err(|e| BootstrapError::Fatal(frame_error_to_anyhow(e)))?;
        match read_bootstrap_reply(&mut stream, deadline) {
            Ok(Reply::List { threads }) => {
                if let Some(chosen) = threads
                    .iter()
                    .find(|t| t.waiting)
                    .or_else(|| threads.iter().find(|t| t.working))
                    .or_else(|| threads.first())
                {
                    match skip_resume {
                        Some((skipped, SkipResumeReason::TimedOut)) if skipped == chosen.thread => {
                            resume_error = Some(
                                "Timed out loading the previous thread's history. Send a message to start a new thread."
                                    .into(),
                            );
                        }
                        _ => match resume_thread_before(
                            &mut stream,
                            &ThreadSource::Conversation(chosen.thread.clone()),
                            deadline,
                        ) {
                            Ok(ResumeOutcome::Resumed(r)) => resumed = Some(r),
                            Ok(ResumeOutcome::NotFound) => {}
                            Ok(ResumeOutcome::RecoverableError(msg)) => resume_error = Some(msg),
                            Err(ResumeError::TooLong(bytes)) => {
                                return Err(BootstrapError::ResumeFrameTooLong {
                                    thread: chosen.thread.clone(),
                                    bytes,
                                });
                            }
                            Err(ResumeError::TimedOut) => {
                                return Err(BootstrapError::ResumeTimedOut {
                                    thread: chosen.thread.clone(),
                                });
                            }
                            Err(ResumeError::Fatal(e)) => return Err(BootstrapError::Fatal(e)),
                        },
                    }
                }
            }
            Ok(Reply::Error {
                code,
                message,
                thread: None,
                ..
            }) => {
                resume_error = Some(bootstrap_error_copy(&code, &message));
            }
            other => return Err(BootstrapError::Fatal(not_the_reply("list", other))),
        }
    }

    stream
        .write_frame_before(&ClientRequest::Watch, deadline)
        .map_err(|e| BootstrapError::Fatal(frame_error_to_anyhow(e)))?;

    let stream = stream.into_inner();
    stream
        .set_read_timeout(None)
        .map_err(|e| BootstrapError::Fatal(e.into()))?;
    Ok(BootstrapResult {
        stream,
        status,
        resumed,
        preserved_thread,
        resume_error,
    })
}

fn refusal_ends_open_thread(thread: &str, code: &ErrorCode, open: Option<&str>) -> bool {
    *code == ErrorCode::NoThread && open == Some(thread)
}

#[cfg(test)]
mod bootstrap_tests;

#[cfg(test)]
mod refusal_tests {
    use super::{ErrorCode, refusal_ends_open_thread};

    #[test]
    fn a_refusal_about_a_row_leaves_the_open_thread_open() {
        assert!(refusal_ends_open_thread("t-1", &ErrorCode::NoThread, Some("t-1")));
        assert!(!refusal_ends_open_thread("t-2", &ErrorCode::NoThread, Some("t-1")));
        assert!(!refusal_ends_open_thread("t-2", &ErrorCode::NoThread, None));
        assert!(!refusal_ends_open_thread("t-1", &ErrorCode::Working, Some("t-1")));
    }
}
