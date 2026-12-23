use super::desktop_entry::parse_installed_entry;
use super::launch::{launch_for_thread, notify_start, request_launch, start_for};
use super::{
    Caller, DesktopEntry, Launch, MAX_DESKTOP_ENTRY_BYTES, MAX_START_ARG_BYTES, PERSONAL_APPLICATIONS,
    PERSONAL_MIMEAPPS, SYSTEM_MIMEAPPS, StartFor, current_locale, default_browser, default_launcher_socket_path,
    default_terminal, discover_system_in, main_group_pairs, merge_entries, read_personal_entries_in,
    system_application_dirs, try_exec_runs, valid_id,
};
use crate::error::ActionError;
use crate::settings_store;
use crate::windows::SocketWindows;
pub use crowbar_protocol::launcher::FolderApp;
use crowbar_protocol::launcher::{ActivationToken, FolderLaunch, Request};
use crowbar_protocol::lever::DirectoryIdentity;
use serde::{Deserialize, Serialize};
use std::env;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenFolderArgs {
    pub app: FolderApp,
    pub path: String,
    #[serde(default, rename = "for", skip_serializing_if = "Option::is_none")]
    pub start_for: Option<StartFor>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenFolderResult {
    pub app: FolderApp,
    pub path: String,
    #[serde(rename = "for")]
    pub started_for: StartFor,
}

#[derive(Clone, Debug)]
pub struct FolderApps {
    pub home: PathBuf,
    pub uid: u32,
    pub system_applications: Vec<PathBuf>,
    pub system_mimeapps: PathBuf,
}

pub(crate) struct Catalog {
    pub(crate) entries: Vec<DesktopEntry>,
    system_terminal: Option<DesktopEntry>,
}

impl Catalog {
    pub(crate) fn terminal(&self, personal: Option<&str>, system: Option<&str>) -> Option<&DesktopEntry> {
        default_terminal(personal, system, &self.entries).or(self.system_terminal.as_ref())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct FolderCommand {
    pub desktop: PathBuf,
    pub args: Vec<String>,
    pub directory: Option<PathBuf>,
}

impl FolderApps {
    pub fn for_user() -> Result<Self, ActionError> {
        let home = super::types::personal_home_dir().ok_or_else(|| ActionError::unavailable("No home folder."))?;
        settings_store::visible(home.join(PERSONAL_MIMEAPPS))?;
        Ok(Self {
            home,
            uid: crowbar_ipc::peer::current_euid(),
            system_applications: system_application_dirs(),
            system_mimeapps: SYSTEM_MIMEAPPS.into(),
        })
    }

    pub fn personal_mimeapps(&self) -> PathBuf {
        self.home.join(PERSONAL_MIMEAPPS)
    }

    pub(crate) fn personal_defaults(&self) -> Result<String, crowbar_fs::ReadError> {
        super::catalog::read_personal_text(&self.home, Path::new(PERSONAL_MIMEAPPS), self.uid)
    }

    pub fn terminal(&self, path: &OsStr, locale: &str) -> Result<PathBuf, String> {
        let catalog = self.catalog(path, locale);
        let [preferences, defaults] = self.mimeapps();
        catalog
            .terminal(preferences.as_deref(), defaults.as_deref())
            .map(|entry| entry.path.clone())
            .ok_or_else(|| "No terminal is installed".into())
    }

    /// The person's default web browser.
    pub fn browser(&self, path: &OsStr, locale: &str) -> Result<DesktopEntry, String> {
        let catalog = self.catalog(path, locale);
        let [preferences, defaults] = self.mimeapps();
        default_browser(preferences.as_deref(), defaults.as_deref(), &catalog.entries)
            .cloned()
            .ok_or_else(|| "No web browser is installed".into())
    }

    pub(crate) fn catalog(&self, path: &OsStr, locale: &str) -> Catalog {
        let runs = |program: &str| try_exec_runs(program, path, Some(&self.home));
        let personal = read_personal_entries_in(&self.home, Path::new(PERSONAL_APPLICATIONS), self.uid, locale, runs);
        let system = discover_system_in(&self.system_applications, locale, runs);
        Catalog {
            system_terminal: default_terminal(None, None, &system).cloned(),
            entries: merge_entries(&personal, system, locale),
        }
    }

    /// An installed app by its ID, whether or not the launcher lists it.
    pub(crate) fn installed(&self, id: &str, path: &OsStr, locale: &str) -> Option<DesktopEntry> {
        self.copies(id, path, locale).flatten().next()
    }

    pub(crate) fn copies(&self, id: &str, path: &OsStr, locale: &str) -> impl Iterator<Item = Option<DesktopEntry>> {
        let runs = |program: &str| try_exec_runs(program, path, Some(&self.home));
        valid_id(id)
            .then(|| super::catalog::entry_texts(&self.home, &self.system_applications, self.uid, id))
            .into_iter()
            .flatten()
            .map(move |(file, text)| parse_installed_entry(id.into(), file, &text, locale, runs))
    }

    pub(crate) fn mimeapps(&self) -> [Option<String>; 2] {
        [
            self.personal_defaults().ok(),
            std::fs::read_to_string(&self.system_mimeapps).ok(),
        ]
    }

    pub fn prepare(&self, folder: &FolderLaunch, path: &OsStr, locale: &str) -> Result<FolderCommand, String> {
        let command = match folder.app {
            FolderApp::Files => FolderCommand {
                desktop: self
                    .system_applications
                    .iter()
                    .map(|dir| dir.join("com.crowbaros.Files.desktop"))
                    .find(|entry| entry.is_file())
                    .ok_or("Files is unavailable.")?,
                args: vec![folder.path.clone()],
                directory: None,
            },
            FolderApp::Terminal => {
                let desktop = self.terminal(path, locale)?;
                let data = crowbar_fs::read_regular_bounded(&desktop, MAX_DESKTOP_ENTRY_BYTES)
                    .map_err(|_| "Could not read the chosen terminal's desktop entry.")?;
                let text = std::str::from_utf8(&data).map_err(|_| "The terminal's desktop entry is invalid.")?;
                if main_group_pairs(text).any(|(key, value)| {
                    (key == "Path" && !value.is_empty()) || (key == "DBusActivatable" && value == "true")
                }) {
                    return Err("The chosen terminal does not support starting in this folder.".into());
                }
                FolderCommand {
                    desktop,
                    args: vec![],
                    directory: Some(folder.path.clone().into()),
                }
            }
        };
        let current = location(&folder.path, folder.app).map_err(|error| error.message)?;
        if &current != folder {
            return Err("This folder moved or was replaced. Check its location.".into());
        }
        Ok(command)
    }
}

fn location(path: &str, app: FolderApp) -> Result<FolderLaunch, ActionError> {
    if !Path::new(path).is_absolute() || path.len() > MAX_START_ARG_BYTES || path.chars().any(char::is_control) {
        return Err(ActionError::invalid_input("Choose a folder by its full path."));
    }
    let unavailable = || ActionError::unavailable("Could not open this folder. Check its location and permissions.");
    let real = Path::new(path).canonicalize().map_err(|_| unavailable())?;
    let info = real.symlink_metadata().map_err(|_| unavailable())?;
    if !info.is_dir() || std::fs::read_dir(&real).is_err() {
        return Err(unavailable());
    }
    let path = real
        .to_str()
        .filter(|s| !s.chars().any(char::is_control))
        .ok_or_else(unavailable)?
        .to_string();
    Ok(FolderLaunch {
        app,
        path,
        identity: DirectoryIdentity::from(&info),
    })
}

/// Asks Base's launcher service at `socket` to open a folder. Only the shell's
/// socket takes an `activation_token`.
pub fn open_folder_at(
    socket: &Path,
    folder: FolderLaunch,
    activation_token: Option<ActivationToken>,
) -> Result<(), ActionError> {
    request_launch(
        socket,
        &Request::OpenFolder {
            folder,
            activation_token,
        },
    )
}

pub fn open_folder(args: &OpenFolderArgs) -> Result<OpenFolderResult, ActionError> {
    let caller = Caller::from_env(|name| env::var_os(name))?;
    let started_for = start_for(&caller, args.start_for)?;
    let folder = location(&args.path, args.app)?;
    let result = OpenFolderResult {
        app: folder.app,
        path: folder.path.clone(),
        started_for,
    };
    let windows = SocketWindows::from_env();
    let launcher_socket = default_launcher_socket_path();
    if let (Caller::Thread { id, socket }, StartFor::Agent) = (&caller, started_for) {
        let programs = FolderApps::for_user()?;
        let command = programs
            .prepare(&folder, &env::var_os("PATH").unwrap_or_default(), &current_locale())
            .map_err(ActionError::unavailable)?;
        let launch = Launch::at(&launcher_socket, &windows);
        notify_start(&caller, &windows)?;
        launch_for_thread(
            &launch,
            &command.desktop,
            &command.args,
            command.directory.as_deref(),
            id,
            socket,
        )?;
    } else {
        notify_start(&caller, &windows)?;
        open_folder_at(&launcher_socket, folder, None)?;
    }
    Ok(result)
}
