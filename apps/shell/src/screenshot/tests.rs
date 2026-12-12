// SPDX-License-Identifier: MIT
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixListener,
    sync::Arc,
    thread,
};

use gpui::{
    ClipboardEntry, ClipboardItem, Entity, ImageFormat, MouseButton, TestAppContext, VisualTestContext, point, px, size,
};
use image::{Rgba, RgbaImage};
use tiny_skia::Point as Pt;

use super::{
    Frame, Overlay, Screen, Target,
    document::{Document, Shape},
    editor::{Editor, Tool},
    open,
};
use crate::{
    compositor::{CompositorClient, test_support::scripted},
    launcher_client::LauncherClient,
    model::Model,
    tests::{TempSocketDir, test_model},
    ui,
};

const BASE: Rgba<u8> = Rgba([100, 170, 210, 255]);

fn pixels(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_pixel(w, h, BASE)
}

fn editor() -> Editor {
    Editor::new(Document::new(Arc::new(pixels(160, 120))))
}

fn draw(editor: &mut Editor, tool: Tool, a: Pt, b: Pt) {
    editor.choose(tool);
    editor.begin(a, 2.);
    editor.motion(b, false, false);
    editor.finish();
}

#[test]
fn the_preview_and_the_flattened_png_keep_the_same_marks_and_the_original_is_untouched() {
    use Tool::*;
    for tool in [
        Arrow,
        Line,
        Pen,
        Highlighter,
        Number,
        Rectangle,
        Ellipse,
        Spotlight,
        Redact,
    ] {
        let mut editor = editor();
        editor.choose(tool);
        editor.begin(Pt::from_xy(30., 30.), 1.);
        editor.motion(Pt::from_xy(125., 90.), false, false);
        let preview = editor.picture().render().unwrap();
        assert_ne!(preview, editor.picture().source, "{tool:?}");
        editor.finish();
        assert_eq!(editor.tool, Select);
        let flat = editor.picture().render().unwrap();
        let png = crate::capture::png(&flat).unwrap();
        assert_eq!(image::load_from_memory(&png).unwrap().into_rgba8(), *preview);
        assert_eq!(*editor.picture().source, pixels(160, 120));
        editor.history(false);
        assert_eq!(editor.picture().render().unwrap(), editor.picture().source);
        editor.history(true);
        assert_eq!(editor.picture().render().unwrap(), preview);
    }
}

#[test]
fn redaction_covers_edge_pixels_and_a_reversed_crop_keeps_it_in_place() {
    let mut e = editor();
    draw(&mut e, Tool::Redact, Pt::from_xy(52.1, 40.1), Pt::from_xy(15.9, 23.9));
    draw(&mut e, Tool::Crop, Pt::from_xy(65., 51.), Pt::from_xy(10., 20.));
    let result = e.picture().render().unwrap();
    assert_eq!(result.dimensions(), (55, 31));
    for (x, y, pixel) in result.enumerate_pixels() {
        let hidden = (5..=42).contains(&x) && (3..=20).contains(&y);
        assert_eq!(*pixel, if hidden { Rgba([0, 0, 0, 255]) } else { BASE });
    }
    e.history(false);
    assert_eq!(e.picture().render().unwrap().dimensions(), (160, 120));
    draw(&mut e, Tool::Number, Pt::from_xy(25., 35.), Pt::from_xy(25., 35.));
    assert!(!e.document.can_redo());
}

#[test]
fn moving_resizing_recoloring_and_deleting_are_individual_undo_steps() {
    let mut e = editor();
    let a = Pt::from_xy(10., 10.);
    let b = Pt::from_xy(50., 50.);
    draw(&mut e, Tool::Rectangle, a, b);
    e.begin(Pt::from_xy(30., 30.), 2.);
    e.motion(Pt::from_xy(40., 30.), false, false);
    e.finish();
    assert_eq!(e.picture().layers[0].start, Pt::from_xy(20., 10.));
    e.begin(Pt::from_xy(60., 50.), 2.);
    e.motion(Pt::from_xy(100., 90.), false, false);
    e.finish();
    assert_eq!(e.picture().layers[0].end, Pt::from_xy(100., 90.));
    e.color(0xffffff);
    e.delete();
    assert!(e.picture().layers.is_empty());
    e.history(false);
    assert_eq!(e.picture().layers[0].color, 0xffffff);
    e.history(false);
    assert_ne!(e.picture().layers[0].color, 0xffffff);
    e.history(false);
    assert_eq!(e.picture().layers[0].end, Pt::from_xy(60., 50.));
    e.history(false);
    assert_eq!(e.picture().layers[0].start, a);
}

#[test]
fn zoom_follows_the_pointer_and_does_not_change_export_resolution() {
    let mut e = editor();
    let window = Pt::from_xy(1280., 800.);
    let pointer = Pt::from_xy(600., 400.);
    let at = e.viewport(window).image(pointer);
    e.zoom_at(window, pointer, 1.5);
    assert!(e.viewport(window).image(pointer).distance(at) < 0.001);
    e.pan_from(pointer);
    e.motion(pointer + Pt::from_xy(8., 10.), false, false);
    e.finish();
    assert_eq!(e.viewport(window).screen(at), Pt::from_xy(608., 410.));
    assert_eq!(e.picture().render().unwrap().dimensions(), (160, 120));
}

fn show(model: &Entity<Model>, cx: &mut TestAppContext) -> VisualTestContext {
    let target = Target {
        output: "Virtual-1".into(),
        width: 800,
        height: 600,
        scale_120: 180,
        windows: vec![[100, 80, 320, 240]],
    };
    let frame = Frame::from_pixels(target, pixels(1200, 900)).unwrap();
    cx.update(|cx| {
        ui::bind_keys(cx);
        crowbar_ui::bind_text_input_keys(cx);
        open(model, frame, cx).unwrap();
    });
    window(model, cx)
}

fn window(model: &Entity<Model>, cx: &TestAppContext) -> VisualTestContext {
    let handle = model.read_with(cx, |m, _| m.popover::<Overlay>().unwrap());
    let visual = VisualTestContext::from_window(*handle, cx);
    visual.simulate_resize(size(px(800.), px(600.)));
    visual.run_until_parked();
    visual
}

fn drag(win: &mut VisualTestContext, start: (f32, f32), end: (f32, f32)) {
    let left = MouseButton::Left;
    let end = point(px(end.0), px(end.1));
    win.simulate_mouse_down(point(px(start.0), px(start.1)), left, Default::default());
    win.simulate_mouse_move(end, left, Default::default());
    win.simulate_mouse_up(end, left, Default::default());
    win.run_until_parked();
}

fn clipboard(cx: &TestAppContext) -> Vec<u8> {
    let item = cx.read_from_clipboard().unwrap();
    let [ClipboardEntry::Image(image)] = item.entries() else {
        panic!("missing image")
    };
    assert_eq!(image.format, ImageFormat::Png);
    image.bytes.clone()
}

fn saves_one_png(socket: UnixListener) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let (stream, _) = socket.accept().unwrap();
        let mut stream = BufReader::new(stream);
        let mut line = String::new();
        stream.read_line(&mut line).unwrap();
        let request: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(request["op"], "save_screenshot");
        let mut png = vec![0; request["bytes"].as_u64().unwrap() as usize];
        stream.read_exact(&mut png).unwrap();
        stream
            .get_mut()
            .write_all(b"{\"ok\":true,\"name\":\"screenshot-20261204-120000.png\"}\n")
            .unwrap();
        png
    })
}

#[gpui::test]
fn edit_first_keeps_the_original_private_and_copy_only_needs_no_launcher(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_keystrokes("e");
    drag(&mut win, (200., 150.), (360., 270.));
    assert!(cx.read_from_clipboard().is_none());
    win.simulate_keystrokes("d");
    drag(&mut win, (380., 280.), (420., 320.));
    win.simulate_keystrokes("ctrl-c");
    let image = image::load_from_memory(&clipboard(cx)).unwrap().into_rgba8();
    assert_eq!(image.dimensions(), (240, 180));
    assert_eq!(*image.get_pixel(120, 90), Rgba([0, 0, 0, 255]));
    assert_eq!(*image.get_pixel(0, 0), BASE);
    model.read_with(cx, |m, _| {
        assert!(m.active_popover.is_none());
        assert!(m.screenshot_notice.is_some());
    });
}

#[gpui::test]
fn typing_shortcut_letters_in_a_label_only_changes_the_text(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_keystrokes("a");
    win.simulate_click(point(px(200.), px(150.)), Default::default());
    win.run_until_parked();
    win.simulate_keystrokes("t");
    win.simulate_click(point(px(270.), px(200.)), Default::default());
    win.run_until_parked();
    win.update(|w, cx| {
        use gpui::Focusable;
        let view = w.root::<Overlay>().unwrap().unwrap();
        let Screen::Edit(e) = &view.read(cx).screen else {
            panic!("missing editor")
        };
        let input = &e.label.as_ref().expect("label field open").input;
        assert!(
            input.focus_handle(cx).is_focused(w),
            "text field must have keyboard focus"
        );
    });
    win.simulate_input("redact");
    win.update(|w, cx| {
        let view = w.root::<Overlay>().unwrap().unwrap();
        let Screen::Edit(e) = &view.read(cx).screen else {
            panic!("missing editor")
        };
        assert_eq!(e.label.as_ref().unwrap().input.read(cx).text(), "redact");
    });
    win.simulate_keystrokes("enter");
    win.update(|w, cx| {
        let view = w.root::<Overlay>().unwrap().unwrap();
        let Screen::Edit(e) = &view.read(cx).screen else {
            panic!("not editing")
        };
        assert!(e.label.is_none());
        assert_eq!(e.picture().layers.len(), 1);
        assert!(matches!(&e.picture().layers[0].shape,Shape::Text {text,..} if text.as_ref()=="redact"));
        assert!(!e.picture().render().unwrap().pixels().all(|pixel| *pixel == BASE));
    });
    win.simulate_keystrokes("escape");
    assert!(cx.read_from_clipboard().is_none());
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none() && m.screenshot_notice.is_none()));
}

#[gpui::test]
fn a_smart_drag_saves_and_copies_the_same_png_on_release(cx: &mut TestAppContext) {
    let (_dir, path) = TempSocketDir::new("smart-shot");
    let peer = saves_one_png(UnixListener::bind(&path).unwrap());
    let model = test_model(LauncherClient::with_socket(path), cx);
    let mut win = show(&model, cx);
    drag(&mut win, (520., 315.), (260., 150.));
    let png = clipboard(cx);
    assert_eq!(peer.join().unwrap(), png);
    assert_eq!(image::load_from_memory(&png).unwrap().into_rgba8(), pixels(390, 248));
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_some()));
}

#[gpui::test]
fn save_only_leaves_the_clipboard_alone_and_reopening_keeps_history(cx: &mut TestAppContext) {
    let (_dir, path) = TempSocketDir::new("edit-shot");
    let peer = saves_one_png(UnixListener::bind(&path).unwrap());
    let model = test_model(LauncherClient::with_socket(path), cx);
    let previous = ClipboardItem::new_string("previous".into());
    cx.write_to_clipboard(previous.clone());
    let mut win = show(&model, cx);
    win.simulate_keystrokes("e");
    drag(&mut win, (200., 150.), (360., 270.));
    win.simulate_keystrokes("r");
    drag(&mut win, (380., 280.), (420., 320.));
    win.simulate_keystrokes("ctrl-s");
    let handle = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
    assert_eq!(cx.read_from_clipboard(), Some(previous));
    let png = peer.join().unwrap();
    let saved = image::load_from_memory(&png).unwrap().into_rgba8();
    assert_ne!(saved, pixels(240, 180));
    let (compositor, target) = scripted(vec![(
        r#"{"op":"prepare_screenshot"}"#,
        &[r#"{"reply":"screenshot","output":"Virtual-1","width":800,"height":600,"scale_120":180,"windows":[]}"#],
    )]);
    model.update(cx, |m, _| {
        m.compositor = CompositorClient::from_adapter(Arc::new(compositor));
    });
    let mut notice = VisualTestContext::from_window(handle, cx);
    notice.run_until_parked();
    let edit = notice.debug_bounds("Edit").unwrap().center();
    notice.simulate_click(edit, Default::default());
    notice.run_until_parked();
    let mut reopened = window(&model, cx);
    target.join().unwrap();
    reopened.simulate_keystrokes("ctrl-z ctrl-c");
    assert_eq!(
        image::load_from_memory(&clipboard(cx)).unwrap().into_rgba8(),
        pixels(240, 180)
    );
}

#[gpui::test]
fn a_failed_quick_save_keeps_the_selected_pixels_for_copy_or_retry(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    drag(&mut win, (400., 260.), (550., 290.));
    assert!(cx.read_from_clipboard().is_none());
    win.simulate_mouse_move(point(px(100.), px(100.)), None, Default::default());
    win.simulate_keystrokes("ctrl-c");
    assert_eq!(
        image::load_from_memory(&clipboard(cx)).unwrap().into_rgba8(),
        pixels(225, 45)
    );
}

#[gpui::test]
fn the_guide_does_not_swallow_a_drag_near_the_bottom_edge(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_keystrokes("e");
    drag(&mut win, (390., 560.), (540., 600.));
    win.simulate_keystrokes("ctrl-c");
    assert_eq!(
        image::load_from_memory(&clipboard(cx)).unwrap().into_rgba8(),
        pixels(225, 60)
    );
}

#[gpui::test]
fn escape_cancels_a_drag_and_lock_discards_the_editor_and_last_selection(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    let left = MouseButton::Left;
    win.simulate_mouse_down(point(px(245.), px(130.)), left, Default::default());
    win.simulate_mouse_move(point(px(440.), px(380.)), left, Default::default());
    win.simulate_keystrokes("escape");
    win.simulate_mouse_up(point(px(440.), px(380.)), left, Default::default());
    win.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.last_region.is_none() && m.active_popover.is_some()));
    win.simulate_keystrokes("e");
    drag(&mut win, (240., 150.), (450., 390.));
    win.simulate_keystrokes("a");
    win.simulate_mouse_down(point(px(320.), px(270.)), left, Default::default());
    win.simulate_mouse_move(point(px(390.), px(310.)), left, Default::default());
    win.simulate_keystrokes("escape");
    win.simulate_mouse_up(point(px(390.), px(310.)), left, Default::default());
    win.run_until_parked();
    win.update(|w, cx| {
        let view = w.root::<Overlay>().unwrap().unwrap();
        let Screen::Edit(e) = &view.read(cx).screen else {
            panic!("not editing")
        };
        assert!(e.picture().layers.is_empty());
    });
    assert!(model.read_with(cx, |m, _| m.last_region.is_some()));
    model.update(cx, |m, _| m.snapshot.locked = true);
    cx.update(|cx| {
        crate::lock::set_lock_screen(&model, true, cx);
        super::start(&model, cx);
    });
    cx.run_until_parked();
    assert!(cx.read_from_clipboard().is_none());
    model.read_with(cx, |m, _| {
        assert!(m.active_popover.is_none());
        assert!(m.last_region.is_none());
        assert!(m.screenshot_notice.is_none());
        assert!(m.pending_screenshot.is_none());
    });
}
