// SPDX-License-Identifier: MIT

use super::*;
use crowbar_protocol::launcher::EditPreview;
use crowbar_theme::{
    ActiveTheme,
    icons::{AppIcons, PackName},
    style::Style,
    typography::{FontName, TextSize},
    wallpaper::{Plain, PlainWallpaper, SetupEdits},
};

#[test]
fn a_trial_stays_in_memory_then_keeps_the_previewed_picture_and_the_latest_preferences() {
    let fx = Fixture::new();
    fx.save_own_themes();
    let trial = ThemeTrial::stage(&fx.paths, "fixture", Some("second.png")).unwrap();
    assert_eq!(trial.base_revision(), 0);
    let active = trial.active();
    assert_eq!(active.theme_id, "fixture");
    assert_eq!(active.background.as_deref(), Some("second.png"));
    assert_eq!(active.background_path, None);
    assert_eq!(active.colors, crowbar_theme::builtin::nord().colors);
    let bytes = trial.pixels().unwrap().to_vec();
    let (info, rgba) = crowbar_theme::wallpaper::decode(&bytes).unwrap();
    assert_eq!(rgba, ORANGE);
    assert_eq!(active.background_revision, Some(info.revision.clone()));
    assert_eq!(trial.wallpaper(), Some(&info));
    let listed = trial.theme().unwrap();
    let tile = preview_background(&fx.paths, listed, "second.png").unwrap();
    assert_eq!(trial.background_digest(), Some(tile.digest));
    assert!(!fx.paths.theme_store().appearance_directory().exists());
    assert!(!fx.paths.config_dir().join("ghostty.conf").exists());

    let preferences = json!({"reduced_motion":false,"visuals":{"density":"compact"}});
    fx.run("appearance", "set", preferences).unwrap();
    assert!(trial.applies_to(fx.revision().choice()));
    let kept = trial.apply(&fx.paths, true, || true).unwrap();
    assert_eq!(kept.appearance.revision, 2);
    assert!(kept.appearance.changed_by_agent && !kept.appearance.reduced_motion);
    assert_eq!(kept.appearance.visuals.density, Density::Compact);
    assert_eq!(kept.appearance.selected_background.as_deref(), Some("second.png"));
    assert_eq!(kept.appearance.wallpaper_revision, Some(info.revision));
}

#[test]
fn a_trial_carries_every_saved_preference() {
    let fx = Fixture::new();
    fx.save_own_themes();
    let preferences = json!({
        "visuals":{"style":"soft"}, "typography":{"interface":"Inter"}, "text_size":18,
        "icons":{"folder":"teal"}, "cursor":{"family":"solid"}
    });
    fx.run("appearance", "set", preferences).unwrap();
    let saved = fx.revision().choice().active_without_path();
    for trial in [
        ThemeTrial::stage(&fx.paths, "fixture", None),
        ThemeTrial::stage_background(&fx.paths, "nullkeel-dark", "nightwatch.png"),
    ] {
        let shown = trial.unwrap().active();
        assert_eq!(shown.visuals, saved.visuals);
        assert_eq!(shown.typography, saved.typography);
        assert_eq!(shown.text_size, saved.text_size);
        assert_eq!(shown.icons, saved.icons);
        assert_eq!(shown.cursor, saved.cursor);
    }
}

#[test]
fn a_trial_ends_with_the_saved_theme_or_wallpaper_and_not_with_a_preference() {
    let fx = Fixture::new();
    fx.save_own_themes();
    apply(&fx.paths, &theme("fixture")).unwrap();
    let trial = || ThemeTrial::stage(&fx.paths, "nord", None).unwrap();
    let shown = trial();
    apply(&fx.paths, &motion(false)).unwrap();
    assert!(shown.applies_to(fx.revision().choice()));
    for change in [wallpaper("second.png"), theme("plain")] {
        let shown = trial();
        apply(&fx.paths, &change).unwrap();
        assert!(!shown.applies_to(fx.revision().choice()), "{change:?}");
        let error = shown.apply(&fx.paths, false, || true).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Conflict);
    }
    let shown = trial();
    fx.pin([4; 4]);
    assert!(!shown.applies_to(fx.revision().choice()));
    reset(&fx.paths).unwrap();
    let shown = trial();
    reset(&fx.paths).unwrap();
    assert!(!shown.applies_to(fx.revision().choice()));
    assert!(shown.apply(&fx.paths, false, || true).is_err());
}

#[test]
fn a_trial_protects_the_persons_photo_until_they_name_a_background() {
    let fx = Fixture::new();
    fx.save_own_themes();
    fx.pin([57; 4]);
    let trial = ThemeTrial::stage(&fx.paths, "fixture", None).unwrap();
    assert!(trial.keeps_photo() && !trial.replaces_pin());
    assert!(trial.pixels().is_none());
    assert_eq!(trial.active().background_revision, None);
    trial.apply(&fx.paths, false, || true).unwrap();
    assert_eq!(fx.pixels().unwrap(), [57; 4]);
    let trial = ThemeTrial::stage(&fx.paths, "fixture", Some("second.png")).unwrap();
    assert!(!trial.keeps_photo() && trial.replaces_pin());
    let kept = trial.apply(&fx.paths, false, || true).unwrap();
    assert_eq!(kept.appearance.wallpaper_origin, WallpaperKind::Bundled);
    assert_eq!(kept.appearance.selected_background.as_deref(), Some("second.png"));
}

#[test]
fn keeping_a_trial_rechecks_its_owner_and_the_reviewed_files() {
    let fx = Fixture::new();
    fx.save_own_themes();
    let trial = ThemeTrial::stage(&fx.paths, "fixture", Some("second.png")).unwrap();
    assert!(trial.apply(&fx.paths, false, || false).is_err());
    let folder = fx.paths.theme_store().user_themes_dir().join("fixture");
    fs::write(folder.join("backgrounds/second.png"), ONE_BLUE_PIXEL_PNG).unwrap();
    let error = trial.apply(&fx.paths, false, || true).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Conflict);
    assert_eq!(get(&fx.paths).unwrap().revision, 0);
}

#[test]
fn a_theme_deleted_during_its_trial_cannot_be_applied_until_it_is_restored() {
    let fx = Fixture::new();
    let store = fx.paths.theme_store();
    let trial = ThemeTrial::stage(&fx.paths, "nord", None).unwrap();
    let version = store.get_theme("nord").unwrap().version();
    assert!(
        crate::appearance::library::delete_theme(&fx.paths, "nord", &version)
            .unwrap()
            .hidden
    );
    let error = trial.apply(&fx.paths, false, || true).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Conflict);
    assert_eq!(get(&fx.paths).unwrap().revision, 0);
    crate::appearance::library::restore_theme(&fx.paths, "nord").unwrap();
    trial.apply(&fx.paths, false, || true).unwrap();
}

#[test]
fn a_trial_repairs_unreadable_controls_without_touching_the_theme() {
    let fx = Fixture::new();
    let mut colors = crowbar_theme::builtin::nord().colors;
    colors.text = colors.canvas;
    colors.muted = colors.surface;
    colors.focus = colors.canvas;
    let store = fx.paths.theme_store();
    store
        .save_custom_theme("Fog", colors.clone(), crowbar_theme::Appearance::Dark, &[])
        .unwrap();
    let trial = ThemeTrial::stage(&fx.paths, "fog", None).unwrap();
    let active = trial.active();
    assert!(crowbar_theme::contrast_ratio(active.colors.text, active.colors.canvas) >= 4.5);
    assert_eq!(active.contrast, crowbar_theme::accessibility::ContrastMode::Adjusted);
    assert_eq!(trial.theme().unwrap().colors, colors);
    let applied = trial.apply(&fx.paths, false, || true).unwrap().appearance;
    assert!(applied.contrast_adjusted);
    assert_eq!(store.get_theme("fog").unwrap().colors, colors);
}

#[test]
fn an_edit_on_trial_can_only_be_seen() {
    let fx = Fixture::new();
    let saved = fx.revision();
    let edit = || EditPreview {
        base_revision: saved.choice().revision(),
        active: saved.choice().active_without_path(),
        keep_wallpaper: true,
        wallpaper_bytes: 0,
    };
    let design = ThemeTrial::stage_edit(&fx.paths, edit(), None).unwrap();
    assert!(design.is_edit() && design.theme().is_none());
    assert!(design.applies_to(saved.choice()));
    let error = design
        .apply(&fx.paths, false, || panic!("an edit is never saved"))
        .unwrap_err();
    assert_eq!(error.message, "Save the theme before applying it.");
    apply(&fx.paths, &motion(false)).unwrap();
    assert!(design.applies_to(fx.revision().choice()));
    assert!(ThemeTrial::stage_edit(&fx.paths, edit(), None).is_err());
    let mut invalid = edit();
    invalid.base_revision = 1;
    invalid.wallpaper_bytes = 9;
    assert!(ThemeTrial::stage_edit(&fx.paths, invalid, None).is_err());
}

#[test]
fn an_edit_brings_a_theme_and_nothing_else_the_person_has_saved() {
    let fx = Fixture::new();
    let forged = |keep_wallpaper| {
        let saved = fx.revision();
        let mut active = ActiveTheme::from_theme(&crowbar_theme::builtin::nord(), Some("forged.png"));
        active.visuals.style = Style::Sharp;
        active.text_size = TextSize::new(20).unwrap();
        active.typography.interface = FontName::new("Inter").unwrap();
        active.icons.apps = AppIcons::Pack(PackName::new("forged").unwrap());
        active.wallpaper.plain = Some(PlainWallpaper {
            kind: Plain::Gradient,
            kept: None,
        });
        active.wallpaper.source = Some("nord/forged.png".parse().unwrap());
        active.builtin_wallpaper = Wallpaper::Nightwatch;
        let edit = EditPreview {
            base_revision: saved.choice().revision(),
            active,
            keep_wallpaper,
            wallpaper_bytes: 0,
        };
        ThemeTrial::stage_edit(&fx.paths, edit, None)
    };
    let expected = |keep_wallpaper| {
        let saved = fx.revision().choice().active_without_path();
        let shown = forged(keep_wallpaper).unwrap().active();
        assert_eq!(shown.colors, crowbar_theme::builtin::nord().colors);
        let of = |theme: &ActiveTheme| {
            let ActiveTheme {
                visuals,
                typography,
                text_size,
                icons,
                cursor,
                builtin_wallpaper,
                ..
            } = theme.clone();
            (visuals, typography, text_size, icons, cursor, builtin_wallpaper)
        };
        assert_eq!(of(&shown), of(&saved));
        (shown, saved)
    };
    let (shown, _) = expected(false);
    assert_eq!((shown.wallpaper.plain, shown.wallpaper.source), (None, None));
    fx.save_own_themes();
    let picture = WallpaperChange::Picture("fixture/second.png".parse().unwrap());
    for wallpaper in [WallpaperChange::Plain(Plain::Solid), WallpaperChange::Follow, picture] {
        let change = AppearanceChange {
            wallpaper: Some(wallpaper),
            setup: SetupEdits {
                keep: Some(true),
                ..Default::default()
            },
            ..Default::default()
        };
        apply(&fx.paths, &change).unwrap();
        let (shown, saved) = expected(true);
        assert_eq!(shown.wallpaper, saved.wallpaper);
        assert_eq!((shown.background, shown.background_revision), (None, None));
    }
    fx.pin([9, 9, 9, 255]);
    expected(true);
    let refused = forged(false).err().unwrap();
    assert_eq!(refused.message, "Invalid desktop preview.");
}
