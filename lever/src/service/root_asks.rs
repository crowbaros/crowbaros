//! A thread's acts as root, behind an ask over the Agent's surface
//! (ADR 0054, #566).
//!
//! A thread's tool for an action that needs root, an explicit root command
//! (`argv` and a working directory, never a shell string), or an ordered
//! list of them, reaches the root helper from Lever tagged with the thread's
//! ID. The root helper sends Fulcrum the act as that thread's, and Fulcrum
//! draws the ask over the Agent's surface alone. Lever never answers it.
//!
//! The tool waits within its turn for the person's answer and for the act to
//! run, for at most [`IN_TURN_ROOT_WAIT`], inside the MCP bridge's own limit.
//! After that the act is parked: the tool says so, the turn may end, and
//! when the person answers, the answer and what the act did go to the thread
//! as its next message. A parked act is kept in Lever's record, so if Lever
//! restarts it sends the ask again, and the person sees it afresh. A Stop
//! withdraws a thread's acts as root, as do archiving and deleting it. A
//! thread's act never falls back to a password.

use super::Service;
use super::wire::{Effects, PeerReply, RequestOutcome, unix_now};
use crate::log::{Event, Log};
use crate::store::RootAskRecord;
use crate::sys;
use crowbar_ipc::frames::{FrameError, FramedStream};
use crowbar_ipc::root_helper::{MAX_REPLY_FRAME, PROTOCOL_VERSION, RootAct, RootErrorCode, RootReply, RootRequest};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How long a thread's tool waits within its turn for the person's answer
/// and the act, before the act is parked. Inside the MCP bridge's 210 s.
pub const IN_TURN_ROOT_WAIT: Duration = Duration::from_secs(170);
/// Most acts as root one thread may have waiting at once.
pub const MAX_ROOT_ASKS_PER_THREAD: usize = 4;
/// Most acts as root waiting across every thread: the root helper serves
/// others too.
pub const MAX_ROOT_ASKS: usize = 8;
/// How much of an act's output a thread is told: the end of it.
const MAX_OUTPUT_TAIL: usize = 4096;
/// How often Lever tries again to send the acts its record keeps, while the
/// root helper is not there yet, as when both start at boot.
const RESUME_RETRY: Duration = Duration::from_secs(2);
/// How long Lever waits for the root helper to state its version.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// How an act begins its error when the root helper cannot be reached.
const ROOT_HELPER_UNAVAILABLE: &str = "The root helper is unavailable";

/// What the root helper said of a thread's act.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum RootOutcome {
    /// The person said yes, and it ran.
    Ran { result: Value, output: String },
    /// The person said no. Nothing ran.
    Refused,
    /// A Stop refused it at Fulcrum. Nothing ran, and nothing more is to
    /// start from it: a parked act's answer begins no turn.
    Stopped,
    /// It did not run, or it ran and failed.
    Failed { message: String, output: String },
}

/// What a worker tells Lever of its act.
enum WorkerNews {
    /// The person said yes, and the act begins.
    Running,
    /// The root helper's last word on it.
    Done(RootOutcome),
}

/// The tool call that waits within its turn for the act.
struct InTurn {
    peer_id: u64,
    deadline: Instant,
}

struct RootAskEntry {
    record: RootAskRecord,
    in_turn: Option<InTurn>,
    /// The person said yes and the act began: it is no longer kept in
    /// Lever's record, so a restart never asks for it again.
    running: bool,
    /// The worker's connection to the root helper: shut down to withdraw the
    /// act, which the root helper then cancels with Fulcrum.
    connection: UnixStream,
}

/// The acts as root that threads wait on.
pub(super) struct RootAskCoordinator {
    socket: PathBuf,
    wake_rx: Option<UnixStream>,
    wake_tx: Option<UnixStream>,
    tx: mpsc::Sender<(String, WorkerNews)>,
    rx: mpsc::Receiver<(String, WorkerNews)>,
    asks: HashMap<String, RootAskEntry>,
    /// Whether the record's parked acts were sent again since Lever started.
    resumed: bool,
    /// When to try again to send kept acts the root helper was not there for.
    resume_retry_at: Option<Instant>,
    /// How long a tool waits within its turn ([`IN_TURN_ROOT_WAIT`]).
    in_turn_wait: Duration,
}

impl Drop for RootAskCoordinator {
    /// As when Lever's process ends: every ask's connection closes, and the
    /// root helper cancels each with Fulcrum. Lever's record keeps them.
    fn drop(&mut self) {
        for ask in self.asks.values() {
            let _ = ask.connection.shutdown(Shutdown::Both);
        }
    }
}

impl Default for RootAskCoordinator {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        let (wake_rx, wake_tx) = match UnixStream::pair() {
            Ok((rx, tx)) => {
                let _ = rx.set_nonblocking(true);
                let _ = tx.set_nonblocking(true);
                (Some(rx), Some(tx))
            }
            Err(_) => (None, None),
        };
        Self {
            socket: crowbar_ipc::root_helper::resolve_socket_path(),
            wake_rx,
            wake_tx,
            tx,
            rx,
            asks: HashMap::new(),
            resumed: false,
            resume_retry_at: None,
            in_turn_wait: IN_TURN_ROOT_WAIT,
        }
    }
}

impl RootAskCoordinator {
    pub(super) fn set_socket(&mut self, socket: PathBuf) {
        self.socket = socket;
    }

    /// The descriptor Lever's poll loop watches for an act's answer.
    pub(super) fn wake_fd(&self) -> Option<RawFd> {
        self.wake_rx.as_ref().map(AsRawFd::as_raw_fd)
    }

    /// How long until a tool that waits within its turn must be answered.
    pub(super) fn next_timeout(&self) -> Option<Duration> {
        let now = Instant::now();
        self.asks
            .values()
            .filter_map(|ask| ask.in_turn.as_ref())
            .map(|in_turn| in_turn.deadline)
            .chain(self.resume_retry_at)
            .map(|at| at.saturating_duration_since(now))
            .min()
    }

    pub(super) fn has_work_for_thread(&self, thread_id: &str) -> bool {
        self.asks.values().any(|ask| ask.record.thread_id == thread_id)
    }

    /// Whether a tool call of the turn waits on an act as root: the turn is
    /// not over while it does.
    pub(super) fn has_work_for_turn(&self, thread_id: &str, turn: u64) -> bool {
        self.asks
            .values()
            .any(|ask| ask.record.thread_id == thread_id && ask.record.turn == turn && ask.in_turn.is_some())
    }

    fn count_for_thread(&self, thread_id: &str) -> usize {
        self.asks
            .values()
            .filter(|ask| ask.record.thread_id == thread_id)
            .count()
    }

    /// Connects to the root helper and starts a worker that sends `record`'s
    /// request and waits for its answer.
    fn start(&mut self, record: RootAskRecord, in_turn: Option<InTurn>) -> Result<(), String> {
        let request: RootRequest =
            serde_json::from_str(&record.request).map_err(|e| format!("The act as root could not be read: {e}"))?;
        let connection = UnixStream::connect(&self.socket).map_err(|e| format!("{ROOT_HELPER_UNAVAILABLE}: {e}"))?;
        let worker_stream = connection
            .try_clone()
            .map_err(|e| format!("The root helper could not be reached: {e}"))?;
        let tx = self.tx.clone();
        let wake = self.wake_tx.as_ref().and_then(|w| w.try_clone().ok());
        let id = record.id.clone();
        std::thread::Builder::new()
            .name("lever-root-ask".into())
            .spawn(move || {
                let tell = |news: WorkerNews| {
                    let _ = tx.send((id.clone(), news));
                    if let Some(mut wake) = wake.as_ref().and_then(|w| w.try_clone().ok()) {
                        let _ = wake.write(&[1]);
                    }
                };
                let outcome = run_root_request(worker_stream, &request, &mut || tell(WorkerNews::Running));
                tell(WorkerNews::Done(outcome));
            })
            .map_err(|e| format!("Lever could not wait on the act as root: {e}"))?;
        self.asks.insert(
            record.id.clone(),
            RootAskEntry {
                record,
                in_turn,
                running: false,
                connection,
            },
        );
        Ok(())
    }

    /// Withdraws every act as root of `thread_id`, returning their records,
    /// the tool calls that wait on them, and whether each had begun.
    fn withdraw_thread(&mut self, thread_id: &str) -> Vec<(RootAskRecord, Option<u64>, bool)> {
        let ids: Vec<String> = self
            .asks
            .iter()
            .filter(|(_, ask)| ask.record.thread_id == thread_id)
            .map(|(id, _)| id.clone())
            .collect();
        ids.into_iter()
            .filter_map(|id| self.asks.remove(&id))
            .map(|ask| {
                let _ = ask.connection.shutdown(Shutdown::Both);
                (ask.record, ask.in_turn.map(|in_turn| in_turn.peer_id), ask.running)
            })
            .collect()
    }

    fn drain_wake(&mut self) {
        if let Some(wake) = self.wake_rx.as_mut() {
            let mut buf = [0u8; 64];
            while matches!(wake.read(&mut buf), Ok(n) if n > 0) {}
        }
    }
}

/// Sends `request` to the root helper on `stream` and waits, with no time
/// limit, for its last word. Output is kept to its last [`MAX_OUTPUT_TAIL`]
/// bytes.
fn run_root_request(stream: UnixStream, request: &RootRequest, on_running: &mut dyn FnMut()) -> RootOutcome {
    let mut framed = FramedStream::from_stream(stream, MAX_REPLY_FRAME);
    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    let lost = |e: FrameError, output: String| RootOutcome::Failed {
        message: format!("Lost the root helper before it answered: {e}"),
        output,
    };
    if let Err(e) = framed.handshake_before(PROTOCOL_VERSION, deadline) {
        return lost(e, String::new());
    }
    if let Err(e) = framed.write_frame_before(request, deadline) {
        return lost(e, String::new());
    }
    if let Err(e) = framed.set_read_timeout(None) {
        return RootOutcome::Failed {
            message: format!("Could not wait on the root helper: {e}"),
            output: String::new(),
        };
    }
    let mut output = String::new();
    loop {
        match framed.read_frame::<RootReply>() {
            Ok(RootReply::Running) => on_running(),
            Ok(RootReply::Output { text, .. }) => {
                output.push_str(&text);
                if output.len() > MAX_OUTPUT_TAIL * 2 {
                    output = tail(&output, MAX_OUTPUT_TAIL).to_string();
                }
            }
            Ok(RootReply::Ok { result }) => {
                return RootOutcome::Ran {
                    result,
                    output: tail(&output, MAX_OUTPUT_TAIL).to_string(),
                };
            }
            Ok(RootReply::Error { code, message }) => {
                if code == RootErrorCode::PermissionDenied && message.starts_with("Refused at Fulcrum's ask") {
                    return RootOutcome::Refused;
                }
                if code == RootErrorCode::PermissionDenied && message.starts_with("Stopped at Fulcrum's ask") {
                    return RootOutcome::Stopped;
                }
                return RootOutcome::Failed {
                    message,
                    output: tail(&output, MAX_OUTPUT_TAIL).to_string(),
                };
            }
            Ok(RootReply::Status { .. }) => {
                return RootOutcome::Failed {
                    message: "The root helper answered with its status, not the act.".into(),
                    output: String::new(),
                };
            }
            // A thread's act never takes a password (ADR 0054): hanging up
            // runs nothing.
            Ok(RootReply::Password { .. }) => {
                return RootOutcome::Failed {
                    message: "The root helper asked for the person's password, which a thread's act never gives. Nothing ran.".into(),
                    output: tail(&output, MAX_OUTPUT_TAIL).to_string(),
                };
            }
            Err(e) => return lost(e, tail(&output, MAX_OUTPUT_TAIL).to_string()),
        }
    }
}

fn tail(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// The text a thread's tool returns for `outcome`.
pub(super) fn outcome_text(title: &str, outcome: &RootOutcome) -> (bool, String) {
    match outcome {
        RootOutcome::Ran { result, output } => {
            let mut text = format!("The person said yes, and it ran: {title}.\nResult: {result}");
            if !output.trim().is_empty() {
                text.push_str(&format!("\nOutput (its end):\n{}", output.trim_end()));
            }
            (true, text)
        }
        RootOutcome::Refused => (
            false,
            format!("The person refused this act as root, and nothing ran: {title}."),
        ),
        RootOutcome::Stopped => (
            false,
            format!("The person stopped the Agent, and this act as root did not run: {title}."),
        ),
        RootOutcome::Failed { message, output } => {
            let mut text = format!("The act as root did not finish: {title}.\n{message}");
            if !output.trim().is_empty() {
                text.push_str(&format!("\nOutput (its end):\n{}", output.trim_end()));
            }
            (false, text)
        }
    }
}

/// What the thread is told, as its next message, of a parked act's answer.
pub(super) fn parked_answer_message(title: &str, outcome: &RootOutcome) -> String {
    let (_, text) = outcome_text(title, outcome);
    format!("[CrowbarOS] The act as root you asked for earlier waited for the person, and has its answer.\n{text}")
}

/// What a thread's tool says when its act is parked before the person's
/// answer.
pub(super) const PARKED_TEXT: &str = "The ask to act as root still waits for the person over the Agent's surface. Nothing has run yet. Lever will send you the person's answer, and what the act did, as your next message. Tell the person you are waiting for their answer, and end this turn.";
/// What a thread's tool says when its act is parked while it runs.
pub(super) const PARKED_RUNNING_TEXT: &str = "The person said yes, and the act as root is still running. Lever will send you what it did as your next message. End this turn.";

/// A few words naming an act, for the thread.
fn act_title(act: &RootAct) -> String {
    match act {
        RootAct::Action { thing, act, .. } => format!("{thing} {act}"),
        RootAct::Command { argv, cwd } => format!("{} (in {cwd})", argv.join(" ")),
    }
}

/// Parses a `run_as_root` tool call: `argv` and an optional `cwd` (`/`).
pub(super) fn parse_command(arguments: &Value) -> Result<RootAct, String> {
    let obj = arguments
        .as_object()
        .ok_or("run_as_root takes an object with argv and cwd.")?;
    if let Some(key) = obj.keys().find(|k| !matches!(k.as_str(), "argv" | "cwd")) {
        return Err(format!("run_as_root takes no argument '{key}'."));
    }
    let argv = obj
        .get("argv")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .ok_or("run_as_root needs argv: the program and its arguments, as a list of strings.")?
        .iter()
        .map(|v| v.as_str().map(str::to_string))
        .collect::<Option<Vec<String>>>()
        .ok_or("Each word of argv must be a string. A root command is never a shell string.")?;
    let cwd = match obj.get("cwd") {
        None | Some(Value::Null) => "/".to_string(),
        Some(Value::String(cwd)) if !cwd.is_empty() => cwd.clone(),
        Some(_) => return Err("cwd must be an absolute path.".into()),
    };
    Ok(RootAct::Command { argv, cwd })
}

/// Parses one act of a `run_as_root_in_order` list: a command (`argv`,
/// `cwd`) or a typed action (`action` as "<thing> <act>", `args`).
fn parse_list_act(value: &Value) -> Result<RootAct, String> {
    let obj = value
        .as_object()
        .ok_or("Each act in the list is an object: {argv, cwd} or {action, args}.")?;
    if obj.contains_key("argv") {
        return parse_command(value);
    }
    if let Some(key) = obj.keys().find(|k| !matches!(k.as_str(), "action" | "args")) {
        return Err(format!("An action in the list takes no field '{key}'."));
    }
    let action = obj
        .get("action")
        .and_then(Value::as_str)
        .ok_or("Each act in the list has argv, or an action such as \"software install\".")?;
    let mut words = action.split_whitespace();
    let (Some(thing), Some(act), None) = (words.next(), words.next(), words.next()) else {
        return Err(format!(
            "'{action}' is not an action: name its thing and its act, as \"software install\"."
        ));
    };
    let args = match obj.get("args") {
        None | Some(Value::Null) => json!({}),
        Some(Value::Object(map)) => Value::Object(map.clone()),
        Some(_) => return Err("An action's args are an object.".into()),
    };
    Ok(RootAct::Action {
        thing: thing.to_string(),
        act: act.to_string(),
        args,
    })
}

/// Parses a `run_as_root_in_order` tool call: `acts`, a list of acts behind
/// one ask.
pub(super) fn parse_list(arguments: &Value) -> Result<Vec<RootAct>, String> {
    let obj = arguments
        .as_object()
        .ok_or("run_as_root_in_order takes an object with acts.")?;
    if let Some(key) = obj.keys().find(|k| k.as_str() != "acts") {
        return Err(format!("run_as_root_in_order takes no argument '{key}'."));
    }
    let acts = obj
        .get("acts")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .ok_or("run_as_root_in_order needs acts: a list of one or more acts.")?;
    acts.iter()
        .enumerate()
        .map(|(i, act)| parse_list_act(act).map_err(|e| format!("Act {}: {e}", i + 1)))
        .collect()
}

impl Service {
    /// Points Lever at the root helper's socket (tests; Base uses the default).
    pub fn set_root_helper_socket(&mut self, socket: PathBuf) {
        self.root_asks.set_socket(socket);
    }

    /// Shortens how long a tool waits within its turn before its act is
    /// parked (tests).
    pub fn set_root_ask_in_turn_wait_for_test(&mut self, wait: Duration) {
        self.root_asks.in_turn_wait = wait;
    }

    /// The root helper socket Lever reaches.
    pub fn root_helper_socket(&self) -> &Path {
        &self.root_asks.socket
    }

    pub(super) fn root_ask_wake_fd(&self) -> Option<RawFd> {
        self.root_asks.wake_fd()
    }

    /// A thread's tool asks to act as root: one act, or an ordered list of
    /// them behind one ask. The reply waits for the person's answer.
    pub(super) fn begin_root_ask(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        turn: u64,
        acts: Vec<RootAct>,
        log: &mut Log,
    ) -> RequestOutcome {
        let mcp_error = |text: &str| RequestOutcome {
            reply: Some(json!({ "reply": "mcp-result", "ok": false, "text": text })),
            subscribe: None,
            broadcasts: Vec::new(),
        };
        if self.root_asks.count_for_thread(thread_id) >= MAX_ROOT_ASKS_PER_THREAD {
            return mcp_error(&format!(
                "This thread already has {MAX_ROOT_ASKS_PER_THREAD} acts as root waiting for the person. Wait for their answers first."
            ));
        }
        if self.root_asks.asks.len() >= MAX_ROOT_ASKS {
            return mcp_error("Too many acts as root wait for the person. Wait for their answers first.");
        }
        let title = match acts.as_slice() {
            [one] => act_title(one),
            many => format!(
                "{} acts in order: {}",
                many.len(),
                many.iter().map(act_title).collect::<Vec<_>>().join("; ")
            ),
        };
        let thread_tag = Some(thread_id.to_string());
        let request = match acts.len() {
            1 => RootRequest::Act {
                act: acts.into_iter().next().expect("one act"),
                thread_id: thread_tag,
            },
            _ => RootRequest::Batch {
                acts,
                thread_id: thread_tag,
            },
        };
        let request = match serde_json::to_string(&request) {
            Ok(request) => request,
            Err(e) => return mcp_error(&format!("The act as root could not be written: {e}")),
        };
        let record = RootAskRecord {
            id: format!("ra-{}", sys::random_hex(6)),
            thread_id: thread_id.to_string(),
            turn,
            request,
            title,
        };
        // Kept before it is sent, so a Lever that stops while the person
        // decides sends it again when it starts.
        if let Err(err) = self.store.insert_root_ask(&record, unix_now()) {
            let _ = log.write(Event::Error, "an act as root could not be kept in Lever's record");
            return mcp_error(&format!("Lever could not keep the act as root: {err}"));
        }
        let id = record.id.clone();
        let in_turn = InTurn {
            peer_id,
            deadline: Instant::now() + self.root_asks.in_turn_wait,
        };
        if let Err(err) = self.root_asks.start(record, Some(in_turn)) {
            let _ = self.store.forget_root_ask(&id);
            return mcp_error(&err);
        }
        // Answered when the person answers, or when the act is parked.
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    /// Answers acts as root whose answers came, parks those whose tool has
    /// waited long enough, and, once after Lever starts, sends again the
    /// acts its record keeps.
    pub(super) fn process_root_asks(&mut self, log: &mut Log) -> Effects {
        let mut effects = Effects::default();
        let retry_due = self.root_asks.resume_retry_at.is_some_and(|at| Instant::now() >= at);
        if !self.root_asks.resumed || retry_due {
            self.root_asks.resumed = true;
            self.root_asks.resume_retry_at = None;
            self.resume_root_asks(log);
        }
        self.root_asks.drain_wake();
        while let Ok((id, news)) = self.root_asks.rx.try_recv() {
            let outcome = match news {
                WorkerNews::Running => {
                    // From here on the act is not to be asked for again,
                    // even if Lever restarts before it ends.
                    if let Some(ask) = self.root_asks.asks.get_mut(&id) {
                        ask.running = true;
                        if let Err(err) = self.store.forget_root_ask(&id) {
                            let _ = log.write(Event::Error, &format!("could not forget a running act as root: {err}"));
                        }
                    }
                    continue;
                }
                WorkerNews::Done(outcome) => outcome,
            };
            // One withdrawn by a Stop is over already.
            let Some(ask) = self.root_asks.asks.remove(&id) else {
                continue;
            };
            if let Err(err) = self.store.forget_root_ask(&id) {
                let _ = log.write(
                    Event::Error,
                    &format!("could not forget an answered act as root: {err}"),
                );
            }
            match ask.in_turn {
                Some(in_turn) => {
                    let (ok, text) = outcome_text(&ask.record.title, &outcome);
                    effects.replies.push(PeerReply {
                        peer_id: in_turn.peer_id,
                        message: json!({ "reply": "mcp-result", "ok": ok, "text": text }),
                        subscribe: None,
                    });
                }
                // Nothing starts work after the person said stop.
                None if outcome == RootOutcome::Stopped => {}
                None => {
                    let text = parked_answer_message(&ask.record.title, &outcome);
                    effects.extend(self.queue_root_answer(&ask.record.thread_id, &text, log));
                }
            }
        }
        let now = Instant::now();
        for ask in self.root_asks.asks.values_mut() {
            if ask.in_turn.as_ref().is_some_and(|in_turn| now >= in_turn.deadline)
                && let Some(in_turn) = ask.in_turn.take()
            {
                let text = if ask.running { PARKED_RUNNING_TEXT } else { PARKED_TEXT };
                effects.replies.push(PeerReply {
                    peer_id: in_turn.peer_id,
                    message: json!({ "reply": "mcp-result", "ok": true, "text": text }),
                    subscribe: None,
                });
            }
        }
        effects
    }

    /// Sends again every act as root Lever's record keeps, as parked: their
    /// turns ended when Lever stopped. Fulcrum shows each afresh.
    fn resume_root_asks(&mut self, log: &mut Log) {
        let records = match self.store.root_asks() {
            Ok(records) => records,
            Err(err) => {
                let _ = log.write(
                    Event::Error,
                    &format!("could not read the acts as root that wait: {err}"),
                );
                return;
            }
        };
        for record in records {
            // One raised since Lever started is already on its way.
            if self.root_asks.asks.contains_key(&record.id) {
                continue;
            }
            let id = record.id.clone();
            let thread_id = record.thread_id.clone();
            let title = record.title.clone();
            if let Err(err) = self.root_asks.start(record, None) {
                // The root helper is not there yet: the act stays kept, and
                // is sent when it is.
                if err.starts_with(ROOT_HELPER_UNAVAILABLE) {
                    self.root_asks.resume_retry_at = Some(Instant::now() + RESUME_RETRY);
                    continue;
                }
                let _ = self.store.forget_root_ask(&id);
                let outcome = RootOutcome::Failed {
                    message: err,
                    output: String::new(),
                };
                let text = parked_answer_message(&title, &outcome);
                let _ = self.queue_root_answer(&thread_id, &text, log);
            }
        }
    }

    /// The answer to a parked act goes to its thread as the thread's next
    /// message, which begins a turn once nothing else holds the thread.
    fn queue_root_answer(&mut self, thread_id: &str, text: &str, log: &mut Log) -> Effects {
        if self.store.thread_meta(thread_id).ok().flatten().is_none() {
            return Effects::default();
        }
        let turn = match self.store.latest_turn(thread_id) {
            Ok(Some((turn, _, _))) => turn,
            _ => 0,
        };
        self.queue(None, thread_id, turn, text, false, None, log)
    }

    /// Withdraws every act as root of `thread_id`: the root helper cancels
    /// each ask with Fulcrum, nothing runs, and a tool that waits is told.
    pub(super) fn withdraw_root_asks(&mut self, thread_id: &str, why: &str, log: &mut Log) {
        for (record, peer, running) in self.root_asks.withdraw_thread(thread_id) {
            if let Err(err) = self.store.forget_root_ask(&record.id) {
                let _ = log.write(
                    Event::Error,
                    &format!("could not forget a withdrawn act as root: {err}"),
                );
            }
            if let Some(peer_id) = peer {
                self.pending_peer_replies.push(PeerReply {
                    peer_id,
                    message: json!({
                        "reply": "mcp-result",
                        "ok": false,
                        "text": if running {
                            format!("{why} The act as root had begun with the person's yes: a command is ended, and a software, power, or snapshot change finishes. Its result will not come: {}.", record.title)
                        } else {
                            format!("{why} The act as root was withdrawn, and nothing ran: {}.", record.title)
                        },
                    }),
                    subscribe: None,
                });
            }
        }
        // As well as those kept for a root helper that is not there yet, which
        // are not on their way and would otherwise be sent after the Stop.
        if let Err(err) = self.store.forget_root_asks_of(thread_id) {
            let _ = log.write(
                Event::Error,
                &format!("could not forget a thread's acts as root: {err}"),
            );
        }
    }

    /// The threads that have an act as root waiting on the person, on its
    /// way or kept for a root helper that is not there yet.
    pub(super) fn root_ask_thread_ids(&self) -> Vec<String> {
        self.root_asks
            .asks
            .values()
            .map(|ask| ask.record.thread_id.clone())
            .chain(
                self.store
                    .root_asks()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|r| r.thread_id),
            )
            .collect()
    }

    /// Whether a thread has an act as root waiting on the person.
    pub(super) fn has_root_ask(&self, thread_id: &str) -> bool {
        self.root_asks.has_work_for_thread(thread_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_root_command_is_argv_and_a_directory_never_a_shell_string() {
        assert_eq!(
            parse_command(&json!({"argv": ["xbps-install", "-Sy", "ripgrep"], "cwd": "/tmp"})).unwrap(),
            RootAct::Command {
                argv: vec!["xbps-install".into(), "-Sy".into(), "ripgrep".into()],
                cwd: "/tmp".into()
            }
        );
        assert_eq!(
            parse_command(&json!({"argv": ["true"]})).unwrap(),
            RootAct::Command {
                argv: vec!["true".into()],
                cwd: "/".into()
            }
        );
        for bad in [
            json!({"argv": "rm -rf /"}),
            json!({"argv": []}),
            json!({"argv": ["ls", 3]}),
            json!({"argv": ["ls"], "shell": true}),
            json!({"argv": ["ls"], "cwd": 7}),
            json!("ls"),
        ] {
            assert!(parse_command(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_list_takes_commands_and_actions_in_order() {
        let acts = parse_list(&json!({"acts": [
            {"argv": ["xbps-install", "-S"]},
            {"action": "software install", "args": {"packages": ["ripgrep"]}},
            {"action": "software update"}
        ]}))
        .unwrap();
        assert_eq!(
            acts,
            vec![
                RootAct::Command {
                    argv: vec!["xbps-install".into(), "-S".into()],
                    cwd: "/".into()
                },
                RootAct::Action {
                    thing: "software".into(),
                    act: "install".into(),
                    args: json!({"packages": ["ripgrep"]})
                },
                RootAct::Action {
                    thing: "software".into(),
                    act: "update".into(),
                    args: json!({})
                },
            ]
        );
        let err = parse_list(&json!({"acts": [{"argv": ["true"]}, {"action": "software"}]})).unwrap_err();
        assert!(err.starts_with("Act 2:"), "{err}");
        assert!(parse_list(&json!({"acts": []})).is_err());
        assert!(parse_list(&json!({"acts": [{"action": "a b", "argv": ["x"], "extra": 1}]})).is_err());
    }

    #[test]
    fn outcomes_say_what_ran_and_what_did_not() {
        let (ok, text) = outcome_text(
            "software install",
            &RootOutcome::Ran {
                result: json!({"exit_code": 0}),
                output: "Installing ripgrep\n".into(),
            },
        );
        assert!(
            ok && text.contains("said yes") && text.contains("Installing ripgrep"),
            "{text}"
        );
        let (ok, text) = outcome_text("software install", &RootOutcome::Refused);
        assert!(
            !ok && text.contains("refused") && text.contains("nothing ran"),
            "{text}"
        );
        let (ok, text) = outcome_text(
            "2 acts in order",
            &RootOutcome::Failed {
                message: "Batch failed at act 2 of 2: exited 1".into(),
                output: String::new(),
            },
        );
        assert!(!ok && text.contains("act 2 of 2"), "{text}");
        assert!(parked_answer_message("x", &RootOutcome::Refused).starts_with("[CrowbarOS]"));
        let long = "é".repeat(MAX_OUTPUT_TAIL);
        assert!(tail(&long, MAX_OUTPUT_TAIL).len() <= MAX_OUTPUT_TAIL);
    }
}
