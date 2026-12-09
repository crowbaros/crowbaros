use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::error::ActionError;
use crate::root_helper::ENV_THREAD_ID;

/// Environment variable naming the person's actions socket. An explicit empty
/// value means the person's door is not available.
pub const ENV_ACTIONS_SOCKET: &str = "CROWBAR_ACTIONS_SOCKET";

/// Fulcrum's person's actions socket on Base. It answers a call from a desktop
/// terminal, a console, or over SSH while the desktop runs.
pub const DEFAULT_ACTIONS_SOCKET: &str = "/run/crowbar-apps/actions";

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
