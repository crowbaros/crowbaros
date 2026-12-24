// SPDX-License-Identifier: MIT

use super::compact::{focused, resize};
use super::tests::{apply, fake_backends, keypress, palette, search_theme};
use crate::Settings;
use crowbar_actions::appearance::{self, AppearanceChange, PreferenceEdits};
use crowbar_theme::{accessibility::ContrastMode, contrast_ratio};
use crowbar_ui::{assert_window_tree, bind_text_input_keys, capture_window_tree};
use gpui::{Role, TestAppContext};

#[gpui::test]
fn the_high_contrast_themes_are_chosen_saved_and_undone_like_any_other(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let store = paths.theme_store();
    let saved = store.display_appearance().unwrap();
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 800., 640.);
    let original = palette(cx, &view);
    for (name, id, canvas) in [
        ("High Contrast Dark", "high-contrast-dark", 0x000000),
        ("High Contrast Light", "high-contrast-light", 0xffffff),
    ] {
        search_theme(cx, name);
        focused(cx, Role::RadioButton, &format!("Theme: {name}"));
        let shown = palette(cx, &view);
        assert_eq!((shown.contrast, shown.canvas), (ContrastMode::High, canvas));
        assert!(assert_window_tree(cx).find(Role::Status, "Contrast adjusted").is_none());
        let high = store.display_appearance().unwrap();
        assert_eq!(high.theme_id(), id);
        assert_eq!(high.preferences(), saved.preferences());
        keypress(cx, "ctrl-z");
        assert_eq!(store.display_appearance().unwrap().theme_id(), saved.theme_id());
        assert_eq!(palette(cx, &view), original);
    }
}

#[gpui::test]
fn a_theme_with_faint_text_shows_repaired_colors_and_keeps_its_own(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let store = paths.theme_store();
    let mut colors = crowbar_theme::builtin::nullkeel_dark().colors;
    colors.text = colors.canvas;
    colors.muted = colors.canvas;
    colors.line = colors.surface;
    colors.focus = colors.canvas;
    let theme = store
        .save_custom_theme("Haze", colors.clone(), crowbar_theme::Appearance::Dark, &[])
        .unwrap();
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 980., 720.);
    search_theme(cx, "haze");
    let shown = palette(cx, &view);
    assert_eq!(shown.contrast, ContrastMode::Adjusted);
    assert!(contrast_ratio(shown.text, shown.canvas) >= 4.5);
    assert!(contrast_ratio(shown.line, shown.surface) >= 3.);
    for (width, height) in [(980., 720.), (1920., 1080.), (370., 378.), (213., 133.)] {
        resize(cx, width, height);
        let tree = assert_window_tree(cx);
        assert!(tree.find(Role::Status, "Contrast adjusted").is_some(), "{width}");
    }
    let selected = store.display_appearance().unwrap();
    assert!(selected.is_theme(&theme));
    assert_eq!(selected.colors(), &colors);
    assert_eq!(selected.display_colors().colors.text, shown.text);
}

#[gpui::test]
fn a_high_contrast_theme_names_the_borders_and_shadows_it_replaces(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    apply(
        &paths,
        &AppearanceChange {
            theme: Some("high-contrast-dark".into()),
            preferences: PreferenceEdits {
                visuals: crowbar_theme::style::StyleEdits {
                    style: Some(crowbar_theme::style::Style::Soft),
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let saved = appearance::get(&paths).unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 980., 720.);
    keypress(cx, "ctrl-shift-i");
    let tree = capture_window_tree(cx).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    let sample = report.find(Role::Image, "Style preview: Soft · Comfortable").unwrap();
    let (_, node) = tree.nodes.iter().find(|(id, _)| *id == sample.id).unwrap();
    let note = node.description().unwrap();
    assert!(
        note.contains("Frame border 2 px") && note.contains("Shadow 0 px"),
        "{note}"
    );
    let note = "High contrast themes use bold borders and no shadows.";
    assert!(report.find(Role::Status, note).is_some());
    assert!(report.find(Role::Button, "Style: Soft").is_some());
    assert_eq!(appearance::get(&paths).unwrap(), saved);
}
