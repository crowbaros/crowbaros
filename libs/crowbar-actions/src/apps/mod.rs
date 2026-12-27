// SPDX-License-Identifier: MIT
//! Application catalog and launching OS actions (`apps list`, `apps start`).
//!
//! Reads startable `.desktop` entries from the person's own applications
//! directory (`~/.local/share/applications`, where Base's launcher service
//! reads them for the shell) and the system's (`$XDG_DATA_DIRS`, defaulting to
//! `/usr/local/share:/usr/share`) using the same XDG precedence, masking,
//! visibility, locale, and `TryExec` rules as the shell's launcher.
//!
//! `apps start` starts an application by its desktop entry ID (#612):
//!
//! - **Called by a thread**, it starts the app as the thread's own: `gio
//!   launch` on the thread's Wayland socket, in the thread's control group,
//!   so its windows open in the thread's Agent's workspace and do not take the
//!   person's keyboard.
//! - **Called by a thread with `for: "person"`**, or **called by the person**,
//!   it starts the person's app through Base's launcher service
//!   (`crowbar-launcher`), on the person's workspace and outside any thread's
//!   control group.
//!
//! Before a thread starts any app, it tells Fulcrum on its own socket
//! (`starting_app`), so that a window of the person's apps that opens while
//! the person types never takes their keyboard. That covers a
//! person's app the thread started for them, and an app that hands a
//! thread's start to a copy of it the person already runs.

mod catalog;
mod desktop_entry;
mod folder;
#[cfg(feature = "icons")]
mod icon_drawing;
mod icon_theme;
mod icons;
mod launch;
pub(crate) use launch::{launch_args, notify_start, request_launch, start_entry, start_for, validate_launch_size};
mod output;
mod terminal;
#[cfg(test)]
mod tests;
mod types;
mod uri;
mod web;
mod web_app;

pub use crowbar_ipc::line::MAX_LAUNCH_REQUEST_BYTES;

pub use catalog::{
    PERSONAL_APPLICATIONS, PERSONAL_BIN, PERSONAL_ICONS, current_locale, discover_personal_and_system,
    discover_system_in, entry_files, list, list_in, merge_entries, personal_application_dir,
    personal_application_dir_in, read_personal_entries_in, read_personal_entry_names, read_personal_entry_text,
    system_application_dirs, system_entry,
};
pub(crate) use catalog::{entry_folders, valid_id};
pub use desktop_entry::{
    HICOLOR_PNG_SIZES, MAX_DESKTOP_ENTRY_BYTES, action_entry, action_icons, could_be_desktop_entry, is_executable,
    main_group_pairs, matches_app_id, parse_desktop_entry, parse_desktop_entry_with, try_exec_runs,
    try_exec_runs_with_lstat, validate_args_for_desktop_file,
};
pub(crate) use folder::Catalog;
pub use folder::{FolderApp, FolderApps, FolderCommand, OpenFolderArgs, OpenFolderResult, open_folder, open_folder_at};
#[cfg(feature = "icons")]
pub use icon_drawing::{DRAWN_EDGES, MAX_ICON_SOURCE_EDGE, draw_icon, draw_icon_at};
pub use icon_theme::{FoundTheme, INDEX_FILE, IconTheme};
#[cfg(feature = "icons")]
pub use icons::draw_icon_at_path;
pub use icons::{IconFolders, MAX_PNG_ICON_BYTES, MAX_SVG_ICON_BYTES, hicolor_png_sizes};
#[cfg(test)]
pub(crate) use launch::start_with;
pub use launch::{
    ENV_LAUNCH_SOCKET, LaunchEnd, MAX_START_ARG_BYTES, MAX_START_ARGS, default_launcher_socket_path, gio_launch,
    launch_action_at, launch_desktop_at, start, start_as, wait_for_launch,
};
pub use output::{APPS_LOG, APPS_OUTPUT, DIAGNOSTIC_WAIT, LogMark, open_apps_output};
pub(crate) use terminal::{ADDED, REMOVED, associations, set_defaults};
pub use terminal::{
    FALLBACK_TERMINAL, PERSONAL_MIMEAPPS, SYSTEM_MIMEAPPS, TERMINAL_HANDLER, default_apps_for, default_browser,
    default_terminal,
};
pub use types::{
    AppInfo, AppList, AppStartResult, AppsListArgs, AppsStartArgs, Caller, DesktopAction, DesktopEntry, Launch,
    StartFor,
};
pub use uri::{is_valid_uri, looks_like_cli_link};
pub use web::{WEBSITE_ICON, check_address, end_of_host, site, web_app_host, web_app_id};
pub use web_app::{open_web_app, web_app_browser};
