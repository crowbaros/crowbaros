// SPDX-License-Identifier: MIT
//! Actions on windows and workspaces (ADR 0049, ADR 0057): `windows list`,
//! `workspaces show`, `windows move`, `windows focus`, and `windows close`.
//!
//! Each action is one request on Fulcrum's `crowbar_windows_v1` Wayland
//! protocol. The call goes through one of two doors:
//!
//! - **A thread's**: when `CROWBAR_THREAD_ID` is non-empty, the call is that
//!   thread's, and goes to the thread's own Wayland socket in
//!   `WAYLAND_DISPLAY`. It never falls back to the person's door.
//! - **The person's**: otherwise, the call goes to `CROWBAR_ACTIONS_SOCKET`, or
//!   to Fulcrum's person's actions socket at `/run/crowbar-apps/actions`.
//!
//! Arranging needs no share. Fulcrum refuses every action while the desktop is
//! locked, and refuses a thread's action that would move the person's keyboard
//! while they type.

use crate::error::ActionError;
use crate::root_helper::ENV_THREAD_ID;
use fulcrum_wire::protocol::crowbar_windows_v1::{crowbar_windows_list_v1, crowbar_windows_op_v1, crowbar_windows_v1};
use fulcrum_wire::protocol::wayland::{wl_callback, wl_display, wl_registry};
use fulcrum_wire::{ArgReader, ArgWriter, Connection, ConnectionError, DynamicNewId, Encode, Incoming, NewId};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType, sockopt};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Environment variable naming the person's actions socket. An explicit empty
/// value means the person's door is not available.
pub const ENV_ACTIONS_SOCKET: &str = "CROWBAR_ACTIONS_SOCKET";

/// Fulcrum's person's actions socket on Base. It answers a call from a desktop
/// terminal, a console, or over SSH while the desktop runs.
pub const DEFAULT_ACTIONS_SOCKET: &str = "/run/crowbar-apps/actions";

/// The lowest workspace number.
pub const MIN_WORKSPACE: u32 = 1;
/// The highest workspace number.
pub const MAX_WORKSPACE: u32 = 9;
/// The most hex digits a window ID carries after `0x`.
pub const MAX_WINDOW_ID_DIGITS: usize = 16;
/// The JSON Schema pattern a window ID matches.
pub const WINDOW_ID_PATTERN: &str = "^0x[0-9a-f]{1,16}$";

/// How long one call may take, from connecting to Fulcrum's answer.
const CALL_TIMEOUT: Duration = Duration::from_secs(4);
/// The most windows one list may hold.
const MAX_LISTED_WINDOWS: usize = 4096;

const DISPLAY_ID: u32 = 1;

// Arguments and answers.

/// Typed arguments for `windows list` (none).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowsListArgs {}

/// Typed arguments for `workspaces show`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspacesShowArgs {
    pub workspace: u32,
}

/// Typed arguments for `windows move`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowsMoveArgs {
    pub window: String,
    pub workspace: u32,
}

/// Typed arguments for `windows focus`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowsFocusArgs {
    pub window: String,
}

/// Typed arguments for `windows close`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowsCloseArgs {
    pub window: String,
}

/// The workspace Fulcrum gives a window in its thread's Agent's workspace,
/// which is none of the person's nine.
pub const AGENT_WORKSPACE: u32 = 0;

/// One window, as the desktop context gives it: never what it holds.
/// `workspace` is 1 to 9, or [`AGENT_WORKSPACE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowInfo {
    pub id: String,
    pub app_id: String,
    pub title: String,
    pub workspace: u32,
    pub display: Option<String>,
    pub focused: bool,
}

/// Typed answer returned by `windows list`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowList {
    /// The workspace that shows.
    pub workspace: u32,
    pub windows: Vec<WindowInfo>,
}

/// Typed answer returned by `workspaces show`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceShown {
    pub workspace: u32,
    pub shown: bool,
}

/// Typed answer returned by `windows move`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowMoved {
    pub window: String,
    pub workspace: u32,
    pub moved: bool,
}

/// Typed answer returned by `windows focus`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowFocused {
    pub window: String,
    pub focused: bool,
}

/// Typed answer returned by `windows close`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowCloseAsked {
    pub window: String,
    pub asked_to_close: bool,
}

// Validation.

/// Checks a workspace number is 1 to 9.
pub fn validate_workspace(workspace: u32) -> Result<(), ActionError> {
    if (MIN_WORKSPACE..=MAX_WORKSPACE).contains(&workspace) {
        Ok(())
    } else {
        Err(ActionError::invalid_input(format!(
            "Invalid workspace {workspace}: workspaces are numbered {MIN_WORKSPACE} to {MAX_WORKSPACE}."
        )))
    }
}

/// Checks a window ID is `0x` and 1 to 16 lowercase hex digits, as the desktop
/// context gives it.
pub fn validate_window_id(window: &str) -> Result<(), ActionError> {
    let ok = window.strip_prefix("0x").is_some_and(|hex| {
        (1..=MAX_WINDOW_ID_DIGITS).contains(&hex.len())
            && hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    });
    if ok {
        Ok(())
    } else {
        Err(ActionError::invalid_input(format!(
            "Invalid window ID '{window}': expected 0x and 1 to {MAX_WINDOW_ID_DIGITS} lowercase hex digits, as 'windows list' gives it."
        )))
    }
}

// The port.

/// One action that changes where windows are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowOp {
    ShowWorkspace {
        workspace: u32,
    },
    MoveWindow {
        window: String,
        workspace: u32,
    },
    FocusWindow {
        window: String,
    },
    CloseWindow {
        window: String,
    },
    /// A thread is about to start an app: for a while, a window of the
    /// person's apps that maps while they type does not take their keyboard.
    StartingApp,
}

/// Fulcrum's refusal: one of `crowbar_windows_op_v1`'s reasons and a message
/// for a person to read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub reason: u32,
    pub message: String,
}

/// Fulcrum's answer to one request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer<T> {
    Done(T),
    Refused(Refusal),
}

/// Port to Fulcrum's `crowbar_windows_v1`. A transport failure is an
/// [`ActionError`]; Fulcrum's refusal is an [`Answer::Refused`].
pub trait WindowsPort {
    fn list(&self) -> Result<Answer<WindowList>, ActionError>;
    fn perform(&self, op: &WindowOp) -> Result<Answer<()>, ActionError>;
}

/// Maps Fulcrum's refusal to an action error, keeping Fulcrum's message.
pub fn refusal_error(refusal: Refusal) -> ActionError {
    let Refusal { reason, message } = refusal;
    let message = if message.trim().is_empty() {
        match reason {
            crowbar_windows_op_v1::reason::LOCKED => "The desktop is locked.".to_string(),
            crowbar_windows_op_v1::reason::TYPING => {
                "The person is typing, and this would move their keyboard.".to_string()
            }
            crowbar_windows_op_v1::reason::NOT_FOUND => "No such window.".to_string(),
            crowbar_windows_op_v1::reason::INVALID_REQUEST => "Fulcrum refused a malformed request.".to_string(),
            other => format!("Fulcrum refused the action (reason {other})."),
        }
    } else {
        message
    };
    match reason {
        crowbar_windows_op_v1::reason::LOCKED => ActionError::unavailable(message),
        crowbar_windows_op_v1::reason::TYPING => ActionError::conflict(message),
        crowbar_windows_op_v1::reason::NOT_FOUND | crowbar_windows_op_v1::reason::INVALID_REQUEST => {
            ActionError::invalid_input(message)
        }
        _ => ActionError::internal(message),
    }
}

fn settle<T>(answer: Answer<T>) -> Result<T, ActionError> {
    match answer {
        Answer::Done(value) => Ok(value),
        Answer::Refused(refusal) => Err(refusal_error(refusal)),
    }
}

// The actions.

/// `windows list`: every window's ID, app, title, workspace, display, and
/// whether it has the keyboard, and the workspace that shows.
pub fn list(port: &dyn WindowsPort) -> Result<WindowList, ActionError> {
    settle(port.list()?)
}

/// `workspaces show`: shows a workspace.
pub fn show_workspace(port: &dyn WindowsPort, args: &WorkspacesShowArgs) -> Result<WorkspaceShown, ActionError> {
    validate_workspace(args.workspace)?;
    settle(port.perform(&WindowOp::ShowWorkspace {
        workspace: args.workspace,
    })?)?;
    Ok(WorkspaceShown {
        workspace: args.workspace,
        shown: true,
    })
}

/// `windows move`: moves a window to a workspace. The workspace that shows
/// does not change.
pub fn move_window(port: &dyn WindowsPort, args: &WindowsMoveArgs) -> Result<WindowMoved, ActionError> {
    validate_window_id(&args.window)?;
    validate_workspace(args.workspace)?;
    settle(port.perform(&WindowOp::MoveWindow {
        window: args.window.clone(),
        workspace: args.workspace,
    })?)?;
    Ok(WindowMoved {
        window: args.window.clone(),
        workspace: args.workspace,
        moved: true,
    })
}

/// `windows focus`: shows a window's workspace, raises it, and gives it the
/// keyboard.
pub fn focus_window(port: &dyn WindowsPort, args: &WindowsFocusArgs) -> Result<WindowFocused, ActionError> {
    validate_window_id(&args.window)?;
    settle(port.perform(&WindowOp::FocusWindow {
        window: args.window.clone(),
    })?)?;
    Ok(WindowFocused {
        window: args.window.clone(),
        focused: true,
    })
}

/// `windows close`: asks a window to close, as its own close would. The app
/// may ask the person first, or refuse.
pub fn close_window(port: &dyn WindowsPort, args: &WindowsCloseArgs) -> Result<WindowCloseAsked, ActionError> {
    validate_window_id(&args.window)?;
    settle(port.perform(&WindowOp::CloseWindow {
        window: args.window.clone(),
    })?)?;
    Ok(WindowCloseAsked {
        window: args.window.clone(),
        asked_to_close: true,
    })
}

// Which door.

/// The socket a call goes to, and whose call it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Door {
    /// A thread's own Wayland socket.
    Thread(PathBuf),
    /// The person's actions socket.
    Person(PathBuf),
}

impl Door {
    pub fn path(&self) -> &Path {
        match self {
            Self::Thread(path) | Self::Person(path) => path,
        }
    }
}

/// Chooses the door from the environment, read through `var`.
///
/// A non-empty `CROWBAR_THREAD_ID` makes the call a thread's: it goes to
/// `WAYLAND_DISPLAY` (absolute, or relative to `XDG_RUNTIME_DIR`) and never to
/// the person's door. Otherwise it goes to `CROWBAR_ACTIONS_SOCKET` (empty
/// means none) or [`DEFAULT_ACTIONS_SOCKET`].
pub fn resolve_door(var: impl Fn(&str) -> Option<OsString>) -> Result<Door, ActionError> {
    let set = |name: &str| var(name).filter(|value| !value.is_empty());
    if set(ENV_THREAD_ID).is_some() {
        let Some(display) = set("WAYLAND_DISPLAY") else {
            return Err(ActionError::unavailable(
                "This thread has no Wayland socket of its own (WAYLAND_DISPLAY is not set), so it cannot arrange windows.",
            ));
        };
        let display = PathBuf::from(display);
        if display.is_absolute() {
            return Ok(Door::Thread(display));
        }
        let Some(runtime) = set("XDG_RUNTIME_DIR") else {
            return Err(ActionError::unavailable(
                "WAYLAND_DISPLAY is relative and XDG_RUNTIME_DIR is not set, so this thread's Wayland socket cannot be found.",
            ));
        };
        return Ok(Door::Thread(PathBuf::from(runtime).join(display)));
    }
    match var(ENV_ACTIONS_SOCKET) {
        Some(value) if value.is_empty() => Err(ActionError::unavailable(
            "Fulcrum's actions socket is not available in this session.",
        )),
        Some(value) => Ok(Door::Person(PathBuf::from(value))),
        None => Ok(Door::Person(PathBuf::from(DEFAULT_ACTIONS_SOCKET))),
    }
}

// The client.

#[derive(Clone, Debug)]
enum SocketMode {
    FromEnv,
    Disabled,
}

/// Bounded Wayland client for `crowbar_windows_v1`.
#[derive(Clone, Debug)]
pub struct SocketWindows {
    mode: SocketMode,
}

impl SocketWindows {
    /// Chooses the door from the process environment at each call
    /// ([`resolve_door`]).
    pub fn from_env() -> Self {
        Self {
            mode: SocketMode::FromEnv,
        }
    }

    /// Never connects: every call is unavailable.
    pub fn disabled() -> Self {
        Self {
            mode: SocketMode::Disabled,
        }
    }

    fn door(&self) -> Result<Door, ActionError> {
        match self.mode {
            SocketMode::Disabled => Err(ActionError::unavailable(
                "Fulcrum's actions on windows are not available here.",
            )),
            SocketMode::FromEnv => resolve_door(|name| std::env::var_os(name)),
        }
    }
}

impl WindowsPort for SocketWindows {
    fn list(&self) -> Result<Answer<WindowList>, ActionError> {
        let door = self.door()?;
        let mut client = Client::connect(door.path(), Instant::now() + CALL_TIMEOUT)?;
        let windows = client.bind_windows()?;
        let list_id = client.alloc_id();
        client.send(windows, crowbar_windows_v1::Request::List { id: NewId(list_id) })?;
        let mut out = Vec::new();
        let answer = loop {
            let msg = client.next_for(list_id)?;
            let mut reader = ArgReader::new(&msg.body, client.conn.fds());
            let event = crowbar_windows_list_v1::Event::decode(msg.header.opcode, &mut reader).map_err(|e| {
                ActionError::unavailable(format!("Fulcrum sent a list event that could not be read: {e}"))
            })?;
            match event {
                crowbar_windows_list_v1::Event::Window {
                    id,
                    app_id,
                    title,
                    workspace,
                    display,
                    focused,
                } => {
                    if out.len() >= MAX_LISTED_WINDOWS {
                        return Err(ActionError::unavailable(format!(
                            "Fulcrum listed more than {MAX_LISTED_WINDOWS} windows."
                        )));
                    }
                    out.push(WindowInfo {
                        id,
                        app_id,
                        title,
                        workspace,
                        display,
                        focused: focused != 0,
                    });
                }
                crowbar_windows_list_v1::Event::Done { workspace } => {
                    break Answer::Done(WindowList {
                        workspace,
                        windows: std::mem::take(&mut out),
                    });
                }
                crowbar_windows_list_v1::Event::Refused { reason, message } => {
                    break Answer::Refused(Refusal { reason, message });
                }
            }
        };
        client.finish(list_id, crowbar_windows_list_v1::Request::Destroy, windows);
        Ok(answer)
    }

    fn perform(&self, op: &WindowOp) -> Result<Answer<()>, ActionError> {
        let door = self.door()?;
        let mut client = Client::connect(door.path(), Instant::now() + CALL_TIMEOUT)?;
        let windows = client.bind_windows()?;
        let op_id = client.alloc_id();
        let id = NewId(op_id);
        let request = match op.clone() {
            WindowOp::ShowWorkspace { workspace } => crowbar_windows_v1::Request::ShowWorkspace { id, workspace },
            WindowOp::MoveWindow { window, workspace } => {
                crowbar_windows_v1::Request::MoveWindow { id, window, workspace }
            }
            WindowOp::FocusWindow { window } => crowbar_windows_v1::Request::FocusWindow { id, window },
            WindowOp::CloseWindow { window } => crowbar_windows_v1::Request::CloseWindow { id, window },
            WindowOp::StartingApp => {
                if client.windows_version < 2 {
                    return Err(ActionError::unavailable(
                        "Fulcrum is too old to keep the person's keyboard while an app starts.",
                    ));
                }
                crowbar_windows_v1::Request::StartingApp { id }
            }
        };
        client.send(windows, request)?;
        let msg = client.next_for(op_id)?;
        let mut reader = ArgReader::new(&msg.body, client.conn.fds());
        let event = crowbar_windows_op_v1::Event::decode(msg.header.opcode, &mut reader)
            .map_err(|e| ActionError::unavailable(format!("Fulcrum sent an answer that could not be read: {e}")))?;
        let answer = match event {
            crowbar_windows_op_v1::Event::Done => Answer::Done(()),
            crowbar_windows_op_v1::Event::Refused { reason, message } => Answer::Refused(Refusal { reason, message }),
        };
        client.finish(op_id, crowbar_windows_op_v1::Request::Destroy, windows);
        Ok(answer)
    }
}

/// One blocking Wayland connection with a deadline over every step.
struct Client {
    conn: Connection,
    next_id: u32,
    registry: u32,
    path: PathBuf,
    deadline: Instant,
    /// The version of `crowbar_windows_v1` bound.
    windows_version: u32,
}

fn wait_for(stream: &UnixStream, flags: PollFlags, deadline: Instant) -> bool {
    let now = Instant::now();
    if now >= deadline {
        return false;
    }
    let wait = (deadline - now).min(Duration::from_millis(100));
    let mut fds = [PollFd::new(stream, flags)];
    let timeout = Timespec {
        tv_sec: wait.as_secs() as i64,
        tv_nsec: wait.subsec_nanos() as i64,
    };
    let _ = poll(&mut fds, Some(&timeout));
    true
}

fn connect_bounded(path: &Path, deadline: Instant) -> std::io::Result<UnixStream> {
    let fd = rustix::net::socket_with(AddressFamily::UNIX, SocketType::STREAM, SocketFlags::CLOEXEC, None)?;
    // A Fulcrum whose accept queue is full must not hold the call past its
    // deadline: a Unix stream's connect waits no longer than its send timeout.
    let left = deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_millis(1));
    sockopt::set_socket_timeout(&fd, sockopt::Timeout::Send, Some(left))?;
    let addr = SocketAddrUnix::new(path)?;
    rustix::net::connect(&fd, &addr)?;
    Ok(UnixStream::from(fd))
}

impl Client {
    fn connect(path: &Path, deadline: Instant) -> Result<Self, ActionError> {
        let stream = connect_bounded(path, deadline).map_err(|e| {
            ActionError::unavailable(format!(
                "Could not reach Fulcrum's actions on windows at {}: {e}. Is the desktop running?",
                path.display()
            ))
        })?;
        let conn = Connection::new(stream)
            .map_err(|e| ActionError::unavailable(format!("Could not use {}: {e}", path.display())))?;
        let mut client = Self {
            conn,
            next_id: DISPLAY_ID + 1,
            registry: 0,
            path: path.to_path_buf(),
            deadline,
            windows_version: 0,
        };
        client.registry = client.alloc_id();
        let registry = NewId(client.registry);
        client.send(DISPLAY_ID, wl_display::Request::GetRegistry { registry })?;
        Ok(client)
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn lost(&self, err: impl std::fmt::Display) -> ActionError {
        ActionError::unavailable(format!(
            "Lost the connection to Fulcrum at {}: {err}",
            self.path.display()
        ))
    }

    fn timed_out(&self) -> ActionError {
        ActionError::unavailable(format!(
            "Fulcrum at {} did not answer within {} seconds.",
            self.path.display(),
            CALL_TIMEOUT.as_secs()
        ))
    }

    fn send(&mut self, object: u32, message: impl Encode) -> Result<(), ActionError> {
        let mut writer = ArgWriter::default();
        let opcode = message.opcode();
        message.encode(&mut writer);
        let (bytes, fds) = writer
            .finish(object, opcode)
            .map_err(|e| ActionError::invalid_input(format!("The request is too long for Fulcrum: {e}")))?;
        self.conn.queue(bytes, fds).map_err(|e| self.lost(e))?;
        loop {
            match self.conn.flush() {
                Ok(true) => return Ok(()),
                Ok(false) => {
                    if !wait_for(self.conn.stream(), PollFlags::OUT, self.deadline) {
                        return Err(self.timed_out());
                    }
                }
                Err(e) => return Err(self.lost(e)),
            }
        }
    }

    /// The next message that is not the display's or the registry's, keeping
    /// the globals the registry announces in `globals`.
    fn next_message(&mut self, globals: &mut Vec<(u32, String, u32)>) -> Result<Incoming, ActionError> {
        loop {
            match self.conn.next_message() {
                Ok(Some(msg)) => {
                    if msg.header.object == DISPLAY_ID {
                        let mut reader = ArgReader::new(&msg.body, self.conn.fds());
                        match wl_display::Event::decode(msg.header.opcode, &mut reader) {
                            Ok(wl_display::Event::Error { code, message, .. }) => {
                                return Err(ActionError::unavailable(format!(
                                    "Fulcrum refused the connection (protocol error {code}): {message}"
                                )));
                            }
                            Ok(wl_display::Event::DeleteId { .. }) => continue,
                            Err(e) => return Err(self.lost(e)),
                        }
                    }
                    if msg.header.object == self.registry {
                        let mut reader = ArgReader::new(&msg.body, self.conn.fds());
                        match wl_registry::Event::decode(msg.header.opcode, &mut reader) {
                            Ok(wl_registry::Event::Global {
                                name,
                                interface,
                                version,
                            }) => globals.push((name, interface, version)),
                            Ok(wl_registry::Event::GlobalRemove { name }) => globals.retain(|g| g.0 != name),
                            Err(e) => return Err(self.lost(e)),
                        }
                        continue;
                    }
                    return Ok(msg);
                }
                Ok(None) => {}
                Err(e) => return Err(self.lost(e)),
            }
            match self.conn.fill() {
                Ok(0) => {
                    if !wait_for(self.conn.stream(), PollFlags::IN, self.deadline) {
                        return Err(self.timed_out());
                    }
                }
                Ok(_) => {}
                Err(ConnectionError::Closed) => {
                    return Err(ActionError::unavailable(format!(
                        "Fulcrum at {} closed the connection before it answered.",
                        self.path.display()
                    )));
                }
                Err(e) => return Err(self.lost(e)),
            }
        }
    }

    /// The next message for `object`, skipping any other.
    fn next_for(&mut self, object: u32) -> Result<Incoming, ActionError> {
        let mut ignored = Vec::new();
        loop {
            let msg = self.next_message(&mut ignored)?;
            if msg.header.object == object {
                return Ok(msg);
            }
        }
    }

    /// Reads every global, then binds `crowbar_windows_v1` at the highest
    /// version both sides speak.
    fn bind_windows(&mut self) -> Result<u32, ActionError> {
        let callback = self.alloc_id();
        self.send(
            DISPLAY_ID,
            wl_display::Request::Sync {
                callback: NewId(callback),
            },
        )?;
        let mut globals = Vec::new();
        loop {
            let msg = self.next_message(&mut globals)?;
            if msg.header.object == callback {
                let mut reader = ArgReader::new(&msg.body, self.conn.fds());
                if wl_callback::Event::decode(msg.header.opcode, &mut reader).is_ok() {
                    break;
                }
            }
        }
        let Some((name, interface, offered)) = globals
            .into_iter()
            .find(|(_, interface, _)| interface == crowbar_windows_v1::NAME)
        else {
            return Err(ActionError::unavailable(format!(
                "Fulcrum at {} does not offer {}, so windows cannot be arranged through it.",
                self.path.display(),
                crowbar_windows_v1::NAME
            )));
        };
        let id = self.alloc_id();
        let registry = self.registry;
        let version = offered.clamp(1, crowbar_windows_v1::VERSION);
        self.send(
            registry,
            wl_registry::Request::Bind {
                name,
                id: DynamicNewId { interface, version, id },
            },
        )?;
        self.windows_version = version;
        Ok(id)
    }

    /// Destroys the answer object and the windows object, as a courtesy: the
    /// connection closes next either way.
    fn finish(mut self, answer: u32, destroy: impl Encode, windows: u32) {
        let _ = self.send(answer, destroy);
        let _ = self.send(windows, crowbar_windows_v1::Request::Destroy);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorKind;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// A fake Fulcrum that answers from a script and records what it was asked.
    struct FakeWindows {
        list: Result<Answer<WindowList>, ActionError>,
        op: Result<Answer<()>, ActionError>,
        seen: RefCell<Vec<WindowOp>>,
        listed: RefCell<usize>,
    }

    impl FakeWindows {
        fn answering(op: Answer<()>) -> Self {
            Self {
                list: Ok(Answer::Done(sample_list())),
                op: Ok(op),
                seen: RefCell::new(Vec::new()),
                listed: RefCell::new(0),
            }
        }
    }

    impl WindowsPort for FakeWindows {
        fn list(&self) -> Result<Answer<WindowList>, ActionError> {
            *self.listed.borrow_mut() += 1;
            self.list.clone()
        }

        fn perform(&self, op: &WindowOp) -> Result<Answer<()>, ActionError> {
            self.seen.borrow_mut().push(op.clone());
            self.op.clone()
        }
    }

    fn sample_list() -> WindowList {
        WindowList {
            workspace: 2,
            windows: vec![WindowInfo {
                id: "0x2a".into(),
                app_id: "foot".into(),
                title: "~".into(),
                workspace: 2,
                display: Some("HDMI-A-1".into()),
                focused: true,
            }],
        }
    }

    fn refused(reason: u32, message: &str) -> Answer<()> {
        Answer::Refused(Refusal {
            reason,
            message: message.into(),
        })
    }

    #[test]
    fn each_action_sends_one_request_and_echoes_what_it_did() {
        let port = FakeWindows::answering(Answer::Done(()));
        assert_eq!(list(&port).unwrap(), sample_list());
        assert_eq!(
            show_workspace(&port, &WorkspacesShowArgs { workspace: 3 }).unwrap(),
            WorkspaceShown {
                workspace: 3,
                shown: true
            }
        );
        assert_eq!(
            move_window(
                &port,
                &WindowsMoveArgs {
                    window: "0x2a".into(),
                    workspace: 9
                }
            )
            .unwrap(),
            WindowMoved {
                window: "0x2a".into(),
                workspace: 9,
                moved: true
            }
        );
        assert!(
            focus_window(&port, &WindowsFocusArgs { window: "0x1".into() })
                .unwrap()
                .focused
        );
        assert!(
            close_window(
                &port,
                &WindowsCloseArgs {
                    window: "0xffffffffffffffff".into()
                }
            )
            .unwrap()
            .asked_to_close
        );
        assert_eq!(
            *port.seen.borrow(),
            vec![
                WindowOp::ShowWorkspace { workspace: 3 },
                WindowOp::MoveWindow {
                    window: "0x2a".into(),
                    workspace: 9
                },
                WindowOp::FocusWindow { window: "0x1".into() },
                WindowOp::CloseWindow {
                    window: "0xffffffffffffffff".into()
                },
            ]
        );
    }

    #[test]
    fn bad_workspaces_and_window_ids_are_refused_before_anything_is_sent() {
        let port = FakeWindows::answering(Answer::Done(()));
        for workspace in [0, 10, u32::MAX] {
            let err = show_workspace(&port, &WorkspacesShowArgs { workspace }).unwrap_err();
            assert_eq!(err.kind, ErrorKind::InvalidInput, "{workspace}");
        }
        for window in [
            "",
            "0x",
            "2a",
            "0X2a",
            "0x2A",
            "0x2g",
            " 0x2",
            "0x2 ",
            "0x00000000000000001",
        ] {
            let err = focus_window(&port, &WindowsFocusArgs { window: window.into() }).unwrap_err();
            assert_eq!(err.kind, ErrorKind::InvalidInput, "{window:?}");
            let err = close_window(&port, &WindowsCloseArgs { window: window.into() }).unwrap_err();
            assert_eq!(err.kind, ErrorKind::InvalidInput, "{window:?}");
        }
        let err = move_window(
            &port,
            &WindowsMoveArgs {
                window: "0x2".into(),
                workspace: 0,
            },
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
        assert!(port.seen.borrow().is_empty());
    }

    #[test]
    fn fulcrums_refusals_map_to_error_kinds_and_keep_its_message() {
        use crowbar_windows_op_v1::reason;
        let cases = [
            (reason::LOCKED, ErrorKind::Unavailable),
            (reason::TYPING, ErrorKind::Conflict),
            (reason::NOT_FOUND, ErrorKind::InvalidInput),
            (reason::INVALID_REQUEST, ErrorKind::InvalidInput),
            (99, ErrorKind::Internal),
        ];
        for (code, kind) in cases {
            let port = FakeWindows::answering(refused(code, "Fulcrum says why"));
            let err = focus_window(&port, &WindowsFocusArgs { window: "0x2".into() }).unwrap_err();
            assert_eq!(err.kind, kind, "reason {code}");
            assert_eq!(err.message, "Fulcrum says why");
        }
        let port = FakeWindows::answering(refused(reason::TYPING, ""));
        let err = show_workspace(&port, &WorkspacesShowArgs { workspace: 1 }).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Conflict);
        assert!(err.message.contains("typing"), "{}", err.message);

        let port = FakeWindows {
            list: Ok(Answer::Refused(Refusal {
                reason: reason::LOCKED,
                message: "The desktop is locked.".into(),
            })),
            ..FakeWindows::answering(Answer::Done(()))
        };
        let err = list(&port).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unavailable);
        assert_eq!(*port.listed.borrow(), 1);
    }

    #[test]
    fn a_transport_failure_passes_through() {
        let port = FakeWindows {
            op: Err(ActionError::unavailable("gone")),
            ..FakeWindows::answering(Answer::Done(()))
        };
        let err = show_workspace(&port, &WorkspacesShowArgs { workspace: 1 }).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unavailable);
        assert_eq!(err.message, "gone");
    }

    fn door(vars: &[(&str, &str)]) -> Result<Door, ActionError> {
        let map: HashMap<String, OsString> = vars.iter().map(|(k, v)| (k.to_string(), OsString::from(v))).collect();
        resolve_door(|name| map.get(name).cloned())
    }

    #[test]
    fn a_threads_call_goes_to_its_own_wayland_socket_and_never_falls_back() {
        assert_eq!(
            door(&[
                ("CROWBAR_THREAD_ID", "t-1"),
                ("WAYLAND_DISPLAY", "/run/fulcrum/t-1"),
                ("CROWBAR_ACTIONS_SOCKET", "/tmp/person")
            ])
            .unwrap(),
            Door::Thread(PathBuf::from("/run/fulcrum/t-1"))
        );
        assert_eq!(
            door(&[
                ("CROWBAR_THREAD_ID", "t-1"),
                ("WAYLAND_DISPLAY", "wayland-thread"),
                ("XDG_RUNTIME_DIR", "/run/user/1000")
            ])
            .unwrap(),
            Door::Thread(PathBuf::from("/run/user/1000/wayland-thread"))
        );
        for vars in [
            &[("CROWBAR_THREAD_ID", "t-1"), ("CROWBAR_ACTIONS_SOCKET", "/tmp/person")][..],
            &[
                ("CROWBAR_THREAD_ID", "t-1"),
                ("WAYLAND_DISPLAY", ""),
                ("CROWBAR_ACTIONS_SOCKET", "/tmp/person"),
            ][..],
            &[("CROWBAR_THREAD_ID", "t-1"), ("WAYLAND_DISPLAY", "wayland-thread")][..],
        ] {
            let err = door(vars).unwrap_err();
            assert_eq!(err.kind, ErrorKind::Unavailable, "{vars:?}");
        }
    }

    #[test]
    fn the_persons_call_goes_to_the_actions_socket() {
        assert_eq!(door(&[]).unwrap(), Door::Person(PathBuf::from(DEFAULT_ACTIONS_SOCKET)));
        // An empty thread ID is no thread, and WAYLAND_DISPLAY is not the person's door.
        assert_eq!(
            door(&[("CROWBAR_THREAD_ID", ""), ("WAYLAND_DISPLAY", "wayland-1")]).unwrap(),
            Door::Person(PathBuf::from(DEFAULT_ACTIONS_SOCKET))
        );
        assert_eq!(
            door(&[("CROWBAR_ACTIONS_SOCKET", "/tmp/actions")]).unwrap(),
            Door::Person(PathBuf::from("/tmp/actions"))
        );
        let err = door(&[("CROWBAR_ACTIONS_SOCKET", "")]).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unavailable);
    }

    #[test]
    fn a_disabled_client_never_connects() {
        let err = SocketWindows::disabled().list().unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unavailable);
    }
}
