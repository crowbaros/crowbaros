// SPDX-License-Identifier: MIT
use super::{
    CompositorClient, LauncherClient, Model, Screen, Tool, click, drag, edit_region, editing, editor, scripted, show,
    test_model, window,
};
use crate::screenshot::{Saved, edit_last};
use gpui::{Entity, MouseButton, MouseExitEvent, Role, TestAppContext, VisualTestContext, point, px, size};
use std::{sync::Arc, time::Duration};

fn history(model: &Entity<Model>, count: u32, cx: &mut TestAppContext) {
    for n in 1..=count {
        let saved = Saved::encode(editor().document, (n, 0)).unwrap();
        model.update(cx, |m, _| m.screenshots.remember(&saved));
    }
}

fn order(model: &Entity<Model>, cx: &TestAppContext) -> Vec<u32> {
    model.read_with(cx, |m, _| {
        m.screenshots.recent().iter().map(|item| item.origin.0).collect()
    })
}

fn draft(model: &Entity<Model>, cx: &mut TestAppContext) -> VisualTestContext {
    let mut win = edit_region(model, cx);
    win.simulate_keystrokes("d");
    drag(&mut win, (380., 280.), (420., 320.));
    win.simulate_keystrokes("escape");
    let handle = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
    let notice = VisualTestContext::from_window(handle, cx);
    notice.run_until_parked();
    notice
}

#[gpui::test]
fn five_captures_keep_their_order_when_reopened_adjusted_or_evicted(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    history(&model, 6, cx);
    assert_eq!(order(&model, cx), [6, 5, 4, 3, 2]);
    let mut picker = show(&model, cx);
    click(&mut picker, "Edit recent screenshot 3");
    let view = editing(&mut picker);
    view.read_with(cx, |v, _| assert_eq!(v.origin, (4, 0)));
    picker.simulate_keystrokes("r");
    drag(&mut picker, (350., 260.), (420., 350.));
    picker.simulate_keystrokes("escape");
    assert_eq!(order(&model, cx), [6, 5, 4, 3, 2]);
    assert!(model.read_with(cx, |m, _| m.screenshots.recent()[2].document.can_undo()));
    cx.update(|cx| super::super::close_notice(&model, cx));
    let mut picker = show(&model, cx);
    picker.simulate_resize(size(px(213.), px(133.)));
    picker.run_until_parked();
    assert!(picker.debug_bounds("Edit recent screenshot 3").is_none());
    click(&mut picker, "Recent (5)");
    let mut previous = None;
    for name in [
        "Edit recent screenshot 1",
        "Edit recent screenshot 2",
        "Edit recent screenshot 3",
        "Edit recent screenshot 4",
        "Edit recent screenshot 5",
    ] {
        let b = picker.debug_bounds(name).unwrap();
        assert!(b.top() >= px(0.) && b.bottom() < px(133.) && b.right() < px(213.) && b.left() >= px(0.));
        assert!(b.size.width >= px(24.) && b.size.height >= px(24.));
        if let Some(right) = previous {
            assert!(b.left() >= right);
        }
        previous = Some(b.right());
    }
    picker.simulate_keystrokes("right right enter");
    picker.run_until_parked();
    picker.simulate_keystrokes("ctrl-z");
    editing(&mut picker).read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(v.origin, (4, 0));
        assert!(e.picture().layers.is_empty());
        assert!(e.document.can_redo());
    });
    picker.simulate_keystrokes("escape");
    assert!(model.read_with(cx, |m, _| m.screenshots.recent()[2].document.can_redo()));
    assert_eq!(order(&model, cx), [6, 5, 4, 3, 2]);
}

#[gpui::test]
fn the_keyboard_reaches_every_recent_capture_at_either_width(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    history(&model, 5, cx);
    for width in [800., 360.] {
        let mut picker = show(&model, cx);
        picker.simulate_resize(size(px(width), px(540.)));
        picker.simulate_keystrokes("h");
        assert!(picker.debug_bounds("Close recents").is_some());
        picker.simulate_keystrokes("left enter");
        picker.run_until_parked();
        editing(&mut picker).read_with(cx, |v, _| assert_eq!(v.origin, (1, 0)));
        picker.simulate_keystrokes("escape");
        cx.update(|cx| super::super::close_notice(&model, cx));
    }
}

#[gpui::test]
fn the_recent_strip_disappears_during_drags_and_is_gone_after_lock(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    history(&model, 5, cx);
    let mut picker = show(&model, cx);
    assert!(picker.debug_bounds("Edit recent screenshot 5").is_some());
    picker.simulate_mouse_down(point(px(182.), px(144.)), MouseButton::Left, Default::default());
    picker.run_until_parked();
    assert!(picker.debug_bounds("Edit recent screenshot 1").is_none());
    picker.simulate_keystrokes("escape");
    picker.run_until_parked();
    assert!(picker.debug_bounds("Edit recent screenshot 1").is_some());
    let old = model.update(cx, |m, _| {
        m.snapshot.locked = true;
        m.screenshots.recent()[0].clone()
    });
    cx.update(|cx| crate::lock::set_lock_screen(&model, true, cx));
    assert!(order(&model, cx).is_empty());
    model.update(cx, |m, _| {
        assert!(!m.screenshots.update(&old));
        m.snapshot.locked = false;
    });
    cx.update(|cx| crate::lock::set_lock_screen(&model, false, cx));
    let mut picker = show(&model, cx);
    assert!(picker.debug_bounds("Edit recent screenshot 1").is_none());
}

#[gpui::test]
fn an_empty_session_has_a_brief_status_and_no_capture_request(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    cx.update(|cx| edit_last(&model, cx));
    let handle = model.read_with(cx, |m, _| {
        assert!(m.pending_screenshot.is_none());
        m.screenshot_notice.unwrap()
    });
    let mut notice = VisualTestContext::from_window(handle, cx);
    notice.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut notice);
    assert!(tree.find(Role::Status, "No recent screenshot").is_some());
    cx.executor().advance_clock(Duration::from_secs(5));
    cx.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_none()));
}

#[gpui::test]
fn hover_pauses_draft_expiry_and_edit_last_reopens_it_afterward(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut notice = draft(&model, cx);
    cx.executor().advance_clock(Duration::from_secs(2));
    let position = notice.debug_bounds("Edit").unwrap().center();
    notice.simulate_mouse_move(position, None, Default::default());
    notice.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(20));
    cx.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_some()));
    notice.simulate_event(MouseExitEvent {
        position,
        pressed_button: None,
        modifiers: Default::default(),
    });
    notice.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_some()));
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_none()));
    let (compositor, target) = scripted(vec![(
        r#"{"op":"prepare_screenshot"}"#,
        &[r#"{"reply":"screenshot","output":"Virtual-1","width":800,"height":600,"scale_120":180,"windows":[]}"#],
    )]);
    model.update(cx, |m, _| {
        m.compositor = CompositorClient::from_adapter(Arc::new(compositor));
    });
    cx.update(|cx| edit_last(&model, cx));
    cx.run_until_parked();
    target.join().unwrap();
    let mut reopened = window(&model, cx);
    editing(&mut reopened).read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(e.picture().layers.len(), 1);
        assert!(e.document.can_undo());
    });
    assert!(cx.read_from_clipboard().is_none());
}

#[gpui::test]
fn the_notice_asks_through_quote_without_copying_saving_or_sending(cx: &mut TestAppContext) {
    cx.update(crate::composer::bind);
    let model = test_model(LauncherClient::default(), cx);
    model.update(cx, |m, _| m.agent = crate::agent::connected_controller());
    let mut notice = draft(&model, cx);
    click(&mut notice, "Ask");
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_none()));
    let handle = cx.windows().into_iter().next().unwrap();
    let mut quote = VisualTestContext::from_window(handle, cx);
    quote.simulate_resize(size(px(800.), px(600.)));
    quote.run_until_parked();
    assert!(
        crowbar_ui::assert_window_tree(&mut quote)
            .find(Role::Image, "Screenshot · 240 × 180")
            .is_some()
    );
    assert_eq!(model.read_with(cx, |m, _| m.agent.total_staged_quotes()), 0);
    assert!(cx.read_from_clipboard().is_none());
    assert!(model.read_with(cx, |m, _| m.screenshots.recent()[0].name.is_none()));
}

#[gpui::test]
fn resizing_a_mark_without_a_stroke_keeps_the_session_pen_width(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut first = edit_region(&model, cx);
    first.simulate_keystrokes("d");
    drag(&mut first, (340., 260.), (460., 340.));
    first.simulate_keystrokes("f p = = = escape v");
    let width = model.read_with(cx, |m, _| m.screenshots.width.unwrap());
    first.simulate_click(point(px(400.), px(300.)), Default::default());
    first.simulate_keystrokes("p = escape");
    editing(&mut first).read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(e.selected, Some(0));
        assert_eq!(e.width, width);
    });
    first.simulate_keystrokes("ctrl-c");
    cx.update(|cx| super::super::close_notice(&model, cx));
    let mut second = edit_region(&model, cx);
    editing(&mut second).read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(e.width, width);
    });
}

#[gpui::test]
fn ink_and_width_follow_the_session_into_the_next_capture(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut first = edit_region(&model, cx);
    first.simulate_keystrokes("l 5");
    first.simulate_event(gpui::ScrollEvent {
        delta: gpui::ScrollDelta::Lines(point(0., 1.)),
        ..Default::default()
    });
    first.run_until_parked();
    let before = editing(&mut first).read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(e.tool, Tool::Line);
        assert_eq!(e.color, crowbar_markup::COLORS[4]);
        assert!(e.width > 4. * e.document.scale);
        (e.color, e.width)
    });
    first.simulate_keystrokes("ctrl-c");
    cx.update(|cx| super::super::close_notice(&model, cx));
    let mut second = edit_region(&model, cx);
    editing(&mut second).read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!((e.color, e.width), before);
    });
}

#[gpui::test]
fn reusing_the_same_picture_keeps_the_saved_file_and_copy_status_until_the_picture_changes(cx: &mut TestAppContext) {
    cx.update(crate::composer::bind);
    let model = test_model(LauncherClient::default(), cx);
    let name = "screenshot-20261204-120000.png";
    let mut saved = Saved::encode(editor().document, (20, 48)).unwrap();
    saved.name = Some(name.into());
    saved.copied = Some(true);
    model.update(cx, |m, _| {
        m.agent = crate::agent::connected_controller();
        m.screenshots.remember(&saved);
    });
    for key in ["ctrl-c", "ctrl-shift-a"] {
        let mut picker = show(&model, cx);
        click(&mut picker, "Edit recent screenshot 1");
        picker.simulate_keystrokes(key);
        model.read_with(cx, |m, _| {
            assert_eq!(m.screenshots.recent().len(), 1);
            let latest = &m.screenshots.recent()[0];
            assert_eq!(latest.name.as_deref(), Some(name));
            assert_eq!(latest.copied, Some(true));
            assert!(latest.same_capture(&saved));
        });
        cx.update(|cx| {
            super::super::close_notice(&model, cx);
            crate::model::close_active_popover(&model, cx);
        });
    }
    let mut picker = show(&model, cx);
    click(&mut picker, "Edit recent screenshot 1");
    picker.simulate_keystrokes("a");
    drag(&mut picker, (340., 280.), (450., 325.));
    picker.simulate_keystrokes("escape");
    model.read_with(cx, |m, _| {
        let [latest] = m.screenshots.recent() else {
            panic!("expected a single updated capture")
        };
        assert!(latest.name.is_none() && latest.copied.is_none());
        assert!(latest.document.can_undo());
    });
}

#[gpui::test]
fn styling_an_open_label_keeps_the_pen_settings_here_and_in_the_next_capture(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut first = edit_region(&model, cx);
    first.simulate_keystrokes("f 3 p = = escape t");
    first.simulate_click(point(px(280.), px(240.)), Default::default());
    first.run_until_parked();
    first.simulate_input("Label");
    click(&mut first, "Color 5");
    click(&mut first, "Increase size");
    first.simulate_keystrokes("enter f");
    editing(&mut first).read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        let label = &e.picture().layers[0];
        assert_eq!((label.color, label.width), (crowbar_markup::COLORS[4], 10.5));
        assert_eq!((e.color, e.width), (crowbar_markup::COLORS[2], 9.));
    });
    first.simulate_keystrokes("ctrl-c");
    cx.update(|cx| super::super::close_notice(&model, cx));
    let mut second = edit_region(&model, cx);
    editing(&mut second).read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!((e.color, e.width), (crowbar_markup::COLORS[2], 9.));
    });
}

#[gpui::test]
fn a_selected_redaction_keeps_its_preview_when_choosing_or_sampling_ink(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = edit_region(&model, cx);
    win.simulate_keystrokes("d");
    drag(&mut win, (340., 260.), (460., 340.));
    win.simulate_keystrokes("v");
    win.simulate_click(point(px(400.), px(300.)), Default::default());
    win.run_until_parked();
    let view = editing(&mut win);
    let preview = view.read_with(cx, |v, _| v.preview.clone());
    win.simulate_keystrokes("5");
    view.read_with(cx, |v, _| assert!(Arc::ptr_eq(&preview, &v.preview)));
    win.simulate_keystrokes("i");
    win.simulate_click(point(px(300.), px(220.)), Default::default());
    win.run_until_parked();
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(e.selected, Some(0));
        assert_eq!(e.color, 0x64aad2);
        assert!(Arc::ptr_eq(&preview, &v.preview));
    });
}

#[gpui::test]
fn recent_captures_do_not_cover_the_pointer_readout(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    history(&model, 5, cx);
    let mut picker = show(&model, cx);
    for (width, height, x, y, readout, recent) in [
        (
            800.,
            600.,
            635.,
            274.,
            "Pointer coordinates",
            "Edit recent screenshot 3",
        ),
        (213., 133., 60., 40., "Selection dimensions", "Recent (5)"),
    ] {
        picker.simulate_resize(size(px(width), px(height)));
        picker.simulate_mouse_move(point(px(x), px(y)), None, Default::default());
        picker.run_until_parked();
        let label = picker.debug_bounds(readout).unwrap();
        let tile = picker.debug_bounds(recent).unwrap();
        assert!(!label.intersects(&tile), "{label:?} overlaps {tile:?}");
    }
}

#[test]
fn recent_captures_the_readout_and_the_loupe_follow_the_text_size_and_stay_apart() {
    use crate::ui::text_sizes;
    use gpui::Font;

    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    let model = test_model(LauncherClient::default(), &mut cx);
    history(&model, 5, &mut cx);
    let mut picker = show(&model, &mut cx);
    let scale = picker.update(|w, _| w.scale_factor());
    let chip = "Recent (5)";
    let mut shown = Vec::new();
    for (width, height, x, y, readout) in [
        (800., 600., 635., 274., "Pointer coordinates"),
        (640., 450., 500., 300., "Pointer coordinates"),
        (213., 133., 60., 40., "Selection dimensions"),
    ] {
        let frame = gpui::Bounds::new(point(px(0.), px(0.)), size(px(width), px(height)));
        let (mut readouts, mut chips, mut loupes) = (Vec::new(), Vec::new(), Vec::new());
        for pixels in text_sizes::WALK {
            let p = crate::ui::display_palette(text_sizes::set(&model, pixels, &mut picker), width);
            picker.simulate_resize(frame.size);
            picker.simulate_mouse_move(point(px(x), px(y)), None, Default::default());
            picker.run_until_parked();
            let label = picker.debug_bounds(readout).unwrap();
            let tiles = match picker.debug_bounds(chip) {
                Some(tile) => {
                    assert!(picker.debug_bounds("Edit recent screenshot 1").is_none());
                    assert_eq!(tile.size.height, p.grow(24.), "{pixels}");
                    let emphasis = Font {
                        weight: p.interface.emphasis(),
                        ..p.interface.font()
                    };
                    let needed = text_sizes::shaped(&mut picker, chip, emphasis, p.interface.px(12.));
                    assert!(
                        f64::from(f32::from(tile.size.width) * scale) >= needed,
                        "{pixels}: {chip} needs {needed} in {tile:?}"
                    );
                    chips.push(f64::from(f32::from(tile.size.height)));
                    vec![tile]
                }
                None => [
                    "Edit recent screenshot 1",
                    "Edit recent screenshot 3",
                    "Edit recent screenshot 5",
                ]
                .map(|name| picker.debug_bounds(name).unwrap())
                .into(),
            };
            shown.push(tiles.len());
            let tools =
                ["Capture mode", "Cancel", "Region aspect ratio"].map(|name| picker.debug_bounds(name).unwrap());
            for tile in tiles {
                assert!(!label.intersects(&tile), "{pixels}: {label:?} overlaps {tile:?}");
                assert_eq!(tile.intersect(&frame), tile, "{pixels}: {tile:?} leaves {frame:?}");
                for tool in tools {
                    assert!(!tile.intersects(&tool), "{pixels}: {tile:?} overlaps {tool:?}");
                }
            }
            assert_eq!(label.intersect(&frame), label, "{pixels}: {label:?} leaves {frame:?}");
            for tool in tools {
                assert!(!label.intersects(&tool), "{pixels}: {label:?} overlaps {tool:?}");
            }
            readouts.push(label.size.height);
            picker.simulate_keystrokes("z");
            let loupe = picker.debug_bounds("Pixel loupe").unwrap();
            assert_eq!(loupe.intersect(&frame), loupe, "{pixels}: {loupe:?} leaves {frame:?}");
            assert_eq!(loupe.size.width, loupe.size.height);
            let tree = crowbar_ui::assert_window_tree(&mut picker);
            let status = tree
                .controls
                .iter()
                .find(|c| c.role == Role::Status && c.name.starts_with("8× · "))
                .and_then(|c| c.bounds)
                .unwrap();
            let slack = 0.5;
            assert!(
                status.x0 >= f64::from(f32::from(loupe.left()) * scale) - slack
                    && status.x1 <= f64::from(f32::from(loupe.right()) * scale) + slack
                    && status.y0 >= f64::from(f32::from(loupe.top()) * scale) - slack
                    && status.y1 <= f64::from(f32::from(loupe.bottom()) * scale) + slack,
                "{pixels}: {status:?} leaves {loupe:?}"
            );
            loupes.push((f64::from(f32::from(loupe.size.width)), status.height()));
            picker.simulate_keystrokes("z");
        }
        let cramped = width < crate::ui::CRAMPED_DISPLAY_BELOW;
        assert!(
            readouts[0] <= readouts[1] && (readouts[1] < readouts[2] || (cramped && readouts[1] == readouts[2])),
            "{readouts:?}"
        );
        assert!(
            chips.len() < 3 || text_sizes::grows_unless_cramped(&chips, width),
            "{chips:?}"
        );
        assert!(
            loupes[1].1 < loupes[2].1 || (cramped && (loupes[1].1 - loupes[2].1).abs() < 0.5),
            "{loupes:?}"
        );
        if width >= 800. {
            let sides: Vec<_> = loupes.iter().map(|l| l.0).collect();
            assert!(text_sizes::grows(&sides), "{sides:?}");
        }
    }
    assert_eq!(shown, [3, 3, 3, 3, 3, 1, 1, 1, 1]);
}
