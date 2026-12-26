// SPDX-License-Identifier: MIT
//! The scenes of an app from Void's packages with setup and a step of the
//! person's own.

use super::super::Software;
use crowbar_actions::job::NextStep;
use crowbaros_software::model::act::Route;
use crowbaros_software::model::item::State;
use crowbaros_software::model::job::{Doing, Ended, How, JobView};
use crowbaros_software::model::page::Details;
use crowbaros_software::model::shelf::{InstalledApp, Loaded, Part, Reading};
use crowbaros_software::sample::{self, scripted::Scripted};
use std::path::Path;

pub(super) const SCENES: [&str; 10] = [
    "void-app",
    "after-install",
    "in-the-browser",
    "installed-elsewhere",
    "setup-unfinished",
    "setup-failed",
    "setup-failed-elsewhere",
    "setup-listed",
    "void-app-needed",
    "remove-void-app",
];

pub(super) fn route(scene: &str) -> Route {
    let tailscale = sample::app("tailscale");
    match scene {
        "installed-elsewhere" | "setup-failed-elsewhere" => Route::Discover(None),
        "setup-listed" => Route::Installed,
        "remove-void-app" => Route::Remove(tailscale),
        _ => Route::Item(tailscale),
    }
}

pub(super) fn pose(scene: &str, machine: &Scripted, icons: &Path) {
    let id = sample::app("tailscale");
    let mut apps = sample::catalog(icons);
    for tailscale in apps.iter_mut().filter(|item| item.id == id && scene != "void-app") {
        tailscale.state = State::Installed;
    }
    let warnings = Vec::new();
    machine.set(Part::Catalog, Reading::Catalog { apps, warnings });
    let is_unfinished = scene.starts_with("setup-");
    if scene != "void-app"
        && let Some(Details::App(mut app)) = sample::details(&id)
    {
        app.installed = true;
        app.version = Some("1.106.4_1".into());
        app.removes_packages = std::mem::take(&mut app.missing_packages);
        if let Some(setup) = &mut app.setup {
            setup.unfinished = is_unfinished;
            setup.turns_off.clone_from(&setup.services);
            if is_unfinished {
                setup.services_off.clone_from(&setup.services);
            }
            if scene == "void-app-needed" {
                setup.needed_by = vec!["netbird".into()];
            }
        }
        machine.say(id.clone(), Ok(Details::App(app)));
    }
    let mut installed = sample::installed();
    installed.push(InstalledApp {
        name: "tailscale".into(),
        version: Some("1.106.4_1".into()),
        bytes: None,
        setup_unfinished: is_unfinished,
    });
    machine.set(Part::Installed, Reading::Installed(Loaded::Ready(installed)));
    if let "setup-failed" | "setup-failed-elsewhere" | "installed-elsewhere" = scene {
        let app = Some(job(is_unfinished));
        machine.set(Part::Job, Reading::Job { app, updating: None });
    }
}

fn job(has_failed: bool) -> JobView {
    let failed = |words: &str| has_failed.then(|| words.to_owned());
    JobView {
        item: sample::app("tailscale"),
        name: "Tailscale".into(),
        doing: Doing::Install,
        ended: Some(Ended {
            how: if has_failed { How::Failed } else { How::Done },
            why: failed("The tailscaled service did not start."),
            notes: Vec::new(),
            printed: failed("tailscale-1.106.4_1: installed successfully.\nThe tailscaled service did not start."),
        }),
        next: (!has_failed).then(|| NextStep {
            label: "Sign in".into(),
            says: "One step left. Sign in to add this machine to your network.".into(),
        }),
        ..sample::installing()
    }
}

pub(super) fn pose_the_window(scene: &str, software: &mut Software) {
    if scene == "in-the-browser" {
        let begun = software.shelf.begin(&sample::app("tailscale"));
        begun.map(|begun| software.shelf.hear(&begun, Some(false)));
    }
}
