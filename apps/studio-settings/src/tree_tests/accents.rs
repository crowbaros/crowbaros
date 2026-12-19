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
    focused(cx, Role::Button, "Customize");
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
    focused(cx, Role::RadioButton, "Accent: Custom");
    keypress(cx, "left");
    focused(cx, Role::RadioButton, "Accent: Rose");
    keypress(cx, "right");
    focused(cx, Role::RadioButton, "Accent: Custom");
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
    let paths = super::tests::window_paths(&root, "new-account");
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
    focused(cx, Role::Button, "Customize");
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

fn bind_accent_keys(cx: &mut gpui::App) {
    crowbar_ui::bind_text_input_keys(cx);
    crate::bind_settings_keys(cx);
}

fn hex_entry(cx: &mut VisualTestContext) -> String {
    assert_window_tree(cx)
        .find(Role::TextInput, "Custom accent hex")
        .unwrap()
        .value
        .clone()
        .unwrap()
}

fn replace_hex(cx: &mut VisualTestContext, value: &str) {
    click_control(cx, Role::TextInput, "Custom accent hex");
    keypress(cx, "ctrl-a");
    cx.simulate_input(value);
    cx.run_until_parked();
}

#[gpui::test]
fn an_invalid_custom_hex_cannot_save_the_last_valid_prefix(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let original = appearance::get(&paths).unwrap();
    cx.update(bind_accent_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(980.), px(720.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-i");
    click_control(cx, Role::RadioButton, "Accent: Orange");
    click_control(cx, Role::RadioButton, "Accent: Custom");
    replace_hex(cx, "#123456");
    cx.simulate_input("7");
    cx.run_until_parked();
    assert_eq!(hex_entry(cx), "#1234567");
    let tree = assert_window_tree(cx);
    let save = tree.find(Role::Button, "Save changes").unwrap();
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap().revision, original.revision);
    assert!(save.disabled);
    assert_eq!(hex_entry(cx), "#1234567");
    replace_hex(cx, "#123456");
    assert!(
        !assert_window_tree(cx)
            .find(Role::Button, "Save changes")
            .unwrap()
            .disabled
    );
    keypress(cx, "ctrl-s");
    let saved = appearance::get(&paths).unwrap();
    assert_eq!(saved.revision, original.revision + 1);
    assert_eq!(saved.theme_accent.unwrap().rgb(), 0x123456);
}

#[gpui::test]
fn editing_custom_hex_during_close_confirmation_keeps_the_displayed_draft(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let original = appearance::get(&paths).unwrap();
    cx.update(bind_accent_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(980.), px(920.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-i");
    click_control(cx, Role::RadioButton, "Accent: Orange");
    click_control(cx, Role::RadioButton, "Accent: Custom");
    replace_hex(cx, "#123456");
    keypress(cx, "ctrl-q");
    assert!(assert_window_tree(cx).find(Role::Button, "Keep editing").is_some());
    click_control(cx, Role::TextInput, "Custom accent hex");
    keypress(cx, "escape");
    assert_eq!(hex_entry(cx), "#123456");
    assert!(assert_window_tree(cx).find(Role::Button, "Keep editing").is_none());
    keypress(cx, "ctrl-q");
    replace_hex(cx, "#abc");
    assert_eq!(hex_entry(cx), "#abc");
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap(), original);
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Save changes")
            .unwrap()
            .disabled
    );
    replace_hex(cx, "#123456");
    keypress(cx, "ctrl-q");
    replace_hex(cx, "#abcdef");
    assert_eq!(hex_entry(cx), "#abcdef");
    assert!(assert_window_tree(cx).find(Role::Button, "Discard & close").is_none());
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap().theme_accent.unwrap().rgb(), 0xabcdef);
}

fn start_accent_drag(cx: &mut VisualTestContext, axis: &str) -> gpui::Point<gpui::Pixels> {
    let original = hex_entry(cx);
    let scale = cx.update(|w, _| w.scale_factor());
    let center = assert_window_tree(cx)
        .find(Role::Slider, axis)
        .unwrap()
        .center_logical(scale)
        .unwrap();
    cx.simulate_mouse_down(center, gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.run_until_parked();
    assert_ne!(hex_entry(cx), original);
    center
}

#[gpui::test]
fn close_confirmation_cancels_an_accent_drag_and_restores_the_entry(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton::Left};
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(bind_accent_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(980.), px(920.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-i");
    click_control(cx, Role::RadioButton, "Accent: Orange");
    click_control(cx, Role::RadioButton, "Accent: Custom");
    for (axis, text) in [("Hue", "#ab"), ("Lightness and chroma", "#123456")] {
        replace_hex(cx, text);
        keypress(cx, "ctrl-q");
        let center = start_accent_drag(cx, axis);
        assert!(assert_window_tree(cx).find(Role::Button, "Keep editing").is_none());
        if axis == "Hue" {
            keypress(cx, "ctrl-q");
        } else {
            assert!(!cx.update(|w, cx| view.update(cx, |this, cx| this.request_window_close(w, cx))));
        }
        cx.simulate_mouse_up(center, Left, Modifiers::none());
        cx.run_until_parked();
        click_control(cx, Role::Button, "Keep editing");
        assert_eq!(hex_entry(cx), text);
        assert_eq!(
            assert_window_tree(cx)
                .find(Role::Button, "Save changes")
                .unwrap()
                .disabled,
            text == "#ab"
        );
    }
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap().theme_accent.unwrap().rgb(), 0x123456);
}

#[gpui::test]
fn hiding_the_compact_picker_during_a_drag_keeps_the_committed_accent(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton::Left};
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(bind_accent_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    super::compact::resize(cx, 636., 920.);
    keypress(cx, "ctrl-i");
    click_control(cx, Role::RadioButton, "Accent: Custom");
    replace_hex(cx, "#123456");
    for pages in [true, false] {
        let center = start_accent_drag(cx, "Lightness and chroma");
        if pages {
            keypress(cx, "ctrl-l");
        } else {
            super::compact::resize(cx, 636., 60.);
        }
        assert!(
            assert_window_tree(cx)
                .find(Role::Slider, "Lightness and chroma")
                .is_none()
        );
        cx.simulate_mouse_up(center, Left, Modifiers::none());
        if pages {
            keypress(cx, "escape");
        } else {
            super::compact::resize(cx, 636., 920.);
        }
        assert_eq!(hex_entry(cx), "#123456");
        assert!(
            !assert_window_tree(cx)
                .find(Role::Button, "Save changes")
                .unwrap()
                .disabled
        );
    }
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap().theme_accent.unwrap().rgb(), 0x123456);
}

#[gpui::test]
fn turning_on_studio_mode_elsewhere_interrupts_an_accent_drag(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton::Left};
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(bind_accent_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(980.), px(920.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-i");
    click_control(cx, Role::RadioButton, "Accent: Custom");
    replace_hex(cx, "#123456");
    let center = start_accent_drag(cx, "Hue");
    appearance::set(
        &paths,
        &appearance::AppearanceSetArgs {
            studio: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    super::tests::notify(cx, &view, &paths);
    assert!(assert_window_tree(cx).find(Role::Slider, "Hue").is_none());
    assert_eq!(hex_entry(cx), "#123456");
    cx.simulate_mouse_up(center, Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(hex_entry(cx), "#123456");
    focused(cx, Role::RadioButton, "Accent: Custom");
    keypress(cx, "ctrl-s");
    let saved = appearance::get(&paths).unwrap();
    assert!(saved.studio);
    assert_eq!(saved.theme_accent.map(|color| color.rgb()), Some(0x123456));
}

#[gpui::test]
fn an_external_accent_during_close_confirmation_does_not_swallow_the_next_paste(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(bind_accent_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(980.), px(920.)));
    cx.run_until_parked();
    click_control(cx, Role::Switch, "Studio Mode");
    keypress(cx, "ctrl-i");
    keypress(cx, "ctrl-q");
    publish_accent(&paths, "#c0ffee");
    super::tests::notify(cx, &view, &paths);
    click_control(cx, Role::Button, "Keep editing");
    assert_eq!(hex_entry(cx), "#c0ffee");
    click_control(cx, Role::TextInput, "Custom accent hex");
    keypress(cx, "ctrl-a");
    cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("#112233".into())));
    keypress(cx, "ctrl-v");
    assert_eq!(hex_entry(cx), "#112233");
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap().theme_accent.unwrap().rgb(), 0x112233);
}

#[gpui::test]
fn dismissing_invalid_hex_never_carries_the_prefix_into_a_theme_or_lock(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let original = appearance::get(&paths).unwrap();
    cx.update(bind_accent_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(980.), px(920.)));
    cx.run_until_parked();
    let invalid = |cx: &mut VisualTestContext| {
        click_control(cx, Role::RadioButton, "Accent: Custom");
        replace_hex(cx, "#123456");
        cx.simulate_input("7");
        cx.run_until_parked();
        assert_eq!(hex_entry(cx), "#1234567");
    };
    keypress(cx, "ctrl-i");
    invalid(cx);
    keypress(cx, "ctrl-i");
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap(), original);
    keypress(cx, "ctrl-i");
    invalid(cx);
    click_control(cx, Role::Tab, "Input");
    click_control(cx, Role::Tab, "Appearance");
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap(), original);
    click_control(cx, Role::RadioButton, "Accent: Orange");
    invalid(cx);
    click_control(cx, Role::Switch, "Lock across themes");
    click_control(cx, Role::RadioButton, "Theme: Nullkeel Light");
    keypress(cx, "ctrl-s");
    let saved = paths.theme_store().display_appearance().unwrap();
    assert_eq!(saved.accents().locked.unwrap().rgb(), 0xff8c42);
    let dark = crowbar_theme::builtin::nullkeel_dark();
    assert_eq!(
        saved.personalization().accents(&dark).adjustment.unwrap().rgb(),
        0xff8c42
    );
    assert!(saved.accents().adjustment.is_none());
}

#[gpui::test]
fn a_custom_hex_choice_shows_its_adjustment_and_escapes_to_the_previous_selection(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let before = appearance::get(&paths).unwrap();
    cx.update(bind_accent_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(980.), px(720.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-i");
    click_control(cx, Role::RadioButton, "Accent: Custom");
    assert_eq!(hex_entry(cx), "#49d7e8");
    assert!(!cx.read(|cx| view.read(cx).pages.appearance.state.dirty()));
    replace_hex(cx, "#123");
    assert!(
        assert_window_tree(cx)
            .find(Role::Status, "Use six hex digits, like #49d7e8.")
            .is_some()
    );
    assert!(!cx.read(|cx| view.read(cx).pages.appearance.state.dirty()));
    replace_hex(cx, "112233");
    let adjusted = cx.read(|cx| view.read(cx).pages.appearance.active_palette().accent);
    assert_ne!(adjusted, 0x112233);
    source(
        cx,
        &format!("#{adjusted:06x} · Adjusted for contrast (keeps #112233 · This theme)"),
    );
    let verdict = |cx: &mut VisualTestContext, label: &str| {
        assert!(
            assert_window_tree(cx)
                .controls
                .iter()
                .any(|c| c.role == Role::Status && c.name.ends_with(label)),
            "{label}"
        );
    };
    verdict(cx, "· Below 4.5:1");
    assert_eq!(appearance::get(&paths).unwrap(), before);
    keypress(cx, "escape");
    source(cx, "#49d7e8 · Theme default");
    assert!(!cx.read(|cx| view.read(cx).pages.appearance.state.dirty()));
    assert!(assert_window_tree(cx).find(Role::Slider, "Hue").is_none());
    click_control(cx, Role::RadioButton, "Accent: Custom");
    replace_hex(cx, "#Bada55");
    verdict(cx, "· Meets 4.5:1");
    keypress(cx, "enter");
    source(cx, "#bada55 · This theme");
    click_control(cx, Role::Switch, "Lock across themes");
    keypress(cx, "ctrl-s");
    let saved = appearance::get(&paths).unwrap();
    assert_eq!(saved.theme_accent.unwrap().rgb(), 0xbada55);
    assert_eq!(
        saved.accent.choice_source,
        crowbar_theme::personalization::Source::Locked
    );
    assert_eq!(saved.accent.choice.rgb(), 0xbada55);
    keypress(cx, "escape");
    assert_eq!(appearance::get(&paths).unwrap(), saved);
}

#[gpui::test]
fn toggling_the_lock_preserves_the_open_or_closed_custom_picker_and_its_escape_target(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(bind_accent_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(980.), px(720.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-i");
    let toggle = |cx: &mut VisualTestContext| click_control(cx, Role::Switch, "Lock across themes");
    let closed = |cx: &mut VisualTestContext| {
        assert!(
            assert_window_tree(cx)
                .find(Role::TextInput, "Custom accent hex")
                .is_none()
        );
    };
    toggle(cx);
    closed(cx);
    toggle(cx);
    click_control(cx, Role::RadioButton, "Accent: Custom");
    replace_hex(cx, "#bada55");
    toggle(cx);
    assert_eq!(hex_entry(cx), "#bada55");
    keypress(cx, "escape");
    closed(cx);
    assert!(
        assert_window_tree(cx)
            .find(Role::Status, "This theme: Inherited")
            .is_some()
    );
    toggle(cx);
    source(cx, "#49d7e8 · Theme default");
    click_control(cx, Role::RadioButton, "Accent: Custom");
    replace_hex(cx, "#c0ffee");
    click_control(cx, Role::Button, "Done");
    for _ in 0..2 {
        toggle(cx);
        closed(cx);
    }
    source(cx, "#c0ffee · This theme");
}

#[gpui::test]
fn cli_accents_open_with_their_own_color_and_a_cross_theme_lock_stays_independent(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    publish_accent(&paths, "#c0ffee");
    cx.update(bind_accent_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(980.), px(720.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-i");
    let check = |cx: &mut VisualTestContext| {
        let tree = assert_window_tree(cx);
        let custom = tree.find(Role::RadioButton, "Accent: Custom").unwrap();
        assert_eq!(custom.toggled, Some(Toggled::True));
        assert_eq!(custom.expanded, Some(true));
        assert_eq!(custom.value.as_deref(), Some("#c0ffee"));
        assert_eq!(hex_entry(cx), "#c0ffee");
        let hue = tree.find(Role::Slider, "Hue").unwrap().numeric_value.unwrap();
        assert!((hue - crowbar_theme::editing::rgb_to_oklch(0xc0ffee)[2]).abs() < 1e-6);
    };
    check(cx);
    keypress(cx, "escape");
    click_control(cx, Role::Switch, "Lock across themes");
    assert!(assert_window_tree(cx).find(Role::Slider, "Hue").is_none());
    keypress(cx, "escape");
    click_control(cx, Role::RadioButton, "Theme: Nullkeel Light");
    keypress(cx, "ctrl-i");
    check(cx);
    click_control(cx, Role::Button, "Done");
    assert!(
        assert_window_tree(cx)
            .find(Role::Status, "This theme: Inherited")
            .is_some()
    );
    click_control(cx, Role::RadioButton, "Accent: Blue");
    assert_eq!(
        assert_window_tree(cx)
            .find(Role::RadioButton, "Accent: Blue")
            .unwrap()
            .toggled,
        Some(Toggled::True)
    );
    keypress(cx, "ctrl-i");
    keypress(cx, "ctrl-i");
    check(cx);
    assert!(
        assert_window_tree(cx)
            .find(Role::Status, "This theme: #587dfb")
            .is_some()
    );
    replace_hex(cx, "#704090");
    assert!(
        assert_window_tree(cx)
            .find(Role::Status, "This theme: #704090")
            .is_some()
    );
    keypress(cx, "ctrl-s");
    let saved = appearance::get(&paths).unwrap();
    assert_eq!(saved.accent.choice.rgb(), 0xc0ffee);
    assert_eq!(saved.theme_accent.unwrap().rgb(), 0x704090);
    assert_ne!(saved.accent.value, saved.accent.choice);
    source(cx, &saved.accent.explanation());
}

#[gpui::test]
fn typing_the_displayed_hex_sets_a_local_choice_even_when_it_matches_the_lock(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(bind_accent_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(980.), px(920.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-i");
    click_control(cx, Role::RadioButton, "Accent: Custom");
    let initial = hex_entry(cx);
    assert!(!cx.read(|cx| view.read(cx).pages.appearance.state.dirty()));
    replace_hex(cx, &initial);
    source(cx, "#49d7e8 · This theme");
    click_control(cx, Role::Switch, "Lock across themes");
    click_control(cx, Role::RadioButton, "Accent: Orange");
    keypress(cx, "ctrl-i");
    keypress(cx, "ctrl-i");
    assert_eq!(hex_entry(cx), initial);
    assert!(
        assert_window_tree(cx)
            .find(Role::Status, "This theme: #ff8c42")
            .is_some()
    );
    replace_hex(cx, &initial);
    click_control(cx, Role::Switch, "Lock across themes");
    source(cx, "#49d7e8 · This theme");
    keypress(cx, "ctrl-s");
    assert_eq!(
        appearance::get(&paths).unwrap().theme_accent.unwrap().to_string(),
        initial
    );
}

#[gpui::test]
fn custom_hex_entry_works_under_studio_mode_and_high_contrast(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(bind_accent_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(980.), px(720.)));
    cx.run_until_parked();
    click_control(cx, Role::Switch, "Studio Mode");
    keypress(cx, "ctrl-i");
    click_control(cx, Role::RadioButton, "Accent: Custom");
    replace_hex(cx, "#ecb099");
    source(cx, "#e5e5e5 · Studio Mode (keeps #ecb099 · This theme)");
    assert!(assert_window_tree(cx).find(Role::Slider, "Hue").is_none());
    keypress(cx, "enter");
    keypress(cx, "escape");
    click_control(cx, Role::Switch, "Studio Mode");
    click_control(cx, Role::Switch, "High contrast");
    keypress(cx, "ctrl-i");
    assert_eq!(hex_entry(cx), "#ecb099");
    assert!(assert_window_tree(cx).find(Role::Slider, "Hue").is_some());
    replace_hex(cx, "#6098ae");
    assert_eq!(
        cx.read(|cx| view.read(cx).pages.appearance.active_palette().contrast),
        crowbar_theme::accessibility::ContrastMode::High
    );
    keypress(cx, "ctrl-s");
    let saved = appearance::get(&paths).unwrap();
    assert_eq!(saved.accent.choice.rgb(), 0x6098ae);
    assert_ne!(saved.accent.value, saved.accent.choice);
}

#[gpui::test]
fn the_custom_accent_tab_order_keeps_the_hex_field_and_both_axes_visible_at_triple_scale(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(bind_accent_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(800.), px(640.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-i");
    click_control(cx, Role::RadioButton, "Accent: Default");
    keypress(cx, "end");
    cx.simulate_scale_factor_change(3.);
    super::compact::resize(cx, 213., 133.);
    super::compact::focused(cx, Role::RadioButton, "Accent: Custom");
    for (role, label) in [
        (Role::TextInput, "Custom accent hex"),
        (Role::Button, "Done"),
        (Role::Slider, "Lightness and chroma"),
        (Role::Slider, "Hue"),
    ] {
        keypress(cx, "tab");
        super::compact::focused(cx, role, label);
    }
    let original = hex_entry(cx);
    keypress(cx, "pageup");
    super::compact::focused(cx, Role::Slider, "Hue");
    assert_ne!(hex_entry(cx), original);
    keypress(cx, "escape");
    assert!(assert_window_tree(cx).find(Role::Slider, "Hue").is_none());
    source(cx, "#49d7e8 · Theme default");
}

#[gpui::test]
async fn a_personal_accent_drag_stays_local_until_release_and_escape_cancels_it(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton::Left, point};
    use std::os::unix::net::UnixListener;
    cx.executor().allow_parking();
    cx.update(bind_accent_keys);
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let socket = dir.path().join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let paths = paths.with_launcher_socket(socket);
    let before = appearance::get(&paths).unwrap();
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(980.), px(720.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-i");
    click_control(cx, Role::RadioButton, "Accent: Custom");
    cx.simulate_keystrokes("tab tab tab");
    cx.run_until_parked();
    let scale = cx.update(|w, _| w.scale_factor());
    let center = assert_window_tree(cx)
        .find(Role::Slider, "Lightness and chroma")
        .unwrap()
        .center_logical(scale)
        .unwrap();
    let next = center + point(px(-39.), px(-25.));
    let original = hex_entry(cx);
    let palette = |cx: &VisualTestContext| cx.read(|cx| view.read(cx).pages.appearance.active_palette());
    let saved = palette(cx);
    for cancel in [true, false] {
        cx.simulate_mouse_down(center, Left, Modifiers::none());
        cx.simulate_mouse_move(next, Left, Modifiers::none());
        cx.run_until_parked();
        let chosen = hex_entry(cx);
        let preview = palette(cx);
        assert_ne!(chosen, original);
        assert_ne!(preview.accent, saved.accent);
        assert!(assert_window_tree(cx).find(Role::Status, "Settings preview").is_some());
        assert!(!cx.read(|cx| view.read(cx).pages.appearance.state.dirty()));
        assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        if cancel {
            keypress(cx, "escape");
            cx.simulate_mouse_up(next, Left, Modifiers::none());
            cx.run_until_parked();
            assert_eq!(hex_entry(cx), original);
            assert_eq!(palette(cx), saved);
            continue;
        }
        listener.set_nonblocking(false).unwrap();
        let peer = appearance::preview_fixture::receive(&listener);
        cx.simulate_mouse_up(next, Left, Modifiers::none());
        cx.condition(&view, |s, _| {
            matches!(
                s.pages.appearance.state.preview_scope(),
                Some(crate::pages::appearance::PreviewScope::Desktop)
            )
        })
        .await;
        let shown = peer.join().unwrap();
        assert_eq!(shown.edit.active.colors.accent, preview.accent);
        assert_eq!(hex_entry(cx), chosen);
        let rail = assert_window_tree(cx)
            .find(Role::Slider, "Hue")
            .unwrap()
            .center_logical(scale)
            .unwrap();
        cx.simulate_mouse_down(rail, Left, Modifiers::none());
        cx.run_until_parked();
        assert!(assert_window_tree(cx).find(Role::Status, "Settings preview").is_some());
        assert_eq!(
            cx.read(|cx| crate::pages::SettingsPage::footer_status(&view.read(cx).pages.appearance)),
            "Preview in Settings. Release to choose this accent or press Esc to cancel."
        );
        keypress(cx, "escape");
        cx.simulate_mouse_up(rail, Left, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(hex_entry(cx), chosen);
        assert!(cx.read(|cx| matches!(
            view.read(cx).pages.appearance.state.preview_scope(),
            Some(crate::pages::appearance::PreviewScope::Desktop)
        )));
        assert_eq!(appearance::get(&paths).unwrap(), before);
        keypress(cx, "ctrl-z");
        shown.assert_released();
        assert_eq!(palette(cx), saved);
    }
}

#[gpui::test]
fn replacing_invalid_hex_with_a_drag_keeps_the_plane_under_the_pointer(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton::Left};
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let original = appearance::get(&paths).unwrap();
    cx.update(bind_accent_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(980.), px(720.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-i");
    click_control(cx, Role::RadioButton, "Accent: Custom");
    replace_hex(cx, "#abcdef");
    replace_hex(cx, "#ab");
    let plane = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        let scale = cx.update(|w, _| w.scale_factor());
        let tree = assert_window_tree(cx);
        let slider = tree.find(Role::Slider, "Lightness and chroma").unwrap();
        (slider.center_logical(scale).unwrap(), slider.numeric_value.unwrap())
    };
    let (center, _) = plane(cx);
    for cancel in [true, false] {
        cx.simulate_mouse_down(center, Left, Modifiers::none());
        let (moved, value) = plane(cx);
        assert!((moved.y - center.y).abs() <= px(1.), "{center:?} to {moved:?}");
        assert!((value - 50.).abs() < 1., "{value}");
        keypress(cx, "ctrl-s");
        assert_eq!(appearance::get(&paths).unwrap().revision, original.revision);
        if cancel {
            keypress(cx, "escape");
        }
        cx.simulate_mouse_up(center, Left, Modifiers::none());
        assert!((plane(cx).0.y - center.y).abs() <= px(1.));
        if cancel {
            assert_eq!(hex_entry(cx), "#ab");
        }
    }
    let chosen = hex_entry(cx);
    keypress(cx, "ctrl-s");
    assert_eq!(
        appearance::get(&paths).unwrap().theme_accent.unwrap().to_string(),
        chosen
    );
}

#[gpui::test]
fn crossing_the_contrast_boundary_keeps_the_picker_under_the_pointer(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton::Left, point};
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    cx.update(bind_accent_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    cx.simulate_resize(size(px(980.), px(720.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-i");
    click_control(cx, Role::RadioButton, "Accent: Custom");
    let center = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        let scale = cx.update(|w, _| w.scale_factor());
        assert_window_tree(cx)
            .find(Role::Slider, "Lightness and chroma")
            .unwrap()
            .center_logical(scale)
            .unwrap()
    };
    for (width, height, distance) in [
        (980., 720., 52.),
        (800., 720., 52.),
        (704., 740., 52.),
        (354., 720., 52.),
        (213., 133., 14.),
    ] {
        super::compact::resize(cx, width, height);
        let start = center(cx);
        cx.simulate_mouse_down(start, Left, Modifiers::none());
        for y in [-distance, distance, -distance * 0.8, distance * 0.8] {
            cx.simulate_mouse_move(start + point(px(-50.), px(y)), Left, Modifiers::none());
            let moved = center(cx);
            assert!(
                (moved.y - start.y).abs() <= px(1.),
                "{width}×{height}: {start:?} to {moved:?}"
            );
            let adjusted = assert_window_tree(cx)
                .controls
                .iter()
                .any(|c| c.name.starts_with("Accent: ") && c.name.contains("Adjusted for contrast"));
            assert_eq!(adjusted, y > 0.);
        }
        keypress(cx, "escape");
        cx.simulate_mouse_up(start, Left, Modifiers::none());
    }
}
