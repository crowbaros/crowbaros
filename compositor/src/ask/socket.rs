use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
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
    json::{Value, parse_object_nested, quote},
    log,
    model::ask_act::ASK_DEPTH,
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
        self.asks.listen(RootHelperListener { listener, uid });
        Ok(())
    }

    pub(crate) fn accept_root_helper(&mut self) {
        loop {
            let Some(listener) = self.asks.listener() else {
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
            if self.asks.connections_held() >= MAX_ROOT_CONNECTIONS {
                log::warning!("refused a root helper connection: already at {MAX_ROOT_CONNECTIONS}");
                continue;
            }
            if stream.set_nonblocking(true).is_err() {
                continue;
            }
            let id = self.asks.next_connection_id();
            if self
                .event_loop
                .add(stream.as_fd(), Token::RootHelper(id), false)
                .is_err()
            {
                continue;
            }
            log::info!("root helper connected id={id}");
            self.asks.add_connection(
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
        if let Some(connection) = self.asks.connection_mut(id) {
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
                let Some(connection) = self.asks.connection_mut(id) else {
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
            let Some(connection) = self.asks.connection_mut(id) else {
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
        let request = match parse_object_nested(message, ASK_DEPTH) {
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
                let act = match Sent::read(request.get("act")) {
                    Ok(act) => act,
                    Err(error) => return Some(error_reply(&format!("ask requires an act: {error}"))),
                };
                if self.has_ask(conn_id, &id) {
                    return Some(error_reply("an ask with that id is already open"));
                }
                // Global stop overrides YOLO mode and root allowances so stopped threads cannot ask or pass.
                if caller.is_thread() && self.agent_input_stopped() {
                    return Some(decision_reply(&id, "no", Some("stopped"), &act));
                }
                if !act.requires_person()
                    && let Some(reason) = self.root_passes(&caller)
                {
                    log::info!("an act as root passes with no ask id={id} by={reason}");
                    return Some(decision_reply(&id, "yes", Some(reason), &act));
                }
                // Refuse asks if no trusted font loaded so the person can never approve an invisible act.
                if !self.asks.fonts().has_fonts() {
                    return Some(decision_reply(&id, "no", Some("no-trusted-fonts"), &act));
                }
                // Separate queue bound keeps thread asks from starving the person's own asks.
                let full = if caller.is_thread() {
                    self.asks.thread_asks_waiting() >= MAX_QUEUED_THREAD_ASKS
                } else {
                    self.asks.person_asks_waiting() >= MAX_QUEUED_ASKS
                };
                if full {
                    return Some(error_reply("too many asks are waiting"));
                }
                let pending = PendingAsk {
                    tone: None,
                    conn_id,
                    id,
                    act: AskAct::Sent(act),
                    caller,
                    own: None,
                };
                if pending.caller.is_thread() {
                    log::info!("a thread's ask waits id={}", pending.id);
                    self.asks.thread_ask_waits(pending);
                } else {
                    // Preempt any active thread ask so the person's own ask renders immediately.
                    if self.asks.shows_thread_ask() {
                        self.demote_active_thread_ask();
                    }
                    self.asks.person_ask_waits(pending);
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
                let act = match Sent::read(request.get("act")) {
                    Ok(act) => AskAct::Sent(act),
                    Err(error) => return Some(error_reply(&format!("update requires an act: {error}"))),
                };
                if self.asks.shows(conn_id, id) {
                    self.reset_active_ask_dwell();
                    if let Some(active) = self.asks.active_mut() {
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
                if let Some(queued) = self.asks.waiting_mut(conn_id, id) {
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
            "yolo" => {
                if let Err(err) = only(&["state", "until"], &request) {
                    return Some(error_reply(&err));
                }
                let until = match request.get("until") {
                    None => None,
                    Some(Value::Number(until)) if *until > 0 => Some(*until),
                    Some(_) => return Some(error_reply("yolo's until is a Unix time in whole seconds")),
                };
                let record = match (request.get("state"), until) {
                    (Some(Value::String(s)), _) if s == "on" => Yolo::On { until },
                    (Some(Value::String(s)), None) if s == "off" => Yolo::Off,
                    (Some(Value::String(s)), Some(_)) if s == "off" => {
                        return Some(error_reply("yolo off takes no until"));
                    }
                    _ => return Some(error_reply("yolo requires state \"on\" or \"off\"")),
                };
                self.send_root_helper(conn_id, &ok_reply());
                self.yolo_recorded(conn_id, record);
                None
            }
            _ => Some(error_reply(&format!("no op {op:?}"))),
        }
    }

    fn has_ask(&self, conn_id: u64, id: &str) -> bool {
        self.asks.has_ask(conn_id, id)
    }

    fn cancel_ask(&mut self, conn_id: u64, id: &str) -> bool {
        if self.asks.shows(conn_id, id) {
            self.dismiss_active_ask();
            return true;
        }
        self.asks.forget_waiting(conn_id, id)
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
