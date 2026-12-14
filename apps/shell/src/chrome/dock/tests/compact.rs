// SPDX-License-Identifier: MIT

use super::{assert_focused, minimized, open_app_menu, open_menu_window, shelf_menu, test_model};
use crate::{
    launcher_client::LauncherClient,
    ui::{BAR_HEIGHT, DOCK_HEIGHT},
};
use gpui::{Role, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px, size};

fn resize(win: &mut VisualTestContext, width: f32, height: f32) {
    win.simulate_resize(size(px(width), px(height)));
    win.run_until_parked();
}

fn visible(win: &mut VisualTestContext) -> crowbar_ui::TreeReport {
    let (size, scale) = win.update(|w, _| (w.viewport_size(), f64::from(w.scale_factor())));
    let frame = win.debug_bounds("Dock menu panel").unwrap();
    assert!(
        frame.top() >= px(BAR_HEIGHT)
            && frame.bottom() <= size.height - px(DOCK_HEIGHT)
            && frame.left() >= px(4.)
            && frame.right() <= size.width - px(4.),
        "{frame:?} at {size:?}"
    );
    let report = crowbar_ui::assert_window_tree(win);
    for c in &report.controls {
        let b = c.bounds.unwrap_or_else(|| panic!("No bounds for {}", c.name));
        assert!(
            !c.hidden
                && b.x0 / scale >= f64::from(f32::from(frame.left()))
                && b.y0 / scale >= f64::from(f32::from(frame.top()))
                && b.x1 / scale <= f64::from(f32::from(frame.right()))
                && b.y1 / scale <= f64::from(f32::from(frame.bottom())),
            "{} {b:?} in {frame:?}",
            c.name
        );
        if c.role == Role::Button {
            assert!((b.y1 - b.y0) / scale >= 22., "{} {b:?}", c.name);
        }
    }
    report
}

#[gpui::test]
fn an_idle_pin_keeps_both_actions_between_the_bar_and_dock(cx: &mut TestAppContext) {
    let (model, mut win) = open_app_menu(false, cx);
    for (w, h) in [
        (213., 133.),
        (256., 160.),
        (320., 200.),
        (426., 266.),
        (640., 400.),
        (213., 133.),
    ] {
        resize(&mut win, w, h);
        let report = visible(&mut win);
        let open = report.find(Role::Button, "Open Terminal").unwrap().bounds.unwrap();
        let remove = report.find(Role::Button, "Remove from Dock").unwrap().bounds.unwrap();
        assert!(open.y1 <= remove.y0);
        assert_focused(&mut win, "Open Terminal");
    }
    win.simulate_keystrokes("down");
    assert_focused(&mut win, "Remove from Dock");
    win.simulate_keystrokes("escape");
    model.read_with(cx, |m, _| {
        assert!(m.dock.is_pinned("foot.desktop") && m.active_popover.is_none());
    });
}

#[gpui::test]
fn the_shortest_app_menu_scrolls_from_a_window_to_its_commands(cx: &mut TestAppContext) {
    let (model, mut win) = open_app_menu(true, cx);
    resize(&mut win, 213., 133.);
    let report = visible(&mut win);
    let choice = "Show window · Terminal · Current window";
    assert_focused(&mut win, choice);
    let at = report
        .find(Role::Button, choice)
        .unwrap()
        .center_logical(win.update(|w, _| w.scale_factor()))
        .unwrap();
    win.simulate_keystrokes("right");
    assert_focused(&mut win, "Minimize");
    win.simulate_mouse_move(at, None, Default::default());
    win.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Lines(point(0., -1.)),
        ..Default::default()
    });
    win.run_until_parked();
    let report = visible(&mut win);
    assert!(report.find(Role::Button, "New Window").is_some());
    assert!(report.find(Role::Button, "Minimize").is_none());
    win.simulate_keystrokes("enter");
    assert!(model.read_with(cx, |m, _| m.active_popover.is_some()
        && !m.snapshot.clients[0].minimized));
    win.simulate_keystrokes("down");
    assert_focused(&mut win, "New Window");
    for (key, label) in [
        ("down", "Remove from Dock"),
        ("down", "Quit"),
        ("tab", choice),
        ("tab", "Minimize"),
        ("end", "Quit"),
    ] {
        win.simulate_keystrokes(key);
        visible(&mut win);
        assert_focused(&mut win, label);
    }
    for (w, h) in [(320., 200.), (426., 266.), (640., 400.), (213., 133.)] {
        resize(&mut win, w, h);
        visible(&mut win);
        assert_focused(&mut win, "Quit");
    }
    win.simulate_keystrokes("home");
    assert_focused(&mut win, choice);
}

#[gpui::test]
fn a_small_shelf_menu_names_the_window_and_keeps_close_reachable(cx: &mut TestAppContext) {
    let (model, mut win) = shelf_menu(cx);
    resize(&mut win, 213., 133.);
    let report = visible(&mut win);
    assert!(
        report
            .controls
            .iter()
            .any(|c| c.role == Role::Heading && c.name.contains("Studio Settings") && c.name.contains("Workspace 1"))
    );
    assert_focused(&mut win, "Restore");
    win.simulate_keystrokes("down");
    visible(&mut win);
    assert_focused(&mut win, "Close");
    win.simulate_keystrokes("escape");
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none() && m.snapshot.clients[0].minimized));
}

fn documents(count: usize, cx: &mut TestAppContext) -> (gpui::Entity<crate::model::Model>, VisualTestContext) {
    let model = test_model(LauncherClient::default(), cx);
    model.update(cx, |m, _| {
        m.snapshot.clients = (0..count)
            .map(|i| {
                let mut c = minimized(&i.to_string());
                c.title = format!("Document {i}");
                c
            })
            .collect();
    });
    cx.update(|cx| {
        crate::ui::bind_keys(cx);
        super::super::toggle_minimized_overflow(model.clone(), cx);
    });
    let win = open_menu_window(&model, cx);
    (model, win)
}

#[gpui::test]
fn a_minimized_window_and_its_own_close_action_stay_together_while_resizing(cx: &mut TestAppContext) {
    let (_, mut win) = documents(16, cx);
    win.simulate_keystrokes("end right");
    for (w, h) in [(213., 133.), (256., 160.), (320., 200.), (640., 400.), (213., 133.)] {
        resize(&mut win, w, h);
        let report = visible(&mut win);
        let item = report
            .find(Role::Button, "Document 15 · Workspace 1")
            .unwrap()
            .bounds
            .unwrap();
        let close = report
            .find(Role::Button, "Close Document 15 · Workspace 1")
            .unwrap()
            .bounds
            .unwrap();
        assert!(item.x1 <= close.x0 && close.y0 >= item.y0 && close.y1 <= item.y1);
        assert_focused(&mut win, "Close Document 15 · Workspace 1");
    }
    win.simulate_keystrokes("home");
    assert_focused(&mut win, "Document 5 · Workspace 1");
}

#[gpui::test]
fn pointer_steps_reach_a_short_menus_last_action_without_arming_it(cx: &mut TestAppContext) {
    let (model, mut win) = open_app_menu(true, cx);
    resize(&mut win, 213., 133.);
    for (direction, label) in [
        ("Next item", "New Window"),
        ("Next item", "Remove from Dock"),
        ("Next item", "Quit"),
        ("Previous item", "Remove from Dock"),
    ] {
        let report = visible(&mut win);
        let control = report.find(Role::Button, direction).unwrap();
        assert!(!control.disabled);
        let at = control.center_logical(win.update(|w, _| w.scale_factor())).unwrap();
        win.simulate_mouse_move(at, None, Default::default());
        win.simulate_click(at, Default::default());
        win.run_until_parked();
        let report = visible(&mut win);
        assert!(report.find(Role::Button, label).is_some());
        win.simulate_keystrokes("enter");
        assert!(model.read_with(cx, |m, _| m.active_popover.is_some()
            && m.dock.is_pinned("foot.desktop")));
    }
    win.simulate_keystrokes("up");
    assert_focused(&mut win, "Remove from Dock");
}

#[gpui::test]
fn a_running_apps_long_list_keeps_both_windows_and_commands_reachable(cx: &mut TestAppContext) {
    let (model, mut win) = open_app_menu(true, cx);
    win.update(|_, cx| {
        model.update(cx, |m, _| {
            for i in 1..12 {
                let mut c = minimized(&format!("other-{i}"));
                c.class = "foot".into();
                c.title = format!("Log {i}");
                c.workspace.id = 2;
                m.snapshot.clients.push(c);
            }
        });
        cx.refresh_windows();
    });
    for (w, h) in [(213., 133.), (320., 200.), (426., 266.), (640., 400.), (213., 133.)] {
        resize(&mut win, w, h);
        win.simulate_keystrokes("end");
        visible(&mut win);
        assert_focused(&mut win, "Quit");
        win.simulate_keystrokes("up up up");
        visible(&mut win);
        assert_focused(&mut win, "Log 11 · Workspace 2 · Minimized");
        win.simulate_keystrokes("home right");
        visible(&mut win);
        assert_focused(&mut win, "Minimize Terminal · Current window");
    }
}

#[gpui::test]
fn a_wide_short_shelf_menu_gives_the_pointer_a_way_to_reach_close(cx: &mut TestAppContext) {
    let (_, mut win) = shelf_menu(cx);
    for h in [160., 170., 180., 190., 200.] {
        resize(&mut win, 400., h);
        let report = visible(&mut win);
        assert!(report.find(Role::Button, "Restore").is_some());
        assert!(
            report.find(Role::Button, "Close").is_some()
                || report.find(Role::Button, "Next item").is_some_and(|c| !c.disabled),
            "{h}: {report:?}"
        );
    }
}

#[gpui::test]
fn scrolling_during_a_press_does_not_run_a_command_from_the_previous_row(cx: &mut TestAppContext) {
    for steps in [&[-1.][..], &[-1., 1.]] {
        scroll_while_holding_minimize(cx, steps);
    }
}

fn scroll_while_holding_minimize(cx: &mut TestAppContext, steps: &[f32]) {
    use gpui::{MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput};
    let (model, mut win) = open_app_menu(true, cx);
    resize(&mut win, 213., 133.);
    win.simulate_keystrokes("right");
    let position = visible(&mut win)
        .find(Role::Button, "Minimize")
        .unwrap()
        .center_logical(win.update(|w, _| w.scale_factor()))
        .unwrap();
    win.simulate_mouse_move(position, None, Default::default());
    win.update(|w, cx| {
        w.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                position,
                button: MouseButton::Left,
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        for &step in steps {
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
                button: MouseButton::Left,
                modifiers: Default::default(),
                click_count: 1,
            }),
            cx,
        );
    });
    win.run_until_parked();
    model.read_with(cx, |m, _| {
        assert!(m.active_popover.is_some() && !m.snapshot.clients[0].minimized);
    });
    let expected = if steps.len() == 1 { "New Window" } else { "Minimize" };
    assert!(visible(&mut win).find(Role::Button, expected).is_some());
    win.simulate_keystrokes("escape");
}

#[gpui::test]
fn the_only_window_keeps_its_workspace_when_minimized_on_another_desktop(cx: &mut TestAppContext) {
    let (model, mut win) = open_app_menu(true, cx);
    win.update(|_, cx| {
        model.update(cx, |m, _| {
            m.snapshot.active = Default::default();
            m.snapshot.clients[0].minimized = true;
            m.snapshot.clients[0].workspace.id = 2;
        });
        cx.refresh_windows();
    });
    for (w, h) in [(213., 133.), (320., 200.)] {
        resize(&mut win, w, h);
        let row = visible(&mut win)
            .find(Role::Button, "Restore · Terminal · Workspace 2 · Minimized")
            .unwrap()
            .bounds
            .unwrap();
        let text = win.debug_bounds("W2 · Minimized").unwrap();
        let scale = f64::from(win.update(|w, _| w.scale_factor()));
        assert!(f64::from(f32::from(text.right())) * scale <= row.x1);
    }
}

#[gpui::test]
fn a_second_click_does_not_close_the_next_minimized_window(cx: &mut TestAppContext) {
    use gpui::{MouseButton, MouseDownEvent, MouseUpEvent};
    let (model, mut win) = documents(7, cx);
    resize(&mut win, 213., 133.);
    let position = visible(&mut win)
        .find(Role::Button, "Close Document 5 · Workspace 1")
        .unwrap()
        .center_logical(win.update(|w, _| w.scale_factor()))
        .unwrap();
    win.simulate_mouse_move(position, None, Default::default());
    win.simulate_click(position, Default::default());
    win.update(|_, cx| {
        model.update(cx, |m, _| {
            m.snapshot.clients.remove(5);
        });
        cx.refresh_windows();
    });
    win.run_until_parked();
    assert!(
        visible(&mut win)
            .find(Role::Button, "Close Document 6 · Workspace 1")
            .is_some()
    );
    win.simulate_event(MouseDownEvent {
        position,
        button: MouseButton::Left,
        modifiers: Default::default(),
        click_count: 2,
        first_mouse: false,
    });
    win.simulate_event(MouseUpEvent {
        position,
        button: MouseButton::Left,
        modifiers: Default::default(),
        click_count: 2,
    });
    win.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.active_popover.is_some()));
    win.simulate_click(position, Default::default());
    win.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
}

#[gpui::test]
fn the_heading_names_the_app_and_the_row_says_what_happens(cx: &mut TestAppContext) {
    let (model, mut win) = open_app_menu(true, cx);
    resize(&mut win, 213., 133.);
    for (minimized, caption, name) in [
        (
            false,
            "Dock item Show window",
            "Show window · Terminal · Current window",
        ),
        (true, "Dock item Restore", "Restore · Terminal · Minimized"),
    ] {
        win.update(|_, cx| {
            model.update(cx, |m, _| {
                m.snapshot.clients[0].minimized = minimized;
            });
            cx.refresh_windows();
        });
        win.run_until_parked();
        let report = visible(&mut win);
        assert!(
            report
                .controls
                .iter()
                .any(|c| c.role == Role::Heading && c.name.starts_with("Terminal"))
        );
        assert_focused(&mut win, name);
        assert!(win.debug_bounds(caption).is_some(), "{caption}");
        assert!(win.debug_bounds("Dock item Terminal").is_none());
    }
    win.update(|_, cx| {
        model.update(cx, |m, _| m.snapshot.clients[0].title = "Notes".into());
        cx.refresh_windows();
    });
    win.run_until_parked();
    assert!(win.debug_bounds("Dock item Notes").is_some());
    assert!(win.debug_bounds("Minimized").is_some());
}

#[gpui::test]
fn a_shelf_action_keeps_the_workspace_visible_when_arrows_take_the_heading(cx: &mut TestAppContext) {
    let (_, mut win) = shelf_menu(cx);
    resize(&mut win, 213., 133.);
    for name in ["Dock item Restore", "Dock item Close"] {
        let action = win.debug_bounds(name).unwrap();
        let place = win.debug_bounds("Workspace 1").unwrap();
        assert!(place.left() >= action.right() && place.center().y == action.center().y);
        win.simulate_keystrokes("down");
    }
}

#[test]
fn close_sits_beside_distinguishable_window_titles_on_the_smallest_desktop() {
    use gpui::{FontWeight, TestDispatcher, TextRun, font};
    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    let (model, mut win) = documents(7, &mut cx);
    resize(&mut win, 213., 133.);
    for (title, selector) in [
        ("Document 5", "Dock item Document 5"),
        ("Document 6", "Dock item Document 6"),
    ] {
        win.simulate_keystrokes("right");
        assert_focused(&mut win, &format!("Close {title} · Workspace 1"));
        let width = win.debug_bounds(selector).unwrap().size.width;
        let needed = win.update(|w, _| {
            let mut face = font(crowbar_ui::FONT_UI);
            face.weight = FontWeight::SEMIBOLD;
            let run = TextRun {
                font: face,
                len: title.len(),
                ..Default::default()
            };
            w.text_system().shape_line(title.into(), px(13.), &[run], None).width()
        });
        assert!(width >= needed, "{title} needs {needed:?}, has {width:?}");
        assert!(win.debug_bounds("W1").is_some());
        win.simulate_keystrokes("down");
    }
    resize(&mut win, 320., 200.);
    let report = visible(&mut win);
    assert!(report.find(Role::Heading, "Minimized · Workspace 1").is_some());
    assert!(win.debug_bounds("Workspace 1").is_none() && win.debug_bounds("W1").is_none());
    win.update(|_, cx| {
        model.update(cx, |m, _| m.snapshot.clients[6].workspace.id = 3);
        cx.refresh_windows();
    });
    win.run_until_parked();
    for ws in ["W1", "W3"] {
        assert!(win.debug_bounds(ws).is_some());
    }
    assert!(
        visible(&mut win)
            .find(Role::Button, "Document 6 · Workspace 3")
            .is_some()
    );
}

#[gpui::test]
fn resizing_while_holding_minimize_cancels_the_press_even_at_the_original_size(cx: &mut TestAppContext) {
    use gpui::MouseButton;
    let (model, mut win) = open_app_menu(true, cx);
    resize(&mut win, 213., 133.);
    let at = visible(&mut win)
        .find(Role::Button, "Minimize")
        .unwrap()
        .center_logical(win.update(|w, _| w.scale_factor()))
        .unwrap();
    win.simulate_mouse_move(at, None, Default::default());
    win.simulate_mouse_down(at, MouseButton::Left, Default::default());
    resize(&mut win, 214., 134.);
    resize(&mut win, 213., 133.);
    win.simulate_mouse_up(at, MouseButton::Left, Default::default());
    win.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.active_popover.is_some()
        && !m.snapshot.clients[0].minimized));
    win.simulate_click(at, Default::default());
    win.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
}

#[gpui::test]
fn an_arrow_still_reaches_a_window_when_other_windows_close_before_redraw(cx: &mut TestAppContext) {
    let (model, mut win) = documents(9, cx);
    resize(&mut win, 213., 133.);
    let position = visible(&mut win)
        .find(Role::Button, "Document 5 · Workspace 1")
        .unwrap()
        .center_logical(win.update(|w, _| w.scale_factor()))
        .unwrap();
    win.simulate_mouse_move(position, None, Default::default());
    win.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Lines(point(0., -3.)),
        ..Default::default()
    });
    win.run_until_parked();
    assert!(
        visible(&mut win)
            .find(Role::Button, "Document 8 · Workspace 1")
            .is_some()
    );
    win.simulate_keystrokes("left");
    win.update(|w, cx| {
        model.update(cx, |m, _| m.snapshot.clients.truncate(7));
        w.dispatch_keystroke(gpui::Keystroke::parse("down").unwrap(), cx);
        cx.refresh_windows();
    });
    win.run_until_parked();
    assert_focused(&mut win, "Document 6 · Workspace 1");
}
