// SPDX-License-Identifier: MIT

use crowbar_actions::windows::{self, AGENT_WORKSPACE, SocketWindows, WindowList, WindowsFocusArgs};
use std::path::PathBuf;

pub(super) const APP_ID: &str = "com.crowbaros.Transfer";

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

    fn window(id: &str, app_id: &str, workspace: u32) -> WindowInfo {
        WindowInfo {
            id: id.into(),
            app_id: app_id.into(),
            title: "Transfer".into(),
            workspace,
            display: None,
            focused: false,
            minimized: false,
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
