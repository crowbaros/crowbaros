// SPDX-License-Identifier: MIT
use crowbar_actions::{
    ErrorKind,
    appearance::{
        self, AppearancePaths, ThemeTrial, WallpaperOrigin,
        drafts::{Draft, PICTURE_LIMIT, PictureUse, WallpaperStudy, open_draft, save_as_theme, save_draft},
    },
};
use crowbar_theme::{
    Appearance,
    artwork::{Composition, Generator, MAX_RECIPE_BYTES, Recipe, Settings},
    validation::validate_bundle,
    wallpaper,
};
use std::fs;

fn draft() -> Draft {
    let mut draft = Draft::blank();
    draft.name = "Foam".into();
    draft
}

#[cfg(test)]
fn render(draft: &Draft, seed: u32) -> WallpaperStudy {
    let settings = Settings {
        generator: Generator::Waves,
        seed,
        ..Settings::default()
    };
    WallpaperStudy::render(Recipe::new(settings, &draft.colors()), &|| false).unwrap()
}

#[test]
fn a_private_recipe_reopens_and_becomes_the_same_static_picture_in_a_trial_and_an_applied_copy() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(dir.path().join("config"), dir.path().join("system"));
    let store = paths.theme_store();
    let mut work = draft();
    let study = render(&work, 41);
    let settings = study.recipe();
    let first = render(&work, 17);
    work.use_wallpaper(&first, None).unwrap();
    work.use_wallpaper(&study, None).unwrap();
    assert_eq!(work.selected(), Some(1));
    assert_eq!(work.pictures()[1].preview(), study.preview());
    work.variant = Appearance::Light;
    let saved = save_draft(&paths, &work).unwrap();
    assert!(saved.unchanged());
    let folder = paths.config_dir().join("theme-drafts/foam");
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 3);
    let file = folder.join("1").join(saved.pictures()[1].name());
    assert_eq!(fs::read_dir(folder.join("1")).unwrap().count(), 1);
    assert_eq!(fs::read(&file).unwrap(), settings.encode().unwrap());
    assert!(file.metadata().unwrap().len() <= MAX_RECIPE_BYTES);
    let mut reopened = open_draft(&paths, "foam").unwrap();
    assert_eq!(reopened.pictures()[1].recipe(), Some(settings));
    assert_eq!(reopened.pictures()[1].preview(), study.preview());
    assert_ne!(Recipe::new(settings.settings, &reopened.colors()), settings);
    assert!(reopened.unchanged());

    let review = reopened.saved().unwrap().review(Appearance::Dark).unwrap();
    let trial = ThemeTrial::stage_draft(&paths, &review).unwrap();
    let (info, trial_pixels) = wallpaper::decode(trial.pixels().unwrap()).unwrap();
    assert_eq!(info.origin, WallpaperOrigin::Bundled);
    assert_eq!((info.width, info.height), (2560, 1440));
    assert_eq!(
        trial_pixels,
        settings.render(info.width, info.height, &|| false).unwrap()
    );
    assert_eq!(trial.active(false).background.as_deref(), Some("draft-wallpaper"));
    assert!(store.saved_appearance().unwrap().is_none());

    let personal = save_as_theme(&paths, &reopened, "Breakers").unwrap();
    let theme = store.get_theme(&personal.id).unwrap();
    let root = theme.root_dir.as_ref().unwrap();
    validate_bundle(root, None).unwrap();
    assert_eq!(theme.backgrounds.len(), 2);
    for (name, art) in theme.backgrounds.iter().zip([&study, &first]) {
        assert!(name.ends_with(".cbart"));
        assert_eq!(
            fs::read(root.join("backgrounds").join(name)).unwrap(),
            art.recipe().encode().unwrap()
        );
        assert_eq!(
            appearance::preview_background(&paths, &theme, name).unwrap(),
            *art.preview()
        );
    }
    assert!(store.saved_appearance().unwrap().is_none());
    let copy = Draft::duplicate(&paths, &theme.id).unwrap();
    assert_eq!(copy.pictures()[0].recipe(), Some(settings));
    let active = appearance::apply_theme(&paths, &theme.id, None).unwrap();
    assert_eq!(active.background.as_ref(), theme.backgrounds.first());
    let bytes = store
        .display_appearance()
        .unwrap()
        .wallpaper_bytes(&store)
        .unwrap()
        .unwrap();
    let (_, published) = wallpaper::decode(&bytes).unwrap();
    assert_eq!(published, trial_pixels);

    let updated = render(&reopened, 42);
    reopened.use_wallpaper(&updated, Some(1)).unwrap();
    assert!(!reopened.unchanged());
    save_draft(&paths, &reopened).unwrap();
    assert!(ThemeTrial::stage_draft(&paths, &review).is_err());
    let saved = open_draft(&paths, "foam").unwrap();
    assert_eq!(saved.pictures().len(), 2);
    assert_eq!(saved.pictures()[1].preview(), updated.preview());
    assert_eq!(
        store
            .display_appearance()
            .unwrap()
            .wallpaper_bytes(&store)
            .unwrap()
            .unwrap(),
        bytes
    );
}

#[cfg(test)]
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
    let mut work = draft();
    let image = dir.path().join("Original.bmp");
    write_bitmap(&image);
    work.picture(&image, PictureUse::Add).unwrap();
    let item = render(&work, 0);
    assert!(work.use_wallpaper(&item, Some(0)).is_err());
    assert!(work.use_wallpaper(&item, Some(1)).is_err());
    assert!(work.pictures()[0].recipe().is_none());
    work.use_wallpaper(&item, None).unwrap();
    assert!(work.use_wallpaper(&item, None).is_err());
    assert!(WallpaperStudy::render(item.recipe(), &|| true).is_err());
    for i in 2..PICTURE_LIMIT {
        work.use_wallpaper(&render(&work, i as u32), None).unwrap();
    }
    let mut moved = item.recipe();
    moved.settings.composition = Composition::Left;
    let other = WallpaperStudy::render(moved, &|| false).unwrap();
    assert_ne!(item.preview().rgba, other.preview().rgba);
    assert!(work.use_wallpaper(&other, None).is_err());
    assert!(work.use_wallpaper(&item, Some(2)).is_err());
    work.use_wallpaper(&other, Some(1)).unwrap();
    assert_eq!(work.selected(), Some(1));
    assert_eq!(work.pictures().len(), PICTURE_LIMIT);
    work.remove(0).unwrap();
    assert_eq!(work.pictures()[0].preview(), other.preview());
    assert_eq!(work.selected(), Some(0));
}

#[test]
fn changed_and_oversized_recipes_cannot_replace_reviewed_art_or_reach_the_desktop() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(dir.path().join("config"), dir.path().join("system"));
    let mut work = draft();
    work.use_wallpaper(&render(&work, 13), None).unwrap();
    let saved = save_draft(&paths, &work).unwrap();
    let review = saved.saved().unwrap().review(Appearance::Dark).unwrap();
    let source = paths
        .config_dir()
        .join("theme-drafts/foam/0")
        .join(saved.pictures()[0].name());
    let actual = fs::read(&source).unwrap();
    fs::write(&source, render(&work, 14).recipe().encode().unwrap()).unwrap();
    assert_eq!(open_draft(&paths, "foam").unwrap_err().kind, ErrorKind::CorruptState);
    assert!(ThemeTrial::stage_draft(&paths, &review).is_err());
    assert!(save_as_theme(&paths, &saved, "Foam").is_err());
    assert!(save_draft(&paths, &saved).is_err());
    fs::write(&source, actual).unwrap();
    save_as_theme(&paths, &saved, "Foam").unwrap();
    let store = paths.theme_store();
    let theme = store.get_theme("foam").unwrap();
    let target = store.resolve_background_path(&theme, None).unwrap();
    let mut bytes = fs::read(&target).unwrap();
    bytes.resize(MAX_RECIPE_BYTES as usize + 1, b' ');
    fs::write(&target, bytes).unwrap();
    assert!(appearance::apply_theme(&paths, "foam", None).is_err());
    assert!(appearance::preview_background(&paths, &theme, &theme.backgrounds[0]).is_err());
    assert!(Draft::duplicate(&paths, "foam").is_err());
    assert!(store.saved_appearance().unwrap().is_none());
}

#[test]
fn a_linked_recipe_directory_cannot_be_read_by_duplicating_a_personal_theme() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(dir.path().join("config"), dir.path().join("system"));
    let mut work = draft();
    work.use_wallpaper(&render(&work, 13), None).unwrap();
    let saved = save_draft(&paths, &work).unwrap();
    save_as_theme(&paths, &saved, "Foam").unwrap();
    let store = paths.theme_store();
    let themes = store.user_themes_dir();
    let actual = dir.path().join("moved");
    fs::rename(&themes, &actual).unwrap();
    std::os::unix::fs::symlink(&actual, &themes).unwrap();
    let theme = store.get_theme("foam").unwrap();
    assert!(appearance::preview_background(&paths, &theme, &theme.backgrounds[0]).is_err());
    assert!(Draft::duplicate(&paths, "foam").is_err());
    assert!(store.saved_appearance().unwrap().is_none());
}

#[test]
fn equal_seeds_survive_mixed_artwork_publication_and_follow_respects_a_personal_picture() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(dir.path().join("config"), dir.path().join("system"));
    let store = paths.theme_store();
    let mut work = draft();
    let image = dir.path().join("Photo.bmp");
    write_bitmap(&image);
    let right = render(&work, 27);
    let mut moved = right.recipe();
    moved.settings.composition = Composition::Left;
    let left = WallpaperStudy::render(moved, &|| false).unwrap();
    work.use_wallpaper(&right, None).unwrap();
    work.picture(&image, PictureUse::Add).unwrap();
    work.use_wallpaper(&left, None).unwrap();
    let saved = save_draft(&paths, &work).unwrap();
    let design = save_as_theme(&paths, &saved, "Shoreline").unwrap();
    let theme = store.get_theme(&design.id).unwrap();
    assert_eq!(theme.backgrounds, ["waves-27.cbart", "waves-27-2.cbart", "photo.bmp"]);
    let copy = Draft::duplicate(&paths, &theme.id).unwrap();
    assert_eq!(copy.pictures()[0].recipe(), Some(moved));
    assert_eq!(copy.pictures()[1].recipe(), Some(right.recipe()));
    assert_eq!(copy.pictures()[2].preview(), saved.pictures()[1].preview());
    let (base, _) = appearance::load_for_edit(&paths).unwrap();
    let pin = appearance::pin_wallpaper(&paths, &base, &image).unwrap();
    fs::remove_file(&image).unwrap();
    let review = saved.saved().unwrap().review(saved.variant).unwrap();
    let trial = ThemeTrial::stage_draft(&paths, &review).unwrap();
    assert!(trial.keeps_photo());
    assert!(trial.pixels().is_none());
    let selected = appearance::apply_theme_result(&paths, &theme.id, None).unwrap();
    assert!(selected.revision.choice().wallpaper_pinned());
    assert_eq!(
        selected.active_theme.background_revision,
        pin.active_theme.background_revision
    );
    let source = store.resolve_background_path(&theme, None).unwrap();
    let bytes = fs::read(&source).unwrap();
    fs::write(&source, b"{}").unwrap();
    assert!(appearance::follow_theme_wallpaper(&paths, &selected.revision).is_err());
    let (still, _) = appearance::load_for_edit(&paths).unwrap();
    assert!(still.choice().wallpaper_pinned());
    fs::write(&source, bytes).unwrap();
    let follow = appearance::follow_theme_wallpaper(&paths, &selected.revision).unwrap();
    assert!(!follow.revision.choice().wallpaper_pinned());
    assert_eq!(follow.active_theme.background.as_ref(), theme.backgrounds.first());
    let applied = store
        .display_appearance()
        .unwrap()
        .wallpaper_bytes(&store)
        .unwrap()
        .unwrap();
    let (info, pixels) = wallpaper::decode(&applied).unwrap();
    assert_eq!(info.origin, WallpaperOrigin::Bundled);
    assert_eq!(pixels, moved.render(info.width, info.height, &|| false).unwrap());
}

#[test]
fn applying_an_edited_suggestion_checks_the_selected_picture_and_keeps_the_other_art_in_order() {
    use appearance::drafts::suggest;
    let dir = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(dir.path().join("config"), dir.path().join("system"));
    let store = paths.theme_store();
    let report = suggest(&paths, Some("nord")).unwrap();
    let mut work = open_draft(&paths, &report.choices[1].id).unwrap();
    let image = dir.path().join("Shore.bmp");
    write_bitmap(&image);
    work.picture(&image, PictureUse::Add).unwrap();
    let scene = render(&work, 42);
    work.use_wallpaper(&scene, None).unwrap();
    let saved = save_draft(&paths, &work).unwrap();
    let selected = paths
        .config_dir()
        .join("theme-drafts")
        .join(saved.id().unwrap())
        .join("1")
        .join(saved.pictures()[1].name());
    let original = fs::read(&selected).unwrap();
    let other = render(&work, 43).recipe().encode().unwrap();
    fs::write(&selected, other).unwrap();
    assert_eq!(
        appearance::apply_saved_draft(&paths, &saved, 0).unwrap_err().kind,
        ErrorKind::Conflict
    );
    assert!(store.get_theme("nord-clay").is_none());
    assert!(store.saved_appearance().unwrap().is_none());
    fs::write(selected, original).unwrap();
    let result = appearance::apply_saved_draft(&paths, &saved, 0).unwrap();
    let theme = store.get_theme(&result.appearance.theme_id).unwrap();
    assert_eq!(theme.backgrounds.len(), 2);
    assert_eq!(
        result.appearance.selected_background.as_ref(),
        theme.backgrounds.first()
    );
    assert_eq!(
        Draft::duplicate(&paths, &theme.id).unwrap().pictures()[0].recipe(),
        Some(scene.recipe())
    );
    assert_eq!(theme.backgrounds[1], "shore.bmp");
    assert_eq!(store.appearance_history().unwrap().len(), 1);
}
