// SPDX-License-Identifier: MIT

use crowbar_actions::windows::{self, AGENT_WORKSPACE, SocketWindows, WindowList, WindowsFocusArgs};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub(super) const APP_ID: &str = "com.crowbaros.Transfer";

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Launch {
    Version,
    Help,
    Open(Vec<PathBuf>),
}

pub(super) fn parse(args: impl IntoIterator<Item = OsString>) -> Launch {
    let mut literal = false;
    let mut paths = Vec::new();
    for arg in args {
        if !literal {
            if arg == "--" {
                literal = true;
                continue;
            }
            if arg == "--help" || arg == "-h" {
                return Launch::Help;
            }
            if arg == "--version" || arg == "-V" {
                return Launch::Version;
            }
        }
        let path = std::path::absolute(&arg).unwrap_or_else(|_| PathBuf::from(arg));
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    Launch::Open(paths)
}

fn browsers<'a>(handler: &str, preferences: [Option<&'a str>; 2]) -> Vec<&'a str> {
    let mut tried = std::collections::BTreeSet::new();
    preferences
        .into_iter()
        .flatten()
        .flat_map(|text| crowbar_actions::apps::default_apps_for(text, handler))
        .chain(["chromium.desktop"])
        .filter(|id| tried.insert(*id))
        .collect()
}

pub(super) fn open_url(url: &str) -> Result<(), String> {
    use crowbar_actions::apps;

    let handler = if url
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("http://"))
    {
        "x-scheme-handler/http"
    } else {
        "x-scheme-handler/https"
    };
    let personal = std::env::var_os("HOME").and_then(|home| {
        apps::read_personal_entry_text(
            Path::new(&home),
            Path::new(apps::PERSONAL_MIMEAPPS),
            crowbar_ipc::current_euid(),
        )
    });
    let system = std::fs::read_to_string(apps::SYSTEM_MIMEAPPS).ok();
    let mut failure = String::from("No browser is available for this URL.");
    for id in browsers(handler, [personal.as_deref(), system.as_deref()]) {
        match apps::start(&apps::AppsStartArgs {
            id: id.to_owned(),
            files: Vec::new(),
            link: Some(url.to_owned()),
            start_for: None,
        }) {
            Ok(_) => return Ok(()),
            Err(error) => failure = error.message,
        }
    }
    Err(failure)
}

pub(super) fn focus_existing(paths: &[PathBuf]) -> bool {
    if !paths.is_empty() {
        return false;
    }
    let port = SocketWindows::from_env();
    let Some(window) = windows::list(&port).ok().and_then(review_window) else {
        return false;
    };
    windows::focus_window(&port, &WindowsFocusArgs { window }).is_ok()
}

fn review_window(list: WindowList) -> Option<String> {
    list.windows
        .into_iter()
        .filter(|window| window.app_id == APP_ID && window.workspace != AGENT_WORKSPACE)
        .max_by_key(|window| (window.focused, window.workspace == list.workspace, !window.minimized))
        .map(|window| window.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_actions::windows::WindowInfo;

    #[test]
    fn flag_names_after_the_separator_are_paths_in_selection_order() {
        for (arg, mode) in [
            ("--help", Launch::Help),
            ("-h", Launch::Help),
            ("--version", Launch::Version),
            ("-V", Launch::Version),
        ] {
            assert_eq!(parse([arg.into()]), mode);
            let paths = ["/example", arg, "--"].map(|arg| std::path::absolute(arg).unwrap());
            assert_eq!(
                parse(["/example", "--", arg, "--", arg].map(OsString::from)),
                Launch::Open(paths.to_vec())
            );
        }
    }

    #[test]
    fn browser_fallback_keeps_preference_order_and_tries_each_handler_once() {
        let handler = "x-scheme-handler/https";
        let personal = "[Default Applications]\nx-scheme-handler/https=first.desktop;second.desktop";
        let system = "[Default Applications]\nx-scheme-handler/https=first.desktop;chromium.desktop;third.desktop";
        assert_eq!(
            browsers(handler, [Some(personal), Some(system)]),
            ["first.desktop", "second.desktop", "chromium.desktop", "third.desktop"]
        );
        assert_eq!(browsers(handler, [None, None]), ["chromium.desktop"]);
    }

    fn window(id: &str, app_id: &str, workspace: u32) -> WindowInfo {
        WindowInfo {
            id: id.into(),
            app_id: app_id.into(),
            title: "Transfer".into(),
            workspace,
            display: None,
            focused: false,
            minimized: false,
            geometry: None,
        }
    }

    #[test]
    fn review_reuses_the_persons_transfer_window_on_the_current_workspace_first() {
        let mut list = WindowList {
            workspace: 1,
            windows: vec![
                window("0x1", APP_ID, AGENT_WORKSPACE),
                window("0x2", "com.crowbaros.Files", 1),
            ],
        };
        assert_eq!(review_window(list.clone()), None);
        list.windows.push(window("0x3", APP_ID, 3));
        assert_eq!(review_window(list.clone()).as_deref(), Some("0x3"));
        list.windows.push(window("0x4", APP_ID, 1));
        list.windows.push(window("0x5", APP_ID, 2));
        assert_eq!(review_window(list).as_deref(), Some("0x4"));
    }

    #[test]
    fn paths_from_files_always_open_a_new_send_window() {
        assert!(!focus_existing(&[PathBuf::from("/documents/notes.md")]));
    }
}
