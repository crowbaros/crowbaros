// SPDX-License-Identifier: MIT

use super::compact::{focused, resize};
use super::styles::choose;
use super::tests::{apply_theme, click_control, fake_backends, keypress, notify, palette, search_theme, set};
use crate::Settings;
use crowbar_actions::appearance::{self, PreferenceEdits};
use crowbar_theme::typography::TextSize;
use crowbar_ui::assert_window_tree;
use gpui::{Role, TestAppContext, VisualTestContext};

const SMALLEST: TextSize = TextSize::STOPS[0];
const LARGEST: TextSize = TextSize::STOPS[TextSize::STOPS.len() - 1];

pub(super) fn text_app() -> TestAppContext {
    let platform = gpui_platform::current_platform(true);
    let app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    app.update(crate::bind_settings_keys);
    app
}

pub(super) fn assert_text_size(cx: &mut VisualTestContext, size: TextSize) {
    let tree = assert_window_tree(cx);
    let readout = tree.find(Role::SpinButton, "Text size").unwrap();
    assert_eq!(readout.value, Some(size.to_string()));
    assert_eq!(readout.numeric_value, Some(f64::from(size.px())));
    for (name, end) in [("Decrease text size", SMALLEST), ("Increase text size", LARGEST)] {
        assert_eq!(
            tree.find(Role::Button, name).unwrap().disabled,
            size == end,
            "{name} at {size}"
        );
    }
}

fn shown_text_size(cx: &mut VisualTestContext) -> TextSize {
    let tree = assert_window_tree(cx);
    let px = tree.find(Role::SpinButton, "Text size").unwrap().numeric_value.unwrap();
    TextSize::new(px as u8).unwrap()
}

pub(super) fn step_to(cx: &mut VisualTestContext, size: TextSize) {
    for _ in 0..TextSize::STOPS.len() {
        let shown = shown_text_size(cx);
        if shown == size {
            break;
        }
        let button = if shown < size {
            "Increase text size"
        } else {
            "Decrease text size"
        };
        click_control(cx, Role::Button, button);
    }
    assert_text_size(cx, size);
}

#[gpui::test]
fn five_font_pairs_name_the_faces_in_use(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 900.);
    keypress(cx, "ctrl-shift-t");
    focused(cx, Role::Button, "Font pair: Crowbar");
    for (pair, interface, mono) in [
        ("Modern", "Inter", "JetBrains Mono"),
        ("Industrial", "IBM Plex Sans", "IBM Plex Mono"),
        ("Geometric", "Space Grotesk", "Space Mono"),
        ("Traditional", "Source Sans 3", "Source Code Pro"),
        ("Crowbar", "Manrope", "IBM Plex Mono"),
    ] {
        choose(cx, "Font pair", pair);
        let tree = assert_window_tree(cx);
        for (role, request, actual) in [
            ("Interface", interface, "Manrope"),
            ("Monospace", mono, "IBM Plex Mono"),
        ] {
            let label = format!("{role} preview: {actual} · Regular");
            assert!(tree.find(Role::Group, &label).is_some(), "{label}");
            let message = format!("{role}: {request} unavailable · Using {actual}");
            assert_eq!(
                tree.find(Role::Status, &message).is_some(),
                actual != request,
                "{message}"
            );
        }
    }
}

#[gpui::test]
fn families_weights_and_text_size_are_independent_and_hold_for_every_theme(cx: &mut TestAppContext) {
    use crowbar_theme::typography::{Font, Interface, Monospace, Typography, Weight};
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    cx.update(crowbar_ui::bind_text_input_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-t");
    focused(cx, Role::Button, "Font pair: Crowbar");
    keypress(cx, "enter");
    keypress(cx, "end");
    focused(cx, Role::RadioButton, "Font pair: Traditional");
    keypress(cx, "escape");
    focused(cx, Role::Button, "Font pair: Crowbar");
    for (field, value) in [
        ("Interface family", "Source Sans 3"),
        ("Interface weight", "Bold"),
        ("Monospace family", "Space Mono"),
        ("Monospace weight", "Semibold"),
    ] {
        choose(cx, field, value);
    }
    let larger = TextSize::new(16).unwrap();
    step_to(cx, larger);
    let tree = assert_window_tree(cx);
    for name in [
        "Interface preview: Manrope · Bold",
        "Monospace preview: IBM Plex Mono · Semibold",
    ] {
        assert!(tree.find(Role::Group, name).is_some(), "{name}");
    }
    assert!(tree.find(Role::Button, "Font pair: Custom").is_some());
    choose(cx, "Font pair", "Modern");
    let fonts = Typography {
        interface: Font {
            family: Interface::Inter,
            weight: Weight::Bold,
        },
        monospace: Font {
            family: Monospace::JetBrainsMono,
            weight: Weight::Semibold,
        },
    };
    let saved = appearance::get(&paths).unwrap();
    assert_eq!((saved.typography, saved.text_size), (fonts, larger));
    search_theme(cx, "nullkeel light");
    keypress(cx, "ctrl-shift-t");
    let switched = appearance::get(&paths).unwrap();
    assert_eq!(switched.theme_id, "nullkeel-light");
    assert_eq!((switched.typography, switched.text_size), (fonts, larger));
    assert_text_size(cx, larger);
    assert!(assert_window_tree(cx).find(Role::Button, "Font pair: Modern").is_some());
}

#[gpui::test]
fn a_font_choice_reaches_the_window_and_each_font_resets_by_itself(cx: &mut TestAppContext) {
    use gpui::{FontWeight, px};
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 930.);
    keypress(cx, "ctrl-shift-t");
    choose(cx, "Interface weight", "Bold");
    choose(cx, "Monospace weight", "Bold");
    step_to(cx, TextSize::new(15).unwrap());
    let preview = palette(cx, &view);
    assert_eq!(preview.interface.px(13.), px(15.));
    assert_eq!(preview.interface.weight(), FontWeight::BOLD);
    assert_eq!(preview.mono.px(13.), px(15.));
    assert_eq!(preview.mono.weight(), FontWeight::BOLD);
    click_control(cx, Role::Button, "Reset interface font");
    focused(cx, Role::Button, "Interface family: Manrope");
    let next = palette(cx, &view);
    assert_eq!(next.interface.weight(), FontWeight::NORMAL);
    assert_eq!(next.interface.px(13.), px(15.));
    assert_eq!(next.mono, preview.mono);
}

#[test]
fn bundled_weights_cover_interface_and_technical_labels_within_the_line_box() {
    use crowbar_theme::typography::Weight;
    use crowbar_ui::{FONT_MONO, FONT_UI, Typeface};
    use gpui::px;
    let platform = gpui_platform::current_platform(true);
    let app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    app.run_until_parked();
    app.update(|cx| {
        let system = cx.text_system();
        let mut faces = std::collections::HashSet::new();
        for (family, base) in [(FONT_UI, 13.), (FONT_MONO, 11.)] {
            for weight in [Weight::Regular, Weight::Semibold, Weight::Bold] {
                for text_size in TextSize::STOPS {
                    let face = Typeface {
                        family,
                        text_size,
                        leading: text_size,
                        weight,
                    };
                    let id = system.resolve_font(&face.font());
                    faces.insert(id);
                    assert_eq!(system.get_font_for_id(id).unwrap().family.as_ref(), family);
                    let em = face.px(base);
                    let height = system.ascent(id, em) - system.descent(id, em);
                    assert!(height >= em && height <= em * 1.4, "{face:?} {height:?}");
                    let digit = system.advance(id, em, '0').unwrap().width;
                    for ch in (' '..='~').chain("Café · façade … —".chars()) {
                        let glyph = system
                            .advance(id, em, ch)
                            .unwrap_or_else(|_| panic!("{face:?} lacks {ch:?}"));
                        assert!(glyph.width > px(0.));
                        if family == FONT_MONO {
                            assert_eq!(glyph.width, digit, "{face:?} {ch}");
                        }
                    }
                }
            }
        }
        assert_eq!(faces.len(), 6);
    });
}

#[test]
fn long_names_and_both_ends_of_text_size_leave_every_keyboard_choice_in_view() {
    use crowbar_ui::{audit_tree, capture_window_tree};
    use gpui::{VisualTestContext, px};
    let mut app = text_app();
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let nord = crowbar_theme::builtin::nord();
    let theme = paths
        .theme_store()
        .save_custom_theme(&"W".repeat(128), nord.colors, nord.appearance, &[])
        .unwrap();
    apply_theme(&paths, &theme.id, None);
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    let next = |cx: &mut VisualTestContext, role: Role, name: &str| {
        for _ in 0..4 {
            keypress(cx, "tab");
            let tree = capture_window_tree(cx).unwrap();
            let report = audit_tree(Some(&tree)).unwrap();
            let item = report.controls.iter().find(|item| item.id == tree.focus).unwrap();
            if item.role == role && item.name == name {
                break;
            }
            assert!(
                item.name.contains("preview:") || item.name.starts_with("Reset ") || item.name.ends_with(" text size"),
                "{name}: {item:?}"
            );
        }
        focused(cx, role, name);
    };
    let in_view = |cx: &mut VisualTestContext, name: &'static str| {
        let vp = cx.read(|cx| view.read(cx).pages.appearance.scroll.bounds());
        let b = cx.debug_bounds(name).unwrap();
        assert!(
            b.left() >= vp.left()
                && b.right() <= vp.right() - px(8.)
                && b.top() >= vp.top()
                && b.bottom() <= vp.bottom(),
            "{name}: {b:?} outside {vp:?}"
        );
    };
    for (width, height) in [
        (209., 129.),
        (213., 133.),
        (284., 205.),
        (355., 190.),
        (356., 190.),
        (568., 360.),
        (704., 460.),
        (800., 640.),
        (980., 720.),
    ] {
        resize(cx, width, height);
        let large = if height >= 360. { LARGEST } else { TextSize::DEFAULT };
        for size in [large, SMALLEST] {
            keypress(cx, "ctrl-shift-t");
            focused(cx, Role::Button, "Font pair: Crowbar");
            in_view(cx, "Font pair");
            for key in ["enter", "end", "enter"] {
                keypress(cx, key);
            }
            focused(cx, Role::Button, "Font pair: Traditional");
            in_view(cx, "Font pair");
            next(cx, Role::SpinButton, "Text size");
            keypress(cx, "home");
            while shown_text_size(cx) < size {
                keypress(cx, "right");
            }
            focused(cx, Role::SpinButton, "Text size");
            assert_text_size(cx, size);
            in_view(cx, "Text size");
            for (role, family, weight, expected) in [
                ("Interface", "Interface family", "Interface weight", "Source Sans 3"),
                ("Monospace", "Monospace family", "Monospace weight", "Source Code Pro"),
            ] {
                next(cx, Role::Button, &format!("{family}: {expected}"));
                in_view(cx, family);
                keypress(cx, "space");
                focused(cx, Role::RadioButton, &format!("{family}: {expected}"));
                keypress(cx, "escape");
                next(cx, Role::Button, &format!("{weight}: Regular"));
                for key in ["enter", "end", "enter"] {
                    keypress(cx, key);
                }
                focused(cx, Role::Button, &format!("{weight}: Bold"));
                in_view(cx, weight);
                if width <= 568. {
                    for _ in 0..2 {
                        keypress(cx, "shift-tab");
                    }
                    let vp = cx.read(|cx| view.read(cx).pages.appearance.scroll.bounds());
                    let sample = cx.debug_bounds(role).unwrap();
                    assert!(
                        sample.top() >= vp.top() + px(4.) && sample.bottom() <= vp.bottom() - px(4.),
                        "{role} at {size}: {sample:?} outside {vp:?} at {width}"
                    );
                    for _ in 0..2 {
                        keypress(cx, "tab");
                    }
                    focused(cx, Role::Button, &format!("{weight}: Bold"));
                }
                assert!(
                    assert_window_tree(cx)
                        .controls
                        .iter()
                        .any(|c| c.name.starts_with(&format!("{role} preview:")) && c.name.ends_with("· Bold"))
                );
            }
            set(
                &paths,
                PreferenceEdits {
                    typography: crowbar_theme::typography::FontEdits {
                        pairing: Some(crowbar_theme::typography::Pairing::Crowbar),
                        interface_weight: Some(Default::default()),
                        monospace_weight: Some(Default::default()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            );
            notify(cx, &view);
        }
    }
}

#[gpui::test]
fn a_reset_that_disappears_leaves_the_keyboard_on_its_font(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 980., 720.);
    keypress(cx, "ctrl-shift-t");
    choose(cx, "Interface weight", "Bold");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Reset interface font");
    set(
        &paths,
        PreferenceEdits {
            typography: crowbar_theme::typography::FontEdits {
                interface_weight: Some(Default::default()),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    notify(cx, &view);
    focused(cx, Role::Button, "Interface family: Manrope");
    keypress(cx, "enter");
    focused(cx, Role::RadioButton, "Interface family: Manrope");
}

#[gpui::test]
fn font_weights_saved_elsewhere_show_over_an_earlier_choice_here(cx: &mut TestAppContext) {
    use crowbar_theme::typography::{FontEdits, Weight};
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (settings, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 900.);
    keypress(cx, "ctrl-shift-t");
    choose(cx, "Interface weight", "Bold");
    set(
        &paths,
        PreferenceEdits {
            typography: FontEdits {
                interface_weight: Some(Weight::Semibold),
                monospace_weight: Some(Weight::Bold),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    notify(cx, &settings);
    let weights = |cx: &mut VisualTestContext, interface| {
        let report = assert_window_tree(cx);
        for name in [&format!("Interface weight: {interface}"), "Monospace weight: Bold"] {
            assert!(report.find(Role::Button, name).is_some(), "{name}");
        }
    };
    weights(cx, "Semibold");
}

#[test]
fn wide_font_controls_align_at_every_text_size() {
    let mut app = text_app();
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let (_, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 1280., 900.);
    keypress(cx, "ctrl-shift-t");
    choose(cx, "Interface weight", "Bold");
    for size in TextSize::STOPS {
        step_to(cx, size);
        for (left, right) in [
            ("Interface family", "Monospace family"),
            ("Interface weight", "Monospace weight"),
        ] {
            let a = cx.debug_bounds(left).unwrap();
            let b = cx.debug_bounds(right).unwrap();
            assert!(a.right() < b.left());
            assert_eq!(a.top(), b.top(), "{left} and {right} at {size}");
        }
    }
}
