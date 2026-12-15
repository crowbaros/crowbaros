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
            })
            .collect();
        m.dock = crate::dock::Dock::with_pins(m.apps.iter().map(|a| a.id.clone()).collect());
        m.snapshot.clients = (0..minimized_count)
            .map(|i| {
                let mut c = minimized(&format!("window-{i}"));
                c.title = format!("Document {i}");
                c
            })
            .collect();
        crate::model::reconcile_dock(m);
    });
    let layer = super::super::dock_layer_width_with_shelf(
        apps,
        crate::dock::shelf_slot_count(minimized_count),
        Some(width as f32),
    );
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
    use super::super::{dock_fit_with_shelf, dock_pill_width_with_shelf};
    for (apps, shelf) in [(4, 6), (MAX_PINS, 0), (MAX_PINS, 6), (MAX_PINS + 8, 1)] {
        for width in [213., 232., 256., 320., 426., 640., 800., 1024., 1280., 1920.] {
            let fit = dock_fit_with_shelf(apps, shelf, Some(width));
            let pill = dock_pill_width_with_shelf(apps, shelf, fit);
            assert!(
                pill <= width - 16.,
                "{apps} apps and {shelf} shelf slots take {pill} of {width}"
            );
            assert!(fit.slot >= 20. && fit.icon() >= 11.);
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
    let remaining = super::super::dock_layer_width_with_shelf(4, 1, Some(1280.));
    let empty = super::super::dock_layer_width(4, Some(1280.));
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
        )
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
    let target = Target::Window("window-4".into());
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
        let layer = super::super::dock_layer_width_with_shelf(4, 6, Some(width as f32));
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
