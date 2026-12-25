// SPDX-License-Identifier: MIT

use super::{FolderApps, check_address, current_locale, is_executable};
use crate::error::ActionError;
use crate::root_helper::{UnknownCaller, own_cgroup, thread_id_from_env, thread_of};
use crowbar_ipc::root_helper::ENV_THREAD_ID;
use std::ffi::OsStr;
use std::os::unix::process::CommandExt;
use std::process::Command;

fn chromium_browsers(is_thread: bool) -> Vec<Command> {
    let mut browsers = vec![
        Command::new("chromium"),
        Command::new("google-chrome"),
        Command::new("brave-browser"),
        Command::new("microsoft-edge"),
    ];
    if !is_thread {
        browsers.push(Command::new("vivaldi-stable"));
    }
    browsers
}

fn browser_for_web_apps(is_thread: bool, default: Option<&str>, runs: impl Fn(&str) -> bool) -> Option<Command> {
    let is_there = |browser: &Command| browser.get_program().to_str().is_some_and(&runs);
    let is_default = |browser: &Command| {
        default
            .and_then(|id| id.strip_suffix(".desktop"))
            .is_some_and(|name| browser.get_program() == OsStr::new(name))
    };
    let mut installed: Vec<Command> = chromium_browsers(is_thread).into_iter().filter(is_there).collect();
    let chosen = installed.iter().position(is_default).unwrap_or_default();
    (chosen < installed.len()).then(|| installed.swap_remove(chosen))
}

fn own_thread() -> Result<Option<String>, ActionError> {
    let unknown = |why: UnknownCaller| {
        ActionError::permission_denied(match why {
            UnknownCaller::Unreadable => "Could not tell which thread opens this web app.",
            UnknownCaller::StartedByBus => {
                "The session bus started this program, so it can't open a web app. Open it from the launcher."
            }
        })
    };
    let cgroup = own_cgroup().map_err(|_| unknown(UnknownCaller::Unreadable))?;
    thread_of(thread_id_from_env(), &cgroup).map_err(unknown)
}

fn persons_browser(apps: &FolderApps, path: &OsStr, locale: &str, runs: impl Fn(&str) -> bool) -> Option<String> {
    let default = apps.browser(path, locale).ok();
    let chosen = browser_for_web_apps(false, default.as_ref().map(|entry| entry.id.as_str()), runs)?;
    let program = chosen.get_program().to_string_lossy().into_owned();
    let entry = apps.installed(&format!("{program}.desktop"), path, locale);
    Some(entry.map_or(program, |entry| entry.name))
}

/// The name of the browser that [`open_web_app`] opens the person's web apps
/// in now, or `None` when none that can is installed.
pub fn web_app_browser() -> Result<Option<String>, ActionError> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let apps = FolderApps::for_user()?;
    Ok(persons_browser(&apps, &path, &current_locale(), is_executable))
}

/// Opens the web app at `address` in a window of its own, in place of this
/// process: in the person's default browser when that is built on Chromium,
/// and otherwise in Chromium, or in the next such browser that is installed. For
/// a thread it takes only a browser that gives the thread a profile of its own,
/// never one with the person's sign-ins, and it opens none for a program that
/// may be a thread's and cannot be told from one. It returns only when it
/// cannot.
pub fn open_web_app(address: &str) -> ActionError {
    if let Err(refused) = check_address(address) {
        return ActionError::invalid_input(refused);
    }
    let thread = match own_thread() {
        Ok(thread) => thread,
        Err(refused) => return refused,
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    let default = match FolderApps::for_user() {
        Ok(apps) => apps.browser(&path, &current_locale()).ok(),
        Err(unseen) => return unseen,
    };
    let is_thread = thread.is_some();
    let default = default.as_ref().map(|entry| entry.id.as_str());
    let Some(mut browser) = browser_for_web_apps(is_thread, default, is_executable) else {
        return ActionError::unavailable(if is_thread {
            "No browser that opens web apps in a profile of a thread's own is installed. Install Chromium from Software."
        } else {
            "No browser that opens web apps is installed. Install Chromium from Software."
        });
    };
    if let Some(thread) = thread {
        browser.env(ENV_THREAD_ID, thread);
    }
    let failed = browser.arg(format!("--app={address}")).exec();
    let name = browser.get_program().display();
    ActionError::unavailable(format!("{name} could not be started: {failed}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vendor_apps::recipe::Places;
    use proptest::prelude::*;
    use std::fs;

    const THREAD_PROFILE: &str = include_str!("../../../../base/desktop/thread-profile.sh");

    #[test]
    fn a_thread_is_given_the_browsers_whose_settings_its_start_script_keeps_it_from_and_no_other() {
        let (_, persons) = THREAD_PROFILE.split_once("for persons in ").unwrap();
        let (persons, _) = persons.split_once("; do").unwrap();
        let kept: Vec<&str> = persons
            .split('"')
            .filter_map(|word| word.strip_prefix("$config/"))
            .collect();
        let recipes = Places {
            person: "/nonexistent".into(),
            shipped: concat!(env!("CARGO_MANIFEST_DIR"), "/recipes").into(),
        };
        let has_a_profile_for_threads = |browser: &str| match recipes.find(browser).unwrap() {
            Some(found) => {
                let recipe = found.download().unwrap();
                let folders = recipe.remove.as_ref().map_or(&[][..], |removal| &removal.keeps[..]);
                let mut settings = folders.iter().filter_map(|folder| folder.strip_prefix(".config/"));
                recipe.start.is_some() && settings.any(|folder| kept.contains(&folder))
            }
            None => kept.contains(&browser),
        };
        let programs = |is_thread: bool| -> Vec<String> {
            let browsers = chromium_browsers(is_thread);
            browsers
                .iter()
                .map(|browser| browser.get_program().to_str().unwrap().to_string())
                .collect()
        };
        let mut separated = programs(false);
        separated.retain(|browser| has_a_profile_for_threads(browser));
        assert_eq!(programs(true), separated);
        assert_eq!(separated.len(), kept.len(), "{kept:?}");
    }

    #[test]
    fn the_browser_of_web_apps_is_named_as_its_launcher_entry_names_it() {
        let dir = tempfile::tempdir().unwrap();
        let system = dir.path().join("applications");
        fs::create_dir_all(&system).unwrap();
        let mime = "MimeType=text/html;x-scheme-handler/http;x-scheme-handler/https;";
        for (id, name) in [
            ("chromium", "Chromium"),
            ("brave-browser", "Brave"),
            ("firefox", "Firefox"),
        ] {
            let entry = format!("[Desktop Entry]\nType=Application\nName={name}\nExec=/bin/sh\n{mime}\n");
            fs::write(system.join(format!("{id}.desktop")), entry).unwrap();
        }
        let named = |default: &str, there: &[&str]| {
            let mimeapps = dir.path().join("mimeapps.list");
            let handler = format!("[Default Applications]\nx-scheme-handler/https={default}.desktop\n");
            fs::write(&mimeapps, handler).unwrap();
            let apps = FolderApps {
                home: dir.path().join("home"),
                uid: crowbar_ipc::peer::current_euid(),
                system_applications: vec![system.clone()],
                system_mimeapps: mimeapps,
            };
            persons_browser(&apps, OsStr::new("/bin"), "C", |program| there.contains(&program))
        };
        let all = ["chromium", "brave-browser", "firefox"];
        assert_eq!(named("brave-browser", &all).as_deref(), Some("Brave"));
        assert_eq!(named("firefox", &all).as_deref(), Some("Chromium"));
        assert_eq!(named("firefox", &["google-chrome"]).as_deref(), Some("google-chrome"));
        assert_eq!(named("firefox", &["firefox"]), None);
    }

    proptest! {
        #[test]
        fn a_web_app_opens_in_the_default_browser_where_that_is_built_on_chromium_and_else_in_the_first_installed(
            there in prop::collection::btree_set(0usize..5, 0..5),
            default in prop::option::of(0usize..7),
            is_thread in any::<bool>(),
        ) {
            let known = ["chromium", "google-chrome", "brave-browser", "microsoft-edge", "vivaldi-stable", "firefox", "zen"];
            let installed: Vec<&str> = there.iter().map(|at| known[*at]).collect();
            let default = default.map(|at| known[at]);
            let entry = default.map(|name| format!("{name}.desktop"));
            let chosen = browser_for_web_apps(is_thread, entry.as_deref(), |name| installed.contains(&name));
            let usable: Vec<&str> = installed.iter().copied().filter(|name| !(is_thread && *name == "vivaldi-stable")).collect();
            let wanted = default.filter(|name| usable.contains(name)).or(usable.first().copied());
            prop_assert_eq!(chosen.as_ref().and_then(|browser| browser.get_program().to_str()), wanted);
        }
    }
}
