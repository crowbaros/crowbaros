// SPDX-License-Identifier: MIT

use super::{Dock, minimized, test_model};
use crate::{catalog::AppEntry, dock::MAX_PINS, launcher_client::LauncherClient, ui::DOCK_LAYER_HEIGHT};
use gpui::{Bounds, DevicePixels, DisplayId, Entity, Role, TestAppContext, VisualTestContext, point, px, size};

fn display(cx: &mut TestAppContext, width: i32) {
    cx.simulate_display_geometry_change(
        DisplayId::new(1),
        Bounds::new(point(px(0.), px(0.)), size(px(width as f32), px(400.))),
        Some(size(DevicePixels(width), DevicePixels(400))),
    );
}

fn crowded(cx: &mut TestAppContext, apps: usize, minimized_count: usize) -> (Entity<Dock>, &mut VisualTestContext) {
    with_display(cx, apps, minimized_count, 213)
}

fn with_display(
    cx: &mut TestAppContext,
    apps: usize,
    minimized_count: usize,
    width: i32,
) -> (Entity<Dock>, &mut VisualTestContext) {
    display(cx, width);
    let model = test_model(LauncherClient::default(), cx);
    model.update(cx, |m, _| {
        m.apps = (0..apps)
            .map(|i| AppEntry {
                id: format!("app-{i}.desktop"),
                name: format!("App {i}"),
                description: String::new(),
                path: Default::default(),
                wm_class: String::new(),
                keywords: String::new(),
                icon_name: String::new(),
                actions: Vec::new(),
            })
            .collect();
        m.dock = crate::dock::Dock::with_pins(m.apps.iter().map(|a| a.id.clone()).collect());
        m.snapshot.clients = (0..minimized_count)
            .map(|i| {
                let mut c = minimized(&format!("0x{i:x}"));
                c.title = format!("Document {i}");
                c
            })
            .collect();
        crate::model::reconcile_dock(m);
    });
    let layer = super::super::dock_layer_width(apps, minimized_count, Some(width as f32));
    let (dock, win) = cx.add_window_view(|_, _| Dock {
        drawn: true,
        ..Dock::new(model, layer)
    });
    win.simulate_resize(size(px(layer), px(DOCK_LAYER_HEIGHT)));
    win.run_until_parked();
    (dock, win)
}

#[test]
fn a_full_dock_with_a_minimized_shelf_fits_between_the_display_margins() {
    use super::super::DockFit;
    for (apps, minimized) in [
        (4, 7),
        (MAX_PINS, 0),
        (MAX_PINS, 6),
        (MAX_PINS + 8, 1),
        (4, 93),
        (34, 893),
    ] {
        for width in [213., 232., 256., 320., 426., 640., 800., 1024., 1280., 1920.] {
            let fit = DockFit::new(apps, minimized, Some(width));
            let pill = fit.pill_width();
            assert!(
                pill <= width - 16.,
                "{apps} apps and {minimized} minimized windows take {pill} of {width}"
            );
            assert!(fit.slot >= 20. && fit.icon() >= 14.);
        }
    }
}

#[gpui::test]
fn applications_and_the_count_are_reachable_with_seven_minimized_windows(cx: &mut TestAppContext) {
    use super::super::Target;
    let (dock, win) = crowded(cx, 4, 7);
    for (x, target) in [(24., Target::Applications), (189., Target::Overflow)] {
        win.simulate_mouse_move(point(px(x), px(DOCK_LAYER_HEIGHT - 25.)), None, Default::default());
        win.run_until_parked();
        win.update(|_, cx| {
            let hover = dock.read(cx).hovered.as_ref();
            assert_eq!(hover.map(|h| &h.target), Some(&target), "x={x}");
        });
    }
}

#[gpui::test]
fn every_pin_is_reachable_without_a_wheel(cx: &mut TestAppContext) {
    let (_, win) = crowded(cx, MAX_PINS, 0);
    let mut visited = Vec::new();
    for _ in 0..MAX_PINS {
        let report = crowbar_ui::assert_window_tree(win);
        let mut xs = Vec::new();
        for control in &report.controls {
            let b = control.bounds.unwrap();
            let scale = win.update(|w, _| f64::from(w.scale_factor()));
            assert!(
                !control.hidden && b.x0 / scale >= 8. && b.x1 / scale <= 205.,
                "{control:?}"
            );
            assert!((b.x1 - b.x0) / scale >= 20., "{control:?}");
            xs.push((b.x0, b.x1));
            if let Some(n) = control.name.strip_prefix("App ") {
                let i = n.parse::<usize>().unwrap();
                if !visited.contains(&i) {
                    visited.push(i);
                }
            }
        }
        xs.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert!(xs.windows(2).all(|p| p[0].1 < p[1].0));
        let next = report.find(Role::Button, "Next dock items").unwrap();
        if next.disabled {
            break;
        }
        let point = next.center_logical(win.update(|w, _| w.scale_factor())).unwrap();
        win.simulate_click(point, Default::default());
        win.run_until_parked();
    }
    assert_eq!(visited, (0..MAX_PINS).collect::<Vec<_>>());
}

#[gpui::test]
fn a_late_resize_for_a_closed_window_does_not_leave_the_dock_off_center(cx: &mut TestAppContext) {
    let (dock, win) = with_display(cx, 4, 7, 1280);
    let remaining = super::super::dock_layer_width(4, 1, Some(1280.));
    let empty = super::super::dock_layer_width(4, 0, Some(1280.));
    win.update(|_, cx| {
        dock.read(cx).model.clone().update(cx, |m, _| {
            m.snapshot.clients.clear();
            crate::model::reconcile_dock(m);
        });
        cx.refresh_windows();
    });
    win.run_until_parked();
    assert_eq!(win.update(|w, _| w.bounds().size.width), px(empty));
    win.simulate_resize(size(px(remaining), px(DOCK_LAYER_HEIGHT)));
    win.run_until_parked();
    assert_eq!(win.update(|w, _| w.bounds().size.width), px(empty));
}

fn button(win: &mut VisualTestContext, name: &str) -> gpui::Point<gpui::Pixels> {
    crowbar_ui::assert_window_tree(win)
        .find(Role::Button, name)
        .unwrap_or_else(|| panic!("Missing {name}"))
        .center_logical(win.update(|w, _| w.scale_factor()))
        .unwrap()
}

fn page(win: &mut VisualTestContext, name: &str) {
    let position = button(win, name);
    win.simulate_click(position, Default::default());
    win.run_until_parked();
}

#[gpui::test]
fn the_last_partial_page_leads_back_to_the_same_minimized_windows(cx: &mut TestAppContext) {
    let (_, win) = crowded(cx, 4, 7);
    let next = "Next dock items";
    let previous = "Previous dock items";
    let count = button(win, "2 more minimized");
    let first = button(win, "App 0");
    page(win, next);
    let document = "Restore Document 0 · Workspace 1";
    let pos = button(win, document);
    assert_eq!(button(win, "2 more minimized"), count);
    page(win, next);
    assert_eq!(button(win, "2 more minimized"), count);
    assert!(button(win, "Restore Document 4 · Workspace 1").x < count.x);
    page(win, previous);
    assert_eq!(button(win, document), pos);
    page(win, previous);
    assert_eq!(button(win, "App 0"), first);
}

#[gpui::test]
fn the_wheel_moves_whole_dock_items_and_stops_at_both_ends(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollEvent};
    let (_, win) = crowded(cx, 4, 7);
    let first = button(win, "App 0");
    let over = button(win, "2 more minimized");
    let scroll = |win: &mut VisualTestContext, dx, dy, control| {
        win.simulate_event(ScrollEvent {
            position: first,
            delta: ScrollDelta::Lines(point(dx, dy)),
            modifiers: gpui::Modifiers {
                control,
                ..Default::default()
            },
            ..Default::default()
        });
        win.run_until_parked();
    };
    scroll(win, 0., -0.5, false);
    scroll(win, 0., -2., true);
    scroll(win, 0., -0.5, false);
    assert_eq!(button(win, "App 0"), first);
    scroll(win, 0., -0.5, false);
    assert_eq!(button(win, "App 1"), first);
    scroll(win, -1., 0., false);
    assert_eq!(button(win, "App 2"), first);
    scroll(win, 0., -100., false);
    assert!(button(win, "Restore Document 4 · Workspace 1").x < over.x);
    assert_eq!(button(win, "2 more minimized"), over);
    scroll(win, 100., 0., false);
    assert_eq!(button(win, "App 0"), first);
}

#[gpui::test]
fn a_dock_press_cannot_open_a_menu_after_scrolling_away_and_back(cx: &mut TestAppContext) {
    use gpui::{MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, ScrollDelta, ScrollEvent};
    let (dock, win) = crowded(cx, 4, 7);
    let position = button(win, "App 0");
    let button = MouseButton::Right;
    win.simulate_mouse_move(position, None, Default::default());
    win.update(|w, cx| {
        w.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                position,
                button,
                click_count: 1,
                modifiers: Default::default(),
                first_mouse: false,
            }),
            cx,
        );
        for step in [-1., 1.] {
            w.dispatch_event(
                PlatformInput::Scroll(ScrollEvent {
                    position,
                    delta: ScrollDelta::Lines(point(0., step)),
                    ..Default::default()
                }),
                cx,
            );
        }
        w.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                position,
                button,
                click_count: 1,
                modifiers: Default::default(),
            }),
            cx,
        );
    });
    win.run_until_parked();
    win.update(|_, cx| assert!(dock.read(cx).model.read(cx).active_popover.is_none()));
    win.simulate_mouse_down(position, button, Default::default());
    win.simulate_mouse_up(position, button, Default::default());
    win.run_until_parked();
    win.update(|_, cx| {
        assert_eq!(
            dock.read(cx).model.read(cx).dock_menu_for,
            Some(crate::dock::Target::App("app-0.desktop".into()))
        );
    });
}

#[gpui::test]
fn the_menu_and_the_dock_keep_the_same_window_in_view_when_the_display_changes(cx: &mut TestAppContext) {
    use crate::dock::Target;
    use gpui::MouseButton;
    cx.update(crate::ui::bind_keys);
    let (dock, win) = crowded(cx, 4, 7);
    let model = win.update(|_, cx| dock.read(cx).model.clone());
    page(win, "Next dock items");
    page(win, "Next dock items");
    let label = "Restore Document 4 · Workspace 1";
    let position = button(win, label);
    win.simulate_mouse_move(position, None, Default::default());
    win.run_until_parked();
    let target = Target::Window("0x4".into());
    win.update(|w, cx| {
        let hover = dock.read(cx).hovered.as_ref().unwrap();
        assert_eq!(hover.target, target);
        assert!((position.x - w.viewport_size().width / 2. - px(hover.offset)).abs() <= px(1.));
    });
    win.simulate_mouse_down(position, MouseButton::Right, Default::default());
    win.simulate_mouse_up(position, MouseButton::Right, Default::default());
    win.run_until_parked();
    let mut menu = super::open_menu_window(&model, win);
    menu.simulate_keystrokes("down");
    for width in [213, 320, 1280, 213] {
        display(win, width);
        let layer = super::super::dock_layer_width(4, 7, Some(width as f32));
        win.simulate_resize(size(px(layer), px(DOCK_LAYER_HEIGHT)));
        menu.simulate_resize(size(px(width as f32), px(200.)));
        win.run_until_parked();
        let icon = button(win, label);
        assert!(icon.x >= px(18.) && icon.x <= px(layer - 18.));
        assert_eq!(
            model.read_with(win, |m, _| m.dock_menu_for.clone()),
            Some(target.clone())
        );
        let report = crowbar_ui::assert_window_tree(&mut menu);
        assert!(report.find(Role::Heading, "Document 4 · Workspace 1").is_some());
        super::assert_focused(&mut menu, "Close");
    }
    menu.simulate_keystrokes("escape");
    win.run_until_parked();
    assert_eq!(button(win, label), position);
    model.read_with(win, |m, _| {
        assert!(m.dock_menu_for.is_none());
        assert_eq!(m.snapshot.clients.len(), 7);
    });
}

#[gpui::test]
fn moving_a_pin_on_a_later_page_reorders_its_actual_slot(cx: &mut TestAppContext) {
    use gpui::MouseButton;
    let (dock, win) = crowded(cx, MAX_PINS, 0);
    page(win, "Next dock items");
    let start = button(win, "App 5");
    let end = button(win, "App 7");
    win.simulate_mouse_move(start, None, Default::default());
    win.simulate_mouse_down(start, MouseButton::Left, Default::default());
    win.simulate_mouse_move(start + point(px(5.), px(0.)), MouseButton::Left, Default::default());
    win.simulate_mouse_move(end, MouseButton::Left, Default::default());
    win.simulate_mouse_up(end, MouseButton::Left, Default::default());
    win.run_until_parked();
    win.update(|_, cx| {
        let pins = &dock.read(cx).model.read(cx).dock.pins;
        assert_eq!(pins[0], "app-0.desktop");
        assert_eq!(&pins[5..8], &["app-6.desktop", "app-7.desktop", "app-5.desktop"]);
    });
    assert_eq!(button(win, "App 5"), end);
}

#[test]
fn the_minimized_count_has_room_for_its_digits_in_the_desktop_font() {
    use gpui::{FontWeight, TestDispatcher, TextRun, font};
    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    for (apps, count, width) in [(4, 2, 213), (4, 88, 213), (4, 888, 213), (2, 88, 213), (4, 88, 1280)] {
        let (dock, win) = with_display(&mut cx, apps, count + crate::dock::MAX_SHELF_ICONS, width);
        let name = format!("{count} more minimized");
        let report = crowbar_ui::assert_window_tree(win);
        let bounds = report.find(Role::Button, &name).unwrap().bounds.unwrap();
        let (needed, scale) = win.update(|w, _| {
            let mut face = font(crowbar_ui::FONT_UI);
            face.weight = FontWeight::SEMIBOLD;
            let label = format!("+{count}");
            let run = TextRun {
                font: face,
                len: label.len(),
                ..Default::default()
            };
            let line = w.text_system().shape_line(label.into(), px(11.5), &[run], None);
            (f64::from(f32::from(line.width())), f64::from(w.scale_factor()))
        });
        let available = (bounds.x1 - bounds.x0) / scale - 2.;
        assert!(needed <= available, "+{count} needs {needed}, has {available}");
        assert!(bounds.x1 / scale <= f64::from(width - 8));
        let position = button(win, &name);
        win.simulate_mouse_move(position, None, Default::default());
        win.run_until_parked();
        win.update(|w, cx| {
            let hover = dock.read(cx).hovered.as_ref().unwrap();
            assert_eq!(hover.target, crate::dock::Target::Overflow);
            assert!((position.x - w.viewport_size().width / 2. - px(hover.offset)).abs() <= px(1.));
        });
    }
}

#[gpui::test]
fn the_dock_uses_a_whole_row_when_the_fractional_scale_leaves_room(cx: &mut TestAppContext) {
    let (_, win) = crowded(cx, 4, 7);
    win.simulate_display_geometry_change(
        DisplayId::new(1),
        Bounds::new(point(px(0.), px(0.)), size(px(213.), px(133.))),
        Some(size(DevicePixels(640), DevicePixels(400))),
    );
    for (scale, width, paged) in [
        (3., 213., true),
        (2.25, 284., false),
        (2.75, 232., true),
        (2.25, 284., false),
    ] {
        win.simulate_scale_factor_change(scale);
        win.run_until_parked();
        let frame = win.update(|w, _| w.bounds().size);
        assert_eq!(frame.width, px(width), "{scale}");
        win.simulate_resize(frame);
        win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(win);
        assert_eq!(tree.find(Role::Button, "Next dock items").is_some(), paged);
        assert!(tree.find(Role::Button, "Applications").is_some());
        assert!(tree.find(Role::Button, "2 more minimized").is_some());
        if !paged {
            assert!(tree.find(Role::Button, "Restore Document 4 · Workspace 1").is_some());
        }
    }
}

#[gpui::test]
fn a_double_click_restores_only_the_window_that_was_under_the_pointer(cx: &mut TestAppContext) {
    shelf_clicks(cx, 7, 4, "Restore Document 5 · Workspace 1", None);
}

#[gpui::test]
fn a_double_click_cannot_activate_the_app_that_moves_under_a_restored_window(cx: &mut TestAppContext) {
    shelf_clicks(cx, 5, 0, "App 3", None);
}

#[gpui::test]
fn a_double_click_cannot_reach_an_app_when_the_dock_recenters(cx: &mut TestAppContext) {
    shelf_clicks(cx, 5, 0, "App 3", Some((330., 330.)));
}

#[gpui::test]
fn a_double_click_cannot_reach_the_next_window_when_the_dock_recenters(cx: &mut TestAppContext) {
    shelf_clicks(cx, 5, 0, "Restore Document 1 · Workspace 1", Some((354., 354.)));
}

#[gpui::test]
fn moving_to_another_window_can_repeat_the_local_position_after_recentering(cx: &mut TestAppContext) {
    shelf_clicks(cx, 5, 0, "Restore Document 1 · Workspace 1", Some((342.5, 362.5)));
}

fn shelf_clicks(cx: &mut TestAppContext, count: usize, index: usize, replacement: &str, screen_x: Option<(f32, f32)>) {
    use crate::compositor::{
        Compositor, CompositorClient,
        test_support::{exchange_versions, framed, read_frame},
    };
    use gpui::{MouseButton, MouseDownEvent, MouseUpEvent};
    use std::{
        io::{Read, Write},
        os::unix::net::UnixStream,
        sync::Arc,
        time::Duration,
    };
    let (dock, win) = with_display(cx, 4, count, if screen_x.is_some() { 640 } else { 213 });
    let model = win.update(|_, cx| dock.read(cx).model.clone());
    let (ours, mut peer) = UnixStream::pair().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let compositor = Compositor::new(ours, None).unwrap();
    exchange_versions(&mut peer);
    model.update(win, |m, _| {
        m.compositor = CompositorClient::from_adapter(Arc::new(compositor));
        m.snapshot.clients[1].class = "app-3".into();
    });
    if screen_x.is_none() {
        page(win, "Next dock items");
        if count == 7 {
            page(win, "Next dock items");
        }
    }
    let mut position = button(win, &format!("Restore Document {index} · Workspace 1"));
    let before = win.update(|w, _| w.viewport_size().width);
    if let Some((x, _)) = screen_x {
        position.x = px(x - 320.) + before * 0.5;
    }
    win.simulate_mouse_move(position, None, Default::default());
    win.simulate_click(position, Default::default());
    let request: serde_json::Value = serde_json::from_str(&read_frame(&mut peer)).unwrap();
    assert_eq!(
        request,
        serde_json::json!({"op":"focus_window","id":format!("0x{index:x}")})
    );
    peer.write_all(&framed(r#"{"reply":"ok"}"#)).unwrap();
    win.update(|_, cx| {
        model.update(cx, |m, _| {
            m.snapshot.clients[index].minimized = false;
            crate::model::reconcile_dock(m);
        });
        cx.refresh_windows();
    });
    win.run_until_parked();
    let moved = screen_x.is_some_and(|(start, end)| (start - end).abs() > f32::EPSILON);
    let click_count = if let Some((_, end)) = screen_x {
        let after = win.update(|w, _| w.bounds().size);
        assert_eq!(before - after.width, px(40.));
        win.simulate_resize(after);
        win.run_until_parked();
        let previous = position.x;
        position.x = px(end - 320.) + after.width * 0.5;
        win.simulate_mouse_move(position, None, Default::default());
        if moved {
            assert_eq!(position.x, previous);
            2
        } else {
            1
        }
    } else {
        2
    };
    win.executor().advance_clock(Duration::from_millis(200));
    let scale = win.update(|w, _| f64::from(w.scale_factor()));
    let tree = crowbar_ui::assert_window_tree(win);
    let bounds = tree.find(Role::Button, replacement).unwrap().bounds.unwrap();
    let x = f64::from(f32::from(position.x)) * scale;
    assert!(bounds.x0 <= x && x < bounds.x1, "{x} {bounds:?}");
    win.simulate_event(MouseDownEvent {
        position,
        button: MouseButton::Left,
        modifiers: Default::default(),
        click_count,
        first_mouse: false,
    });
    win.simulate_event(MouseUpEvent {
        position,
        button: MouseButton::Left,
        modifiers: Default::default(),
        click_count,
    });
    win.run_until_parked();
    if screen_x.is_some() && !moved {
        peer.set_nonblocking(true).unwrap();
        assert_eq!(
            peer.read(&mut [0; 4]).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        peer.set_nonblocking(false).unwrap();
        if replacement == "App 3" {
            win.executor().advance_clock(Duration::from_millis(401));
        } else {
            position.x += px(10.);
        }
        win.simulate_click(position, Default::default());
        win.run_until_parked();
    }
    if screen_x.is_some() {
        let fresh: serde_json::Value = serde_json::from_str(&read_frame(&mut peer)).unwrap();
        assert_eq!(fresh, serde_json::json!({"op":"focus_window","id":"0x1"}));
        peer.write_all(&framed(r#"{"reply":"ok"}"#)).unwrap();
    }
    model.update(win, |m, _| m.compositor = CompositorClient::disconnected());
    assert_eq!(peer.read(&mut [0; 4]).unwrap(), 0, "unexpected second request");
}

#[gpui::test]
fn a_lost_menu_window_releases_its_dock_target(cx: &mut TestAppContext) {
    let (model, mut menu) = super::shelf_menu(cx);
    assert!(model.read_with(cx, |m, _| m.dock_menu_for.is_some()));
    menu.update(|window, _| window.remove_window());
    cx.run_until_parked();
    cx.update(|cx| crate::model::close_active_popover(&model, cx));
    model.read_with(cx, |m, _| {
        assert!(m.active_popover.is_none());
        assert!(m.dock_menu_for.is_none());
    });
}

#[test]
fn adding_a_window_does_not_enlarge_the_icons_as_paging_starts() {
    use super::super::DockFit;
    let before = DockFit::new(4, 3, Some(213.));
    let after = DockFit::new(4, 4, Some(213.));
    assert!(!before.paged() && after.paged());
    assert!(before.icon() >= after.icon());
}

#[gpui::test]
fn a_menu_uses_the_dock_width_at_a_fractional_paging_boundary(cx: &mut TestAppContext) {
    use gpui::MouseButton;
    cx.update(crate::ui::bind_keys);
    let (dock, win) = with_display(cx, 15, 0, 377);
    let model = win.update(|_, cx| dock.read(cx).model.clone());
    win.simulate_display_geometry_change(
        DisplayId::new(1),
        Bounds::new(point(px(0.), px(0.)), size(px(330.), px(250.))),
        Some(size(DevicePixels(661), DevicePixels(500))),
    );
    win.simulate_scale_factor_change(1.75);
    win.simulate_resize(size(px(377.), px(DOCK_LAYER_HEIGHT)));
    win.run_until_parked();
    assert!(
        crowbar_ui::assert_window_tree(win)
            .find(Role::Button, "Next dock items")
            .is_some()
    );
    let icon = button(win, "App 6");
    win.simulate_mouse_down(icon, MouseButton::Right, Default::default());
    win.simulate_mouse_up(icon, MouseButton::Right, Default::default());
    win.run_until_parked();
    let mut menu = super::open_menu_window(&model, win);
    menu.simulate_scale_factor_change(1.75);
    menu.simulate_resize(size(px(378.), px(286.)));
    menu.run_until_parked();
    let panel = menu.debug_bounds("Dock menu panel").unwrap();
    let icon_offset = icon.x - win.update(|w, _| w.viewport_size().width) / 2.;
    let menu_offset = panel.center().x - menu.update(|w, _| w.viewport_size().width) / 2.;
    assert!(
        (menu_offset - icon_offset).abs() <= px(1.),
        "{menu_offset:?} {icon_offset:?}"
    );
}

#[gpui::test]
fn a_late_resize_cancels_a_press_even_when_the_dock_returns_to_the_same_width(cx: &mut TestAppContext) {
    use gpui::MouseButton;
    let (dock, win) = with_display(cx, 4, 0, 1280);
    let position = button(win, "App 0");
    let initial = win.update(|w, _| w.viewport_size());
    let stale = super::super::dock_layer_width(4, 1, Some(1280.));
    win.simulate_mouse_move(position, None, Default::default());
    win.simulate_mouse_down(position, MouseButton::Right, Default::default());
    win.simulate_resize(size(px(stale), initial.height));
    win.run_until_parked();
    win.simulate_resize(initial);
    win.run_until_parked();
    win.simulate_mouse_up(position, MouseButton::Right, Default::default());
    win.run_until_parked();
    win.update(|_, cx| assert!(dock.read(cx).model.read(cx).active_popover.is_none()));
    win.simulate_mouse_down(position, MouseButton::Right, Default::default());
    win.simulate_mouse_up(position, MouseButton::Right, Default::default());
    win.run_until_parked();
    win.update(|_, cx| {
        assert_eq!(
            dock.read(cx).model.read(cx).dock_menu_for,
            Some(crate::dock::Target::App("app-0.desktop".into()))
        );
    });
}

#[gpui::test]
fn the_input_region_leaves_the_label_strip_to_the_window_above_the_dock(cx: &mut TestAppContext) {
    use crate::ui::DOCK_HEIGHT;
    let (dock, win) = with_display(cx, 4, 7, 1280);
    for (width, scale) in [(1280, 1.), (213, 3.), (284, 2.25), (1280, 1.)] {
        win.simulate_display_geometry_change(
            DisplayId::new(1),
            Bounds::new(point(px(0.), px(0.)), size(px(width as f32), px(400.))),
            Some(size(
                DevicePixels(if width == 1280 { 1280 } else { 640 }),
                DevicePixels(400),
            )),
        );
        win.simulate_scale_factor_change(scale);
        let layer = super::super::dock_layer_width(4, 7, Some(width as f32));
        win.simulate_resize(size(px(layer), px(DOCK_LAYER_HEIGHT)));
        win.run_until_parked();
        let position = button(win, "2 more minimized");
        win.simulate_mouse_move(position, None, Default::default());
        win.run_until_parked();
        win.update(gpui::Window::simulate_next_frame);
        win.run_until_parked();
        let region = win.update(|w, cx| {
            let dock = dock.read(cx);
            assert!(dock.hovered.is_some());
            dock.input_region
                .unwrap_or_else(|| Bounds::new(point(px(0.), px(0.)), w.viewport_size()))
        });
        let top = px(DOCK_LAYER_HEIGHT - DOCK_HEIGHT);
        assert!(!region.contains(&point(position.x, top - px(1.))));
        assert_eq!(region.origin, point(px(0.), top));
        assert_eq!(region.size, size(px(layer), px(DOCK_HEIGHT)));
        for control in crowbar_ui::assert_window_tree(win).controls {
            let b = control.bounds.unwrap();
            assert!(b.y0 >= f64::from(f32::from(top) * scale));
            assert!(b.y1 <= f64::from(DOCK_LAYER_HEIGHT * scale));
            assert!(b.x0 >= 0. && b.x1 <= f64::from(layer * scale));
        }
        win.simulate_event(gpui::MouseExitEvent {
            position,
            ..Default::default()
        });
        win.run_until_parked();
        win.update(|_, cx| assert!(dock.read(cx).hovered.is_none()));
    }
}

#[gpui::test]
fn the_dock_waits_for_the_first_frame_before_committing_its_input_region(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let (dock, win) = cx.add_window_view(|_, _| Dock::new(model, crate::ui::DOCK_WIDTH));
    win.run_until_parked();
    win.update(|_, cx| assert!(dock.read(cx).input_region.is_none()));
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    win.update(|_, cx| {
        assert!(dock.read(cx).drawn);
        assert!(dock.read(cx).input_region.is_none());
    });
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    win.update(|_, cx| assert!(dock.read(cx).input_region.is_some()));
}

#[gpui::test]
fn the_dock_and_what_it_reserves_follow_the_density_and_keep_pointer_targets(cx: &mut TestAppContext) {
    use super::super::DockFit;
    use crowbar_theme::style::{Density, Size};

    let (dock, win) = with_display(cx, 4, 0, 1280);
    let model = win.update(|_, cx| dock.read(cx).model.clone());
    for (density, size, gap, icon) in [
        (Density::Comfortable, Size::Inherit, 4., 20.),
        (Density::Compact, Size::Inherit, 2., 16.),
        (Density::Spacious, Size::Inherit, 6., 26.),
        (Density::Spacious, Size::Small, 6., 16.),
        (Density::Compact, Size::Large, 2., 26.),
    ] {
        let fit = model.update(win, |m, cx| {
            let mut catalog = crate::theme_catalog::fallback(true, None).saved.catalog;
            catalog.active.visuals.density = density;
            catalog.active.visuals.bar_and_dock = size;
            m.themes = Some(catalog);
            cx.refresh_windows();
            DockFit::for_model(m, &[], Some(1280.), None)
        });
        assert_eq!((fit.gap, fit.icon()), (gap, icon));
        win.run_until_parked();
        let bounds = win.update(|w, _| w.bounds().size);
        win.simulate_resize(bounds);
        win.run_until_parked();
        let launcher = button(win, "Applications");
        let app = button(win, "App 0");
        assert_eq!(app.x - launcher.x, px(icon + 16. + gap));
        assert_eq!(launcher.x, bounds.width / 2. + px(fit.app_offset(0)));
        assert_eq!(bounds.height, px(DOCK_LAYER_HEIGHT - 20. + icon));
        win.simulate_mouse_move(app, None, Default::default());
        win.run_until_parked();
        win.update(|_, cx| {
            assert_eq!(dock.read(cx).hovered.as_ref().unwrap().offset, fit.app_offset(1));
        });
    }
}

#[gpui::test]
fn what_the_dock_reserves_follows_a_density_that_leaves_its_layer_the_size_it_was(cx: &mut TestAppContext) {
    use crate::ui::dock_layer_height;
    use crowbar_theme::{style::Density, typography::TextSize};

    let (dock, win) = with_display(cx, 2, 0, 1280);
    let model = win.update(|_, cx| dock.read(cx).model.clone());
    let mut heights = Vec::new();
    for (density, pixels) in [(Density::Comfortable, 13), (Density::Compact, 16)] {
        let palette = model.update(win, |m, cx| {
            let mut catalog = crate::theme_catalog::fallback(true, None).saved.catalog;
            catalog.active.visuals.density = density;
            catalog.active.text_size = TextSize::new(pixels).unwrap();
            m.themes = Some(catalog);
            cx.refresh_windows();
            m.palette()
        });
        win.run_until_parked();
        let asked = win.update(|w, _| w.bounds().size);
        win.simulate_resize(asked);
        win.run_until_parked();
        heights.push(dock_layer_height(palette));
        assert_eq!(
            dock.read_with(win, |dock, _| dock.reserved),
            f32::from(palette.style.dock_height())
        );
    }
    assert!((heights[0] - heights[1]).abs() < 1., "{heights:?}");
}

#[gpui::test]
fn visual_density_keeps_a_crowded_dock_within_the_display(cx: &mut TestAppContext) {
    use super::super::DockFit;
    use crowbar_theme::style::{Density, Size};

    let (dock, win) = crowded(cx, MAX_PINS, 7);
    let model = win.update(|_, cx| dock.read(cx).model.clone());
    for density in [Density::Compact, Density::Comfortable, Density::Spacious] {
        model.update(win, |m, cx| {
            let mut catalog = crate::theme_catalog::fallback(true, None).saved.catalog;
            catalog.active.visuals.density = density;
            catalog.active.visuals.bar_and_dock = Size::Large;
            m.themes = Some(catalog);
            cx.refresh_windows();
            let entries =
                crate::dock::minimized_shelf_entries(&m.dock.pins, &m.apps, &m.dock.minimized_order, &m.snapshot);
            for width in [209., 213., 256., 320., 640., 1024., 1280.] {
                let fit = DockFit::for_model(m, &entries, Some(width), None);
                assert!(fit.pill_width() <= width - 16., "{density:?}, {width}");
                assert!(fit.slot >= 20. && fit.icon() >= 14. && fit.icon() <= fit.slot);
            }
        });
        win.run_until_parked();
        for name in ["Applications", "Next dock items", "2 more minimized"] {
            let position = button(win, name);
            assert!(position.x >= px(18.) && position.x <= px(195.));
        }
    }
}

#[gpui::test]
fn dock_material_and_frame_weight_leave_the_icons_and_input_strip_in_place(cx: &mut TestAppContext) {
    use crowbar_theme::style::Style;

    let (dock, win) = with_display(cx, 4, 0, 1280);
    let model = win.update(|_, cx| dock.read(cx).model.clone());
    let app = button(win, "App 0");
    win.update(gpui::Window::simulate_next_frame);
    win.run_until_parked();
    let initial = win.update(|_, cx| dock.read(cx).input_region.unwrap());
    for (style, radius, border) in [
        (Style::Sharp, 0., 2.),
        (Style::Soft, 14., 0.),
        (Style::Minimal, 4., 0.),
        (Style::Crowbar, 8., 1.),
    ] {
        model.update(win, |m, cx| {
            let mut catalog = crate::theme_catalog::fallback(true, None).saved.catalog;
            catalog.active.visuals.style = style;
            catalog.active.colors.canvas = 0;
            catalog.active.colors.text = 0xffffff;
            catalog.active.colors.muted = 0xeeeeee;
            catalog.active.colors.focus = 0xfdfdfd;
            m.themes = Some(catalog);
            cx.refresh_windows();
        });
        win.run_until_parked();
        assert_eq!(button(win, "App 0"), app);
        win.update(|w, cx| {
            assert_eq!(dock.read(cx).input_region, Some(initial));
            let scale = w.scale_factor();
            let quads = w.painted_quads();
            let pill = quads
                .iter()
                .find(|q| q.bounds.size.height == px(40.).scale(scale) && q.bounds.size.width > px(180.).scale(scale))
                .unwrap();
            let edges = quads.iter().filter(|q| q.bounds == pill.bounds);
            let corner = edges.clone().map(|q| q.corner_radii.top_left.0).fold(0., f32::max);
            assert_eq!(corner, radius * scale, "{style:?}");
            let outline = edges.filter(|q| q.border_color.a > 0.);
            let weight = if radius == 0. {
                outline
                    .map(|q| q.content_mask.bounds.size.width.0)
                    .reduce(f32::min)
                    .unwrap()
            } else {
                outline.map(|q| q.border_widths.left.0).fold(0., f32::max)
            };
            assert_eq!(weight, border * scale, "{style:?}");
            assert_eq!(pill.background.as_solid(), Some(gpui::rgb(0).into()));
        });
    }
}

#[gpui::test]
fn the_applications_button_opens_and_closes_the_grid(cx: &mut TestAppContext) {
    use crate::launcher::Launcher;

    let (dock, win) = crowded(cx, 4, 0);
    let model = win.update(|_, cx| dock.read(cx).model.clone());
    for open in [true, false] {
        page(win, "Applications");
        let grid = model.read_with(win, |m, _| m.popover::<Launcher>());
        assert_eq!(grid.is_some(), open);
        if let Some(grid) = grid {
            assert!(grid.read_with(win, |view, _| view.shows_applications()).unwrap());
        }
    }
}
