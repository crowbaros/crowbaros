// SPDX-License-Identifier: MIT
use super::Bar;
use crate::{
    agent::{AgentEvent, AgentIntent},
    compositor::{Client, Workspace},
    launcher_client::LauncherClient,
    model::Model,
    tests::test_model,
    ui::ClockDisplay,
};
use crowbar_actions::time_format::TimeFormat;
use crowbar_ui::{TreeReport, assert_window_tree};
use gpui::{Entity, MouseDownEvent, MouseUpEvent, Role, TestAppContext, VisualTestContext, px, size};

const CLOCK: &str = "Calendar, Wed, Sep 30 · 11:59 PM";

fn show_clock(m: &mut Model, format: TimeFormat) {
    let late = chrono::NaiveDate::from_ymd_opt(2026, 9, 30).unwrap();
    let now = ClockDisplay::at(format, late.and_hms_opt(23, 59, 0).unwrap());
    m.time_format = format;
    (m.clock, m.lock_time) = (now.bar, now.lock_time);
}

fn bar(cx: &mut TestAppContext) -> (Entity<Model>, VisualTestContext) {
    cx.update(crowbar_ui::load_fonts);
    cx.update(crate::ui::bind_keys);
    let model = test_model(LauncherClient::default(), cx);
    model.update(cx, |m, _| {
        show_clock(m, TimeFormat::TwelveHour);
        m.snapshot.connected = true;
        m.snapshot.workspace = 9;
        m.snapshot.active.title = "Long document name ".repeat(60);
        m.snapshot.clients = vec![
            Client {
                workspace: Workspace { id: 1 },
                ..Default::default()
            },
            Client {
                workspace: Workspace { id: 4 },
                minimized: true,
                attention: true,
                ..Default::default()
            },
            Client {
                workspace: Workspace { id: 9 },
                minimized: true,
                ..Default::default()
            },
        ];
    });
    let handle = cx.add_window(|_, _| Bar { model: model.clone() });
    (model, VisualTestContext::from_window(*handle, cx))
}

fn resized(win: &mut VisualTestContext, width: f32) -> TreeReport {
    win.simulate_resize(size(px(width), px(24.)));
    win.run_until_parked();
    let asked = win.update(|w, _| w.bounds().size);
    win.simulate_resize(asked);
    win.run_until_parked();
    assert_window_tree(win)
}

fn strip(win: &mut VisualTestContext) -> f32 {
    win.update(|w, _| w.viewport_size().height).into()
}

fn no_overlaps(win: &mut VisualTestContext, report: &TreeReport, width: f32) {
    let scale = f64::from(win.update(|w, _| w.scale_factor()));
    let strip = f64::from(strip(win));
    let items: Vec<_> = report
        .controls
        .iter()
        .filter(|item| matches!(item.role, Role::Button | Role::Status | Role::Tab))
        .collect();
    for (index, item) in items.iter().enumerate() {
        let rect = item.bounds.unwrap();
        assert!(!item.hidden && rect.width() / scale >= 16., "{width}: {item:?}");
        assert!(
            rect.x0 >= 0. && rect.x1 / scale <= f64::from(width) + 0.5,
            "{width}: {item:?}"
        );
        assert!(rect.y0 >= 0. && rect.y1 / scale <= strip, "{item:?}");
        for other in &items[..index] {
            let bounds = other.bounds.unwrap();
            assert!(
                rect.x0 >= bounds.x1 - 0.5
                    || rect.x1 <= bounds.x0 + 0.5
                    || rect.y0 >= bounds.y1 - 0.5
                    || rect.y1 <= bounds.y0 + 0.5,
                "{width}: {item:?} overlaps {other:?}"
            );
        }
    }
}

#[gpui::test]
fn a_scaled_bar_keeps_the_shield_to_the_left_of_the_clock(cx: &mut TestAppContext) {
    let (_, mut win) = bar(cx);
    for width in [320., 213., 480., 640., 1280.] {
        let report = resized(&mut win, width);
        let shield = report.find(Role::Button, "YOLO mode").unwrap().bounds.unwrap();
        let clock = report.find(Role::Button, CLOCK).unwrap().bounds.unwrap();
        assert!(shield.x1 <= clock.x0, "{width}: {shield:?} {clock:?}");
        no_overlaps(&mut win, &report, width);
    }
}

#[gpui::test]
fn the_bar_names_each_action_and_the_state_of_numbered_workspaces(cx: &mut TestAppContext) {
    let (_, mut win) = bar(cx);
    let report = resized(&mut win, 1280.);
    for name in [
        "Applications",
        "Agent",
        "Quick Themes",
        "Lock",
        "Quick Settings",
        "YOLO mode",
        CLOCK,
    ] {
        let button = report
            .find(Role::Button, name)
            .unwrap_or_else(|| panic!("Missing {name}"));
        if name != "Lock" {
            assert_eq!(button.expanded, Some(false), "{name}");
        }
    }
    for (name, selected) in [
        ("Workspace 1, occupied", false),
        ("Workspace 2", false),
        ("Workspace 4, all minimized, needs attention", false),
        ("Workspace 9, all minimized", true),
    ] {
        let w = report.find(Role::Tab, name).unwrap_or_else(|| panic!("Missing {name}"));
        assert_eq!(w.selected, Some(selected));
    }
    no_overlaps(&mut win, &report, 1280.);
}

#[gpui::test]
fn crowded_bars_keep_stop_access_the_active_workspace_and_timer(cx: &mut TestAppContext) {
    let (model, mut win) = bar(cx);
    model.update(cx, |m, cx| {
        m.timer.toggle(cx.background_executor().now());
        let _ = m.agent.handle_event(AgentEvent::Activity {
            working: vec!["notes".into()],
            waiting: Vec::new(),
        });
        let _ = m.agent.handle_intent(AgentIntent::RootState {
            yolo: false,
            until: None,
            allowances: vec!["notes".into()],
        });
        m.snapshot.clients.extend((5..9).map(|id| Client {
            workspace: Workspace { id },
            ..Default::default()
        }));
        cx.refresh_windows();
    });
    for (pixels, width) in crate::ui::text_sizes::WALK.into_iter().flat_map(|pixels| {
        [
            213., 240., 280., 320., 360., 400., 480., 520., 560., 600., 640., 720., 800., 940., 1280., 320.,
        ]
        .map(|width| (pixels, width))
    }) {
        crate::ui::text_sizes::set(&model, pixels, cx);
        let report = resized(&mut win, width);
        let scale = win.update(|w, _| w.scale_factor());
        let stop = model
            .read_with(cx, |m, _| m.agent_view.lock().unwrap().mark_stop.clone())
            .unwrap();
        assert!(
            stop.x >= 0. && stop.w >= 35. && stop.x + stop.w <= width,
            "{pixels} px at {width} {stop:?}"
        );
        let timer = report.find(Role::Button, "Timer running, 05:00").unwrap();
        assert!(
            timer.bounds.unwrap().width() / f64::from(scale) >= 34.,
            "{pixels} px at {width} {timer:?}"
        );
        for (role, name) in [
            (Role::Button, CLOCK),
            (Role::Button, "YOLO mode"),
            (Role::Status, "Root allowance"),
            (Role::Status, "Agent working"),
            (Role::Button, "Stop"),
        ] {
            assert!(
                report.find(role, name).is_some(),
                "{pixels} px at {width} missing {name}"
            );
        }
        assert!(
            report.controls.iter().any(|c| c.name.contains("Workspace 9")),
            "{width}"
        );
        no_overlaps(&mut win, &report, width);
    }
}

fn open_menu(
    model: &Entity<Model>,
    bar: &mut VisualTestContext,
    cx: &mut TestAppContext,
    width: f32,
) -> VisualTestContext {
    let scale = bar.update(|w, _| w.scale_factor());
    let report = resized(bar, width);
    let menu = report
        .controls
        .iter()
        .find(|c| c.name.starts_with("Workspaces, "))
        .unwrap();
    let point = menu.center_logical(scale).unwrap();
    bar.simulate_mouse_move(point, None, Default::default());
    bar.simulate_click(point, Default::default());
    let handle = model.read_with(cx, |m, _| m.popover::<super::menu::Menu>().unwrap());
    let win = VisualTestContext::from_window(*handle, cx);
    win.simulate_resize(size(px(width), px(196.)));
    win.run_until_parked();
    win
}

fn focused(win: &mut VisualTestContext, expected: &str) {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    let item = report
        .find(Role::MenuItemRadio, expected)
        .or_else(|| report.find(Role::MenuItem, expected))
        .unwrap_or_else(|| panic!("{expected} {report:?}"));
    assert_eq!(tree.focus, item.id, "{expected}");
    assert!(!item.hidden, "{item:?}");
    let scale = win.update(|w, _| w.scale_factor());
    let height = if expected.starts_with("Workspace ") { 28. } else { 26. };
    assert!(item.bounds.unwrap().height() / f64::from(scale) >= height, "{item:?}");
}

#[gpui::test]
fn the_workspace_menu_keeps_the_selected_number_and_names_hidden_tools(cx: &mut TestAppContext) {
    let (model, mut bar) = bar(cx);
    model.update(cx, |m, cx| m.timer.toggle(cx.background_executor().now()));
    let mut menu = open_menu(&model, &mut bar, cx, 213.);
    let report = assert_window_tree(&mut menu);
    assert_eq!(
        report
            .find(Role::MenuItemRadio, "Workspace 9, all minimized")
            .unwrap()
            .toggled,
        Some(gpui::Toggled::True)
    );
    for (key, label) in [
        ("tab", "Workspace 1, occupied"),
        ("right", "Workspace 2"),
        ("down", "Quick Themes"),
        ("end", "Lock"),
        ("up", "Workspace 9, all minimized"),
        ("end", "Lock"),
        ("shift-tab", "Quick Themes"),
        ("home", "Workspace 1, occupied"),
    ] {
        menu.simulate_keystrokes(key);
        focused(&mut menu, label);
    }
    menu.simulate_keystrokes("ctrl-enter shift-space");
    assert!(model.read_with(cx, |m, _| m.popover::<super::menu::Menu>().is_some()));
    menu.simulate_keystrokes("escape");
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
}

#[gpui::test]
fn a_disappearing_workspace_cannot_hand_its_input_to_a_different_row(cx: &mut TestAppContext) {
    let (model, mut bar) = bar(cx);
    model.update(cx, |m, _| {
        m.snapshot.clients.push(Client {
            workspace: Workspace { id: 6 },
            ..Default::default()
        });
    });
    let mut menu = open_menu(&model, &mut bar, cx, 213.);
    menu.simulate_keystrokes("home right right right right");
    focused(&mut menu, "Workspace 6, occupied");
    let scale = menu.update(|w, _| w.scale_factor());
    let point = assert_window_tree(&mut menu)
        .find(Role::MenuItemRadio, "Workspace 6, occupied")
        .unwrap()
        .center_logical(scale)
        .unwrap();
    menu.simulate_mouse_move(point, None, Default::default());
    menu.simulate_mouse_down(point, gpui::MouseButton::Left, Default::default());
    model.update(cx, |m, cx| {
        m.snapshot.clients.retain(|c| c.workspace.id != 6);
        cx.refresh_windows();
    });
    menu.run_until_parked();
    menu.simulate_mouse_up(point, gpui::MouseButton::Left, Default::default());
    menu.simulate_keystrokes("enter");
    assert!(model.read_with(cx, |m, _| m.popover::<super::menu::Menu>().is_some()));
    menu.simulate_keystrokes("tab");
    focused(&mut menu, "Workspace 1, occupied");
    menu.simulate_keystrokes("escape");
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
}

#[gpui::test]
fn the_duration_menu_tracks_the_shield_when_the_date_collapses(cx: &mut TestAppContext) {
    let (model, mut bar) = bar(cx);
    let center = |win: &mut VisualTestContext, width: f32| {
        let scale = win.update(|w, _| w.scale_factor());
        resized(win, width)
            .find(Role::Button, "YOLO mode")
            .unwrap()
            .center_logical(scale)
            .unwrap()
    };
    let at = center(&mut bar, 1280.);
    bar.simulate_mouse_move(at, None, Default::default());
    bar.simulate_click(at, Default::default());
    let handle = model.read_with(cx, |m, _| m.popover::<crate::yolo::YoloPopover>().unwrap());
    let mut menu = VisualTestContext::from_window(*handle, cx);
    let scale = menu.update(|w, _| w.scale_factor());
    for width in [1280., 480., 320., 640., 1280.] {
        let at = center(&mut bar, width);
        menu.simulate_resize(size(px(width), px(400.)));
        menu.run_until_parked();
        let menu_at = assert_window_tree(&mut menu)
            .find(Role::Menu, "YOLO mode duration")
            .unwrap()
            .center_logical(scale)
            .unwrap();
        assert!(
            (at.x - menu_at.x).abs() <= px(1.),
            "{width}: shield {at:?} vs {menu_at:?}"
        );
    }
}

#[gpui::test]
fn a_small_menu_shows_all_nine_workspaces_and_their_state_together(cx: &mut TestAppContext) {
    let (model, mut bar) = bar(cx);
    model.update(cx, |m, _| {
        m.snapshot.clients.extend((5..9).map(|id| Client {
            workspace: Workspace { id },
            ..Default::default()
        }));
    });
    let mut menu = open_menu(&model, &mut bar, cx, 213.);
    menu.simulate_resize(size(px(213.), px(133.)));
    menu.run_until_parked();
    let scale = menu.update(|w, _| w.scale_factor());
    let report = assert_window_tree(&mut menu);
    let items: Vec<_> = report
        .controls
        .iter()
        .filter(|c| c.role == Role::MenuItemRadio && c.name.starts_with("Workspace "))
        .collect();
    assert_eq!(items.len(), 9);
    for item in items {
        assert!(
            !item.hidden && item.bounds.unwrap().height() / f64::from(scale) >= 28.,
            "{item:?}"
        );
    }
    menu.simulate_keystrokes("end");
    focused(&mut menu, "Workspace 9, all minimized");
    menu.simulate_keystrokes("left");
    focused(&mut menu, "Workspace 8, occupied");
    menu.simulate_keystrokes("right");
    focused(&mut menu, "Workspace 9, all minimized");
    menu.simulate_keystrokes("enter");
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
}

#[gpui::test]
fn a_timer_leaves_both_folded_shortcuts_in_reach_on_the_shortest_menu(cx: &mut TestAppContext) {
    let (model, mut bar) = bar(cx);
    model.update(cx, |m, cx| {
        m.timer.toggle(cx.background_executor().now());
        m.snapshot.clients.extend((5..9).map(|id| Client {
            workspace: Workspace { id },
            ..Default::default()
        }));
    });
    let mut menu = open_menu(&model, &mut bar, cx, 213.);
    menu.simulate_resize(size(px(213.), px(133.)));
    menu.run_until_parked();
    let report = assert_window_tree(&mut menu);
    let scale = menu.update(|w, _| w.scale_factor());
    for name in [
        "Workspace 1, occupied",
        "Workspace 9, all minimized",
        "Quick Themes",
        "Lock",
    ] {
        let item = report
            .find(Role::MenuItem, name)
            .or_else(|| report.find(Role::MenuItemRadio, name))
            .unwrap();
        assert!(
            !item.hidden && item.bounds.unwrap().height() / f64::from(scale) >= 26.,
            "{item:?}"
        );
    }
    menu.simulate_keystrokes("home down");
    focused(&mut menu, "Workspace 6, occupied");
    menu.simulate_keystrokes("up");
    focused(&mut menu, "Workspace 1, occupied");
    menu.simulate_keystrokes("down down");
    focused(&mut menu, "Quick Themes");
    menu.simulate_keystrokes("end shift-tab enter");
    assert!(model.read_with(cx, |m, _| {
        m.popover::<crate::appearance::switcher::ThemeSwitcher>().is_some()
    }));
}

#[gpui::test]
fn arrow_keys_move_between_the_two_rows_of_a_workspace_grid(cx: &mut TestAppContext) {
    let (model, mut bar) = bar(cx);
    model.update(cx, |m, _| {
        m.snapshot.clients.extend((5..9).map(|id| Client {
            workspace: Workspace { id },
            ..Default::default()
        }));
    });
    let mut menu = open_menu(&model, &mut bar, cx, 213.);
    menu.simulate_keystrokes("home right down");
    focused(&mut menu, "Workspace 7, occupied");
    menu.simulate_keystrokes("up");
    focused(&mut menu, "Workspace 2");
    menu.simulate_keystrokes("up");
    focused(&mut menu, "Workspace 7, occupied");
    menu.simulate_keystrokes("down");
    focused(&mut menu, "Workspace 2");
}

#[gpui::test]
fn making_more_room_does_not_hide_the_numbered_workspaces(cx: &mut TestAppContext) {
    let (model, mut bar) = bar(cx);
    model.update(cx, |m, cx| {
        m.timer.toggle(cx.background_executor().now());
        let _ = m.agent.handle_event(AgentEvent::Activity {
            working: vec!["notes".into()],
            waiting: Vec::new(),
        });
        m.snapshot.clients.extend((5..9).map(|id| Client {
            workspace: Workspace { id },
            ..Default::default()
        }));
    });
    for width in [599., 600., 639., 640., 720., 800., 940., 1280.] {
        let report = resized(&mut bar, width);
        assert_eq!(
            report.controls.iter().filter(|c| c.role == Role::Tab).count(),
            9,
            "{width}"
        );
        no_overlaps(&mut bar, &report, width);
    }
}

#[gpui::test]
fn a_folded_bar_announces_attention_and_the_workspace_in_view(cx: &mut TestAppContext) {
    let (model, mut bar) = bar(cx);
    let report = resized(&mut bar, 213.);
    assert!(
        report
            .find(
                Role::Button,
                "Workspaces, Workspace 9, all minimized, Workspace 4 needs attention"
            )
            .is_some()
    );
    model.update(cx, |m, cx| {
        m.snapshot.visiting = Some("Notes".into());
        m.snapshot.clients.push(Client {
            workspace: Workspace { id: 0 },
            thread: Some("Notes".into()),
            ..Default::default()
        });
        cx.refresh_windows();
    });
    let report = resized(&mut bar, 213.);
    assert!(
        report
            .find(
                Role::Button,
                "Workspaces, Agent workspace, Notes, Workspace 4 needs attention"
            )
            .is_some()
    );
    let mut menu = open_menu(&model, &mut bar, cx, 213.);
    let report = assert_window_tree(&mut menu);
    let thread = report.find(Role::MenuItemRadio, "Agent · Notes").unwrap();
    assert_eq!(thread.toggled, Some(gpui::Toggled::True));
    assert_eq!(
        report
            .find(Role::MenuItemRadio, "Workspace 9, all minimized")
            .unwrap()
            .toggled,
        Some(gpui::Toggled::False)
    );
    let point = thread.center_logical(menu.update(|w, _| w.scale_factor())).unwrap();
    menu.simulate_mouse_move(point, None, Default::default());
    menu.simulate_mouse_down(point, gpui::MouseButton::Right, Default::default());
    assert!(model.read_with(cx, |m, _| m.popover::<crate::agent_workspaces::WindowMenu>().is_some()));
    for key in ["menu", "shift-f10"] {
        let mut menu = open_menu(&model, &mut bar, cx, 213.);
        for _ in 0..12 {
            let tree = crowbar_ui::capture_window_tree(&mut menu).unwrap();
            let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
            if tree.focus == report.find(Role::MenuItemRadio, "Agent · Notes").unwrap().id {
                break;
            }
            menu.simulate_keystrokes("tab");
        }
        menu.simulate_keystrokes(key);
        assert!(
            model.read_with(cx, |m, _| m.popover::<crate::agent_workspaces::WindowMenu>().is_some()),
            "{key}"
        );
    }
}

#[gpui::test]
fn an_open_menu_picks_up_displaced_shortcuts_and_releases_them_on_resize(cx: &mut TestAppContext) {
    let (model, mut bar) = bar(cx);
    model.update(cx, |m, cx| {
        m.timer.toggle(cx.background_executor().now());
        m.snapshot.clients.extend((5..9).map(|id| Client {
            workspace: Workspace { id },
            ..Default::default()
        }));
    });
    let mut menu = open_menu(&model, &mut bar, cx, 320.);
    assert!(assert_window_tree(&mut menu).find(Role::MenuItem, "Lock").is_none());
    menu.simulate_keystrokes("home");
    for (width, folded) in [(213., true), (320., false), (213., true)] {
        let strip = resized(&mut bar, width);
        menu.simulate_resize(size(px(width), px(133.)));
        menu.run_until_parked();
        let report = assert_window_tree(&mut menu);
        for name in ["Quick Themes", "Lock"] {
            assert_eq!(strip.find(Role::Button, name).is_some(), !folded);
            assert_eq!(
                report.find(Role::MenuItem, name).is_some_and(|item| !item.hidden),
                folded,
                "{name} at {width}"
            );
        }
        focused(&mut menu, "Workspace 1, occupied");
    }
    menu.simulate_keystrokes("end");
    focused(&mut menu, "Lock");
    resized(&mut bar, 320.);
    menu.simulate_resize(size(px(320.), px(196.)));
    menu.run_until_parked();
    menu.simulate_keystrokes("enter");
    assert!(model.read_with(cx, |m, _| m.popover::<super::menu::Menu>().is_some()));
    menu.simulate_keystrokes("tab");
    focused(&mut menu, "Workspace 1, occupied");
}

#[gpui::test]
fn thread_actions_stay_on_screen_from_the_far_edge_of_the_grid(cx: &mut TestAppContext) {
    let (model, mut bar) = bar(cx);
    model.update(cx, |m, _| {
        m.snapshot.clients.push(Client {
            workspace: Workspace { id: 0 },
            thread: Some("Notes".into()),
            address: "0x55".into(),
            title: "Outline".into(),
            class: "Editor".into(),
            ..Default::default()
        });
    });
    let mut menu = open_menu(&model, &mut bar, cx, 213.);
    let scale = menu.update(|w, _| w.scale_factor());
    let mut point = assert_window_tree(&mut menu)
        .controls
        .iter()
        .find(|c| c.name == "Agent · Notes")
        .unwrap()
        .center_logical(scale)
        .unwrap();
    point.x = px(190.);
    menu.simulate_mouse_move(point, None, Default::default());
    menu.simulate_mouse_down(point, gpui::MouseButton::Right, Default::default());
    let handle = model.read_with(cx, |m, _| m.popover::<crate::agent_workspaces::WindowMenu>().unwrap());
    let mut actions = VisualTestContext::from_window(*handle, cx);
    for (width, height) in [(213., 133.), (640., 400.), (320., 196.), (213., 133.)] {
        actions.simulate_resize(size(px(width), px(height)));
        actions.run_until_parked();
        actions.update(|w, cx| {
            let canvas = gpui::rgb(model.read(cx).palette().canvas);
            let quad = w
                .painted_quads()
                .into_iter()
                .find(|q| q.background.as_solid() == Some(canvas.into()))
                .unwrap();
            let rect = quad.bounds;
            let scale = w.scale_factor();
            assert!(
                rect.size.width.0 / scale >= 180. && rect.right().0 / scale <= width - 5.,
                "{width}: {rect:?} at {scale}x"
            );
        });
        let report = assert_window_tree(&mut actions);
        for label in [
            "Minimize Editor — Outline",
            "Bring here Editor — Outline",
            "Close Editor — Outline",
        ] {
            let button = report.find(Role::Button, label).unwrap();
            let rect = button.bounds.unwrap();
            let scale = f64::from(actions.update(|w, _| w.scale_factor()));
            assert!(
                !button.hidden && rect.width() / scale >= 40. && rect.height() / scale >= 20.,
                "{button:?}"
            );
            assert!(
                rect.x1 / scale <= f64::from(width) - 6. && rect.y1 / scale <= f64::from(height) - 6.,
                "{button:?}"
            );
        }
    }
    actions.simulate_keystrokes("escape");
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
}

#[gpui::test]
fn a_thread_window_press_cannot_jump_to_its_replacement(cx: &mut TestAppContext) {
    let (model, _) = bar(cx);
    model.update(cx, |m, _| {
        m.snapshot.clients.push(Client {
            workspace: Workspace { id: 0 },
            thread: Some("Notes".into()),
            address: "0x55".into(),
            title: "Outline".into(),
            ..Default::default()
        });
    });
    cx.update(|cx| crate::agent_workspaces::toggle_menu(model.clone(), "Notes".into(), 150., cx));
    let handle = model.read_with(cx, |m, _| m.popover::<crate::agent_workspaces::WindowMenu>().unwrap());
    let mut actions = VisualTestContext::from_window(*handle, cx);
    actions.simulate_resize(size(px(213.), px(133.)));
    actions.run_until_parked();
    let scale = actions.update(|w, _| w.scale_factor());
    let point = assert_window_tree(&mut actions)
        .find(Role::Button, "Minimize Outline")
        .unwrap()
        .center_logical(scale)
        .unwrap();
    actions.simulate_mouse_move(point, None, Default::default());
    actions.simulate_mouse_down(point, gpui::MouseButton::Left, Default::default());
    model.update(cx, |m, cx| {
        m.snapshot.clients.last_mut().unwrap().address = "0x56".into();
        cx.refresh_windows();
    });
    actions.run_until_parked();
    actions.simulate_mouse_up(point, gpui::MouseButton::Left, Default::default());
    actions.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.popover::<crate::agent_workspaces::WindowMenu>().is_some()));
    actions.simulate_click(point, Default::default());
    actions.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
}

#[gpui::test]
fn the_thread_window_list_scrolls_to_keyboard_focus_and_rechecks_the_action(cx: &mut TestAppContext) {
    let (model, _) = bar(cx);
    model.update(cx, |m, _| {
        m.snapshot.clients.extend((1..=6).map(|i| Client {
            workspace: Workspace { id: 2 },
            thread: Some("Notes".into()),
            address: format!("0x{i}"),
            title: format!("Draft {i}"),
            minimized: true,
            ..Default::default()
        }));
    });
    cx.update(|cx| crate::agent_workspaces::toggle_menu(model.clone(), "Notes".into(), 190., cx));
    let handle = model.read_with(cx, |m, _| m.popover::<crate::agent_workspaces::WindowMenu>().unwrap());
    let mut actions = VisualTestContext::from_window(*handle, cx);
    actions.simulate_resize(size(px(213.), px(133.)));
    actions.run_until_parked();
    for (key, label) in [
        ("shift-tab", "Close all windows of Notes"),
        ("shift-tab", "Close Draft 6"),
        ("shift-tab", "Send back Draft 6"),
        ("shift-tab", "Restore Draft 6"),
    ] {
        actions.simulate_keystrokes(key);
        let tree = crowbar_ui::capture_window_tree(&mut actions).unwrap();
        let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
        let item = report.find(Role::Button, label).unwrap();
        assert_eq!(tree.focus, item.id, "{label}");
        let scale = f64::from(actions.update(|w, _| w.scale_factor()));
        assert!(!item.hidden && item.bounds.unwrap().height() / scale >= 20., "{item:?}");
    }
    model.update(cx, |m, cx| {
        m.snapshot.clients.last_mut().unwrap().minimized = false;
        cx.refresh_windows();
    });
    actions.run_until_parked();
    actions.simulate_keystrokes("enter");
    assert!(model.read_with(cx, |m, _| m.popover::<crate::agent_workspaces::WindowMenu>().is_some()));
    actions.simulate_keystrokes("tab enter");
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
}

#[gpui::test]
fn the_thread_window_menu_closes_one_window_or_every_one_of_the_threads(cx: &mut TestAppContext) {
    use crate::compositor::{CompositorClient, test_support::scripted};
    const OK: &[&str] = &[r#"{"reply":"ok"}"#];
    const CLOSES: [(&str, &[&str]); 2] = [
        (r#"{"op":"close_window","id":"0x1"}"#, OK),
        (r#"{"op":"close_window","id":"0x2"}"#, OK),
    ];
    let (model, _) = bar(cx);
    model.update(cx, |m, _| {
        let window = |address: &str, workspace: i32, thread: &str| Client {
            workspace: Workspace { id: workspace },
            thread: Some(thread.into()),
            address: address.into(),
            title: format!("Draft {address}"),
            ..Default::default()
        };
        m.snapshot.clients.extend([
            window("0x1", 0, "Notes"),
            window("0x2", 2, "Notes"),
            window("0x3", 0, "Mail"),
        ]);
    });
    let open = |cx: &mut TestAppContext, script: &[(&'static str, &'static [&'static str])]| {
        let (compositor, fulcrum) = scripted(script.to_vec());
        model.update(cx, |m, _| {
            m.compositor = CompositorClient::from_adapter(std::sync::Arc::new(compositor));
        });
        cx.update(|cx| crate::agent_workspaces::toggle_menu(model.clone(), "Notes".into(), 150., cx));
        let handle = model.read_with(cx, |m, _| m.popover::<crate::agent_workspaces::WindowMenu>().unwrap());
        let menu = VisualTestContext::from_window(*handle, cx);
        menu.simulate_resize(size(px(640.), px(400.)));
        menu.run_until_parked();
        (menu, fulcrum)
    };

    let on = |menu: &mut VisualTestContext, label: &str| {
        menu.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(menu).unwrap();
        let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
        assert_eq!(tree.focus, report.find(Role::Button, label).unwrap().id, "{label}");
        report
    };
    let (mut menu, fulcrum) = open(cx, &CLOSES);
    menu.simulate_keystrokes("tab");
    on(&mut menu, "Minimize Draft 0x1");
    menu.simulate_keystrokes("shift-tab");
    on(&mut menu, "Close all windows of Notes");
    for cancel in ["enter", "escape"] {
        menu.simulate_keystrokes("enter");
        let report = on(&mut menu, "Cancel");
        assert!(
            report
                .find(
                    Role::Alert,
                    "Close all 2 windows? One is on your workspaces. Commands in a terminal stop."
                )
                .is_some()
        );
        assert!(report.find(Role::Button, "Close Draft 0x1").is_none());
        menu.simulate_keystrokes(cancel);
        on(&mut menu, "Close all windows of Notes");
    }
    menu.simulate_keystrokes("enter tab");
    for (width, height) in [(213., 133.), (320., 196.), (640., 400.)] {
        menu.simulate_resize(size(px(width), px(height)));
        menu.run_until_parked();
        let scale = f64::from(menu.update(|w, _| w.scale_factor()));
        let report = on(&mut menu, "Close all 2 windows");
        for label in ["Cancel", "Close all 2 windows"] {
            let rect = report.find(Role::Button, label).unwrap().bounds.unwrap();
            assert!(
                rect.y1 / scale <= f64::from(height) - 11.,
                "{label} at {width}: {rect:?}"
            );
        }
    }
    let late = Client {
        workspace: Workspace { id: 0 },
        thread: Some("Notes".into()),
        address: "0x9".into(),
        ..Default::default()
    };
    model.update(cx, |m, cx| {
        m.snapshot.clients.push(late);
        cx.refresh_windows();
    });
    menu.simulate_keystrokes("enter");
    let report = assert_window_tree(&mut menu);
    assert!(report.find(Role::Alert, "Close all 3 windows?").is_none());
    assert!(
        report.find(Role::Button, "Close Draft 0x1").is_some(),
        "the question went with its windows"
    );
    model.update(cx, |m, cx| {
        m.snapshot.clients.pop();
        cx.refresh_windows();
    });
    menu.run_until_parked();
    menu.simulate_keystrokes("shift-tab enter tab enter");
    fulcrum.join().unwrap();
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));

    let (mut menu, fulcrum) = open(cx, &CLOSES[1..]);
    let scale = menu.update(|w, _| w.scale_factor());
    let close = assert_window_tree(&mut menu)
        .find(Role::Button, "Close Draft 0x2")
        .unwrap()
        .center_logical(scale)
        .unwrap();
    menu.simulate_click(close, Default::default());
    fulcrum.join().unwrap();
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));

    model.update(cx, |m, _| m.snapshot.clients.retain(|client| client.address != "0x2"));
    let (mut menu, _fulcrum) = open(cx, &[]);
    let report = assert_window_tree(&mut menu);
    assert!(report.find(Role::Button, "Close Draft 0x1").is_some());
    assert!(
        report.find(Role::Button, "Close all windows of Notes").is_none(),
        "one window needs no second way to close it"
    );
}

#[gpui::test]
fn the_bar_and_the_strip_it_reserves_follow_the_density_and_hold_every_control(cx: &mut TestAppContext) {
    use crowbar_theme::style::{Density, Size};

    let (model, mut win) = bar(cx);
    for (density, height, pixels) in [
        (Density::Comfortable, Size::Inherit, 24.),
        (Density::Compact, Size::Inherit, 20.),
        (Density::Spacious, Size::Inherit, 28.),
        (Density::Spacious, Size::Small, 20.),
        (Density::Compact, Size::Medium, 24.),
        (Density::Compact, Size::Large, 28.),
    ] {
        model.update(&mut win, |m, cx| {
            let mut catalog = crate::theme_catalog::fallback(true, None).saved.catalog;
            catalog.active.visuals.density = density;
            catalog.active.visuals.bar_and_dock = height;
            m.themes = Some(catalog);
            cx.refresh_windows();
        });
        for width in [213., 356., 640., 1280.] {
            let report = resized(&mut win, width);
            no_overlaps(&mut win, &report, width);
            assert!(report.find(Role::Button, CLOCK).is_some());
            let surface = win.debug_bounds("Desktop bar surface").unwrap();
            assert_eq!(surface.size, size(px(width), px(pixels)));
            assert_eq!(surface.top(), px(0.));
            assert_eq!(win.update(|w, _| w.viewport_size().height), px(pixels));
        }
    }
}

#[gpui::test]
fn a_bar_asks_for_no_size_before_it_knows_how_wide_its_display_is(cx: &mut TestAppContext) {
    use crowbar_theme::style::Density;

    let (model, mut win) = bar(cx);
    for (density, height) in [(Density::Spacious, 28.), (Density::Compact, 20.)] {
        let unplaced = size(px(0.), px(24.));
        win.simulate_resize(unplaced);
        model.update(&mut win, |m, cx| {
            let mut catalog = crate::theme_catalog::fallback(true, None).saved.catalog;
            catalog.active.visuals.density = density;
            m.themes = Some(catalog);
            cx.refresh_windows();
        });
        win.run_until_parked();
        assert_eq!(win.update(|w, _| w.bounds().size), unplaced);
        resized(&mut win, 1280.);
        assert_eq!(win.update(|w, _| w.viewport_size()), size(px(1280.), px(height)));
    }
}

#[gpui::test]
fn the_timer_stays_readable_in_every_installed_theme(cx: &mut TestAppContext) {
    use crowbar_theme::{ThemeStore, contrast_ratio};
    use gpui::{Styled, rgb};

    let root = tempfile::tempdir().unwrap();
    let system = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../libs/crowbar-theme");
    let themes = ThemeStore::new(root.path().to_owned(), system).list_themes();
    assert!(themes.iter().any(|t| t.id == "catppuccin-latte"));
    let model = test_model(LauncherClient::default(), cx);
    let fit = model.read_with(cx, |m, _| super::Layout::fit(m, 1280., 4, 0, true));
    let mut timer = super::QuickTimer::default();
    timer.toggle(cx.executor().now());
    let mut dim = Vec::new();
    for theme in &themes {
        let p = super::Palette::from_colors(&theme.colors);
        let mut button = super::timer_button(timer, fit, p).unwrap();
        let color = button.text_style().color.unwrap();
        let ink = [p.accent, p.focus, p.text]
            .into_iter()
            .find(|c| color == rgb(*c).into())
            .unwrap();
        for bg in [p.canvas, p.surface, p.surface_elevated] {
            let ratio = contrast_ratio(ink, bg);
            if ratio < 4.5 {
                dim.push(format!("{}: {ink:06x} on {bg:06x} is {ratio:.3}", theme.id));
            }
        }
    }
    assert!(dim.is_empty(), "{}", dim.join("\n"));
}

#[gpui::test]
fn the_timer_paints_solid_fills_on_hover_stacked_pause_and_completion(cx: &mut TestAppContext) {
    use super::Phase;
    use gpui::{point, rgb};

    let (model, mut win) = bar(cx);
    let (palette, running) = model.update(cx, |m, cx| {
        let _ = m.agent.handle_event(AgentEvent::Activity {
            working: vec!["notes".into()],
            waiting: Vec::new(),
        });
        m.timer.toggle(cx.background_executor().now());
        (m.palette(), m.timer.phase)
    });
    let scale = win.update(|w, _| w.scale_factor());
    for (width, phase, name, icon, fill) in [
        (1280., running, "Timer running, 05:00", Some("Timer icon: clock"), None),
        (
            1280.,
            Phase::Paused,
            "Timer paused, 05:00",
            Some("Timer icon: pause"),
            None,
        ),
        (
            480.,
            Phase::Paused,
            "Timer paused, 05:00",
            Some("Timer icon: pause"),
            None,
        ),
        (213., Phase::Paused, "Timer paused, 05:00", None, Some(palette.surface)),
        (
            1280.,
            Phase::Finished,
            "Timer complete",
            Some("Timer icon: check"),
            Some(palette.surface),
        ),
    ] {
        model.update(cx, |m, cx| {
            m.timer.phase = phase;
            cx.refresh_windows();
        });
        win.simulate_mouse_move(point(px(0.), px(0.)), None, Default::default());
        let report = resized(&mut win, width);
        let timer = report.find(Role::Button, name).unwrap();
        let center = timer.center_logical(scale).unwrap();
        if let Some(icon) = icon {
            let symbol = win
                .debug_bounds(icon)
                .unwrap_or_else(|| panic!("missing {icon} at {width}"));
            let bounds = timer.bounds.unwrap();
            assert!(f64::from(f32::from(symbol.left()) * scale) >= bounds.x0);
            assert!(f64::from(f32::from(symbol.right()) * scale) <= bounds.x1);
        } else {
            let clock = report.find(Role::Button, CLOCK).unwrap().bounds.unwrap();
            assert!(timer.bounds.unwrap().y0 >= clock.y1);
            assert!(win.debug_bounds("Timer icon: pause").is_none());
        }
        for hovered in [false, true] {
            if hovered {
                win.simulate_mouse_move(center, None, Default::default());
                win.run_until_parked();
            }
            let expected = if hovered { Some(palette.surface_elevated) } else { fill };
            win.update(|w, _| {
                let painted = w
                    .painted_quads()
                    .into_iter()
                    .find(|q| q.bounds.contains(&center.scale(scale)) && q.bounds.size.width < px(width).scale(scale))
                    .and_then(|q| q.background.as_solid());
                assert_eq!(painted, expected.map(|c| rgb(c).into()), "{name} hover={hovered}");
            });
        }
    }
}

#[gpui::test]
fn the_countdown_uses_technical_text_and_the_completion_uses_the_interface(cx: &mut TestAppContext) {
    use crowbar_theme::typography::TextSize;
    use gpui::{FontWeight, Styled};

    let model = test_model(LauncherClient::default(), cx);
    for text in [11, 13, 20] {
        let text = TextSize::new(text).unwrap();
        let fit = model.update(cx, |m, _| {
            let mut catalog = crate::theme_catalog::fallback(true, None).saved.catalog;
            catalog.active.text_size = text;
            m.themes = Some(catalog);
            super::Layout::fit(m, 1280., 4, 0, true)
        });
        let mut p = super::Palette::default();
        p.ui = p.ui.with_text_size(text);
        let mut timer = super::QuickTimer::default();
        timer.toggle(cx.executor().now());
        for (phase, family) in [
            (timer.phase, crowbar_ui::FONT_MONO),
            (super::Phase::Paused, crowbar_ui::FONT_MONO),
            (super::Phase::Finished, crowbar_ui::FONT_UI),
        ] {
            timer.phase = phase;
            let mut button = super::timer_button(timer, fit, p).unwrap();
            let style = button.text_style();
            assert_eq!(style.font_family.as_deref(), Some(family));
            assert_eq!(style.font_size, Some(px(text.scale(11.5)).into()), "{text:?}");
            assert_eq!(style.font_weight, Some(FontWeight::SEMIBOLD));
        }
    }
}

fn text_size(model: &Entity<Model>, pixels: u8, cx: &mut TestAppContext) {
    use crowbar_theme::typography::TextSize;

    let mut update = crate::theme_catalog::fallback(false, None);
    update.saved.catalog.active.text_size = TextSize::new(pixels).unwrap();
    cx.update(|cx| assert!(crate::apply_appearance(model, update, cx)));
}

#[test]
fn small_and_large_bundled_text_leave_the_bar_controls_separate() {
    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    let (model, mut win) = bar(&mut cx);
    for pixels in [11, 13, 20] {
        text_size(&model, pixels, &mut cx);
        for phase in [super::Phase::Paused, super::Phase::Finished] {
            model.update(&mut cx, |m, cx| {
                m.timer.phase = phase;
                cx.refresh_windows();
            });
            for width in [213., 280., 320., 360., 480., 600., 640., 720., 800., 940., 1280.] {
                let report = resized(&mut win, width);
                no_overlaps(&mut win, &report, width);
            }
        }
    }
}

#[test]
fn the_bar_and_its_strip_grow_to_hold_text_at_every_size() {
    use crate::ui::bar_strip;
    use crowbar_theme::{style::Density, typography::TextSize};
    use gpui::{Font, TextRun};

    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    let (model, mut win) = bar(&mut cx);
    model.update(&mut cx, |m, _| m.timer.phase = super::Phase::Paused);
    let scale = f64::from(win.update(|w, _| w.scale_factor()));
    let mut heights = Vec::new();
    for pixels in [11, 13, 20] {
        let text = TextSize::new(pixels).unwrap();
        for (density, designed) in [
            (Density::Comfortable, 24.),
            (Density::Compact, 20.),
            (Density::Spacious, 28.),
        ] {
            let p = model.update(&mut cx, |m, cx| {
                let mut catalog = crate::theme_catalog::fallback(true, None).saved.catalog;
                catalog.active.text_size = text;
                catalog.active.visuals.density = density;
                m.themes = Some(catalog);
                cx.refresh_windows();
                m.palette()
            });
            let width = 1280.;
            let report = resized(&mut win, width);
            no_overlaps(&mut win, &report, width);
            assert_eq!(strip(&mut win), bar_strip(p, width), "{pixels}");
            assert_eq!(strip(&mut win), text.grow(designed), "{pixels} {density:?}");
            let surface = win.debug_bounds("Desktop bar surface").unwrap();
            assert_eq!(
                surface.size,
                size(px(width), px(text.grow(designed))),
                "{pixels} {density:?}"
            );
            let shaped = |win: &mut VisualTestContext, label: &str, font: Font, designed: f32| {
                win.update(|w, _| {
                    let run = TextRun {
                        font,
                        len: label.len(),
                        ..Default::default()
                    };
                    let line =
                        w.text_system()
                            .shape_line(label.to_owned().into(), px(text.scale(designed)), &[run], None);
                    f64::from(f32::from(line.width())) * scale
                })
            };
            let line = f64::from(text.scale(15.)) * scale;
            let emphasis = Font {
                weight: p.interface.emphasis(),
                ..p.interface.font()
            };
            let clock = report.find(Role::Button, CLOCK).unwrap().bounds.unwrap();
            assert!(clock.height() >= line, "{pixels}: {clock:?}");
            let needed = shaped(&mut win, "Wed, Sep 30 · 11:59 PM", emphasis.clone(), 11.5);
            assert!(
                clock.width() >= needed,
                "{pixels}: the clock needs {needed} in {clock:?}"
            );
            let timer = report
                .find(Role::Button, "Timer paused, 05:00")
                .unwrap()
                .bounds
                .unwrap();
            assert!(
                timer.height() >= line.min(f64::from(text.grow(19.)) * scale),
                "{timer:?}"
            );
            let mono = Font {
                weight: p.mono.emphasis(),
                ..p.mono.font()
            };
            let needed = shaped(&mut win, "05:00", mono, 11.5);
            assert!(
                timer.width() >= needed,
                "{pixels}: the timer needs {needed} in {timer:?}"
            );
            let chip = report.find(Role::Tab, "Workspace 2").unwrap().bounds.unwrap();
            assert_eq!(chip.height(), f64::from(text.grow(19.)) * scale);
            assert!(chip.height() >= f64::from(text.scale(14.)) * scale);
            let digit = shaped(&mut win, "2", p.interface.font(), 11.);
            assert!(chip.width() >= digit, "{pixels}: {chip:?}");
            if density == Density::Comfortable {
                heights.push(f64::from(f32::from(surface.size.height)));
            }
        }
    }
    assert!(crate::ui::text_sizes::grows(&heights), "{heights:?}");
}

#[test]
fn the_workspace_menu_opens_under_the_strip_and_grows_its_rows_at_every_text_size() {
    use crate::ui::{bar_strip, text_sizes};

    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    let (model, mut bar) = bar(&mut cx);
    model.update(&mut cx, |m, cx| m.timer.toggle(cx.background_executor().now()));
    let mut heights = Vec::new();
    for pixels in text_sizes::WALK {
        let p = text_sizes::set(&model, pixels, &mut cx);
        let text = p.text_size();
        let mut menu = open_menu(&model, &mut bar, &mut cx, 213.);
        menu.simulate_resize(size(px(213.), px(400.)));
        menu.run_until_parked();
        let scale = f64::from(menu.update(|w, _| w.scale_factor()));
        let report = assert_window_tree(&mut menu);
        text_sizes::assert_apart(&mut menu, &report, &[Role::MenuItemRadio, Role::MenuItem]);
        let chips: Vec<_> = report
            .controls
            .iter()
            .filter(|c| c.role == Role::MenuItemRadio && c.name.starts_with("Workspace "))
            .map(|c| c.bounds.unwrap())
            .collect();
        assert_eq!(chips.len(), 5);
        let digit = text_sizes::shaped(&mut menu, "9", p.interface.font(), p.interface.px(12.5));
        for chip in &chips {
            assert!(
                chip.y0 >= f64::from(bar_strip(text, 213.)) * scale,
                "{pixels}: {chip:?}"
            );
            assert_eq!(chip.height(), f64::from(text.grow(28.)) * scale, "{pixels}");
            assert!(chip.height() >= f64::from(text.scale(17.)) * scale && chip.width() >= digit);
        }
        for label in ["Quick Themes", "Lock"] {
            let tool = report.find(Role::MenuItem, label).unwrap().bounds.unwrap();
            assert_eq!(tool.height(), f64::from(text.grow(26.)) * scale, "{pixels}: {label}");
            if 213. >= text.grow(213.) {
                let needed = text_sizes::shaped(&mut menu, label, p.interface.font(), p.interface.px(11.5));
                assert!(
                    tool.width() >= needed + 14. * scale,
                    "{pixels}: {label} needs {needed} in {tool:?}"
                );
            }
        }
        heights.push(chips[0].height());
        menu.simulate_keystrokes("escape");
        assert!(model.read_with(&cx, |m, _| m.active_popover.is_none()));
    }
    assert!(text_sizes::grows(&heights), "{heights:?}");
}

#[test]
fn a_crowded_bar_shows_the_time_in_either_format_beside_everything_that_must_stay() {
    use super::{Workspaces, layout::Face};
    use gpui::Font;
    use std::collections::HashSet;

    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    let (model, mut win) = bar(&mut cx);
    model.update(&mut cx, |m, cx| {
        m.timer.toggle(cx.background_executor().now());
        let _ = m.agent.handle_event(AgentEvent::Activity {
            working: vec!["notes".into()],
            waiting: Vec::new(),
        });
    });
    let widest = |win: &mut VisualTestContext, words: Vec<String>, font: &Font| {
        let width =
            |win: &mut VisualTestContext, word: &str| crate::ui::text_sizes::shaped(win, word, font.clone(), px(100.));
        words
            .into_iter()
            .map(|word| (width(win, &word), word))
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap()
            .1
    };
    let start = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
    let days = |pattern: &str| {
        (0..365)
            .map(|day| (start + chrono::Days::new(day)).format(pattern).to_string())
            .collect()
    };
    let mut faces = HashSet::new();
    for (format, pixels) in TimeFormat::ALL
        .into_iter()
        .flat_map(|format| crate::ui::text_sizes::WALK.map(|pixels| (format, pixels)))
    {
        crate::ui::text_sizes::set(&model, pixels, &mut cx);
        let designed = model.read_with(&cx, |m, _| m.palette());
        let font = Font {
            weight: designed.interface.emphasis(),
            ..designed.interface.font()
        };
        let midnight = start.and_hms_opt(0, 0, 0).unwrap();
        let time = widest(
            &mut win,
            (0..1440)
                .map(|minute| ClockDisplay::at(format, midnight + chrono::TimeDelta::minutes(minute)).lock_time)
                .collect(),
            &font,
        );
        let date = format!(
            "{}, {}",
            widest(&mut win, days("%a"), &font),
            widest(&mut win, days("%b %-d"), &font)
        );
        for recording in [None, Some(7_000), Some(3_600_000)] {
            model.update(&mut cx, |m, cx| {
                m.time_format = format;
                m.clock = format!("{date} · {time}");
                m.lock_time.clone_from(&time);
                heard_recording(m, recording, cx.background_executor().now());
                cx.refresh_windows();
            });
            for width in [
                213., 232., 240., 280., 320., 360., 400., 480., 600., 610., 640., 800., 940., 1280., 1920.,
            ] {
                let report = resized(&mut win, width);
                let case = format!("{format:?}, {pixels} px, {recording:?} at {width}");
                no_overlaps(&mut win, &report, width);
                let named = |start: &str| report.controls.iter().find(|c| c.name.starts_with(start));
                for name in ["YOLO mode", "Timer running, ", "Agent working", "Stop"] {
                    assert!(named(name).is_some(), "{case}: no {name}");
                }
                let full = format!("Calendar, {date} · {time}");
                assert!(report.find(Role::Button, &full).is_some(), "{case}: no {full}");
                model.read_with(&cx, |m, _| assert_the_period_goes_only_when_it_must(m, width, &case));
                let fit = model.read_with(&cx, |m, _| Workspaces::read(m).layout(m, width));
                faces.insert((format, fit.face));
                let shown = win.debug_bounds("Bar time").unwrap().size.width;
                assert!(shown <= px(fit.clock), "{case}: {shown:?} in {}", fit.clock);
                let text = match fit.face {
                    Face::Dated => format!("{date} · {time}"),
                    Face::Time => time.clone(),
                    Face::Digits => time.split(' ').next().unwrap().to_owned(),
                };
                let at_100 = crate::ui::text_sizes::shaped(&mut win, &text, font.clone(), px(100.));
                let scale = f64::from(win.update(|w, _| w.scale_factor()));
                let drawn = f64::from(f32::from(shown)) * scale * 100. / at_100;
                assert!(drawn >= 8.5, "{case}: {text} drawn at {drawn} px");
            }
        }
    }
    let twelve = [Face::Dated, Face::Time, Face::Digits].map(|face| (TimeFormat::TwelveHour, face));
    let day = [Face::Dated, Face::Time].map(|face| (TimeFormat::TwentyFourHour, face));
    assert_eq!(faces, twelve.into_iter().chain(day).collect());
}

fn heard_recording(m: &mut Model, elapsed_ms: Option<u64>, now: std::time::Instant) {
    use crate::recorder::Input;
    use crowbar_protocol::recorder::{Source, State, Target};
    m.recording.by_bar = true;
    let heard = elapsed_ms.map_or(Input::Lost, |elapsed_ms| {
        Input::Heard(State::Recording {
            id: 1,
            target: Target::Display {
                output: "Virtual-1".into(),
            },
            elapsed_ms,
            paused: false,
            desktop_sound: Source::On,
            microphone: Source::Off,
            camera: crowbar_protocol::recorder::Source::Off,
            thread: None,
        })
    });
    m.recording.flow.step(heard, now);
}

fn assert_the_period_goes_only_when_it_must(m: &Model, width: f32, case: &str) {
    use super::{
        Workspaces, layout,
        layout::{Face, Layout},
    };
    let bar = Workspaces::read(m);
    let fit = bar.layout(m, width);
    if fit.face != Face::Digits {
        return;
    }
    let timer = m.timer.phase != super::Phase::Ready;
    let text = crate::ui::display_palette(m.palette(), width).text_size();
    let marks = match m.recording.in_bar() {
        Some(mark) if fit.record > 0. => [layout::MarkRoom::Whole, layout::MarkRoom::Small]
            .map(|room| layout::recording_width(mark, false, room, text))
            .to_vec(),
        _ => vec![0.],
    };
    for record in marks {
        let small = Some(Face::Time);
        let holds = layout::Holds {
            numbers: bar.numbered.len(),
            threads: bar.threads.len(),
            timer,
            updates: fit.updates,
        };
        let time = Layout::measure(m, width, holds, small, record);
        assert!(
            !time.fits || time.group > fit.group,
            "{case}: {:?} holds the whole time beside a {record} px mark",
            time.group
        );
    }
}

fn stage_a_quote(m: &mut Model) {
    let _ = m
        .agent
        .handle_intent(AgentIntent::AddQuote(Box::new(crate::agent::controller::QuoteInput {
            at: crate::agent::controller::QuoteAt::Current,
            preview: "A line".into(),
            markdown: "A line".into(),
            is_code: false,
            code_language: None,
            comment: String::new(),
            source: None,
            images: Vec::new(),
        })));
}

fn busy(m: &mut Model, workspaces: i32, threads: usize, now: std::time::Instant) {
    m.timer = crate::quick_timer::QuickTimer::default();
    m.timer.toggle(now);
    let _ = m.agent.handle_event(AgentEvent::Activity {
        working: vec!["notes".into()],
        waiting: Vec::new(),
    });
    m.snapshot.workspace = 1;
    m.snapshot.clients = (1..=workspaces)
        .map(|id| Client {
            workspace: Workspace { id },
            ..Default::default()
        })
        .chain((0..threads).map(|thread| Client {
            thread: Some(format!("thread-{thread}")),
            ..Default::default()
        }))
        .collect();
}

#[gpui::test]
fn a_bar_keeps_am_and_pm_beside_a_stacked_timer_or_a_small_mark_and_drops_them_before_it_folds(
    cx: &mut TestAppContext,
) {
    use super::{Workspaces, layout::Face};
    let (model, mut win) = bar(cx);
    for (width, pixels, workspaces, threads, recording, face) in [
        (232., 13, 4, 0, None, Face::Time),
        (610., 13, 5, 0, Some(7_000), Face::Time),
        (600., 16, 9, 0, Some(7_000), Face::Time),
        (640., 13, 9, 3, None, Face::Digits),
    ] {
        crate::ui::text_sizes::set(&model, pixels, cx);
        let mut folds = Vec::new();
        for format in [TimeFormat::TwentyFourHour, TimeFormat::TwelveHour] {
            model.update(cx, |m, cx| {
                let now = cx.background_executor().now();
                busy(m, workspaces, threads, now);
                heard_recording(m, recording, now);
                show_clock(m, format);
                cx.refresh_windows();
            });
            let report = resized(&mut win, width);
            let case = format!("{format:?} at {width}");
            no_overlaps(&mut win, &report, width);
            let clock = model.read_with(cx, |m, _| format!("Calendar, {}", m.clock));
            assert!(report.find(Role::Button, &clock).is_some(), "{case}: no {clock}");
            model.read_with(cx, |m, _| {
                assert_the_period_goes_only_when_it_must(m, width, &case);
                let fit = Workspaces::read(m).layout(m, width);
                assert_eq!(fit.record > 0., recording.is_some(), "{case}");
                folds.push(fit.group);
                if format == TimeFormat::TwelveHour {
                    assert_eq!(fit.face, face, "{case}");
                }
            });
        }
        assert_eq!(folds[0], folds[1], "{width}");
    }
}

#[gpui::test]
fn twelve_hour_never_costs_a_bar_more_than_am_and_pm(cx: &mut TestAppContext) {
    use super::Workspaces;
    let (model, _win) = bar(cx);
    let crowds = [
        (4, 0, false, false),
        (9, 0, false, false),
        (9, 3, false, false),
        (4, 0, true, false),
        (4, 0, true, true),
    ];
    for ((workspaces, threads, quotes, allowance), pixels) in crowds
        .into_iter()
        .flat_map(|crowd| [11, 13, 16, 18, 20].map(|pixels| (crowd, pixels)))
    {
        crate::ui::text_sizes::set(&model, pixels, cx);
        for (timer, recording) in [true, false]
            .into_iter()
            .flat_map(|timer| [None, Some(7_000), Some(3_600_000)].map(|recording| (timer, recording)))
        {
            model.update(cx, |m, cx| {
                let now = cx.background_executor().now();
                busy(m, workspaces, threads, now);
                if quotes && m.agent.total_staged_quotes() == 0 {
                    stage_a_quote(m);
                }
                let _ = m.agent.handle_intent(AgentIntent::RootState {
                    yolo: false,
                    until: None,
                    allowances: if allowance { vec!["notes".into()] } else { Vec::new() },
                });
                if !timer {
                    m.timer = crate::quick_timer::QuickTimer::default();
                }
                heard_recording(m, recording, now);
                for width in (200..1000).step_by(3).chain(590..720).map(|width| width as f32) {
                    let case = format!(
                        "{pixels} px, {workspaces} workspaces, {threads} threads, quotes {quotes}, allowance {allowance}, timer {timer}, {recording:?} at {width}"
                    );
                    let [day, twelve] = [TimeFormat::TwentyFourHour, TimeFormat::TwelveHour].map(|format| {
                        m.time_format = format;
                        Workspaces::read(m).layout(m, width)
                    });
                    assert!(twelve.group <= day.group, "{case}: 12-hour folds more");
                    assert!(twelve.record > 0. || day.record <= 0., "{case}: 12-hour hides the mark");
                    assert!(twelve.fits || !day.fits, "{case}: 12-hour overflows");
                    assert_the_period_goes_only_when_it_must(m, width, &case);
                }
            });
        }
    }
}

#[gpui::test]
fn the_applications_button_opens_the_grid_from_the_bar_and_from_its_menu(cx: &mut TestAppContext) {
    use crate::launcher::{self, Launcher};
    let grid_open = |model: &Entity<Model>, cx: &mut TestAppContext| {
        model
            .read_with(cx, |m, _| m.popover::<Launcher>())
            .is_some_and(|open| open.read_with(cx, |view, _| view.shows_applications()).unwrap())
    };
    let (model, mut win) = bar(cx);
    for width in [1280., 213.] {
        let mut report = resized(&mut win, width);
        if report.find(Role::Button, "Applications").is_none() {
            press(&mut win, &report, "Workspaces, ");
            let menu = model.read_with(cx, |m, _| m.popover::<super::menu::Menu>().unwrap());
            let mut menu = VisualTestContext::from_window(*menu, cx);
            menu.simulate_resize(size(px(width), px(400.)));
            menu.run_until_parked();
            report = assert_window_tree(&mut menu);
            press(&mut menu, &report, "Applications");
        } else {
            press(&mut win, &report, "Applications");
        }
        assert!(grid_open(&model, cx), "{width}");
        if width > 1000. {
            let report = resized(&mut win, width);
            assert_eq!(report.find(Role::Button, "Applications").unwrap().expanded, Some(true));
        }
        cx.update(|cx| launcher::toggle(model.clone(), cx));
        assert!(!grid_open(&model, cx), "{width}");
        if width > 1000. {
            let report = resized(&mut win, width);
            assert_eq!(report.find(Role::Button, "Applications").unwrap().expanded, Some(false));
        }
        cx.update(|cx| launcher::toggle(model.clone(), cx));
    }
}

#[gpui::test]
fn the_applications_button_says_the_grid_is_open_however_it_opened_or_closed(cx: &mut TestAppContext) {
    use crate::launcher::{self, Launcher};
    let (model, mut win) = bar(cx);
    resized(&mut win, 1280.);
    let said = |win: &mut VisualTestContext| {
        win.run_until_parked();
        let tree = win.last_a11y_tree_update();
        crowbar_ui::audit_tree(tree.as_ref())
            .unwrap()
            .find(Role::Button, "Applications")
            .unwrap()
            .expanded
    };
    for _ in 0..2 {
        assert_eq!(said(&mut win), Some(false));
        cx.update(|cx| launcher::toggle_applications(model.clone(), cx));
        assert_eq!(said(&mut win), Some(true), "opened from the dock");
        let open = model.read_with(cx, |m, _| m.popover::<Launcher>().unwrap());
        let mut grid = VisualTestContext::from_window(*open, cx);
        grid.simulate_keystrokes("escape");
        assert_eq!(said(&mut win), Some(false), "closed by Escape");
        cx.update(|cx| launcher::toggle(model.clone(), cx));
        assert_eq!(said(&mut win), Some(false), "the launcher");
        grid.simulate_input("apps");
        grid.simulate_keystrokes("enter");
        assert_eq!(said(&mut win), Some(true), "opened from the launcher's row");
        cx.update(|cx| launcher::toggle(model.clone(), cx));
        assert_eq!(said(&mut win), Some(false), "switched to the launcher");
        cx.update(|cx| launcher::toggle(model.clone(), cx));
    }
}

fn updates(model: &Entity<Model>, ready: u32, cx: &mut TestAppContext) {
    model.update(cx, |m, cx| {
        m.updates_ready = ready;
        cx.refresh_windows();
    });
}

#[gpui::test]
fn updates_that_are_ready_are_in_the_bar_or_its_menu_and_put_nothing_else_out(cx: &mut TestAppContext) {
    use super::{Group, Workspaces, layout::Face};
    let (model, mut win) = bar(cx);
    let (mut in_the_bar, mut in_the_menu, mut folded) = (0, 0, 0);
    for ((workspaces, threads, format), pixels) in [
        (4, 0, TimeFormat::TwelveHour),
        (4, 0, TimeFormat::TwentyFourHour),
        (9, 3, TimeFormat::TwelveHour),
    ]
    .into_iter()
    .flat_map(|crowd| [11, 13, 20].map(|pixels| (crowd, pixels)))
    {
        crate::ui::text_sizes::set(&model, pixels, cx);
        for (is_busy, recording) in [(false, None), (true, None), (true, Some(7_000))] {
            model.update(cx, |m, cx| {
                let now = cx.background_executor().now();
                show_clock(m, format);
                busy(m, workspaces, threads, now);
                if !is_busy {
                    m.timer = crate::quick_timer::QuickTimer::default();
                    let _ = m.agent.handle_event(AgentEvent::Activity {
                        working: Vec::new(),
                        waiting: Vec::new(),
                    });
                }
                heard_recording(m, recording, now);
            });
            for width in (200..1300).step_by(7).map(|width| width as f32) {
                let case = format!("{workspaces} and {threads} at {pixels} px, {is_busy}, {recording:?} at {width}");
                let fit = |ready, cx: &mut TestAppContext| {
                    updates(&model, ready, cx);
                    model.read_with(cx, |m, _| Workspaces::read(m).layout(m, width))
                };
                let (without, with) = (fit(0, cx), fit(28, cx));
                assert!(!without.updates, "{case}");
                assert_eq!(
                    (with.fits, with.timer > 0.),
                    (without.fits, without.timer > 0.),
                    "{case}"
                );
                if with.updates {
                    in_the_bar += 1;
                } else {
                    in_the_menu += 1;
                    assert_ne!(with.group, Group::None, "{case}");
                }
                if with.group > without.group {
                    folded += 1;
                    assert!(without.group == Group::None && without.face != Face::Dated, "{case}");
                    assert_eq!(with.group, Group::Workspaces, "{case}");
                } else {
                    assert_eq!(with.record > 0., without.record > 0., "{case}");
                }
                if without.group != Group::None {
                    let gives_up = |fit: super::Layout| (fit.face, fit.record, fit.timer);
                    assert_eq!(gives_up(with), gives_up(without), "{case}");
                }
            }
            for width in [213., 280., 320., 480., 640., 800., 1280.] {
                let report = resized(&mut win, width);
                no_overlaps(&mut win, &report, width);
                let fit = model.read_with(cx, |m, _| Workspaces::read(m).layout(m, width));
                let icon = report.find(Role::Button, "Updates, 28 ready");
                assert_eq!(icon.is_some(), fit.updates, "{width}");
            }
        }
    }
    assert!(in_the_bar > 0 && in_the_menu > 0 && folded > 0);
}

#[gpui::test]
fn the_updates_icon_and_its_menu_row_open_updates_and_go_once_nothing_waits(cx: &mut TestAppContext) {
    use crowbar_ipc::line::{read_request_line, write_json_line};
    use crowbar_protocol::launcher::{Done, MAX_SHELL_REQUEST_BYTES, Reply, Request, SOFTWARE_DESKTOP};
    use std::os::unix::net::UnixListener;

    let (model, mut win) = bar(cx);
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    model.update(cx, |m, _| m.launcher_client = LauncherClient::with_socket(socket));
    let opens = |press: &mut dyn FnMut()| {
        press();
        let (mut stream, _) = listener.accept().unwrap();
        let line = read_request_line(&mut stream, MAX_SHELL_REQUEST_BYTES).unwrap();
        let Request::Launch { desktop, args, .. } = serde_json::from_slice(&line).unwrap() else {
            panic!("Expected a launch");
        };
        assert_eq!(
            (desktop.as_str(), &args[..]),
            (SOFTWARE_DESKTOP, &["crowbar-packages://updates".to_owned()][..])
        );
        write_json_line(&mut stream, &Reply::Accepted(Done {})).unwrap();
    };
    assert!(
        resized(&mut win, 1280.)
            .find(Role::Button, "Updates, 0 ready")
            .is_none()
    );
    updates(&model, 1, cx);
    let report = resized(&mut win, 1280.);
    assert!(report.find(Role::Button, "Updates, 1 ready").is_some());
    opens(&mut || press(&mut win, &report, "Updates, "));
    let icon = report.find(Role::Button, "Updates, 1 ready").unwrap();
    let position = icon.center_logical(win.update(|w, _| w.scale_factor())).unwrap();
    win.simulate_event(MouseDownEvent {
        position,
        click_count: 2,
        ..Default::default()
    });
    win.simulate_event(MouseUpEvent {
        position,
        click_count: 2,
        ..Default::default()
    });

    updates(&model, 28, cx);
    model.update(cx, |m, cx| m.timer.toggle(cx.background_executor().now()));
    let report = resized(&mut win, 213.);
    assert!(report.find(Role::Button, "Updates, 28 ready").is_none());
    let mut menu = open_menu(&model, &mut win, cx, 213.);
    menu.simulate_keystrokes("end shift-tab shift-tab");
    focused(&mut menu, "Updates, 28 ready");
    opens(&mut || menu.simulate_keystrokes("enter"));
    listener.set_nonblocking(true).unwrap();
    assert!(listener.accept().is_err());
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));

    let mut menu = open_menu(&model, &mut win, cx, 213.);
    updates(&model, 0, cx);
    menu.run_until_parked();
    let report = assert_window_tree(&mut menu);
    assert!(report.controls.iter().all(|c| !c.name.starts_with("Updates")));
    let report = resized(&mut win, 1280.);
    assert!(report.controls.iter().all(|c| !c.name.starts_with("Updates")));
}

fn press(win: &mut VisualTestContext, report: &TreeReport, name: &str) {
    let scale = win.update(|w, _| w.scale_factor());
    let control = report
        .controls
        .iter()
        .find(|control| control.name.starts_with(name))
        .unwrap_or_else(|| panic!("Missing {name}"));
    win.simulate_click(control.center_logical(scale).unwrap(), Default::default());
    win.run_until_parked();
}
