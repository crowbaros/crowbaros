// SPDX-License-Identifier: MIT

use super::publish_accent;
use super::tests::{click_control, fake_backends, keypress};
use crate::Settings;
use crowbar_actions::appearance;
use crowbar_ui::{assert_window_tree, capture_window_tree};
use gpui::{Role, TestAppContext, Toggled, VisualTestContext, px, size};

fn focused(cx: &mut VisualTestContext, role: Role, label: &str) {
    let tree = capture_window_tree(cx).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    let control = report.find(role, label).unwrap();
    assert_eq!(control.id, tree.focus, "{label}");
    let bottom = report.find(Role::Button, "Save changes").map_or_else(
        || cx.update(|w, _| f64::from(f32::from(w.viewport_size().height) * w.scale_factor())),
        |save| save.bounds.unwrap().y0,
    );
    let bounds = control.bounds.unwrap();
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    assert!(
        bounds.x0 > 0. && bounds.x1 <= 800. * scale && bounds.y0 > 0. && bounds.y1 < bottom,
        "{label} {bounds:?}"
    );
}

fn source(cx: &mut VisualTestContext, text: &str) {
    let report = assert_window_tree(cx);
    let label = format!("Accent: {text}");
    assert!(report.find(Role::Status, &label).is_some(), "{label}");
}

#[gpui::test]
fn the_accent_inspector_follows_the_draft_and_returns_focus_on_escape(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let store = paths.theme_store();
    let saved = store.display_appearance().unwrap();
    cx.update(crate::bind_settings_keys);
    let (settings, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(800.), px(640.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-i");
    source(cx, "#49d7e8 · Theme default");
    click_control(cx, Role::RadioButton, "Accent: Orange");
    focused(cx, Role::RadioButton, "Accent: Orange");
    source(cx, "#ff8c42 · This theme");
    assert_eq!(store.display_appearance().unwrap(), saved);
    assert_eq!(
        cx.read(|cx| settings.read(cx).pages.appearance.active_palette().accent),
        0xff8c42
    );
    keypress(cx, "right");
    focused(cx, Role::RadioButton, "Accent: Green");
    keypress(cx, "tab");
    focused(cx, Role::Switch, "Lock across themes");
    keypress(cx, "shift-tab");
    focused(cx, Role::RadioButton, "Accent: Green");
    keypress(cx, "left");
    assert_eq!(
        assert_window_tree(cx)
            .find(Role::RadioButton, "Accent: Orange")
            .unwrap()
            .toggled,
        Some(Toggled::True)
    );
    keypress(cx, "ctrl-s");
    let edited = appearance::get(&paths).unwrap();
    assert_eq!(edited.revision, saved.revision() + 1);
    source(cx, &edited.accent.explanation());
    assert_eq!(edited.theme_accent.unwrap().rgb(), 0xff8c42);
    click_control(cx, Role::Switch, "Lock across themes");
    focused(cx, Role::Switch, "Lock across themes");
    assert_eq!(
        assert_window_tree(cx)
            .find(Role::Switch, "Lock across themes")
            .unwrap()
            .toggled,
        Some(Toggled::True)
    );
    source(cx, "#ff8c42 · Locked across themes");
    keypress(cx, "alt-r");
    source(cx, "#ff8c42 · Locked across themes");
    keypress(cx, "ctrl-s");
    let locked = appearance::get(&paths).unwrap();
    assert!(locked.theme_accent.is_none());
    assert_eq!(locked.revision, edited.revision + 1);
    source(cx, &locked.accent.explanation());
    keypress(cx, "enter");
    focused(cx, Role::Switch, "Lock across themes");
    source(cx, "#49d7e8 · Theme default");
    keypress(cx, "escape");
    focused(cx, Role::Button, "Accent & details");
    keypress(cx, "ctrl-z");
    assert_eq!(appearance::get(&paths).unwrap(), locked);
}

#[gpui::test]
fn a_newer_motion_notice_during_an_accent_save_preserves_the_gtk_warning(cx: &mut TestAppContext) {
    check_motion_notice(cx, false);
}

#[gpui::test]
fn a_motion_notice_delivered_after_an_accent_save_preserves_the_gtk_warning(cx: &mut TestAppContext) {
    check_motion_notice(cx, true);
}

fn check_motion_notice(cx: &mut TestAppContext, after_save: bool) {
    use crate::pages::SettingsPage;
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let css = paths.xdg_config_dir().join("gtk-4.0/colors.css");
    if css.is_file() {
        std::fs::remove_file(&css).unwrap();
    }
    std::fs::create_dir_all(&css).unwrap();
    cx.update(crate::bind_settings_keys);
    let (settings, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(800.), px(640.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-i");
    click_control(cx, Role::RadioButton, "Accent: Orange");
    cx.update(|_, cx| settings.update(cx, |this, cx| assert!(this.pages.appearance.save(cx))));
    while cx.dispatcher.tick(true) {}
    let saved = appearance::get(&paths).unwrap();
    assert_eq!(saved.revision, 2);
    assert_eq!(saved.theme_accent.unwrap().rgb(), 0xff8c42);
    assert!(saved.reduced_motion);
    assert!(cx.read(|cx| settings.read(cx).pages.appearance.state.busy));
    let newer = appearance::set(
        &paths,
        &appearance::AppearanceSetArgs {
            reduced_motion: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    if after_save {
        cx.run_until_parked();
        assert!(!cx.read(|cx| settings.read(cx).pages.appearance.state.busy));
        assert!(cx.read(|cx| settings.read(cx).pages.appearance.error().is_some()));
    }
    super::tests::notify(cx, &settings, &paths);
    assert!(!cx.read(|cx| settings.read(cx).pages.appearance.state.draft.reduced_motion));
    source(cx, &newer.accent.explanation());
    let warning = cx
        .read(|cx| settings.read(cx).pages.appearance.error())
        .expect("GTK warning");
    assert!(warning.contains("GTK 4") && warning.contains("crowbar appearance sync"));
    assert!(assert_window_tree(cx).find(Role::Status, &warning).is_some());
    if after_save {
        std::fs::remove_dir(&css).unwrap();
        let changed = publish_accent(&paths, "#46c992");
        super::tests::notify(cx, &settings, &paths);
        source(cx, &changed.accent.explanation());
        assert!(css.is_file());
    } else {
        click_control(cx, Role::Button, "Reload saved");
        assert_eq!(appearance::get(&paths).unwrap(), newer);
    }
    assert!(cx.read(|cx| settings.read(cx).pages.appearance.state.error.is_none()));
    assert!(assert_window_tree(cx).find(Role::Status, &warning).is_none());
}

#[gpui::test]
fn an_inherited_accent_clears_one_design_and_preserves_the_other(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let store = paths.theme_store();
    let before = store.display_appearance().unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    cx.simulate_resize(size(px(800.), px(640.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-i");
    click_control(cx, Role::RadioButton, "Accent: Orange");
    click_control(cx, Role::RadioButton, "Theme: Nullkeel Light");
    click_control(cx, Role::RadioButton, "Accent: Blue");
    click_control(cx, Role::RadioButton, "Theme: Nullkeel Dark");
    source(cx, "#ff8c42 · This theme");
    click_control(cx, Role::RadioButton, "Accent: Default");
    focused(cx, Role::RadioButton, "Accent: Default");
    source(cx, "#49d7e8 · Theme default");
    keypress(cx, "tab");
    focused(cx, Role::Switch, "Lock across themes");
    keypress(cx, "shift-tab");
    focused(cx, Role::RadioButton, "Accent: Default");
    keypress(cx, "end");
    focused(cx, Role::RadioButton, "Accent: Rose");
    keypress(cx, "right");
    focused(cx, Role::RadioButton, "Accent: Default");
    assert_eq!(
        assert_window_tree(cx)
            .find(Role::RadioButton, "Accent: Default")
            .unwrap()
            .toggled,
        Some(Toggled::True)
    );
    source(cx, "#49d7e8 · Theme default");
    keypress(cx, "ctrl-s");
    let saved = store.display_appearance().unwrap();
    assert_eq!(saved.revision(), before.revision() + 1);
    assert!(saved.accents().adjustment.is_none());
    let light = crowbar_theme::builtin::nullkeel_light();
    assert_eq!(
        saved.personalization().accents(&light).adjustment.unwrap().rgb(),
        0x587dfb
    );
    keypress(cx, "ctrl-h");
    let report = assert_window_tree(cx);
    assert!(
        report
            .find(
                Role::Status,
                "Accent for installed nullkeel-light · inherited → #587dfb"
            )
            .is_some()
    );
}

#[gpui::test]
fn competing_theme_accents_show_both_values_and_keep_the_draft_until_undo(cx: &mut TestAppContext) {
    use super::tests::notify;
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (settings, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(800.), px(640.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-i");
    click_control(cx, Role::RadioButton, "Accent: Orange");
    let other = publish_accent(&paths, "#46c992");
    notify(cx, &settings, &paths);
    source(cx, "#ff8c42 · This theme");
    let conflict = "Accent for nullkeel-dark · Saved #46c992 · Draft #ff8c42";
    assert!(assert_window_tree(cx).find(Role::Status, conflict).is_some());
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap(), other);
    assert!(assert_window_tree(cx).find(Role::Status, conflict).is_some());
    source(cx, "#ff8c42 · This theme");
    click_control(cx, Role::RadioButton, "Accent: Default");
    source(cx, "#49d7e8 · Theme default");
    let conflict = "Accent for nullkeel-dark · Saved #46c992 · Draft inherited";
    assert!(assert_window_tree(cx).find(Role::Status, conflict).is_some());
    notify(cx, &settings, &paths);
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap(), other);
    assert!(assert_window_tree(cx).find(Role::Status, conflict).is_some());
    click_control(cx, Role::RadioButton, "Accent: Orange");
    keypress(cx, "alt-r");
    source(cx, "#49d7e8 · Theme default");
    assert!(assert_window_tree(cx).find(Role::Status, conflict).is_some());
    keypress(cx, "ctrl-z");
    source(cx, &other.accent.explanation());
    assert!(assert_window_tree(cx).find(Role::Status, conflict).is_none());
}

#[gpui::test]
fn a_failed_save_shows_both_accents_before_the_watcher_and_preserves_inheritance(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (settings, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(800.), px(640.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-i");
    click_control(cx, Role::RadioButton, "Accent: Orange");
    let other = publish_accent(&paths, "#46c992");
    keypress(cx, "ctrl-s");
    let conflict = "Accent for nullkeel-dark · Saved #46c992 · Draft #ff8c42";
    assert!(assert_window_tree(cx).find(Role::Status, conflict).is_some());
    click_control(cx, Role::RadioButton, "Accent: Default");
    let inherited = "Accent for nullkeel-dark · Saved #46c992 · Draft inherited";
    assert!(assert_window_tree(cx).find(Role::Status, inherited).is_some());
    super::tests::notify(cx, &settings, &paths);
    source(cx, "#49d7e8 · Theme default");
    assert!(assert_window_tree(cx).find(Role::Status, inherited).is_some());
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap(), other);
    keypress(cx, "ctrl-z");
    source(cx, &other.accent.explanation());
    assert_eq!(
        cx.read(|cx| settings.read(cx).pages.appearance.active_palette().accent),
        0x46c992
    );
}

#[gpui::test]
fn a_delayed_empty_account_notice_keeps_the_first_accent_conflict_visible(cx: &mut TestAppContext) {
    use super::tests::{capture, deliver, notify};
    let root = tempfile::tempdir().unwrap();
    let (_, backends) = fake_backends(&root);
    let paths = appearance::AppearancePaths::in_dir(root.path().join("new-account"), root.path().join("themes"));
    let empty = capture(&paths);
    assert_eq!(empty.revision.as_ref().unwrap().choice().revision(), 0);
    cx.update(crate::bind_settings_keys);
    let (settings, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(800.), px(640.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-i");
    click_control(cx, Role::RadioButton, "Accent: Orange");
    let green = publish_accent(&paths, "#46c992");
    assert_eq!(green.revision, 1);
    keypress(cx, "ctrl-s");
    click_control(cx, Role::RadioButton, "Accent: Default");
    let conflict = "Accent for nullkeel-dark · Saved #46c992 · Draft inherited";
    assert!(assert_window_tree(cx).find(Role::Status, conflict).is_some());
    deliver(cx, &settings, &paths, empty);
    assert!(assert_window_tree(cx).find(Role::Status, conflict).is_some());
    notify(cx, &settings, &paths);
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap(), green);
    assert!(assert_window_tree(cx).find(Role::Status, conflict).is_some());
    keypress(cx, "ctrl-z");
    source(cx, &green.accent.explanation());
}

#[gpui::test]
fn the_accent_inspector_follows_a_removed_store_and_a_new_first_revision(cx: &mut TestAppContext) {
    use super::tests::notify;
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    assert_eq!(publish_accent(&paths, "#ff8c42").revision, 2);
    cx.update(crate::bind_settings_keys);
    let (settings, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(800.), px(640.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-i");
    source(cx, "#ff8c42 · This theme");
    std::fs::rename(paths.theme_store().appearance_directory(), root.path().join("prior")).unwrap();
    notify(cx, &settings, &paths);
    source(cx, "#49d7e8 · Theme default");
    assert_eq!(publish_accent(&paths, "#46c992").revision, 1);
    notify(cx, &settings, &paths);
    source(cx, "#46c992 · This theme");
}

#[gpui::test]
fn a_replacement_accent_reaches_the_inspector_without_an_empty_store_notice(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let blue = publish_accent(&paths, "#587dfb");
    assert_eq!(blue.revision, 2);
    cx.update(crate::bind_settings_keys);
    let (settings, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(800.), px(640.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-i");
    source(cx, &blue.accent.explanation());
    click_control(cx, Role::RadioButton, "Accent: Orange");
    std::fs::rename(paths.theme_store().appearance_directory(), root.path().join("prior")).unwrap();
    let green = publish_accent(&paths, "#46c992");
    assert_eq!(green.revision, 1);
    keypress(cx, "ctrl-s");
    let conflict = "Accent for nullkeel-dark · Saved #46c992 · Draft #ff8c42";
    assert!(assert_window_tree(cx).find(Role::Status, conflict).is_some());
    source(cx, "#ff8c42 · This theme");
    keypress(cx, "ctrl-z");
    source(cx, &green.accent.explanation());
    assert_eq!(appearance::get(&paths).unwrap(), green);
    assert_eq!(publish_accent(&paths, "#587dfb").revision, 2);
    super::tests::notify(cx, &settings, &paths);
    source(cx, &blue.accent.explanation());
    click_control(cx, Role::RadioButton, "Accent: Orange");
    std::fs::rename(paths.theme_store().appearance_directory(), root.path().join("second")).unwrap();
    let replacement = publish_accent(&paths, "#46c992");
    super::tests::notify(cx, &settings, &paths);
    assert!(assert_window_tree(cx).find(Role::Status, conflict).is_some());
    keypress(cx, "ctrl-z");
    source(cx, &replacement.accent.explanation());
}

#[gpui::test]
fn a_higher_accent_revision_from_the_old_store_cannot_clear_a_contested_draft(cx: &mut TestAppContext) {
    use super::tests::{capture, deliver};
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    assert_eq!(publish_accent(&paths, "inherit").revision, 2);
    cx.update(crate::bind_settings_keys);
    let (settings, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(800.), px(640.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-i");
    click_control(cx, Role::RadioButton, "Accent: Orange");
    assert_eq!(publish_accent(&paths, "inherit").revision, 3);
    let delayed = capture(&paths);
    std::fs::rename(paths.theme_store().appearance_directory(), root.path().join("prior")).unwrap();
    let green = publish_accent(&paths, "#46c992");
    assert_eq!(green.revision, 1);
    keypress(cx, "ctrl-s");
    click_control(cx, Role::RadioButton, "Accent: Default");
    let conflict = "Accent for nullkeel-dark · Saved #46c992 · Draft inherited";
    assert!(assert_window_tree(cx).find(Role::Status, conflict).is_some());
    deliver(cx, &settings, &paths, delayed.clone());
    assert!(assert_window_tree(cx).find(Role::Status, conflict).is_some());
    keypress(cx, "ctrl-z");
    source(cx, &green.accent.explanation());
    deliver(cx, &settings, &paths, delayed);
    source(cx, &green.accent.explanation());
}

#[gpui::test]
fn unlocking_a_contested_accent_keeps_the_draft_and_the_saved_lock_visible(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (settings, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(800.), px(640.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-i");
    click_control(cx, Role::Switch, "Lock across themes");
    let other = appearance::set(
        &paths,
        &appearance::AppearanceSetArgs {
            accent: Some(appearance::AccentEdit::Set("#ff8c42".parse().unwrap())),
            lock_accent: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    keypress(cx, "ctrl-s");
    source(cx, "#49d7e8 · Locked across themes");
    click_control(cx, Role::Switch, "Lock across themes");
    source(cx, "#ff8c42 · This theme");
    let conflict = "Accent lock · Saved #ff8c42 · Draft unlocked";
    assert!(assert_window_tree(cx).find(Role::Status, conflict).is_some());
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap(), other);
    assert!(assert_window_tree(cx).find(Role::Status, conflict).is_some());
    keypress(cx, "ctrl-z");
    source(cx, &other.accent.explanation());
    assert_eq!(
        cx.read(|cx| settings.read(cx).pages.appearance.active_palette().accent),
        0xff8c42
    );
    assert!(assert_window_tree(cx).find(Role::Status, conflict).is_none());
}

#[gpui::test]
fn the_accent_inspector_shows_both_an_overlapping_lock_and_the_local_color(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (settings, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(800.), px(640.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-i");
    click_control(cx, Role::RadioButton, "Accent: Orange");
    click_control(cx, Role::Switch, "Lock across themes");
    click_control(cx, Role::RadioButton, "Accent: Blue");
    let other = appearance::set(
        &paths,
        &appearance::AppearanceSetArgs {
            accent: Some(appearance::AccentEdit::Set("#46c992".parse().unwrap())),
            lock_accent: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    super::tests::notify(cx, &settings, &paths);
    let report = assert_window_tree(cx);
    let local = "Accent for nullkeel-dark · Saved #46c992 · Draft #587dfb";
    let lock = "Accent lock · Saved #46c992 · Draft #ff8c42";
    assert!(report.find(Role::Status, local).is_some());
    assert!(report.find(Role::Status, lock).is_some());
    focused(cx, Role::RadioButton, "Accent: Blue");
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap(), other);
    keypress(cx, "ctrl-z");
    source(cx, &other.accent.explanation());
}

#[gpui::test]
fn the_accent_conflict_follows_the_inspected_design_and_reports_other_edits(cx: &mut TestAppContext) {
    use super::tests::notify;
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (settings, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(800.), px(640.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-i");
    click_control(cx, Role::RadioButton, "Accent: Orange");
    click_control(cx, Role::RadioButton, "Theme: Nullkeel Light");
    click_control(cx, Role::RadioButton, "Accent: Blue");
    let (base, _) = appearance::load_for_edit(&paths).unwrap();
    let mut draft = base.choice().personalization().draft();
    for theme in [appearance::Theme::Dark, appearance::Theme::Light] {
        draft
            .values
            .set_accent(&theme.builtin(), Some("#46c992".parse().unwrap()));
    }
    let edits = appearance::AppearanceEdits {
        personalization: Some(draft),
        ..Default::default()
    };
    let saved = appearance::save_checked(&paths, base.preferences(), &base, edits, &appearance::NoAnimations).unwrap();
    notify(cx, &settings, &paths);
    let light = "Accent for nullkeel-light · Saved #46c992 · Draft #587dfb · 1 more";
    let dark = "Accent for nullkeel-dark · Saved #46c992 · Draft inherited · 1 more";
    assert!(assert_window_tree(cx).find(Role::Status, light).is_some());
    click_control(cx, Role::RadioButton, "Theme: Nullkeel Dark");
    keypress(cx, "alt-r");
    assert!(assert_window_tree(cx).find(Role::Status, dark).is_some());
    click_control(cx, Role::RadioButton, "Theme: Nullkeel Light");
    assert!(assert_window_tree(cx).find(Role::Status, light).is_some());
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap(), saved.appearance);
}

#[gpui::test]
fn studio_masks_the_locked_accent_and_preserves_the_local_choice_through_save(cx: &mut TestAppContext) {
    use crowbar_theme::personalization::Source;
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let original = appearance::get(&paths).unwrap();
    cx.update(crate::bind_settings_keys);
    let (settings, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(800.), px(640.)));
    cx.run_until_parked();
    click_control(cx, Role::Switch, "Studio Mode");
    keypress(cx, "ctrl-i");
    click_control(cx, Role::RadioButton, "Accent: Orange");
    click_control(cx, Role::Switch, "Lock across themes");
    click_control(cx, Role::RadioButton, "Accent: Green");
    focused(cx, Role::RadioButton, "Accent: Green");
    source(cx, "#e5e5e5 · Studio Mode (keeps #ff8c42 · Locked across themes)");
    assert!(
        assert_window_tree(cx)
            .find(Role::Status, "This theme: #46c992")
            .is_some()
    );
    assert_eq!(appearance::get(&paths).unwrap(), original);
    keypress(cx, "ctrl-s");
    let saved = appearance::get(&paths).unwrap();
    assert_eq!(saved.revision, original.revision + 1);
    assert_eq!(saved.accent.source, Source::Studio);
    assert_eq!(saved.accent.choice_source, Source::Locked);
    assert_eq!(saved.accent.choice.rgb(), 0xff8c42);
    assert_eq!(saved.theme_accent.unwrap().rgb(), 0x46c992);
    source(cx, &saved.accent.explanation());
    let palette = |cx: &VisualTestContext| cx.read(|cx| settings.read(cx).pages.appearance.active_palette());
    assert_eq!(palette(cx), crate::theme::Palette::studio_neutral());

    keypress(cx, "escape");
    focused(cx, Role::Button, "Accent & details");
    click_control(cx, Role::Switch, "Studio Mode");
    keypress(cx, "ctrl-i");
    source(cx, "#ff8c42 · Locked across themes");
    assert_eq!(palette(cx).accent, 0xff8c42);
    click_control(cx, Role::Switch, "Lock across themes");
    source(cx, "#46c992 · This theme");
    assert_eq!(palette(cx).accent, 0x46c992);
    keypress(cx, "ctrl-s");
    let unlocked = appearance::get(&paths).unwrap();
    assert_eq!(unlocked.revision, saved.revision + 1);
    assert_eq!(unlocked.accent.source, Source::Adjustment);
    assert_eq!(unlocked.theme_accent, saved.theme_accent);
    source(cx, &unlocked.accent.explanation());
}
