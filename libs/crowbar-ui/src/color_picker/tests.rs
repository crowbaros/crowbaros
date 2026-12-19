// SPDX-License-Identifier: MIT

use super::*;
use crate::{assert_window_tree, capture_window_tree};
use crowbar_theme::editing::{Vision, max_srgb_chroma};
use gpui::{Context, Modifiers, Render, TestAppContext, point, size};
use proptest::prelude::*;

struct Editor {
    picker: ColorPicker,
    color: u32,
    events: Vec<ColorPick>,
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.picker.inline(
            self.color,
            ContrastTargets::against([(0xffffff, 4.5)], Vision::Standard),
            UiPalette::default(),
            window,
            cx.listener(|this, event: &ColorPick, _, cx| {
                if let ColorPick::Commit { rgb, .. } = event {
                    this.color = *rgb;
                }
                this.events.push(*event);
                cx.notify();
            }),
        )
    }
}

fn fixture(cx: &mut TestAppContext) -> (gpui::Entity<Editor>, &mut gpui::VisualTestContext) {
    let (editor, cx) = cx.add_window_view(|w, cx| {
        let picker = ColorPicker::new(cx);
        picker.focus(w, cx);
        Editor {
            picker,
            color: 0x49d7e8,
            events: Vec::new(),
        }
    });
    cx.simulate_resize(size(px(320.), px(300.)));
    cx.run_until_parked();
    (editor, cx)
}

#[gpui::test]
fn the_window_names_both_sliders_and_reports_live_values_and_focus(cx: &mut TestAppContext) {
    let (editor, cx) = fixture(cx);
    let tree = capture_window_tree(cx).unwrap();
    let report = crate::audit_tree(Some(&tree)).unwrap();
    for label in ["Lightness and chroma", "Hue"] {
        let slider = report.find(Role::Slider, label).unwrap();
        let node = tree.nodes.iter().find(|(id, _)| *id == slider.id).unwrap();
        assert!(node.1.description().is_some());
        assert!(slider.numeric_value.is_some());
        assert!(slider.value.is_some());
    }
    let plane = report.find(Role::Slider, "Lightness and chroma").unwrap();
    assert_eq!(tree.focus, plane.id);
    cx.simulate_keystrokes("down shift-down");
    let after = assert_window_tree(cx);
    let moved = after.find(Role::Slider, "Lightness and chroma").unwrap();
    let delta = plane.numeric_value.unwrap() - moved.numeric_value.unwrap();
    assert!((delta - 11.).abs() < 1e-8);
    assert_ne!(moved.value, plane.value);
    cx.read(|cx| {
        assert!(matches!(
            editor.read(cx).events.as_slice(),
            [
                ColorPick::Commit { repeated: false, .. },
                ColorPick::Commit { repeated: false, .. }
            ]
        ));
    });
}

#[gpui::test]
fn drags_preview_until_one_release_even_outside_and_escape_restores_the_cursor(cx: &mut TestAppContext) {
    let (editor, cx) = fixture(cx);
    let tree = assert_window_tree(cx);
    let scale = cx.update(|w, _| w.scale_factor());
    let plane = tree.find(Role::Slider, "Lightness and chroma").unwrap();
    let center = plane.center_logical(scale).unwrap();
    let beyond = point(px(339.), px(34.));
    let events = |cx: &gpui::VisualTestContext| cx.read(|cx| editor.read(cx).events.clone());
    cx.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(beyond, MouseButton::Left, Modifiers::default());
    assert!(matches!(
        events(cx).as_slice(),
        [ColorPick::Preview(_), ColorPick::Preview(_)]
    ));
    cx.simulate_keystrokes("escape");
    cx.simulate_mouse_up(beyond, MouseButton::Left, Modifiers::default());
    assert!(matches!(events(cx).as_slice(), [_, _, ColorPick::Cancel]));
    assert_eq!(
        assert_window_tree(cx)
            .find(Role::Slider, "Lightness and chroma")
            .unwrap()
            .value,
        plane.value
    );
    cx.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(beyond, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(beyond, MouseButton::Left, Modifiers::default());
    assert!(
        matches!(&events(cx)[3..], [ColorPick::Preview(_), ColorPick::Preview(a), ColorPick::Commit { rgb: b, repeated: false }] if a == b)
    );
    cx.read(|cx| {
        let selection = editor.read(cx).picker.0.selection.get();
        assert!((selection.chroma - max_srgb_chroma(selection.lightness, selection.hue)).abs() < 1e-8);
    });
}

#[gpui::test]
fn gray_retains_hue_and_the_strip_accepts_fine_coarse_and_page_steps(cx: &mut TestAppContext) {
    let (editor, cx) = fixture(cx);
    let cursor = |cx: &gpui::VisualTestContext| cx.read(|cx| editor.read(cx).picker.0.selection.get());
    let original = cursor(cx);
    cx.simulate_keystrokes("home");
    assert!(cursor(cx).chroma.abs() < 1e-8);
    assert!((cursor(cx).hue - original.hue).abs() < 1e-8);
    cx.update(|w, cx| editor.read(cx).picker.0.hue.clone().focus(w, cx));
    for (keys, expected) in [
        ("end", 360.),
        ("pagedown left", 329.),
        ("home shift-up", 10.),
        ("pageup right", 41.),
    ] {
        cx.simulate_keystrokes(keys);
        assert!((cursor(cx).hue - expected).abs() < 1e-8);
    }
    cx.update(|w, cx| editor.read(cx).picker.clone().focus(w, cx));
    cx.simulate_keystrokes("shift-right");
    let saturated = cursor(cx);
    assert!((saturated.chroma - 0.02).abs() < 1e-8);
    assert!((saturated.hue - 41.).abs() < 1e-8);
    cx.simulate_keystrokes("end");
    let edge = cursor(cx);
    assert!((edge.chroma - max_srgb_chroma(edge.lightness, 41.)).abs() < 1e-8);
}

#[test]
fn syncing_display_primaries_places_the_cursor_inside_the_gamut_without_changing_rgb() {
    use crowbar_theme::editing::{SrgbGamut, oklch_to_rgb};
    for rgb in [0xff0000, 0x00ff00, 0x0000ff, 0xffff00, 0x00ffff, 0xff00ff] {
        let c = Selection::default().sync(rgb);
        assert!(SrgbGamut::new(c.lightness, c.hue).contains(c.chroma), "{rgb:06x}");
        assert_eq!(oklch_to_rgb(c.lightness, c.chroma, c.hue).rgb, rgb);
    }
}

proptest! {
    #[test]
    fn reversing_lightness_or_hue_steps_inside_the_axis_restores_the_color(
        rgb in 0u32..=0xffffff, coarse in any::<bool>(), count in 1..=4u8,
    ) {
        let start = Selection::default().sync(rgb);
        let modifiers = if coarse { Modifiers::shift() } else { Modifiers::none() };
        let distance = f64::from(count) * if coarse { 10. } else { 1. };
        for (part, room, more, less) in [
            (Part::Plane, (1. - start.lightness) * 100., "up", "down"),
            (Part::Hue, 360. - start.hue, "right", "left"),
        ] {
            let keys = if room >= distance { [more, less] } else { [less, more] };
            let mut cursor = start;
            for key in keys {
                for _ in 0..count {
                    cursor = cursor.step(part, key, modifiers).unwrap();
                    cursor = cursor.sync(cursor.rgb);
                }
            }
            prop_assert_eq!(cursor.rgb, rgb);
            prop_assert!((cursor.chroma - start.chroma).abs() < 1e-8);
        }
    }
}

#[gpui::test]
fn lightness_and_hue_keys_restore_saturated_colors_after_gamut_clipping(cx: &mut TestAppContext) {
    let (editor, cx) = fixture(cx);
    for rgb in [0xff8800, 0x00ff00, 0x0000ff] {
        cx.update(|w, cx| {
            editor.update(cx, |e, cx| {
                e.color = rgb;
                e.picker.focus(w, cx);
                cx.notify();
            });
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("shift-up shift-down");
        assert_eq!(cx.read(|cx| editor.read(cx).color), rgb);
        cx.update(|w, cx| editor.read(cx).picker.0.hue.clone().focus(w, cx));
        cx.simulate_keystrokes("shift-right shift-left");
        assert_eq!(cx.read(|cx| editor.read(cx).color), rgb);
    }
}

#[test]
fn choosing_new_chroma_or_an_external_color_replaces_the_clipped_request() {
    let step = |color: Selection, key| color.step(Part::Plane, key, Modifiers::shift()).unwrap();
    let green = Selection::default().sync(0x00ff00);
    let pale = step(green, "up");
    assert!(pale.chroma < green.chroma);
    let muted = step(pale, "left");
    assert!((step(muted, "down").chroma - muted.chroma).abs() < 1e-8);
    assert_eq!(step(step(pale, "home"), "down").chroma, 0.);
    let next = pale.sync(0x778899);
    assert_eq!(step(step(next, "up"), "down").rgb, 0x778899);
}

#[test]
fn blue_stays_selectable_beyond_the_first_edge_and_arrows_can_cross_the_gap() {
    let step = |color: Selection, key| color.step(Part::Plane, key, Modifiers::none()).unwrap();
    for rgb in [0x000080, 0x0000ff, 0x0022ff] {
        let blue = Selection::default().sync(rgb);
        let first = max_srgb_chroma(blue.lightness, blue.hue);
        assert!(blue.chroma > first);
        let edge = step(blue, "end");
        assert_eq!(edge.rgb, rgb);
        let darker = step(blue, "down");
        assert!(darker.lightness < blue.lightness);
        assert!((darker.chroma - blue.chroma).abs() < 0.01);
        assert!((darker.hue - blue.hue).abs() < 1e-8);
        let gray = step(blue, "home");
        assert_eq!(step(gray, "end").rgb, rgb);
        let mut cursor = gray;
        for _ in 0..200 {
            cursor = step(cursor, "right");
        }
        assert_eq!(cursor.rgb, rgb);
        for _ in 0..200 {
            cursor = step(cursor, "left");
        }
        assert!(cursor.chroma < 1e-8);
    }
}

#[gpui::test]
fn only_a_hue_drag_limits_the_plane_resolution_until_release_or_escape(cx: &mut TestAppContext) {
    let (editor, cx) = fixture(cx);
    cx.simulate_resize(size(px(810.), px(520.)));
    cx.run_until_parked();
    let scale = cx.update(|w, _| w.scale_factor());
    let tree = assert_window_tree(cx);
    let center = |name| tree.find(Role::Slider, name).unwrap().center_logical(scale).unwrap();
    let image = |cx: &gpui::VisualTestContext| cx.read(|cx| editor.read(cx).picker.plane_for_test().unwrap());
    let original = image(cx);
    let plane = center("Lightness and chroma");
    cx.simulate_mouse_down(plane, MouseButton::Left, Modifiers::none());
    assert!(std::sync::Arc::ptr_eq(&original, &image(cx)));
    cx.simulate_mouse_up(plane, MouseButton::Left, Modifiers::none());
    let hue = center("Hue");
    let preview = size(gpui::DevicePixels(320), gpui::DevicePixels(144));
    assert_ne!(original.size(0), preview);
    for cancel in [true, false] {
        cx.simulate_mouse_down(hue, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(hue + point(px(45.), px(0.)), MouseButton::Left, Modifiers::none());
        assert_eq!(image(cx).size(0), preview);
        if cancel {
            cx.simulate_keystrokes("escape");
            assert_eq!(image(cx).size(0), original.size(0));
        }
        cx.simulate_mouse_up(hue, MouseButton::Left, Modifiers::none());
        assert_eq!(image(cx).size(0), original.size(0));
    }
}

#[gpui::test]
fn the_hue_rail_preserves_lightness_and_cancels_an_interrupted_drag(cx: &mut TestAppContext) {
    let (editor, cx) = fixture(cx);
    let tree = assert_window_tree(cx);
    let scale = cx.update(|w, _| w.scale_factor());
    let center = tree.find(Role::Slider, "Hue").unwrap().center_logical(scale).unwrap();
    let cursor = |cx: &gpui::VisualTestContext| cx.read(|cx| editor.read(cx).picker.0.selection.get());
    let original = cursor(cx);
    cx.simulate_mouse_down(center, MouseButton::Left, Modifiers::none());
    let far = point(px(500.), px(0.));
    cx.simulate_mouse_move(far, MouseButton::Left, Modifiers::none());
    assert_eq!(cursor(cx).hue, 360.);
    assert_eq!(cursor(cx).lightness, original.lightness);
    cx.simulate_mouse_move(far, None, Modifiers::none());
    assert_eq!(cursor(cx).rgb, original.rgb);
    assert_eq!(cursor(cx).hue, original.hue);
    cx.simulate_mouse_down(center, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(far, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(far, MouseButton::Left, Modifiers::none());
    cx.read(|cx| {
        let Editor { color, events, .. } = editor.read(cx);
        assert!(matches!(events.as_slice(), [
            ColorPick::Preview(_), ColorPick::Preview(_), ColorPick::Cancel,
            ColorPick::Preview(_), ColorPick::Preview(a), ColorPick::Commit { rgb: b, repeated: false }
        ] if a == b && b == color));
    });
}
