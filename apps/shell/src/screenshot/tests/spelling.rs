// SPDX-License-Identifier: MIT

use super::{
    LauncherClient, Overlay, Screen, Shape, TempSocketDir, clipboard, edit_region, editing, saves_one_png, test_model,
};
use gpui::{Focusable, MouseButton, Pixels, Point, Role, TestAppContext, VisualTestContext, point, px};
use std::os::unix::net::UnixListener;

fn install(cx: &mut TestAppContext) -> async_channel::Sender<Option<crowbar_protocol::launcher::SpellingSnapshot>> {
    cx.update(|cx| {
        crowbar_ui::spelling::install_for_tests(
            || crowbar_spelling::Checker::for_tests(&["installation", "notes"]),
            |_| Ok(()),
            cx,
        )
    })
}

fn start(win: &mut VisualTestContext, text: &str) {
    win.simulate_keystrokes("t");
    win.simulate_click(point(px(280.), px(240.)), Default::default());
    win.run_until_parked();
    win.simulate_input(text);
    win.run_until_parked();
}

fn right(win: &mut VisualTestContext, at: Point<Pixels>) {
    win.simulate_mouse_down(at, MouseButton::Right, Default::default());
    win.simulate_mouse_up(at, MouseButton::Right, Default::default());
    win.run_until_parked();
}

fn offers(win: &mut VisualTestContext, name: &str) -> bool {
    win.run_until_parked();
    crowbar_ui::capture_window_tree(win)
        .unwrap()
        .nodes
        .iter()
        .any(|(_, n)| n.role() == Role::MenuItem && n.label() == Some(name))
}

fn check_edit(win: &mut VisualTestContext, text: &str, marks: usize) {
    win.run_until_parked();
    win.update(|w, cx| {
        let v = w.root::<Overlay>().unwrap().unwrap();
        let Screen::Edit(e) = &v.read(cx).screen else {
            panic!("not editing")
        };
        let input = &e.label.as_ref().unwrap().input;
        assert!(input.focus_handle(cx).is_focused(w));
        assert_eq!(input.read(cx).text(), text);
        assert_eq!(e.document.picture.layers.len(), marks);
    });
}

#[gpui::test]
fn right_click_targets_the_field_and_undo_stays_in_the_label(cx: &mut TestAppContext) {
    let _updates = install(cx);
    let model = test_model(LauncherClient::default(), cx);
    let mut win = edit_region(&model, cx);
    start(&mut win, "instalation");
    let field = win.debug_bounds("Label field").unwrap();
    let word = point(field.left() + px(27.), field.center().y);
    right(&mut win, word);
    assert!(offers(&mut win, "installation"));
    win.simulate_keystrokes("escape");
    check_edit(&mut win, "instalation", 0);
    right(&mut win, point(field.center().x, field.bottom() - px(1.)));
    assert!(offers(&mut win, "Select All"));
    assert!(!offers(&mut win, "Ignore"));
    win.simulate_keystrokes("escape");
    right(&mut win, word);
    let scale = win.update(|w, _| w.scale_factor());
    let choice = crowbar_ui::assert_window_tree(&mut win)
        .find(Role::MenuItem, "installation")
        .unwrap()
        .center_logical(scale)
        .unwrap();
    win.simulate_click(choice, Default::default());
    check_edit(&mut win, "installation", 0);
    win.simulate_keystrokes("ctrl-z");
    check_edit(&mut win, "instalation", 0);
    win.simulate_keystrokes("shift-f10");
    assert!(offers(&mut win, "installation"));
    win.simulate_keystrokes("enter");
    check_edit(&mut win, "installation", 0);
    right(&mut win, point(field.left() - px(2.), field.center().y));
    editing(&mut win).read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert!(e.label.is_none() && e.picture().layers.is_empty() && !e.document.can_undo());
    });
}

#[gpui::test]
fn ignoring_ends_with_the_edit_and_cancelling_keeps_the_original_label(cx: &mut TestAppContext) {
    let _updates = install(cx);
    let model = test_model(LauncherClient::default(), cx);
    let mut win = edit_region(&model, cx);
    start(&mut win, "instalation");
    win.simulate_keystrokes("menu");
    assert!(offers(&mut win, "installation"));
    win.simulate_keystrokes("down enter menu");
    assert!(offers(&mut win, "Select All"));
    assert!(!offers(&mut win, "Ignore"));
    win.simulate_keystrokes("escape escape");
    win.run_until_parked();
    let view = editing(&mut win);
    let (mark, at) = win.update(|w, cx| {
        let Screen::Edit(e) = &view.read(cx).screen else {
            panic!("not editing")
        };
        assert!(e.label.is_none());
        let mark = e.picture().layers[0].clone();
        let p = e.viewport(crate::screenshot::input::window_size(w)).screen(mark.start);
        (mark, point(px(p.x + 5.), px(p.y + 5.)))
    });
    win.simulate_click(at, Default::default());
    win.simulate_keystrokes("enter end menu");
    assert!(offers(&mut win, "installation"));
    win.simulate_keystrokes("enter");
    check_edit(&mut win, "installation", 1);
    win.simulate_keystrokes("ctrl-a");
    let field = win.debug_bounds("Label field").unwrap();
    right(&mut win, point(field.left() + px(28.), field.center().y));
    let scale = win.update(|w, _| w.scale_factor());
    let position = crowbar_ui::assert_window_tree(&mut win)
        .find(Role::MenuItem, "Cut")
        .unwrap()
        .center_logical(scale)
        .unwrap();
    assert!(!field.contains(&position));
    win.simulate_click(position, Default::default());
    check_edit(&mut win, "", 1);
    win.simulate_event(gpui::MouseDownEvent {
        position,
        button: MouseButton::Left,
        modifiers: Default::default(),
        click_count: 2,
        first_mouse: false,
    });
    win.simulate_event(gpui::MouseUpEvent {
        position,
        button: MouseButton::Left,
        modifiers: Default::default(),
        click_count: 2,
    });
    check_edit(&mut win, "", 1);
    right(&mut win, point(px(40.), px(100.)));
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert!(e.label.is_none());
        assert_eq!(e.picture().layers, [mark]);
    });
    win.simulate_keystrokes("ctrl-z");
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert!(e.picture().layers.is_empty());
    });
}

#[gpui::test]
fn copied_and_saved_pixels_include_only_the_wrapped_label(cx: &mut TestAppContext) {
    use crate::screenshot::{document::Mark, lettering::text_extent};
    let _updates = install(cx);
    let (_dir, path) = TempSocketDir::new("label-output");
    let peer = saves_one_png(UnixListener::bind(&path).unwrap());
    let model = test_model(LauncherClient::with_socket(path), cx);
    let mut win = edit_region(&model, cx);
    start(&mut win, "instalation notes instalation");
    win.simulate_keystrokes("menu");
    assert!(offers(&mut win, "installation"));
    win.simulate_keystrokes("enter");
    let expected = "instalation notes installation";
    check_edit(&mut win, expected, 0);
    win.simulate_keystrokes("home shift-f10");
    assert!(offers(&mut win, "installation"));
    right(&mut win, point(px(10.), px(90.)));
    check_edit(&mut win, expected, 0);
    assert!(!offers(&mut win, "Ignore"));
    assert!(
        crowbar_ui::capture_window_tree(&mut win)
            .unwrap()
            .nodes
            .iter()
            .any(|(_, node)| node.role() == Role::TextInput
                && node.description().is_some_and(|s| s.contains("instalation")))
    );
    let view = editing(&mut win);
    let mut picture = view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        e.document.picture.clone()
    });
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    let expected_pixels = view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert!(e.label.is_none());
        let [mark] = e.picture().layers.as_slice() else {
            panic!("expected a single label")
        };
        let wrap = picture.crop.width as f32;
        let extent = text_extent(expected, mark.width, wrap).unwrap();
        assert!(extent.y > text_extent("notes", mark.width, wrap).unwrap().y);
        picture.layers.push(Mark {
            start: mark.start,
            end: mark.start + extent,
            width: mark.width,
            color: mark.color,
            shape: Shape::Text {
                text: expected.into(),
                pill: true,
                wrap,
            },
        });
        assert_eq!(e.picture().layers, picture.layers);
        picture.render().unwrap()
    });
    assert!(cx.read_from_clipboard().is_none());
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    let bytes = clipboard(cx);
    assert_eq!(peer.join().unwrap(), bytes);
    assert_eq!(image::load_from_memory(&bytes).unwrap().into_rgba8(), *expected_pixels);
}
