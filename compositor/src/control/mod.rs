//! The shell's control channel: how the shell learns which windows exist and
//! on which workspace, asks the compositor to show a workspace or a window,
//! and moves the keyboard to the Agent's surface and back (see `agent.rs`).
//! The unlock authority's socket is served here too.
//!
//! Each is a path socket of its own, checked against one user ID as the
//! shell's Wayland socket is (ADR 0032). Both speak the framing in
//! `frames.rs` (ADR 0035): each message a length and then JSON, and the
//! version stated in the first frame. The set of requests is fixed, and none
//! runs a command or loads code. The README lists every message, under "The
//! control channel".
//!
//! Each request gets one reply. The compositor also sends the shell events,
//! at any time, with no reply. The unlock authority may send `lock` and
//! `unlock`, and nothing else, and is sent no events. Where it listens, the
//! shell's `unlock` is refused. A `lock` is answered once every display
//! shows the session locked, and the connection is sent nothing in between
//! (see `lock.rs`).
//!
//! A request is at most [`MAX_FRAME`] bytes. A connection that sends a longer
//! one, or reads no replies until [`MAX_PENDING`] bytes wait for it, is
//! closed. The shell may hold [`MAX_CONNECTIONS`] at once.

use std::{
    collections::HashMap,
    fs, io,
    io::{Read, Write},
    os::{
        fd::AsFd,
        unix::{
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
    },
    path::Path,
    time::Instant,
};

use crate::{
    State,
    connections::peer_uid,
    event_loop::{Readiness, TimerId, TimerKey, Token},
    frames::{self, TooLong, Unread},
    json::quote,
    lock::LOCK_SHOWN_WITHIN,
    log,
    surface::SurfaceId,
};

mod requests;

/// The protocol version the control channel and the unlock authority's socket
/// speak. A peer states it in its first frame, and is closed if it states
/// another.
pub const VERSION: u32 = 1;
/// The longest request, in bytes, not counting its length.
pub const MAX_FRAME: usize = 4096;
/// The most reply bytes that may wait for a connection that does not read.
pub const MAX_PENDING: usize = 1024 * 1024;
/// How many control connections the shell may hold at once.
pub const MAX_CONNECTIONS: usize = 4;

pub(crate) struct ControlListener {
    listener: UnixListener,
    uid: u32,
}

/// Which of Fulcrum's own framed channels a connection belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChannelKind {
    Shell,
    Authority,
}

impl ChannelKind {
    fn label(self) -> &'static str {
        match self {
            ChannelKind::Shell => "shell control",
            ChannelKind::Authority => "unlock authority",
        }
    }
}

pub(crate) struct ControlConnection {
    /// Which channel this peer connected on.
    kind: ChannelKind,
    /// It stated the version. Until it has, it is sent nothing.
    versioned: bool,
    stream: UnixStream,
    input: Unread,
    output: Vec<u8>,
    /// The socket is watched for room to write.
    writing: bool,
    /// The snapshot it was last sent as an event.
    told: Option<String>,
    /// The active allowances, turn uses, active uses, active capture streams JSON,
    /// and global stop flag last sent as a `shares_changed` event.
    told_shares: (String, String, String, String, bool),
    /// The threads whose asks wait, last sent as an `asks` event.
    told_asks: Option<Vec<String>>,
    /// YOLO mode and the threads' root allowances, last sent as a `root`
    /// event.
    told_root: crate::ask::RootState,
    /// What it is sent while its `lock` waits for the displays to show the
    /// session locked, from that `lock`'s reply on, and the timer that ends
    /// the wait (see `lock.rs`).
    held: Option<(Vec<u8>, TimerId)>,
}

impl ControlConnection {
    /// Whether it is sent events: the shell's, once it has stated the
    /// version.
    fn hears_events(&self) -> bool {
        self.versioned && self.kind == ChannelKind::Shell
    }
}

#[derive(Default)]
pub(crate) struct Controls {
    listener: Option<ControlListener>,
    /// The unlock authority's listener, where one is named.
    authority: Option<ControlListener>,
    connections: HashMap<u64, ControlConnection>,
    next: u64,
}

/// A window's name on the control channel.
pub fn window_id(surface: SurfaceId) -> String {
    format!("0x{surface:x}")
}

pub(crate) fn parse_window_id(text: &str) -> Option<SurfaceId> {
    let digits = text.strip_prefix("0x")?;
    (!digits.is_empty() && digits.len() <= 16)
        .then(|| u64::from_str_radix(digits, 16).ok())
        .flatten()
}

impl State {
    /// Listens for the shell's control channel at `socket`, from the user ID
    /// `uid` alone.
    pub fn listen_for_control(&mut self, socket: &Path, uid: u32) -> io::Result<()> {
        let listener = control_listener(socket)?;
        self.event_loop.add(listener.as_fd(), Token::ControlListener, false)?;
        self.controls.listener = Some(ControlListener { listener, uid });
        Ok(())
    }

    /// Listens for the unlock authority at `socket`, from the user ID `uid`
    /// alone. Once it does, only the authority unlocks the session: the
    /// shell's word is not enough (ADR 0020, see `lock.rs`).
    pub fn listen_for_unlock_authority(&mut self, socket: &Path, uid: u32) -> io::Result<()> {
        let listener = control_listener(socket)?;
        self.event_loop.add(listener.as_fd(), Token::AuthorityListener, false)?;
        self.controls.authority = Some(ControlListener { listener, uid });
        Ok(())
    }

    pub(crate) fn accept_control(&mut self, kind: ChannelKind) {
        let part = kind.label();
        loop {
            let listening = match kind {
                ChannelKind::Shell => &self.controls.listener,
                ChannelKind::Authority => &self.controls.authority,
            };
            let Some(control) = listening else {
                return;
            };
            let (stream, _) = match control.listener.accept() {
                Ok(accepted) => accepted,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return,
                Err(error) => {
                    log::warning!("the {part} channel could not accept: {error}");
                    return;
                }
            };
            match peer_uid(&stream) {
                Ok(peer) if peer == control.uid => {}
                Ok(peer) => {
                    log::warning!("refused a peer with the wrong user ID {peer} ({part})");
                    continue;
                }
                Err(error) => {
                    log::warning!("could not read a {part} peer's user ID: {error}");
                    continue;
                }
            }
            let held = self
                .controls
                .connections
                .values()
                .filter(|connection| connection.kind == kind)
                .count();
            if held >= MAX_CONNECTIONS {
                log::warning!("refused a {part} connection: it holds {MAX_CONNECTIONS}");
                continue;
            }
            if stream.set_nonblocking(true).is_err() {
                continue;
            }
            self.controls.next += 1;
            let id = self.controls.next;
            if self.event_loop.add(stream.as_fd(), Token::Control(id), false).is_err() {
                continue;
            }
            log::info!("{part} connected id={id}");
            self.controls.connections.insert(
                id,
                ControlConnection {
                    kind,
                    versioned: false,
                    stream,
                    input: Unread::default(),
                    output: Vec::new(),
                    writing: false,
                    told: None,
                    told_shares: (
                        "[]".to_string(),
                        "[]".to_string(),
                        "[]".to_string(),
                        "[]".to_string(),
                        false,
                    ),
                    told_asks: Some(Vec::new()),
                    told_root: crate::ask::RootState::default(),
                    held: None,
                },
            );
        }
    }

    pub(crate) fn control_ready(&mut self, id: u64, readiness: Readiness) {
        let mut close = readiness.hung_up && !readiness.readable;
        if let Some(connection) = self.controls.connections.get_mut(&id) {
            let mut buffer = [0u8; 4096];
            loop {
                if connection.input.len() >= MAX_FRAME * 4 {
                    break;
                }
                match connection.stream.read(&mut buffer) {
                    Ok(0) => {
                        close = true;
                        break;
                    }
                    Ok(read) => connection.input.extend(&buffer[..read]),
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => {
                        close = true;
                        break;
                    }
                }
            }
        }
        if self.drain_control_input(id) {
            close = true;
        }
        if !close {
            close = !self.flush_control(id);
        }
        if close {
            self.close_control(id);
        }
    }

    /// Processes buffered request frames for connection `id` in strict FIFO order.
    /// Returns `true` if the connection should be closed.
    fn drain_control_input(&mut self, id: u64) -> bool {
        loop {
            let message = {
                let Some(connection) = self.controls.connections.get_mut(&id) else {
                    return false;
                };
                match connection.input.take(MAX_FRAME) {
                    Ok(Some(message)) => message,
                    Ok(None) => return false,
                    Err(TooLong(length)) => {
                        log::warning!(
                            "closed a control connection: a frame of {length} bytes is longer than {MAX_FRAME}"
                        );
                        return true;
                    }
                }
            };
            let Some(connection) = self.controls.connections.get_mut(&id) else {
                return false;
            };
            if !connection.versioned {
                if frames::stated_version(&message) != Some(i64::from(VERSION)) {
                    log::warning!("closed a control connection: its first frame did not state version {VERSION}");
                    return true;
                }
                connection.versioned = true;
                self.send_control(id, &frames::version(VERSION));
                continue;
            }
            let kind = connection.kind;
            let reply = match std::str::from_utf8(&message) {
                Ok(text) => match kind {
                    ChannelKind::Shell => self.control_request(id, text),
                    ChannelKind::Authority => self.authority_request(id, text),
                },
                Err(_) => error_reply("the request is not UTF-8"),
            };
            self.send_control(id, &reply);
        }
    }

    /// Sends an event to every shell control connection that has stated the
    /// version: a message with no reply. The unlock authority hears none.
    pub(crate) fn control_event(&mut self, name: &str) {
        self.send_control_event(format!("{{\"event\":{}}}", quote(name)));
    }

    /// The same, for an event that carries fields: `fields` is the rest of
    /// its object, as JSON.
    pub(crate) fn control_event_with(&mut self, name: &str, fields: &str) {
        self.send_control_event(format!("{{\"event\":{},{fields}}}", quote(name)));
    }

    /// Broadcasts the current connected output names to every shell control
    /// connection when a display is plugged in or removed.
    pub(crate) fn emit_outputs_changed(&mut self) {
        let names: Vec<String> = self.outputs.iter().map(|o| quote(&o.name)).collect();
        let fields = format!(r#""outputs":[{}]"#, names.join(","));
        self.control_event_with("outputs", &fields);
    }

    fn send_control_event(&mut self, event: String) {
        let ids: Vec<u64> = self
            .controls
            .connections
            .iter()
            .filter(|(_, connection)| connection.hears_events())
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.send_control(id, &event);
            if !self.flush_control(id) {
                self.close_control(id);
            }
        }
    }

    /// Sends each shell connection the snapshot, where it changed from what
    /// the connection was last told. The event loop calls it once a turn.
    pub(crate) fn tell_shell_of_changes(&mut self) {
        if !self.controls.connections.values().any(ControlConnection::hears_events) {
            return;
        }
        let snapshot = self.snapshot_fields();
        let ids: Vec<u64> = self
            .controls
            .connections
            .iter()
            .filter(|(_, connection)| connection.hears_events() && connection.told.as_ref() != Some(&snapshot))
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.send_control(id, &format!("{{\"event\":\"snapshot\",{snapshot}}}"));
            if let Some(connection) = self.controls.connections.get_mut(&id) {
                connection.told = Some(snapshot.clone());
            }
            if !self.flush_control(id) {
                self.close_control(id);
            }
        }
        let shares_key = (
            self.shares.allowances_json(),
            self.shares.turn_uses_json(),
            self.agent_input.active_uses_json(),
            self.active_streams_json(),
            self.agent_input.global_stop,
        );
        let share_ids: Vec<u64> = self
            .controls
            .connections
            .iter()
            .filter(|(_, connection)| connection.hears_events() && connection.told_shares != shares_key)
            .map(|(id, _)| *id)
            .collect();
        let asks = self.ask_waiting_threads();
        let ask_ids: Vec<u64> = self
            .controls
            .connections
            .iter()
            .filter(|(_, connection)| connection.hears_events() && connection.told_asks.as_ref() != Some(&asks))
            .map(|(id, _)| *id)
            .collect();
        if !ask_ids.is_empty() {
            let threads: Vec<String> = asks.iter().map(|thread| quote(thread)).collect();
            let event = format!(r#"{{"event":"asks","threads":[{}]}}"#, threads.join(","));
            for id in ask_ids {
                self.send_control(id, &event);
                if let Some(connection) = self.controls.connections.get_mut(&id) {
                    connection.told_asks = Some(asks.clone());
                }
                if !self.flush_control(id) {
                    self.close_control(id);
                }
            }
        }
        let root = self.root_state();
        let root_ids: Vec<u64> = self
            .controls
            .connections
            .iter()
            .filter(|(_, connection)| connection.hears_events() && connection.told_root != root)
            .map(|(id, _)| *id)
            .collect();
        if !root_ids.is_empty() {
            let threads: Vec<String> = root.allowances.iter().map(|thread| quote(thread)).collect();
            let event = format!(
                r#"{{"event":"root","yolo":{},"allowances":[{}]}}"#,
                root.yolo,
                threads.join(",")
            );
            for id in root_ids {
                self.send_control(id, &event);
                if let Some(connection) = self.controls.connections.get_mut(&id) {
                    connection.told_root = root.clone();
                }
                if !self.flush_control(id) {
                    self.close_control(id);
                }
            }
        }
        if !share_ids.is_empty() {
            let (ref allowances, ref turn_uses, ref active_uses, ref active_streams, stopped) = shares_key;
            let event = format!(
                r#"{{"event":"shares_changed","allowances":{allowances},"turn_uses":{turn_uses},"active_uses":{active_uses},"active_streams":{active_streams},"stopped":{stopped}}}"#
            );
            for id in share_ids {
                self.send_control(id, &event);
                if let Some(connection) = self.controls.connections.get_mut(&id) {
                    connection.told_shares = shares_key.clone();
                }
                if !self.flush_control(id) {
                    self.close_control(id);
                }
            }
        }
    }

    /// Queues a message for a connection, as one frame: behind its held
    /// `lock` reply, if one waits, so that what it hears keeps its order.
    fn send_control(&mut self, id: u64, message: &str) {
        if let Some(connection) = self.controls.connections.get_mut(&id) {
            let frame = frames::frame(message);
            match &mut connection.held {
                Some((held, _)) => held.extend_from_slice(&frame),
                None => connection.output.extend_from_slice(&frame),
            }
        }
    }

    /// A connection asked to lock: until every display shows the session
    /// locked, or [`LOCK_SHOWN_WITHIN`] has passed, it hears nothing more,
    /// starting with this request's reply (see `lock.rs`).
    pub(super) fn hold_until_lock_shown(&mut self, id: u64) {
        if self.lock_shown() {
            return;
        }
        let Some(connection) = self.controls.connections.get(&id) else {
            return;
        };
        if connection.held.is_some() {
            return;
        }
        let timer = self
            .event_loop
            .set_timer(Instant::now() + LOCK_SHOWN_WITHIN, TimerKey::LockShown(id));
        if let Some(connection) = self.controls.connections.get_mut(&id) {
            connection.held = Some((Vec::new(), timer));
        }
    }

    /// Sends the connections that wait on a `lock` what they were held,
    /// once every display shows the session locked. The event loop calls it
    /// once a turn, after its draws.
    pub(crate) fn answer_locks_shown(&mut self) {
        let ids: Vec<u64> = self
            .controls
            .connections
            .iter()
            .filter(|(_, connection)| connection.held.is_some())
            .map(|(id, _)| *id)
            .collect();
        if ids.is_empty() || !self.lock_shown() {
            return;
        }
        for id in ids {
            self.release_control(id);
        }
    }

    /// A connection's `lock` waited [`LOCK_SHOWN_WITHIN`]: it is answered
    /// anyway, as the session is locked, though a display may still show
    /// what it showed before.
    pub(crate) fn answer_lock_anyway(&mut self, id: u64) {
        if self
            .controls
            .connections
            .get(&id)
            .is_none_or(|connection| connection.held.is_none())
        {
            return;
        }
        log::warning!(
            "answered a lock before these displays showed it, after {LOCK_SHOWN_WITHIN:?}: {}",
            self.lock_not_shown_on().join(", ")
        );
        self.release_control(id);
    }

    fn release_control(&mut self, id: u64) {
        let Some(connection) = self.controls.connections.get_mut(&id) else {
            return;
        };
        let Some((held, timer)) = connection.held.take() else {
            return;
        };
        connection.output.extend_from_slice(&held);
        self.event_loop.cancel_timer(timer);
        if !self.flush_control(id) {
            self.close_control(id);
        }
    }

    /// Writes what waits for a connection. False if it must be closed.
    fn flush_control(&mut self, id: u64) -> bool {
        let Some(connection) = self.controls.connections.get_mut(&id) else {
            return true;
        };
        while !connection.output.is_empty() {
            match connection.stream.write(&connection.output) {
                Ok(0) => return false,
                Ok(written) => {
                    connection.output.drain(..written);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return false,
            }
        }
        let held = connection.held.as_ref().map_or(0, |(held, _)| held.len());
        if connection.output.len() + held > MAX_PENDING {
            log::warning!("closed a control connection that reads no replies");
            return false;
        }
        let waiting = !connection.output.is_empty();
        if waiting != connection.writing {
            connection.writing = waiting;
            let _ = self
                .event_loop
                .set_writable(connection.stream.as_fd(), Token::Control(id), waiting);
        }
        true
    }

    fn close_control(&mut self, id: u64) {
        if self.clipboard.owner == Some(id) {
            self.clear_clipboard_history();
            self.clipboard.owner = None;
        }
        if let Some(connection) = self.controls.connections.remove(&id) {
            self.event_loop.remove(connection.stream.as_fd());
            if let Some((_, timer)) = connection.held {
                self.event_loop.cancel_timer(timer);
            }
            log::info!("{} disconnected id={id}", connection.kind.label());
        }
    }
}

/// A listening socket at a path, which it replaces, that the owner and the
/// group may connect to.
fn control_listener(socket: &Path) -> io::Result<UnixListener> {
    match fs::remove_file(socket) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let listener = UnixListener::bind(socket)?;
    fs::set_permissions(socket, fs::Permissions::from_mode(0o660))?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

pub(super) fn ok_reply() -> String {
    "{\"reply\":\"ok\"}".to_string()
}

pub(super) fn error_reply(message: &str) -> String {
    format!("{{\"reply\":\"error\",\"message\":{}}}", quote(message))
}
