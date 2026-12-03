//! The shell's control channel: how the shell learns which windows exist and
//! on which workspace, asks the compositor to show a workspace or a window,
//! and moves the keyboard to the Agent's surface and back (see `agent.rs`).
//! The unlock authority's socket and the Harness's socket (`--agent-socket`) are served here too.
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
    collections::{BTreeMap, HashMap},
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
    json::{Value, parse_object, quote},
    lock::LOCK_SHOWN_WITHIN,
    log,
    surface::SurfaceId,
    workspaces::WORKSPACES,
};

/// The protocol version the control channel, the unlock authority's socket,
/// and the Harness's socket speak. A peer states it in its first frame, and is closed if it states
/// another.
pub const VERSION: u32 = 1;
/// The longest request, in bytes, not counting its length.
pub const MAX_FRAME: usize = 4096;
/// The most reply bytes that may wait for a connection that does not read.
pub const MAX_PENDING: usize = 1024 * 1024;
/// Larger pending reply budget for the Agent socket so base64 PNG replies fit.
pub const AGENT_MAX_PENDING: usize = 16 * 1024 * 1024;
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
    Agent,
}

impl ChannelKind {
    fn label(self) -> &'static str {
        match self {
            ChannelKind::Shell => "shell control",
            ChannelKind::Authority => "unlock authority",
            ChannelKind::Agent => "agent",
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
    /// The active allowances, turn uses, active uses JSON, and global stop flag
    /// last sent as a `shares_changed` event.
    told_shares: (String, String, String, bool),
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
    /// The Harness's listener, where one is named (ADR 0035).
    agent: Option<ControlListener>,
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

    /// Listens for the Harness at `socket`, from the person's user ID `uid`
    /// alone (ADR 0035). A new connection replaces the old one.
    pub fn listen_for_agent(&mut self, socket: &Path, uid: u32) -> io::Result<()> {
        let listener = control_listener(socket)?;
        self.event_loop.add(listener.as_fd(), Token::AgentListener, false)?;
        self.controls.agent = Some(ControlListener { listener, uid });
        Ok(())
    }

    pub(crate) fn accept_control(&mut self, kind: ChannelKind) {
        let part = kind.label();
        loop {
            let listening = match kind {
                ChannelKind::Shell => &self.controls.listener,
                ChannelKind::Authority => &self.controls.authority,
                ChannelKind::Agent => &self.controls.agent,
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
            if kind != ChannelKind::Agent {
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
            }
            if stream.set_nonblocking(true).is_err() {
                continue;
            }
            self.controls.next += 1;
            let id = self.controls.next;
            if self.event_loop.add(stream.as_fd(), Token::Control(id), false).is_err() {
                continue;
            }
            if kind == ChannelKind::Agent {
                // ADR 0035: a new Harness connection replaces the old one once
                // the new stream is ready in the event loop.
                let previous: Vec<u64> = self
                    .controls
                    .connections
                    .iter()
                    .filter(|(_, connection)| connection.kind == ChannelKind::Agent)
                    .map(|(old_id, _)| *old_id)
                    .collect();
                for old in previous {
                    self.close_control(old);
                }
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
                    told_shares: ("[]".to_string(), "[]".to_string(), "[]".to_string(), false),
                    held: None,
                },
            );
        }
    }

    /// Returns the active, version-handshaken Harness/Agent connection ID, if
    /// one is connected.
    pub(crate) fn active_agent_conn_id(&self) -> Option<u64> {
        self.controls
            .connections
            .iter()
            .find(|(_, connection)| connection.kind == ChannelKind::Agent && connection.versioned)
            .map(|(id, _)| *id)
    }

    pub(crate) fn control_ready(&mut self, id: u64, readiness: Readiness) {
        let pending_read = self.agent_has_pending_read(id) || self.agent_has_pending_input_wait(id);
        let mut close = readiness.hung_up && !readiness.readable;
        if let Some(connection) = self.controls.connections.get_mut(&id) {
            let mut buffer = [0u8; 4096];
            loop {
                if connection.input.len() >= MAX_FRAME * 4 {
                    if pending_read {
                        log::warning!(
                            "closed a control connection: unread input exceeded {} while a share read was pending",
                            MAX_FRAME * 4
                        );
                        close = true;
                    }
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
    /// Stops once an asynchronous Agent read is pending so later synchronous
    /// requests never overtake the deferred reply. Returns `true` if the
    /// connection should be closed.
    fn drain_control_input(&mut self, id: u64) -> bool {
        loop {
            if self.agent_has_pending_read(id) || self.agent_has_pending_input_wait(id) {
                return false;
            }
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
                // The first frame states the version, and nothing is done
                // for a peer that states another or none.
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
                    ChannelKind::Shell => Some(self.control_request(id, text)),
                    ChannelKind::Authority => Some(self.authority_request(id, text)),
                    ChannelKind::Agent => self.agent_request(id, text),
                },
                Err(_) => Some(error_reply("the request is not UTF-8")),
            };
            if let Some(reply) = reply {
                self.send_control(id, &reply);
            }
        }
    }

    /// A request on the unlock authority's connection: `lock` or `unlock`.
    fn authority_request(&mut self, id: u64, request: &str) -> String {
        let op = match parse_object(request) {
            Ok(request) if request.len() == 1 => match request.get("op") {
                Some(Value::String(op)) => op.clone(),
                _ => return error_reply("a request names its op, and nothing else"),
            },
            Ok(_) => return error_reply("a request names its op, and nothing else"),
            Err(error) => return error_reply(&format!("not a request: {error}")),
        };
        let result = match op.as_str() {
            "lock" => {
                self.lock("authority");
                self.hold_until_lock_shown(id);
                Ok(())
            }
            "unlock" => {
                self.unlock();
                Ok(())
            }
            _ => Err(format!("the unlock authority may lock and unlock, and not {op:?}")),
        };
        result.map_or_else(|message| error_reply(&message), |()| ok_reply())
    }

    /// A request on the Harness's connection (ADR 0035, ADR 0044). Returns
    /// `None` when the reply waits on an asynchronous Wayland selection read.
    fn agent_request(&mut self, id: u64, request: &str) -> Option<String> {
        let parsed = match parse_object(request) {
            Ok(parsed) => parsed,
            Err(error) => return Some(error_reply(&format!("not a request: {error}"))),
        };
        let op = match parsed.get("op") {
            Some(Value::String(op)) => op.clone(),
            _ => return Some(error_reply("a request names its op")),
        };
        let only = |fields: &[&str]| -> Result<(), String> {
            match parsed
                .keys()
                .find(|key| *key != "op" && !fields.contains(&key.as_str()))
            {
                Some(key) => Err(format!("{op} takes no field {key:?}")),
                None => Ok(()),
            }
        };
        match op.as_str() {
            "snapshot" => Some(
                only(&[])
                    .map(|()| self.agent_snapshot_reply())
                    .unwrap_or_else(|message| error_reply(&message)),
            ),
            "read_clipboard" => match only(&["thread", "include_selection", "token", "source"]) {
                Ok(()) => self.agent_read_clipboard(id, &parsed),
                Err(message) => Some(error_reply(&message)),
            },
            "read_selection" => match only(&["thread", "token", "source"]) {
                Ok(()) => self.agent_read_selection(id, &parsed),
                Err(message) => Some(error_reply(&message)),
            },
            "capture_window" => Some(
                match only(&["thread", "id", "token", "crop_x", "crop_y", "crop_w", "crop_h"]) {
                    Ok(()) => self.agent_capture_window(id, &parsed),
                    Err(message) => error_reply(&message),
                },
            ),
            "capture_display" => Some(match only(&["thread", "name", "token"]) {
                Ok(()) => self.agent_capture_display(id, &parsed),
                Err(message) => error_reply(&message),
            }),
            "revoke_thread_shares" => Some(
                only(&["thread"])
                    .and_then(|()| self.agent_revoke_thread_shares(&parsed))
                    .unwrap_or_else(|message| error_reply(&message)),
            ),
            "end_turn" => Some(
                only(&["thread"])
                    .and_then(|()| self.agent_end_turn(&parsed))
                    .unwrap_or_else(|message| error_reply(&message)),
            ),
            "input_click" => match only(&["thread", "id", "x", "y", "button", "count", "wait_ms", "capture"]) {
                Ok(()) => self.agent_input_click(id, &parsed),
                Err(message) => Some(error_reply_with_code("invalid_request", &message)),
            },
            "input_drag" => match only(&[
                "thread", "id", "from_x", "from_y", "to_x", "to_y", "button", "wait_ms", "capture",
            ]) {
                Ok(()) => self.agent_input_drag(id, &parsed),
                Err(message) => Some(error_reply_with_code("invalid_request", &message)),
            },
            "input_scroll" => match only(&["thread", "id", "x", "y", "dx", "dy", "wait_ms", "capture"]) {
                Ok(()) => self.agent_input_scroll(id, &parsed),
                Err(message) => Some(error_reply_with_code("invalid_request", &message)),
            },
            "input_key" => match only(&["thread", "id", "key", "wait_ms", "capture"]) {
                Ok(()) => self.agent_input_key(id, &parsed),
                Err(message) => Some(error_reply_with_code("invalid_request", &message)),
            },
            "input_text" => match only(&["thread", "id", "text", "wait_ms", "capture"]) {
                Ok(()) => self.agent_input_text(id, &parsed),
                Err(message) => Some(error_reply_with_code("invalid_request", &message)),
            },
            "input_wait" => match only(&["thread", "id", "wait_ms", "capture"]) {
                Ok(()) => self.agent_input_wait(id, &parsed),
                Err(message) => Some(error_reply_with_code("invalid_request", &message)),
            },
            _ => Some(error_reply(&format!("the Harness channel has no op {op:?}"))),
        }
    }

    /// Sends and flushes a deferred reply to an Agent connection once an
    /// asynchronous clipboard or primary selection read finishes, then resumes
    /// any pipelined requests queued behind it.
    pub(crate) fn finish_agent_async_reply(&mut self, id: u64, reply: &str) {
        if !self.controls.connections.contains_key(&id) {
            return;
        }
        self.send_control(id, reply);
        if self.drain_control_input(id) || !self.flush_control(id) {
            self.close_control(id);
        }
    }

    /// The desktop context snapshot for the Harness: the workspace, the window
    /// with the keyboard (or the one that had it before the Agent's surface
    /// took it), the display holding the pointer, every window by workspace
    /// (with display, layout mode, desktop rect, and attention), and the
    /// displays. Never contents.
    fn agent_snapshot_reply(&self) -> String {
        let active = self
            .window_for_desktop_context()
            .map_or_else(|| "null".to_string(), |root| quote(&window_id(root)));
        let (px, py) = (self.pointer.0.floor() as i32, self.pointer.1.floor() as i32);
        let pointer_display = self
            .outputs
            .iter()
            .find(|output| output.rect().contains(px, py))
            .map_or_else(|| "null".to_string(), |output| quote(&output.name));
        let windows: Vec<String> = self
            .windows
            .iter()
            // The Agent's own surface is no part of what the person works on.
            .filter(|window| !self.is_agent_window(window.surface))
            .map(|window| {
                let requests = self.xdg.get(&window.surface).map(|xdg| &xdg.toplevel);
                let display = self
                    .output_of_window(window.surface)
                    .and_then(|number| self.outputs.iter().find(|output| output.number == number))
                    .map_or_else(|| "null".to_string(), |output| quote(&output.name));
                let mode = match window.mode {
                    crate::modes::Mode::Floating => "floating",
                    crate::modes::Mode::Maximized => "maximized",
                    crate::modes::Mode::Fullscreen => "fullscreen",
                    crate::modes::Mode::Left | crate::modes::Mode::Right => "tiled",
                };
                let rect = self.window_rect(window);
                format!(
                    r#"{{"id":{},"app_id":{},"title":{},"workspace":{},"display":{display},"mode":{},"rect":{{"x":{},"y":{},"width":{},"height":{}}},"attention":{}}}"#,
                    quote(&window_id(window.surface)),
                    quote(requests.map_or("", |requests| requests.app_id.as_str())),
                    quote(requests.map_or("", |requests| requests.title.as_str())),
                    window.workspace,
                    quote(mode),
                    rect.x,
                    rect.y,
                    rect.width,
                    rect.height,
                    window.attention
                )
            })
            .collect();
        let displays: Vec<String> = self
            .outputs
            .iter()
            .map(|output| {
                format!(
                    r#"{{"name":{},"width":{},"height":{},"x":{},"y":{},"scale":{}}}"#,
                    quote(&output.name),
                    output.size.0,
                    output.size.1,
                    output.position.0,
                    output.position.1,
                    output.scale_120
                )
            })
            .collect();
        format!(
            r#"{{"reply":"snapshot","workspace":{},"active":{active},"locked":{},"pointer_display":{pointer_display},"windows":[{}],"displays":[{}]}}"#,
            self.workspace,
            self.locked(),
            windows.join(","),
            displays.join(",")
        )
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
            self.agent_input.global_stop,
        );
        let share_ids: Vec<u64> = self
            .controls
            .connections
            .iter()
            .filter(|(_, connection)| connection.hears_events() && connection.told_shares != shares_key)
            .map(|(id, _)| *id)
            .collect();
        if !share_ids.is_empty() {
            let (ref allowances, ref turn_uses, ref active_uses, stopped) = shares_key;
            let event = format!(
                r#"{{"event":"shares_changed","allowances":{allowances},"turn_uses":{turn_uses},"active_uses":{active_uses},"stopped":{stopped}}}"#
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
    fn hold_until_lock_shown(&mut self, id: u64) {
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
        let max_pending = if connection.kind == ChannelKind::Agent {
            AGENT_MAX_PENDING
        } else {
            MAX_PENDING
        };
        if connection.output.len() + held > max_pending {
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
            if connection.kind == ChannelKind::Agent {
                self.shares_agent_disconnected(id);
            }
            log::info!("{} disconnected id={id}", connection.kind.label());
        }
    }

    /// One request, and its reply.
    fn control_request(&mut self, id: u64, message: &str) -> String {
        let request = match parse_object(message) {
            Ok(request) => request,
            Err(error) => return error_reply(&format!("not a request: {error}")),
        };
        let op = match request.get("op") {
            Some(Value::String(op)) => op.clone(),
            _ => return error_reply("a request names its op"),
        };
        let only = |fields: &[&str], request: &BTreeMap<String, Value>| -> Result<(), String> {
            match request
                .keys()
                .find(|key| *key != "op" && !fields.contains(&key.as_str()))
            {
                Some(key) => Err(format!("{op} takes no field {key:?}")),
                None => Ok(()),
            }
        };
        let result = match op.as_str() {
            "snapshot" => only(&[], &request).map(|()| self.snapshot_reply()),
            "clipboard_start" => only(&[], &request).map(|()| {
                self.clipboard_start(id);
                ok_reply()
            }),
            "clipboard_history" => only(&[], &request).map(|()| self.clipboard_history()),
            "clipboard_clear" => only(&[], &request).map(|()| {
                self.clear_clipboard_history();
                ok_reply()
            }),
            "focus_workspace" => only(&["id"], &request).and_then(|()| match request.get("id") {
                Some(Value::Number(id)) if (1..=i64::from(WORKSPACES)).contains(id) => {
                    self.show_workspace(*id as u32);
                    Ok(ok_reply())
                }
                _ => Err(format!("a workspace is a number from 1 to {WORKSPACES}")),
            }),
            "focus_window" => only(&["id"], &request).and_then(|()| {
                let surface = match request.get("id") {
                    Some(Value::String(id)) => parse_window_id(id),
                    _ => None,
                }
                .filter(|surface| self.windows.iter().any(|window| window.surface == *surface))
                .ok_or_else(|| "no such window".to_string())?;
                self.focus_window(surface);
                Ok(ok_reply())
            }),
            "focus_agent" => only(&[], &request)
                .and_then(|()| self.focus_agent())
                .map(|()| ok_reply()),
            "unfocus_agent" => only(&[], &request)
                .and_then(|()| self.unfocus_agent())
                .map(|()| ok_reply()),
            "grant_share" => only(&["thread", "kind", "scope", "target", "token"], &request)
                .and_then(|()| self.control_grant_share(&request))
                .map(|()| ok_reply()),
            "grant_shares" => only(
                &[
                    "thread",
                    "clipboard_scope",
                    "clipboard_token",
                    "visual_kind",
                    "visual_target",
                    "visual_scope",
                    "visual_token",
                    "use_kind",
                    "use_target",
                    "use_scope",
                    "use_token",
                ],
                &request,
            )
            .and_then(|()| self.control_grant_shares(&request))
            .map(|()| ok_reply()),
            "revoke_share" => only(&["thread", "kind", "target", "token"], &request)
                .and_then(|()| self.control_revoke_share(&request))
                .map(|()| ok_reply()),
            "bind_share" => only(&["from", "thread"], &request)
                .and_then(|()| self.control_bind_share(&request))
                .map(|()| ok_reply()),
            "list_shares" => only(&[], &request).map(|()| self.control_list_shares_reply()),
            "stop_agent" => only(&[], &request).map(|()| {
                self.stop_all_agent_input();
                ok_reply()
            }),
            "resume_agent" => only(&[], &request)
                .and_then(|()| self.resume_agent_input())
                .map(|()| ok_reply()),
            "set_theme" => only(&["focused", "unfocused", "background"], &request).and_then(|()| {
                let color = |name: &str| -> Result<u32, String> {
                    match request.get(name) {
                        Some(Value::String(value))
                            if value.len() == 7
                                && value.starts_with('#')
                                && value[1..].bytes().all(|b| b.is_ascii_hexdigit()) =>
                        {
                            u32::from_str_radix(&value[1..], 16)
                                .map(|rgb| 0xff00_0000 | rgb)
                                .map_err(|e| e.to_string())
                        }
                        _ => Err(format!("{name} must be an opaque #rrggbb color")),
                    }
                };
                let colors = [color("focused")?, color("unfocused")?, color("background")?];
                if self.theme_colors != colors {
                    self.theme_colors = colors;
                    self.queue_redraw_all();
                }
                Ok(ok_reply())
            }),
            "outputs" => only(&[], &request).map(|()| self.outputs_reply()),
            "lock" => only(&[], &request).map(|()| {
                self.lock("shell");
                self.hold_until_lock_shown(id);
                ok_reply()
            }),
            "unlock" => only(&[], &request).and_then(|()| {
                if self.controls.authority.is_some() {
                    return Err("the shell's word is not enough: the unlock authority unlocks".into());
                }
                self.unlock();
                Ok(ok_reply())
            }),
            "launching" => only(&[], &request).map(|()| ok_reply()),
            "configure_output" => only(&["name", "width", "height", "refresh", "x", "y", "scale"], &request)
                .and_then(|()| self.configure_output(&request))
                .map(|()| ok_reply()),
            "input_config" => only(&[], &request).map(|()| self.input_config_reply()),
            "configure_input" => only(
                &[
                    "layout",
                    "repeat_rate",
                    "repeat_delay",
                    "pointer_speed",
                    "natural_scroll",
                ],
                &request,
            )
            .and_then(|()| self.configure_input(&request))
            .map(|()| ok_reply()),
            "power_config" => only(&[], &request).map(|()| self.power_config_reply()),
            "configure_power" => only(&["lock_after_secs", "suspend_after_secs"], &request)
                .and_then(|()| self.configure_power_request(&request))
                .map(|()| ok_reply()),
            _ => Err(format!("no op {op:?}")),
        };
        result.unwrap_or_else(|message| error_reply(&message))
    }

    /// Shows a window's workspace, raises the window, and gives it the
    /// keyboard.
    pub(crate) fn focus_window(&mut self, surface: SurfaceId) {
        if let Some(workspace) = self.workspace_of(surface) {
            self.show_workspace(workspace);
        }
        self.raise(surface);
        self.set_keyboard_focus(Some(surface));
    }

    fn snapshot_reply(&self) -> String {
        format!("{{\"reply\":\"snapshot\",{}}}", self.snapshot_fields())
    }

    /// The snapshot's fields, as the reply and the event carry them.
    fn snapshot_fields(&self) -> String {
        let active = self
            .seat
            .keyboard_focus
            .map(|focus| self.root_of(focus))
            .filter(|root| {
                self.windows
                    .iter()
                    .any(|window| window.surface == *root && window.workspace == self.workspace)
            })
            .map_or_else(|| "null".to_string(), |root| quote(&window_id(root)));
        let windows: Vec<String> = self
            .windows
            .iter()
            .map(|window| {
                let requests = self.xdg.get(&window.surface).map(|xdg| &xdg.toplevel);
                let output = self
                    .output_of_window(window.surface)
                    .and_then(|number| self.outputs.iter().find(|output| output.number == number))
                    .map_or("", |output| output.name.as_str());
                format!(
                    r#"{{"id":{},"app_id":{},"title":{},"workspace":{},"attention":{},"fullscreen":{},"output":{}}}"#,
                    quote(&window_id(window.surface)),
                    quote(requests.map_or("", |requests| requests.app_id.as_str())),
                    quote(requests.map_or("", |requests| requests.title.as_str())),
                    window.workspace,
                    window.attention,
                    window.mode == crate::modes::Mode::Fullscreen,
                    quote(output)
                )
            })
            .collect();
        format!(
            "\"workspace\":{},\"active\":{active},\"locked\":{},\"windows\":[{}]",
            self.workspace,
            self.locked(),
            windows.join(",")
        )
    }
}

impl State {
    fn outputs_reply(&self) -> String {
        let outputs: Vec<String> = self
            .outputs
            .iter()
            .map(|output| {
                let modes: Vec<String> = output
                    .modes
                    .iter()
                    .map(|(width, height, refresh)| {
                        format!("{{\"width\":{width},\"height\":{height},\"refresh\":{refresh}}}")
                    })
                    .collect();
                format!(
                    "{{\"name\":{},\"identity\":{},\"width\":{},\"height\":{},\"refresh\":{},\"x\":{},\"y\":{},\"scale\":{},\"modes\":[{}]}}",
                    quote(&output.name),
                    quote(&output.identity),
                    output.size.0,
                    output.size.1,
                    output.refresh,
                    output.position.0,
                    output.position.1,
                    output.scale_120,
                    modes.join(",")
                )
            })
            .collect();
        format!("{{\"reply\":\"outputs\",\"outputs\":[{}]}}", outputs.join(","))
    }

    /// Sets what a request names of an output's mode, place, and scale, and
    /// keeps the output's whole placement for its monitor.
    fn configure_output(&mut self, request: &BTreeMap<String, Value>) -> Result<(), String> {
        let name = match request.get("name") {
            Some(Value::String(name)) => name.clone(),
            _ => return Err("an output is named by its name".into()),
        };
        let mut fields = request.clone();
        fields.remove("name");
        let wanted = crate::layout::placement_of(&fields)?;
        let Some(output) = self.outputs.iter().find(|output| output.name == name) else {
            return Err(format!("no output {name:?}"));
        };
        let number = output.number;
        if let Some(scale) = wanted.scale_120
            && (!(120..=360).contains(&scale) || scale % 30 != 0)
        {
            return Err(format!("a scale is from 120 to 360 in steps of 30, not {scale}"));
        }
        if let Some((width, height, refresh)) = wanted.mode {
            let known = output
                .modes
                .iter()
                .find(|(w, h, r)| (*w, *h) == (width, height) && (refresh == 0 || *r == refresh))
                .copied()
                .ok_or_else(|| format!("{name} has no mode {width}x{height} at {refresh} mHz"))?;
            if known != (output.size.0, output.size.1, output.refresh) {
                let Some(mut backend) = self.backend.take() else {
                    return Err("no backend to show the mode".into());
                };
                let result = backend.set_mode(self, number, known);
                if self.backend.is_none() {
                    self.backend = Some(backend);
                }
                result?;
            }
        }
        if let Some(scale) = wanted.scale_120 {
            self.set_output_scale(number, scale)?;
        }
        if let Some(position) = wanted.position {
            self.set_output_position(number, position);
        }
        // What is kept is the output as it now is.
        let Some(output) = self.outputs.iter().find(|output| output.number == number) else {
            return Ok(());
        };
        let identity = output.identity.clone();
        let placement = crate::layout::Placement {
            mode: Some((output.size.0, output.size.1, output.refresh)),
            position: Some(output.position),
            scale_120: Some(output.scale_120),
        };
        self.layout.set(&identity, placement);
        Ok(())
    }

    fn input_config_reply(&self) -> String {
        let cfg = &self.seat.input;
        format!(
            "{{\"reply\":\"input_config\",\"layout\":{},\"repeat_rate\":{},\"repeat_delay\":{},\"pointer_speed\":{},\"natural_scroll\":{}}}",
            quote(&cfg.layout),
            cfg.repeat_rate,
            cfg.repeat_delay,
            cfg.pointer_speed,
            cfg.natural_scroll
        )
    }

    fn configure_input(&mut self, request: &BTreeMap<String, Value>) -> Result<(), String> {
        let mut next = self.seat.input.clone();
        if let Some(value) = request.get("layout") {
            let Value::String(layout) = value else {
                return Err("layout must be a string".into());
            };
            if layout.is_empty()
                || layout.len() > 32
                || !layout
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
            {
                return Err(format!("invalid keyboard layout {layout:?}"));
            }
            next.layout = layout.clone();
        }
        if let Some(value) = request.get("repeat_rate") {
            let Value::Number(rate) = value else {
                return Err("repeat_rate must be a whole number".into());
            };
            if !(10..=80).contains(rate) {
                return Err(format!("repeat_rate must be 10..=80, not {rate}"));
            }
            next.repeat_rate = *rate as i32;
        }
        if let Some(value) = request.get("repeat_delay") {
            let Value::Number(delay) = value else {
                return Err("repeat_delay must be a whole number".into());
            };
            if !(150..=1000).contains(delay) {
                return Err(format!("repeat_delay must be 150..=1000, not {delay}"));
            }
            next.repeat_delay = *delay as i32;
        }
        if let Some(value) = request.get("pointer_speed") {
            let Value::Number(speed) = value else {
                return Err("pointer_speed must be a whole number".into());
            };
            if !(-10..=10).contains(speed) {
                return Err(format!("pointer_speed must be -10..=10, not {speed}"));
            }
            next.pointer_speed = *speed as i32;
        }
        if let Some(value) = request.get("natural_scroll") {
            let Value::Bool(natural) = value else {
                return Err("natural_scroll must be a boolean".into());
            };
            next.natural_scroll = *natural;
        }
        self.apply_input_config(next)
    }

    fn power_config_reply(&self) -> String {
        let (lock_after_secs, suspend_after_secs) = self.power_timeouts();
        format!(
            "{{\"reply\":\"power_config\",\"lock_after_secs\":{lock_after_secs},\"suspend_after_secs\":{suspend_after_secs}}}"
        )
    }

    fn configure_power_request(&mut self, request: &BTreeMap<String, Value>) -> Result<(), String> {
        let (mut lock_secs, mut suspend_secs) = self.power_timeouts();
        if let Some(value) = request.get("lock_after_secs") {
            let Value::Number(secs) = value else {
                return Err("lock_after_secs must be a whole number".into());
            };
            if !(0..=7200).contains(secs) {
                return Err(format!("lock_after_secs must be 0..=7200, not {secs}"));
            }
            lock_secs = *secs as u32;
        }
        if let Some(value) = request.get("suspend_after_secs") {
            let Value::Number(secs) = value else {
                return Err("suspend_after_secs must be a whole number".into());
            };
            if !(0..=14400).contains(secs) {
                return Err(format!("suspend_after_secs must be 0..=14400, not {secs}"));
            }
            suspend_secs = *secs as u32;
        }
        self.configure_power(lock_secs, suspend_secs);
        Ok(())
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

fn ok_reply() -> String {
    "{\"reply\":\"ok\"}".to_string()
}

fn error_reply(message: &str) -> String {
    format!("{{\"reply\":\"error\",\"message\":{}}}", quote(message))
}

pub(crate) fn error_reply_with_code(code: &str, message: &str) -> String {
    format!(
        "{{\"reply\":\"error\",\"code\":{},\"message\":{}}}",
        quote(code),
        quote(message)
    )
}
