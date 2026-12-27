use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fulcrum_wire::client::{self, Connect, Received, SendError, Session};
use fulcrum_wire::protocol::crowbar_windows_v1::{crowbar_windows_list_v1, crowbar_windows_op_v1, crowbar_windows_v1};
use fulcrum_wire::protocol::wayland::wl_callback;
use fulcrum_wire::{ArgReader, ConnectionError, Encode, Incoming, NewId};

use super::door::{Door, resolve_door};
use super::{
    Answer, CloseOutcome, PlacementState, Refusal, WindowGeometry, WindowInfo, WindowList, WindowOp, WindowsPort,
};
use crate::error::ActionError;

/// How long one call may take, from connecting to Fulcrum's answer. A close
/// waits up to one and a half seconds on its window within it.
const CALL_TIMEOUT: Duration = Duration::from_secs(4);
/// The version of `crowbar_windows_v1` from which a close says what became
/// of the window.
const CLOSE_ANSWER_VERSION: u32 = 3;
/// The version of `crowbar_windows_v1` from which windows can be minimized,
/// unminimized, and listed with their minimized state.
const MINIMIZE_VERSION: u32 = 4;
const INHIBIT_IDLE_VERSION: u32 = 5;
const OWNED_VERSION: u32 = 6;
const ACTIVATE_VERSION: u32 = 8;
const ARRANGE_VERSION: u32 = 9;
/// The most windows one list may hold.
const MAX_LISTED_WINDOWS: usize = 4096;
const WAIT_SLICE: Duration = Duration::from_millis(100);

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

    /// Keeps the output showing this process's sole mapped window awake until the guard is dropped.
    pub fn inhibit_idle(&self) -> Result<IdleInhibitor, ActionError> {
        let door = self.door()?;
        let mut client = Client::connect(door.path(), Instant::now() + CALL_TIMEOUT)?;
        let windows = client.bind_windows()?;
        if client.windows_version < INHIBIT_IDLE_VERSION {
            return Err(ActionError::unavailable(
                "Fulcrum is too old to inhibit idle during media playback.",
            ));
        }
        let op = client.session.alloc_id();
        client.send(windows, crowbar_windows_v1::Request::InhibitIdle { id: NewId(op) })?;
        super::settle(client.action_answer(op)?)?;
        Ok(IdleInhibitor { client, op, windows })
    }
}

/// A playback inhibitor owned by a dedicated connection to Fulcrum.
#[must_use]
pub struct IdleInhibitor {
    client: Client,
    op: u32,
    windows: u32,
}

impl Drop for IdleInhibitor {
    fn drop(&mut self) {
        self.client.deadline = Instant::now() + WAIT_SLICE;
        let _ = self.client.send(self.op, crowbar_windows_op_v1::Request::Destroy);
        let _ = self.client.send(self.windows, crowbar_windows_v1::Request::Destroy);
    }
}

impl SocketWindows {
    pub fn own_window(&self, app_id: &str) -> Result<Option<WindowInfo>, ActionError> {
        let (answer, owned) = self.list_with_owners(OWNED_VERSION)?;
        if matches!(
            answer,
            Answer::Refused(Refusal {
                reason: crowbar_windows_op_v1::reason::LOCKED,
                ..
            })
        ) {
            return Ok(None);
        }
        let mut matches = super::settle(answer)?
            .windows
            .into_iter()
            .filter(|w| w.app_id == app_id && owned.contains(&w.id));
        let window = matches.next();
        if matches.next().is_some() {
            return Err(ActionError::conflict("More than one window belongs to this process."));
        }
        Ok(window)
    }

    fn list_with_owners(&self, min_version: u32) -> Result<(Answer<WindowList>, HashSet<String>), ActionError> {
        let door = self.door()?;
        let mut client = Client::connect(door.path(), Instant::now() + CALL_TIMEOUT)?;
        let windows = client.bind_windows()?;
        if client.windows_version < min_version {
            return Err(ActionError::unavailable(
                "Fulcrum is too old to identify this process's windows.",
            ));
        }
        let list_id = client.session.alloc_id();
        client.send(windows, crowbar_windows_v1::Request::List { id: NewId(list_id) })?;
        let mut out = Vec::new();
        let mut owned = HashSet::new();
        let mut minimized_by_id: HashMap<String, bool> = HashMap::new();
        let answer = loop {
            let msg = client.next_for(list_id)?;
            let mut reader = ArgReader::new(&msg.body, client.session.fds());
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
                    let minimized = minimized_by_id.remove(&id).unwrap_or(false);
                    out.push(WindowInfo {
                        id,
                        app_id,
                        title,
                        workspace,
                        display,
                        focused: focused != 0,
                        minimized,
                        geometry: None,
                    });
                }
                crowbar_windows_list_v1::Event::WindowGeometry {
                    id,
                    state,
                    x,
                    y,
                    width,
                    height,
                    usable_width,
                    usable_height,
                    x_bp,
                    y_bp,
                    width_bp,
                    height_bp,
                } => {
                    use crowbar_windows_list_v1::placement_state;
                    let invalid = || ActionError::unavailable("Fulcrum sent invalid window geometry.");
                    let state = match state {
                        placement_state::FLOATING => PlacementState::Floating,
                        placement_state::SNAPPED => PlacementState::Snapped,
                        placement_state::MAXIMIZED => PlacementState::Maximized,
                        placement_state::FULLSCREEN => PlacementState::Fullscreen,
                        placement_state::MINIMIZED => PlacementState::Minimized,
                        _ => return Err(invalid()),
                    };
                    if width <= 0
                        || height <= 0
                        || usable_width <= 0
                        || usable_height <= 0
                        || width_bp == 0
                        || height_bp == 0
                        || x_bp.saturating_add(width_bp) > 10_000
                        || y_bp.saturating_add(height_bp) > 10_000
                    {
                        return Err(invalid());
                    }
                    let window = out.iter_mut().rev().find(|w| w.id == id).ok_or_else(invalid)?;
                    window.geometry = Some(WindowGeometry {
                        state,
                        x,
                        y,
                        width,
                        height,
                        usable_width,
                        usable_height,
                        x_bp: x_bp as u16,
                        y_bp: y_bp as u16,
                        width_bp: width_bp as u16,
                        height_bp: height_bp as u16,
                    });
                }
                crowbar_windows_list_v1::Event::WindowOwned { id } => {
                    if client.windows_version >= OWNED_VERSION && owned.len() < MAX_LISTED_WINDOWS {
                        owned.insert(id);
                    }
                }
                crowbar_windows_list_v1::Event::WindowMinimized { id, minimized } => {
                    let minimized = minimized != 0;
                    if let Some(window) = out.iter_mut().find(|w| w.id == id) {
                        window.minimized = minimized;
                    } else if minimized_by_id.len() < MAX_LISTED_WINDOWS {
                        minimized_by_id.insert(id, minimized);
                    }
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
        Ok((answer, owned))
    }
}

impl WindowsPort for SocketWindows {
    fn list(&self) -> Result<Answer<WindowList>, ActionError> {
        self.list_with_owners(1).map(|(answer, _)| answer)
    }

    fn perform(&self, op: &WindowOp) -> Result<Answer<()>, ActionError> {
        let door = self.door()?;
        let mut client = Client::connect(door.path(), Instant::now() + CALL_TIMEOUT)?;
        let windows = client.bind_windows()?;
        let op_id = client.session.alloc_id();
        let id = NewId(op_id);
        let request = match op.clone() {
            WindowOp::ArrangeAgentWorkspace {
                action,
                window,
                expected,
            } => {
                use crowbar_protocol::lever::WorkspaceAction;
                use crowbar_windows_v1::workspace_action;
                if client.windows_version < ARRANGE_VERSION {
                    return Err(ActionError::unavailable(
                        "Fulcrum cannot check the window’s owner and placement.",
                    ));
                }
                crowbar_windows_v1::Request::ArrangeAgentWorkspace {
                    id,
                    action: match action {
                        WorkspaceAction::Visit => workspace_action::VISIT,
                        WorkspaceAction::Return => workspace_action::RETURN,
                        WorkspaceAction::BringHere => workspace_action::BRING_HERE,
                    },
                    thread: expected.thread,
                    window,
                    workspace: expected.workspace,
                    visiting: expected.visiting,
                }
            }
            WindowOp::ShowWorkspace { workspace } => crowbar_windows_v1::Request::ShowWorkspace { id, workspace },
            WindowOp::MoveWindow { window, workspace } => {
                crowbar_windows_v1::Request::MoveWindow { id, window, workspace }
            }
            WindowOp::FocusWindow { window } => crowbar_windows_v1::Request::FocusWindow { id, window },
            WindowOp::ActivateWindow { window, token } => {
                if client.windows_version < ACTIVATE_VERSION {
                    return Err(ActionError::unavailable("Fulcrum is too old to answer a launch."));
                }
                crowbar_windows_v1::Request::ActivateWindow { id, window, token }
            }
            WindowOp::MinimizeWindow { window } => {
                if client.windows_version < MINIMIZE_VERSION {
                    return Err(ActionError::unavailable("Fulcrum is too old to minimize windows."));
                }
                crowbar_windows_v1::Request::MinimizeWindow { id, window }
            }
            WindowOp::UnminimizeWindow { window } => {
                if client.windows_version < MINIMIZE_VERSION {
                    return Err(ActionError::unavailable("Fulcrum is too old to unminimize windows."));
                }
                crowbar_windows_v1::Request::UnminimizeWindow { id, window }
            }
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
        let answer = client.action_answer(op_id)?;
        client.finish(op_id, crowbar_windows_op_v1::Request::Destroy, windows);
        Ok(answer)
    }

    fn close(&self, window: &str) -> Result<Answer<CloseOutcome>, ActionError> {
        let door = self.door()?;
        let mut client = Client::connect(door.path(), Instant::now() + CALL_TIMEOUT)?;
        let windows = client.bind_windows()?;
        if client.windows_version < CLOSE_ANSWER_VERSION {
            return Err(ActionError::unavailable(
                "Fulcrum is too old to say whether a window closed.",
            ));
        }
        let op_id = client.session.alloc_id();
        client.send(
            windows,
            crowbar_windows_v1::Request::CloseWindow {
                id: NewId(op_id),
                window: window.to_string(),
            },
        )?;
        let msg = client.next_for(op_id)?;
        let mut reader = ArgReader::new(&msg.body, client.session.fds());
        let event = crowbar_windows_op_v1::Event::decode(msg.header.opcode, &mut reader)
            .map_err(|e| ActionError::unavailable(format!("Fulcrum sent an answer that could not be read: {e}")))?;
        let answer = match event {
            crowbar_windows_op_v1::Event::Closed => Answer::Done(CloseOutcome::Closed),
            crowbar_windows_op_v1::Event::StillOpen { dialog } => Answer::Done(CloseOutcome::StillOpen { dialog }),
            crowbar_windows_op_v1::Event::Refused { reason, message } => Answer::Refused(Refusal { reason, message }),
            crowbar_windows_op_v1::Event::Done => {
                return Err(ActionError::unavailable(
                    "Fulcrum answered a close without saying whether the window closed.",
                ));
            }
        };
        client.finish(op_id, crowbar_windows_op_v1::Request::Destroy, windows);
        Ok(answer)
    }
}

/// One blocking Wayland connection with a deadline over every step.
struct Client {
    session: Session,
    path: PathBuf,
    deadline: Instant,
    /// The version of `crowbar_windows_v1` bound.
    windows_version: u32,
}

impl Client {
    fn connect(path: &Path, deadline: Instant) -> Result<Self, ActionError> {
        let stream = client::connect(path, Connect::Before(deadline)).map_err(|e| {
            ActionError::unavailable(format!(
                "Could not reach Fulcrum's actions on windows at {}: {e}. Is the desktop running?",
                path.display()
            ))
        })?;
        let session = Session::new(stream)
            .map_err(|e| ActionError::unavailable(format!("Could not use {}: {e}", path.display())))?;
        let mut client = Self {
            session,
            path: path.to_path_buf(),
            deadline,
            windows_version: 0,
        };
        let asked = client.session.get_registry();
        client.sent(asked)?;
        Ok(client)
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
        let queued = self.session.queue(object, message);
        self.sent(queued)
    }

    fn sent<T>(&mut self, queued: Result<T, SendError>) -> Result<T, ActionError> {
        let made = match queued {
            Ok(made) => made,
            Err(SendError::TooLong(e)) => {
                return Err(ActionError::invalid_input(format!(
                    "The request is too long for Fulcrum: {e}"
                )));
            }
            Err(SendError::Connection(e)) => return Err(self.lost(e)),
        };
        match self.session.flush_before(self.deadline, WAIT_SLICE) {
            Ok(true) => Ok(made),
            Ok(false) => Err(self.timed_out()),
            Err(e) => Err(self.lost(e)),
        }
    }

    /// The next message that is not the display's or the registry's. The
    /// session keeps the globals the registry announces.
    fn next_message(&mut self) -> Result<Incoming, ActionError> {
        loop {
            let msg = match self.session.next_before(self.deadline, WAIT_SLICE) {
                Ok(Some(msg)) => msg,
                Ok(None) => return Err(self.timed_out()),
                Err(ConnectionError::Closed) => {
                    return Err(ActionError::unavailable(format!(
                        "Fulcrum at {} closed the connection before it answered.",
                        self.path.display()
                    )));
                }
                Err(e) => return Err(self.lost(e)),
            };
            match self.session.sort(msg) {
                Received::Error(error) => {
                    return Err(ActionError::unavailable(format!(
                        "Fulcrum refused the connection (protocol error {}): {}",
                        error.code, error.message
                    )));
                }
                Received::Handled => {}
                Received::Unreadable(_, e) => return Err(self.lost(e)),
                Received::Event(msg) => return Ok(msg),
            }
        }
    }

    /// The next message for `object`, skipping any other.
    fn next_for(&mut self, object: u32) -> Result<Incoming, ActionError> {
        loop {
            let msg = self.next_message()?;
            if msg.header.object == object {
                return Ok(msg);
            }
        }
    }

    /// Reads every global, then binds `crowbar_windows_v1` at the highest
    /// version both sides speak.
    fn bind_windows(&mut self) -> Result<u32, ActionError> {
        let asked = self.session.sync();
        let callback = self.sent(asked)?;
        loop {
            let msg = self.next_message()?;
            if msg.header.object == callback {
                let mut reader = ArgReader::new(&msg.body, self.session.fds());
                if wl_callback::Event::decode(msg.header.opcode, &mut reader).is_ok() {
                    break;
                }
            }
        }
        let Some((name, offered)) = self
            .session
            .global(crowbar_windows_v1::NAME)
            .map(|global| (global.name, global.version))
        else {
            return Err(ActionError::unavailable(format!(
                "Fulcrum at {} does not offer {}, so windows cannot be arranged through it.",
                self.path.display(),
                crowbar_windows_v1::NAME
            )));
        };
        let version = offered.clamp(1, crowbar_windows_v1::VERSION);
        let bound = self.session.bind(name, crowbar_windows_v1::NAME, version);
        let id = self.sent(bound)?;
        self.windows_version = version;
        Ok(id)
    }

    fn action_answer(&mut self, op_id: u32) -> Result<Answer<()>, ActionError> {
        let msg = self.next_for(op_id)?;
        let mut reader = ArgReader::new(&msg.body, self.session.fds());
        let event = crowbar_windows_op_v1::Event::decode(msg.header.opcode, &mut reader)
            .map_err(|e| ActionError::unavailable(format!("Fulcrum sent an answer that could not be read: {e}")))?;
        let answer = match event {
            crowbar_windows_op_v1::Event::Done => Answer::Done(()),
            crowbar_windows_op_v1::Event::Refused { reason, message } => Answer::Refused(Refusal { reason, message }),
            crowbar_windows_op_v1::Event::Closed | crowbar_windows_op_v1::Event::StillOpen { .. } => {
                return Err(ActionError::unavailable(
                    "Fulcrum answered an action with what became of a closed window.",
                ));
            }
        };
        Ok(answer)
    }

    /// Destroys the answer object and the windows object, as a courtesy: the
    /// connection closes next either way.
    fn finish(mut self, answer: u32, destroy: impl Encode, windows: u32) {
        let _ = self.send(answer, destroy);
        let _ = self.send(windows, crowbar_windows_v1::Request::Destroy);
    }
}
