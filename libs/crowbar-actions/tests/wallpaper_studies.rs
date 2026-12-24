// SPDX-License-Identifier: MIT
#![cfg(test)]
use crowbar_actions::{
    ErrorKind,
    appearance::{
        self, AppearanceChange, AppearancePaths, PersonalPicture, SaveResult, ThemeTrial, WallpaperChange,
        WallpaperOrigin,
        library::{PICTURE_LIMIT, PictureUse, WallpaperStudy, WorkingTheme, open_theme, save_theme},
    },
};
use crowbar_theme::{
    Appearance,
    artwork::{Composition, Generator, MAX_RECIPE_BYTES, Recipe, Settings},
    validation::validate_bundle,
    wallpaper,
};
use std::fs;

fn named(name: &str) -> WorkingTheme {
    let mut theme = WorkingTheme::blank();
    theme.name = name.into();
    theme
}

fn apply(paths: &AppearancePaths, id: &str) -> Result<SaveResult, crowbar_actions::ActionError> {
    let change = AppearanceChange {
        theme: Some(id.into()),
        ..Default::default()
    };
    appearance::apply(paths, &change)
}

fn shown(paths: &AppearancePaths) -> Vec<u8> {
    let store = paths.theme_store();
    let saved = store.display_appearance().unwrap();
    saved.wallpaper_bytes(&store).unwrap().unwrap()
}

fn render(theme: &WorkingTheme, seed: u32) -> WallpaperStudy {
    let settings = Settings {
        generator: Generator::Waves,
        seed,
        ..Settings::default()
    };
    WallpaperStudy::render(Recipe::new(settings, &theme.colors()), &|| false).unwrap()
}

#[test]
fn a_saved_recipe_reopens_and_becomes_the_same_static_picture_in_a_trial_and_on_the_desktop() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(dir.path().join("config"), dir.path().join("system"));
    let store = paths.theme_store();
    let mut work = named("Breakers");
    let study = render(&work, 41);
    let settings = study.recipe();
    let first = render(&work, 17);
    work.use_wallpaper(&paths, &first, None).unwrap();
    work.use_wallpaper(&paths, &study, None).unwrap();
    assert_eq!(work.selected(), Some(1));
    assert_eq!(work.pictures()[1].preview(), study.preview());
    work.appearance = Appearance::Light;
    assert!(save_theme(&paths, &work).unwrap().unchanged());
    let theme = store.get_theme("breakers").unwrap();
    let root = theme.root_dir.as_ref().unwrap();
    validate_bundle(root, None).unwrap();
    assert_eq!(theme.backgrounds, ["waves-41.cbart", "waves-17.cbart"]);
    for (name, art) in theme.backgrounds.iter().zip([&study, &first]) {
        let bytes = fs::read(root.join("backgrounds").join(name)).unwrap();
        assert!(bytes.len() as u64 <= MAX_RECIPE_BYTES);
        assert_eq!(bytes, art.recipe().encode().unwrap());
        let preview = appearance::preview_background(&paths, &theme, name).unwrap();
        assert_eq!(preview, *art.preview());
    }
    let mut reopened = open_theme(&paths, "breakers").unwrap();
    assert_eq!(reopened.pictures()[0].recipe(), Some(settings));
    assert_eq!(reopened.pictures()[0].preview(), study.preview());
    assert_ne!(Recipe::new(settings.settings, &reopened.colors()), settings);
    assert!(reopened.unchanged());

    let trial = ThemeTrial::stage(&paths, "breakers", None).unwrap();
    let (info, trial_pixels) = wallpaper::decode(trial.pixels().unwrap()).unwrap();
    assert_eq!(info.origin, WallpaperOrigin::Bundled);
    assert_eq!((info.width, info.height), (2560, 1440));
    assert_eq!(
        trial_pixels,
        settings.render(info.width, info.height, &|| false).unwrap()
    );
    assert!(store.saved_appearance().unwrap().is_none());
    let active = apply(&paths, "breakers").unwrap().active_theme;
    assert_eq!(active.background.as_ref(), theme.backgrounds.first());
    let bytes = shown(&paths);
    assert_eq!(wallpaper::decode(&bytes).unwrap().1, trial_pixels);

    let updated = render(&reopened, 42);
    reopened.use_wallpaper(&paths, &updated, Some(0)).unwrap();
    assert!(!reopened.unchanged());
    save_theme(&paths, &reopened).unwrap();
    let saved = open_theme(&paths, "breakers").unwrap();
    assert_eq!(saved.pictures().len(), 2);
    assert_eq!(saved.pictures()[0].preview(), updated.preview());
    assert_eq!(shown(&paths), bytes);
}

fn write_bitmap(image: &std::path::Path) {
    let mut bitmap = b"BM".to_vec();
    for word in [58_u32, 0, 54, 40, 1, 1] {
        bitmap.extend_from_slice(&word.to_le_bytes());
    }
    bitmap.extend_from_slice(&[1, 0, 24, 0]);
    bitmap.extend_from_slice(&[0; 28]);
    fs::write(image, bitmap).unwrap();
}

#[test]
fn generation_respects_the_picture_limit_and_replaces_only_generated_art() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(dir.path().join("config"), dir.path().join("system"));
    let mut work = named("Foam");
    let image = dir.path().join("Original.bmp");
    write_bitmap(&image);
    work.picture(&paths, &image, PictureUse::Add).unwrap();
    let item = render(&work, 0);
    assert!(work.use_wallpaper(&paths, &item, Some(0)).is_err());
    assert!(work.use_wallpaper(&paths, &item, Some(1)).is_err());
    assert!(work.pictures()[0].recipe().is_none());
    work.use_wallpaper(&paths, &item, None).unwrap();
    assert!(work.use_wallpaper(&paths, &item, None).is_err());
    assert!(WallpaperStudy::render(item.recipe(), &|| true).is_err());
    for i in 2..PICTURE_LIMIT {
        work.use_wallpaper(&paths, &render(&work, i as u32), None).unwrap();
    }
    let mut moved = item.recipe();
    moved.settings.composition = Composition::Left;
    let other = WallpaperStudy::render(moved, &|| false).unwrap();
    assert_ne!(item.preview().rgba, other.preview().rgba);
    assert!(work.use_wallpaper(&paths, &other, None).is_err());
    assert!(work.use_wallpaper(&paths, &item, Some(2)).is_err());
    work.use_wallpaper(&paths, &other, Some(1)).unwrap();
    assert_eq!(work.selected(), Some(1));
    assert_eq!(work.pictures().len(), PICTURE_LIMIT);
    work.remove(0).unwrap();
    assert_eq!(work.pictures()[0].preview(), other.preview());
    assert_eq!(work.selected(), Some(0));
}

#[test]
fn changed_oversized_and_linked_recipes_cannot_be_opened_or_reach_the_desktop() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(dir.path().join("config"), dir.path().join("system"));
    let store = paths.theme_store();
    let mut work = named("Foam");
    work.use_wallpaper(&paths, &render(&work, 13), None).unwrap();
    save_theme(&paths, &work).unwrap();
    let opened = open_theme(&paths, "foam").unwrap();
    let theme = store.get_theme("foam").unwrap();
    let target = store.resolve_background_path(&theme, None).unwrap();
    let good = fs::read(&target).unwrap();
    let refused = || {
        assert!(apply(&paths, "foam").is_err());
        assert!(appearance::preview_background(&paths, &theme, &theme.backgrounds[0]).is_err());
        assert_eq!(open_theme(&paths, "foam").unwrap_err().kind, ErrorKind::CorruptState);
        assert!(store.saved_appearance().unwrap().is_none());
    };
    let mut bytes = good.clone();
    bytes.resize(MAX_RECIPE_BYTES as usize + 1, b' ');
    for damaged in [bytes, b"{}".to_vec()] {
        fs::write(&target, damaged).unwrap();
        refused();
    }
    fs::write(&target, render(&work, 14).recipe().encode().unwrap()).unwrap();
    assert_eq!(
        save_theme(&paths, &opened.duplicate()).unwrap_err().kind,
        ErrorKind::Conflict
    );
    fs::write(&target, good).unwrap();
    let themes = store.user_themes_dir();
    let actual = dir.path().join("moved");
    fs::rename(&themes, &actual).unwrap();
    std::os::unix::fs::symlink(&actual, &themes).unwrap();
    refused();
}

#[test]
fn equal_seeds_survive_mixed_artwork_and_follow_respects_a_personal_picture() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(dir.path().join("config"), dir.path().join("system"));
    let store = paths.theme_store();
    let mut work = named("Shoreline");
    let image = dir.path().join("Photo.bmp");
    write_bitmap(&image);
    let right = render(&work, 27);
    let mut moved = right.recipe();
    moved.settings.composition = Composition::Left;
    let left = WallpaperStudy::render(moved, &|| false).unwrap();
    work.use_wallpaper(&paths, &right, None).unwrap();
    work.picture(&paths, &image, PictureUse::Add).unwrap();
    work.use_wallpaper(&paths, &left, None).unwrap();
    save_theme(&paths, &work).unwrap();
    let theme = store.get_theme("shoreline").unwrap();
    assert_eq!(theme.backgrounds.len(), 3);
    let copy = open_theme(&paths, &theme.id).unwrap();
    assert_eq!(copy.pictures()[0].recipe(), Some(moved));
    assert_eq!(copy.pictures()[1].recipe(), Some(right.recipe()));
    assert_eq!(copy.pictures()[2].preview(), work.pictures()[1].preview());
    let pin = AppearanceChange {
        wallpaper: Some(WallpaperChange::Personal(PersonalPicture::read(&image).unwrap())),
        ..Default::default()
    };
    let pinned = appearance::apply(&paths, &pin).unwrap().appearance;
    fs::remove_file(&image).unwrap();
    let trial = ThemeTrial::stage(&paths, &theme.id, None).unwrap();
    assert!(trial.keeps_photo());
    assert!(trial.pixels().is_none());
    let selected = apply(&paths, &theme.id).unwrap();
    assert!(selected.appearance.wallpaper_pinned);
    assert_eq!(selected.appearance.wallpaper_revision, pinned.wallpaper_revision);
    let source = store.resolve_background_path(&theme, None).unwrap();
    let bytes = fs::read(&source).unwrap();
    fs::write(&source, b"{}").unwrap();
    assert!(appearance::follow_theme_wallpaper(&paths, &selected.revision).is_err());
    assert!(appearance::get(&paths).unwrap().wallpaper_pinned);
    fs::write(&source, bytes).unwrap();
    let follow = appearance::follow_theme_wallpaper(&paths, &selected.revision).unwrap();
    assert!(!follow.appearance.wallpaper_pinned);
    assert_eq!(follow.active_theme.background.as_ref(), theme.backgrounds.first());
    let applied = shown(&paths);
    let (info, pixels) = wallpaper::decode(&applied).unwrap();
    assert_eq!(info.origin, WallpaperOrigin::Bundled);
    assert_eq!(pixels, moved.render(info.width, info.height, &|| false).unwrap());
}
