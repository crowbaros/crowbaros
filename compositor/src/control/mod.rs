//! The shell's control channel: how the shell learns which windows exist and
//! on which workspace, asks the compositor to show a workspace or a window,
//! and moves the keyboard to the Agent's surface and back (see `agent.rs`).
//! The unlock authority's socket is served here too.
//!
//! Each is a path socket of its own, checked against one user ID as the
//! shell's Wayland socket is. Both speak the framing in
//! `frames.rs`: each message a length and then JSON, and the
//! version stated in the first frame. The set of requests is fixed, and none
//! runs a command or loads code. The README lists every message, under "The
//! control channel".
//!
//! Each request gets one reply. The compositor also sends the shell events,
//! at any time, with no reply. The unlock authority may send `lock`,
//! `unlock`, an identity check's three requests, whose replies wait for the
//! person, and `tell_programs` and `program`, whose replies wait for the next
//! process to ask about, and is sent no events. Where it listens, the shell's
//! `unlock` is refused. A `lock` is answered once every display
//! shows the session locked, and the connection is sent nothing in between
//! (see `lock.rs`).
//!
//! A request is at most [`MAX_FRAME`] bytes. A connection that sends a longer
//! one, or reads no replies until [`MAX_PENDING`] bytes wait for it, is
//! closed. The shell may hold [`MAX_CONNECTIONS`] at once.

use std::{
    fs, io,
    io::Read,
    os::{
        fd::AsFd,
        unix::{fs::PermissionsExt, net::UnixListener},
    },
    path::Path,
};

use crate::{
    State,
    connections::peer_uid,
    event_loop::{Readiness, Token},
    frames::{self, TooLong, Unread},
    json::quote,
    lock::LOCK_SHOWN_WITHIN,
    log,
    model::control::{ChannelKind, ControlConnection, ControlListener},
};

pub use crate::model::{control::MAX_PENDING, ids::window_id};

mod requests;
mod shares;

/// The protocol version the control channel and the unlock authority's socket
/// speak. A peer states it in its first frame, and is closed if it states
/// another.
pub const VERSION: u32 = 1;
/// The longest request, in bytes, not counting its length.
pub const MAX_FRAME: usize = 4096;
/// How many control connections the shell may hold at once.
pub const MAX_CONNECTIONS: usize = 4;

impl State {
    /// Listens for the shell's control channel at `socket`, from the user ID
    /// `uid` alone.
    pub fn listen_for_control(&mut self, socket: &Path, uid: u32) -> io::Result<()> {
        let listener = control_listener(socket)?;
        self.event_loop.add(listener.as_fd(), Token::ControlListener, false)?;
        self.controls
            .listen(ChannelKind::Shell, ControlListener { listener, uid });
        Ok(())
    }

    /// Listens for the unlock authority at `socket`, from the user ID `uid`
    /// alone. Once it does, only the authority unlocks the session: the
    /// shell's word is not enough (see `lock.rs`).
    pub fn listen_for_unlock_authority(&mut self, socket: &Path, uid: u32) -> io::Result<()> {
        let listener = control_listener(socket)?;
        self.event_loop.add(listener.as_fd(), Token::AuthorityListener, false)?;
        self.controls
            .listen(ChannelKind::Authority, ControlListener { listener, uid });
        Ok(())
    }

    pub(crate) fn accept_control(&mut self, kind: ChannelKind) {
        let part = kind.label();
        loop {
            let Some(control) = self.controls.listener(kind) else {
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
            let held = self.controls.held_by(kind);
            if held >= MAX_CONNECTIONS {
                log::warning!("refused a {part} connection: it holds {MAX_CONNECTIONS}");
                continue;
            }
            if stream.set_nonblocking(true).is_err() {
                continue;
            }
            let id = self.controls.next_id();
            if self.event_loop.add(stream.as_fd(), Token::Control(id), false).is_err() {
                continue;
            }
            log::info!("{part} connected id={id}");
            self.controls.insert(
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
                    told_root: crate::model::ask::RootState::default(),
                    follows: None,
                    previews: Vec::new(),
                    held: None,
                },
            );
        }
    }

    pub(crate) fn control_ready(&mut self, id: u64, readiness: Readiness) {
        let mut close = readiness.hung_up && !readiness.readable;
        if let Some(connection) = self.controls.connection_mut(id) {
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
                let Some(connection) = self.controls.connection_mut(id) else {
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
            let Some(connection) = self.controls.connection_mut(id) else {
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
                    ChannelKind::Shell => Some(self.control_request(id, text)),
                    ChannelKind::Authority => self.authority_request(id, text),
                },
                Err(_) => Some(error_reply("the request is not UTF-8")),
            };
            if let Some(reply) = reply {
                self.send_control(id, &reply);
            }
        }
    }

    /// Sends each shell connection the snapshot, where it changed from what
    /// the connection was last told. The event loop calls it once a turn.
    pub(crate) fn tell_shell_of_changes(&mut self) {
        if !self.controls.anyone_hears_events() {
            return;
        }
        self.end_workspace_previews_where(|state, preview| !state.preview_allowed(preview));
        let snapshot = self.snapshot_fields();
        let ids = self
            .controls
            .ids_where(|connection| connection.hears_events() && connection.told.as_ref() != Some(&snapshot));
        for id in ids {
            self.send_control(id, &format!("{{\"event\":\"snapshot\",{snapshot}}}"));
            if let Some(connection) = self.controls.connection_mut(id) {
                connection.told = Some(snapshot.clone());
            }
            if !self.flush_control(id) {
                self.close_control(id);
            }
        }
        self.tell_where_followed_windows_are();
        let shares_key = (
            self.shares.allowances_json(),
            self.shares.turn_uses_json(),
            self.agent_active_uses_json(),
            self.active_streams_json(),
            self.agent_input_stopped(),
        );
        let share_ids = self
            .controls
            .ids_where(|connection| connection.hears_events() && connection.told_shares != shares_key);
        let asks = self.waiting_ask_owners();
        let ask_ids = self
            .controls
            .ids_where(|connection| connection.hears_events() && connection.told_asks.as_ref() != Some(&asks));
        if !ask_ids.is_empty() {
            let threads: Vec<String> = asks.iter().map(|thread| quote(thread)).collect();
            let event = format!(r#"{{"event":"asks","threads":[{}]}}"#, threads.join(","));
            for id in ask_ids {
                self.send_control(id, &event);
                if let Some(connection) = self.controls.connection_mut(id) {
                    connection.told_asks = Some(asks.clone());
                }
                if !self.flush_control(id) {
                    self.close_control(id);
                }
            }
        }
        let root = self.root_state();
        let root_ids = self
            .controls
            .ids_where(|connection| connection.hears_events() && connection.told_root != root);
        if !root_ids.is_empty() {
            let threads: Vec<String> = root.allowances.iter().map(|thread| quote(thread)).collect();
            let until = root.until.map_or(String::new(), |until| format!(r#","until":{until}"#));
            let event = format!(
                r#"{{"event":"root","yolo":{}{until},"allowances":[{}]}}"#,
                root.yolo,
                threads.join(",")
            );
            for id in root_ids {
                self.send_control(id, &event);
                if let Some(connection) = self.controls.connection_mut(id) {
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
                if let Some(connection) = self.controls.connection_mut(id) {
                    connection.told_shares = shares_key.clone();
                }
                if !self.flush_control(id) {
                    self.close_control(id);
                }
            }
        }
    }

    /// Sends each connection where the window it follows is, where that
    /// changed. A window that closed is followed no more.
    fn tell_where_followed_windows_are(&mut self) {
        for id in self.controls.ids_where(|connection| connection.follows.is_some()) {
            let Some((window, told)) = self.controls.connection(id).and_then(|held| held.follows.clone()) else {
                continue;
            };
            let (event, there) = self.window_bounds_event(window);
            if told.as_ref() == Some(&event) {
                continue;
            }
            self.send_control(id, &event);
            if let Some(connection) = self.controls.connection_mut(id) {
                connection.follows = there.then_some((window, Some(event)));
            }
            if !self.flush_control(id) {
                self.close_control(id);
            }
        }
    }

    /// Queues a message for a connection, as one frame: behind its held
    /// `lock` reply, if one waits, so that what it hears keeps its order.
    fn send_control(&mut self, id: u64, message: &str) {
        self.controls.queue(id, message);
    }

    /// Sends the connections that wait on a `lock` what they were held,
    /// once every display shows the session locked. The event loop calls it
    /// once a turn, after its draws.
    pub(crate) fn answer_locks_shown(&mut self) {
        let ids = self.controls.ids_where(|connection| connection.held.is_some());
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
            .connection(id)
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
        if !self.controls.release(&mut self.event_loop, id) {
            return;
        }
        if !self.flush_control(id) {
            self.close_control(id);
        }
    }

    /// Writes what waits for a connection. False if it must be closed.
    fn flush_control(&mut self, id: u64) -> bool {
        self.controls.flush(&mut self.event_loop, id)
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
