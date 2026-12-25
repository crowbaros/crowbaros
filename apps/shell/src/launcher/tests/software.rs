// SPDX-License-Identifier: MIT

use super::{app_entry, opened, test_model};
use crate::{
    catalog::{AppEntry, Catalog},
    events::Event,
    handle_events,
    icons::Icons,
    launcher::{Launcher, toggle, toggle_applications},
    launcher_client::{ICON_EDGE, LauncherClient, Software},
    model::Model,
};
use crowbar_protocol::launcher::{AppOffer, MAX_SHELL_REQUEST_BYTES, SOFTWARE_DESKTOP};
use gpui::{App, Entity, Role, TestAppContext, VisualTestContext, Window, px, size};
use serde_json::{Value, json};
use std::{os::unix::net::UnixListener, sync::Arc};

const DISK_USAGE: &str = "org.gnome.baobab.desktop";

fn offer(title: &str, line: &str, words: &str) -> AppOffer {
    let name = title.to_lowercase().replace(' ', "-");
    AppOffer {
        icon: format!("catalog:{name}"),
        name,
        title: title.into(),
        line: line.into(),
        words: words.into(),
        plate: false,
    }
}

fn catalog(apps: Vec<AppEntry>) -> Catalog {
    Catalog {
        apps,
        software: Software {
            offers: vec![
                offer("Spotify", "Music and podcasts", "audio songs"),
                offer("Google Chrome", "Google's web browser", "web internet"),
                offer("Zed", "Fast code editor", "ide programming"),
                offer("Cursor", "Code editor with AI", "ide programming"),
                offer(
                    "Visual Studio Code",
                    "Microsoft's code editor",
                    "ide programming vscode",
                ),
                offer("Ghostty", "Fast terminal", "console shell"),
                offer("Éditeur", "Notes", ""),
            ],
            removable: [DISK_USAGE.to_owned()].into(),
        },
        ..Default::default()
    }
}

fn learn(model: &Entity<Model>, catalog: Catalog, win: &mut VisualTestContext) {
    win.cx.update(|cx| {
        if handle_events(model, vec![Event::Apps(catalog)], cx) {
            cx.refresh_windows();
        }
    });
    win.run_until_parked();
}

fn model_of(win: &mut VisualTestContext) -> Entity<Model> {
    win.update(|w, cx| w.root::<Launcher>().unwrap().unwrap().read(cx).model.clone())
}

fn rows(win: &mut VisualTestContext) -> Vec<String> {
    let tree = crowbar_ui::assert_window_tree(win);
    let options = tree
        .controls
        .into_iter()
        .filter(|control| control.role == Role::ListBoxOption);
    options.map(|control| control.name).collect()
}

fn search(win: &mut VisualTestContext, text: &str) -> Vec<String> {
    win.simulate_keystrokes("ctrl-a backspace");
    win.simulate_input(text);
    win.run_until_parked();
    rows(win)
}

fn asks(rows: &[String]) -> bool {
    rows.first().is_some_and(|row| row.starts_with("Ask Agent"))
}

fn apps() -> Vec<AppEntry> {
    vec![
        app_entry("chromium.desktop", "Chromium"),
        app_entry(DISK_USAGE, "Disk Usage"),
    ]
}

#[gpui::test]
fn an_app_that_is_not_installed_is_offered_by_its_name_and_its_words_below_all_that_is(cx: &mut TestAppContext) {
    let (model, _, mut win) = opened(cx);
    learn(&model, catalog(apps()), &mut win);
    assert!(!rows(&mut win).iter().any(|row| row.starts_with("Install")));
    for typed in [
        "spotify",
        "Spotify",
        "spot",
        "install spotify",
        "Install Spotify",
        "install sp",
        "spotfiy",
    ] {
        let rows = search(&mut win, typed);
        assert_eq!(rows.last().unwrap(), "Install Spotify", "{typed}");
        assert_eq!(asks(&rows), typed == "spotfiy", "{typed}: {rows:?}");
    }
    assert_eq!(search(&mut win, "chrom"), ["Chromium", "Install Google Chrome"]);
    assert_eq!(search(&mut win, "chrome"), ["Install Google Chrome"]);
    let rows = search(&mut win, "programming");
    assert!(asks(&rows));
    assert_eq!(
        rows[rows.len() - 3..],
        ["Install Cursor", "Install Visual Studio Code", "Install Zed"]
    );
    for typed in [
        "s",
        "install",
        "install s",
        "podcasts",
        "not installed",
        "@spotify",
        "#spotify",
        ">spotify",
        ":spotify",
    ] {
        let rows = search(&mut win, typed);
        assert!(!rows.iter().any(|row| row.starts_with("Install")), "{typed}: {rows:?}");
    }
}

#[gpui::test]
fn an_offer_by_name_comes_before_matches_too_weak_to_answer_and_after_any_other(cx: &mut TestAppContext) {
    let mut settings = app_entry("com.example.Settings.desktop", "Agents");
    settings.keywords = "claude;gantry".into();
    let long = app_entry("long.desktop", "Fix the settings page so a long label can break");
    let (model, _, mut win) = opened(cx);
    let mut known = catalog(vec![settings, long]);
    known.software.offers.extend([
        offer("Slack", "Team chat", "messages"),
        offer("Claude Desktop", "Chat with Claude", "ai"),
    ]);
    learn(&model, known.clone(), &mut win);
    let (settings, long) = ("Agents", "Fix the settings page so a long label can break");
    assert_eq!(search(&mut win, "slack"), ["Install Slack", long]);
    assert_eq!(search(&mut win, "claude desktop"), ["Install Claude Desktop", settings]);
    let rows = search(&mut win, "gantry");
    assert!(asks(&rows) && rows[1] == settings, "{rows:?}");

    known.apps.push(app_entry("slackware.desktop", "Slackware News"));
    learn(&model, known, &mut win);
    assert_eq!(search(&mut win, "slack"), ["Slackware News", long, "Install Slack"]);
}

#[gpui::test]
fn an_offer_says_the_app_is_not_installed_and_marks_the_letters_that_match(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    learn(&model, catalog(apps()), &mut win);
    for (typed, title, marked) in [
        ("spot", "Install Spotify", "Spot"),
        ("install édit", "Install Éditeur", "Édit"),
    ] {
        search(&mut win, typed);
        let tree = crowbar_ui::capture_window_tree(&mut win).unwrap();
        let (_, row) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::ListBoxOption && node.label() == Some(title))
            .unwrap();
        assert!(row.description().unwrap().starts_with("Not installed · "));
        handle
            .read_with(&win, |view, _| {
                let hit = view.matches.last().unwrap();
                let item = &view.items[hit.index];
                let spans: String = hit.spans.iter().map(|span| &item.title[span.clone()]).collect();
                assert_eq!((item.title.as_str(), spans.as_str()), (title, marked));
            })
            .unwrap();
    }
}

#[gpui::test]
fn an_app_that_is_installed_meanwhile_shows_only_its_own_result(cx: &mut TestAppContext) {
    for navigated in [false, true] {
        let (model, handle, mut win) = opened(cx);
        learn(&model, catalog(apps()), &mut win);
        search(&mut win, "spotify");
        if navigated {
            win.simulate_keystrokes("down");
        }
        let mut now = catalog(vec![app_entry("spotify.desktop", "Spotify")]);
        now.software.offers.remove(0);
        learn(&model, now, &mut win);
        assert_eq!(rows(&mut win), ["Spotify"]);
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert_eq!(tree.find(Role::Status, "App installed").is_some(), navigated);
        let selected = handle.read_with(&win, |view, _| view.selected_item().map(|item| item.title.clone()));
        assert_eq!(selected.unwrap(), (!navigated).then(|| "Spotify".to_owned()));
    }
}

fn opens_software(cx: &mut TestAppContext, link: &str, run: impl FnOnce(&mut VisualTestContext)) {
    use crowbar_ipc::line::{read_request_line, write_json_line};

    let (model, handle, mut win) = opened(cx);
    learn(&model, catalog(apps()), &mut win);
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("launcher");
    let server = UnixListener::bind(&socket).unwrap();
    model.update(&mut win, |m, _| m.launcher_client = LauncherClient::with_socket(socket));
    run(&mut win);
    assert!(handle.read_with(&win, |view, _| view.busy).unwrap());
    let launch = loop {
        let (mut stream, _) = server.accept().unwrap();
        let line = read_request_line(&mut stream, MAX_SHELL_REQUEST_BYTES).unwrap();
        let mut request: Value = serde_json::from_slice(&line).unwrap();
        write_json_line(&mut stream, &json!({"ok": true})).unwrap();
        if request["op"] == "launch" {
            request.as_object_mut().unwrap().remove("activation_token");
            break request;
        }
    };
    assert_eq!(
        launch,
        json!({"op": "launch", "desktop": SOFTWARE_DESKTOP, "args": [link]})
    );
}

#[gpui::test]
fn choosing_an_offer_opens_its_page_in_software(cx: &mut TestAppContext) {
    for keys in ["enter", "tab enter"] {
        opens_software(cx, "crowbar-packages://app/google-chrome", |win| {
            search(win, "google chrome");
            win.simulate_keystrokes("tab");
            let tree = crowbar_ui::assert_window_tree(win);
            let actions = tree.controls.iter().filter(|control| control.role == Role::MenuItem);
            assert_eq!(
                actions.map(|action| action.name.as_str()).collect::<Vec<_>>(),
                ["Open in Software"]
            );
            win.simulate_keystrokes("escape shift-enter");
            let is_idle = |w: &mut Window, cx: &mut App| !w.root::<Launcher>().unwrap().unwrap().read(cx).busy;
            assert!(win.update(is_idle));
            win.simulate_keystrokes(keys);
        });
    }
}

#[gpui::test]
fn remove_asks_software_and_is_offered_for_the_apps_it_can_remove_alone(cx: &mut TestAppContext) {
    opens_software(cx, "crowbar-packages://entry/org.gnome.baobab.desktop/remove", |win| {
        for (name, has_it) in [("chromium", false), ("disk usage", true)] {
            search(win, name);
            win.simulate_keystrokes("tab");
            let tree = crowbar_ui::assert_window_tree(win);
            assert_eq!(tree.find(Role::MenuItem, "Remove…").is_some(), has_it, "{name}");
            if !has_it {
                win.simulate_keystrokes("escape");
            }
        }
        win.simulate_input("remove…");
        win.simulate_keystrokes("enter");
    });
}

fn show_grid(win: &mut VisualTestContext) {
    let model = model_of(win);
    win.cx.update(|cx| toggle_applications(model, cx));
    win.run_until_parked();
}

#[gpui::test]
fn the_grid_ends_with_get_more_apps_which_opens_software(cx: &mut TestAppContext) {
    for keys in ["enter", "tab enter"] {
        opens_software(cx, "crowbar-packages://discover", |win| {
            show_grid(win);
            assert_eq!(rows(win), ["Chromium", "Disk Usage", "Get more apps"]);
            let tree = crowbar_ui::assert_window_tree(win);
            assert!(tree.find(Role::Status, "2 apps").is_some());
            win.simulate_input("disk");
            assert_eq!(rows(win), ["Disk Usage"]);
            win.simulate_input("x");
            assert_eq!(rows(win), [""; 0]);
            win.simulate_keystrokes("escape left");
            win.simulate_keystrokes(keys);
        });
    }
}

#[gpui::test]
fn the_grids_last_tile_says_what_it_is_where_there_is_no_room_for_the_count(cx: &mut TestAppContext) {
    let (model, _, mut win) = opened(cx);
    learn(&model, catalog(apps()), &mut win);
    show_grid(&mut win);
    win.simulate_resize(size(px(213.), px(240.)));
    for (key, place) in [("right", "2 of 2"), ("right", "Get more apps"), ("right", "1 of 2")] {
        win.simulate_keystrokes(key);
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert!(tree.find(Role::Status, place).is_some(), "{place}");
    }
}

#[gpui::test]
fn get_more_apps_stays_out_of_the_launcher_and_offers_stay_out_of_the_grid(cx: &mut TestAppContext) {
    let model = test_model(Vec::new(), cx);
    cx.update(|cx| {
        crowbar_ui::bind_text_input_keys(cx);
        crate::ui::bind_keys(cx);
        toggle(model.clone(), cx);
    });
    let handle = super::kept_handle(&model, cx);
    let mut win = VisualTestContext::from_window(*handle, cx);
    learn(&model, catalog(apps()), &mut win);
    assert!(!search(&mut win, "get more apps").contains(&"Get more apps".to_owned()));
    show_grid(&mut win);
    assert_eq!(search(&mut win, "spotify"), [""; 0]);
}

#[gpui::test]
fn an_offers_icon_is_its_own_and_a_symbol_until_it_is_drawn(cx: &mut TestAppContext) {
    let (model, _, mut win) = opened(cx);
    for drawn in [false, true] {
        let mut now = catalog(apps());
        now.software.offers[0].plate = true;
        if drawn {
            let pixels = Arc::new(vec![9; ICON_EDGE * ICON_EDGE * 4]);
            now.icons.insert("catalog:spotify".into(), pixels);
        }
        learn(&model, now, &mut win);
        search(&mut win, "spotify");
        assert_eq!(win.debug_bounds("Picture of Spotify").is_some(), drawn);
        let has = |icons: &Icons| icons.contains_key("catalog:spotify");
        assert_eq!(model.read_with(&win, |m, _| has(&m.icons)), drawn);
    }
}
