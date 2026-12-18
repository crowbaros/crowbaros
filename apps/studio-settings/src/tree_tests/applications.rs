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
