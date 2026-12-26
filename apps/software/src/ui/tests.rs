// SPDX-License-Identifier: MIT

mod agent;
mod focus;
mod keyboard;
mod navigation;
mod pages;
mod presses;
mod setup;
mod unread;
mod website;

use super::updates::{Calls, Updates};
use super::*;
use crowbar_actions::job::{JobRequest, Jobs};
use crowbar_ui::{TreeReport, assert_window_tree};
use crowbaros_software::model::job::JobView;
use crowbaros_software::sample::scripted::{Asked, Scripted};
use gpui::{TestAppContext, VisualTestContext, px, size};
use gpui_component::Root;
use std::path::Path;

pub(crate) struct Shown<'a> {
    pub(crate) app: Entity<Software>,
    pub(crate) machine: Arc<Scripted>,
    pub(crate) win: &'a mut VisualTestContext,
}

pub(crate) fn shown(opening: Opening, cx: &mut TestAppContext) -> Shown<'_> {
    cx.update(crate::init);
    let machine = Arc::new(Scripted::new(Path::new("")));
    let nowhere = Path::new("/nonexistent/software").to_path_buf();
    let mut app = None;
    let of_window = machine.clone();
    let (_, win) = cx.add_window_view(|w, cx| {
        let updates = cx.new(|cx| Updates::new(Calls::IDLE, Some(Jobs::at(nowhere)), cx));
        let software = cx.new(|cx| Software::new(of_window, updates, opening, w, cx));
        app = Some(software.clone());
        Root::new(software, w, cx)
    });
    win.simulate_resize(size(px(940.), px(660.)));
    win.run_until_parked();
    let app = app.unwrap();
    Shown { app, machine, win }
}

pub(crate) fn window(cx: &mut TestAppContext) -> (Entity<Software>, &mut VisualTestContext) {
    let shown = shown(Opening::At(Route::Discover(None)), cx);
    (shown.app, shown.win)
}

impl Shown<'_> {
    pub(super) fn tree(&mut self) -> TreeReport {
        assert_window_tree(self.win)
    }

    pub(super) fn click(&mut self, role: Role, name: &str) {
        self.tree().assert_visible(role, name).click(self.win);
        self.win.run_until_parked();
    }

    pub(super) fn keys(&mut self, keys: &str) {
        self.win.simulate_keystrokes(keys);
        self.win.run_until_parked();
    }

    pub(super) fn focused(&mut self) -> String {
        let tree = self.tree();
        let focused = tree.controls.iter().find(|control| control.focused);
        focused.map_or_default(|control| control.name.clone())
    }

    pub(super) fn tab_to(&mut self, name: &str) {
        for _ in 0..80 {
            if self.focused() == name {
                return;
            }
            self.keys("tab");
        }
        panic!("Tab never reaches {name}");
    }

    pub(super) fn resize(&mut self, width: f32, height: f32) {
        self.win.simulate_resize(size(px(width), px(height)));
        self.win.run_until_parked();
    }

    pub(super) fn route(&mut self) -> Route {
        self.win.update(|_, cx| self.app.read(cx).route.clone())
    }

    pub(super) fn reads(&mut self, part: Part, reading: Reading) {
        self.machine.set(part, reading);
        self.win.run_until_parked();
    }

    pub(super) fn job(&mut self, job: Option<JobView>) {
        self.reads(
            Part::Job,
            Reading::Job {
                app: job,
                updating: None,
            },
        );
    }
}

#[gpui::test]
fn every_page_opens_from_its_link_and_names_its_controls(cx: &mut TestAppContext) {
    for (link, heading) in [
        (None, "Discover"),
        (Some("crowbar-packages://discover"), "Discover"),
        (Some("crowbar-packages://installed"), "Installed"),
        (Some("crowbar-packages://updates"), "Updates"),
        (Some("crowbar-packages://vendor-apps"), "Updates"),
        (Some("crowbar-packages://system"), "System packages"),
        (Some("crowbar-packages://app/spotify"), "Spotify"),
        (
            Some("crowbar-packages://app/google-chrome/remove"),
            "Remove Google Chrome?",
        ),
        (Some("crowbar-packages://package/notion"), "notion"),
        (Some("crowbar-packages://website"), "Add a website"),
    ] {
        let page = shown(crowbaros_software::model::links::opening(link), cx);
        assert_window_tree(page.win).assert_visible(Role::Heading, heading);
    }
    let page = shown(Opening::Nowhere, cx);
    let tree = assert_window_tree(page.win);
    tree.assert_visible(Role::Heading, "Discover");
    tree.assert_visible(Role::Alert, LEADS_NOWHERE);
}

#[gpui::test]
fn a_launcher_entry_opens_the_question_of_what_owns_it(cx: &mut TestAppContext) {
    let page = shown(Opening::RemoveOwnerOf("nobody.desktop".into()), cx);
    let tree = assert_window_tree(page.win);
    tree.assert_visible(Role::Heading, "Installed");
    tree.assert_visible(Role::Alert, LEADS_NOWHERE);
    page.machine
        .owns("signal-desktop.desktop", ItemId::App("signal".into()));
    page.app.update_in(page.win, |app, w, cx| {
        app.open(Opening::RemoveOwnerOf("signal-desktop.desktop".into()), w, cx);
    });
    page.win.run_until_parked();
    assert_window_tree(page.win).assert_visible(Role::Heading, "Remove Signal?");
}

#[gpui::test]
fn a_launcher_entry_whose_owner_cannot_be_looked_up_can_be_asked_about_again(cx: &mut TestAppContext) {
    use crowbaros_software::model::links::OWNER_IS_UNKNOWN;
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    let entry = "signal-desktop.desktop";
    page.machine.cannot_look_up(entry, OWNER_IS_UNKNOWN);
    page.app.update_in(page.win, |app, w, cx| {
        app.open(Opening::RemoveOwnerOf(entry.into()), w, cx);
    });
    page.win.run_until_parked();
    let tree = page.tree();
    tree.assert_visible(Role::Heading, "Installed");
    tree.assert_visible(Role::Alert, OWNER_IS_UNKNOWN);
    assert!(tree.find(Role::Alert, LEADS_NOWHERE).is_none());
    page.click(Role::Button, "Try again");
    page.tree().assert_visible(Role::Alert, OWNER_IS_UNKNOWN);
    page.machine.owns(entry, ItemId::App("signal".into()));
    page.click(Role::Button, "Try again");
    page.tree().assert_visible(Role::Heading, "Remove Signal?");
}

#[gpui::test]
fn install_asks_for_a_job_and_a_refusal_is_said(cx: &mut TestAppContext) {
    let page = shown(Opening::At(Route::Discover(None)), cx);
    page.machine.asked();
    let install = |page: &mut Shown<'_>| {
        assert_window_tree(page.win)
            .assert_visible(Role::Button, "Install Brave")
            .click(page.win);
        page.win.run_until_parked();
    };
    let mut page = page;
    install(&mut page);
    let request = JobRequest::Install {
        name: "brave-browser".into(),
        revision: "0".repeat(64),
        release: None,
    };
    assert_eq!(page.machine.asked(), [Asked::Start(request)]);
    page.machine
        .refuse("Spotify is being installed. Try again when it is done.");
    install(&mut page);
    assert_window_tree(page.win).assert_visible(Role::Alert, "Spotify is being installed. Try again when it is done.");
}

#[gpui::test]
fn a_change_the_machine_tells_of_is_read_again(cx: &mut TestAppContext) {
    let page = shown(Opening::At(Route::Discover(None)), cx);
    let open = "Open Google Chrome";
    assert_window_tree(page.win).assert_visible(Role::Button, open);
    page.machine.set(
        Part::Catalog,
        Reading::Catalog {
            apps: Vec::new(),
            warnings: Vec::new(),
        },
    );
    page.win.run_until_parked();
    assert!(assert_window_tree(page.win).find(Role::Button, open).is_none());
}

#[gpui::test]
fn typing_searches_and_escape_goes_back_to_the_page_before(cx: &mut TestAppContext) {
    let page = shown(Opening::At(Route::Installed), cx);
    page.win.simulate_keystrokes("ctrl-l");
    page.win.simulate_input("notion");
    page.win.run_until_parked();
    assert_window_tree(page.win).assert_visible(Role::Heading, "“notion”");
    page.win.simulate_keystrokes("escape");
    page.win.run_until_parked();
    assert_window_tree(page.win).assert_visible(Role::Heading, "Installed");
}
