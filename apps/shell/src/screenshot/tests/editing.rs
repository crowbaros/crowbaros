// SPDX-License-Identifier: MIT

use super::{BASE, LauncherClient, Overlay, Pt, Screen, Tool, click, clipboard, drag, editing, show, test_model};
use crate::screenshot::editor::{COLORS, TOOLS};
use gpui::{TestAppContext, VisualTestContext, point, px, size};
use image::Rgba;

fn fit(win: &mut VisualTestContext, width: f32, height: f32) {
    win.simulate_resize(size(px(width), px(height)));
    win.run_until_parked();
}

fn open(cx: &mut TestAppContext) -> VisualTestContext {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_keystrokes("e ctrl-a");
    win.run_until_parked();
    win
}

fn bounds(win: &mut VisualTestContext, name: &'static str) -> gpui::Bounds<gpui::Pixels> {
    let frame = win.update(|w, _| w.viewport_size());
    let rect = win
        .debug_bounds(name)
        .unwrap_or_else(|| panic!("missing {name} on {frame:?}"));
    assert!(
        rect.left() >= px(2.)
            && rect.right() <= frame.width - px(2.)
            && rect.top() >= px(2.)
            && rect.bottom() <= frame.height - px(2.)
            && rect.size.width >= px(22.)
            && rect.size.height >= px(22.),
        "{name} at {rect:?} on {frame:?}"
    );
    rect
}

fn separate(win: &mut VisualTestContext, names: &[&'static str]) {
    for (i, a) in names.iter().enumerate() {
        let a = bounds(win, a);
        for b in &names[i + 1..] {
            let b = bounds(win, b);
            assert!(!a.intersects(&b), "overlap {a:?} {b:?}");
        }
    }
}

#[gpui::test]
fn a_fitted_picture_and_its_crop_handles_have_room_between_the_controls(cx: &mut TestAppContext) {
    let mut win = open(cx);
    for (width, height, min_h) in [
        (213., 133., 68.),
        (256., 160., 92.),
        (320., 200., 130.),
        (426., 266., 150.),
        (480., 400., 275.),
        (640., 400., 275.),
        (800., 600., 450.),
        (1280., 800., 650.),
    ] {
        fit(&mut win, width, height);
        let (view, handles) = win.update(|w, cx| {
            let v = w.root::<Overlay>().unwrap().unwrap();
            let Screen::Edit(editor) = &v.read(cx).screen else {
                panic!("not editing")
            };
            let view = editor.viewport(Pt::from_xy(width, height));
            (view, editor.crop_handles(view))
        });
        assert!(view.size().y >= min_h, "{:?} on {width} × {height}", view.size());
        let mut buttons = vec!["Drawing tools", "Color and size", "Undo", "Redo"];
        if height < 250. || width < 360. {
            buttons.push("Finish");
        } else {
            buttons.extend(["Fit to screen", "Shortcuts", "Cancel", "Save", "Copy", "Copy and save"]);
        }
        separate(&mut win, &buttons);
        assert_eq!(handles.len(), 8);
        for (handle, _) in handles {
            assert!(
                handle.x >= 6. && handle.x <= width - 6. && handle.y >= 6. && handle.y <= height - 6.,
                "{handle:?}"
            );
            for name in &buttons {
                let r = bounds(&mut win, name);
                assert!(
                    px(handle.y + 6.) <= r.top() || px(handle.y - 6.) >= r.bottom(),
                    "{name} covers {handle:?}"
                );
            }
        }
    }
}

#[gpui::test]
fn a_short_desktop_can_reach_every_tool_and_style_by_pointer(cx: &mut TestAppContext) {
    let mut win = open(cx);
    fit(&mut win, 213., 133.);
    let view = editing(&mut win);
    let mut tools = TOOLS.map(|tool| tool.details().0).to_vec();
    tools.extend(["Fit to screen", "Shortcuts", "Close tools"]);
    for tool in TOOLS {
        let (label, _) = tool.details();
        click(&mut win, "Drawing tools");
        separate(&mut win, &tools);
        click(&mut win, label);
        view.read_with(cx, |v, _| {
            let Screen::Edit(e) = &v.screen else {
                panic!("not editing")
            };
            assert_eq!(e.tool, tool);
        });
    }
    win.simulate_keystrokes("a");
    click(&mut win, "Color and size");
    separate(
        &mut win,
        &[
            "Color 1",
            "Color 2",
            "Color 3",
            "Color 4",
            "Color 5",
            "Color 6",
            "Color 7",
            "Color 8",
            "Decrease size",
            "Increase size",
            "Close style",
        ],
    );
    click(&mut win, "Color 5");
    click(&mut win, "Increase size");
    click(&mut win, "Close style");
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(e.tool, Tool::Arrow);
        assert_eq!(e.current_color(), COLORS[4]);
        assert_eq!(e.width, 7.5);
    });
    assert!(cx.read_from_clipboard().is_none());
}

#[gpui::test]
fn a_short_editor_can_redact_undo_redo_and_copy_the_same_pixels(cx: &mut TestAppContext) {
    let mut win = open(cx);
    fit(&mut win, 213., 133.);
    click(&mut win, "Drawing tools");
    click(&mut win, "Redact");
    drag(&mut win, (90., 33.), (123., 63.));
    click(&mut win, "Undo");
    click(&mut win, "Redo");
    click(&mut win, "Finish");
    separate(
        &mut win,
        &["Discard", "Copy", "Save", "Copy and save", "Close finish menu"],
    );
    win.simulate_keystrokes("enter ctrl-c ctrl-s");
    win.run_until_parked();
    assert!(cx.read_from_clipboard().is_none());
    click(&mut win, "Copy");
    let saved = image::load_from_memory(&clipboard(cx)).unwrap().into_rgba8();
    assert_eq!(saved.dimensions(), (1200, 900));
    assert_eq!(*saved.get_pixel(600, 450), Rgba([0, 0, 0, 255]));
    assert_eq!(*saved.get_pixel(0, 0), BASE);
}

#[gpui::test]
fn resize_follows_tool_focus_and_dismissal_never_draws_or_exports(cx: &mut TestAppContext) {
    use gpui::Role;
    let mut win = open(cx);
    win.simulate_keystrokes("m right right");
    for (width, height) in [(213., 133.), (640., 400.), (320., 200.)] {
        fit(&mut win, width, height);
        let tree = crowbar_ui::capture_window_tree(&mut win).unwrap();
        let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
        let line = report.find(Role::MenuItemRadio, "Line").unwrap();
        assert_eq!(tree.focus, line.id);
        bounds(&mut win, "Line");
    }
    win.simulate_keystrokes("enter p right");
    win.simulate_click(point(px(4.), px(85.)), Default::default());
    win.run_until_parked();
    assert!(win.debug_bounds("Close style").is_none());
    win.simulate_keystrokes("o escape");
    let view = editing(&mut win);
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(e.tool, Tool::Line);
        assert!(e.picture().layers.is_empty() && !e.dragging());
        assert!(v.sheet.is_none() && !v.busy);
    });
    assert!(cx.read_from_clipboard().is_none());
}

#[gpui::test]
fn compact_label_styling_returns_to_typing_without_covering_the_actions(cx: &mut TestAppContext) {
    use gpui::Focusable;
    let mut win = open(cx);
    fit(&mut win, 213., 133.);
    win.simulate_keystrokes("t");
    win.simulate_click(point(px(110.), px(70.)), Default::default());
    win.run_until_parked();
    win.simulate_input("Draft");
    separate(
        &mut win,
        &["Color and size", "Finish label", "Cancel label", "Label field"],
    );
    click(&mut win, "Color and size");
    click(&mut win, "Color 3");
    click(&mut win, "Increase size");
    click(&mut win, "Close style");
    win.update(|w, cx| {
        let v = w.root::<Overlay>().unwrap().unwrap();
        let Screen::Edit(e) = &v.read(cx).screen else {
            panic!("not editing")
        };
        let label = e.label.as_ref().unwrap();
        assert!(label.input.focus_handle(cx).is_focused(w));
    });
    win.simulate_input("!");
    click(&mut win, "Finish label");
    let view = editing(&mut win);
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert!(e.label.is_none());
        let mark = &e.picture().layers[0];
        assert!(matches!(&mark.shape,super::Shape::Text {text,..} if text.as_ref()=="Draft!"));
        assert_eq!(mark.width, 7.5);
        assert_eq!(mark.color, COLORS[2]);
    });
    assert!(cx.read_from_clipboard().is_none());
}
