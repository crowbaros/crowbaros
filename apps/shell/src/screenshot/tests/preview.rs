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
    for name in [first, "Copy", "Edit", "Pin", "Ask", "Close"] {
        let b = view.debug_bounds(name).unwrap_or_else(|| panic!("{name}"));
        assert!(
            b.left() >= px(2.)
                && b.right() <= frame.width - px(2.)
                && b.top() >= px(2.)
                && b.bottom() <= frame.height - px(2.),
            "{name} at {b:?} in {frame:?}"
        );
        assert!(
            b.size.width >= px(if matches!(name, "Close" | "Pin") { 22. } else { 36. }) && b.size.height >= px(22.),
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
        cx.executor().advance_clock(Duration::from_millis(500));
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
    let position = view.debug_bounds("Save").unwrap().center();
    view.simulate_mouse_move(position, None, Default::default());
    view.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(20));
    cx.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_some()));
    assert!(cx.read_from_clipboard().is_none());
    let tree = crowbar_ui::assert_window_tree(&mut view);
    assert!(tree.find(Role::Status, "Save failed").is_some());
    for name in ["Save", "Copy", "Edit", "Ask", "Close"] {
        assert!(!tree.find(Role::Button, name).unwrap().disabled);
    }
    click(&mut view, "Copy");
    assert!(image::load_from_memory(&clipboard(cx)).is_ok());
}

#[test]
fn the_smallest_preview_keeps_the_thumbnail_and_each_result_legible() {
    use super::super::{Saved, notice};
    use gpui::{FontWeight, TestDispatcher, TextRun, font};
    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    display(&cx, 213, 133);
    let model = test_model(LauncherClient::default(), &mut cx);
    let picture = Saved::encode(super::editor().document, (0, 0)).unwrap();
    let results = [
        (false, None, "Unsaved draft"),
        (false, Some(true), "Screenshot copied"),
        (false, Some(false), "Copy failed"),
        (true, None, "Screenshot saved"),
        (true, Some(true), "Saved and copied"),
        (true, Some(false), "Saved · Copy failed"),
    ];
    for (pixels, (file, copied, message)) in crate::ui::text_sizes::WALK
        .into_iter()
        .flat_map(|pixels| results.map(|result| (pixels, result)))
    {
        let p = crate::ui::display_palette(crate::ui::text_sizes::set(&model, pixels, &mut cx), 213.);
        let mut saved = picture.clone();
        saved.name = file.then(|| "screenshot-20261204-120000.png".into());
        saved.copied = copied;
        cx.update(|cx| notice(&model, Some(saved), cx));
        let handle = model.read_with(&cx, |m, _| m.screenshot_notice.unwrap());
        let mut view = VisualTestContext::from_window(handle, &cx);
        view.run_until_parked();
        fits(&mut view, 213, 133, if file { "Open" } else { "Save" });
        let thumbnail = view.debug_bounds("Screenshot thumbnail").unwrap();
        assert!(thumbnail.left() >= px(2.) && thumbnail.size.width >= px(32.) && thumbnail.size.height >= px(32.));
        let tree = crowbar_ui::assert_window_tree(&mut view);
        let b = tree.find(Role::Status, message).unwrap().bounds.unwrap();
        let width = view.update(|w, _| {
            let mut face = font(crowbar_ui::FONT_UI);
            face.weight = FontWeight::SEMIBOLD;
            let run = TextRun {
                font: face,
                len: message.len(),
                ..Default::default()
            };
            w.text_system()
                .shape_line(message.into(), p.interface.px(12.), &[run], None)
                .width()
        });
        assert!(
            f64::from(f32::from(width)) <= b.x1 - b.x0,
            "{pixels}: {message} needs {width:?}, got {b:?}"
        );
        assert!(b.x0 >= f64::from(f32::from(thumbnail.right())));
    }
}

#[gpui::test]
fn a_preview_expires_five_seconds_after_the_pointer_leaves_its_window(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut view = draft(&model, cx);
    click(&mut view, "Copy");
    let position = view.debug_bounds("Copy").unwrap().center();
    view.simulate_mouse_move(position, None, Default::default());
    view.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(15));
    cx.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_some()));
    view.simulate_event(gpui::MouseExitEvent {
        position,
        pressed_button: None,
        modifiers: Default::default(),
    });
    view.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(4));
    cx.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_some()));
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_none()));
}

#[gpui::test]
fn an_idle_draft_ignores_other_displays_and_does_not_redraw(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut view = draft(&model, cx);
    let handle = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
    let frame = view.update(|w, _| w.bounds().size);
    let before = cx.frame_wake_count(handle);
    cx.simulate_display_added(DisplayId::new(2), None);
    cx.simulate_display_geometry_change(
        DisplayId::new(2),
        Bounds::new(point(px(1280.), px(0.)), size(px(213.), px(133.))),
        None,
    );
    cx.simulate_display_refresh_interval_change(DisplayId::new(1), Some(Duration::from_millis(16)));
    cx.run_until_parked();
    assert_eq!(view.update(|w, _| w.bounds().size), frame);
    assert_eq!(cx.frame_wake_count(handle), before);
}

#[gpui::test]
fn a_failed_capture_only_offers_close_and_never_reuses_the_previous_draft(cx: &mut TestAppContext) {
    display(cx, 213, 133);
    let model = test_model(LauncherClient::default(), cx);
    let _draft = draft(&model, cx);
    let previous = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
    cx.update(|cx| super::super::notice(&model, None, cx));
    let handle = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
    assert_ne!(handle, previous);
    let mut view = VisualTestContext::from_window(handle, cx);
    view.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut view);
    assert!(tree.find(Role::Status, "Capture failed").is_some());
    for label in ["Save", "Open", "Edit", "Copy", "Ask"] {
        assert!(tree.find(Role::Button, label).is_none());
    }
    click(&mut view, "Close");
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_none()));
    assert!(cx.read_from_clipboard().is_none());
}

#[gpui::test]
fn an_action_dispatched_before_the_saving_message_cannot_copy_or_close(cx: &mut TestAppContext) {
    let (_dir, path) = TempSocketDir::new("pending-preview");
    let save = saves_one_png(UnixListener::bind(&path).unwrap());
    let model = test_model(LauncherClient::with_socket(path), cx);
    let mut view = draft(&model, cx);
    let positions = ["Save", "Copy", "Close"].map(|label| view.debug_bounds(label).unwrap().center());
    view.update(|w, cx| {
        for position in positions {
            w.dispatch_event(
                gpui::PlatformInput::MouseDown(MouseDownEvent {
                    position,
                    button: MouseButton::Left,
                    modifiers: Default::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            w.dispatch_event(
                gpui::PlatformInput::MouseUp(MouseUpEvent {
                    position,
                    button: MouseButton::Left,
                    modifiers: Default::default(),
                    click_count: 1,
                }),
                cx,
            );
        }
    });
    view.run_until_parked();
    let png = save.join().unwrap();
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_some()));
    assert!(cx.read_from_clipboard().is_none());
    assert!(view.debug_bounds("Open").is_some());
    click(&mut view, "Copy");
    assert_eq!(png, clipboard(cx));
}

#[gpui::test]
fn a_fractional_display_scale_gives_the_preview_room_by_its_true_width(cx: &mut TestAppContext) {
    cx.simulate_display_geometry_change(
        DisplayId::new(1),
        Bounds::new(point(px(0.), px(0.)), size(px(512.), px(384.))),
        Some(size(DevicePixels(1024), DevicePixels(768))),
    );
    cx.run_until_parked();
    let model = test_model(LauncherClient::default(), cx);
    let p = crate::ui::text_sizes::set(&model, 20, cx);
    let mut view = draft(&model, cx);
    view.simulate_scale_factor_change(1.25);
    view.run_until_parked();
    let asked = view.update(|w, _| w.bounds().size);
    view.simulate_resize(asked);
    view.run_until_parked();
    assert_eq!(view.update(|w, _| w.viewport_size()), size(p.grow(384.), p.grow(72.)));
    assert_eq!(view.debug_bounds("Save").unwrap().size.height, p.grow(26.));
}

#[test]
fn a_draft_preview_grows_with_text_size_and_keeps_its_result_and_actions_whole() {
    use crate::ui::{bar_strip, text_sizes};
    use gpui::Font;

    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    let mut heights = Vec::new();
    for pixels in text_sizes::WALK {
        display(&cx, 1280, 800);
        let model = test_model(LauncherClient::default(), &mut cx);
        let p = text_sizes::set(&model, pixels, &mut cx);
        let text = p.text_size();
        let mut view = draft(&model, &mut cx);
        let frame = view.update(|w, _| w.bounds().size);
        assert_eq!(frame, size(px(text.grow(384.)), px(text.grow(72.))), "{pixels}");
        assert!(frame.height + px(bar_strip(text, 1280.) + DOCK_HEIGHT + 8.) <= px(800.));
        view.simulate_resize(frame);
        view.run_until_parked();
        let scale = f64::from(view.update(|w, _| w.scale_factor()));
        let mut seen: Vec<Bounds<gpui::Pixels>> = vec![];
        for name in ["Save", "Copy", "Edit", "Ask", "Pin", "Close"] {
            let b = view.debug_bounds(name).unwrap_or_else(|| panic!("{name}"));
            assert!(
                b.left() >= px(2.)
                    && b.right() <= frame.width - px(2.)
                    && b.top() >= px(2.)
                    && b.bottom() <= frame.height - px(2.),
                "{pixels}: {name} at {b:?} in {frame:?}"
            );
            assert_eq!(b.size.height, p.grow(26.), "{pixels}: {name}");
            assert!(
                seen.iter().all(|other| !b.intersects(other)),
                "{pixels}: {name} over {seen:?}"
            );
            if name != "Close" {
                let needed = text_sizes::shaped(&mut view, name, p.interface.font(), p.interface.px(13.));
                assert!(
                    f64::from(f32::from(b.size.width)) * scale >= needed,
                    "{pixels}: {name} needs {needed} in {b:?}"
                );
            }
            seen.push(b);
        }
        let report = crowbar_ui::assert_window_tree(&mut view);
        let status = report.find(Role::Status, "Unsaved draft").unwrap().bounds.unwrap();
        let emphasis = Font {
            weight: p.interface.emphasis(),
            ..p.interface.font()
        };
        let needed = text_sizes::shaped(&mut view, "Unsaved draft", emphasis, p.interface.px(13.));
        assert!(
            status.width() >= needed,
            "{pixels}: the result needs {needed} in {status:?}"
        );
        assert_eq!(status.height(), f64::from(f32::from(p.grow(26.))) * scale);
        heights.push(f64::from(f32::from(frame.height)));
        click(&mut view, "Close");
        assert!(model.read_with(&cx, |m, _| m.screenshot_notice.is_none()));
    }
    assert!(text_sizes::grows(&heights), "{heights:?}");
}
