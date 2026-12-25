// SPDX-License-Identifier: MIT

use super::{FolderApps, check_address, current_locale, is_executable};
use crate::error::ActionError;
use std::ffi::OsStr;
use std::os::unix::process::CommandExt;
use std::process::Command;

fn chromium_browsers() -> [Command; 5] {
    [
        Command::new("chromium"),
        Command::new("google-chrome"),
        Command::new("brave-browser"),
        Command::new("microsoft-edge"),
        Command::new("vivaldi-stable"),
    ]
}

fn browser_for_web_apps(default: Option<&str>, runs: impl Fn(&str) -> bool) -> Option<Command> {
    let is_there = |browser: &Command| browser.get_program().to_str().is_some_and(&runs);
    let is_default = |browser: &Command| {
        default
            .and_then(|id| id.strip_suffix(".desktop"))
            .is_some_and(|name| browser.get_program() == OsStr::new(name))
    };
    let mut installed: Vec<Command> = chromium_browsers().into_iter().filter(is_there).collect();
    let chosen = installed.iter().position(is_default).unwrap_or_default();
    (chosen < installed.len()).then(|| installed.swap_remove(chosen))
}

/// Opens the web app at `address` in a window of its own, in place of this
/// process: in the person's default browser when that is built on Chromium,
/// and otherwise in Chromium, or in the next such browser that is installed.
/// It returns only when it cannot.
pub fn open_web_app(address: &str) -> ActionError {
    if let Err(refused) = check_address(address) {
        return ActionError::invalid_input(refused);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let default = match FolderApps::for_user() {
        Ok(apps) => apps.browser(&path, &current_locale()).ok(),
        Err(unseen) => return unseen,
    };
    let Some(mut browser) = browser_for_web_apps(default.as_ref().map(|entry| entry.id.as_str()), is_executable) else {
        return ActionError::unavailable(
            "No browser that opens web apps is installed. Install Chromium from Software.",
        );
    };
    let failed = browser.arg(format!("--app={address}")).exec();
    let name = browser.get_program().display();
    ActionError::unavailable(format!("{name} could not be started: {failed}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn a_web_app_opens_in_the_default_browser_where_that_is_built_on_chromium_and_else_in_the_first_installed(
            there in prop::collection::btree_set(0usize..5, 0..5),
            default in prop::option::of(0usize..7),
        ) {
            let known = ["chromium", "google-chrome", "brave-browser", "microsoft-edge", "vivaldi-stable", "firefox", "zen"];
            let installed: Vec<&str> = there.iter().map(|at| known[*at]).collect();
            let default = default.map(|at| known[at]);
            let entry = default.map(|name| format!("{name}.desktop"));
            let chosen = browser_for_web_apps(entry.as_deref(), |name| installed.contains(&name));
            let wanted = default.filter(|name| installed.contains(name)).or(installed.first().copied());
            prop_assert_eq!(chosen.as_ref().and_then(|browser| browser.get_program().to_str()), wanted);
        }
    }
}
