// SPDX-License-Identifier: MIT

use super::{LauncherClient, Overlay, Screen, click, drag, editing, editor as draft, show, test_model};
use crate::screenshot::{Saved, edit_last};
use gpui::{
    KeyDownEvent, Keystroke, Modifiers, ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, PlatformInput, Point, TestAppContext, VisualTestContext, point, px, size,
};

fn key(name: &'static str, held: bool) -> KeyDownEvent {
    KeyDownEvent {
        keystroke: Keystroke::parse(name).unwrap(),
        is_held: held,
        prefer_character_input: false,
    }
}

fn press(position: Point<Pixels>, count: usize) -> MouseDownEvent {
    MouseDownEvent {
        position,
        button: MouseButton::Left,
        modifiers: Default::default(),
        click_count: count,
        first_mouse: false,
    }
}

fn release(position: Point<Pixels>, count: usize) -> MouseUpEvent {
    MouseUpEvent {
        position,
        button: MouseButton::Left,
        modifiers: Default::default(),
        click_count: count,
    }
}

fn editor(cx: &mut TestAppContext) -> VisualTestContext {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_resize(size(px(1280.), px(800.)));
    win.simulate_keystrokes("e");
    drag(&mut win, (400., 240.), (840., 560.));
    win
}

#[gpui::test]
fn dismissing_editor_shortcuts_does_not_arm_a_held_export_key(cx: &mut TestAppContext) {
    let mut win = editor(cx);
    let view = editing(&mut win);
    for shortcut in ["ctrl-c", "ctrl-s"] {
        win.simulate_keystrokes("shift-/");
        win.simulate_event(key(shortcut, false));
        win.run_until_parked();
        click(&mut win, "Hide shortcuts");
        win.simulate_event(key(shortcut, true));
        win.run_until_parked();
        assert!(cx.read_from_clipboard().is_none(), "{shortcut}");
        view.read_with(cx, |v, _| {
            assert!(!v.busy && v.error.is_none() && v.sheet.is_none(), "{shortcut}");
        });
    }
}

#[gpui::test]
fn an_arrow_held_while_reading_shortcuts_cannot_move_a_mark(cx: &mut TestAppContext) {
    let mut win = editor(cx);
    win.simulate_keystrokes("d");
    drag(&mut win, (580., 364.), (700., 436.));
    win.simulate_keystrokes("v");
    win.simulate_click(point(px(640.), px(400.)), Default::default());
    win.run_until_parked();
    let view = editing(&mut win);
    let start = |cx: &TestAppContext| {
        view.read_with(cx, |v, _| {
            let Screen::Edit(e) = &v.screen else {
                panic!("not editing")
            };
            assert_eq!(e.selected, Some(0));
            e.picture().layers[0].start
        })
    };
    let before = start(cx);
    win.simulate_keystrokes("shift-/");
    win.simulate_event(key("down", false));
    click(&mut win, "Hide shortcuts");
    win.simulate_event(key("down", true));
    assert_eq!(start(cx), before);
    win.simulate_keystrokes("down");
    assert!(start(cx).y > before.y);
}

#[gpui::test]
fn a_second_click_outside_shortcuts_never_edits_discards_or_exports(cx: &mut TestAppContext) {
    let mut win = editor(cx);
    let view = editing(&mut win);
    for label in ["Copy", "Save", "Copy and save", "Cancel"] {
        let at = win.debug_bounds(label).unwrap().center();
        win.simulate_keystrokes("shift-/");
        win.simulate_click(at, Default::default());
        win.run_until_parked();
        assert!(win.debug_bounds("Hide shortcuts").is_none());
        win.simulate_event(press(at, 2));
        win.simulate_event(release(at, 2));
        win.run_until_parked();
        assert!(cx.read_from_clipboard().is_none(), "{label}");
        view.read_with(cx, |v, _| assert!(!v.busy && v.error.is_none(), "{label}"));
        assert!(win.debug_bounds("Cancel").is_some());
    }
    win.simulate_keystrokes("c shift-/");
    let at = point(px(432.), px(355.));
    win.simulate_click(at, Default::default());
    win.run_until_parked();
    win.simulate_event(press(at, 2));
    win.simulate_event(release(at, 2));
    win.run_until_parked();
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert!(e.picture().layers.is_empty());
    });
}

#[gpui::test]
fn a_guide_press_before_the_card_redraw_cannot_leave_a_drag_armed(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    let at = point(px(360.), win.debug_bounds("Region aspect ratio").unwrap().center().y);
    win.simulate_mouse_move(at, None, Default::default());
    win.update(|w, cx| {
        w.dispatch_event(PlatformInput::KeyDown(key("shift-/", false)), cx);
        w.dispatch_event(PlatformInput::MouseDown(press(at, 1)), cx);
    });
    win.run_until_parked();
    win.simulate_event(release(at, 1));
    win.run_until_parked();
    assert!(win.debug_bounds("Hide shortcuts").is_some());
    win.simulate_keystrokes("escape");
    win.update(|w, cx| {
        let view = w.root::<Overlay>().unwrap().unwrap();
        let Screen::Pick(picker) = &view.read(cx).screen else {
            panic!("unexpected capture")
        };
        assert!(!picker.dragging());
    });
    assert!(win.debug_bounds("Cancel").is_some());
}

#[gpui::test]
fn a_window_capture_press_does_not_transfer_to_the_display(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_keystrokes("e w");
    win.run_until_parked();
    let at = win.debug_bounds("Capture").unwrap().center();
    win.simulate_mouse_move(at, None, Default::default());
    win.run_until_parked();
    win.simulate_mouse_down(at, MouseButton::Left, Default::default());
    win.simulate_keystrokes("d");
    win.run_until_parked();
    win.simulate_mouse_up(at, MouseButton::Left, Default::default());
    win.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.screenshot_editor.is_none()));
    assert!(win.debug_bounds("Capture").is_some());
}

#[gpui::test]
fn holding_escape_to_dismiss_a_card_leaves_the_region_ready(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_keystrokes("e r");
    drag(&mut win, (160., 140.), (480., 380.));
    win.simulate_keystrokes("shift-/");
    win.simulate_event(key("escape", false));
    win.run_until_parked();
    assert!(win.debug_bounds("Capture").is_some());
    win.simulate_event(key("escape", true));
    win.run_until_parked();
    assert!(model.read_with(cx, |m, _| super::super::overlay(m).is_some()));
    assert!(win.debug_bounds("Capture").is_some());
    win.simulate_keystrokes("escape");
    assert!(model.read_with(cx, |m, _| super::super::overlay(m).is_none()));
}

#[gpui::test]
fn a_repeat_click_on_the_ratio_cycles_it_again(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    let at = win.debug_bounds("Region aspect ratio").unwrap().center();
    click(&mut win, "Region aspect ratio");
    win.simulate_event(press(at, 2));
    win.simulate_event(release(at, 2));
    win.run_until_parked();
    win.update(|w, cx| {
        let view = w.root::<Overlay>().unwrap().unwrap();
        let Screen::Pick(picker) = &view.read(cx).screen else {
            panic!("unexpected capture")
        };
        assert_eq!(picker.aspect_label(), "3:4");
    });
}

#[gpui::test]
fn recalling_with_nothing_recent_closes_the_open_sheet_and_says_so(cx: &mut TestAppContext) {
    for (open, close) in [("m", "Close modes"), ("shift-/", "Hide shortcuts")] {
        let model = test_model(LauncherClient::default(), cx);
        let mut win = show(&model, cx);
        win.simulate_keystrokes("r");
        drag(&mut win, (160., 140.), (480., 380.));
        win.simulate_keystrokes(open);
        win.run_until_parked();
        assert!(win.debug_bounds(close).is_some());
        cx.update(|cx| edit_last(&model, cx));
        win.run_until_parked();
        assert!(win.debug_bounds(close).is_none(), "{close}");
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert!(tree.find(gpui::Role::Status, "No recent screenshot").is_some());
        assert!(win.debug_bounds("Capture").is_some(), "the region is still ready");
    }
}

#[gpui::test]
fn an_arrow_held_while_choosing_a_recent_capture_cannot_move_the_region(cx: &mut TestAppContext) {
    let (_model, mut win) = with_a_recent_capture(cx);
    win.simulate_resize(size(px(320.), px(200.)));
    win.simulate_keystrokes("r");
    drag(&mut win, (60., 40.), (200., 120.));
    let region = |win: &mut VisualTestContext| {
        win.update(|w, cx| {
            let view = w.root::<Overlay>().unwrap().unwrap();
            let Screen::Pick(picker) = &view.read(cx).screen else {
                panic!("unexpected capture")
            };
            picker.pixels().unwrap()
        })
    };
    win.simulate_event(key("right", false));
    win.run_until_parked();
    let before = region(&mut win);
    click(&mut win, "Recent (1)");
    click(&mut win, "Close recents");
    win.simulate_event(key("right", true));
    win.run_until_parked();
    assert_eq!(region(&mut win), before);
    win.simulate_event(key("right", false));
    win.run_until_parked();
    assert_ne!(region(&mut win), before);
}

fn with_a_recent_capture(cx: &mut TestAppContext) -> (gpui::Entity<crate::model::Model>, VisualTestContext) {
    let model = test_model(LauncherClient::default(), cx);
    let saved = Saved::encode(draft().document, (1, 0)).unwrap();
    model.update(cx, |m, _| m.screenshots.remember(&saved));
    let win = show(&model, cx);
    (model, win)
}

#[gpui::test]
fn a_sheet_opened_during_a_press_on_a_recent_capture_keeps_the_click(cx: &mut TestAppContext) {
    for (width, target) in [(800., "Edit recent screenshot 1"), (320., "Recent (1)")] {
        for (open, close) in [("m", "Close modes"), ("shift-/", "Hide shortcuts")] {
            let (model, mut win) = with_a_recent_capture(cx);
            win.simulate_resize(size(px(width), px(width * 0.75)));
            win.run_until_parked();
            let at = win.debug_bounds(target).unwrap().center();
            win.simulate_mouse_move(at, None, Default::default());
            win.run_until_parked();
            win.simulate_event(press(at, 1));
            win.update(|w, cx| {
                w.dispatch_event(PlatformInput::KeyDown(key(open, false)), cx);
                let nudged = MouseMoveEvent {
                    position: at + point(px(1.), px(0.)),
                    pressed_button: Some(MouseButton::Left),
                    modifiers: Modifiers::default(),
                };
                w.dispatch_event(PlatformInput::MouseMove(nudged), cx);
                w.dispatch_event(PlatformInput::MouseUp(release(at, 1)), cx);
            });
            win.run_until_parked();
            assert!(win.debug_bounds(close).is_some(), "{target} {close}");
            assert!(model.read_with(cx, |m, _| m.screenshot_editor.is_none()));
        }
    }
}

#[gpui::test]
fn the_rest_of_a_double_click_on_a_sheet_does_not_reach_the_editor(cx: &mut TestAppContext) {
    let (model, mut win) = with_a_recent_capture(cx);
    let at = point(px(400.), px(300.));
    win.simulate_keystrokes("m");
    win.run_until_parked();
    let outside = point(px(20.), px(20.));
    win.simulate_event(press(outside, 1));
    win.simulate_event(release(outside, 1));
    cx.update(|cx| edit_last(&model, cx));
    win.run_until_parked();
    win.simulate_keystrokes("d");
    let view = editing(&mut win);
    let dragging = |win: &VisualTestContext| {
        view.read_with(
            win,
            |v, _| matches!(&v.screen, Screen::Edit(editor) if editor.dragging()),
        )
    };
    win.simulate_event(press(at, 2));
    assert!(!dragging(&win));
    win.simulate_event(release(at, 2));
    win.simulate_event(press(at, 1));
    assert!(dragging(&win));
}

#[gpui::test]
fn enter_on_an_empty_region_still_clears_the_recall_message(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_keystrokes("r");
    drag(&mut win, (160., 140.), (164., 240.));
    win.simulate_keystrokes("left left left left left left h");
    win.run_until_parked();
    let says = |win: &mut VisualTestContext| {
        crowbar_ui::assert_window_tree(win)
            .find(gpui::Role::Status, "No recent screenshot")
            .is_some()
    };
    assert!(win.debug_bounds("Capture").is_none(), "the region is empty");
    assert!(says(&mut win));
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert!(!says(&mut win));
}

#[gpui::test]
fn letting_go_of_alt_over_the_recent_captures_puts_the_loupe_away(cx: &mut TestAppContext) {
    let (_model, mut win) = with_a_recent_capture(cx);
    let alt = |held| ModifiersChangedEvent {
        modifiers: if held { Modifiers::alt() } else { Modifiers::default() },
        capslock: Default::default(),
    };
    win.simulate_resize(size(px(320.), px(200.)));
    win.simulate_event(alt(true));
    win.run_until_parked();
    assert!(win.debug_bounds("Pixel loupe").is_some());
    click(&mut win, "Recent (1)");
    win.simulate_event(alt(false));
    click(&mut win, "Close recents");
    assert!(win.debug_bounds("Pixel loupe").is_none());
}

#[gpui::test]
fn a_press_and_release_before_the_editors_first_frame_leave_no_drag(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    let at = point(px(400.), px(300.));
    win.update(|w, cx| {
        let view = w.root::<Overlay>().unwrap().unwrap();
        view.update(cx, |v, cx| {
            let preview = v.preview.clone();
            v.edit(draft().document, preview, w, cx);
        });
        w.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Middle,
                ..press(at, 1)
            }),
            cx,
        );
        w.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Middle,
                ..release(at, 1)
            }),
            cx,
        );
    });
    let view = editing(&mut win);
    view.read_with(cx, |v, _| {
        let Screen::Edit(editor) = &v.screen else {
            panic!("not editing")
        };
        assert!(!editor.dragging());
    });
}
