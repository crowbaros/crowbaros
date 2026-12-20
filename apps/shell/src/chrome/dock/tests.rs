// SPDX-License-Identifier: MIT
mod compact;
mod crowded;

use super::{Dock, DockFit, compositor};
use crate::{launcher_client::LauncherClient, tests::test_model, ui::DOCK_WIDTH};
use gpui::{TestAppContext, point, px};

fn minimized(address: &str) -> compositor::Client {
    compositor::Client {
        address: address.into(),
        title: "Studio Settings".into(),
        workspace: compositor::Workspace { id: 1 },
        minimized: true,
        ..Default::default()
    }
}

#[gpui::test]
fn the_dock_waits_for_motion_when_a_drawer_picker_exposes_it_under_the_pointer(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let pending = model.update(cx, |m, _| {
        let (key, _) = m.agent.attachment_intake_context();
        m.agent.track_intake(&key, crate::agent::DraftIntake::Reference)
    });
    let (_, win) = cx.add_window_view(|_, _| Dock {
        drawn: true,
        ..Dock::new(model.clone(), DOCK_WIDTH)
    });
    win.run_until_parked();
    let center = win.update(|w, _| {
        let size = w.viewport_size();
        point(
            size.width / 2. + px(DockFit::new(0, 0, None).app_offset(0)),
            size.height - px(24.),
        )
    });
    let move_to = |win: &mut gpui::VisualTestContext, position| {
        win.simulate_mouse_move(position, None, Default::default());
        win.run_until_parked();
        win.debug_bounds("dock-tip").is_some()
    };
    assert!(!move_to(win, center));
    assert!(!move_to(win, center));
    assert!(move_to(win, center + point(px(4.), px(0.))));
    assert!(!move_to(win, point(px(1.), px(1.))));
    drop(pending);
    assert!(move_to(win, center));
}

#[gpui::test]
fn a_restored_window_loses_its_dock_label_without_another_mouse_event(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    model.update(cx, |m, _| m.snapshot.clients.push(minimized("studio")));
    let (dock, win) = cx.add_window_view(|_, _| Dock {
        drawn: true,
        ..Dock::new(model.clone(), DOCK_WIDTH)
    });
    win.run_until_parked();
    let center = win.update(|w, _| {
        let size = w.viewport_size();
        point(
            size.width / 2. + px(DockFit::new(0, 1, None).shelf_offset(0)),
            size.height - px(24.),
        )
    });
    win.simulate_mouse_move(center, None, Default::default());
    win.run_until_parked();
    win.update(|_, cx| {
        assert!(dock.read(cx).hovered.is_some());
        model.update(cx, |m, _| m.snapshot.clients[0].minimized = false);
        cx.refresh_windows();
    });
    win.run_until_parked();
    win.update(|_, cx| assert!(dock.read(cx).hovered.is_none()));
}

#[gpui::test]
fn labels_follow_window_identity_and_position_even_when_titles_match(cx: &mut TestAppContext) {
    use super::{Hover, Target};
    let model = test_model(LauncherClient::default(), cx);
    let fit = DockFit::new(0, 2, None);
    let hover = Hover {
        target: Target::Window("second".into()),
        offset: fit.shelf_offset(1),
    };
    model.update(cx, |m, _| {
        m.snapshot.clients = vec![minimized("first"), minimized("second")];
        let shelf = |m: &crate::model::Model| crate::dock::minimized_shelf_entries(&[], &[], &[], &m.snapshot);
        let label = hover.label(m, &shelf(m), fit).unwrap();
        assert_eq!(label.title, "Studio Settings");
        assert_eq!(label.place.as_deref(), Some("Workspace 1"));
        m.snapshot.clients[1].title = "Project".into();
        assert_eq!(hover.label(m, &shelf(m), fit).unwrap().title, "Project");
        m.snapshot.clients.swap(0, 1);
        assert!(hover.label(m, &shelf(m), fit).is_none());
        m.snapshot.clients[1].title = "Project".into();
        m.snapshot.clients[0].address = "third".into();
        assert!(hover.label(m, &shelf(m), fit).is_none());
    });
}

#[gpui::test]
fn the_overflow_label_counts_only_windows_still_in_the_overflow(cx: &mut TestAppContext) {
    use super::{Hover, Target};
    let model = test_model(LauncherClient::default(), cx);
    let fit = DockFit::new(0, 7, None);
    let hover = Hover {
        target: Target::Overflow,
        offset: fit.shelf_offset(5),
    };
    model.update(cx, |m, _| {
        m.snapshot.clients = (0..7).map(|i| minimized(&i.to_string())).collect();
        let mut entries = crate::dock::minimized_shelf_entries(&[], &[], &[], &m.snapshot);
        assert_eq!(hover.label(m, &entries, fit).unwrap().title, "2 more minimized");
        entries.pop();
        assert_eq!(hover.label(m, &entries, fit).unwrap().title, "1 more minimized");
        entries.pop();
        assert!(hover.label(m, &entries, fit).is_none());
    });
}

fn shelf_menu(cx: &mut TestAppContext) -> (gpui::Entity<crate::model::Model>, gpui::VisualTestContext) {
    let model = test_model(LauncherClient::default(), cx);
    let entry = model.update(cx, |m, _| {
        m.snapshot.clients.push(minimized("studio"));
        crate::dock::minimized_shelf_entries(&[], &[], &[], &m.snapshot).remove(0)
    });
    cx.update(|cx| {
        crate::ui::bind_keys(cx);
        super::toggle_shelf_menu(model.clone(), entry.address, cx);
    });
    let win = open_menu_window(&model, cx);
    (model, win)
}

fn open_menu_window(model: &gpui::Entity<crate::model::Model>, cx: &mut TestAppContext) -> gpui::VisualTestContext {
    cx.run_until_parked();
    let handle = model.read_with(cx, |m, _| m.popover::<super::menu::DockMenu>().unwrap());
    let win = gpui::VisualTestContext::from_window(*handle, cx);
    win.simulate_resize(gpui::size(px(800.), px(640.)));
    win.run_until_parked();
    win
}

fn assert_focused(win: &mut gpui::VisualTestContext, label: &str) {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    let item = report
        .find(gpui::Role::Button, label)
        .unwrap_or_else(|| panic!("{label} was missing: {report:?}"));
    assert!(!item.hidden && item.bounds.is_some(), "{label}: {report:?}");
    assert_eq!(tree.focus, item.id, "{label}");
}

#[gpui::test]
fn a_minimized_window_offers_restore_first_and_escape_leaves_it_minimized(cx: &mut TestAppContext) {
    let (model, mut win) = shelf_menu(cx);
    let tree = crowbar_ui::capture_window_tree(&mut win).unwrap();
    assert!(
        tree.nodes.iter().any(
            |(_, node)| node.role() == gpui::Role::Heading && node.label() == Some("Studio Settings · Workspace 1")
        )
    );
    assert_focused(&mut win, "Restore");
    win.simulate_keystrokes("down");
    assert_focused(&mut win, "Close");
    win.simulate_keystrokes("tab");
    assert_focused(&mut win, "Restore");
    win.simulate_keystrokes("shift-tab");
    assert_focused(&mut win, "Close");
    win.simulate_keystrokes("escape");
    cx.run_until_parked();
    model.read_with(cx, |m, _| {
        assert!(m.active_popover.is_none());
        assert!(m.snapshot.clients[0].minimized);
    });
}

#[gpui::test]
fn a_shelf_menu_closes_when_its_window_is_restored_elsewhere(cx: &mut TestAppContext) {
    let (model, mut win) = shelf_menu(cx);
    win.update(|_, cx| {
        model.update(cx, |m, _| m.snapshot.clients[0].minimized = false);
        cx.refresh_windows();
    });
    win.run_until_parked();
    model.read_with(cx, |m, _| assert!(m.active_popover.is_none()));
}

fn open_app_menu(
    visible: bool,
    cx: &mut TestAppContext,
) -> (gpui::Entity<crate::model::Model>, gpui::VisualTestContext) {
    let model = test_model(LauncherClient::default(), cx);
    model.update(cx, |m, _| {
        m.apps = vec![crate::catalog::AppEntry {
            id: "foot.desktop".into(),
            name: "Terminal".into(),
            description: String::new(),
            path: Default::default(),
            wm_class: String::new(),
            keywords: String::new(),
            icon_name: String::new(),
            actions: Vec::new(),
        }];
        m.dock = crate::dock::Dock::with_pins(vec!["foot.desktop".into()]);
        m.snapshot.workspace = 1;
        if visible {
            let mut client = minimized("one");
            client.class = "foot".into();
            client.title = "Terminal".into();
            client.minimized = false;
            m.snapshot.clients.push(client.clone());
            m.snapshot.active = client;
        }
        crate::model::reconcile_dock(m);
    });
    cx.update(|cx| {
        crate::ui::bind_keys(cx);
        super::toggle_dock_menu(model.clone(), "foot.desktop".into(), cx);
    });
    let win = open_menu_window(&model, cx);
    (model, win)
}

#[gpui::test]
fn arrows_reach_window_actions_and_a_lost_action_cannot_take_over_enter(cx: &mut TestAppContext) {
    let (model, mut win) = open_app_menu(true, cx);
    assert_focused(&mut win, "Terminal · Current window");
    win.simulate_keystrokes("right");
    assert_focused(&mut win, "Minimize");
    win.simulate_keystrokes("left down");
    assert_focused(&mut win, "New Window");
    win.simulate_keystrokes("end");
    assert_focused(&mut win, "Quit");
    win.simulate_keystrokes("home tab");
    assert_focused(&mut win, "Minimize");
    win.update(|_, cx| {
        model.update(cx, |m, _| {
            m.snapshot.clients[0].minimized = true;
            m.snapshot.active = compositor::Client::default();
        });
        cx.refresh_windows();
    });
    win.run_until_parked();
    win.simulate_keystrokes("enter");
    assert!(model.read_with(cx, |m, _| m.active_popover.is_some()));
    win.simulate_keystrokes("down");
    assert_focused(&mut win, "Terminal · Minimized");
    win.simulate_keystrokes("enter");
    model.read_with(cx, |m, _| {
        assert!(m.active_popover.is_none());
        assert!(m.dock_menu_for.is_none());
    });
}

#[gpui::test]
fn a_pinned_idle_app_defaults_to_open_and_clicking_outside_preserves_the_pin(cx: &mut TestAppContext) {
    let (model, mut win) = open_app_menu(false, cx);
    assert_focused(&mut win, "Open Terminal");
    win.simulate_keystrokes("down");
    assert_focused(&mut win, "Remove from Dock");
    win.simulate_mouse_down(point(px(20.), px(20.)), gpui::MouseButton::Left, Default::default());
    model.read_with(cx, |m, _| {
        assert!(m.active_popover.is_none());
        assert!(m.dock.is_pinned("foot.desktop"));
    });
}

#[gpui::test]
fn overflow_scrolls_to_the_focused_window_and_survives_reordering(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    model.update(cx, |m, _| {
        m.snapshot.clients = (0..22)
            .map(|i| {
                let mut window = minimized(&i.to_string());
                window.title = format!("Document {i}");
                window
            })
            .collect();
    });
    cx.update(|cx| {
        crate::ui::bind_keys(cx);
        super::toggle_minimized_overflow(model.clone(), cx);
    });
    let mut win = open_menu_window(&model, cx);
    win.simulate_resize(gpui::size(px(620.), px(360.)));
    win.run_until_parked();
    assert_focused(&mut win, "Document 5 · Workspace 1");
    win.simulate_keystrokes("end");
    assert_focused(&mut win, "Document 21 · Workspace 1");
    win.simulate_keystrokes("right");
    assert_focused(&mut win, "Close Document 21 · Workspace 1");
    win.simulate_keystrokes("left");
    assert_focused(&mut win, "Document 21 · Workspace 1");
    win.update(|_, cx| {
        model.update(cx, |m, _| m.snapshot.clients.swap(5, 21));
        cx.refresh_windows();
    });
    win.run_until_parked();
    assert_focused(&mut win, "Document 21 · Workspace 1");
    win.simulate_keystrokes("down");
    assert_focused(&mut win, "Document 6 · Workspace 1");
    win.simulate_keystrokes("escape");
    model.read_with(cx, |m, _| assert!(m.active_popover.is_none()));
}

#[gpui::test]
fn a_long_app_menu_keeps_its_actions_in_reach_and_shows_complete_windows(cx: &mut TestAppContext) {
    let (model, mut win) = open_app_menu(true, cx);
    win.simulate_resize(gpui::size(px(620.), px(360.)));
    win.update(|_, cx| {
        model.update(cx, |m, _| {
            m.snapshot.active = compositor::Client::default();
            m.snapshot.clients = (0..20)
                .map(|i| {
                    let mut client = minimized(&format!("win-{i}"));
                    client.title = format!("Log {i}");
                    client.class = "foot".into();
                    client
                })
                .collect();
        });
        cx.refresh_windows();
    });
    win.run_until_parked();
    let report = crowbar_ui::assert_window_tree(&mut win);
    let first = report.find(gpui::Role::Button, "Log 0 · Minimized").unwrap();
    let row_height = first.bounds.unwrap().y1 - first.bounds.unwrap().y0;
    for action in ["New Window", "Remove from Dock", "Quit"] {
        let item = report.find(gpui::Role::Button, action).unwrap();
        assert!(!item.hidden && item.bounds.is_some(), "{action}");
    }
    let visible: Vec<_> = report
        .controls
        .iter()
        .filter(|item| !item.hidden && item.name.starts_with("Log "))
        .collect();
    assert!(visible.len() >= 3 && visible.len() < 20);
    for item in visible {
        let bounds = item.bounds.unwrap();
        assert!((bounds.y1 - bounds.y0 - row_height).abs() < 1.);
    }
    win.simulate_keystrokes("end");
    assert_focused(&mut win, "Quit");
    win.simulate_keystrokes("up up up");
    assert_focused(&mut win, "Log 19 · Minimized");
}

#[gpui::test]
fn a_shelf_menu_tracks_its_icon_as_other_windows_are_minimized(cx: &mut TestAppContext) {
    let (model, mut win) = shelf_menu(cx);
    let position = |win: &mut gpui::VisualTestContext| {
        let scale = win.update(|w, _| w.scale_factor());
        crowbar_ui::assert_window_tree(win)
            .find(gpui::Role::Button, "Restore")
            .unwrap()
            .center_logical(scale)
            .unwrap()
            .x
    };
    let before = position(&mut win);
    win.update(|_, cx| {
        model.update(cx, |m, _| m.snapshot.clients.push(minimized("editor")));
        cx.refresh_windows();
    });
    win.run_until_parked();
    assert_eq!(position(&mut win), before - px(20.));
    assert_focused(&mut win, "Restore");
}

#[gpui::test]
fn scrolling_moves_by_whole_windows_and_cannot_activate_a_hidden_choice(cx: &mut TestAppContext) {
    use gpui::{Role, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase};
    let model = test_model(LauncherClient::default(), cx);
    model.update(cx, |m, _| {
        m.snapshot.clients = (0..24)
            .map(|i| {
                let mut window = minimized(&i.to_string());
                window.title = format!("Document {i}");
                window
            })
            .collect();
    });
    cx.update(|cx| {
        crate::ui::bind_keys(cx);
        super::toggle_minimized_overflow(model.clone(), cx);
    });
    let mut win = open_menu_window(&model, cx);
    let top = |win: &mut gpui::VisualTestContext| {
        let report = crowbar_ui::assert_window_tree(win);
        let item = report
            .controls
            .iter()
            .find(|item| !item.hidden && item.role == Role::Button && item.name.starts_with("Document "))
            .unwrap();
        (
            item.name.clone(),
            item.center_logical(win.update(|w, _| w.scale_factor())).unwrap(),
        )
    };
    let (title, position) = top(&mut win);
    let scroll = |win: &mut gpui::VisualTestContext, delta, control| {
        win.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Lines(point(0., delta)),
            modifiers: gpui::Modifiers {
                control,
                ..Default::default()
            },
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        });
        win.run_until_parked();
    };
    scroll(&mut win, -0.5, false);
    assert_eq!(top(&mut win), (title.clone(), position));
    scroll(&mut win, -2., true);
    scroll(&mut win, -0.5, false);
    assert_eq!(top(&mut win), (title, position));
    scroll(&mut win, -1.5, false);
    assert_eq!(top(&mut win), ("Document 7 · Workspace 1".into(), position));
    win.simulate_keystrokes("enter");
    assert!(model.read_with(cx, |m, _| m.active_popover.is_some()));
    win.simulate_keystrokes("down");
    assert_focused(&mut win, "Document 7 · Workspace 1");
    win.simulate_keystrokes("home");
    assert_focused(&mut win, "Document 5 · Workspace 1");
    scroll(&mut win, -1., false);
    let last = crowbar_ui::assert_window_tree(&mut win)
        .controls
        .into_iter()
        .rev()
        .find(|item| !item.hidden && item.role == Role::Button && item.name.starts_with("Document "))
        .unwrap();
    win.simulate_keystrokes("up");
    assert_focused(&mut win, &last.name);
}

#[gpui::test]
fn mixed_workspaces_keep_window_rows_compact_and_name_each_secondary_action(cx: &mut TestAppContext) {
    let (model, mut win) = open_app_menu(true, cx);
    win.update(|_, cx| {
        model.update(cx, |m, _| {
            let mut other = minimized("second");
            other.title = "Plans".into();
            other.workspace.id = 2;
            other.class = "foot".into();
            m.snapshot.clients.push(other);
        });
        cx.refresh_windows();
    });
    win.run_until_parked();
    let report = crowbar_ui::assert_window_tree(&mut win);
    let height = |name| {
        let bounds = report.find(gpui::Role::Button, name).unwrap().bounds.unwrap();
        bounds.y1 - bounds.y0
    };
    assert_eq!(height("Plans · Workspace 2 · Minimized"), height("New Window"));
    win.simulate_keystrokes("right");
    assert_focused(&mut win, "Minimize Terminal · Current window");
    win.simulate_keystrokes("down");
    assert_focused(&mut win, "Plans · Workspace 2 · Minimized");
    win.update(|_, cx| {
        model.update(cx, |m, _| {
            m.snapshot.clients[1].minimized = false;
            m.snapshot.clients[1].title = "Terminal".into();
        });
        cx.refresh_windows();
    });
    win.run_until_parked();
    win.simulate_keystrokes("right");
    assert_focused(&mut win, "Minimize Terminal · Workspace 2");
}
