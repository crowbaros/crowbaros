// SPDX-License-Identifier: MIT

use super::{app_entry, control_center, kept_handle, opened, test_model};
use crate::{
    catalog::{AppEntry, Catalog},
    events::Event,
    handle_events,
    launcher::{Launcher, toggle, toggle_applications},
    model::Model,
    ui::text_sizes,
};
use crowbar_theme::style::Size;
use gpui::{
    Entity, Modifiers, MouseButton, Role, ScrollDelta, ScrollEvent, TestAppContext, TestDispatcher, VisualTestContext,
    WindowHandle, point, px, size,
};
use std::sync::Arc;

fn numbered(count: usize) -> Vec<AppEntry> {
    (0..count)
        .map(|i| app_entry(&format!("{i:02}.desktop"), &format!("App {i:02}")))
        .collect()
}

const MORE: &str = "Get more apps";

fn grid(apps: Vec<AppEntry>, cx: &mut TestAppContext) -> (Entity<Model>, WindowHandle<Launcher>, VisualTestContext) {
    cx.update(|cx| {
        crowbar_ui::bind_text_input_keys(cx);
        crate::ui::bind_keys(cx);
    });
    let model = test_model(apps, cx);
    cx.update(|cx| toggle_applications(model.clone(), cx));
    let handle = kept_handle(&model, cx);
    let mut win = VisualTestContext::from_window(*handle, cx);
    resize(&mut win, 800., 600.);
    (model, handle, win)
}

fn resize(win: &mut VisualTestContext, width: f32, height: f32) {
    win.simulate_resize(size(px(width), px(height)));
    win.run_until_parked();
}

fn shown(win: &mut VisualTestContext) -> Vec<String> {
    crowbar_ui::assert_window_tree(win)
        .controls
        .into_iter()
        .filter(|control| control.role == Role::ListBoxOption)
        .map(|control| control.name)
        .filter(|name| name != MORE)
        .collect()
}

fn selected(win: &mut VisualTestContext) -> String {
    crowbar_ui::assert_window_tree(win)
        .controls
        .into_iter()
        .find(|control| control.role == Role::ListBoxOption && control.selected == Some(true))
        .expect("a selected app")
        .name
}

fn is_open(model: &Entity<Model>, cx: &TestAppContext) -> bool {
    model.read_with(cx, |m, _| m.popover::<Launcher>().is_some())
}

#[gpui::test]
fn every_app_is_there_once_from_a_to_z_and_nothing_else_is(cx: &mut TestAppContext) {
    let mut apps: Vec<_> = [
        "files",
        "Zed",
        "Éditeur",
        "calculator",
        "Files",
        "Edge",
        "Emacs",
        "Ångström",
    ]
    .into_iter()
    .enumerate()
    .map(|(i, name)| app_entry(&format!("{i}.desktop"), name))
    .collect();
    apps[1].actions.push(crowbar_actions::apps::DesktopAction {
        id: "new-window".into(),
        name: "New Window".into(),
        icon_name: String::new(),
        exec: "zed --new".into(),
    });
    let (_, _, mut win) = grid(apps, cx);
    assert_eq!(
        shown(&mut win),
        [
            "Ångström",
            "calculator",
            "Edge",
            "Éditeur",
            "Emacs",
            "files",
            "Files",
            "Zed"
        ]
    );
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::ListBox, "Applications").is_some());
    assert!(tree.find(Role::Status, "8 apps").is_some());
    assert!(tree.find(Role::TextInput, "Search applications").is_some());
}

#[gpui::test]
fn typing_narrows_the_apps_and_escape_clears_the_text_before_it_closes(cx: &mut TestAppContext) {
    let apps = ["Calculator", "Files", "Monitor", "Signal"]
        .map(|name| app_entry(&format!("{name}.desktop"), name))
        .into();
    let (model, handle, mut win) = grid(apps, cx);
    win.simulate_input("signal");
    assert_eq!(shown(&mut win), ["Signal"]);
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Status, "1 app").is_some());
    win.simulate_keystrokes("ctrl-a backspace");
    for text in ["apps", "themes", "2+2", ">lock", "nowhere"] {
        win.simulate_input(text);
        assert!(shown(&mut win).is_empty(), "{text}");
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert!(tree.find(Role::Status, "No apps found").is_some(), "{text}");
        win.simulate_keystrokes("enter tab ctrl-enter");
        assert!(is_open(&model, cx), "{text}");
        assert!(handle.read_with(cx, |v, _| v.menu.is_none() && !v.busy).unwrap());
        win.simulate_keystrokes("escape");
        assert_eq!(shown(&mut win).len(), 4, "{text}");
    }
    win.simulate_keystrokes("escape");
    assert!(!is_open(&model, cx));
}

#[gpui::test]
fn the_arrows_reach_every_app_in_both_directions(cx: &mut TestAppContext) {
    for count in [1, 5, 6, 7, 13, 47] {
        let (_, handle, mut win) = grid(numbered(count), cx);
        for width in [400., 800.] {
            resize(&mut win, width, 600.);
            let (columns, rows) = handle.read_with(cx, |v, _| v.layout.shape()).unwrap();
            let at = |i: usize| {
                if i == count {
                    MORE.to_owned()
                } else {
                    format!("App {i:02}")
                }
            };
            let lines = (count + 1).div_ceil(columns);
            for i in 0..=count {
                assert_eq!(selected(&mut win), at(i), "{count} apps, {columns} columns");
                assert!(shown(&mut win).len() <= rows * columns);
                win.simulate_keystrokes("right");
            }
            assert_eq!(selected(&mut win), at(0));
            win.simulate_keystrokes("left");
            assert_eq!(selected(&mut win), MORE);
            win.simulate_keystrokes("right");
            for line in 1..lines {
                win.simulate_keystrokes("down");
                assert_eq!(selected(&mut win), at(line * columns));
            }
            win.simulate_keystrokes("down");
            assert_eq!(selected(&mut win), at(0));
            win.simulate_keystrokes("up");
            assert_eq!(selected(&mut win), at((lines - 1) * columns));
            win.simulate_keystrokes("down");
        }
    }
}

#[gpui::test]
fn the_arrows_move_between_tiles_while_the_search_has_text(cx: &mut TestAppContext) {
    let (_, handle, mut win) = grid(numbered(12), cx);
    win.simulate_input("App");
    win.simulate_keystrokes("right right down left");
    let (columns, _) = handle.read_with(cx, |v, _| v.layout.shape()).unwrap();
    assert_eq!(selected(&mut win), format!("App {:02}", columns + 1));
    win.simulate_input(" 0");
    assert_eq!(handle.read_with(cx, |v, _| v.query.clone()).unwrap(), "App 0");
    win.simulate_keystrokes("ctrl-a backspace");
    win.simulate_input("Ap 03");
    assert_eq!(shown(&mut win), ["App 03"]);
    win.simulate_input("x");
    assert!(shown(&mut win).is_empty());
    win.simulate_keystrokes("left left left left");
    win.simulate_input("p");
    assert_eq!(handle.read_with(cx, |v, _| v.query.clone()).unwrap(), "App 03x");
}

#[gpui::test]
fn the_page_keys_and_the_wheel_scroll_by_whole_rows_and_keep_the_choice_in_view(cx: &mut TestAppContext) {
    let (_, handle, mut win) = grid(numbered(60), cx);
    let (columns, rows) = handle.read_with(cx, |v, _| v.layout.shape()).unwrap();
    assert!(win.debug_bounds("Applications scroll position").is_some());
    win.simulate_keystrokes("right pagedown");
    assert_eq!(selected(&mut win), format!("App {:02}", rows * columns + 1));
    win.simulate_keystrokes("pageup");
    assert_eq!(selected(&mut win), "App 01");
    let position = point(px(400.), px(200.));
    let mut wheel = |lines| {
        win.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Lines(point(0., lines)),
            ..Default::default()
        });
        (shown(&mut win), selected(&mut win))
    };
    let (apps, chosen) = wheel(-1.);
    assert_eq!(apps[0], format!("App {columns:02}"));
    assert_eq!(chosen, format!("App {:02}", columns + 1));
    let (apps, _) = wheel(-100.);
    assert_eq!(apps.last().unwrap(), "App 59");
    let (apps, _) = wheel(100.);
    assert_eq!(apps[0], "App 00");
}

#[gpui::test]
fn the_applications_row_ends_recent_and_opens_the_grid(cx: &mut TestAppContext) {
    for keys in ["enter", "tab"] {
        for typed in ["", "apps", "applications", ">apps"] {
            let (model, handle, mut win) = opened(cx);
            if typed.is_empty() {
                win.simulate_keystrokes("up");
            } else {
                win.simulate_input(typed);
            }
            assert_eq!(selected(&mut win), "Applications →", "{keys} after {typed:?}");
            if typed.is_empty() {
                assert_eq!(shown(&mut win).last().unwrap(), "Applications →");
            }
            win.simulate_keystrokes(keys);
            assert_eq!(
                shown(&mut win),
                numbered(12).into_iter().map(|app| app.name).collect::<Vec<_>>()
            );
            assert_eq!(handle.read_with(cx, |v, _| v.query.clone()).unwrap(), "");
            model.read_with(cx, |m, _| assert!(m.launcher_history.usage.entries().is_empty()));
            win.simulate_keystrokes("escape");
            assert!(!is_open(&model, cx));
        }
    }
}

#[gpui::test]
fn super_opens_the_launcher_from_the_grid_and_starts_on_recent(cx: &mut TestAppContext) {
    let (model, _, mut win) = grid(numbered(12), cx);
    win.simulate_input("App 1");
    cx.update(|cx| toggle(model.clone(), cx));
    win.run_until_parked();
    assert!(is_open(&model, cx));
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Group, "Recent").is_some());
    assert!(
        tree.find(Role::TextInput, "Search apps, commands and projects")
            .is_some()
    );
    cx.update(|cx| toggle_applications(model.clone(), cx));
    assert_eq!(shown(&mut win).len(), 12);
    cx.update(|cx| toggle_applications(model.clone(), cx));
    assert!(!is_open(&model, cx));
    cx.update(|cx| toggle(model.clone(), cx));
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Group, "Recent").is_some());
    cx.update(|cx| toggle(model.clone(), cx));
    assert!(!is_open(&model, cx));
}

#[gpui::test]
fn an_app_has_the_launchers_actions_and_returns_to_its_place(cx: &mut TestAppContext) {
    let (model, handle, mut win) = grid(numbered(60), cx);
    win.simulate_keystrokes("pagedown right");
    let before = shown(&mut win);
    let name = selected(&mut win);
    for open in ["tab", "shift-f10", "menu"] {
        win.simulate_keystrokes(open);
        let tree = crowbar_ui::assert_window_tree(&mut win);
        for action in ["Open", "Open new window"] {
            assert!(tree.find(Role::MenuItem, action).is_some(), "{open}: {action}");
        }
        assert!(tree.find(Role::MenuItem, &format!("Keep {name} in Dock")).is_some());
        win.simulate_keystrokes("escape");
        assert_eq!((shown(&mut win), selected(&mut win)), (before.clone(), name.clone()));
    }
    let tile = control_center(&mut win, Role::ListBoxOption, &name);
    win.simulate_mouse_down(tile, MouseButton::Right, Modifiers::default());
    win.simulate_mouse_up(tile, MouseButton::Right, Modifiers::default());
    win.run_until_parked();
    win.simulate_keystrokes("k e e p enter");
    let id = handle
        .read_with(cx, |v, _| v.selected_item().unwrap().id.clone())
        .unwrap();
    assert!(model.read_with(cx, |m, _| m.dock.is_pinned(&id)));
    assert_eq!((shown(&mut win), selected(&mut win)), (before, name.clone()));
    let tree = crowbar_ui::capture_window_tree(&mut win).unwrap();
    let pinned = tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::ListBoxOption && node.label() == Some(&name))
        .unwrap();
    assert_eq!(pinned.1.description(), Some("In Dock"));
}

fn entry(name: &str) -> AppEntry {
    app_entry(&format!("{name}.desktop"), name)
}

fn install(model: &Entity<Model>, apps: Vec<AppEntry>, win: &mut VisualTestContext, cx: &mut TestAppContext) {
    cx.update(|cx| {
        let catalog = Catalog {
            apps,
            ..Default::default()
        };
        if handle_events(model, vec![Event::Apps(catalog)], cx) {
            cx.refresh_windows();
        }
    });
    win.run_until_parked();
}

#[gpui::test]
fn an_app_installed_or_removed_while_the_grid_is_open_appears_or_goes(cx: &mut TestAppContext) {
    for moved in [false, true] {
        let (model, _, mut win) = grid(vec![entry("Files"), entry("Signal")], cx);
        if moved {
            win.simulate_keystrokes("right left");
        }
        for names in [&["Calculator", "Files", "Signal"][..], &["Calculator", "Files"]] {
            install(&model, names.iter().map(|name| entry(name)).collect(), &mut win, cx);
            assert_eq!(shown(&mut win), names);
            assert_eq!(selected(&mut win), "Files");
        }
        cx.update(|cx| toggle_applications(model.clone(), cx));
    }
}

#[gpui::test]
fn enter_never_opens_the_app_that_took_the_place_of_a_removed_one(cx: &mut TestAppContext) {
    for (typed, keys) in [("", ""), ("", "right"), ("i", "")] {
        let (model, handle, mut win) = grid(vec![entry("Files"), entry("Signal"), entry("Video")], cx);
        win.simulate_input(typed);
        win.simulate_keystrokes(keys);
        let gone = selected(&mut win);
        let rest: Vec<_> = ["Files", "Signal", "Video"]
            .into_iter()
            .filter(|name| *name != gone)
            .map(entry)
            .collect();
        for _ in 0..2 {
            install(&model, rest.clone(), &mut win, cx);
            let tree = crowbar_ui::assert_window_tree(&mut win);
            assert_eq!(shown(&mut win).len(), 2);
            assert!(tree.controls.iter().all(|control| control.selected != Some(true)));
            assert!(tree.find(Role::Status, "App removed").is_some());
            win.simulate_keystrokes("enter shift-enter tab");
            assert!(handle.read_with(cx, |v, _| !v.busy && v.menu.is_none()).unwrap());
        }
        win.simulate_keystrokes("right");
        assert_ne!(selected(&mut win), gone);
        win.simulate_keystrokes("enter");
        assert!(handle.read_with(cx, |v, _| v.busy).unwrap());
        cx.update(|cx| toggle_applications(model.clone(), cx));
    }
}

#[gpui::test]
fn an_app_that_comes_back_is_chosen_again_unless_another_was(cx: &mut TestAppContext) {
    let all = ["Harbor", "Harbor Log", "Harbor Map"].map(entry);
    let rest = [all[0].clone(), all[2].clone()];
    for launcher in [false, true] {
        let next = if launcher { "down" } else { "right" };
        for then in ["wait", "actions", "choose"] {
            let (model, handle, mut win) = grid(all.to_vec(), cx);
            if launcher {
                cx.update(|cx| toggle(model.clone(), cx));
                win.simulate_input("harbor");
            }
            for _ in 0..all.len() {
                if selected(&mut win) != "Harbor Log" {
                    win.simulate_keystrokes(next);
                }
            }
            assert_eq!(selected(&mut win), "Harbor Log");
            if then == "actions" {
                win.simulate_keystrokes("tab");
            }
            for _ in 0..2 {
                install(&model, rest.to_vec(), &mut win, cx);
            }
            assert!(handle.read_with(cx, |v, _| v.selected_item().is_none()).unwrap());
            if then == "choose" {
                win.simulate_keystrokes(next);
            }
            install(&model, all.to_vec(), &mut win, cx);
            let tree = crowbar_ui::assert_window_tree(&mut win);
            assert!(tree.find(Role::Status, "App removed").is_none());
            if then == "actions" {
                assert!(tree.find(Role::Heading, "Harbor Log").is_some());
                assert!(!tree.find(Role::MenuItem, "Open").unwrap().disabled);
                win.simulate_keystrokes("escape");
            }
            assert_eq!(selected(&mut win) == "Harbor Log", then != "choose");
            win.simulate_keystrokes("enter");
            assert!(handle.read_with(cx, |v, _| v.busy).unwrap());
            cx.update(|cx| crate::model::close_active_popover(&model, cx));
        }
    }
}

#[gpui::test]
fn an_app_that_starts_closes_only_the_view_it_was_started_from(cx: &mut TestAppContext) {
    let (model, handle, mut win) = grid(vec![entry("Files"), entry("Signal")], cx);
    win.simulate_keystrokes("enter");
    cx.update(|cx| toggle(model.clone(), cx));
    win.simulate_input("fil");
    let started = |cx: &mut TestAppContext| {
        cx.update(|cx| handle_events(&model, vec![Event::Launch(Ok(None))], cx));
        cx.run_until_parked();
    };
    started(cx);
    assert!(is_open(&model, cx));
    assert_eq!(handle.read_with(cx, |v, _| v.query.clone()).unwrap(), "fil");
    win.simulate_keystrokes("enter");
    assert!(handle.read_with(cx, |v, _| v.busy).unwrap());
    started(cx);
    assert!(!is_open(&model, cx));
}

#[gpui::test]
fn the_launcher_keeps_its_first_app_when_another_is_installed_and_loses_it_when_it_is_removed(cx: &mut TestAppContext) {
    for typed in ["", "fil"] {
        let (model, handle, mut win) = grid(vec![entry("Files"), entry("Filer")], cx);
        cx.update(|cx| toggle(model.clone(), cx));
        win.simulate_input(typed);
        let first = selected(&mut win);
        let mut apps = vec![entry("Fil"), entry("Filer"), entry("Files")];
        install(&model, apps.clone(), &mut win, cx);
        assert_eq!(selected(&mut win), first);
        apps.retain(|app| app.name != first);
        install(&model, apps, &mut win, cx);
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert!(tree.find(Role::Status, "App removed").is_some());
        win.simulate_keystrokes("enter");
        assert!(handle.read_with(cx, |v, _| !v.busy).unwrap());
        cx.update(|cx| toggle(model.clone(), cx));
    }
}

#[gpui::test]
fn an_open_action_list_follows_its_app_and_says_when_it_is_removed(cx: &mut TestAppContext) {
    let action = |id: &str| crowbar_actions::apps::DesktopAction {
        id: id.into(),
        name: format!("Start {id}"),
        icon_name: String::new(),
        exec: format!("signal --{id}"),
    };
    let mut signal = entry("Signal");
    signal.actions = vec![action("call"), action("note")];
    let (model, handle, mut win) = grid(vec![entry("Files"), signal.clone()], cx);
    win.simulate_keystrokes("right tab");
    signal.description = "Messages and calls".into();
    signal.path = "/usr/share/applications/new/Signal.desktop".into();
    signal.actions.remove(1);
    install(&model, vec![entry("Files"), signal], &mut win, cx);
    let tree = crowbar_ui::assert_window_tree(&mut win);
    let disabled = |name: &str| tree.find(Role::MenuItem, name).unwrap().disabled;
    assert!(tree.find(Role::Heading, "Signal").is_some());
    for name in ["Open", "Open new window", "Start call", "Keep Signal in Dock"] {
        assert!(!disabled(name), "{name}");
    }
    assert!(tree.find(Role::Button, "Back to applications").is_some());
    assert!(disabled("Start note"));
    install(&model, vec![entry("Files")], &mut win, cx);
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Heading, "App removed").is_some());
    assert!(tree.find(Role::MenuItem, "Keep Signal in Dock").is_some());
    assert!(
        tree.controls
            .iter()
            .filter(|control| control.role == Role::MenuItem)
            .all(|control| control.disabled)
    );
    win.simulate_keystrokes("enter");
    assert!(handle.read_with(cx, |v, _| !v.busy && v.menu.is_some()).unwrap());
    win.simulate_keystrokes("escape");
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert_eq!(shown(&mut win), ["Files"]);
    assert!(tree.find(Role::Status, "App removed").is_some());
}

#[gpui::test]
fn an_open_action_of_an_app_follows_the_apps_new_name(cx: &mut TestAppContext) {
    let mut signal = entry("Signal");
    signal.actions.push(crowbar_actions::apps::DesktopAction {
        id: "call".into(),
        name: "Start call".into(),
        icon_name: String::new(),
        exec: "signal --call".into(),
    });
    let (model, handle, mut win) = grid(vec![entry("Files"), signal.clone()], cx);
    cx.update(|cx| toggle(model.clone(), cx));
    win.simulate_input("start call");
    assert_eq!(selected(&mut win), "Signal › Start call");
    win.simulate_keystrokes("tab");
    signal.name = "Signal Desktop".into();
    install(&model, vec![entry("Files"), signal], &mut win, cx);
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Heading, "Signal Desktop › Start call").is_some());
    assert!(!tree.find(Role::MenuItem, "Run action").unwrap().disabled);
    win.simulate_keystrokes("enter");
    assert!(handle.read_with(cx, |v, _| v.busy).unwrap());
}

#[gpui::test]
fn a_pack_chosen_while_the_grid_is_open_draws_each_app_it_has_and_goes_with_the_choice(cx: &mut TestAppContext) {
    use crate::{apply_appearance, launcher_client::ICON_EDGE, theme_catalog};
    use crowbar_theme::icons::{AppIcons, PackName};

    let apps: Vec<_> = [
        ("com.crowbaros.Files.desktop", "Files"),
        ("chromium.desktop", "Chromium"),
        ("signal.desktop", "Signal"),
        ("plain.desktop", "Plain"),
    ]
    .map(|(id, name)| AppEntry {
        icon_name: name.to_lowercase(),
        ..app_entry(id, name)
    })
    .into();
    let (model, _, mut win) = grid(apps.clone(), cx);
    let pack = AppIcons::Pack(PackName::new("harbor").unwrap());
    let mut update = theme_catalog::fallback(false, None);
    for (icons, shade, pictured) in [
        (AppIcons::Own, 1, &["Signal"][..]),
        (pack, 2, &["Chromium", "Signal"]),
        (AppIcons::Own, 1, &["Signal"]),
    ] {
        update.saved.revision += 1;
        update.saved.preferences.icons.apps = icons;
        update.saved.catalog.active.icons.apps = icons;
        cx.update(|cx| {
            if apply_appearance(&model, update.clone(), cx) {
                cx.refresh_windows();
            }
            let catalog = Catalog {
                apps: apps.clone(),
                icons: ["files", "chromium", "signal"]
                    .map(|name| (name.into(), Arc::new(vec![shade; ICON_EDGE * ICON_EDGE * 4])))
                    .into(),
                ..Default::default()
            };
            if handle_events(&model, vec![Event::Apps(catalog)], cx) {
                cx.refresh_windows();
            }
        });
        win.run_until_parked();
        let drawn: Vec<_> = shown(&mut win)
            .into_iter()
            .filter(|name| win.debug_bounds(format!("Picture of {name}").leak()).is_some())
            .collect();
        assert_eq!(drawn, pictured, "{icons:?}");
        model.read_with(cx, |m, _| assert_eq!(m.icons["signal"].0[0], shade));
    }
}

#[gpui::test]
fn the_grid_keeps_clear_of_a_bar_and_dock_of_every_size(cx: &mut TestAppContext) {
    let (model, _, mut win) = grid(numbered(40), cx);
    for bar_and_dock in [Size::Small, Size::Medium, Size::Large] {
        for pixels in text_sizes::WALK {
            text_sizes::set(&model, pixels, &mut win);
            model.update(cx, |m, _| {
                m.themes.as_mut().unwrap().active.visuals.bar_and_dock = bar_and_dock;
            });
            for (width, height) in super::compact::DISPLAYS
                .into_iter()
                .chain([(1280., 720.), (1920., 1080.)])
            {
                super::compact::fits(&mut win, width, height);
            }
        }
    }
}

#[test]
fn the_tiles_fit_between_the_bar_and_dock_at_every_size_and_text_size() {
    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    let mut apps = numbered(40);
    apps[1].name = "A very long name that no tile has the room to show whole".into();
    let (model, handle, mut win) = grid(apps, &mut cx);
    let mut columns = Vec::new();
    for (width, height) in super::compact::DISPLAYS
        .into_iter()
        .chain([(1280., 720.), (1920., 1080.)])
    {
        for pixels in text_sizes::WALK {
            text_sizes::set(&model, pixels, &mut win);
            win.simulate_keystrokes("ctrl-a backspace");
            super::compact::fits(&mut win, width, height);
            for (typed, keys) in [
                ("", ""),
                ("", "pagedown"),
                ("", "right down"),
                ("", "tab"),
                ("", "escape"),
                ("App", ""),
                ("", "right"),
                ("", "tab"),
                ("", "escape"),
                (" nowhere", ""),
            ] {
                win.simulate_input(typed);
                win.simulate_keystrokes(keys);
                super::compact::fits(&mut win, width, height);
                let report = crowbar_ui::assert_window_tree(&mut win);
                let roles = [
                    Role::Button,
                    Role::Heading,
                    Role::ListBoxOption,
                    Role::MenuItem,
                    Role::Status,
                    Role::TextInput,
                ];
                text_sizes::assert_apart(&mut win, &report, &roles);
                assert_eq!(
                    report.controls.iter().filter(|c| c.selected == Some(true)).count(),
                    usize::from(keys != "tab" && typed != " nowhere"),
                    "{pixels} px at {width}×{height} after {typed}{keys}"
                );
            }
            columns.push((
                (width, pixels),
                handle.read_with(&cx, |v, _| v.layout.shape().0).unwrap(),
            ));
        }
    }
    let count = |key| columns.iter().find(|(at, _)| *at == key).unwrap().1;
    assert_eq!(count((213., 13)), 1);
    assert_eq!(count((320., 13)), 2);
    assert_eq!(count((1280., 13)), 6);
    assert!(count((640., 20)) < count((640., 13)));
}
