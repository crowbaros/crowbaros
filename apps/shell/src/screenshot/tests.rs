// SPDX-License-Identifier: MIT
mod cards;
mod editing;
mod pins;
mod precision;
mod preview;
mod recent;
mod selection;
mod spelling;

use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixListener,
    sync::Arc,
    thread,
};

use crowbar_markup::{Document, Point as Pt, Shape};
use gpui::{
    ClipboardEntry, ClipboardItem, Entity, ImageFormat, MouseButton, TestAppContext, VisualTestContext, point, px, size,
};
use image::{Rgba, RgbaImage};

use super::{
    Frame, Overlay, Screen, Target,
    editor::{Editor, Tool, canvas},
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
    Editor::new(Document::new(Arc::new(pixels(160, 120)), 1., super::editor::FONT))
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
        assert_eq!(editor.tool, tool);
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
    e.choose(Tool::Select);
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
    let at = e.viewport(canvas(window, Default::default())).image(pointer);
    e.zoom_at(canvas(window, Default::default()), pointer, 1.5);
    assert!(
        e.viewport(canvas(window, Default::default()))
            .image(pointer)
            .distance(at)
            < 0.001
    );
    e.pan_from(pointer);
    e.motion(pointer + Pt::from_xy(8., 10.), false, false);
    e.finish();
    assert_eq!(
        e.viewport(canvas(window, Default::default())).screen(at),
        Pt::from_xy(608., 410.)
    );
    assert_eq!(e.picture().render().unwrap().dimensions(), (160, 120));
}

fn show(model: &Entity<Model>, cx: &mut TestAppContext) -> VisualTestContext {
    let target = Target {
        output: "Virtual-1".into(),
        width: 800,
        height: 600,
        scale_120: 180,
        pointer: None,
        windows: vec![[100, 80, 320, 240]],
        window_ids: Vec::new(),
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
    let handle = model.read_with(cx, |m, _| super::overlay(m).unwrap());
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
    save_png_with(socket, || {})
}

fn save_png_with(socket: UnixListener, before_reply: impl FnOnce() + Send + 'static) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let (stream, _) = socket.accept().unwrap();
        let mut stream = BufReader::new(stream);
        let mut line = String::new();
        stream.read_line(&mut line).unwrap();
        let request: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(request["op"], "save_screenshot");
        let mut png = vec![0; request["bytes"].as_u64().unwrap() as usize];
        stream.read_exact(&mut png).unwrap();
        before_reply();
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
        assert!(super::overlay(m).is_none());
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
        let input = &e.label.as_ref().expect("label field open").input.field;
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
        assert_eq!(e.label.as_ref().unwrap().input.field.read(cx).text(), "redact");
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
    click(&mut win, "Cancel");
    assert!(cx.read_from_clipboard().is_none());
    assert!(model.read_with(cx, |m, _| super::overlay(m).is_none() && m.screenshot_notice.is_none()));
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
    click(&mut notice, "Edit");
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
        assert!(super::overlay(m).is_none());
        assert!(m.last_region.is_none());
        assert!(m.screenshot_notice.is_none());
        assert!(m.pending_screenshot.is_none());
    });
}

fn click(win: &mut VisualTestContext, selector: &'static str) {
    let rect = win
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("no {selector} control"));
    win.simulate_click(rect.center(), Default::default());
    win.run_until_parked();
}

#[gpui::test]
fn the_mouse_can_edit_undo_and_copy_from_a_compact_display(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    click(&mut win, "Edit before saving");
    drag(&mut win, (230., 120.), (430., 320.));
    win.simulate_resize(size(px(480.), px(400.)));
    win.run_until_parked();
    for label in [
        "Drawing tools",
        "Color and size",
        "Fit to screen",
        "Undo",
        "Redo",
        "Cancel",
        "Copy",
        "Save",
        "Copy and save",
    ] {
        let bounds = win.debug_bounds(label).unwrap();
        assert!(
            bounds.left() >= px(0.)
                && bounds.right() <= px(480.)
                && bounds.top() >= px(0.)
                && bounds.bottom() <= px(400.),
            "{label}: {bounds:?}"
        );
    }
    let top = ["Drawing tools", "Redo", "Shortcuts"]
        .into_iter()
        .map(|id| win.debug_bounds(id).unwrap().bottom())
        .max()
        .unwrap();
    let bottom = ["Cancel", "Copy", "Copy and save"]
        .into_iter()
        .map(|id| win.debug_bounds(id).unwrap().top())
        .min()
        .unwrap();
    win.update(|w, cx| {
        let view = w.root::<Overlay>().unwrap().unwrap();
        let Screen::Edit(e) = &view.read(cx).screen else {
            panic!("not editing")
        };
        let viewport = e.viewport(canvas(crate::capture_ui::window_size(w), Default::default()));
        for (handle, _) in e.crop_handles(viewport) {
            assert!(
                px(handle.y - 5.) > top && px(handle.y + 5.) < bottom,
                "handle {handle:?}, {top:?} to {bottom:?}"
            );
        }
    });
    click(&mut win, "Drawing tools");
    for tool in ["Select", "Text", "Arrow", "Redact"] {
        let bounds = win.debug_bounds(tool).unwrap();
        assert!(
            bounds.left() >= px(0.)
                && bounds.right() <= px(480.)
                && bounds.top() >= px(0.)
                && bounds.bottom() <= px(400.)
        );
    }
    click(&mut win, "Redact");
    drag(&mut win, (210., 160.), (270., 240.));
    click(&mut win, "Undo");
    click(&mut win, "Redo");
    click(&mut win, "Drawing tools");
    click(&mut win, "Sample");
    win.simulate_click(point(px(240.), px(200.)), Default::default());
    win.run_until_parked();
    win.update(|w, cx| {
        let view = w.root::<Overlay>().unwrap().unwrap();
        let Screen::Edit(e) = &view.read(cx).screen else {
            panic!("not editing")
        };
        assert_eq!(e.color, 0);
    });
    click(&mut win, "Copy");
    let image = image::load_from_memory(&clipboard(cx)).unwrap().into_rgba8();
    assert_eq!(*image.get_pixel(150, 150), Rgba([0, 0, 0, 255]));
    assert_eq!(*image.get_pixel(0, 0), BASE);
}

#[gpui::test]
fn hovering_pauses_preview_expiry_and_copy_reuses_the_full_png(cx: &mut TestAppContext) {
    use std::time::Duration;

    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_keystrokes("e ctrl-a");
    win.simulate_keystrokes("ctrl-c");
    let png = clipboard(cx);
    let handle = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
    cx.write_to_clipboard(ClipboardItem::new_string("other text".into()));
    let mut notice = VisualTestContext::from_window(handle, cx);
    notice.simulate_resize(size(px(320.), px(82.)));
    notice.run_until_parked();
    notice.simulate_mouse_move(point(px(100.), px(55.)), None, Default::default());
    notice.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(9));
    cx.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_some()));
    click(&mut notice, "Copy");
    assert_eq!(png, clipboard(cx));
    assert_eq!(
        image::load_from_memory(&png).unwrap().into_rgba8().dimensions(),
        (1200, 900)
    );
    notice.simulate_mouse_move(point(px(350.), px(100.)), None, Default::default());
    notice.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(4));
    cx.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_some()));
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_none()));
}

#[gpui::test]
fn resizing_during_selection_keeps_the_visible_region_aligned_with_the_frozen_pixels(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_resize(size(px(600.), px(450.)));
    win.run_until_parked();
    win.simulate_keystrokes("r e");
    drag(&mut win, (310., 300.), (150., 120.));
    assert!(cx.read_from_clipboard().is_none());
    win.simulate_click(point(px(200.), px(200.)), Default::default());
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-c");
    assert_eq!(
        image::load_from_memory(&clipboard(cx))
            .unwrap()
            .into_rgba8()
            .dimensions(),
        (320, 360)
    );
}

#[test]
fn crop_handles_move_only_the_chosen_edges_and_undo_restores_hidden_pixels() {
    let mut e = editor();
    let viewport = e.viewport(canvas(Pt::from_xy(800., 600.), Default::default()));
    let handles = e.crop_handles(viewport);
    assert_eq!(handles.len(), 8);
    for (at, side) in handles {
        assert!(e.begin_recrop(viewport, at));
        e.motion(viewport.image(at) - super::editor::times(side, 12.), false, false);
        let expected = e.crop_box().unwrap();
        e.finish();
        let crop = e.picture().crop;
        assert_eq!(crop.width, if side.x == 0. { 160 } else { 148 });
        assert_eq!(crop.height, if side.y == 0. { 120 } else { 108 });
        assert_eq!(crop.width, expected.width() as u32);
        assert_eq!(crop.height, expected.height() as u32);
        assert_eq!(crop.x, if side.x < 0. { 12 } else { 0 });
        assert_eq!(crop.y, if side.y < 0. { 12 } else { 0 });
        e.history(false);
        assert_eq!(e.picture().render().unwrap(), e.picture().source);
    }
}

#[test]
fn cutting_both_axes_preserves_the_remaining_pixels_and_moves_redaction_with_them() {
    let original = Arc::new(RgbaImage::from_fn(20, 16, |x, y| Rgba([x as u8, y as u8, 160, 255])));
    let mut e = Editor::new(Document::new(original.clone(), 1., super::editor::FONT));
    draw(&mut e, Tool::Redact, Pt::from_xy(10., 7.), Pt::from_xy(16., 14.));
    draw(&mut e, Tool::Crop, Pt::from_xy(2., 2.), Pt::from_xy(19., 15.));
    let cropped = e.picture().render().unwrap();
    draw(&mut e, Tool::Cut, Pt::from_xy(5., 7.), Pt::from_xy(4., 4.));
    draw(&mut e, Tool::Cut, Pt::from_xy(5., 3.), Pt::from_xy(8., 3.));
    let cut = e.picture().render().unwrap();
    assert_eq!(cut.dimensions(), (14, 10));
    for (x, y, p) in cut.enumerate_pixels() {
        let sx = x + 2 + if x < 3 { 0 } else { 3 };
        let sy = y + 2 + if y < 2 { 0 } else { 3 };
        if (10..16).contains(&sx) && (7..14).contains(&sy) {
            assert_eq!(*p, Rgba([0, 0, 0, 255]));
        } else {
            assert_eq!(p, original.get_pixel(sx, sy));
        }
    }
    e.history(false);
    e.history(false);
    assert_eq!(e.picture().render().unwrap(), cropped);
    e.history(true);
    e.history(true);
    assert_eq!(e.picture().render().unwrap(), cut);
    e.begin(Pt::from_xy(9., 6.), 1.);
    e.finish();
    e.delete();
    assert_eq!(e.picture().render().unwrap().get_pixel(7, 4), original.get_pixel(12, 9));
}

#[test]
fn intersecting_inserted_strips_preserve_each_rgba_byte_around_the_gap() {
    let source = RgbaImage::from_fn(2, 2, |x, y| {
        let n = (x + 2 * y) as u8;
        Rgba([n, n + 10, n + 20, n + 30])
    });
    let mut e = Editor::new(Document::new(Arc::new(source.clone()), 1., super::editor::FONT));
    for end in [Pt::from_xy(2., 1.), Pt::from_xy(1., 2.)] {
        e.choose(Tool::Cut);
        e.choose(Tool::Cut);
        e.begin(Pt::from_xy(1., 1.), 0.);
        e.motion(end, false, false);
        e.finish();
    }
    let result = e.picture().render().unwrap();
    assert_eq!(result.dimensions(), (3, 3));
    for (x, y, pixel) in result.enumerate_pixels() {
        if x == 1 || y == 1 {
            assert_eq!(*pixel, Rgba([0; 4]));
        } else {
            assert_eq!(pixel, source.get_pixel(x / 2, y / 2));
        }
    }
}

#[test]
fn inserting_a_transparent_band_then_cutting_it_restores_the_original() {
    let mut e = editor();
    e.choose(Tool::Cut);
    e.choose(Tool::Cut);
    e.begin(Pt::from_xy(10., 20.), 2.);
    e.motion(Pt::from_xy(60., 20.), false, false);
    let preview = e.band().unwrap();
    assert!(preview.insert);
    assert_eq!(preview.area.width, 50);
    e.finish();
    let with_space = e.picture().render().unwrap();
    assert_eq!(with_space.dimensions(), (210, 120));
    for (x, _, p) in with_space.enumerate_pixels() {
        assert_eq!(
            *p,
            if (10..60).contains(&x) {
                Rgba([0, 0, 0, 0])
            } else {
                BASE
            }
        );
    }
    draw(&mut e, Tool::Cut, Pt::from_xy(10., 20.), Pt::from_xy(60., 20.));
    assert_eq!(e.picture().render().unwrap(), e.picture().source);
    draw(&mut e, Tool::Cut, Pt::from_xy(0., 0.), Pt::from_xy(300., 0.));
    assert_eq!(e.picture().render().unwrap(), e.picture().source);
    e.history(false);
    assert_eq!(e.picture().render().unwrap(), with_space);
}

#[gpui::test]
fn the_shortcuts_card_can_be_closed_without_losing_a_selection(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_keystrokes("r e");
    drag(&mut win, (300., 200.), (500., 300.));
    win.simulate_keystrokes("shift-/");
    assert!(win.debug_bounds("Hide shortcuts").is_some());
    win.simulate_keystrokes("escape enter");
    click(&mut win, "Shortcuts");
    click(&mut win, "Hide shortcuts");
    win.simulate_keystrokes("ctrl-x");
    drag(&mut win, (360., 300.), (440., 300.));
    win.simulate_keystrokes("ctrl-c");
    let image = image::load_from_memory(&clipboard(cx)).unwrap().into_rgba8();
    assert_eq!(image.dimensions(), (340, 150));
    assert_eq!(*image.get_pixel(150, 50), Rgba([0, 0, 0, 0]));
}

#[test]
fn mosaic_redaction_is_opaque_and_independent_of_the_hidden_content() {
    let mut renders = Vec::new();
    for base in [BASE, Rgba([0, 0, 0, 255])] {
        let mut e = Editor::new(Document::new(
            Arc::new(RgbaImage::from_pixel(72, 64, base)),
            1.,
            super::editor::FONT,
        ));
        e.choose(Tool::Redact);
        draw(&mut e, Tool::Redact, Pt::from_xy(68.9, 45.2), Pt::from_xy(1.6, 3.2));
        let result = e.picture().render().unwrap();
        assert_ne!(result.get_pixel(2, 4), result.get_pixel(14, 4));
        let mut mask = Vec::new();
        for (x, y, pixel) in result.enumerate_pixels() {
            if (1..69).contains(&x) && (3..46).contains(&y) {
                assert_eq!(pixel[3], 255);
                mask.push(*pixel);
            } else {
                assert_eq!(*pixel, base);
            }
        }
        renders.push(mask);
    }
    assert_eq!(renders[0], renders[1]);
}

#[test]
fn repeated_tool_shortcuts_cycle_the_shapes_and_preserve_the_lit_center() {
    for tool in [Tool::Arrow, Tool::Rectangle, Tool::Ellipse, Tool::Spotlight] {
        let count = match tool {
            Tool::Spotlight => 3,
            Tool::Arrow => 4,
            _ => 2,
        };
        let mut frames = Vec::new();
        for style in 0..count {
            let mut e = editor();
            for _ in 0..style {
                e.choose(tool);
            }
            draw(&mut e, tool, Pt::from_xy(20., 20.), Pt::from_xy(140., 100.));
            let frame = e.picture().render().unwrap();
            if tool == Tool::Spotlight {
                assert_eq!(*frame.get_pixel(80, 60), BASE);
                assert_ne!(*frame.get_pixel(0, 0), BASE);
            }
            assert!(!frames.contains(&frame));
            frames.push(frame);
        }
    }
}

#[gpui::test]
fn dragging_back_to_the_anchor_does_not_turn_a_region_into_a_window_or_display(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_keystrokes("e");
    let left = MouseButton::Left;
    for anchor in [point(px(170.), px(188.)), point(px(540.), px(350.))] {
        win.simulate_mouse_down(anchor, left, Default::default());
        win.simulate_mouse_move(point(px(460.), px(240.)), left, Default::default());
        win.simulate_mouse_move(anchor, left, Default::default());
        win.simulate_mouse_up(anchor, left, Default::default());
        win.run_until_parked();
        win.update(|w, cx| {
            let view = w.root::<Overlay>().unwrap().unwrap();
            assert!(matches!(view.read(cx).screen, Screen::Pick(..)));
        });
    }
    assert!(cx.read_from_clipboard().is_none());
    assert!(model.read_with(cx, |m, _| m.last_region.is_none()));
}

#[test]
fn spotlights_share_one_shadow_and_never_darken_each_other_or_existing_marks() {
    let mut e = editor();
    draw(&mut e, Tool::Line, Pt::from_xy(10., 10.), Pt::from_xy(140., 10.));
    let before = e.picture().render().unwrap();
    draw(&mut e, Tool::Spotlight, Pt::from_xy(15., 30.), Pt::from_xy(75., 90.));
    let first = e.picture().render().unwrap();
    draw(&mut e, Tool::Spotlight, Pt::from_xy(85., 30.), Pt::from_xy(145., 90.));
    let both = e.picture().render().unwrap();
    assert_eq!(*both.get_pixel(45, 60), BASE);
    assert_eq!(*both.get_pixel(115, 60), BASE);
    assert_eq!(both.get_pixel(10, 100), first.get_pixel(10, 100));
    assert_eq!(both.get_pixel(80, 10), before.get_pixel(80, 10));
    draw(&mut e, Tool::Spotlight, Pt::from_xy(25., 30.), Pt::from_xy(135., 90.));
    let overlap = e.picture().render().unwrap();
    for x in [45, 80, 115] {
        assert_eq!(*overlap.get_pixel(x, 60), BASE);
    }
}

#[gpui::test]
fn a_held_arrow_and_a_wheel_burst_each_undo_in_one_step(cx: &mut TestAppContext) {
    use gpui::{KeyDownEvent, Keystroke, ScrollDelta, ScrollEvent};
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_keystrokes("e");
    drag(&mut win, (200., 150.), (360., 270.));
    win.simulate_keystrokes("r");
    drag(&mut win, (220., 200.), (280., 260.));
    win.simulate_keystrokes("v");
    win.simulate_click(point(px(250.), px(230.)), Default::default());
    win.run_until_parked();
    let current = |win: &mut VisualTestContext| {
        win.update(|w, cx| {
            let view = w.root::<Overlay>().unwrap().unwrap();
            let Screen::Edit(e) = &view.read(cx).screen else {
                panic!("not editing")
            };
            e.picture().layers.clone()
        })
    };
    let original = current(&mut win);
    for i in 0..75 {
        win.simulate_event(KeyDownEvent {
            keystroke: Keystroke::parse("right").unwrap(),
            is_held: i > 0,
            prefer_character_input: false,
        });
    }
    win.run_until_parked();
    let nudged = current(&mut win);
    assert_eq!(nudged[0].start, original[0].start + Pt::from_xy(75., 0.));
    for _ in 0..4 {
        win.simulate_event(ScrollEvent {
            position: point(px(400.), px(230.)),
            delta: ScrollDelta::Lines(point(0., 1.)),
            ..Default::default()
        });
    }
    win.run_until_parked();
    assert_ne!(current(&mut win), nudged);
    win.simulate_keystrokes("ctrl-z");
    assert_eq!(current(&mut win), nudged);
    win.simulate_keystrokes("ctrl-z");
    assert_eq!(current(&mut win), original);
    win.simulate_keystrokes("ctrl-z");
    assert!(current(&mut win).is_empty());
}

#[gpui::test]
fn escape_deselects_then_keeps_a_draft_and_failed_edit_does_not_drop_it(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_keystrokes("e");
    drag(&mut win, (200., 150.), (360., 270.));
    win.simulate_keystrokes("d");
    drag(&mut win, (380., 280.), (420., 320.));
    win.simulate_keystrokes("v");
    win.simulate_click(point(px(400.), px(300.)), Default::default());
    win.simulate_keystrokes("escape");
    assert!(model.read_with(cx, |m, _| m.screenshot_editor.is_some()));
    win.simulate_keystrokes("escape");
    assert!(cx.read_from_clipboard().is_none());
    let handle = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
    let mut notice = VisualTestContext::from_window(handle, cx);
    notice.run_until_parked();
    notice.simulate_mouse_move(point(px(1800.), px(1200.)), None, Default::default());
    cx.executor().advance_clock(std::time::Duration::from_secs(4));
    cx.run_until_parked();
    assert_eq!(model.read_with(cx, |m, _| m.screenshot_notice), Some(handle));
    let (compositor, peer) = scripted(vec![(
        r#"{"op":"prepare_screenshot"}"#,
        &[r#"{"reply":"error","error":"no display"}"#],
    )]);
    model.update(cx, |m, _| {
        m.compositor = CompositorClient::from_adapter(Arc::new(compositor));
    });
    click(&mut notice, "Edit");
    peer.join().unwrap();
    assert_eq!(model.read_with(cx, |m, _| m.screenshot_notice), Some(handle));
    assert!(cx.read_from_clipboard().is_none());
    click(&mut notice, "Copy");
    let image = image::load_from_memory(&clipboard(cx)).unwrap().into_rgba8();
    assert_eq!(*image.get_pixel(120, 90), Rgba([0, 0, 0, 255]));
    assert_eq!(*image.get_pixel(0, 0), BASE);
    let (_dir, path) = TempSocketDir::new("draft");
    let peer = saves_one_png(UnixListener::bind(&path).unwrap());
    model.update(cx, |m, _| m.launcher_client = LauncherClient::with_socket(path));
    click(&mut notice, "Save");
    assert!(notice.debug_bounds("Open").is_some());
    assert_eq!(peer.join().unwrap(), clipboard(cx));
    model.update(cx, |m, _| m.snapshot.locked = true);
    cx.update(|cx| crate::lock::set_lock_screen(&model, true, cx));
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_none()));
}

#[test]
fn resizing_labels_and_numbers_keeps_the_opposite_handle_fixed_at_both_limits() {
    use super::editor::FONT;
    use crowbar_markup::Mark;
    let text = "Hello world";
    let start = Pt::from_xy(400., 300.);
    let mut label = Mark {
        shape: Shape::Text {
            text: text.into(),
            pill: true,
            wrap: 300.,
        },
        start,
        end: start + FONT.text_extent(text, 4., 300.).unwrap(),
        color: 0,
        width: 4.,
    };
    let mut number = Mark {
        shape: Shape::Number(1),
        start,
        end: start,
        color: 0,
        width: 4.,
    };
    let fixed = label.end;
    let badge_corner = start + Pt::from_xy(number.radius(), number.radius());
    for factor in [0.5, 0.05, 0.05, 2., 16., 12., 32.] {
        let ratio = Pt::from_xy(factor, factor);
        label.scale(fixed, ratio, FONT);
        assert!(label.drawable());
        assert!(label.end.distance(fixed) < 0.001);
        let actual = FONT
            .text_extent(text, label.width, label.end.x - label.start.x)
            .unwrap();
        assert!(
            (label.end - label.start).distance(actual) < 0.01,
            "label size at {factor}"
        );
        number.scale(badge_corner, ratio, FONT);
        let bottom_right = number.start + Pt::from_xy(number.radius(), number.radius());
        assert!(bottom_right.distance(badge_corner) < 0.001);
    }
}

fn editing(win: &mut VisualTestContext) -> Entity<Overlay> {
    win.update(|w, _| w.root::<Overlay>().unwrap().unwrap())
}

fn edit_region(model: &Entity<Model>, cx: &mut TestAppContext) -> VisualTestContext {
    let mut win = show(model, cx);
    win.simulate_keystrokes("e");
    drag(&mut win, (200., 150.), (360., 270.));
    win
}

#[gpui::test]
fn a_label_keeps_focus_for_styling_and_a_click_away_only_finishes_the_label(cx: &mut TestAppContext) {
    use super::editor::COLORS;
    use gpui::Focusable;
    let model = test_model(LauncherClient::default(), cx);
    let mut win = edit_region(&model, cx);
    let view = editing(&mut win);
    win.simulate_keystrokes("t");
    win.simulate_click(point(px(280.), px(240.)), Default::default());
    win.run_until_parked();
    win.simulate_input("Note");
    click(&mut win, "Color 5");
    click(&mut win, "Increase size");
    win.update(|w, cx| {
        let Screen::Edit(e) = &view.read(cx).screen else {
            panic!("not editing")
        };
        assert!(e.picture().layers.is_empty());
        assert!(e.label.as_ref().unwrap().input.field.focus_handle(cx).is_focused(w));
    });
    win.simulate_input("!");
    drag(&mut win, (300., 295.), (380., 380.));
    let original = view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        let mark = &e.picture().layers[0];
        assert_eq!(mark.color, COLORS[4]);
        assert_eq!(mark.width, 7.5);
        assert_eq!(mark.start, Pt::from_xy(60., 60.));
        assert!(matches!(&mark.shape,Shape::Text {text,..} if text.as_ref()=="Note!"));
        assert!(e.selected.is_none());
        mark.clone()
    });
    win.simulate_keystrokes("t");
    win.simulate_click(point(px(340.), px(330.)), Default::default());
    win.run_until_parked();
    win.simulate_input("Cancel me");
    let at = point(px(240.), px(200.));
    win.simulate_mouse_down(at, MouseButton::Right, Default::default());
    win.simulate_mouse_up(at, MouseButton::Right, Default::default());
    win.run_until_parked();
    win.simulate_click(point(px(290.), px(250.)), Default::default());
    win.simulate_keystrokes("enter ctrl-a backspace enter");
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert!(e.label.is_none());
        assert!(e.picture().layers.is_empty());
        assert_eq!(e.width, 6.);
        assert_eq!(e.color, COLORS[0]);
    });
    win.simulate_keystrokes("ctrl-z");
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(e.picture().layers, [original]);
    });
}

#[gpui::test]
fn an_unsupported_character_leaves_the_label_open_for_correction(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = edit_region(&model, cx);
    let view = editing(&mut win);
    win.simulate_keystrokes("t");
    win.simulate_click(point(px(280.), px(240.)), Default::default());
    win.run_until_parked();
    win.simulate_input("\u{0378}");
    win.simulate_keystrokes("enter");
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert!(v.error.is_some());
        assert!(e.label.is_some());
        assert!(e.picture().layers.is_empty());
    });
    win.simulate_keystrokes("ctrl-a backspace");
    win.simulate_input("Fixed");
    win.simulate_keystrokes("escape");
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert!(v.error.is_none());
        assert!(e.label.is_none());
        assert_eq!(e.picture().layers.len(), 1);
    });
}

#[gpui::test]
fn a_sampled_color_can_style_an_existing_layer_and_be_used_again(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = edit_region(&model, cx);
    let view = editing(&mut win);
    win.simulate_keystrokes("r");
    drag(&mut win, (280., 230.), (350., 270.));
    win.simulate_keystrokes("v");
    win.simulate_click(point(px(280.), px(250.)), Default::default());
    win.simulate_keystrokes("i");
    win.simulate_click(point(px(200.), px(150.)), Default::default());
    win.run_until_parked();
    let check_color = |color| {
        view.read_with(cx, |v, _| {
            let Screen::Edit(e) = &v.screen else {
                panic!("not editing")
            };
            assert_eq!(e.selected, Some(0));
            assert_eq!(e.picture().layers[0].color, color);
        });
    };
    check_color(0x64aad2);
    click(&mut win, "Color 4");
    check_color(super::editor::COLORS[3]);
    click(&mut win, "Sampled color");
    check_color(0x64aad2);
    win.simulate_keystrokes("ctrl-z");
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(e.picture().layers[0].color, super::editor::COLORS[3]);
    });
}

#[gpui::test]
fn sampling_an_empty_strip_leaves_the_sampler_ready_for_another_try(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = edit_region(&model, cx);
    let view = editing(&mut win);
    win.simulate_keystrokes("ctrl-x");
    drag(&mut win, (360., 300.), (440., 300.));
    win.simulate_keystrokes("i");
    win.simulate_click(point(px(360.), px(300.)), Default::default());
    win.run_until_parked();
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(e.tool, Tool::Sample);
        assert_eq!(e.color, super::editor::COLORS[0]);
        assert!(v.error.is_some());
    });
    win.simulate_click(point(px(440.), px(300.)), Default::default());
    win.run_until_parked();
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(e.tool, Tool::Select);
        assert_eq!(e.color, 0x64aad2);
        assert!(v.error.is_none());
    });
}

#[test]
fn hollow_marks_can_frame_an_older_layer_without_hiding_it_from_selection() {
    for tool in [Tool::Rectangle, Tool::Ellipse, Tool::Spotlight] {
        let mut e = editor();
        let center = Pt::from_xy(80., 60.);
        draw(&mut e, Tool::Number, center, center);
        draw(&mut e, tool, Pt::from_xy(10., 10.), Pt::from_xy(150., 110.));
        assert_eq!(e.picture().hit(center, 2.), Some(0), "{tool:?}");
        assert_eq!(e.picture().hit(Pt::from_xy(10., 60.), 2.), Some(1));
        assert_eq!(e.picture().hit(Pt::from_xy(40., 60.), 2.), Some(1));
        if tool != Tool::Rectangle {
            assert_eq!(e.picture().hit(Pt::from_xy(10., 10.), 2.), None);
        }
    }
}

#[gpui::test]
fn select_reaches_handles_outside_the_image_and_a_backdrop_click_deselects(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = edit_region(&model, cx);
    let view = editing(&mut win);
    win.simulate_keystrokes("c");
    win.simulate_click(point(px(165.), px(210.)), Default::default());
    win.simulate_keystrokes("v");
    win.simulate_click(point(px(165.), px(210.)), Default::default());
    win.run_until_parked();
    drag(&mut win, (111., 156.), (89., 134.));
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(e.selected, Some(0));
        assert!(e.picture().layers[0].width > 6.);
    });
    win.simulate_click(point(px(90.), px(380.)), Default::default());
    win.run_until_parked();
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert!(e.selected.is_none());
    });
}

#[gpui::test]
fn reversing_a_pan_moves_at_once_and_horizontal_scrolling_leaves_zoom_and_size_alone(cx: &mut TestAppContext) {
    use gpui::{Modifiers, ScrollDelta, ScrollEvent};
    let model = test_model(LauncherClient::default(), cx);
    let mut win = edit_region(&model, cx);
    let view = editing(&mut win);
    let scroll = |win: &mut VisualTestContext, dx, dy, control| {
        win.simulate_event(ScrollEvent {
            position: point(px(300.), px(250.)),
            delta: ScrollDelta::Pixels(point(px(dx), px(dy))),
            modifiers: Modifiers {
                control,
                ..Default::default()
            },
            ..Default::default()
        });
        win.run_until_parked();
    };
    let state = |cx: &TestAppContext| {
        view.read_with(cx, |v, _| {
            let Screen::Edit(e) = &v.screen else {
                panic!("not editing")
            };
            (
                e.viewport(canvas(Pt::from_xy(800., 600.), Default::default())).origin,
                e.zoom,
                e.width,
            )
        })
    };
    scroll(&mut win, 5000., 0., false);
    let edge = state(cx).0;
    scroll(&mut win, -4., 0., false);
    assert_eq!(state(cx).0, edge - Pt::from_xy(4., 0.));
    win.simulate_keystrokes("0 a");
    let before = state(cx);
    scroll(&mut win, 1., 0., true);
    scroll(&mut win, 1., 0., false);
    assert_eq!(state(cx), before);
}

#[test]
fn the_crop_can_be_widened_after_annotating_but_never_beyond_the_edited_source() {
    for cut in [false, true] {
        let mut e = editor();
        if cut {
            draw(&mut e, Tool::Cut, Pt::from_xy(15., 10.), Pt::from_xy(25., 10.));
        }
        let extent = e.picture().crop;
        draw(&mut e, Tool::Crop, Pt::from_xy(0., 0.), Pt::from_xy(100., 70.));
        draw(&mut e, Tool::Redact, Pt::from_xy(40., 30.), Pt::from_xy(50., 40.));
        e.choose(Tool::Select);
        let viewport = e.viewport(canvas(Pt::from_xy(800., 600.), Default::default()));
        let (handle, _) = e.crop_handles(viewport)[4];
        assert!(e.begin_recrop(viewport, handle));
        e.motion(viewport.image(handle) + Pt::from_xy(200., 200.), false, false);
        e.finish();
        assert_eq!(e.picture().crop, extent);
        assert_eq!(*e.picture().render().unwrap().get_pixel(45, 35), Rgba([0, 0, 0, 255]));
        e.history(false);
        assert_eq!(e.picture().crop.width, 100);
        assert_eq!(e.picture().layers.len(), 1);
    }
}

#[test]
fn sampling_roundoff_stays_in_the_last_pixel_and_rejects_stale_preview_dimensions() {
    use super::input::sample;
    use crate::capture::PixelRect;
    let mut image = pixels(3, 2);
    image.put_pixel(2, 0, Rgba([10, 20, 30, 255]));
    let preview = super::preview(image).unwrap();
    let crop = PixelRect {
        x: 5,
        y: 4,
        width: 3,
        height: 2,
    };
    assert_eq!(sample(&preview, crop, Pt::from_xy(8., 4.)), Some(0x0a141e));
    assert_eq!(sample(&preview, crop, Pt::from_xy(8., 6.)), Some(0x64aad2));
    assert_eq!(
        sample(&preview, PixelRect { width: 2, ..crop }, Pt::from_xy(6., 4.)),
        None
    );
}

#[gpui::test]
fn pressing_print_again_dismisses_the_picker_and_keeps_the_editor(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let _picker = show(&model, cx);
    cx.update(|cx| super::start(&model, cx));
    cx.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none() && m.pending_screenshot.is_none()));
    let mut win = edit_region(&model, cx);
    let original = editing(&mut win);
    cx.update(|cx| super::start(&model, cx));
    cx.run_until_parked();
    assert_eq!(editing(&mut window(&model, cx)), original);
    assert!(cx.read_from_clipboard().is_none());
}

#[test]
fn tools_start_at_the_same_logical_size_on_scaled_displays() {
    for scale in [1., 1.5, 2.] {
        let mut e = Editor::new(Document::new(Arc::new(pixels(200, 200)), scale, super::editor::FONT));
        draw(&mut e, Tool::Number, Pt::from_xy(100., 100.), Pt::from_xy(100., 100.));
        assert_eq!(e.picture().layers[0].radius() / scale, 18.);
        assert_eq!(crowbar_markup::font_size(e.width) / scale, 22.);
        e.change_size(true, None);
        assert_eq!(e.width / scale, 5.);
    }
}

#[gpui::test]
fn clipboard_history_can_open_over_an_edit_and_leave_the_label_and_history_intact(cx: &mut TestAppContext) {
    use crate::{compositor::Kind, events::Event};
    let model = test_model(LauncherClient::default(), cx);
    let mut win = edit_region(&model, cx);
    let view = editing(&mut win);
    win.simulate_keystrokes("a");
    drag(&mut win, (280., 260.), (350., 300.));
    win.simulate_keystrokes("t");
    win.simulate_click(point(px(250.), px(180.)), Default::default());
    win.run_until_parked();
    win.simulate_input("Draft");
    for open in [true, false] {
        cx.update(|cx| {
            crate::handle_events(&model, vec![Event::Picker(Kind::History)], cx);
        });
        cx.run_until_parked();
        assert_eq!(
            model.read_with(cx, |m, _| m.popover::<crate::clipboard_picker::Picker>().is_some()),
            open
        );
        assert!(model.read_with(cx, |m, _| m.screenshot_editor.is_some()));
    }
    assert_eq!(editing(&mut window(&model, cx)), view);
    win.simulate_keystrokes("enter ctrl-z");
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert!(e.label.is_none());
        assert!(e.document.can_redo());
        assert!(matches!(e.picture().layers[0].shape, Shape::Arrow(_)));
    });
    win.simulate_keystrokes("ctrl-y");
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert!(matches!(&e.picture().layers[1].shape,Shape::Text {text,..} if text.as_ref()=="Draft"));
    });
    assert!(cx.read_from_clipboard().is_none());
}

#[test]
fn sizing_a_number_at_the_limit_does_not_consume_an_undo_step() {
    let mut e = editor();
    e.width = 48.;
    let at = Pt::from_xy(90., 90.);
    draw(&mut e, Tool::Number, at, at);
    e.choose(Tool::Select);
    e.begin(at, 2.);
    e.finish();
    assert_eq!(e.selected, Some(0));
    e.change_size(true, None);
    e.history(false);
    assert!(e.picture().layers.is_empty());
}

#[gpui::test]
fn repeated_marks_and_grabbing_a_marker_keep_the_drawing_tool_armed(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = edit_region(&model, cx);
    let view = editing(&mut win);
    win.simulate_keystrokes("c");
    for x in [230., 380., 530.] {
        win.simulate_click(point(px(x), px(230.)), Default::default());
        win.run_until_parked();
    }
    drag(&mut win, (230., 230.), (230., 310.));
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(e.tool, Tool::Number);
        assert_eq!(e.picture().layers.len(), 3);
        assert_eq!(e.picture().layers[0].start, Pt::from_xy(35., 95.));
        for (i, mark) in e.picture().layers.iter().enumerate() {
            assert!(matches!(mark.shape,Shape::Number(n) if n == i as u32 + 1));
        }
    });
    win.simulate_keystrokes("f");
    for y in [380., 410.] {
        drag(&mut win, (250., y), (490., y));
    }
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(e.tool, Tool::Pen);
        assert_eq!(e.picture().layers.len(), 5);
    });
}

#[test]
fn collapsing_an_arrow_onto_its_other_endpoint_leaves_the_arrow_alone() {
    for tool in [Tool::Arrow, Tool::Line] {
        let mut e = editor();
        let a = Pt::from_xy(20., 30.);
        let b = Pt::from_xy(100., 30.);
        draw(&mut e, tool, a, b);
        e.choose(Tool::Select);
        e.begin(a, 2.);
        e.finish();
        e.begin(a, 2.);
        e.motion(b, false, false);
        e.finish();
        assert_eq!(e.picture().layers[0].start, a);
        e.history(false);
        assert!(e.picture().layers.is_empty());
    }
}

#[gpui::test]
fn leaving_an_unchanged_saved_capture_returns_to_its_open_action(cx: &mut TestAppContext) {
    let (_dir, path) = TempSocketDir::new("return-shot");
    let peer = saves_one_png(UnixListener::bind(&path).unwrap());
    let model = test_model(LauncherClient::with_socket(path), cx);
    let mut win = edit_region(&model, cx);
    win.simulate_keystrokes("c");
    win.simulate_click(point(px(300.), px(250.)), Default::default());
    win.simulate_keystrokes("ctrl-s");
    peer.join().unwrap();
    let (compositor, reply) = scripted(vec![(
        r#"{"op":"prepare_screenshot"}"#,
        &[r#"{"reply":"screenshot","output":"Virtual-1","width":800,"height":600,"scale_120":180,"windows":[]}"#],
    )]);
    model.update(cx, |m, _| {
        m.compositor = CompositorClient::from_adapter(Arc::new(compositor));
    });
    let handle = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
    let mut notice = VisualTestContext::from_window(handle, cx);
    notice.run_until_parked();
    click(&mut notice, "Edit");
    reply.join().unwrap();
    let mut reopened = window(&model, cx);
    reopened.simulate_keystrokes("escape");
    let handle = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
    let mut again = VisualTestContext::from_window(handle, cx);
    again.run_until_parked();
    assert!(again.debug_bounds("Open").is_some());
    assert!(again.debug_bounds("Save").is_none());
    assert!(cx.read_from_clipboard().is_none());
}

#[test]
fn duplicating_a_marker_numbers_the_copy_and_offsets_it_at_display_scale() {
    let mut e = Editor::new(Document::new(Arc::new(pixels(500, 400)), 2., super::editor::FONT));
    let at = Pt::from_xy(100., 100.);
    draw(&mut e, Tool::Number, at, at);
    e.choose(Tool::Select);
    e.begin(at, 1.);
    e.finish();
    e.duplicate();
    assert_eq!(e.selected, Some(1));
    assert_eq!(e.picture().layers[1].shape, Shape::Number(2));
    assert_eq!(e.picture().layers[1].start, at + Pt::from_xy(24., 24.));
    e.history(false);
    assert_eq!(e.picture().layers.len(), 1);
}

#[gpui::test]
fn losing_the_editors_display_does_not_block_a_capture_on_another_display(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = edit_region(&model, cx);
    win.update(|w, _| w.remove_window());
    cx.run_until_parked();
    cx.update(|cx| super::start(&model, cx));
    cx.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.screenshot_editor.is_none()));
    cx.update(|cx| super::close_notice(&model, cx));
    let mut fresh = edit_region(&model, cx);
    fresh.simulate_keystrokes("ctrl-c");
    assert_eq!(
        image::load_from_memory(&clipboard(cx)).unwrap().into_rgba8(),
        pixels(240, 180)
    );
}

#[gpui::test]
fn cancelling_a_reopened_draft_returns_the_exact_preview_without_the_new_changes(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = edit_region(&model, cx);
    win.simulate_keystrokes("d");
    drag(&mut win, (380., 280.), (420., 320.));
    win.simulate_keystrokes("escape");
    let (compositor, reply) = scripted(vec![(
        r#"{"op":"prepare_screenshot"}"#,
        &[r#"{"reply":"screenshot","output":"Virtual-1","width":800,"height":600,"scale_120":180,"windows":[]}"#],
    )]);
    model.update(cx, |m, _| {
        m.compositor = CompositorClient::from_adapter(Arc::new(compositor));
    });
    let handle = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
    let mut notice = VisualTestContext::from_window(handle, cx);
    notice.run_until_parked();
    click(&mut notice, "Edit");
    reply.join().unwrap();
    let mut reopened = window(&model, cx);
    reopened.simulate_keystrokes("ctrl-z");
    click(&mut reopened, "Cancel");
    assert!(cx.read_from_clipboard().is_none());
    let handle = model.read_with(cx, |m, _| m.screenshot_notice.expect("original draft"));
    let mut previous = VisualTestContext::from_window(handle, cx);
    previous.run_until_parked();
    click(&mut previous, "Copy");
    let png = image::load_from_memory(&clipboard(cx)).unwrap().into_rgba8();
    assert_eq!(*png.get_pixel(120, 90), Rgba([0, 0, 0, 255]));
}

#[test]
fn drawing_across_existing_marks_never_moves_them() {
    for (first, second, offset) in [
        (Tool::Number, Tool::Arrow, 0.),
        (Tool::Pen, Tool::Pen, 0.),
        (Tool::Highlighter, Tool::Highlighter, 10.),
        (Tool::Redact, Tool::Rectangle, 0.),
        (Tool::Line, Tool::Ellipse, 0.),
        (Tool::Rectangle, Tool::Spotlight, 0.),
        (Tool::Spotlight, Tool::Line, 0.),
    ] {
        let mut e = editor();
        let at = Pt::from_xy(30., 30.);
        draw(&mut e, first, at, Pt::from_xy(130., 65.));
        let original = e.picture().layers[0].clone();
        if first != second {
            e.choose(second);
        }
        e.begin(at + Pt::from_xy(0., offset), 2.);
        e.motion(Pt::from_xy(80., 100.), false, false);
        e.finish();
        assert_eq!(e.picture().layers.len(), 2, "{first:?} followed by {second:?}");
        assert_eq!(e.picture().layers[0], original);
        assert!(e.selected.is_none());
        assert_eq!(e.tool, second);
    }
}

#[test]
fn alt_does_not_move_a_number_away_from_its_anchor() {
    let mut e = editor();
    let at = Pt::from_xy(30., 30.);
    e.choose(Tool::Number);
    e.begin(at, 2.);
    e.motion(Pt::from_xy(100., 70.), false, true);
    e.finish();
    assert_eq!(e.picture().layers[0].start, at);
}

#[test]
fn a_selection_after_a_cut_includes_the_display_offset_and_removed_rows() {
    let mut editor = Editor::new(Document::new(Arc::new(RgbaImage::new(40, 80)), 1., super::editor::FONT));
    editor.choose(Tool::Cut);
    editor.begin(Pt::from_xy(4., 10.), 0.);
    editor.motion(Pt::from_xy(4., 30.), false, false);
    editor.finish();
    let mut document = editor.document;
    assert_eq!(document.picture.crop.height, 60);
    document.picture.crop = crowbar_markup::PixelRect {
        x: 1,
        y: 20,
        width: 10,
        height: 3,
    };
    let prepared = super::quote::prepare(document, (120, 80)).unwrap();
    let region = prepared.metadata.region.unwrap();
    assert_eq!((region.x, region.y, region.width, region.height), (121, 120, 10, 3));
    assert_eq!(prepared.images.len(), 1);
}
