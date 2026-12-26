// SPDX-License-Identifier: MIT

use super::*;
use crowbar_ui::capture_window_tree;
use crowbaros_software::model::item::{AppItem, From, Mine, State};
use crowbaros_software::model::job::{Doing, Ended, How};
use crowbaros_software::model::system::{SystemRow, Why};
use crowbaros_software::sample::updates::{self as samples, Scene};
use crowbaros_software::sample::{self, app, catalog};

fn from_void(name: &str, title: &str) -> Reading {
    let mut there = sample::packages();
    there.rows.push(SystemRow {
        name: name.into(),
        version: "1.0_1".into(),
        line: "Code editing".into(),
        why: Why::Added,
        needed_by: Vec::new(),
        unfinished: None,
        bytes: None,
    });
    there.apps.push(AppItem {
        id: ItemId::Package(name.into()),
        name: title.into(),
        line: "Code editing".into(),
        from: From::Void,
        mine: Mine::No,
        state: State::Installed,
        opens: Some(format!("{name}-void.desktop")),
        revision: None,
        ..sample::own_recipe()
    });
    Reading::Packages(Loaded::Ready(there))
}

fn walked(page: &mut Shown<'_>, key: &str, steps: usize) -> Vec<String> {
    let mut stops = Vec::new();
    for _ in 0..steps {
        page.keys(key);
        stops.push(page.focused());
    }
    stops
}

fn is_over(job: JobView, how: How) -> JobView {
    let ended = Ended {
        how,
        why: (how == How::Failed).then(|| "No.".into()),
        notes: Vec::new(),
        printed: None,
    };
    JobView {
        ended: Some(ended),
        ..job
    }
}

#[gpui::test]
fn an_app_and_a_package_of_one_name_are_two_rows_to_the_keyboard(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    page.reads(Part::Packages, from_void("vscode", "Code - OSS"));
    page.keys("ctrl-l");
    page.win.simulate_input("cod");
    page.win.run_until_parked();
    let stops = [
        "Code - OSS (vscode)",
        "Open Code - OSS",
        "Visual Studio Code",
        "Install Visual Studio Code",
        "Zed",
    ];
    assert_eq!(walked(&mut page, "tab", 5), stops);
    let mut back: Vec<&str> = stops[..4].to_vec();
    back.reverse();
    assert_eq!(walked(&mut page, "shift-tab", 4), back);
}

#[gpui::test]
fn an_app_with_nothing_to_open_says_it_is_installed_and_keeps_the_keyboard(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    page.tab_to("Install Spotify");
    page.keys("enter");
    page.job(Some(sample::installing()));
    assert_eq!(page.focused(), "Installing Spotify");
    let mut apps = catalog(Path::new(""));
    let spotify = apps.iter_mut().find(|item| item.id == app("spotify")).unwrap();
    spotify.state = State::Installed;
    let warnings = Vec::new();
    page.machine.set(Part::Catalog, Reading::Catalog { apps, warnings });
    page.job(Some(is_over(sample::installing(), How::Done)));
    assert_eq!(page.focused(), "Spotify");
    page.tree()
        .assert_visible(Role::Group, "Spotify, Music and podcasts, installed");
}

#[gpui::test]
fn a_row_that_is_scrolled_away_keeps_the_keyboard_and_its_place(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::System(Listed::Installed)), cx);
    for (moves, next) in [("tab", "Remove krita…"), ("down", "LuaJIT"), ("up", "htop")] {
        page.keys("ctrl-1 ctrl-4");
        page.tab_to("krita");
        page.keys("shift-pagedown shift-pagedown shift-pagedown shift-pagedown");
        assert_eq!(page.focused(), "krita");
        page.keys(moves);
        assert_eq!(page.focused(), next);
        let tree = page.tree();
        let focused = tree.controls.iter().find(|control| control.focused).unwrap();
        assert!(!focused.hidden, "{next} is brought into view");
    }
}

#[gpui::test]
fn an_earlier_failure_does_not_lose_the_keyboard_after_a_removal(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::System(Listed::Installed)), cx);
    let earlier = JobView {
        job: "1798210000-3".into(),
        ..is_over(sample::installing(), How::Failed)
    };
    page.job(Some(earlier));
    page.tab_to("Remove krita…");
    page.keys("enter tab enter");
    page.job(Some(JobView {
        item: ItemId::Package("krita".into()),
        name: "krita".into(),
        doing: Doing::Remove,
        ..sample::installing()
    }));
    let mut left = sample::packages();
    left.rows.retain(|row| row.name != "krita");
    page.reads(Part::Packages, Reading::Packages(Loaded::Ready(left)));
    assert_eq!(page.focused(), "LuaJIT");
}

fn updates(page: &mut Shown<'_>, scene: Option<Scene>, state: Option<crowbar_actions::job::JobState>) {
    let mut report = scene.map(|scene| samples::report(scene, 1, 2));
    if let (Some(report), Some(state)) = (&mut report, state) {
        report.state = state;
    }
    page.app.update_in(page.win, |app, _, cx| {
        app.updates
            .update(cx, |updates, cx| updates.pose(report, samples::ready(3), &[], cx));
    });
    page.win.run_until_parked();
}

#[gpui::test]
fn the_actions_of_updates_keep_the_keyboard_through_a_look_and_an_update(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Updates), cx);
    updates(&mut page, None, None);
    page.tab_to("Check again");
    page.keys("enter");
    assert_eq!(page.focused(), "Check again");
    updates(&mut page, None, None);
    page.tab_to("Update everything");
    updates(
        &mut page,
        Some(Scene::Updating),
        Some(crowbar_actions::job::JobState::Asking),
    );
    assert_eq!(page.focused(), "Cancel");
    updates(&mut page, Some(Scene::Updating), None);
    assert_eq!(page.focused(), "Details");
    updates(&mut page, Some(Scene::Result), None);
    assert_eq!(page.focused(), "Details");
}

#[gpui::test]
fn a_button_that_goes_dead_under_the_keyboard_keeps_it(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    page.tab_to("Install Brave");
    page.reads(Part::Network, Reading::Network { online: false });
    assert_eq!(page.focused(), "Install Brave");
    page.machine.asked();
    page.keys("enter");
    assert_eq!(page.machine.asked(), []);
    page.keys("tab shift-tab");
    assert_ne!(page.focused(), "Install Brave", "Tab passes by what is disabled");
}

#[gpui::test]
fn the_link_of_an_update_holds_what_its_row_says_so_its_focus_ring_is_behind_it(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Updates), cx);
    updates(&mut page, None, None);
    let tree = capture_window_tree(page.win).unwrap();
    let named = |name: &str, role: Role| {
        let mut nodes = tree.nodes.iter();
        nodes
            .find(|(_, node)| node.role() == role && node.label() == Some(name))
            .unwrap()
    };
    let (_, link) = named("Ghostty", Role::Link);
    let (versions, _) = named("1.3.1 → 1.4.0", Role::Label);
    assert!(link.children().contains(versions));
}
