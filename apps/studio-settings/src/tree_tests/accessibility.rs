// SPDX-License-Identifier: MIT

use super::compact::{focused, resize};
use super::tests::{allow_motion, apply, click_control, fake_backends, keypress, notify, palettes, set};
use crate::Settings;
use crowbar_actions::appearance::{self, AppearanceChange, PreferenceEdits};
use crowbar_theme::{accessibility::ContrastMode, contrast_ratio};
use crowbar_ui::{assert_window_tree, bind_text_input_keys, capture_window_tree};
use gpui::{Role, TestAppContext, Toggled, px, size};

const MOTION: &str = "Reduced motion preference";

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
    let original = palettes(cx, &view);
    for (name, id, canvas) in [
        ("High Contrast Dark", "high-contrast-dark", 0x000000),
        ("High Contrast Light", "high-contrast-light", 0xffffff),
    ] {
        keypress(cx, "ctrl-f");
        keypress(cx, "ctrl-a");
        cx.simulate_input(name);
        keypress(cx, "enter");
        focused(cx, Role::RadioButton, &format!("Theme: {name}"));
        let preview = palettes(cx, &view).1;
        assert_eq!((preview.contrast, preview.canvas), (ContrastMode::High, canvas));
        assert!(assert_window_tree(cx).find(Role::Status, "Contrast adjusted").is_none());
        assert_eq!(store.display_appearance().unwrap().theme_id(), saved.theme_id());
        keypress(cx, "ctrl-s");
        let high = store.display_appearance().unwrap();
        assert_eq!(high.theme_id(), id);
        assert_eq!(high.preferences(), saved.preferences());
        assert_eq!(palettes(cx, &view).0, preview);
        keypress(cx, "ctrl-z");
        assert_eq!(store.display_appearance().unwrap().theme_id(), saved.theme_id());
        assert_eq!(palettes(cx, &view), original);
    }
}

fn compact_notice_fits(cx: &mut gpui::VisualTestContext, view: &gpui::Entity<Settings>) {
    use crowbar_theme::typography::{TextSize, Weight};
    use gpui::TextRun;
    let report = assert_window_tree(cx);
    assert!(report.find(Role::Button, "Settings pages: Appearance").is_some());
    let bounds = |label| {
        report
            .find(Role::Status, label)
            .unwrap_or_else(|| panic!("missing {label}"))
            .bounds
            .unwrap()
    };
    let scope = bounds("Settings preview");
    let notice = bounds("Safer colors");
    cx.update(|w, cx| {
        let face = view
            .read(cx)
            .pages
            .appearance
            .palettes(&crowbar_ui::FontBook::current(cx))
            .0
            .interface;
        assert_eq!(
            (face.text_size, face.weight),
            (TextSize::new(15).unwrap(), Weight::Bold)
        );
        let scale = f64::from(w.scale_factor());
        assert!(
            scope.y0 >= 0.
                && scope.y1 < notice.y0
                && notice.y1 <= f64::from(f32::from(w.viewport_size().height)) * scale
        );
        for (caption, area) in [("Local", scope), ("Safer colors", notice)] {
            let run = TextRun {
                font: face.font(),
                len: caption.len(),
                ..Default::default()
            };
            let line = w.text_system().shape_line(caption.into(), face.px(12.), &[run], None);
            let needed = f64::from(f32::from(line.width())) * scale;
            assert!(area.width() + 1. >= needed, "{caption} needs {needed}, has {area:?}");
        }
    });
}

#[test]
fn a_private_low_contrast_preview_warns_and_undo_preserves_its_authored_colors() {
    use crowbar_theme::typography::{FontEdits, TextSize, Weight};
    use gpui::TestDispatcher;
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, platform.text_system());
    let cx = &mut app;
    cx.update(crowbar_ui::load_fonts);
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let store = paths.theme_store();
    set(
        &paths,
        PreferenceEdits {
            typography: FontEdits {
                interface_weight: Some(Weight::Bold),
                ..Default::default()
            },
            text_size: TextSize::new(15),
            ..Default::default()
        },
    );
    let before = store.display_appearance().unwrap();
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
    cx.simulate_resize(size(px(980.), px(720.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-f");
    cx.simulate_input("haze");
    keypress(cx, "enter");
    let palette = palettes(cx, &view).1;
    assert_eq!(palette.contrast, ContrastMode::Adjusted);
    assert!(contrast_ratio(palette.text, palette.canvas) >= 4.5);
    assert!(contrast_ratio(palette.line, palette.surface) >= 3.);
    for (width, height) in [(980., 720.), (370., 378.), (213., 133.)] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
        let report = assert_window_tree(cx);
        assert!(report.find(Role::Status, "Contrast adjusted").is_some(), "{width}");
        assert!(
            report
                .controls
                .iter()
                .any(|c| c.role == Role::Button && c.name.starts_with("Undo") && !c.disabled)
        );
    }
    compact_notice_fits(cx, &view);
    keypress(cx, "f11");
    compact_notice_fits(cx, &view);
    keypress(cx, "f11");
    keypress(cx, "ctrl-z");
    assert_eq!(store.display_appearance().unwrap(), before);
    assert_eq!(store.get_theme(&theme.id).unwrap().colors, colors);
    assert_eq!(palettes(cx, &view).1.contrast, ContrastMode::Standard);
    resize(cx, 980., 720.);
    keypress(cx, "ctrl-f");
    keypress(cx, "ctrl-a");
    cx.simulate_input("haze");
    keypress(cx, "enter");
    keypress(cx, "ctrl-s");
    let selected = store.display_appearance().unwrap();
    assert!(selected.is_theme(&theme));
    assert_eq!(selected.colors(), &colors);
    assert_eq!(selected.display_colors().colors.text, palette.text);
    assert!(assert_window_tree(cx).find(Role::Status, "Contrast adjusted").is_some());
}

#[gpui::test]
fn a_theme_waiting_here_follows_a_motion_choice_made_elsewhere_through_save(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let harbor = super::add_harbor(&paths);
    let store = paths.theme_store();
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 980., 720.);
    keypress(cx, "ctrl-f");
    cx.simulate_input("harbor");
    keypress(cx, "enter");
    allow_motion(&paths);
    notify(cx, &view);
    let preview = palettes(cx, &view).1;
    let report = assert_window_tree(cx);
    assert_eq!(report.find(Role::Switch, MOTION).unwrap().toggled, Some(Toggled::False));
    assert!(
        report
            .find(Role::Status, "Reduced motion: Off · Global setting")
            .is_some()
    );
    keypress(cx, "ctrl-s");
    let saved = store.display_appearance().unwrap();
    assert!(saved.is_theme(&harbor));
    assert!(!saved.preferences().reduced_motion);
    assert_eq!(saved.display_colors().colors.accent, preview.accent);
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

#[gpui::test]
fn a_contrast_notice_keeps_the_saved_name_readable_at_desktop_width(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let mut colors = crowbar_theme::builtin::nullkeel_light().colors;
    colors.muted = colors.canvas;
    paths
        .theme_store()
        .save_custom_theme("Zinc", colors, crowbar_theme::Appearance::Light, &[])
        .unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 1280., 690.);
    keypress(cx, "end");
    focused(cx, Role::RadioButton, "Theme: Zinc");
    let report = assert_window_tree(cx);
    let status = |name| report.find(Role::Status, name).unwrap().bounds.unwrap();
    let notice = status("Contrast adjusted");
    let saved = status("Active theme: Nullkeel Dark");
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    assert!(
        notice.x1 < saved.x0 && saved.width() >= 125. * scale,
        "{notice:?} {saved:?}"
    );
}

#[gpui::test]
fn fullscreen_keeps_switch_and_save_rings_inside_the_desktop_focus_frame(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 800., 640.);
    keypress(cx, "f11");
    assert!(cx.update(|w, _| w.is_fullscreen()));
    resize(cx, 213., 133.);
    for _ in 0..8 {
        keypress(cx, "tab");
        let tree = capture_window_tree(cx).unwrap();
        let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
        if report.find(Role::Switch, MOTION).unwrap().id == tree.focus {
            break;
        }
    }
    let ring = |cx: &mut gpui::VisualTestContext, role, name: &str| {
        focused(cx, role, name);
        let bounds = assert_window_tree(cx).find(role, name).unwrap().bounds.unwrap();
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        assert!(bounds.y1 <= (133. - 2. - 4.) * scale, "{name}: {bounds:?} at {scale}");
    };
    ring(cx, Role::Switch, MOTION);
    keypress(cx, "space");
    keypress(cx, "tab");
    ring(cx, Role::Button, "Undo");
    keypress(cx, "tab");
    ring(cx, Role::Button, "Save changes");
}

#[gpui::test]
fn a_preview_with_the_variant_in_its_title_leaves_room_for_the_picture_name(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 1280., 690.);
    click_control(cx, Role::RadioButton, "Theme: Nullkeel Light");
    let report = assert_window_tree(cx);
    let picture = report.find(Role::Status, "Hoarfrost").unwrap().bounds.unwrap();
    let saved = report
        .find(Role::Status, "Active theme: Nullkeel Dark")
        .unwrap()
        .bounds
        .unwrap();
    assert!(picture.x1 < saved.x0, "{picture:?} {saved:?}");
}
