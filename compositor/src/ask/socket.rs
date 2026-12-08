use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read, Write},
    os::{
        fd::AsFd,
        unix::{fs::PermissionsExt, net::UnixListener},
    },
    path::Path,
};

use super::*;
use crate::{
    State,
    connections::peer_uid,
    event_loop::{Readiness, Token},
    frames::{self, TooLong, Unread},
    json::{Value, parse_object, quote},
    log,
};

impl State {
    /// Listens for the root helper's ask socket at `socket`, accepting `uid`
    /// alone (UID 0 in Base, checked via `SO_PEERCRED`).
    pub fn listen_for_root_helper(&mut self, socket: &Path, uid: u32) -> io::Result<()> {
        let listener = root_helper_listener(socket)?;
        // Preload trusted fonts at startup so the first ask doesn't stall the event loop and missing fonts log immediately.
        if !self.asks.fonts().has_fonts() {
            log::error!("no root-owned system font could be loaded: every ask is refused");
        }
        self.event_loop
            .add(listener.as_fd(), Token::RootHelperListener, false)?;
        self.asks.listener = Some(RootHelperListener { listener, uid });
        Ok(())
    }

    pub(crate) fn accept_root_helper(&mut self) {
        loop {
            let Some(listener) = &self.asks.listener else {
                return;
            };
            let expected_uid = listener.uid;
            let (stream, _) = match listener.listener.accept() {
                Ok(accepted) => accepted,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return,
                Err(error) => {
                    log::warning!("the root helper ask channel could not accept: {error}");
                    return;
                }
            };
            match peer_uid(&stream) {
                Ok(peer) if peer == expected_uid => {}
                Ok(peer) => {
                    log::warning!("refused a peer with the wrong user ID {peer} (root helper)");
                    continue;
                }
                Err(error) => {
                    log::warning!("could not read a root helper peer's user ID: {error}");
                    continue;
                }
            }
            if self.asks.connections.len() >= MAX_ROOT_CONNECTIONS {
                log::warning!("refused a root helper connection: already at {MAX_ROOT_CONNECTIONS}");
                continue;
            }
            if stream.set_nonblocking(true).is_err() {
                continue;
            }
            self.asks.next_conn += 1;
            let id = self.asks.next_conn;
            if self
                .event_loop
                .add(stream.as_fd(), Token::RootHelper(id), false)
                .is_err()
            {
                continue;
            }
            log::info!("root helper connected id={id}");
            self.asks.connections.insert(
                id,
                RootHelperConnection {
                    versioned: false,
                    stream,
                    input: Unread::default(),
                    output: Vec::new(),
                    writing: false,
                },
            );
        }
    }

    pub(crate) fn root_helper_ready(&mut self, id: u64, readiness: Readiness) {
        let mut close = readiness.hung_up && !readiness.readable;
        if let Some(connection) = self.asks.connections.get_mut(&id) {
            let mut buffer = [0u8; 4096];
            loop {
                if connection.input.len() >= MAX_ASK_FRAME * 2 {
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
        if self.drain_root_helper_input(id) {
            close = true;
        }
        if !close {
            close = !self.flush_root_helper(id);
        }
        if close {
            self.close_root_helper(id);
        }
    }

    fn drain_root_helper_input(&mut self, id: u64) -> bool {
        loop {
            let message = {
                let Some(connection) = self.asks.connections.get_mut(&id) else {
                    return false;
                };
                match connection.input.take(MAX_ASK_FRAME) {
                    Ok(Some(message)) => message,
                    Ok(None) => return false,
                    Err(TooLong(length)) => {
                        log::warning!(
                            "closed root helper connection id={id}: frame of {length} bytes exceeds {MAX_ASK_FRAME}"
                        );
                        return true;
                    }
                }
            };
            let Some(connection) = self.asks.connections.get_mut(&id) else {
                return false;
            };
            if !connection.versioned {
                if frames::stated_version(&message) != Some(i64::from(VERSION)) {
                    log::warning!("closed root helper connection id={id}: first frame did not state version {VERSION}");
                    return true;
                }
                connection.versioned = true;
                self.send_root_helper(id, &frames::version(VERSION));
                continue;
            }
            match std::str::from_utf8(&message) {
                Ok(text) => {
                    if let Some(reply) = self.handle_root_helper_request(id, text) {
                        self.send_root_helper(id, &reply);
                    }
                }
                Err(_) => self.send_root_helper(id, &error_reply("the request is not UTF-8")),
            }
        }
    }

    fn handle_root_helper_request(&mut self, conn_id: u64, message: &str) -> Option<String> {
        let request = match parse_object(message) {
            Ok(req) => req,
            Err(error) => return Some(error_reply(&format!("not a request: {error}"))),
        };
        let op = match request.get("op") {
            Some(Value::String(op)) => op.as_str(),
            _ => return Some(error_reply("a request names its op")),
        };
        let only = |fields: &[&str], req: &BTreeMap<String, Value>| -> Result<(), String> {
            match req.keys().find(|key| *key != "op" && !fields.contains(&key.as_str())) {
                Some(key) => Err(format!("{op} takes no field {key:?}")),
                None => Ok(()),
            }
        };
        match op {
            "ask" => {
                if let Err(err) = only(&["id", "caller", "thread", "act"], &request) {
                    return Some(error_reply(&err));
                }
                let id = match request.get("id") {
                    Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_ID_BYTES => s.clone(),
                    _ => return Some(error_reply("ask requires a non-empty string id")),
                };
                let caller = match (request.get("caller"), request.get("thread")) {
                    (Some(Value::String(s)), None) if s == "person" => AskCaller::Person,
                    (Some(Value::String(s)), Some(Value::String(thread))) if s == "thread" => {
                        if !is_valid_thread_id(thread) {
                            return Some(error_reply("ask names no valid thread"));
                        }
                        AskCaller::Thread(thread.clone())
                    }
                    (Some(Value::String(s)), _) if s == "thread" => {
                        return Some(error_reply("a thread's ask names its thread"));
                    }
                    (Some(Value::String(s)), _) if s == "person" => {
                        return Some(error_reply("the person's ask names no thread"));
                    }
                    _ => return Some(error_reply("ask requires caller \"person\" or \"thread\"")),
                };
                let act = match request.get("act") {
                    Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_ACT_BYTES => s.clone(),
                    _ => return Some(error_reply("ask requires a non-empty canonical act")),
                };
                if self.has_ask(conn_id, &id) {
                    return Some(error_reply("an ask with that id is already open"));
                }
                // Global stop overrides YOLO mode and root allowances so stopped threads cannot ask or pass.
                if caller.is_thread() && self.agent_input.global_stop {
                    return Some(decision_reply(&id, "no", Some("stopped"), &act));
                }
                if let Some(reason) = self.root_passes(&caller) {
                    log::info!("an act as root passes with no ask id={id} by={reason}");
                    return Some(decision_reply(&id, "yes", Some(reason), &act));
                }
                // Refuse asks if no trusted font loaded so the person can never approve an invisible act.
                if !self.asks.fonts().has_fonts() {
                    return Some(decision_reply(&id, "no", Some("no-trusted-fonts"), &act));
                }
                // Separate queue bound keeps thread asks from starving the person's own asks.
                let full = if caller.is_thread() {
                    self.asks.thread_queue.len() >= MAX_QUEUED_THREAD_ASKS
                } else {
                    self.asks.queue.len() >= MAX_QUEUED_ASKS
                };
                if full {
                    return Some(error_reply("too many asks are waiting"));
                }
                let pending = PendingAsk {
                    conn_id,
                    id,
                    act,
                    caller,
                    own: None,
                };
                if pending.caller.is_thread() {
                    log::info!("a thread's ask waits id={}", pending.id);
                    self.asks.thread_queue.push_back(pending);
                } else {
                    // Preempt any active thread ask so the person's own ask renders immediately.
                    if self.asks.active.as_ref().is_some_and(|a| a.caller.is_thread()) {
                        self.demote_active_thread_ask();
                    }
                    self.asks.queue.push_back(pending);
                }
                self.ask_pick_next();
                None
            }
            "update" => {
                if let Err(err) = only(&["id", "act"], &request) {
                    return Some(error_reply(&err));
                }
                let id = match request.get("id") {
                    Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_ID_BYTES => s.as_str(),
                    _ => return Some(error_reply("update requires a non-empty string id")),
                };
                let act = match request.get("act") {
                    Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_ACT_BYTES => s.clone(),
                    _ => return Some(error_reply("update requires a non-empty canonical act")),
                };
                if self
                    .asks
                    .active
                    .as_ref()
                    .is_some_and(|a| a.conn_id == conn_id && a.id == id)
                {
                    self.reset_active_ask_dwell();
                    if let Some(active) = self.asks.active.as_mut() {
                        active.act = act;
                        active.scroll_y = 0;
                        active.pressed = None;
                        active.dragging_scrollbar = false;
                    }
                    self.rebuild_active_ask_layout_and_render();
                    self.reconcile_ask_dwell();
                    self.queue_redraw_all();
                    return Some(ok_reply());
                }
                if let Some(queued) = self
                    .asks
                    .queue
                    .iter_mut()
                    .chain(self.asks.thread_queue.iter_mut())
                    .find(|q| q.conn_id == conn_id && q.id == id)
                {
                    queued.act = act;
                    return Some(ok_reply());
                }
                Some(error_reply("no such ask"))
            }
            "cancel" => {
                if let Err(err) = only(&["id"], &request) {
                    return Some(error_reply(&err));
                }
                let id = match request.get("id") {
                    Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_ID_BYTES => s.as_str(),
                    _ => return Some(error_reply("cancel requires a non-empty string id")),
                };
                if self.cancel_ask(conn_id, id) {
                    Some(ok_reply())
                } else {
                    Some(error_reply("no such ask"))
                }
            }
            _ => Some(error_reply(&format!("no op {op:?}"))),
        }
    }

    fn has_ask(&self, conn_id: u64, id: &str) -> bool {
        self.asks
            .active
            .as_ref()
            .is_some_and(|a| a.conn_id == conn_id && a.id == id)
            || self
                .asks
                .queue
                .iter()
                .chain(self.asks.thread_queue.iter())
                .any(|q| q.conn_id == conn_id && q.id == id)
    }

    fn cancel_ask(&mut self, conn_id: u64, id: &str) -> bool {
        if self
            .asks
            .active
            .as_ref()
            .is_some_and(|a| a.conn_id == conn_id && a.id == id)
        {
            self.dismiss_active_ask();
            return true;
        }
        let before = self.asks.queue.len() + self.asks.thread_queue.len();
        self.asks.queue.retain(|q| !(q.conn_id == conn_id && q.id == id));
        self.asks.thread_queue.retain(|q| !(q.conn_id == conn_id && q.id == id));
        self.asks.queue.len() + self.asks.thread_queue.len() != before
    }

    pub(super) fn send_root_helper(&mut self, id: u64, message: &str) {
        if let Some(connection) = self.asks.connections.get_mut(&id) {
            let frame = frames::frame(message);
            connection.output.extend_from_slice(&frame);
        }
    }

    pub(super) fn flush_root_helper(&mut self, id: u64) -> bool {
        let Some(connection) = self.asks.connections.get_mut(&id) else {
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
        if connection.output.len() > MAX_ASK_PENDING {
            log::warning!("closed root helper connection id={id} that reads no replies");
            return false;
        }
        let waiting = !connection.output.is_empty();
        if waiting != connection.writing {
            connection.writing = waiting;
            let _ = self
                .event_loop
                .set_writable(connection.stream.as_fd(), Token::RootHelper(id), waiting);
        }
        true
    }

    pub(super) fn close_root_helper(&mut self, id: u64) {
        if let Some(connection) = self.asks.connections.remove(&id) {
            self.event_loop.remove(connection.stream.as_fd());
            log::info!("root helper disconnected id={id}");
        }
        self.asks.queue.retain(|q| q.conn_id != id);
        self.asks.thread_queue.retain(|q| q.conn_id != id);
        if self.asks.active.as_ref().is_some_and(|a| a.conn_id == id) {
            self.dismiss_active_ask();
        }
    }
}

fn root_helper_listener(socket: &Path) -> io::Result<UnixListener> {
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
    r#"{"reply":"ok"}"#.into()
}

fn error_reply(message: &str) -> String {
    format!(r#"{{"reply":"error","message":{}}}"#, quote(message))
}
