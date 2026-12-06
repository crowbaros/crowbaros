// SPDX-License-Identifier: MIT
//! Lever Unix-socket transport adapter: handshake, bootstrap, reconnect backoff,
//! command writer, and runtime-directory persistence for active thread & picks.

use anyhow::Result;
use crowbar_ipc::frames::{FrameError, FramedStream};
use crowbar_ipc::protocol::ClientRequest;
use std::{
    io::{self, ErrorKind, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use super::types::{AgentCommand, AgentEvent, LeverMessage, ResumedThread, StatusInfo, calm_turn_error};
use super::wire::{
    MAX_FRAME, SURFACE_VERSION, decode_lever_message, encode_frame, frame_error_to_anyhow, read_lever_message,
};
use crate::events::{Event, Sender};

const INITIAL_BACKOFF: Duration = Duration::from_millis(200);
const MAX_BACKOFF: Duration = Duration::from_secs(5);
/// Deadline for handshake + initial `status` / `list` / `resume` before
/// reporting `Connected` to the drawer.
pub(super) const INIT_DEADLINE: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct CommandSender {
    tx: mpsc::Sender<AgentCommand>,
}

impl CommandSender {
    pub fn dispatch(&self, command: AgentCommand) {
        let _ = self.tx.send(command);
    }

    #[cfg(test)]
    pub fn select(&self, thread: Option<String>) {
        self.dispatch(AgentCommand::Select { thread });
    }

    #[cfg(test)]
    pub fn send_message(&self, thread: Option<String>, text: String, mode: Option<String>) {
        self.dispatch(AgentCommand::Send {
            thread,
            instance: None,
            text,
            mode,
            model: None,
            effort: None,
            shares: Vec::new(),
        });
    }

    #[cfg(test)]
    pub fn stop_turn(&self, thread: String, turn: Option<u64>) {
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
pub fn start_from_env(events: Sender) -> Option<CommandSender> {
    let path = std::env::var_os("CROWBAR_LEVER_SOCKET").map(PathBuf::from)?;
    Some(start_with_options(
        path,
        events,
        INIT_DEADLINE,
        default_thread_state_path(),
    ))
}

/// Starts the background client for a specific surface socket path.
#[cfg(test)]
pub(super) fn start(path: PathBuf, events: Sender) -> CommandSender {
    start_with_options(path, events, INIT_DEADLINE, None)
}

pub(super) fn start_with_options(
    path: PathBuf,
    events: Sender,
    init_deadline: Duration,
    state_path: Option<PathBuf>,
) -> CommandSender {
    start_with_stream_clone(path, events, init_deadline, state_path, UnixStream::try_clone)
}

pub(super) fn start_with_stream_clone(
    path: PathBuf,
    events: Sender,
    init_deadline: Duration,
    state_path: Option<PathBuf>,
    mut clone_stream: impl FnMut(&UnixStream) -> io::Result<UnixStream> + Send + 'static,
) -> CommandSender {
    let (cmd_tx, cmd_rx) = mpsc::channel::<AgentCommand>();
    let writer: Arc<Mutex<Option<UnixStream>>> = Arc::new(Mutex::new(None));
    let initial_thread = load_saved_thread(state_path.as_deref());
    let active_thread: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(initial_thread));

    // Writer thread: forwards UI commands to the currently connected stream.
    let writer_for_cmds = writer.clone();
    let events_for_cmds = events.clone();
    let active_for_cmds = active_thread.clone();
    let path_for_cmds = state_path.clone();
    std::thread::spawn(move || {
        for cmd in cmd_rx {
            if let AgentCommand::Select { thread } = &cmd {
                if let Ok(mut active) = active_for_cmds.lock() {
                    *active = thread.clone();
                }
                save_active_thread(path_for_cmds.as_deref(), thread.as_deref());
            }
            let op = match &cmd {
                AgentCommand::Select { .. } => "resume",
                AgentCommand::Lifecycle { .. } => "lifecycle",
                AgentCommand::Rename { .. } => "rename",
                AgentCommand::RegenerateTitle { .. } => "regenerate-title",
                AgentCommand::MarkUnread { .. } => "mark-unread",
                AgentCommand::Transcript { .. } => "transcript",
                AgentCommand::MakeProject { .. } => "make-project",
                AgentCommand::ListDirs { .. } => "list-dirs",
                AgentCommand::Send { .. } => "send",
                AgentCommand::SetModel { .. } => "set-model",
                AgentCommand::SetEffort { .. } => "set-effort",
                AgentCommand::FetchEfforts { .. } => "efforts",
                AgentCommand::FetchCommands { .. } => "commands",
                AgentCommand::Stop { .. } => "stop",
                AgentCommand::StopAll => "stop-all",
                AgentCommand::Answer { .. } | AgentCommand::AnswerQuestion { .. } => "answer",
                AgentCommand::AnswerShare { .. } => "answer-share",
                AgentCommand::Unqueue { .. } => "unqueue",
                AgentCommand::SetMode { .. } => "set-mode",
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
                AgentCommand::Select { thread: None } => continue,
                AgentCommand::Select { thread: Some(thread) } => ClientRequest::Resume { thread },
                AgentCommand::Lifecycle { thread, delete } => {
                    if delete {
                        ClientRequest::Delete { thread }
                    } else {
                        ClientRequest::Archive { thread, archived: None }
                    }
                }
                AgentCommand::Rename { thread, title } => ClientRequest::Rename { thread, title },
                AgentCommand::RegenerateTitle { thread } => ClientRequest::RegenerateTitle { thread },
                AgentCommand::MarkUnread { thread, unread: true } => ClientRequest::MarkUnread { thread },
                AgentCommand::MarkUnread { thread, unread: false } => ClientRequest::Seen { thread },
                AgentCommand::Transcript { thread } => ClientRequest::Transcript { thread },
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
                AgentCommand::ListDirs { path } => ClientRequest::ListDirs { path },
                AgentCommand::Send {
                    thread,
                    instance,
                    text,
                    mode,
                    model,
                    effort,
                    shares,
                } => ClientRequest::Send {
                    thread,
                    text,
                    cwd: None,
                    instance,
                    mode,
                    model,
                    effort,
                    shares,
                },
                AgentCommand::SetModel { thread, model } => ClientRequest::SetModel { thread, model },
                AgentCommand::SetEffort { thread, effort } => ClientRequest::SetEffort { thread, effort },
                AgentCommand::FetchEfforts { instance, model } => ClientRequest::Efforts { instance, model },
                AgentCommand::FetchCommands { thread, instance } => ClientRequest::Commands { thread, instance },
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
                AgentCommand::SetDefaultMode { mode } => ClientRequest::SetDefaultMode { mode },
                AgentCommand::SetLastPick {
                    instance,
                    model,
                    effort,
                } => ClientRequest::SetLastPick {
                    last_pick: crowbar_ipc::protocol::LastPick {
                        instance,
                        model,
                        effort,
                    },
                },
                AgentCommand::SetFreeModels { instance, enabled } => ClientRequest::SetFreeModels { instance, enabled },
                AgentCommand::FetchInstances => ClientRequest::Instances,
                AgentCommand::FetchModes { instance, refresh } => ClientRequest::Models {
                    instance,
                    refresh,
                    include_hidden: false,
                },
                AgentCommand::Stop { thread, turn } => ClientRequest::Stop { thread, turn },
                AgentCommand::StopAll => ClientRequest::StopAll,
                AgentCommand::RefreshStatus => ClientRequest::Status,
                AgentCommand::EndWait { wait } => ClientRequest::EndWait { wait },
                AgentCommand::Notified { app } => ClientRequest::Notified { app },
            };
            let frame = encode_frame(&request);
            let write_outcome = {
                let mut guard = match writer_for_cmds.lock() {
                    Ok(g) => g,
                    Err(_) => break,
                };
                match guard.as_mut() {
                    Some(stream) => match stream.write_all(&frame) {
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
                let share_request = match request {
                    ClientRequest::AnswerShare { request, .. } => Some(request),
                    _ => None,
                };
                match op {
                    "send" | "resume" | "lifecycle" | "make-project" | "list-dirs" | "rename" | "regenerate-title"
                    | "transcript" => {
                        let _ = events_for_cmds.send(Event::Agent(Box::new(AgentEvent::Error {
                            code: "disconnected".into(),
                            message: "The Agent is not reachable right now.".into(),
                            request: None,
                        })));
                    }
                    "stop" => {
                        let _ = events_for_cmds.send(Event::Agent(Box::new(AgentEvent::Error {
                            code: "disconnected".into(),
                            message: "Could not send Stop — the Agent is not reachable right now.".into(),
                            request: None,
                        })));
                    }
                    "answer" | "answer-share" | "set-mode" | "set-default-mode" | "set-free-models" | "models"
                    | "set-model" | "set-effort" | "efforts" | "end-wait" => {
                        let _ = events_for_cmds.send(Event::Agent(Box::new(AgentEvent::Error {
                            code: "disconnected".into(),
                            message: "The Agent is not reachable right now.".into(),
                            request: share_request,
                        })));
                    }
                    _ => {}
                }
            }
        }
    });

    // Reader / reconnect thread.
    std::thread::spawn(move || {
        let mut backoff = INITIAL_BACKOFF;
        let mut skipped_resume: Option<(String, SkipResumeReason)> = None;
        let mut last_bootstrap_warn: Option<String> = None;
        let mut allow_list_fallback = active_thread.lock().ok().is_none_or(|g| g.is_none());
        loop {
            let existing_thread = active_thread.lock().ok().and_then(|g| g.clone());
            match connect_and_bootstrap(
                &path,
                existing_thread,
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
                    // Every wait that outlasts its turn, and each change after.
                    let _ = stream.write_all(&encode_frame(&ClientRequest::Waits {
                        thread: None,
                        watch: true,
                    }));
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
                    if let Ok(mut guard) = active_thread.lock() {
                        *guard = current_tid.clone();
                    }
                    save_active_thread(state_path.as_deref(), current_tid.as_deref());
                    if let Ok(mut guard) = writer.lock() {
                        *guard = Some(write_half);
                    }
                    log::info!("SHELL agent-socket connected=true");
                    if events
                        .send(Event::Agent(Box::new(AgentEvent::Connected {
                            status,
                            resumed,
                            preserved_thread,
                            resume_error,
                        })))
                        .is_err()
                    {
                        break;
                    }
                    loop {
                        match read_lever_message(&mut stream) {
                            Ok(Some(parsed)) => {
                                if let Some(mut event) = parsed.into_agent_event() {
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
                                                *guard = Some(thread.clone());
                                            }
                                            save_active_thread(state_path.as_deref(), Some(thread.as_str()));
                                        }
                                        AgentEvent::Lifecycle { thread, .. } => {
                                            if let Ok(mut active) = active_thread.lock()
                                                && active.as_deref() == Some(thread)
                                            {
                                                *active = None;
                                                save_active_thread(state_path.as_deref(), None);
                                            }
                                        }
                                        AgentEvent::Recovered(r) => {
                                            let Ok(active) = active_thread.lock() else {
                                                continue;
                                            };
                                            if active.as_deref() != Some(r.thread.as_str()) {
                                                continue;
                                            }
                                            skipped_resume = None;
                                        }
                                        AgentEvent::Resumed(r) => {
                                            skipped_resume = None;
                                            if let Ok(mut guard) = active_thread.lock() {
                                                *guard = Some(r.thread.clone());
                                            }
                                            save_active_thread(state_path.as_deref(), Some(r.thread.as_str()));
                                        }
                                        AgentEvent::Error { code, .. } if code == "working" => {
                                            if let Some(thread) = retry_resume.take()
                                                && let Ok(active) = active_thread.lock()
                                                && active.as_deref() == Some(thread.as_str())
                                                && let Ok(mut guard) = writer.lock()
                                                && let Some(stream) = guard.as_mut()
                                            {
                                                if stream
                                                    .write_all(&encode_frame(&ClientRequest::Resume {
                                                        thread: thread.clone(),
                                                    }))
                                                    .is_ok()
                                                {
                                                    resubscribing = Some(thread);
                                                } else {
                                                    let _ = stream.shutdown(std::net::Shutdown::Both);
                                                }
                                            }
                                        }
                                        AgentEvent::Error { code, .. } if code == "no-thread" => {
                                            if let Ok(mut guard) = active_thread.lock() {
                                                *guard = None;
                                            }
                                            save_active_thread(state_path.as_deref(), None);
                                        }
                                        AgentEvent::EndRefused { thread, code, .. } => {
                                            if let Ok(mut active) = active_thread.lock()
                                                && refusal_ends_open_thread(thread, code, active.as_deref())
                                            {
                                                *active = None;
                                                save_active_thread(state_path.as_deref(), None);
                                            }
                                        }
                                        _ => {}
                                    }
                                    if events.send(Event::Agent(Box::new(event))).is_err() {
                                        return;
                                    }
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
                    if events.send(Event::Agent(Box::new(AgentEvent::Disconnected))).is_err() {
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

    CommandSender { tx: cmd_tx }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SkipResumeReason {
    TooLong,
    TimedOut,
}

enum ResumeOutcome {
    Resumed(ResumedThread),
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
    resumed: Option<ResumedThread>,
    preserved_thread: Option<String>,
    resume_error: Option<String>,
}

fn bootstrap_error_copy(code: &str, message: &str) -> String {
    if code == "storage-error" {
        "Could not load the previous thread right now. Try again in a moment.".into()
    } else {
        calm_turn_error(message)
    }
}

fn resume_thread_before(
    stream: &mut FramedStream,
    thread_id: &str,
    deadline: Instant,
) -> std::result::Result<ResumeOutcome, ResumeError> {
    if let Err(e) = stream.write_frame_before(
        &ClientRequest::Resume {
            thread: thread_id.to_string(),
        },
        deadline,
    ) {
        return Err(match e {
            FrameError::TimedOut => ResumeError::TimedOut,
            other => ResumeError::Fatal(frame_error_to_anyhow(other)),
        });
    }
    let bytes = match stream.read_frame_bytes_before(deadline) {
        Ok(b) => b,
        Err(FrameError::TooLong { len, .. }) => return Err(ResumeError::TooLong(len)),
        Err(FrameError::TimedOut) => return Err(ResumeError::TimedOut),
        Err(other) => return Err(ResumeError::Fatal(frame_error_to_anyhow(other))),
    };
    let parsed = decode_lever_message(&bytes).map_err(ResumeError::Fatal)?;
    match parsed {
        Some(LeverMessage::Resumed(r)) => Ok(ResumeOutcome::Resumed(r)),
        Some(LeverMessage::Error { code, .. }) if code == "no-thread" => Ok(ResumeOutcome::NotFound),
        Some(LeverMessage::Error { code, message, .. }) => {
            log::warn!("Lever could not resume thread {thread_id} ({code}): {message}");
            Ok(ResumeOutcome::RecoverableError(bootstrap_error_copy(&code, &message)))
        }
        other => Err(ResumeError::Fatal(anyhow::anyhow!(
            "Unexpected resume reply from Lever: {other:?}"
        ))),
    }
}

fn read_bootstrap_message(stream: &mut FramedStream, deadline: Instant) -> Result<Option<LeverMessage>> {
    let bytes = stream
        .read_frame_bytes_before(deadline)
        .map_err(frame_error_to_anyhow)?;
    decode_lever_message(&bytes)
}

fn connect_and_bootstrap(
    path: &Path,
    existing_thread: Option<String>,
    allow_list_fallback: bool,
    skip_resume: Option<(&str, SkipResumeReason)>,
    init_deadline: Duration,
) -> std::result::Result<BootstrapResult, BootstrapError> {
    let deadline = Instant::now() + init_deadline;
    let raw = UnixStream::connect(path).map_err(|e| BootstrapError::Fatal(e.into()))?;
    let mut stream = FramedStream::from_stream(raw, MAX_FRAME);

    stream
        .handshake_before(SURFACE_VERSION, deadline)
        .map_err(|e| BootstrapError::Fatal(frame_error_to_anyhow(e)))?;

    stream
        .write_frame_before(&ClientRequest::Status, deadline)
        .map_err(|e| BootstrapError::Fatal(frame_error_to_anyhow(e)))?;
    let status_msg = read_bootstrap_message(&mut stream, deadline).map_err(BootstrapError::Fatal)?;
    let status = match status_msg {
        Some(LeverMessage::Status(status)) => status,
        other => {
            return Err(BootstrapError::Fatal(anyhow::anyhow!(
                "Unexpected initial status reply from Lever: {other:?}"
            )));
        }
    };

    let mut resumed = None;
    let mut preserved_thread = None;
    let mut resume_error = None;
    if matches!(skip_resume, Some((_, SkipResumeReason::TooLong))) {
        resume_error = Some(
            "Could not load the previous thread's history because it is too large. Start a new thread or inspect it from a terminal."
                .into(),
        );
    } else if let Some(tid) = existing_thread {
        match skip_resume {
            Some((skipped, SkipResumeReason::TimedOut)) if skipped == tid => {
                preserved_thread = Some(tid);
                resume_error = Some(
                    "Timed out loading the previous thread's history. Your thread is kept — send a message to continue."
                        .into(),
                );
            }
            _ => match resume_thread_before(&mut stream, &tid, deadline) {
                Ok(ResumeOutcome::Resumed(r)) => resumed = Some(r),
                Ok(ResumeOutcome::NotFound) => {}
                Ok(ResumeOutcome::RecoverableError(msg)) => {
                    preserved_thread = Some(tid);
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
        let list_msg = read_bootstrap_message(&mut stream, deadline).map_err(BootstrapError::Fatal)?;
        match list_msg {
            Some(LeverMessage::List { threads }) => {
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
                        _ => match resume_thread_before(&mut stream, &chosen.thread, deadline) {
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
            Some(LeverMessage::Error { code, message, .. }) => {
                resume_error = Some(bootstrap_error_copy(&code, &message));
            }
            other => {
                return Err(BootstrapError::Fatal(anyhow::anyhow!(
                    "Unexpected list reply from Lever: {other:?}"
                )));
            }
        }
    }

    if let Err(e) = stream.write_frame_before(&ClientRequest::Watch, deadline) {
        log::warn!("Asking Lever to watch threads: {}", frame_error_to_anyhow(e));
    }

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

/// Whether a refused archive or delete says the thread this shell has open
/// is gone. A refusal about any other thread, a row's, leaves the open one
/// as it is.
fn refusal_ends_open_thread(thread: &str, code: &str, open: Option<&str>) -> bool {
    code == "no-thread" && open == Some(thread)
}

#[cfg(test)]
mod refusal_tests {
    use super::refusal_ends_open_thread;

    #[test]
    fn a_refusal_about_a_row_leaves_the_open_thread_open() {
        // The open thread is gone: nothing is left to keep open.
        assert!(refusal_ends_open_thread("t-1", "no-thread", Some("t-1")));
        // Another client deleted a row's thread: the open one stays.
        assert!(!refusal_ends_open_thread("t-2", "no-thread", Some("t-1")));
        assert!(!refusal_ends_open_thread("t-2", "no-thread", None));
        // The open thread is working: it is still there.
        assert!(!refusal_ends_open_thread("t-1", "working", Some("t-1")));
    }
}
