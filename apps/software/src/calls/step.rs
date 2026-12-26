// SPDX-License-Identifier: MIT
//! The step that an installed app leaves to the person, such as signing in.

use super::Said;
use crowbar_actions::apps::{self, AppsStartArgs, FolderApps, current_locale};
use crowbar_actions::error::{ActionError, ErrorKind};
use crowbar_actions::vendor_apps::{VendorAppNextResult, VendorAppsNextArgs, VendorAppsPort};
use crowbar_vendor_apps::Engine;
use std::ffi::OsStr;

const NO_BROWSER: &str = "There is no default browser to go on in. Install Chromium, then try again.";
const NOT_STARTED: &str = "Your browser couldn't be started.";

fn next(app: &str, begin: bool) -> Result<VendorAppNextResult, ActionError> {
    Engine.next(&VendorAppsNextArgs {
        name: app.into(),
        begin,
    })
}

fn log(what: &str, error: &ActionError) {
    eprintln!("crowbaros-software: {what}: {error}");
}

pub(super) fn is_done(app: &str) -> Said<bool> {
    let asked = next(app, false).map(|answer| answer.done);
    asked.map_err(|error| {
        log("whether the next step is done is not known", &error);
        format!("{} doesn't say how far it is.", Engine.label(app))
    })
}

pub(super) fn begin(app: &str) -> Said<bool> {
    let browser = match its_browser() {
        Ok(browser) => browser,
        Err(_) if is_done(app) == Ok(true) => return Ok(true),
        Err(why) => return Err(why),
    };
    let answer = next(app, true).map_err(|error| {
        log("the next step could not begin", &error);
        let label = Engine.label(app);
        match error.kind {
            ErrorKind::Conflict => format!("{label} has to be set up first."),
            _ => format!("{label} gave no page to go on at. Try again in a while."),
        }
    })?;
    if let Some(link) = answer.link {
        open(browser, link).map_err(|error| {
            log("the page of the next step could not be opened", &error);
            NOT_STARTED.to_owned()
        })?;
    }
    Ok(answer.done)
}

fn its_browser() -> Said<String> {
    let apps = FolderApps::for_user().map_err(|error| {
        log("the browser of the next step is not known", &error);
        NOT_STARTED.to_owned()
    })?;
    browser(&apps, &std::env::var_os("PATH").unwrap_or_default())
}

fn browser(apps: &FolderApps, path: &OsStr) -> Said<String> {
    let browser = apps.browser(path, &current_locale()).map(|browser| browser.id);
    browser.map_err(|why| {
        eprintln!("crowbaros-software: {why}");
        NO_BROWSER.into()
    })
}

fn open(browser: String, link: String) -> Result<(), ActionError> {
    let args = AppsStartArgs {
        id: browser,
        files: Vec::new(),
        link: Some(link),
        start_for: None,
    };
    apps::start(&args).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_that_goes_on_in_a_browser_says_that_there_is_none_and_what_to_do() {
        let folder = tempfile::tempdir().unwrap();
        let system = folder.path().join("applications");
        let apps = FolderApps {
            home: folder.path().join("home"),
            uid: rustix::process::geteuid().as_raw(),
            system_applications: vec![system.clone()],
            system_mimeapps: folder.path().join("mimeapps.list"),
        };
        let found = || browser(&apps, OsStr::new("/usr/bin"));
        assert_eq!(found(), Err(NO_BROWSER.into()));
        std::fs::create_dir(&system).unwrap();
        let entry = "[Desktop Entry]\nType=Application\nName=Web\nExec=true\n";
        std::fs::write(system.join("web.desktop"), entry).unwrap();
        assert_eq!(found(), Err(NO_BROWSER.into()), "it is not known to be a browser");
        let default = "[Default Applications]\nx-scheme-handler/https=web.desktop\n";
        std::fs::write(&apps.system_mimeapps, default).unwrap();
        assert_eq!(found(), Ok("web.desktop".into()));
    }
}
