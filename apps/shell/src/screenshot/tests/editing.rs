// SPDX-License-Identifier: MIT
mod toolbar;

use super::{BASE, LauncherClient, Overlay, Pt, Screen, Tool, click, clipboard, drag, editing, show, test_model};
use crate::screenshot::editor::{COLORS, TOOLS, canvas};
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
        (639., 400., 275.),
        (640., 191., 125.),
        (640., 192., 68.),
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
            let view = editor.viewport(canvas(Pt::from_xy(width, height), Default::default()));
            (view, editor.crop_handles(view))
        });
        assert!(view.size().y >= min_h, "{:?} on {width} × {height}", view.size());
        let mut buttons = vec!["Undo", "Redo"];
        let inline = width >= 640. && height >= 192.;
        if inline {
            buttons.extend(TOOLS.map(|tool| tool.details().0));
            assert!(win.debug_bounds("Drawing tools").is_none());
            assert!(win.debug_bounds("Color and size").is_none());
        } else {
            buttons.extend(["Drawing tools", "Color and size"]);
        }
        if !inline && (height < 250. || width < 360.) {
            buttons.push("Finish");
        } else {
            buttons.extend([
                "Fit to screen",
                "Shortcuts",
                "Cancel",
                "Ask Agent",
                "Pin",
                "Save",
                "Copy",
                "Copy and save",
            ]);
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
        &[
            "Discard",
            "Ask Agent",
            "Pin",
            "Copy",
            "Save",
            "Copy and save",
            "Close finish menu",
        ],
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
fn a_label_near_the_bottom_stays_clear_of_the_actions_at_every_text_size(cx: &mut TestAppContext) {
    use crate::ui::text_sizes;

    let mut win = open(cx);
    let model = win.update(|w, cx| w.root::<Overlay>().unwrap().unwrap().read(cx).model.clone());
    fit(&mut win, 640., 400.);
    win.simulate_keystrokes("t");
    let mut tops = Vec::new();
    for pixels in text_sizes::WALK {
        text_sizes::set(&model, pixels, &mut win);
        win.simulate_keystrokes("t");
        win.simulate_click(point(px(300. + f32::from(pixels) * 3.), px(285.)), Default::default());
        win.run_until_parked();
        win.simulate_input("Draft");
        separate(&mut win, &["Finish label", "Cancel label", "Label field"]);
        let field = bounds(&mut win, "Label field");
        assert!(
            field.bottom() <= bounds(&mut win, "Finish label").top(),
            "{pixels}: {field:?}"
        );
        tops.push(field.top());
        click(&mut win, "Cancel label");
    }
    assert!(tops[2] < tops[1], "{tops:?}");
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
        assert!(label.input.field.focus_handle(cx).is_focused(w));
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

#[gpui::test]
fn crop_and_strip_measurements_stay_clear_of_the_picture_on_a_short_desktop(cx: &mut TestAppContext) {
    use gpui::MouseButton;
    let mut win = open(cx);
    fit(&mut win, 213., 133.);
    let left = MouseButton::Left;
    for (key, label) in [("k", "Crop size"), ("x", "Strip size"), ("ctrl-x", "Strip size")] {
        win.simulate_keystrokes(key);
        let from = point(px(117.), px(39.));
        let to = point(px(148.), px(60.));
        win.simulate_mouse_down(from, left, Default::default());
        win.simulate_mouse_move(to, left, Default::default());
        win.run_until_parked();
        let tag = bounds(&mut win, label);
        assert!(tag.top() >= px(84.), "{tag:?} vs the fitted picture");
        assert!(win.debug_bounds("Finish").is_none());
        win.simulate_keystrokes("escape");
        win.simulate_mouse_up(to, left, Default::default());
        win.run_until_parked();
        bounds(&mut win, "Finish");
        assert!(win.debug_bounds(label).is_none());
    }
    assert!(cx.read_from_clipboard().is_none());
}

fn repeat(win: &mut VisualTestContext, label: &'static str) {
    use gpui::{MouseButton, MouseDownEvent, MouseUpEvent};
    let position = bounds(win, label).center();
    click(win, label);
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
}

#[gpui::test]
fn two_quick_steps_change_size_twice_and_two_undos_reverse_two_marks(cx: &mut TestAppContext) {
    let mut win = open(cx);
    fit(&mut win, 213., 133.);
    let view = editing(&mut win);
    win.simulate_keystrokes("p");
    win.run_until_parked();
    repeat(&mut win, "Increase size");
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(e.width, 9.);
    });
    repeat(&mut win, "Decrease size");
    win.simulate_keystrokes("escape c");
    for x in [80., 130.] {
        win.simulate_click(point(px(x), px(51.)), Default::default());
        win.run_until_parked();
    }
    let count = |cx: &TestAppContext| {
        view.read_with(cx, |v, _| {
            let Screen::Edit(e) = &v.screen else {
                panic!("not editing")
            };
            assert_eq!(e.width, 6.);
            e.picture().layers.len()
        })
    };
    assert_eq!(count(cx), 2);
    repeat(&mut win, "Undo");
    assert_eq!(count(cx), 0);
    repeat(&mut win, "Redo");
    assert_eq!(count(cx), 2);
}

#[gpui::test]
fn icon_only_tools_name_the_focused_choice_before_activation(cx: &mut TestAppContext) {
    let mut win = open(cx);
    fit(&mut win, 213., 133.);
    win.simulate_keystrokes("m right right down");
    win.run_until_parked();
    assert!(win.debug_bounds("Redact · D").is_some());
    let arrow = bounds(&mut win, "Arrow");
    win.simulate_mouse_move(arrow.center(), None, Default::default());
    win.run_until_parked();
    assert!(win.debug_bounds("Arrow · A").is_some());
    win.simulate_keystrokes("left");
    win.run_until_parked();
    assert!(win.debug_bounds("Spotlight · S").is_some());
    win.simulate_keystrokes("escape");
    let view = editing(&mut win);
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(e.tool, Tool::Select);
    });
}

#[gpui::test]
fn the_live_desktop_cannot_show_through_the_editor(cx: &mut TestAppContext) {
    let mut win = open(cx);
    fit(&mut win, 213., 133.);
    win.update(|w, _| {
        let scale = w.scale_factor();
        assert!(w.painted_quads().iter().any(|q| {
            q.bounds.size.width.0 >= 213. * scale
                && q.bounds.size.height.0 >= 133. * scale
                && q.background.as_solid().is_some_and(|color| color.is_opaque())
        }));
    });
}

#[gpui::test]
fn long_tool_names_and_large_widths_leave_the_actions_in_reach(cx: &mut TestAppContext) {
    let mut win = open(cx);
    win.simulate_keystrokes("r p end");
    for _ in 0..28 {
        win.simulate_keystrokes("enter");
    }
    win.simulate_keystrokes("escape");
    for width in [
        213., 299., 300., 319., 320., 359., 360., 380., 426., 464., 465., 498., 550.,
    ] {
        for height in [200., 250.] {
            fit(&mut win, width, height);
            let mut buttons = vec!["Drawing tools", "Color and size", "Undo", "Redo"];
            if width < 360. || height < 250. {
                buttons.push("Finish");
            } else {
                buttons.extend([
                    "Fit to screen",
                    "Shortcuts",
                    "Cancel",
                    "Ask Agent",
                    "Pin",
                    "Save",
                    "Copy",
                    "Copy and save",
                ]);
            }
            separate(&mut win, &buttons);
        }
    }
}

#[gpui::test]
fn a_fresh_double_click_can_edit_a_label_after_closing_the_tools(cx: &mut TestAppContext) {
    use gpui::{MouseButton, MouseDownEvent, MouseUpEvent};
    let mut win = open(cx);
    win.simulate_keystrokes("t");
    let at = point(px(318.), px(240.));
    win.simulate_click(at, Default::default());
    win.simulate_input("Orbit");
    win.simulate_keystrokes("enter m");
    win.run_until_parked();
    click(&mut win, "Close tools");
    let position = at + point(px(8.), px(6.));
    win.simulate_click(position, Default::default());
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
    let view = editing(&mut win);
    view.read_with(cx, |v, cx| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        let label = e.label.as_ref().unwrap();
        assert_eq!(label.index, Some(0));
        assert_eq!(label.input.field.read(cx).text(), "Orbit");
    });
    assert!(cx.read_from_clipboard().is_none());
}

#[gpui::test]
fn the_choices_accept_their_shortcuts_only_in_their_own_menu(cx: &mut TestAppContext) {
    let mut win = open(cx);
    fit(&mut win, 213., 133.);
    let view = editing(&mut win);
    win.simulate_keystrokes("m ctrl-d ctrl-c s");
    win.run_until_parked();
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(e.tool, Tool::Spotlight);
        assert!(v.sheet.is_none());
    });
    win.simulate_keystrokes("p d 4 = = - escape");
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(e.tool, Tool::Spotlight);
        assert_eq!(e.color, COLORS[3]);
        assert_eq!(e.width, 7.5);
        assert_eq!(e.zoom, 1.);
    });
    win.simulate_keystrokes("= m 0");
    win.run_until_parked();
    assert!(win.debug_bounds("Close tools").is_none());
    win.simulate_keystrokes("o d 1 ctrl-c ctrl-s enter escape");
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(e.tool, Tool::Spotlight);
        assert_eq!(e.color, COLORS[3]);
        assert_eq!(e.zoom, 1.);
        assert!(v.sheet.is_none() && !v.busy && v.error.is_none());
    });
    assert!(cx.read_from_clipboard().is_none());
}

#[gpui::test]
fn holding_an_arrow_in_the_picker_does_not_pan_the_new_picture(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_keystrokes("e d right");
    win.run_until_parked();
    click(&mut win, "Capture");
    let view = editing(&mut win);
    let origin = |cx: &TestAppContext| {
        view.read_with(cx, |v, _| {
            let Screen::Edit(e) = &v.screen else {
                panic!("not editing")
            };
            e.viewport(canvas(Pt::from_xy(800., 600.), Default::default())).origin
        })
    };
    let at = origin(cx);
    win.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("right").unwrap(),
        is_held: true,
        prefer_character_input: false,
    });
    assert_eq!(origin(cx), at);
    win.simulate_keystrokes("right");
    assert!(origin(cx).x > at.x);
}

#[gpui::test]
fn holding_left_over_finish_cannot_choose_an_output_or_discard(cx: &mut TestAppContext) {
    use gpui::{KeyDownEvent, Keystroke, Role};
    let mut win = open(cx);
    fit(&mut win, 213., 133.);
    win.simulate_keystrokes("d");
    drag(&mut win, (90., 33.), (123., 63.));
    let key = |is_held| KeyDownEvent {
        keystroke: Keystroke::parse("left").unwrap(),
        is_held,
        prefer_character_input: false,
    };
    win.simulate_event(key(false));
    click(&mut win, "Finish");
    for _ in 0..2 {
        win.simulate_event(key(true));
    }
    win.run_until_parked();
    let tree = crowbar_ui::capture_window_tree(&mut win).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    for name in ["Copy", "Save", "Copy and save", "Discard"] {
        assert_ne!(tree.focus, report.find(Role::MenuItem, name).unwrap().id, "{name}");
    }
    win.simulate_keystrokes("enter");
    bounds(&mut win, "Close finish menu");
    win.simulate_event(key(false));
    win.simulate_event(key(true));
    win.run_until_parked();
    let tree = crowbar_ui::capture_window_tree(&mut win).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    assert_eq!(tree.focus, report.find(Role::MenuItem, "Discard").unwrap().id);
    win.simulate_keystrokes("escape");
    editing(&mut win).read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert_eq!(e.picture().layers.len(), 1);
    });
    assert!(cx.read_from_clipboard().is_none());
}

#[gpui::test]
fn opening_finish_announces_no_selected_action(cx: &mut TestAppContext) {
    let mut win = open(cx);
    fit(&mut win, 213., 133.);
    win.simulate_keystrokes("o");
    let report = crowbar_ui::assert_window_tree(&mut win);
    assert!(report.find(gpui::Role::MenuItem, "Copy and save").is_some());
    assert!(report.controls.iter().all(|c| c.selected != Some(true)));
}

#[gpui::test]
fn keyboard_zoom_keeps_the_middle_of_the_canvas_still(cx: &mut TestAppContext) {
    let mut win = open(cx);
    let view = editing(&mut win);
    for (width, height) in [(213., 133.), (320., 200.), (640., 400.)] {
        fit(&mut win, width, height);
        win.simulate_keystrokes("0");
        let center = |cx: &TestAppContext| {
            view.read_with(cx, |v, _| {
                let Screen::Edit(e) = &v.screen else {
                    panic!("not editing")
                };
                e.viewport(canvas(Pt::from_xy(width, height), Default::default()))
                    .screen(Pt::from_xy(600., 450.))
            })
        };
        let before = center(cx);
        win.simulate_keystrokes("= = = = = = =");
        assert!(center(cx).distance(before) < 0.01, "{before:?} to {:?}", center(cx));
        win.simulate_keystrokes("- - -");
        assert!(center(cx).distance(before) < 0.01, "{before:?} to {:?}", center(cx));
    }
}

#[gpui::test]
fn a_label_being_composed_keeps_focus_until_the_text_is_confirmed(cx: &mut TestAppContext) {
    use gpui::{EntityInputHandler, Focusable};
    let mut win = open(cx);
    fit(&mut win, 213., 133.);
    win.simulate_keystrokes("t");
    win.simulate_click(point(px(110.), px(70.)), Default::default());
    win.run_until_parked();
    let view = editing(&mut win);
    let input = view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        e.label.as_ref().unwrap().input.field.clone()
    });
    win.update(|w, cx| {
        input.update(cx, |field, cx| {
            field.replace_and_mark_text_in_range(None, "Orbit", Some(0..5), w, cx);
        });
    });
    win.run_until_parked();
    for control in ["Color and size", "Finish label"] {
        click(&mut win, control);
        assert!(win.debug_bounds("Close style").is_none());
        win.update(|w, cx| {
            assert!(input.focus_handle(cx).is_focused(w));
            assert!(input.read(cx).is_composing());
        });
    }
    win.update(|w, cx| input.update(cx, |field, cx| field.unmark_text(w, cx)));
    win.run_until_parked();
    click(&mut win, "Color and size");
    click(&mut win, "Color 3");
    click(&mut win, "Close style");
    click(&mut win, "Finish label");
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert!(e.label.is_none());
        let mark = &e.picture().layers[0];
        assert!(matches!(&mark.shape,super::Shape::Text {text,..} if text.as_ref()=="Orbit"));
        assert_eq!(mark.color, COLORS[2]);
    });
    assert!(cx.read_from_clipboard().is_none());
}

#[gpui::test]
fn a_second_press_of_a_menu_key_returns_to_the_picture(cx: &mut TestAppContext) {
    let mut win = open(cx);
    fit(&mut win, 213., 133.);
    for (key, menu) in [("m", "Close tools"), ("p", "Close style"), ("o", "Close finish menu")] {
        win.simulate_keystrokes(key);
        bounds(&mut win, menu);
        win.simulate_keystrokes("right");
        win.simulate_event(gpui::KeyDownEvent {
            keystroke: gpui::Keystroke::parse(key).unwrap(),
            is_held: true,
            prefer_character_input: false,
        });
        win.run_until_parked();
        bounds(&mut win, menu);
        win.simulate_keystrokes(key);
        assert!(win.debug_bounds(menu).is_none(), "{key}");
        bounds(&mut win, "Finish");
    }
    assert!(cx.read_from_clipboard().is_none());
}

#[test]
fn active_tool_names_fit_between_the_icon_and_chevron_in_the_desktop_font() {
    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    let mut win = open(&mut cx);
    let mut overflow = Vec::new();
    for (width, height) in [(213., 133.), (320., 200.), (360., 250.), (465., 400.)] {
        fit(&mut win, width, height);
        let button = bounds(&mut win, "Drawing tools");
        let left = button.left() + px(if width < 320. { 2. } else { 22. });
        let right = button.right() - px(if width < 320. { 15. } else { 18. });
        for keys in [
            "ctrl-x", "x", "e", "e", "r", "r", "a", "a", "a", "a", "f", "c", "h", "i", "s", "s", "s", "t", "t", "d",
            "d", "v", "l", "k",
        ] {
            win.simulate_keystrokes(keys);
            let name = win.debug_bounds("Active tool name").unwrap();
            if name.left() < left - px(0.5) || name.right() > right + px(0.5) {
                overflow.push((width, keys, name.size.width, right - left));
            }
        }
    }
    assert!(overflow.is_empty(), "{overflow:?}");
}

#[test]
fn a_compact_tool_hint_fits_the_desktop() {
    use std::time::Duration;
    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    let mut win = open(&mut cx);
    fit(&mut win, 213., 133.);
    win.simulate_keystrokes("s s s");
    let tools = bounds(&mut win, "Drawing tools");
    win.simulate_mouse_move(tools.center(), None, Default::default());
    win.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(1));
    win.run_until_parked();
    win.update(|w, cx| {
        let overlay = w.root::<Overlay>().unwrap().unwrap();
        let canvas = overlay.read(cx).model.read(cx).palette().canvas;
        let scale = w.scale_factor();
        let tip = w
            .painted_quads()
            .iter()
            .map(|q| (q.background.as_solid(), q.bounds))
            .find(|(color, b)| {
                *color == Some(gpui::rgb(canvas).into())
                    && b.size.width.0 > 80. * scale
                    && b.origin.y.0 < f32::from(tools.top()) * scale - 8.
            })
            .expect("the hint above Drawing tools")
            .1;
        assert!(tip.origin.x.0 >= 0. && tip.right().0 <= 213. * scale, "{tip:?}");
    });
}

#[test]
fn the_editor_strips_grow_and_leave_the_picture_clear_at_every_text_size() {
    use crate::{screenshot::editor::EditorLayout, ui::text_sizes};
    use gpui::Font;

    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    let mut win = open(&mut cx);
    win.simulate_keystrokes("a");
    let model = win.update(|w, cx| w.root::<Overlay>().unwrap().unwrap().read(cx).model.clone());
    let scale = f64::from(win.update(|w, _| w.scale_factor()));
    let mut layouts = Vec::new();
    for (width, height) in [(1280., 800.), (640., 400.), (320., 200.), (213., 133.)] {
        let mut rows = Vec::new();
        for pixels in text_sizes::WALK {
            let p = crate::ui::display_palette(text_sizes::set(&model, pixels, &mut win), width);
            let text = p.text_size();
            fit(&mut win, width, height);
            let layout = EditorLayout::new(Pt::from_xy(width, height), text);
            layouts.push((layout.inline, layout.single));
            let chips = ["Standard", "Pointed", "Curved", "Double"];
            let mut buttons = if layout.inline {
                let mut tools: Vec<_> = TOOLS.map(|tool| tool.details().0).into();
                tools.extend(chips);
                tools.extend(["Color 1", "Color 8", "Decrease size", "Increase size"]);
                tools
            } else {
                vec!["Drawing tools", "Color and size"]
            };
            buttons.extend(["Undo", "Redo"]);
            if layout.single {
                buttons.push("Finish");
            } else {
                buttons.extend([
                    "Fit to screen",
                    "Shortcuts",
                    "Cancel",
                    "Ask Agent",
                    "Pin",
                    "Save",
                    "Copy",
                    "Copy and save",
                ]);
            }
            separate(&mut win, &buttons);
            for name in &buttons {
                assert_eq!(bounds(&mut win, name).size.height, px(layout.row), "{pixels}: {name}");
            }
            let size = p.interface.px(if layout.single { 12. } else { 13. });
            assert!(px(layout.row) >= text_sizes::line(size), "{pixels}: {}", layout.row);
            let view = win.update(|w, cx| {
                let v = w.root::<Overlay>().unwrap().unwrap();
                let Screen::Edit(editor) = &v.read(cx).screen else {
                    panic!("not editing")
                };
                editor.viewport(canvas(Pt::from_xy(width, height), text))
            });
            let (top, bottom) = (px(view.origin.y), px(view.origin.y + view.size().y));
            let last = bounds(&mut win, buttons[buttons.len() - 1]);
            assert!(
                bottom <= last.top(),
                "{pixels} at {width} × {height}: {view:?} under {last:?}",
                view = view.size()
            );
            if !layout.single {
                let lowest = if layout.inline { "Color 1" } else { "Drawing tools" };
                assert!(
                    top >= bounds(&mut win, lowest).bottom(),
                    "{pixels} at {width} × {height}"
                );
            }
            if width >= text.grow(213.) {
                let emphasis = Font {
                    weight: p.interface.emphasis(),
                    ..p.interface.font()
                };
                if layout.inline {
                    let size = p.interface.px(if layout.icon < 28. { 12. } else { 13. });
                    for chip in chips {
                        let needed = text_sizes::shaped(&mut win, chip, emphasis.clone(), size);
                        let has = f64::from(f32::from(bounds(&mut win, chip).size.width)) * scale;
                        assert!(
                            has >= needed,
                            "{pixels} at {width} × {height}: {chip} needs {needed}, has {has}"
                        );
                    }
                    let report = crowbar_ui::assert_window_tree(&mut win);
                    let width = report
                        .controls
                        .iter()
                        .find(|c| c.role == gpui::Role::Status && c.name.starts_with("Size "))
                        .and_then(|c| c.bounds)
                        .unwrap();
                    let needed = text_sizes::shaped(&mut win, "3 px", p.mono.font(), p.mono.px(12.));
                    assert!(width.width() >= needed, "{pixels}: {width:?} needs {needed}");
                }
                let label = if layout.single { "Finish" } else { "Cancel" };
                let compact = layout.single || width < text.grow(465.);
                let size = p.interface.px(if compact { 12. } else { 13. });
                let needed = text_sizes::shaped(&mut win, label, emphasis, size);
                let has = f64::from(f32::from(bounds(&mut win, label).size.width)) * scale;
                assert!(
                    has >= needed,
                    "{pixels} at {width} × {height}: {label} needs {needed}, has {has}"
                );
            }
            rows.push(f64::from(layout.row));
        }
        assert!(text_sizes::grows_unless_cramped(&rows, width), "{rows:?}");
    }
    for shape in [(true, false), (false, false), (false, true)] {
        assert!(layouts.contains(&shape), "{shape:?} in {layouts:?}");
    }
}
