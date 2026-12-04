//! Real Wayland test clients for `crowbar_agent_context_v1` and
//! `crowbar_agent_ops_v1` (ADR 0047, #540).
#![allow(dead_code)]

use std::{
    collections::BTreeMap,
    io::Read,
    os::fd::OwnedFd,
    path::Path,
    time::{Duration, Instant},
};

use fulcrum_wire::{
    ArgReader, ConnectionError, NewId,
    protocol::{
        crowbar_agent_v1::{
            crowbar_agent_clipboard_read_v1, crowbar_agent_context_v1, crowbar_agent_op_v1, crowbar_agent_ops_v1,
        },
        wayland::wl_display,
    },
};

use super::capture::{LeverWayland, RawWayland, ThreadSocket, WireFailure};

const DISPLAY_ID: u32 = 1;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextDisplay {
    pub name: String,
    pub width: i32,
    pub height: i32,
    pub x: i32,
    pub y: i32,
    pub scale: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextWindow {
    pub id: String,
    pub app_id: String,
    pub title: String,
    pub workspace: u32,
    pub display: Option<String>,
    pub mode: u32,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub attention: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContextState {
    pub workspace: u32,
    pub active_window: Option<String>,
    pub locked: bool,
    pub pointer_display: Option<String>,
    pub displays: BTreeMap<String, ContextDisplay>,
    pub windows: BTreeMap<String, ContextWindow>,
}

impl ContextState {
    pub fn apply(&mut self, event: crowbar_agent_context_v1::Event) -> bool {
        match event {
            crowbar_agent_context_v1::Event::State {
                workspace,
                active_window,
                locked,
                pointer_display,
            } => {
                self.workspace = workspace;
                self.active_window = active_window;
                self.locked = locked != 0;
                self.pointer_display = pointer_display;
                false
            }
            crowbar_agent_context_v1::Event::Display {
                name,
                width,
                height,
                x,
                y,
                scale,
            } => {
                self.displays.insert(
                    name.clone(),
                    ContextDisplay {
                        name,
                        width,
                        height,
                        x,
                        y,
                        scale,
                    },
                );
                false
            }
            crowbar_agent_context_v1::Event::DisplayRemoved { name } => {
                self.displays.remove(&name);
                false
            }
            crowbar_agent_context_v1::Event::Window {
                id,
                app_id,
                title,
                workspace,
                display,
                mode,
                x,
                y,
                width,
                height,
                attention,
            } => {
                self.windows.insert(
                    id.clone(),
                    ContextWindow {
                        id,
                        app_id,
                        title,
                        workspace,
                        display,
                        mode,
                        x,
                        y,
                        width,
                        height,
                        attention: attention != 0,
                    },
                );
                false
            }
            crowbar_agent_context_v1::Event::WindowClosed { id } => {
                self.windows.remove(&id);
                false
            }
            crowbar_agent_context_v1::Event::Done => true,
        }
    }

    pub fn window_by_title(&self, title: &str) -> Option<&ContextWindow> {
        self.windows.values().find(|w| w.title == title)
    }
}

/// Standalone `crowbar_agent_context_v1` watcher on either Lever's manager
/// socket or a thread's Wayland socket.
pub struct ContextWatcher {
    raw: RawWayland,
    context_id: u32,
    pub state: ContextState,
    pub batches_received: usize,
}

impl ContextWatcher {
    pub fn connect(path: &Path) -> Result<Self, WireFailure> {
        let mut raw = RawWayland::connect(path)?;
        let sync_id = raw.alloc_id();
        raw.send(
            DISPLAY_ID,
            wl_display::Request::Sync {
                callback: NewId(sync_id),
            },
        )?;
        loop {
            let Some(msg) = raw.next_event(DEFAULT_TIMEOUT)? else {
                return Err(WireFailure::Timeout("context initial roundtrip"));
            };
            if msg.header.object == sync_id {
                break;
            }
        }
        let context_id = raw.bind_global(crowbar_agent_context_v1::NAME, 1)?;
        let mut watcher = Self {
            raw,
            context_id,
            state: ContextState::default(),
            batches_received: 0,
        };
        watcher.wait_next_batch(DEFAULT_TIMEOUT)?;
        Ok(watcher)
    }

    pub fn wait_next_batch(&mut self, timeout: Duration) -> Result<bool, WireFailure> {
        let deadline = Instant::now() + timeout;
        loop {
            let now = Instant::now();
            if now >= deadline {
                return Ok(false);
            }
            let Some(msg) = self.raw.next_event(deadline - now)? else {
                return Ok(false);
            };
            if msg.header.object == self.context_id {
                let mut reader = ArgReader::new(&msg.body, self.raw.fds());
                let ev = crowbar_agent_context_v1::Event::decode(msg.header.opcode, &mut reader)
                    .map_err(|e| WireFailure::Connection(ConnectionError::Decode(e)))?;
                if self.state.apply(ev) {
                    self.batches_received += 1;
                    return Ok(true);
                }
            }
        }
    }

    pub fn refresh(&mut self) -> Result<&ContextState, WireFailure> {
        self.raw.send(self.context_id, crowbar_agent_context_v1::Request::Refresh)?;
        let sync_id = self.raw.alloc_id();
        self.raw.send(
            DISPLAY_ID,
            wl_display::Request::Sync {
                callback: NewId(sync_id),
            },
        )?;
        let deadline = Instant::now() + DEFAULT_TIMEOUT;
        loop {
            let now = Instant::now();
            if now >= deadline {
                return Err(WireFailure::Timeout("context refresh"));
            }
            let Some(msg) = self.raw.next_event(deadline - now)? else {
                return Err(WireFailure::Timeout("context refresh"));
            };
            if msg.header.object == sync_id {
                return Ok(&self.state);
            }
            if msg.header.object == self.context_id {
                let mut reader = ArgReader::new(&msg.body, self.raw.fds());
                let ev = crowbar_agent_context_v1::Event::decode(msg.header.opcode, &mut reader)
                    .map_err(|e| WireFailure::Connection(ConnectionError::Decode(e)))?;
                if self.state.apply(ev) {
                    self.batches_received += 1;
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadOpsEvent {
    ShareTake { kind: String, target: Option<String> },
    Hold { window_id: String, active: bool },
    Stop { active: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpOutcome {
    Done { drawn: bool },
    Refused { reason: u32, message: String },
}

impl OpOutcome {
    pub fn reason_str(&self) -> Option<&'static str> {
        use crowbar_agent_op_v1::reason;
        match self {
            OpOutcome::Done { .. } => None,
            OpOutcome::Refused { reason: r, .. } => Some(match *r {
                reason::NOT_SHARED => "not_shared",
                reason::STEPPED_IN => "stepped_in",
                reason::IN_USE => "in_use",
                reason::LOCKED => "locked",
                reason::STOPPED => "stopped",
                reason::NOT_FOUND => "not_found",
                reason::NOT_VISIBLE => "not_visible",
                reason::INVALID_REQUEST => "invalid_request",
                reason::BUSY => "busy",
                _ => "unavailable",
            }),
        }
    }

    pub fn is_done(&self) -> bool {
        matches!(self, OpOutcome::Done { .. })
    }

    pub fn drawn(&self) -> bool {
        matches!(self, OpOutcome::Done { drawn: true })
    }
}

#[derive(Debug)]
pub struct ClipboardReadFds {
    pub clipboard: Option<Option<(String, OwnedFd)>>,
    pub selection: Option<Option<(String, OwnedFd)>>,
}

#[derive(Debug)]
pub enum ClipboardReadOutcome {
    Ok(ClipboardReadFds),
    Refused { reason: u32, message: String },
}

pub fn read_all_fd(fd: OwnedFd, timeout: Duration) -> Vec<u8> {
    let mut file = std::fs::File::from(fd);
    let _ = rustix::fs::fcntl_setfl(&file, rustix::fs::OFlags::NONBLOCK);
    let deadline = Instant::now() + timeout;
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match file.read(&mut buf) {
            Ok(0) => return out,
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                let now = Instant::now();
                if now >= deadline {
                    return out;
                }
                let wait = (deadline - now).min(Duration::from_millis(25));
                let mut fds = [rustix::event::PollFd::new(&file, rustix::event::PollFlags::IN)];
                let ts = rustix::event::Timespec {
                    tv_sec: wait.as_secs() as i64,
                    tv_nsec: wait.subsec_nanos() as i64,
                };
                let _ = rustix::event::poll(&mut fds, Some(&ts));
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return out,
        }
    }
}

/// Real Wayland client of a thread's socket speaking `crowbar_agent_ops_v1`
/// and `crowbar_agent_context_v1` (can be Lever OR any non-Lever program the
/// thread runs).
pub struct ThreadOpsClient {
    raw: RawWayland,
    ops_id: u32,
    context_id: u32,
    pub context: ContextState,
    pub events: Vec<ThreadOpsEvent>,
    completed_ops: BTreeMap<u32, OpOutcome>,
}

impl ThreadOpsClient {
    pub fn connect(path: &Path) -> Result<Self, WireFailure> {
        let mut raw = RawWayland::connect(path)?;
        let sync_id = raw.alloc_id();
        raw.send(
            DISPLAY_ID,
            wl_display::Request::Sync {
                callback: NewId(sync_id),
            },
        )?;
        loop {
            let Some(msg) = raw.next_event(DEFAULT_TIMEOUT)? else {
                return Err(WireFailure::Timeout("thread ops initial roundtrip"));
            };
            if msg.header.object == sync_id {
                break;
            }
        }
        let ops_id = raw.bind_global(crowbar_agent_ops_v1::NAME, 1)?;
        let context_id = raw.bind_global(crowbar_agent_context_v1::NAME, 1)?;
        let mut client = Self {
            raw,
            ops_id,
            context_id,
            context: ContextState::default(),
            events: Vec::new(),
            completed_ops: BTreeMap::new(),
        };
        // Roundtrip to receive initial context snapshot and any initial stop/hold events.
        client.roundtrip()?;
        Ok(client)
    }

    fn handle_msg(&mut self, msg: fulcrum_wire::Incoming) -> Result<(), WireFailure> {
        if msg.header.object == self.ops_id {
            let mut reader = ArgReader::new(&msg.body, self.raw.fds());
            let ev = crowbar_agent_ops_v1::Event::decode(msg.header.opcode, &mut reader)
                .map_err(|e| WireFailure::Connection(ConnectionError::Decode(e)))?;
            match ev {
                crowbar_agent_ops_v1::Event::ShareTake { kind, target } => {
                    self.events.push(ThreadOpsEvent::ShareTake { kind, target });
                }
                crowbar_agent_ops_v1::Event::Hold { window_id, active } => {
                    self.events.push(ThreadOpsEvent::Hold {
                        window_id,
                        active: active != 0,
                    });
                }
                crowbar_agent_ops_v1::Event::Stop { active } => {
                    self.events.push(ThreadOpsEvent::Stop { active: active != 0 });
                }
            }
        } else if msg.header.object == self.context_id {
            let mut reader = ArgReader::new(&msg.body, self.raw.fds());
            let ev = crowbar_agent_context_v1::Event::decode(msg.header.opcode, &mut reader)
                .map_err(|e| WireFailure::Connection(ConnectionError::Decode(e)))?;
            self.context.apply(ev);
        } else {
            let mut reader = ArgReader::new(&msg.body, self.raw.fds());
            if let Ok(ev) = crowbar_agent_op_v1::Event::decode(msg.header.opcode, &mut reader) {
                let outcome = match ev {
                    crowbar_agent_op_v1::Event::Done { drawn } => OpOutcome::Done { drawn: drawn != 0 },
                    crowbar_agent_op_v1::Event::Refused { reason, message } => OpOutcome::Refused { reason, message },
                };
                self.completed_ops.insert(msg.header.object, outcome);
            }
        }
        Ok(())
    }

    pub fn roundtrip(&mut self) -> Result<(), WireFailure> {
        let sync_id = self.raw.alloc_id();
        self.raw.send(
            DISPLAY_ID,
            wl_display::Request::Sync {
                callback: NewId(sync_id),
            },
        )?;
        let deadline = Instant::now() + DEFAULT_TIMEOUT;
        loop {
            let now = Instant::now();
            if now >= deadline {
                return Err(WireFailure::Timeout("thread ops roundtrip"));
            }
            let Some(msg) = self.raw.next_event(deadline - now)? else {
                return Err(WireFailure::Timeout("thread ops roundtrip"));
            };
            if msg.header.object == sync_id {
                return Ok(());
            }
            self.handle_msg(msg)?;
        }
    }

    pub fn poll_events(&mut self, timeout: Duration) -> Result<(), WireFailure> {
        let deadline = Instant::now() + timeout;
        loop {
            let now = Instant::now();
            if now >= deadline {
                return Ok(());
            }
            match self.raw.next_event(deadline - now)? {
                Some(msg) => self.handle_msg(msg)?,
                None => return Ok(()),
            }
        }
    }

    pub fn refresh_context(&mut self) -> Result<&ContextState, WireFailure> {
        self.raw.send(self.context_id, crowbar_agent_context_v1::Request::Refresh)?;
        self.roundtrip()?;
        Ok(&self.context)
    }

    pub fn start_pointer_move(&mut self, window_id: &str, x: i32, y: i32, wait_ms: u32) -> Result<u32, WireFailure> {
        let id = self.raw.alloc_id();
        self.raw.send(
            self.ops_id,
            crowbar_agent_ops_v1::Request::PointerMove {
                id: NewId(id),
                window_id: window_id.to_string(),
                x,
                y,
                wait_ms,
            },
        )?;
        Ok(id)
    }

    pub fn pointer_move(&mut self, window_id: &str, x: i32, y: i32, wait_ms: u32) -> Result<OpOutcome, WireFailure> {
        let id = self.start_pointer_move(window_id, x, y, wait_ms)?;
        self.wait_op(id, DEFAULT_TIMEOUT)
    }

    pub fn start_pointer_button(
        &mut self,
        window_id: &str,
        button: u32,
        pressed: bool,
        wait_ms: u32,
    ) -> Result<u32, WireFailure> {
        let id = self.raw.alloc_id();
        let state = if pressed {
            crowbar_agent_ops_v1::button_state::PRESSED
        } else {
            crowbar_agent_ops_v1::button_state::RELEASED
        };
        self.raw.send(
            self.ops_id,
            crowbar_agent_ops_v1::Request::PointerButton {
                id: NewId(id),
                window_id: window_id.to_string(),
                button,
                state,
                wait_ms,
            },
        )?;
        Ok(id)
    }

    pub fn pointer_button(
        &mut self,
        window_id: &str,
        button: u32,
        pressed: bool,
        wait_ms: u32,
    ) -> Result<OpOutcome, WireFailure> {
        let id = self.start_pointer_button(window_id, button, pressed, wait_ms)?;
        self.wait_op(id, DEFAULT_TIMEOUT)
    }

    pub fn start_click(
        &mut self,
        window_id: &str,
        x: i32,
        y: i32,
        button: u32,
        count: u32,
        wait_ms: u32,
    ) -> Result<u32, WireFailure> {
        let id = self.raw.alloc_id();
        self.raw.send(
            self.ops_id,
            crowbar_agent_ops_v1::Request::Click {
                id: NewId(id),
                window_id: window_id.to_string(),
                x,
                y,
                button,
                count,
                wait_ms,
            },
        )?;
        Ok(id)
    }

    pub fn click(
        &mut self,
        window_id: &str,
        x: i32,
        y: i32,
        button: u32,
        count: u32,
        wait_ms: u32,
    ) -> Result<OpOutcome, WireFailure> {
        let id = self.start_click(window_id, x, y, button, count, wait_ms)?;
        self.wait_op(id, DEFAULT_TIMEOUT)
    }

    pub fn start_drag(
        &mut self,
        window_id: &str,
        from: (i32, i32),
        to: (i32, i32),
        button: u32,
        wait_ms: u32,
    ) -> Result<u32, WireFailure> {
        let id = self.raw.alloc_id();
        self.raw.send(
            self.ops_id,
            crowbar_agent_ops_v1::Request::Drag {
                id: NewId(id),
                window_id: window_id.to_string(),
                from_x: from.0,
                from_y: from.1,
                to_x: to.0,
                to_y: to.1,
                button,
                wait_ms,
            },
        )?;
        Ok(id)
    }

    pub fn drag(
        &mut self,
        window_id: &str,
        from: (i32, i32),
        to: (i32, i32),
        button: u32,
        wait_ms: u32,
    ) -> Result<OpOutcome, WireFailure> {
        let id = self.start_drag(window_id, from, to, button, wait_ms)?;
        self.wait_op(id, DEFAULT_TIMEOUT)
    }

    pub fn start_scroll(
        &mut self,
        window_id: &str,
        x: i32,
        y: i32,
        dx: i32,
        dy: i32,
        wait_ms: u32,
    ) -> Result<u32, WireFailure> {
        let id = self.raw.alloc_id();
        self.raw.send(
            self.ops_id,
            crowbar_agent_ops_v1::Request::Scroll {
                id: NewId(id),
                window_id: window_id.to_string(),
                x,
                y,
                dx,
                dy,
                wait_ms,
            },
        )?;
        Ok(id)
    }

    pub fn scroll(
        &mut self,
        window_id: &str,
        x: i32,
        y: i32,
        dx: i32,
        dy: i32,
        wait_ms: u32,
    ) -> Result<OpOutcome, WireFailure> {
        let id = self.start_scroll(window_id, x, y, dx, dy, wait_ms)?;
        self.wait_op(id, DEFAULT_TIMEOUT)
    }

    pub fn start_key(&mut self, window_id: &str, key: &str, wait_ms: u32) -> Result<u32, WireFailure> {
        let id = self.raw.alloc_id();
        self.raw.send(
            self.ops_id,
            crowbar_agent_ops_v1::Request::Key {
                id: NewId(id),
                window_id: window_id.to_string(),
                key: key.to_string(),
                wait_ms,
            },
        )?;
        Ok(id)
    }

    pub fn key(&mut self, window_id: &str, key: &str, wait_ms: u32) -> Result<OpOutcome, WireFailure> {
        let id = self.start_key(window_id, key, wait_ms)?;
        self.wait_op(id, DEFAULT_TIMEOUT)
    }

    pub fn start_text(&mut self, window_id: &str, text: &str, wait_ms: u32) -> Result<u32, WireFailure> {
        let id = self.raw.alloc_id();
        self.raw.send(
            self.ops_id,
            crowbar_agent_ops_v1::Request::Text {
                id: NewId(id),
                window_id: window_id.to_string(),
                text: text.to_string(),
                wait_ms,
            },
        )?;
        Ok(id)
    }

    pub fn text(&mut self, window_id: &str, text: &str, wait_ms: u32) -> Result<OpOutcome, WireFailure> {
        let id = self.start_text(window_id, text, wait_ms)?;
        self.wait_op(id, Duration::from_secs(15))
    }

    pub fn start_wait(&mut self, window_id: &str, wait_ms: u32) -> Result<u32, WireFailure> {
        let id = self.raw.alloc_id();
        self.raw.send(
            self.ops_id,
            crowbar_agent_ops_v1::Request::Wait {
                id: NewId(id),
                window_id: window_id.to_string(),
                wait_ms,
            },
        )?;
        Ok(id)
    }

    pub fn wait(&mut self, window_id: &str, wait_ms: u32) -> Result<OpOutcome, WireFailure> {
        let id = self.start_wait(window_id, wait_ms)?;
        self.wait_op(id, DEFAULT_TIMEOUT)
    }

    pub fn destroy_op(&mut self, op_id: u32) -> Result<(), WireFailure> {
        self.raw.send(op_id, crowbar_agent_op_v1::Request::Destroy)
    }

    pub fn wait_op(&mut self, op_id: u32, timeout: Duration) -> Result<OpOutcome, WireFailure> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(outcome) = self.completed_ops.remove(&op_id) {
                let _ = self.raw.send(op_id, crowbar_agent_op_v1::Request::Destroy);
                return Ok(outcome);
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(WireFailure::Timeout("agent op reply"));
            }
            let Some(msg) = self.raw.next_event(deadline - now)? else {
                return Err(WireFailure::Timeout("agent op reply"));
            };
            self.handle_msg(msg)?;
        }
    }

    pub fn read_clipboard(
        &mut self,
        kind: u32,
        source: u32,
        token: Option<&str>,
    ) -> Result<ClipboardReadOutcome, WireFailure> {
        let read_id = self.raw.alloc_id();
        self.raw.send(
            self.ops_id,
            crowbar_agent_ops_v1::Request::ReadClipboard {
                id: NewId(read_id),
                kind,
                source,
                token: token.map(str::to_string),
            },
        )?;
        let mut fds = ClipboardReadFds {
            clipboard: None,
            selection: None,
        };
        let deadline = Instant::now() + DEFAULT_TIMEOUT;
        loop {
            let now = Instant::now();
            if now >= deadline {
                return Err(WireFailure::Timeout("read_clipboard"));
            }
            let Some(msg) = self.raw.next_event(deadline - now)? else {
                return Err(WireFailure::Timeout("read_clipboard"));
            };
            if msg.header.object == read_id {
                let mut reader = ArgReader::new(&msg.body, self.raw.fds());
                let ev = crowbar_agent_clipboard_read_v1::Event::decode(msg.header.opcode, &mut reader)
                    .map_err(|e| WireFailure::Connection(ConnectionError::Decode(e)))?;
                match ev {
                    crowbar_agent_clipboard_read_v1::Event::Clipboard { mime_type, fd } => {
                        fds.clipboard = Some(Some((mime_type, fd)));
                    }
                    crowbar_agent_clipboard_read_v1::Event::ClipboardEmpty => {
                        fds.clipboard = Some(None);
                    }
                    crowbar_agent_clipboard_read_v1::Event::Selection { mime_type, fd } => {
                        fds.selection = Some(Some((mime_type, fd)));
                    }
                    crowbar_agent_clipboard_read_v1::Event::SelectionEmpty => {
                        fds.selection = Some(None);
                    }
                    crowbar_agent_clipboard_read_v1::Event::Done => {
                        let _ = self.raw.send(read_id, crowbar_agent_clipboard_read_v1::Request::Destroy);
                        return Ok(ClipboardReadOutcome::Ok(fds));
                    }
                    crowbar_agent_clipboard_read_v1::Event::Refused { reason, message } => {
                        let _ = self.raw.send(read_id, crowbar_agent_clipboard_read_v1::Request::Destroy);
                        return Ok(ClipboardReadOutcome::Refused { reason, message });
                    }
                }
            } else {
                self.handle_msg(msg)?;
            }
        }
    }
}

/// Manages a `LeverWayland` manager connection plus lazily created per-thread
/// `ThreadOpsClient`s for concise multi-thread Wayland ops tests.
pub struct LeverOpsHarness {
    pub lever: LeverWayland,
    pub sockets: BTreeMap<String, ThreadSocket>,
    pub clients: BTreeMap<String, ThreadOpsClient>,
}

impl LeverOpsHarness {
    pub fn connect(agent_wayland_socket: &Path) -> Result<Self, WireFailure> {
        Ok(Self {
            lever: LeverWayland::connect(agent_wayland_socket)?,
            sockets: BTreeMap::new(),
            clients: BTreeMap::new(),
        })
    }

    pub fn thread(&mut self, thread_id: &str) -> &mut ThreadOpsClient {
        if !self.clients.contains_key(thread_id) {
            let sock = self
                .lever
                .create_thread_socket(thread_id)
                .expect("create thread socket");
            let client = ThreadOpsClient::connect(&sock.path).expect("connect thread ops client");
            self.sockets.insert(thread_id.to_string(), sock);
            self.clients.insert(thread_id.to_string(), client);
        }
        self.clients.get_mut(thread_id).unwrap()
    }
}
