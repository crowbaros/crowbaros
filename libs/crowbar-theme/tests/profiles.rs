// SPDX-License-Identifier: MIT

use crowbar_theme::{
    ThemeStore,
    applications::{AppChoice, Application},
    cursor::{Choices, Cursor, Size},
    icons::{Adjustments, FolderColor, IconStyle, Icons, Treatment},
    personalization::Accent,
    preferences::{AppearancePreferences, Theme, Wallpaper},
    store::{AppearanceProfile, ChangeSource, HistoryValues, WallpaperEdit},
    style::{Density, Effects, Style, StyleSettings},
    typography::{FontPair, Pairing, TextSize, Typography},
    wallpaper::Origin,
};
use proptest::prelude::*;
use std::{fs, io, os::unix::fs::PermissionsExt};

fn store(root: &tempfile::TempDir) -> ThemeStore {
    ThemeStore::new(root.path().join("crowbaros"), root.path().join("system"))
}

#[test]
fn profiles_are_private_and_survive_history_retention_and_recovery() {
    let root = tempfile::tempdir().unwrap();
    let library = store(&root);
    assert!(library.appearance_profiles().unwrap().is_empty());
    assert!(!library.config_dir().exists());
    let mut writer = library.lock_appearance().unwrap();
    let dark = writer.save_profile("Night shift").unwrap();
    assert!(!library.appearance_directory().exists());
    let mut prefs = AppearancePreferences {
        theme: Theme::Light,
        wallpaper: Wallpaper::QuietSignal,
        ..Default::default()
    };
    writer.commit_builtin(&prefs, WallpaperEdit::Restore).unwrap();
    let active = fs::read(library.active_path()).unwrap();
    let light = writer.save_profile("Café").unwrap();
    assert_eq!(fs::read(library.active_path()).unwrap(), active);
    let path = library.config_dir().join("appearance-profiles.json");
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    let data = fs::read(&path).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&data).unwrap();
    for profile in json["profiles"].as_array().unwrap() {
        for key in [
            "apps",
            "text_size",
            "high_contrast",
            "reduced_motion",
            "studio",
            "picture",
            "locked",
            "colors",
        ] {
            assert!(profile.get(key).is_none(), "{key}");
        }
    }
    assert_eq!(
        writer.save_profile("café").unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    for name in [
        "",
        "   ",
        "-flag",
        " trailing ",
        "a\nb",
        &"a".repeat(AppearanceProfile::NAME_LIMIT + 1),
    ] {
        assert_eq!(
            writer.save_profile(name).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
    for _ in 0..32 {
        prefs.reduced_motion = !prefs.reduced_motion;
        writer.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
    }
    drop(writer);
    drop(library.reset_appearance(false).unwrap());
    assert_eq!(store(&root).appearance_profiles().unwrap(), [dark, light]);
    assert_eq!(fs::read(&path).unwrap(), data);
    let writer = library.lock_appearance().unwrap();
    for invalid in [
        b"{".as_slice(),
        br#"{"schema_version":99,"profiles":[]}"#,
        br#"{"schema_version":1,"profiles":[],"apps":{}}"#,
    ] {
        fs::write(&path, invalid).unwrap();
        assert_eq!(
            writer.save_profile("Work").unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(fs::read(&path).unwrap(), invalid);
    }
}

#[test]
fn an_old_comparison_cannot_replace_changes_saved_while_it_was_open() {
    let root = tempfile::tempdir().unwrap();
    let library = store(&root);
    let mut writer = library.lock_appearance().unwrap();
    let profile = writer.save_profile("Work").unwrap();
    let plan = profile.plan(&library, writer.current()).unwrap();
    let prefs = AppearancePreferences {
        high_contrast: true,
        ..Default::default()
    };
    writer.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
    let latest = writer.current().clone();
    assert_eq!(
        writer.apply_profile(plan, None).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(library.display_appearance().unwrap(), latest);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    #[test]
    fn applying_and_undoing_restore_only_the_selected_designs_choices(
        size in prop::sample::select(TextSize::STOPS.to_vec()),
        tone in prop::sample::select(Theme::ALL.to_vec()),
        style in prop::sample::select(vec![Style::Crowbar, Style::Minimal, Style::Sharp, Style::Classic, Style::Glass, Style::Soft]),
        local in 0u32..=0xffffff, pinned in any::<bool>(), locked in any::<bool>(),
        studio in any::<bool>(), reduced_motion in any::<bool>(), high_contrast in any::<bool>(),
    ) {
        let root = tempfile::tempdir().unwrap();
        let library = store(&root);
        let mut writer = library.lock_appearance().unwrap();
        let base = writer.current().clone();
        let mut settings = base.personalization().draft();
        let selected = tone.builtin();
        let other = if tone == Theme::Light { Theme::Dark } else { Theme::Light }.builtin();
        let accent = format!("#{local:06x}").parse::<Accent>().unwrap();
        settings.values.set_accent(&selected, Some(accent));
        let mut fonts = FontPair::default();
        fonts.pair(Pairing::Modern);
        settings.values.set_typography(&selected, Typography { adjustment: fonts, ..Default::default() });
        let icons = Adjustments { treatment: Some(Treatment::Duotone), folder: Some(FolderColor::Gold) };
        settings.values.set_icons(&selected, Icons { adjustment: icons, locked: None });
        let cursor = Choices { family: Some(Treatment::Solid), size: Some(Size::ALL[4]) };
        settings.values.set_cursor(&selected, Cursor { adjustment: cursor, ..Default::default() });
        let visuals = StyleSettings { style, density: Density::Spacious, effects: Effects::Full, ..Default::default() };
        settings.values.visuals = visuals;
        writer.stage_personalization(&base, &settings).unwrap();
        writer.commit_builtin(&AppearancePreferences { theme: tone, ..Default::default() }, WallpaperEdit::Restore).unwrap();
        let profile = writer.save_profile("Work").unwrap();
        let previous = writer.current().clone();
        let mut draft = previous.personalization().draft();
        let mut lock = FontPair::default();
        if locked {
            lock.pair(Pairing::Geometric);
        }
        draft.values.set_typography(&selected, Typography { locked: lock, ..Default::default() });
        draft.values.set_icons(&selected, Icons { locked: locked.then(IconStyle::default), ..Default::default() });
        draft.values.set_cursor(&selected, Cursor { locked: Choices {size: locked.then(Size::default), family: None}, ..Default::default() });
        draft.values.locked_accent = locked.then(|| "#55ddee".parse().unwrap());
        draft.values.set_accent(&selected, None);
        draft.values.set_accent(&other, Some(accent));
        draft.values.set_app(Application::Foot, AppChoice::LeaveUnchanged);
        draft.values.visuals = StyleSettings::default();
        let prefs = AppearancePreferences {
            theme: other.appearance.into(), text_size: size, studio, high_contrast, reduced_motion, ..Default::default()
        };
        let pixels = Origin::Personal.encode(1, 1, [1; 16], &[1, 2, 3, 255]).unwrap();
        writer.stage_personalization(&previous, &draft).unwrap();
        writer.commit_builtin(&prefs, if pinned { WallpaperEdit::Replace(&pixels) } else { WallpaperEdit::Restore }).unwrap();
        let current = writer.current().clone();
        let plan = profile.plan(&library, &current).unwrap();
        let shown = plan.choice().active_without_path();
        prop_assert_eq!(library.display_appearance().unwrap(), current.clone());
        writer.apply_profile(plan, None).unwrap();
        let saved = writer.current();
        prop_assert_eq!(saved.active_without_path(), shown);
        prop_assert_eq!(saved.revision(), current.revision() + 1);
        prop_assert_eq!(library.appearance_history().unwrap()[0].source, ChangeSource::Profile);
        prop_assert_eq!(saved.theme_id(), &selected.id);
        prop_assert_eq!(saved.wallpaper_info(), current.wallpaper_info());
        prop_assert_eq!(saved.preferences().text_size, size);
        prop_assert_eq!(saved.preferences().studio, studio);
        prop_assert_eq!(saved.preferences().high_contrast, high_contrast);
        prop_assert_eq!(saved.preferences().reduced_motion, reduced_motion);
        prop_assert_eq!(saved.personalization().app(Application::Foot), &AppChoice::LeaveUnchanged);
        prop_assert_eq!(saved.personalization().visuals, visuals);
        prop_assert_eq!(saved.personalization().accents(&other).adjustment, Some(accent));
        prop_assert_eq!(saved.accents().adjustment, Some(accent));
        prop_assert_eq!(saved.accents().locked, current.accents().locked);
        prop_assert_eq!(saved.typography().adjustment, fonts);
        prop_assert_eq!(saved.typography().locked, lock);
        prop_assert_eq!(saved.icons().adjustment, icons);
        prop_assert_eq!(saved.icons().locked, current.icons().locked);
        prop_assert_eq!(saved.cursor().adjustment, cursor);
        prop_assert_eq!(saved.cursor().locked, current.cursor().locked);
        let undo = writer.prepare_undo(saved.revision()).unwrap();
        writer.apply_history(undo).unwrap();
        prop_assert_eq!(HistoryValues::from(writer.current()), HistoryValues::from(&current));
        prop_assert_eq!(writer.current().personalization(), current.personalization());
        prop_assert_eq!(library.appearance_profiles().unwrap(), vec![profile]);
    }
}
