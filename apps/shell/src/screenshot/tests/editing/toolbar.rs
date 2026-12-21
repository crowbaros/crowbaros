// SPDX-License-Identifier: MIT
use super::{
    COLORS, LauncherClient, Overlay, Pt, Screen, bounds, canvas, click, drag, editing, fit, open, show, test_model,
};
use crowbar_markup::{Arrow, Mark, Redaction, Shape, Spotlight};
use gpui::{Entity, TestAppContext, point, px};

fn layer(view: &Entity<Overlay>, cx: &TestAppContext) -> Mark {
    view.read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        e.picture().layers[0].clone()
    })
}

#[test]
fn the_wide_toolbar_keeps_every_tool_and_the_longest_style_row_in_reach() {
    use crate::{screenshot::editor::EditorLayout, ui::text_sizes};
    use crowbar_theme::typography::{Font, Weight};
    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    let model = test_model(LauncherClient::default(), &mut cx);
    model.update(&mut cx, |m, _| {
        let mut catalog = crate::theme_catalog::fallback(true, None).saved.catalog;
        catalog.active.typography.locked.interface = Some(Font {
            weight: Weight::Bold,
            ..Default::default()
        });
        catalog.active.typography.locked.monospace = Some(Font {
            weight: Weight::Bold,
            ..Default::default()
        });
        m.themes = Some(catalog);
    });
    let mut win = show(&model, &mut cx);
    win.simulate_keystrokes("e ctrl-a");
    win.run_until_parked();
    click(&mut win, "Sample");
    win.simulate_click(point(px(400.), px(300.)), Default::default());
    win.run_until_parked();
    win.simulate_keystrokes("a 4 p end");
    for _ in 0..27 {
        win.simulate_keystrokes("enter");
    }
    win.simulate_keystrokes("escape");
    for pixels in text_sizes::WALK {
        let text = text_sizes::set(&model, pixels, &mut win).text_size();
        for (width, height) in [(640., 192.), (640., 400.), (759., 600.), (760., 500.), (1280., 960.)] {
            let (width, height) = (text.grow(width), text.grow(height));
            fit(&mut win, width, height);
            let layout = EditorLayout::new(Pt::from_xy(width, height), text);
            assert!(layout.inline, "{pixels} at {width} × {height}");
            let tools = [
                "Select",
                "Arrow",
                "Line",
                "Pen",
                "Highlight",
                "Text",
                "Number",
                "Rectangle",
                "Ellipse",
                "Spotlight",
                "Redact",
                "Crop",
                "Cut",
                "Sample",
                "Undo",
                "Redo",
                "Fit to screen",
                "Shortcuts",
            ];
            let styles = [
                "Standard",
                "Pointed",
                "Curved",
                "Double",
                "Color 1",
                "Color 2",
                "Color 3",
                "Color 4",
                "Color 5",
                "Color 6",
                "Color 7",
                "Color 8",
                "Sampled color",
                "Decrease size",
                "Increase size",
            ];
            for row in [tools.as_slice(), styles.as_slice()] {
                let mut edge = px(0.);
                for name in row {
                    let rect = bounds(&mut win, name);
                    assert!(rect.left() >= edge, "{pixels}: {name} at {rect:?} after {edge:?}");
                    assert!(
                        rect.size.width >= px(24.) && rect.size.height == px(layout.row),
                        "{pixels}: {name} at {rect:?}"
                    );
                    edge = rect.right();
                }
            }
            assert!(layout.row >= 24.);
            assert!(bounds(&mut win, "Arrow").bottom() < bounds(&mut win, "Standard").top());
            let view = editing(&mut win);
            let top = view.read_with(&cx, |v, _| {
                let Screen::Edit(editor) = &v.screen else {
                    panic!("not editing")
                };
                assert_eq!(editor.width, 46.5);
                editor.viewport(canvas(Pt::from_xy(width, height), text)).origin.y
            });
            assert!(bounds(&mut win, "Color 1").bottom() <= px(top - 6.));
            assert!(bounds(&mut win, "Cancel").top() >= px(height - top + 6.));
        }
    }
}

#[gpui::test]
fn choosing_tools_exposes_only_their_applicable_options(cx: &mut TestAppContext) {
    let mut win = open(cx);
    fit(&mut win, 640., 400.);
    for (tool, variants, ink) in [
        ("Select", &[][..], false),
        ("Arrow", &["Standard", "Pointed", "Curved", "Double"], true),
        ("Line", &[], true),
        ("Pen", &[], true),
        ("Highlight", &[], true),
        ("Text", &["Pill", "Plain"], true),
        ("Number", &[], true),
        ("Rectangle", &["Outline", "Filled"], true),
        ("Ellipse", &["Outline", "Filled"], true),
        ("Spotlight", &["Oval", "Box", "Round"], true),
        ("Redact", &["Solid", "Mosaic", "Blur"], false),
        ("Crop", &[], false),
        ("Cut", &["Cut strip", "Insert"], false),
        ("Sample", &[], false),
    ] {
        click(&mut win, tool);
        let tree = crowbar_ui::assert_window_tree(&mut win);
        let active = tree.find(gpui::Role::Button, tool).unwrap();
        assert_eq!(active.toggled, Some(true.into()), "{tool}");
        assert_eq!(win.debug_bounds("Color 1").is_some(), ink, "{tool}");
        assert_eq!(win.debug_bounds("Increase size").is_some(), ink, "{tool}");
        for &variant in variants.iter().rev() {
            click(&mut win, variant);
            let report = crowbar_ui::assert_window_tree(&mut win);
            for &other in variants {
                let chip = report.find(gpui::Role::Button, other).unwrap();
                assert_eq!(chip.toggled, Some((variant == other).into()), "{tool} {other}");
            }
            assert_eq!(win.debug_bounds("Increase size").is_some(), ink && variant != "Filled");
        }
    }
    editing(&mut win).read_with(cx, |v, _| {
        let Screen::Edit(e) = &v.screen else {
            panic!("not editing")
        };
        assert!(!e.document.can_undo() && e.picture().layers.is_empty());
    });
}

#[gpui::test]
fn stroke_sizes_show_only_significant_tenths(cx: &mut TestAppContext) {
    let mut win = open(cx);
    win.simulate_keystrokes("f");
    let view = editing(&mut win);
    for (width, expected) in [(6.000_000_5, "Size 6 px"), (4.51, "Size 4.5 px")] {
        view.update(cx, |v, cx| {
            let Screen::Edit(e) = &mut v.screen else {
                panic!("not editing")
            };
            e.width = width;
            cx.notify();
        });
        win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert!(tree.find(gpui::Role::Status, expected).is_some());
    }
}

#[gpui::test]
fn a_selected_arrow_can_change_style_without_moving_or_losing_its_history(cx: &mut TestAppContext) {
    let mut win = open(cx);
    click(&mut win, "Arrow");
    click(&mut win, "Pointed");
    drag(&mut win, (300., 240.), (500., 360.));
    click(&mut win, "Select");
    win.simulate_click(point(px(400.), px(300.)), Default::default());
    win.run_until_parked();
    let view = editing(&mut win);
    let original = layer(&view, cx);
    assert_eq!(original.shape, Shape::Arrow(Arrow::Pointed));
    click(&mut win, "Double");
    let preview = view.read_with(cx, |v, _| v.preview.clone());
    click(&mut win, "Double");
    view.read_with(cx, |v, _| assert!(std::sync::Arc::ptr_eq(&preview, &v.preview)));
    click(&mut win, "Color 6");
    let recolored = view.read_with(cx, |v, _| v.preview.clone());
    click(&mut win, "Color 6");
    view.read_with(cx, |v, _| assert!(std::sync::Arc::ptr_eq(&recolored, &v.preview)));
    click(&mut win, "Increase size");
    let mut changed = original.clone();
    changed.shape = Shape::Arrow(Arrow::Double);
    changed.color = COLORS[5];
    changed.width += 1.5;
    assert_eq!(layer(&view, cx), changed);
    win.simulate_keystrokes("p - escape");
    assert_eq!(layer(&view, cx).width, original.width);
    win.simulate_keystrokes("ctrl-z");
    assert_eq!(layer(&view, cx), changed);
    win.simulate_keystrokes("ctrl-z ctrl-z ctrl-z");
    assert_eq!(layer(&view, cx), original);
    win.simulate_keystrokes("ctrl-y ctrl-y ctrl-y");
    assert_eq!(layer(&view, cx), changed);
    assert!(cx.read_from_clipboard().is_none());
}

#[gpui::test]
fn tab_cycles_the_tool_or_selected_mark_in_both_directions(cx: &mut TestAppContext) {
    let mut win = open(cx);
    let view = editing(&mut win);
    win.simulate_keystrokes("a shift-tab");
    drag(&mut win, (300., 240.), (500., 360.));
    assert_eq!(layer(&view, cx).shape, Shape::Arrow(Arrow::Double));
    win.simulate_keystrokes("v");
    win.simulate_click(point(px(400.), px(300.)), Default::default());
    win.simulate_keystrokes("tab");
    assert_eq!(layer(&view, cx).shape, Shape::Arrow(Arrow::Standard));
    win.simulate_keystrokes("ctrl-z");
    assert_eq!(layer(&view, cx).shape, Shape::Arrow(Arrow::Double));
}

#[gpui::test]
fn a_variant_changes_the_selected_shape_and_preserves_its_bounds(cx: &mut TestAppContext) {
    let mut win = open(cx);
    let view = editing(&mut win);
    for (tool, chip, target) in [
        ("Rectangle", "Filled", Shape::Rectangle { filled: true }),
        ("Ellipse", "Filled", Shape::Ellipse { filled: true }),
        ("Spotlight", "Round", Shape::Spotlight(Spotlight::Rounded)),
        ("Redact", "Blur", Shape::Redact(Redaction::Blur)),
    ] {
        click(&mut win, tool);
        drag(&mut win, (300., 240.), (500., 360.));
        click(&mut win, "Select");
        win.simulate_click(point(px(400.), px(300.)), Default::default());
        win.run_until_parked();
        let original = layer(&view, cx);
        let mut expected = original.clone();
        expected.shape = target;
        assert_ne!(original, expected);
        click(&mut win, chip);
        assert_eq!(layer(&view, cx), expected);
        win.simulate_keystrokes("ctrl-z");
        assert_eq!(layer(&view, cx), original);
        win.simulate_keystrokes("ctrl-z");
    }
}

#[gpui::test]
fn a_label_accepts_styles_while_typing_and_again_after_selection(cx: &mut TestAppContext) {
    let mut win = open(cx);
    click(&mut win, "Text");
    let at = point(px(340.), px(260.));
    win.simulate_click(at, Default::default());
    win.run_until_parked();
    win.simulate_input("A");
    click(&mut win, "Plain");
    win.simulate_input("B");
    click(&mut win, "Finish label");
    let view = editing(&mut win);
    let plain = layer(&view, cx);
    assert!(matches!(&plain.shape, Shape::Text { text, pill: false, .. } if text.as_ref() == "AB"));
    win.simulate_click(at + point(px(5.), px(5.)), Default::default());
    win.run_until_parked();
    click(&mut win, "Pill");
    click(&mut win, "Increase size");
    let pill = layer(&view, cx);
    assert_eq!(pill.start, plain.start);
    assert!(pill.width > plain.width && pill.end.y > plain.end.y);
    assert!(matches!(&pill.shape, Shape::Text { text, pill: true, .. } if text.as_ref() == "AB"));
    win.simulate_keystrokes("ctrl-z ctrl-z");
    assert_eq!(layer(&view, cx), plain);
}

#[gpui::test]
fn the_narrow_tool_menu_and_the_redaction_key_reach_all_masks(cx: &mut TestAppContext) {
    let mut win = open(cx);
    fit(&mut win, 320., 200.);
    let view = editing(&mut win);
    for (key, expected) in [
        ("d", Redaction::Solid),
        ("d", Redaction::Mosaic),
        ("m d", Redaction::Blur),
        ("d", Redaction::Solid),
        ("tab", Redaction::Mosaic),
        ("tab", Redaction::Blur),
        ("tab", Redaction::Solid),
    ] {
        win.simulate_keystrokes(key);
        view.read_with(cx, |v, _| {
            let Screen::Edit(e) = &v.screen else {
                panic!("not editing")
            };
            assert_eq!(e.redaction, expected);
        });
    }
}
