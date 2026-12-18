// SPDX-License-Identifier: MIT

use super::compact::{focused, resize};
use super::styles::choose;
use super::tests::{click_control, fake_backends, keypress};
use crate::Settings;
use crowbar_actions::appearance::{self, AppearanceSetArgs, Theme};
use crowbar_theme::applications::{AppChoice, Application};
use crowbar_ui::assert_window_tree;
use gpui::{Role, TestAppContext};

#[gpui::test]
fn preview_an_app_palette_without_changing_the_desktop_and_save_the_three_choices_together(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let before = appearance::set(
        &paths,
        &AppearanceSetArgs {
            theme: Some(Theme::Light),
            ..Default::default()
        },
    )
    .unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    click_control(cx, Role::Button, "Customize");
    click_control(cx, Role::Button, "Apps…");
    focused(cx, Role::Button, "Editor: Follow desktop");
    choose(cx, "Editor", "Always dark");
    choose(cx, "Foot", "Specific theme");
    choose(cx, "Foot theme", "Nord");
    choose(cx, "Ghostty", "Leave unchanged");
    let tree = assert_window_tree(cx);
    for text in ["Editor updates live.", "Open a new Foot window", "skip reloads."] {
        assert!(
            tree.controls
                .iter()
                .any(|item| item.role == Role::Status && item.name.contains(text)),
            "{text}"
        );
    }
    assert_eq!(appearance::get(&paths).unwrap(), before);
    keypress(cx, "ctrl-s");
    focused(cx, Role::Button, "Ghostty: Leave unchanged");
    let saved = appearance::get(&paths).unwrap();
    assert_eq!(saved.revision, before.revision + 1);
    assert_eq!(saved.theme, Theme::Light);
    assert_eq!(
        saved.apps[&Application::Editor].theme_id.as_deref(),
        Some("nullkeel-dark")
    );
    assert_eq!(saved.apps[&Application::Foot].theme_id.as_deref(), Some("nord"));
    assert_eq!(saved.apps[&Application::Ghostty].choice, AppChoice::LeaveUnchanged);
    keypress(cx, "escape");
    focused(cx, Role::Button, "Apps…");
}

#[gpui::test]
fn unavailable_variants_and_private_configs_are_explained_in_a_narrow_window(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let dir = paths.xdg_config_dir().join("foot");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("foot.ini"), "font=monospace:size=15\n").unwrap();
    let original = std::fs::read(dir.join("theme.ini")).unwrap();
    let result = appearance::apply_theme_result(&paths, "nord", None).unwrap();
    assert_eq!(result.applications.unwrap().foot, appearance::AppStatus::PersonalConfig);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 340., 490.);
    keypress(cx, "ctrl-shift-a");
    focused(cx, Role::Button, "Editor: Follow desktop");
    keypress(cx, "enter");
    let tree = assert_window_tree(cx);
    for name in ["Editor: Always light", "Editor: Leave unchanged"] {
        assert!(tree.find(Role::RadioButton, name).is_none());
    }
    for text in [
        "Always light is unavailable",
        "Leave unchanged is unavailable",
        "Personal configuration detected",
    ] {
        assert!(
            tree.controls
                .iter()
                .any(|item| item.role == Role::Status && item.name.contains(text)),
            "{text}"
        );
    }
    for key in ["end", "enter", "tab", "enter", "home", "enter"] {
        keypress(cx, key);
    }
    focused(cx, Role::Button, "Editor theme: Nullkeel Dark");
    keypress(cx, "ctrl-z");
    focused(cx, Role::RadioButton, "Theme: Nord");
    keypress(cx, "ctrl-shift-a");
    focused(cx, Role::Button, "Editor: Follow desktop");
    assert_eq!(std::fs::read(dir.join("theme.ini")).unwrap(), original);
}

#[gpui::test]
fn selecting_the_same_theme_by_name_adopts_its_updated_palette_only_on_save(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let store = paths.theme_store();
    let original = super::add_harbor(&paths);
    let app = Application::Editor;
    appearance::set(
        &paths,
        &AppearanceSetArgs {
            apps: [(app, AppChoice::specific(&original))].into(),
            ..Default::default()
        },
    )
    .unwrap();
    let before = store.display_appearance().unwrap();
    store.delete_custom_theme("harbor").unwrap();
    let updated = store
        .save_custom_theme(
            "Harbor",
            crowbar_theme::builtin::nullkeel_dark().colors,
            original.appearance,
            &[],
        )
        .unwrap();
    assert_ne!(original.colors, updated.colors);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-a");
    let retained = |cx: &mut gpui::VisualTestContext| {
        assert_window_tree(cx)
            .controls
            .iter()
            .any(|item| item.name.contains("Harbor colors. That edition"))
    };
    assert!(retained(cx));
    choose(cx, "Editor theme", "Harbor");
    assert!(!retained(cx));
    assert_eq!(store.display_appearance().unwrap(), before);
    keypress(cx, "ctrl-s");
    let committed = store.display_appearance().unwrap();
    assert_eq!(committed.revision(), before.revision() + 1);
    assert_eq!(
        committed.personalization().app_palette(app).unwrap().colors,
        updated.colors
    );
    choose(cx, "Foot", "Specific theme");
    choose(cx, "Foot theme", "Harbor");
    store.delete_custom_theme("harbor").unwrap();
    super::add_harbor(&paths);
    super::tests::notify(cx, &view, &paths);
    assert!(
        assert_window_tree(cx)
            .controls
            .iter()
            .any(|item| item.name.contains("Using reviewed Harbor colors"))
    );
    keypress(cx, "ctrl-s");
    assert_eq!(store.display_appearance().unwrap(), committed);
    assert!(
        assert_window_tree(cx)
            .controls
            .iter()
            .any(|item| item.name.contains("Select Harbor again"))
    );
    choose(cx, "Foot theme", "Harbor");
    assert_eq!(store.display_appearance().unwrap(), committed);
    keypress(cx, "ctrl-s");
    let saved = store.display_appearance().unwrap();
    assert_eq!(
        saved.personalization().app_palette(Application::Foot).unwrap().colors,
        original.colors
    );
    assert_eq!(saved.personalization().app_palette(app).unwrap().colors, updated.colors);
}

#[gpui::test]
fn an_edited_tone_matches_save_after_returning_to_the_saved_desktop(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let before = appearance::get(&paths).unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "right");
    focused(cx, Role::RadioButton, "Theme: Nullkeel Light");
    keypress(cx, "ctrl-shift-a");
    choose(cx, "Editor", "Always light");
    keypress(cx, "escape");
    keypress(cx, "escape");
    click_control(cx, Role::RadioButton, "Theme: Nullkeel Dark");
    keypress(cx, "ctrl-shift-a");
    focused(cx, Role::Button, "Editor: Always light");
    let tree = assert_window_tree(cx);
    let label = tree
        .controls
        .iter()
        .find(|item| item.role == Role::Status && item.name.contains("Editor updates live."))
        .unwrap();
    assert!(label.name.contains("Palette · Nullkeel Light."), "{}", label.name);
    assert_eq!(appearance::get(&paths).unwrap(), before);
    keypress(cx, "ctrl-s");
    let saved = appearance::get(&paths).unwrap();
    assert_eq!(saved.theme, Theme::Dark);
    assert_eq!(
        saved.apps[&Application::Editor].theme_id.as_deref(),
        Some("nullkeel-light")
    );
}

#[gpui::test]
fn edited_tones_follow_external_desktop_changes_before_save(cx: &mut TestAppContext) {
    cx.update(crate::bind_settings_keys);
    for (initial, next, tone, expected) in [
        (Theme::Light, Theme::Dark, "Always light", Theme::Light),
        (Theme::Dark, Theme::Light, "Always dark", Theme::Dark),
        (Theme::Light, Theme::WarmPaper, "Always dark", Theme::Dark),
        (Theme::Dark, Theme::WarmPaper, "Always light", Theme::WarmPaper),
    ] {
        let root = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&root);
        let select = |theme| {
            appearance::set(
                &paths,
                &AppearanceSetArgs {
                    theme: Some(theme),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        select(initial);
        let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
        resize(cx, 1280., 940.);
        keypress(cx, "ctrl-shift-a");
        choose(cx, "Editor", tone);
        let saved = select(next);
        super::tests::notify(cx, &view, &paths);
        let tree = assert_window_tree(cx);
        let label = tree
            .controls
            .iter()
            .find(|item| item.role == Role::Status && item.name.contains("Editor updates live."))
            .unwrap();
        assert!(
            label.name.contains(&format!("Palette · {}.", expected.builtin().name)),
            "{}",
            label.name
        );
        assert_eq!(appearance::get(&paths).unwrap(), saved);
        keypress(cx, "ctrl-s");
        let applied = appearance::get(&paths).unwrap();
        assert_eq!(applied.theme, next);
        assert_eq!(applied.revision, saved.revision + 1);
        assert_eq!(
            applied.apps[&Application::Editor].theme_id.as_deref(),
            Some(expected.theme_id())
        );
    }
}

#[gpui::test]
fn an_edited_tone_that_loses_its_variant_requires_a_choice_before_save(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-a");
    choose(cx, "Editor", "Always light");
    appearance::apply_theme(&paths, "nord", None).unwrap();
    let saved = appearance::get(&paths).unwrap();
    super::tests::notify(cx, &view, &paths);
    let tree = assert_window_tree(cx);
    assert!(tree.controls.iter().any(|item| {
        item.name
            .contains("Always light is unavailable. Choose another appearance before saving.")
    }));
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap(), saved);
}

#[gpui::test]
fn a_new_companion_requires_review_after_an_edited_tone_became_unavailable(cx: &mut TestAppContext) {
    use crowbar_actions::appearance::install::{ThemeInstallArgs, ThemeUpdateArgs, install, update};
    use serde_json::{Value, json};
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let bundle = root.path().join("package");
    std::fs::create_dir(&bundle).unwrap();
    let manifest = bundle.join("theme.json");
    let mut family: Value = serde_json::from_str(include_str!(
        "../../../../libs/crowbar-theme/tests/fixtures/theme-v2/valid/harbor/theme.json"
    ))
    .unwrap();
    std::fs::write(&manifest, serde_json::to_vec(&family).unwrap()).unwrap();
    let source = bundle.to_str().unwrap().to_owned();
    install(
        &paths,
        &ThemeInstallArgs {
            source: source.clone(),
            alias: None,
            sha256: None,
            review: false,
        },
        None,
        &|| false,
    )
    .unwrap();
    appearance::apply_theme(&paths, "nullkeel-light", None).unwrap();
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-a");
    choose(cx, "Editor", "Always light");
    appearance::apply_theme(&paths, "harbor", None).unwrap();
    super::tests::notify(cx, &view, &paths);
    let store = paths.theme_store();
    let before = store.display_appearance().unwrap();
    let has = |cx: &mut gpui::VisualTestContext, text: &str| {
        assert_window_tree(cx)
            .controls
            .iter()
            .any(|item| item.name.contains(text))
    };
    assert!(has(cx, "Always light is unavailable. Choose another appearance"));
    family["version"] = json!("2.0.0");
    family["variants"]["day"] = family["variants"]["dark"].clone();
    family["variants"]["day"]["appearance"] = json!("light");
    std::fs::write(&manifest, serde_json::to_vec(&family).unwrap()).unwrap();
    let mut proposal = ThemeUpdateArgs {
        id: "harbor".into(),
        proposal: Some(source),
        accept: None,
    };
    proposal.accept = update(&paths, &proposal, None, &|| false).unwrap().review;
    update(&paths, &proposal, None, &|| false).unwrap();
    super::tests::notify(cx, &view, &paths);
    assert!(has(cx, "Select Always light again"));
    keypress(cx, "ctrl-s");
    assert_eq!(store.display_appearance().unwrap().revision(), before.revision());
    choose(cx, "Editor", "Always light");
    assert!(has(cx, "Palette · Harbor · day."));
    keypress(cx, "ctrl-s");
    let after = store.display_appearance().unwrap();
    assert_eq!(after.revision(), before.revision() + 1);
    assert_eq!(after.app_theme(Application::Editor).unwrap().theme_id, "harbor-day");
}
