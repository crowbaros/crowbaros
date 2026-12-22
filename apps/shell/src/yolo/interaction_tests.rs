// SPDX-License-Identifier: MIT

use super::{YoloDuration, YoloPopover, duration_label};
use crate::{chrome::Bar, launcher_client::LauncherClient, model::Model, tests::test_model};
use gpui::{
    Entity, KeyDownEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Role,
    TestAppContext, VisualTestContext, point, px, size,
};

fn menu(cx: &mut TestAppContext) -> (Entity<Model>, VisualTestContext, Pixels) {
    cx.update(crate::ui::bind_keys);
    let model = test_model(LauncherClient::default(), cx);
    model.update(cx, |m, _| m.clock = "Mon, Dec 14 · 4:40 PM".into());
    let (_, bar) = cx.add_window_view(|_, _| Bar { model: model.clone() });
    bar.simulate_resize(size(px(1280.), px(24.)));
    bar.run_until_parked();
    let scale = bar.update(|w, _| w.scale_factor());
    let tree = crowbar_ui::assert_window_tree(bar);
    let shield = tree.find(Role::Button, "YOLO mode").unwrap();
    assert_eq!(shield.expanded, Some(false));
    let at = shield.center_logical(scale).unwrap();
    bar.simulate_mouse_move(at, None, Default::default());
    bar.simulate_click(at, Default::default());
    bar.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(bar);
    assert_eq!(tree.find(Role::Button, "YOLO mode").unwrap().expanded, Some(true));
    let handle = model.read_with(cx, |m, _| m.popover::<YoloPopover>().unwrap());
    let win = VisualTestContext::from_window(*handle, cx);
    win.simulate_resize(size(px(1280.), px(800.)));
    win.run_until_parked();
    (model, win, at.x)
}

fn focused(win: &mut VisualTestContext, expected: Option<YoloDuration>) {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    for duration in YoloDuration::ALL {
        let label = duration_label(duration);
        let item = report
            .find(Role::MenuItem, label)
            .unwrap_or_else(|| panic!("Missing {label}"));
        assert_eq!(tree.focus == item.id, expected == Some(duration), "{label}");
        assert!(!item.hidden && !item.disabled && item.bounds.is_some(), "{item:?}");
    }
}

#[gpui::test]
fn the_duration_menu_starts_without_a_choice_and_cycles_by_keyboard(cx: &mut TestAppContext) {
    use YoloDuration::*;
    let (model, mut win, _) = menu(cx);
    win.simulate_keystrokes("enter space");
    assert!(model.read_with(cx, |m, _| m.popover::<YoloPopover>().is_some()));
    focused(&mut win, None);
    for (key, expected) in [
        ("tab", FifteenMinutes),
        ("down", OneHour),
        ("down", OneDay),
        ("tab", UntilOff),
        ("down", FifteenMinutes),
        ("shift-tab", UntilOff),
        ("home", FifteenMinutes),
        ("up", UntilOff),
        ("up", OneDay),
        ("end", UntilOff),
    ] {
        win.simulate_keystrokes(key);
        focused(&mut win, Some(expected));
    }
    win.simulate_keystrokes("escape");
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
}

#[gpui::test]
fn activation_requires_a_fresh_unmodified_press_on_a_focused_duration(cx: &mut TestAppContext) {
    for key in ["enter", "space"] {
        let (model, mut win, _) = menu(cx);
        win.simulate_keystrokes("tab down ctrl-enter shift-space");
        win.simulate_event(KeyDownEvent {
            keystroke: Keystroke::parse(key).unwrap(),
            is_held: true,
            prefer_character_input: false,
        });
        assert!(model.read_with(cx, |m, _| m.popover::<YoloPopover>().is_some()));
        win.simulate_keystrokes(key);
        assert!(model.read_with(cx, |m, _| m.active_popover.is_none() && !m.agent.state().yolo_mode()));
    }
}

#[gpui::test]
fn resizing_keeps_the_menu_under_the_shield(cx: &mut TestAppContext) {
    let (_, mut win, x) = menu(cx);
    win.simulate_keystrokes("end");
    for (width, height) in [(640., 400.), (1280., 800.), (320., 196.)] {
        win.simulate_resize(size(px(width), px(height)));
        win.run_until_parked();
        let scale = win.update(|w, _| w.scale_factor());
        let report = crowbar_ui::assert_window_tree(&mut win);
        let panel = report.find(Role::Menu, "YOLO mode duration").unwrap();
        let center = panel.center_logical(scale).unwrap().x;
        if width >= 640. {
            assert!((center - x + px((1280. - width) / 2.)).abs() < px(1.), "{center:?}");
        }
        assert!(panel.bounds.unwrap().y1 as f32 / scale < height, "{panel:?}");
    }
    focused(&mut win, Some(YoloDuration::UntilOff));
}

#[gpui::test]
fn repeated_and_modified_clicks_leave_the_menu_open(cx: &mut TestAppContext) {
    let (model, mut win, x) = menu(cx);
    let scale = win.update(|w, _| w.scale_factor());
    let item = crowbar_ui::assert_window_tree(&mut win);
    let position = item
        .find(Role::MenuItem, "15 minutes")
        .unwrap()
        .center_logical(scale)
        .unwrap();
    assert!((position.x - x).abs() < px(1.));
    win.simulate_mouse_move(position, None, Default::default());
    for (click_count, modifiers) in [
        (2, Modifiers::default()),
        (
            1,
            Modifiers {
                shift: true,
                ..Default::default()
            },
        ),
    ] {
        win.simulate_event(MouseDownEvent {
            position,
            button: MouseButton::Left,
            modifiers,
            click_count,
            first_mouse: false,
        });
        win.simulate_event(MouseUpEvent {
            position,
            button: MouseButton::Left,
            modifiers,
            click_count,
        });
        assert!(model.read_with(cx, |m, _| m.popover::<YoloPopover>().is_some()));
    }
    win.simulate_mouse_down(
        position,
        MouseButton::Left,
        Modifiers {
            control: true,
            ..Default::default()
        },
    );
    win.simulate_mouse_up(position, MouseButton::Left, Modifiers::default());
    assert!(model.read_with(cx, |m, _| m.popover::<YoloPopover>().is_some()));
    win.simulate_click(position, Default::default());
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
}

#[gpui::test]
fn a_cancelled_pointer_press_does_not_arm_a_different_duration(cx: &mut TestAppContext) {
    let (model, mut win, _) = menu(cx);
    win.simulate_keystrokes("tab");
    let scale = win.update(|w, _| w.scale_factor());
    let last = crowbar_ui::assert_window_tree(&mut win)
        .find(Role::MenuItem, "Until I turn it off")
        .unwrap()
        .center_logical(scale)
        .unwrap();
    win.simulate_mouse_move(last, None, Default::default());
    win.simulate_mouse_down(last, MouseButton::Left, Default::default());
    let outside = point(px(20.), px(78.));
    win.simulate_mouse_move(outside, Some(MouseButton::Left), Default::default());
    win.simulate_mouse_up(outside, MouseButton::Left, Default::default());
    assert!(model.read_with(cx, |m, _| m.popover::<YoloPopover>().is_some()));
    focused(&mut win, Some(YoloDuration::FifteenMinutes));
    win.simulate_click(
        last,
        Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    focused(&mut win, Some(YoloDuration::FifteenMinutes));
    win.simulate_mouse_down(outside, MouseButton::Left, Default::default());
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
}

#[gpui::test]
fn a_very_short_menu_keeps_the_focused_choice_visible(cx: &mut TestAppContext) {
    let (_, mut win, _) = menu(cx);
    win.simulate_keystrokes("end");
    win.simulate_resize(size(px(320.), px(136.)));
    win.run_until_parked();
    let scale = win.update(|w, _| w.scale_factor());
    for (key, label) in [
        ("end", "Until I turn it off"),
        ("home", "15 minutes"),
        ("shift-tab", "Until I turn it off"),
    ] {
        win.simulate_keystrokes(key);
        win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(&mut win);
        let item = tree.find(Role::MenuItem, label).unwrap();
        let bounds = item.bounds.unwrap();
        assert!(
            bounds.y0 as f32 / scale >= 34.
                && bounds.y1 as f32 / scale <= 122.
                && bounds.height() as f32 / scale >= 22.,
            "{item:?}"
        );
    }
}

#[gpui::test]
fn a_narrow_menu_wraps_the_scope_of_the_question(cx: &mut TestAppContext) {
    let (_, mut win, _) = menu(cx);
    win.simulate_resize(size(px(190.), px(196.)));
    win.run_until_parked();
    let scale = win.update(|w, _| w.scale_factor());
    let report = crowbar_ui::assert_window_tree(&mut win);
    let heading = report.find(Role::Heading, super::MENU_TITLE).unwrap().bounds.unwrap();
    assert!((heading.y1 - heading.y0) as f32 / scale >= 32., "{heading:?}");
    win.simulate_keystrokes("end");
    let report = crowbar_ui::assert_window_tree(&mut win);
    let item = report.find(Role::MenuItem, "Until I turn it off").unwrap();
    assert!(
        !item.hidden && item.bounds.unwrap().y1 as f32 / scale <= 182.,
        "{item:?}"
    );
}

#[gpui::test]
fn scrolling_away_from_the_last_duration_drops_focus_before_enter(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollEvent, ScrollSource, TouchPhase};
    let (model, mut win, _) = menu(cx);
    win.simulate_resize(size(px(320.), px(136.)));
    win.run_until_parked();
    win.simulate_keystrokes("end");
    let position = point(px(80.), px(84.));
    win.simulate_mouse_move(position, None, Default::default());
    win.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Lines(point(0., 8.)),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    win.run_until_parked();
    win.simulate_keystrokes("enter");
    assert!(model.read_with(cx, |m, _| m.popover::<YoloPopover>().is_some()));
    let report = crowbar_ui::assert_window_tree(&mut win);
    assert!(!report.find(Role::Heading, super::MENU_TITLE).unwrap().hidden);
    win.simulate_keystrokes("tab");
    let tree = crowbar_ui::capture_window_tree(&mut win).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    assert_eq!(tree.focus, report.find(Role::MenuItem, "15 minutes").unwrap().id);
}

#[gpui::test]
fn secondary_presses_dismiss_only_outside_the_duration_menu(cx: &mut TestAppContext) {
    for button in [MouseButton::Right, MouseButton::Middle] {
        let (model, mut win, _) = menu(cx);
        win.simulate_keystrokes("end");
        let scale = win.update(|w, _| w.scale_factor());
        let inside = crowbar_ui::assert_window_tree(&mut win)
            .find(Role::MenuItem, "15 minutes")
            .unwrap()
            .center_logical(scale)
            .unwrap();
        win.simulate_mouse_move(inside, None, Default::default());
        win.simulate_mouse_down(inside, button, Default::default());
        assert!(model.read_with(cx, |m, _| m.popover::<YoloPopover>().is_some()));
        win.simulate_mouse_up(inside, button, Default::default());
        focused(&mut win, Some(YoloDuration::UntilOff));
        let outside = point(px(34.), px(106.));
        win.simulate_mouse_move(outside, None, Default::default());
        win.simulate_mouse_down(outside, button, Default::default());
        assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
    }
}
