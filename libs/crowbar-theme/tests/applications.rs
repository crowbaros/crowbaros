// SPDX-License-Identifier: MIT

use crowbar_theme::{
    ThemeColors, ThemeStore,
    accessibility::ContrastMode,
    applications::{AppChoice, AppDesign, Application},
    builtin,
    preferences::{AppearancePreferences, Theme},
    store::WallpaperEdit,
    typography::{Font, Monospace},
};

fn store(root: &tempfile::TempDir) -> ThemeStore {
    ThemeStore::new(root.path().join("crowbaros"), root.path().join("system"))
}

#[test]
fn each_app_keeps_desktop_locks_and_accessibility_for_every_preset_and_color_mode() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let mut writer = store.lock_appearance().unwrap();
    let catalog = store.list_themes();
    let font = Font {
        family: Monospace::SpaceMono,
        ..Default::default()
    };
    for theme in Theme::ALL {
        for studio in [false, true] {
            for high_contrast in [false, true] {
                let prefs = AppearancePreferences {
                    theme,
                    studio,
                    high_contrast,
                    ..Default::default()
                };
                let base = writer.current().clone();
                let mut draft = base.personalization().draft();
                draft.values.locked_accent = Some("#ff8c42".parse().unwrap());
                let mut fonts = base.typography();
                fonts.locked.monospace = Some(font);
                draft.values.set_typography(&base, fonts);
                for (app, choice) in [
                    (Application::Editor, AppChoice::AlwaysDark),
                    (Application::Foot, AppChoice::AlwaysLight),
                    (Application::Ghostty, AppChoice::specific(&builtin::nord())),
                ] {
                    draft.values.set_app(app, choice);
                }
                writer.stage_personalization(&base, &draft).unwrap();
                writer.commit_builtin(&prefs, WallpaperEdit::Keep).unwrap();
                let saved = store.display_appearance().unwrap();
                assert_eq!(saved.preferences(), prefs);
                let desktop = saved.active_without_path();
                for (app, design) in [
                    (Application::Editor, builtin::nullkeel_dark()),
                    (
                        Application::Foot,
                        if theme == Theme::WarmPaper {
                            builtin::warm_paper()
                        } else {
                            builtin::nullkeel_light()
                        },
                    ),
                    (Application::Ghostty, builtin::nord()),
                ] {
                    let active = saved.app_theme(app, &catalog).unwrap();
                    assert_eq!(active.theme_id, design.id);
                    assert_eq!(active.appearance, design.appearance);
                    assert_eq!(active.typography.locked.monospace, Some(font));
                    assert_eq!(active.studio, studio);
                    if high_contrast {
                        assert_eq!(active.contrast, ContrastMode::High);
                        assert_eq!(active.colors, ThemeColors::high_contrast(design.appearance, studio));
                    } else if studio {
                        assert_eq!(active.colors, ThemeColors::studio_neutral());
                    } else {
                        let lock = saved.personalization().accents(&design).resolve(&design.colors, false);
                        assert_eq!(lock.choice.rgb(), 0xff8c42);
                        assert_eq!(active.colors.accent, lock.value.rgb());
                        assert_eq!(active.colors.canvas, design.colors.canvas);
                    }
                }
                assert_eq!(desktop.theme_id, theme.theme_id());
                assert_eq!(saved.active_without_path(), desktop);
            }
        }
    }
}

#[test]
fn every_available_tone_is_from_the_desktop_family_or_the_desktop_itself() {
    let root = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(root.path().join("crowbaros"), env!("CARGO_MANIFEST_DIR").into());
    let saved = store.display_appearance().unwrap();
    let catalog = store.list_themes();
    for theme in &catalog {
        assert_eq!(
            saved.app_design(&AppChoice::specific(theme), None, &catalog),
            AppDesign::Selected(theme)
        );
        for (choice, dark) in [(AppChoice::AlwaysDark, true), (AppChoice::AlwaysLight, false)] {
            let design = saved.app_design(&choice, Some(theme), &catalog);
            if theme.appearance.is_dark() == dark {
                assert_eq!(design, AppDesign::Desktop);
            } else if theme.id.starts_with("nullkeel-") || theme.id == "warm-paper" {
                let AppDesign::Selected(other) = design else {
                    panic!("missing Nullkeel variant")
                };
                assert_eq!(other.id, if dark { "nullkeel-dark" } else { "nullkeel-light" });
            } else if theme.root_dir.is_some()
                && catalog
                    .iter()
                    .any(|other| other.root_dir == theme.root_dir && other.appearance.is_dark() == dark)
            {
                let AppDesign::Selected(other) = design else {
                    panic!("missing variant for {}", theme.id)
                };
                assert_eq!(other.root_dir, theme.root_dir);
                assert_eq!(other.appearance.is_dark(), dark);
            } else {
                assert_eq!(design, AppDesign::Unavailable);
            }
        }
    }
    assert!(catalog.iter().any(|t| t.id == "nord-light"));
}

#[test]
fn specific_themes_never_cross_origins_even_when_the_ids_and_names_match() {
    let root = tempfile::tempdir().unwrap();
    let saved = store(&root).display_appearance().unwrap();
    let installed = builtin::nullkeel_light();
    let mut personal = installed.clone();
    personal.builtin = false;
    let from_user = AppChoice::specific(&personal);
    let from_system = AppChoice::specific(&installed);
    assert_eq!(saved.app_design(&from_user, None, [&installed]), AppDesign::Unavailable);
    assert_eq!(
        saved.app_design(&from_system, None, [&personal]),
        AppDesign::Unavailable
    );
    assert_eq!(
        saved.app_design(
            &AppChoice::AlwaysDark,
            Some(&personal),
            builtin::builtin_themes().iter()
        ),
        AppDesign::Unavailable
    );
    for choice in [
        from_user,
        from_system,
        AppChoice::AlwaysDark,
        AppChoice::AlwaysLight,
        AppChoice::FollowDesktop,
        AppChoice::LeaveUnchanged,
    ] {
        let encoded = serde_json::to_value(&choice).unwrap();
        assert_eq!(serde_json::from_value::<AppChoice>(encoded).unwrap(), choice);
    }
}
