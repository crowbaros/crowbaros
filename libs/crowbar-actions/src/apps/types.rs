use std::env;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::ActionError;
use crate::windows::{self, Door, WindowsPort};

/// Full parsed launcher entry shared between `crowbar-actions` and the shell's
/// launcher.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopEntry {
    pub id: String,
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    pub wm_class: String,
    pub keywords: String,
    pub icon_name: String,
    pub mime_types: Vec<String>,
    /// Whether the app can be given files: its `Exec=` has a `%f` or `%F`
    /// field code, or it declares a type of file. One that has neither runs
    /// or ignores a path added to its command, or takes links alone.
    #[serde(default)]
    pub takes_files: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<DesktopAction>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopAction {
    pub id: String,
    pub name: String,
    pub icon_name: String,
    pub exec: String,
}

/// Public summary of one startable application returned by `apps list`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub mime_types: Vec<String>,
}

impl From<&DesktopEntry> for AppInfo {
    fn from(entry: &DesktopEntry) -> Self {
        Self {
            id: entry.id.clone(),
            name: entry.name.clone(),
            description: entry.description.clone(),
            mime_types: entry.mime_types.clone(),
        }
    }
}

/// Empty arguments object for `apps list` (rejects unknown fields).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppsListArgs {}

/// Typed answer returned by `apps list`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppList {
    pub apps: Vec<AppInfo>,
}

/// Whose app `apps start` starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StartFor {
    /// The calling thread's own app, in its Agent's workspace. A thread's
    /// start is this unless it says otherwise.
    Agent,
    /// The person's app, on the person's workspace, through Base's launcher
    /// service. The person's own start is always this.
    Person,
}

/// Typed arguments accepted by `apps start`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppsStartArgs {
    pub id: String,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub link: Option<String>,
    /// Whose app to start. Absent, a thread starts its own and the person
    /// theirs.
    #[serde(default, rename = "for", skip_serializing_if = "Option::is_none")]
    pub start_for: Option<StartFor>,
}

/// Typed answer returned by `apps start`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppStartResult {
    pub id: String,
    pub name: String,
    pub started: bool,
    /// Whose app it started.
    #[serde(rename = "for")]
    pub started_for: StartFor,
}

/// Who calls `apps start`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Caller {
    /// The person, at a terminal, a console, or over SSH.
    Person,
    /// A thread, by its ID, with its own Wayland socket.
    Thread { id: String, socket: PathBuf },
}

impl Caller {
    /// The caller, from the environment read through `var`: a thread when
    /// `CROWBAR_THREAD_ID` is non-empty, with the socket in `WAYLAND_DISPLAY`
    /// ([`windows::resolve_door`]). A thread with no socket of its own is an
    /// error, never the person.
    pub fn from_env(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Result<Self, ActionError> {
        let thread = var(crate::root_helper::ENV_THREAD_ID)
            .filter(|id| !id.is_empty())
            .map(|id| id.to_string_lossy().into_owned());
        let Some(id) = thread else {
            return Ok(Self::Person);
        };
        match windows::resolve_door(var)? {
            Door::Thread(socket) => Ok(Self::Thread { id, socket }),
            Door::Person(_) => Err(ActionError::internal("A thread's call resolved to the person's door.")),
        }
    }
}

/// What `apps start` reaches: Base's launcher service for the person's apps,
/// Fulcrum's `crowbar_windows_v1` on the thread's socket, the `gio` that
/// starts a thread's app, where its output goes, and the log that output is
/// kept in.
pub struct Launch<'a> {
    pub launcher_socket: &'a Path,
    pub windows: &'a dyn WindowsPort,
    pub gio: &'a Path,
    pub apps_output: &'a Path,
    pub apps_log: &'a Path,
}

pub(super) fn personal_home_dir() -> Option<PathBuf> {
    env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute())
}
