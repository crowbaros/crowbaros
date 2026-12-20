// SPDX-License-Identifier: MIT

use super::compact::{focused, resize};
use super::tests::{click_control, fake_backends, keypress, notify};
use crate::Settings;
use crowbar_actions::appearance::{self, AppearanceSetArgs};
use crowbar_theme::{accessibility::ContrastMode, contrast_ratio};
use crowbar_ui::{assert_window_tree, bind_text_input_keys, capture_window_tree};
use gpui::{Role, TestAppContext, Toggled, px, size};

#[gpui::test]
fn high_contrast_can_be_previewed_saved_and_released_without_losing_the_design(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let store = paths.theme_store();
    let saved = store.display_appearance().unwrap();
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    cx.simulate_resize(size(px(800.), px(640.)));
    cx.run_until_parked();
    let palettes = |cx: &gpui::VisualTestContext| {
        cx.read(|cx| {
            view.read(cx)
                .pages
                .appearance
                .palettes(&crowbar_ui::FontBook::current(cx))
        })
    };
    let original = palettes(cx);
    cx.simulate_keystrokes("tab tab tab tab tab tab tab tab");
    cx.run_until_parked();
    let tree = capture_window_tree(cx).unwrap();
    let controls = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    let toggle = controls.find(Role::Switch, "High contrast").unwrap();
    assert_eq!(toggle.toggled, Some(Toggled::False));
    assert_eq!(tree.focus, toggle.id);
    resize(cx, 213., 133.);
    focused(cx, Role::Switch, "High contrast");
    keypress(cx, "shift-tab");
    focused(cx, Role::Switch, "Reduced motion preference");
    keypress(cx, "tab");
    focused(cx, Role::Switch, "High contrast");
    keypress(cx, "space");
    focused(cx, Role::Switch, "High contrast");
    let (frame, preview) = palettes(cx);
    assert_eq!(frame.contrast, ContrastMode::High);
    assert_eq!(preview.contrast, ContrastMode::High);
    assert_eq!(preview.canvas, 0);
    assert!(
        assert_window_tree(cx)
            .find(Role::Status, "High contrast: On · Unsaved global setting")
            .is_some()
    );
    assert_eq!(store.display_appearance().unwrap(), saved);
    keypress(cx, "ctrl-z");
    assert_eq!(palettes(cx), original);
    resize(cx, 800., 640.);
    click_control(cx, Role::Switch, "High contrast");
    keypress(cx, "ctrl-s");
    let high = store.display_appearance().unwrap();
    assert!(high.preferences().high_contrast);
    assert_eq!(high.colors(), saved.colors());
    click_control(cx, Role::Switch, "High contrast");
    let (frame, preview) = palettes(cx);
    assert_eq!(frame.contrast, ContrastMode::High);
    assert_eq!(preview, original.1);
    keypress(cx, "ctrl-s");
    assert_eq!(palettes(cx), original);
    assert_eq!(store.display_appearance().unwrap().preferences(), saved.preferences());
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
    appearance::set(
        &paths,
        &AppearanceSetArgs {
            typography: FontEdits {
                interface_weight: Some(Weight::Bold),
                ..Default::default()
            },
            text_size: TextSize::new(15),
            ..Default::default()
        },
    )
    .unwrap();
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
    let palette = cx.read(|cx| view.read(cx).pages.appearance.active_palette());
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
    assert_eq!(
        cx.read(|cx| view.read(cx).pages.appearance.active_palette().contrast),
        ContrastMode::Standard
    );
    resize(cx, 980., 720.);
    keypress(cx, "ctrl-f");
    keypress(cx, "ctrl-a");
    cx.simulate_input("haze");
    keypress(cx, "enter");
    keypress(cx, "ctrl-s");
    let selected = store.display_appearance().unwrap();
    assert!(selected.matches_theme(&theme));
    assert_eq!(selected.colors(), &colors);
    assert_eq!(selected.effective_colors().text, palette.text);
    assert!(assert_window_tree(cx).find(Role::Status, "Contrast adjusted").is_some());
    for expected in [ContrastMode::High, ContrastMode::Adjusted] {
        click_control(cx, Role::Switch, "High contrast");
        keypress(cx, "ctrl-s");
        assert_eq!(
            cx.read(|cx| view.read(cx).pages.appearance.active_palette().contrast),
            expected
        );
        assert_eq!(store.display_appearance().unwrap().colors(), &colors);
    }
}

#[gpui::test]
fn a_catalog_preview_follows_external_access_preferences_through_save(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let harbor = super::add_harbor(&paths);
    let store = paths.theme_store();
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(980.), px(720.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-f");
    cx.simulate_input("harbor");
    keypress(cx, "enter");
    appearance::set(
        &paths,
        &AppearanceSetArgs {
            high_contrast: Some(true),
            reduced_motion: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    notify(cx, &view, &paths);
    let preview = cx.read(|cx| view.read(cx).pages.appearance.active_palette());
    assert_eq!(preview.contrast, ContrastMode::High);
    let report = assert_window_tree(cx);
    assert_eq!(
        report.find(Role::Switch, "High contrast").unwrap().toggled,
        Some(Toggled::True)
    );
    assert_eq!(
        report.find(Role::Switch, "Reduced motion preference").unwrap().toggled,
        Some(Toggled::False)
    );
    keypress(cx, "ctrl-s");
    let saved = store.display_appearance().unwrap();
    assert!(saved.matches_theme(&harbor));
    assert!(saved.preferences().high_contrast);
    assert!(!saved.preferences().reduced_motion);
    assert_eq!(saved.effective_colors().accent, preview.accent);
    click_control(cx, Role::Switch, "High contrast");
    keypress(cx, "ctrl-s");
    assert_eq!(store.display_appearance().unwrap().effective_colors(), harbor.colors);
}

#[gpui::test]
fn high_contrast_describes_the_forced_material_and_preserves_the_glass_choice(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let saved = appearance::set(
        &paths,
        &AppearanceSetArgs {
            high_contrast: Some(true),
            visuals: crowbar_theme::style::StyleEdits {
                style: Some(crowbar_theme::style::Style::Glass),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(980.), px(720.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-shift-i");
    let tree = capture_window_tree(cx).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    let sample = report.find(Role::Image, "Style preview: Glass · Comfortable").unwrap();
    let (_, node) = tree.nodes.iter().find(|(id, _)| *id == sample.id).unwrap();
    let note = node.description().unwrap();
    assert!(
        note.contains("High contrast") && note.contains("Frame border 2 px") && note.contains("Shadow 0 px"),
        "{note}"
    );
    assert!(report.find(Role::Button, "Style: Glass").is_some());
    assert_eq!(appearance::get(&paths).unwrap(), saved);
}

#[gpui::test]
fn a_contrast_notice_keeps_the_saved_name_readable_at_desktop_width(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 1280., 690.);
    click_control(cx, Role::Switch, "High contrast");
    click_control(cx, Role::RadioButton, "Theme: Nullkeel Light");
    let report = assert_window_tree(cx);
    let status = |name| report.find(Role::Status, name).unwrap().bounds.unwrap();
    let notice = status("High contrast");
    let saved = status("Active theme: Nullkeel Dark");
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    assert!(
        notice.x1 < saved.x0 && saved.width() >= 125. * scale,
        "{notice:?} {saved:?}"
    );
    assert!(
        report
            .find(Role::Status, "Desktop preview: Nullkeel Light · Hoarfrost")
            .is_some()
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
    cx.simulate_keystrokes("tab tab tab tab tab tab tab tab");
    cx.run_until_parked();
    resize(cx, 213., 133.);
    let ring = |cx: &mut gpui::VisualTestContext, role, name: &str| {
        focused(cx, role, name);
        let bounds = assert_window_tree(cx).find(role, name).unwrap().bounds.unwrap();
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        assert!(bounds.y1 <= (133. - 2. - 4.) * scale, "{name}: {bounds:?} at {scale}");
    };
    ring(cx, Role::Switch, "High contrast");
    keypress(cx, "shift-tab");
    ring(cx, Role::Switch, "Reduced motion preference");
    keypress(cx, "tab");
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
    click_control(cx, Role::RadioButton, "Theme: Warm Paper");
    let report = assert_window_tree(cx);
    let picture = report.find(Role::Status, "Signal Feather").unwrap().bounds.unwrap();
    let saved = report
        .find(Role::Status, "Active theme: Nullkeel Dark")
        .unwrap()
        .bounds
        .unwrap();
    assert!(picture.x1 < saved.x0, "{picture:?} {saved:?}");
}
