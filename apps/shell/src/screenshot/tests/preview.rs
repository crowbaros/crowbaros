// SPDX-License-Identifier: MIT

use super::{LauncherClient, Model, TempSocketDir, click, clipboard, drag, edit_region, saves_one_png, test_model};
use crate::ui::{BAR_HEIGHT, DOCK_HEIGHT};
use gpui::{
    Bounds, DevicePixels, DisplayId, Entity, MouseButton, MouseDownEvent, MouseUpEvent, Role, TestAppContext,
    VisualTestContext, point, px, size,
};
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixListener,
    thread,
    time::Duration,
};

fn display(cx: &TestAppContext, width: i32, height: i32) {
    cx.simulate_display_geometry_change(
        DisplayId::new(1),
        Bounds::new(point(px(0.), px(0.)), size(px(width as f32), px(height as f32))),
        Some(size(DevicePixels(width), DevicePixels(height))),
    );
    cx.run_until_parked();
}

fn draft(model: &Entity<Model>, cx: &mut TestAppContext) -> VisualTestContext {
    let mut editor = edit_region(model, cx);
    editor.simulate_keystrokes("d");
    drag(&mut editor, (380., 280.), (420., 320.));
    editor.simulate_keystrokes("escape");
    let handle = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
    let notice = VisualTestContext::from_window(handle, cx);
    notice.run_until_parked();
    assert!(cx.read_from_clipboard().is_none());
    notice
}

fn fits(view: &mut VisualTestContext, width: i32, height: i32, first: &'static str) {
    let frame = view.update(|w, _| w.bounds().size);
    assert!(frame.width + px(8.) <= px(width as f32), "{frame:?} on {width}");
    assert!(
        frame.height + px(BAR_HEIGHT + DOCK_HEIGHT + 8.) <= px(height as f32),
        "{frame:?} on {height}"
    );
    view.simulate_resize(frame);
    view.run_until_parked();
    let mut seen = vec![];
    for name in [first, "Copy", "Edit", "Close"] {
        let b = view.debug_bounds(name).unwrap_or_else(|| panic!("{name}"));
        assert!(
            b.left() >= px(2.)
                && b.right() <= frame.width - px(2.)
                && b.top() >= px(2.)
                && b.bottom() <= frame.height - px(2.),
            "{name} at {b:?} in {frame:?}"
        );
        assert!(
            b.size.width >= px(if name == "Close" { 22. } else { 36. }) && b.size.height >= px(22.),
            "{name} at {b:?}"
        );
        assert!(
            seen.iter().all(|other| !b.intersects(other)),
            "{name} at {b:?} over {seen:?}"
        );
        seen.push(b);
    }
}

#[gpui::test]
fn a_draft_opens_between_the_bar_and_dock_at_three_times_scale(cx: &mut TestAppContext) {
    display(cx, 213, 133);
    let model = test_model(LauncherClient::default(), cx);
    let mut view = draft(&model, cx);
    fits(&mut view, 213, 133, "Save");
    click(&mut view, "Close");
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_none()));
    assert!(cx.read_from_clipboard().is_none());
}

#[gpui::test]
fn a_draft_fits_the_same_window_to_display_changes_without_losing_the_picture(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    display(cx, 1280, 800);
    let mut view = draft(&model, cx);
    let handle = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
    let full = view.update(|w, _| w.bounds().size);
    for (width, height) in [(320, 200), (213, 133), (320, 200), (640, 400), (1280, 800)] {
        display(cx, width, height);
        cx.executor().advance_clock(Duration::from_secs(10));
        cx.run_until_parked();
        assert_eq!(model.read_with(cx, |m, _| m.screenshot_notice), Some(handle));
        fits(&mut view, width, height, "Save");
    }
    assert_eq!(view.update(|w, _| w.bounds().size), full);
    assert!(cx.read_from_clipboard().is_none());
    click(&mut view, "Copy");
    let image = image::load_from_memory(&clipboard(cx)).unwrap().into_rgba8();
    assert_eq!(image.dimensions(), (240, 180));
    assert_eq!(image.get_pixel(120, 90).0, [0, 0, 0, 255]);
}

#[gpui::test]
fn a_second_click_on_save_cannot_open_the_saved_file(cx: &mut TestAppContext) {
    let (_dir, path) = TempSocketDir::new("preview");
    let server = UnixListener::bind(&path).unwrap();
    let save = saves_one_png(server.try_clone().unwrap());
    let model = test_model(LauncherClient::with_socket(path), cx);
    let mut view = draft(&model, cx);
    let position = view.debug_bounds("Save").unwrap().center();
    click(&mut view, "Save");
    let png = save.join().unwrap();
    assert!(view.debug_bounds("Open").unwrap().contains(&position));
    let open = thread::spawn(move || {
        let (stream, _) = server.accept().unwrap();
        let mut stream = BufReader::new(stream);
        let mut line = String::new();
        stream.read_line(&mut line).unwrap();
        let request: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(request["op"], "open_screenshot");
        assert_eq!(request["name"], "screenshot-20261204-120000.png");
        stream.get_mut().write_all(b"{\"ok\":true}\n").unwrap();
    });
    view.simulate_event(MouseDownEvent {
        position,
        button: MouseButton::Left,
        modifiers: Default::default(),
        click_count: 2,
        first_mouse: false,
    });
    view.simulate_event(MouseUpEvent {
        position,
        button: MouseButton::Left,
        modifiers: Default::default(),
        click_count: 2,
    });
    view.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_some()));
    assert!(cx.read_from_clipboard().is_none());
    click(&mut view, "Copy");
    assert_eq!(png, clipboard(cx));
    click(&mut view, "Open");
    open.join().unwrap();
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_none()));
}

#[gpui::test]
fn a_stale_preview_cannot_copy_a_draft(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut view = draft(&model, cx);
    let handle = model.update(cx, |m, _| m.screenshot_notice.take());
    click(&mut view, "Copy");
    assert!(cx.read_from_clipboard().is_none());
    model.update(cx, |m, _| {
        m.screenshot_notice = handle;
        m.snapshot.locked = true;
    });
    click(&mut view, "Copy");
    assert!(cx.read_from_clipboard().is_none());
}

#[gpui::test]
fn a_save_error_leaves_the_draft_and_its_actions_available(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut view = draft(&model, cx);
    click(&mut view, "Save");
    cx.executor().advance_clock(Duration::from_secs(20));
    cx.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_some()));
    assert!(cx.read_from_clipboard().is_none());
    let tree = crowbar_ui::assert_window_tree(&mut view);
    assert!(tree.find(Role::Status, "Save failed").is_some());
    for name in ["Save", "Copy", "Edit", "Close"] {
        assert!(!tree.find(Role::Button, name).unwrap().disabled);
    }
    click(&mut view, "Copy");
    assert!(image::load_from_memory(&clipboard(cx)).is_ok());
}
