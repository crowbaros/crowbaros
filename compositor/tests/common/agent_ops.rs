//! Real Wayland test clients for `crowbar_agent_context_v1` and
//! `crowbar_agent_ops_v1` (#540).
#![allow(dead_code, reason = "not all integration binaries use every helper")]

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

use super::{
    WAIT,
    capture::{LeverWayland, RawWayland, ThreadSocket, WireFailure},
};
use std::fmt::Write as _;

const DISPLAY_ID: u32 = 1;
const DEFAULT_TIMEOUT: Duration = WAIT;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ContextDisplay {
    pub name: String,
    pub width: i32,
    pub height: i32,
    pub x: i32,
    pub y: i32,
    pub scale: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ContextWindow {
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
    pub thread: Option<String>,
    pub minimized: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ContextState {
    pub workspace: u32,
    pub visiting: Option<String>,
    pub active_window: Option<String>,
    pub locked: bool,
    pub pointer_display: Option<String>,
    pub displays: BTreeMap<String, ContextDisplay>,
    pub windows: BTreeMap<String, ContextWindow>,
}

impl ContextState {
    pub(crate) fn apply(&mut self, event: crowbar_agent_context_v1::Event) -> bool {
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
            crowbar_agent_context_v1::Event::Visiting { thread } => {
                self.visiting = thread;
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
                thread,
            } => {
                let minimized = self.windows.get(&id).is_some_and(|w| w.minimized);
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
                        thread,
                        minimized,
                    },
                );
                false
            }
            crowbar_agent_context_v1::Event::WindowMinimized { id, minimized } => {
                if let Some(window) = self.windows.get_mut(&id) {
                    window.minimized = minimized != 0;
                }
                false
            }
            crowbar_agent_context_v1::Event::WindowClosed { id } => {
                self.windows.remove(&id);
                false
            }
            crowbar_agent_context_v1::Event::Done => true,
        }
    }

    pub(crate) fn window_by_title(&self, title: &str) -> Option<&ContextWindow> {
        self.windows.values().find(|w| w.title == title)
    }
}

/// Standalone `crowbar_agent_context_v1` watcher on either Lever's manager
/// socket or a thread's Wayland socket.
pub(crate) struct ContextWatcher {
    raw: RawWayland,
    context_id: u32,
    pub state: ContextState,
    pub batches_received: usize,
}

impl ContextWatcher {
    pub(crate) fn connect(path: &Path) -> Result<Self, WireFailure> {
        Self::connect_at(path, crowbar_agent_context_v1::VERSION)
    }

    pub(crate) fn connect_at(path: &Path, version: u32) -> Result<Self, WireFailure> {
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
        let context_id = raw.bind_global(crowbar_agent_context_v1::NAME, version)?;
        let mut watcher = Self {
            raw,
            context_id,
            state: ContextState::default(),
            batches_received: 0,
        };
        watcher.wait_next_batch(DEFAULT_TIMEOUT)?;
        Ok(watcher)
    }

    pub(crate) fn wait_next_batch(&mut self, timeout: Duration) -> Result<bool, WireFailure> {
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

    pub(crate) fn refresh(&mut self) -> Result<&ContextState, WireFailure> {
        self.raw
            .send(self.context_id, crowbar_agent_context_v1::Request::Refresh)?;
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
pub(crate) enum ThreadOpsEvent {
    ShareTake { kind: String, target: Option<String> },
    Hold { window_id: String, active: bool },
    Stop { active: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OpOutcome {
    Done { drawn: bool },
    Refused { reason: u32, message: String },
}

impl OpOutcome {
    pub(crate) fn reason_str(&self) -> Option<&'static str> {
        use crowbar_agent_op_v1::reason;
        match self {
            OpOutcome::Done { .. } => None,
            OpOutcome::Refused { reason: r, .. } => Some(match *r {
                reason::NOT_SHARED => "not_shared",
                reason::PERSON_ONLY => "person_only",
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

    pub(crate) fn is_done(&self) -> bool {
        matches!(self, OpOutcome::Done { .. })
    }

    pub(crate) fn drawn(&self) -> bool {
        matches!(self, OpOutcome::Done { drawn: true })
    }
}

#[derive(Debug)]
pub(crate) struct ClipboardReadFds {
    pub clipboard: Option<Option<(String, OwnedFd)>>,
    pub selection: Option<Option<(String, OwnedFd)>>,
}

#[derive(Debug)]
pub(crate) enum ClipboardReadOutcome {
    Ok(ClipboardReadFds),
    Refused { reason: u32, message: String },
}

pub(crate) fn read_all_fd(fd: OwnedFd, timeout: Duration) -> Vec<u8> {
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
                    tv_nsec: i64::from(wait.subsec_nanos()),
                };
                let _ = rustix::event::poll(&mut fds, Some(&ts));
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return out,
        }
    }
}

/// Real Wayland client of a thread's socket speaking `crowbar_agent_ops_v1`
/// and `crowbar_agent_context_v1` (can be Lever OR any non-Lever program the
/// thread runs).
pub(crate) struct ThreadOpsClient {
    raw: RawWayland,
    ops_id: u32,
    context_id: u32,
    pub context: ContextState,
    pub events: Vec<ThreadOpsEvent>,
    completed_ops: BTreeMap<u32, OpOutcome>,
}

impl ThreadOpsClient {
    pub(crate) fn connect(path: &Path) -> Result<Self, WireFailure> {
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
        let ops_id = raw.bind_global(crowbar_agent_ops_v1::NAME, crowbar_agent_ops_v1::VERSION)?;
        let context_id = raw.bind_global(crowbar_agent_context_v1::NAME, crowbar_agent_context_v1::VERSION)?;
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

    pub(crate) fn roundtrip(&mut self) -> Result<(), WireFailure> {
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

    pub(crate) fn refresh_context(&mut self) -> Result<&ContextState, WireFailure> {
        self.raw
            .send(self.context_id, crowbar_agent_context_v1::Request::Refresh)?;
        self.roundtrip()?;
        Ok(&self.context)
    }

    pub(crate) fn start_pointer_move(
        &mut self,
        window_id: &str,
        x: i32,
        y: i32,
        wait_ms: u32,
    ) -> Result<u32, WireFailure> {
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

    pub(crate) fn pointer_move(
        &mut self,
        window_id: &str,
        x: i32,
        y: i32,
        wait_ms: u32,
    ) -> Result<OpOutcome, WireFailure> {
        let id = self.start_pointer_move(window_id, x, y, wait_ms)?;
        self.wait_op(id, DEFAULT_TIMEOUT)
    }

    pub(crate) fn start_pointer_button(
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

    pub(crate) fn pointer_button(
        &mut self,
        window_id: &str,
        button: u32,
        pressed: bool,
        wait_ms: u32,
    ) -> Result<OpOutcome, WireFailure> {
        let id = self.start_pointer_button(window_id, button, pressed, wait_ms)?;
        self.wait_op(id, DEFAULT_TIMEOUT)
    }

    pub(crate) fn start_tree_act(
        &mut self,
        window_id: &str,
        revision: &str,
        command: &str,
        node: u32,
        action: u32,
        wait_ms: u32,
    ) -> Result<u32, WireFailure> {
        let id = self.raw.alloc_id();
        self.raw.send(
            self.ops_id,
            crowbar_agent_ops_v1::Request::ActOnTree {
                id: NewId(id),
                window_id: window_id.into(),
                revision: revision.into(),
                command: command.into(),
                node,
                action,
                wait_ms,
            },
        )?;
        Ok(id)
    }

    pub(crate) fn start_click(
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

    pub(crate) fn click(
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

    pub(crate) fn start_drag(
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

    pub(crate) fn drag(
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

    pub(crate) fn start_scroll(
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

    pub(crate) fn scroll(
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

    pub(crate) fn start_key(&mut self, window_id: &str, key: &str, wait_ms: u32) -> Result<u32, WireFailure> {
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

    pub(crate) fn key(&mut self, window_id: &str, key: &str, wait_ms: u32) -> Result<OpOutcome, WireFailure> {
        let id = self.start_key(window_id, key, wait_ms)?;
        self.wait_op(id, DEFAULT_TIMEOUT)
    }

    pub(crate) fn start_text(&mut self, window_id: &str, text: &str, wait_ms: u32) -> Result<u32, WireFailure> {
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

    pub(crate) fn text(&mut self, window_id: &str, text: &str, wait_ms: u32) -> Result<OpOutcome, WireFailure> {
        let id = self.start_text(window_id, text, wait_ms)?;
        self.wait_op(id, DEFAULT_TIMEOUT)
    }

    pub(crate) fn start_wait(&mut self, window_id: &str, wait_ms: u32) -> Result<u32, WireFailure> {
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

    pub(crate) fn wait(&mut self, window_id: &str, wait_ms: u32) -> Result<OpOutcome, WireFailure> {
        let id = self.start_wait(window_id, wait_ms)?;
        self.wait_op(id, DEFAULT_TIMEOUT)
    }

    pub(crate) fn destroy_op(&mut self, op_id: u32) -> Result<(), WireFailure> {
        self.raw.send(op_id, crowbar_agent_op_v1::Request::Destroy)
    }

    pub(crate) fn wait_op(&mut self, op_id: u32, timeout: Duration) -> Result<OpOutcome, WireFailure> {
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

    pub(crate) fn read_clipboard(
        &mut self,
        kind: u32,
        source: u32,
        token: Option<&str>,
    ) -> Result<ClipboardReadOutcome, WireFailure> {
        let (read_id, outcome) = self.read_clipboard_raw(kind, source, token)?;
        self.destroy_clipboard_read(read_id)?;
        Ok(outcome)
    }

    pub(crate) fn read_clipboard_raw(
        &mut self,
        kind: u32,
        source: u32,
        token: Option<&str>,
    ) -> Result<(u32, ClipboardReadOutcome), WireFailure> {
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
                        return Ok((read_id, ClipboardReadOutcome::Ok(fds)));
                    }
                    crowbar_agent_clipboard_read_v1::Event::Refused { reason, message } => {
                        return Ok((read_id, ClipboardReadOutcome::Refused { reason, message }));
                    }
                }
            } else {
                self.handle_msg(msg)?;
            }
        }
    }

    pub(crate) fn destroy_clipboard_read(&mut self, read_id: u32) -> Result<(), WireFailure> {
        self.raw
            .send(read_id, crowbar_agent_clipboard_read_v1::Request::Destroy)
    }
}

/// Manages a `LeverWayland` manager connection plus lazily created per-thread
/// `ThreadOpsClient`s for concise multi-thread Wayland ops tests.
pub(crate) struct LeverOpsHarness {
    pub lever: LeverWayland,
    pub sockets: BTreeMap<String, ThreadSocket>,
    pub clients: BTreeMap<String, ThreadOpsClient>,
}

impl LeverOpsHarness {
    pub(crate) fn connect(agent_wayland_socket: &Path) -> Result<Self, WireFailure> {
        Ok(Self {
            lever: LeverWayland::connect(agent_wayland_socket)?,
            sockets: BTreeMap::new(),
            clients: BTreeMap::new(),
        })
    }

    pub(crate) fn thread(&mut self, thread_id: &str) -> &mut ThreadOpsClient {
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

enum PendingWaylandTestReply {
    Immediate(String),
    Op {
        thread: String,
        op_id: u32,
    },
    Clipboard {
        is_selection: bool,
        outcome: ClipboardReadOutcome,
    },
}

/// Real Wayland client (`--agent-wayland-socket` + per-thread sockets) exposing
/// `ask` / `send` / `message` so the existing 4,500-line `agent_input` rule
/// suite exercises 100% of Fulcrum's rules directly over `crowbar_agent_v1`.
pub(crate) struct WaylandAgentClient {
    pub harness: LeverOpsHarness,
    pending: std::collections::VecDeque<PendingWaylandTestReply>,
}

impl WaylandAgentClient {
    pub(crate) fn connect(agent_wayland_socket: &Path) -> Self {
        Self {
            harness: LeverOpsHarness::connect(agent_wayland_socket).expect("connect lever wayland"),
            pending: std::collections::VecDeque::new(),
        }
    }

    pub(crate) fn ask(&mut self, request: &str) -> String {
        self.send(request);
        self.message()
    }

    pub(crate) fn send(&mut self, request: &str) {
        let map = parse_flat_json(request).unwrap_or_default();
        let op = map.get("op").and_then(TestJson::as_str).unwrap_or("");
        let pending = match op {
            "snapshot" => {
                let ctx = self.harness.lever.desktop_context().expect("desktop_context").clone();
                PendingWaylandTestReply::Immediate(format_context_json(&ctx))
            }
            "end_turn" => {
                let thread = map.get("thread").and_then(TestJson::as_str).unwrap_or("");
                self.harness.lever.end_turn(thread).expect("end_turn");
                PendingWaylandTestReply::Immediate(r#"{"reply":"ok"}"#.to_string())
            }
            "revoke_thread_shares" => {
                let thread = map.get("thread").and_then(TestJson::as_str).unwrap_or("");
                self.harness
                    .lever
                    .revoke_thread_shares(thread)
                    .expect("revoke_thread_shares");
                PendingWaylandTestReply::Immediate(r#"{"reply":"ok"}"#.to_string())
            }
            "input_click" => {
                let thread = map.get("thread").and_then(TestJson::as_str).unwrap_or("").to_string();
                let id = map.get("id").and_then(TestJson::as_str).unwrap_or("");
                let x = map.get("x").and_then(TestJson::as_i32).unwrap_or(0);
                let y = map.get("y").and_then(TestJson::as_i32).unwrap_or(0);
                let button = match map.get("button").and_then(TestJson::as_str) {
                    None | Some("left") => crowbar_agent_ops_v1::button::LEFT,
                    Some("right") => crowbar_agent_ops_v1::button::RIGHT,
                    Some("middle") => crowbar_agent_ops_v1::button::MIDDLE,
                    Some(_) => 99,
                };
                let count = match map.get("count").and_then(TestJson::as_i64) {
                    None => 1,
                    Some(n) if n >= 0 => n as u32,
                    Some(_) => 99,
                };
                let wait_ms = match map.get("wait_ms").and_then(TestJson::as_i64) {
                    None => 0,
                    Some(n) if n >= 0 => n as u32,
                    Some(_) => u32::MAX,
                };
                let op_id = self
                    .harness
                    .thread(&thread)
                    .start_click(id, x, y, button, count, wait_ms)
                    .expect("start_click");
                PendingWaylandTestReply::Op { thread, op_id }
            }
            "input_drag" => {
                let thread = map.get("thread").and_then(TestJson::as_str).unwrap_or("").to_string();
                let id = map.get("id").and_then(TestJson::as_str).unwrap_or("");
                let fx = map.get("from_x").and_then(TestJson::as_i32).unwrap_or(0);
                let fy = map.get("from_y").and_then(TestJson::as_i32).unwrap_or(0);
                let tx = map.get("to_x").and_then(TestJson::as_i32).unwrap_or(0);
                let ty = map.get("to_y").and_then(TestJson::as_i32).unwrap_or(0);
                let button = match map.get("button").and_then(TestJson::as_str) {
                    None | Some("left") => crowbar_agent_ops_v1::button::LEFT,
                    Some("right") => crowbar_agent_ops_v1::button::RIGHT,
                    Some("middle") => crowbar_agent_ops_v1::button::MIDDLE,
                    Some(_) => 99,
                };
                let wait_ms = match map.get("wait_ms").and_then(TestJson::as_i64) {
                    None => 0,
                    Some(n) if n >= 0 => n as u32,
                    Some(_) => u32::MAX,
                };
                let op_id = self
                    .harness
                    .thread(&thread)
                    .start_drag(id, (fx, fy), (tx, ty), button, wait_ms)
                    .expect("start_drag");
                PendingWaylandTestReply::Op { thread, op_id }
            }
            "input_scroll" => {
                let thread = map.get("thread").and_then(TestJson::as_str).unwrap_or("").to_string();
                let id = map.get("id").and_then(TestJson::as_str).unwrap_or("");
                let x = map.get("x").and_then(TestJson::as_i32).unwrap_or(0);
                let y = map.get("y").and_then(TestJson::as_i32).unwrap_or(0);
                let dx = map.get("dx").and_then(TestJson::as_i32).unwrap_or(0);
                let dy = map.get("dy").and_then(TestJson::as_i32).unwrap_or(0);
                let wait_ms = match map.get("wait_ms").and_then(TestJson::as_i64) {
                    None => 0,
                    Some(n) if n >= 0 => n as u32,
                    Some(_) => u32::MAX,
                };
                let op_id = self
                    .harness
                    .thread(&thread)
                    .start_scroll(id, x, y, dx, dy, wait_ms)
                    .expect("start_scroll");
                PendingWaylandTestReply::Op { thread, op_id }
            }
            "input_key" => {
                let thread = map.get("thread").and_then(TestJson::as_str).unwrap_or("").to_string();
                let id = map.get("id").and_then(TestJson::as_str).unwrap_or("");
                let key = map.get("key").and_then(TestJson::as_str).unwrap_or("");
                let wait_ms = match map.get("wait_ms").and_then(TestJson::as_i64) {
                    None => 0,
                    Some(n) if n >= 0 => n as u32,
                    Some(_) => u32::MAX,
                };
                let op_id = self
                    .harness
                    .thread(&thread)
                    .start_key(id, key, wait_ms)
                    .expect("start_key");
                PendingWaylandTestReply::Op { thread, op_id }
            }
            "input_text" => {
                let thread = map.get("thread").and_then(TestJson::as_str).unwrap_or("").to_string();
                let id = map.get("id").and_then(TestJson::as_str).unwrap_or("");
                let text = map.get("text").and_then(TestJson::as_str).unwrap_or("");
                let wait_ms = match map.get("wait_ms").and_then(TestJson::as_i64) {
                    None => 0,
                    Some(n) if n >= 0 => n as u32,
                    Some(_) => u32::MAX,
                };
                let op_id = self
                    .harness
                    .thread(&thread)
                    .start_text(id, text, wait_ms)
                    .expect("start_text");
                PendingWaylandTestReply::Op { thread, op_id }
            }
            "input_wait" => {
                let thread = map.get("thread").and_then(TestJson::as_str).unwrap_or("").to_string();
                let id = map.get("id").and_then(TestJson::as_str).unwrap_or("");
                let wait_ms = match map.get("wait_ms").and_then(TestJson::as_i64) {
                    None => 300,
                    Some(n) if n >= 0 => n as u32,
                    Some(_) => u32::MAX,
                };
                let op_id = self
                    .harness
                    .thread(&thread)
                    .start_wait(id, wait_ms)
                    .expect("start_wait");
                PendingWaylandTestReply::Op { thread, op_id }
            }
            "read_clipboard" => {
                let thread = map.get("thread").and_then(TestJson::as_str).unwrap_or("").to_string();
                let include_sel = map
                    .get("include_selection")
                    .and_then(TestJson::as_bool)
                    .unwrap_or(false);
                let kind = if include_sel {
                    crowbar_agent_ops_v1::clipboard_kind::CLIPBOARD_AND_SELECTION
                } else {
                    crowbar_agent_ops_v1::clipboard_kind::CLIPBOARD
                };
                let source = match map.get("source").and_then(TestJson::as_str) {
                    None | Some("person") => crowbar_agent_ops_v1::clipboard_source::PERSON,
                    Some("agent") => crowbar_agent_ops_v1::clipboard_source::AGENT,
                    Some(_) => 99,
                };
                let token = map.get("token").and_then(TestJson::as_str);
                let outcome = self
                    .harness
                    .thread(&thread)
                    .read_clipboard(kind, source, token)
                    .expect("read_clipboard");
                PendingWaylandTestReply::Clipboard {
                    is_selection: false,
                    outcome,
                }
            }
            "read_selection" => {
                let thread = map.get("thread").and_then(TestJson::as_str).unwrap_or("").to_string();
                let source = match map.get("source").and_then(TestJson::as_str) {
                    None | Some("person") => crowbar_agent_ops_v1::clipboard_source::PERSON,
                    Some("agent") => crowbar_agent_ops_v1::clipboard_source::AGENT,
                    Some(_) => 99,
                };
                let token = map.get("token").and_then(TestJson::as_str);
                let outcome = self
                    .harness
                    .thread(&thread)
                    .read_clipboard(crowbar_agent_ops_v1::clipboard_kind::PRIMARY_SELECTION, source, token)
                    .expect("read_selection");
                PendingWaylandTestReply::Clipboard {
                    is_selection: true,
                    outcome,
                }
            }
            other => panic!("unsupported test op {other:?} in {request}"),
        };
        self.pending.push_back(pending);
    }

    /// Waits until Fulcrum has read the op sent last.
    pub(crate) fn taken(&mut self) {
        let Some(PendingWaylandTestReply::Op { thread, .. }) = self.pending.back() else {
            panic!("no op was sent last");
        };
        self.harness.thread(thread).roundtrip().expect("thread ops roundtrip");
    }

    /// The next reply, which Fulcrum must have sent already.
    pub(crate) fn message_now(&mut self) -> String {
        if let Some(PendingWaylandTestReply::Op { thread, .. }) = self.pending.front() {
            self.harness.thread(thread).roundtrip().expect("thread ops roundtrip");
        }
        self.message_within(Duration::ZERO)
    }

    pub(crate) fn message(&mut self) -> String {
        self.message_within(WAIT)
    }

    fn message_within(&mut self, timeout: Duration) -> String {
        let next = self.pending.pop_front().expect("no pending test reply");
        match next {
            PendingWaylandTestReply::Immediate(s) => s,
            PendingWaylandTestReply::Op { thread, op_id } => {
                let outcome = self.harness.thread(&thread).wait_op(op_id, timeout).expect("wait_op");
                match outcome {
                    OpOutcome::Done { drawn } => format!(r#"{{"reply":"input_done","drawn":{drawn}}}"#),
                    OpOutcome::Refused { ref message, .. } => {
                        let code = outcome.reason_str().unwrap_or("unavailable");
                        format!(
                            r#"{{"reply":"error","code":{},"message":{}}}"#,
                            quote_json(code),
                            quote_json(message)
                        )
                    }
                }
            }
            PendingWaylandTestReply::Clipboard { is_selection, outcome } => match outcome {
                ClipboardReadOutcome::Refused { reason, message } => {
                    use crowbar_agent_clipboard_read_v1::reason as r;
                    let code = match reason {
                        r::NOT_SHARED => "not_shared",
                        r::LOCKED => "locked",
                        r::INVALID_REQUEST => "invalid_request",
                        r::BUSY => "busy",
                        _ => "read_failed",
                    };
                    format!(
                        r#"{{"reply":"error","code":{},"message":{}}}"#,
                        quote_json(code),
                        quote_json(&message)
                    )
                }
                ClipboardReadOutcome::Ok(fds) => {
                    if is_selection {
                        match fds.selection.flatten() {
                            None => r#"{"reply":"selection","empty":true}"#.to_string(),
                            Some((mime, fd)) => {
                                let raw = read_all_fd(fd, Duration::from_secs(2));
                                let text = String::from_utf8_lossy(&raw).into_owned();
                                format!(
                                    r#"{{"reply":"selection","empty":false,"mime":{},"text":{},"bytes":{},"truncated":false}}"#,
                                    quote_json(&mime),
                                    quote_json(&text),
                                    text.len()
                                )
                            }
                        }
                    } else {
                        let mut parts = Vec::new();
                        match fds.clipboard.flatten() {
                            None => parts.push(r#""empty":true"#.to_string()),
                            Some((mime, fd)) => {
                                let raw = read_all_fd(fd, Duration::from_secs(2));
                                let text = String::from_utf8_lossy(&raw).into_owned();
                                parts.push(r#""empty":false"#.to_string());
                                parts.push(format!(r#""mime":{}"#, quote_json(&mime)));
                                parts.push(format!(r#""text":{}"#, quote_json(&text)));
                                parts.push(format!(r#""bytes":{}"#, text.len()));
                                parts.push(r#""truncated":false"#.to_string());
                            }
                        }
                        if let Some(sel) = fds.selection {
                            match sel {
                                None => parts.push(r#""selection":{"empty":true}"#.to_string()),
                                Some((mime, fd)) => {
                                    let raw = read_all_fd(fd, Duration::from_secs(2));
                                    let text = String::from_utf8_lossy(&raw).into_owned();
                                    parts.push(format!(
                                        r#""selection":{{"empty":false,"mime":{},"text":{},"bytes":{},"truncated":false}}"#,
                                        quote_json(&mime),
                                        quote_json(&text),
                                        text.len()
                                    ));
                                }
                            }
                        }
                        format!(r#"{{"reply":"clipboard",{}}}"#, parts.join(","))
                    }
                }
            },
        }
    }
}

fn format_context_json(ctx: &ContextState) -> String {
    let active = ctx
        .active_window
        .as_deref()
        .map_or_else(|| "null".to_string(), quote_json);
    let pointer_display = ctx
        .pointer_display
        .as_deref()
        .map_or_else(|| "null".to_string(), quote_json);
    let mut sorted_windows: Vec<&ContextWindow> = ctx.windows.values().collect();
    sorted_windows.sort_by_key(|w| {
        w.id.strip_prefix("0x")
            .and_then(|hex| u64::from_str_radix(hex, 16).ok())
            .unwrap_or(u64::MAX)
    });
    let windows: Vec<String> = sorted_windows
        .into_iter()
        .map(|w| {
            let mode = match w.mode {
                crowbar_agent_context_v1::window_mode::MAXIMIZED => "maximized",
                crowbar_agent_context_v1::window_mode::FULLSCREEN => "fullscreen",
                crowbar_agent_context_v1::window_mode::TILED => "tiled",
                _ => "floating",
            };
            let display = w.display.as_deref().map_or_else(|| "null".to_string(), quote_json);
            format!(
                r#"{{"id":{},"app_id":{},"title":{},"workspace":{},"display":{display},"mode":{},"rect":{{"x":{},"y":{},"width":{},"height":{}}},"attention":{}}}"#,
                quote_json(&w.id),
                quote_json(&w.app_id),
                quote_json(&w.title),
                w.workspace,
                quote_json(mode),
                w.x,
                w.y,
                w.width,
                w.height,
                w.attention
            )
        })
        .collect();
    let displays: Vec<String> = ctx
        .displays
        .values()
        .map(|d| {
            format!(
                r#"{{"name":{},"width":{},"height":{},"x":{},"y":{},"scale":{}}}"#,
                quote_json(&d.name),
                d.width,
                d.height,
                d.x,
                d.y,
                d.scale
            )
        })
        .collect();
    format!(
        r#"{{"reply":"snapshot","workspace":{},"active":{active},"locked":{},"pointer_display":{pointer_display},"windows":[{}],"displays":[{}]}}"#,
        ctx.workspace,
        ctx.locked,
        windows.join(","),
        displays.join(",")
    )
}

fn quote_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str(r#"\""#),
            '\\' => out.push_str(r"\\"),
            '\n' => out.push_str(r"\n"),
            '\r' => out.push_str(r"\r"),
            '\t' => out.push_str(r"\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, r"\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

enum TestJson {
    Str(String),
    Num(i64),
    Bool(bool),
    Null,
}

impl TestJson {
    fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s),
            _ => None,
        }
    }

    fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Num(n) => Some(*n),
            _ => None,
        }
    }

    fn as_i32(&self) -> Option<i32> {
        self.as_i64().and_then(|n| i32::try_from(n).ok())
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

fn parse_flat_json(input: &str) -> Option<BTreeMap<String, TestJson>> {
    let mut chars = input.chars().peekable();
    let skip_ws = |c: &mut std::iter::Peekable<std::str::Chars<'_>>| {
        while c.peek().is_some_and(|ch| ch.is_whitespace()) {
            c.next();
        }
    };
    let parse_str = |c: &mut std::iter::Peekable<std::str::Chars<'_>>| -> Option<String> {
        if c.next()? != '"' {
            return None;
        }
        let mut s = String::new();
        while let Some(ch) = c.next() {
            match ch {
                '"' => return Some(s),
                '\\' => match c.next()? {
                    '"' => s.push('"'),
                    '\\' => s.push('\\'),
                    '/' => s.push('/'),
                    'n' => s.push('\n'),
                    'r' => s.push('\r'),
                    't' => s.push('\t'),
                    'u' => {
                        let hex: String = [c.next()?, c.next()?, c.next()?, c.next()?].into_iter().collect();
                        let code = u32::from_str_radix(&hex, 16).ok()?;
                        s.push(char::from_u32(code)?);
                    }
                    other => s.push(other),
                },
                other => s.push(other),
            }
        }
        None
    };
    skip_ws(&mut chars);
    if chars.next()? != '{' {
        return None;
    }
    let mut map = BTreeMap::new();
    loop {
        skip_ws(&mut chars);
        if chars.peek() == Some(&'}') {
            chars.next();
            return Some(map);
        }
        let key = parse_str(&mut chars)?;
        skip_ws(&mut chars);
        if chars.next()? != ':' {
            return None;
        }
        skip_ws(&mut chars);
        let val = match *chars.peek()? {
            '"' => TestJson::Str(parse_str(&mut chars)?),
            't' => {
                for expected in ['t', 'r', 'u', 'e'] {
                    if chars.next()? != expected {
                        return None;
                    }
                }
                TestJson::Bool(true)
            }
            'f' => {
                for expected in ['f', 'a', 'l', 's', 'e'] {
                    if chars.next()? != expected {
                        return None;
                    }
                }
                TestJson::Bool(false)
            }
            'n' => {
                for expected in ['n', 'u', 'l', 'l'] {
                    if chars.next()? != expected {
                        return None;
                    }
                }
                TestJson::Null
            }
            '-' | '0'..='9' => {
                let mut num = String::new();
                if chars.peek() == Some(&'-') {
                    num.push(chars.next()?);
                }
                while chars.peek().is_some_and(char::is_ascii_digit) {
                    num.push(chars.next()?);
                }
                TestJson::Num(num.parse().ok()?)
            }
            _ => return None,
        };
        map.insert(key, val);
        skip_ws(&mut chars);
        match chars.peek() {
            Some(&',') => {
                chars.next();
            }
            Some(&'}') => {
                chars.next();
                return Some(map);
            }
            _ => return None,
        }
    }
}
