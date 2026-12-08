use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fulcrum_wire::protocol::crowbar_windows_v1::{crowbar_windows_list_v1, crowbar_windows_op_v1, crowbar_windows_v1};
use fulcrum_wire::protocol::wayland::{wl_callback, wl_display, wl_registry};
use fulcrum_wire::{ArgReader, ArgWriter, Connection, ConnectionError, DynamicNewId, Encode, Incoming, NewId};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType, sockopt};

use super::door::{Door, resolve_door};
use super::{Answer, Refusal, WindowInfo, WindowList, WindowOp, WindowsPort};
use crate::error::ActionError;

/// How long one call may take, from connecting to Fulcrum's answer.
const CALL_TIMEOUT: Duration = Duration::from_secs(4);
/// The most windows one list may hold.
const MAX_LISTED_WINDOWS: usize = 4096;

const DISPLAY_ID: u32 = 1;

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
    // Bound Unix connect() on a full accept queue via SO_SNDTIMEO.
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
