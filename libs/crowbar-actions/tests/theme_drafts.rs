// SPDX-License-Identifier: MIT
use crowbar_actions::appearance::{
    AppearancePaths,
    drafts::{Draft, open_draft, save_draft},
};
use crowbar_theme::{Appearance, extract::Study};

#[test]
fn a_named_blank_design_round_trips_without_joining_the_catalog_or_changing_the_desktop() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let store = paths.theme_store();
    let before = store.list_themes();
    let mut design = Draft::blank();
    design.name = "Sail Cloth".into();
    design.variant = Appearance::Light;
    design.study = Study::Muted;
    let accent = design.samples()[2];
    design.accent = accent;
    let saved = save_draft(&paths, &design).unwrap();
    assert_eq!(saved.id(), Some("sail-cloth"));
    assert_eq!(saved.revision(), 1);
    let reopened = open_draft(&paths, "sail-cloth").unwrap();
    assert_eq!(reopened.name, "Sail Cloth");
    assert_eq!(reopened.study, Study::Muted);
    assert_eq!(reopened.variant, Appearance::Light);
    assert_eq!(reopened.accent, accent);
    assert_eq!(reopened.colors(), design.colors());
    let rows = crowbar_actions::appearance::drafts::summaries(&paths).unwrap();
    assert_eq!(rows[0].info.accent, accent);
    assert_eq!(rows[0].result_accent.rgb(), reopened.colors().accent);
    assert_eq!(reopened.samples(), design.samples());
    assert_eq!(reopened.revision(), 1);
    assert_eq!(store.list_themes(), before);
    assert!(store.saved_appearance().unwrap().is_none());
    assert!(!store.appearance_directory().exists());
}

#[test]
fn the_draft_identity_survives_renames_and_only_the_opened_revision_can_be_edited() {
    use crowbar_actions::ErrorKind;

    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let mut design = Draft::blank();
    for invalid in ["", "..", "💛", "Field/Day", "two\nlines", &"x".repeat(81)] {
        design.name = invalid.into();
        assert_eq!(save_draft(&paths, &design).unwrap_err().kind, ErrorKind::InvalidInput);
    }
    design.name = "Nord".into();
    assert_eq!(save_draft(&paths, &design).unwrap_err().kind, ErrorKind::Conflict);
    design.name = "Harbor".into();
    let mut first = save_draft(&paths, &design).unwrap();
    let mut second = open_draft(&paths, "harbor").unwrap();
    assert_eq!(save_draft(&paths, &design).unwrap_err().kind, ErrorKind::Conflict);
    design.name = "Sea Glass".into();
    save_draft(&paths, &design).unwrap();
    first.name = "sea-glass".into();
    assert_eq!(save_draft(&paths, &first).unwrap_err().kind, ErrorKind::Conflict);
    first.name = "Port".into();
    first.study = Study::Vivid;
    let saved = save_draft(&paths, &first).unwrap();
    assert_eq!(saved.id(), Some("harbor"));
    assert_eq!(saved.revision(), 2);
    second.study = Study::Monochrome;
    assert_eq!(save_draft(&paths, &second).unwrap_err().kind, ErrorKind::Conflict);
    assert_eq!(second.name, "Harbor");
    assert_eq!(second.study, Study::Monochrome);
    design.name = "PORT".into();
    assert_eq!(save_draft(&paths, &design).unwrap_err().kind, ErrorKind::Conflict);
    let reopened = open_draft(&paths, "harbor").unwrap();
    assert_eq!(reopened.name, "Port");
    assert_eq!(reopened.study, Study::Vivid);
    assert_eq!(reopened.revision(), 2);
    assert!(open_draft(&paths, "../harbor").is_err());
}

#[cfg(test)]
fn image(path: &std::path::Path, a: [u8; 3], b: [u8; 3]) {
    let mut bitmap = b"BM".to_vec();
    for word in [66_u32, 0, 54, 40, 3, 1] {
        bitmap.extend_from_slice(&word.to_le_bytes());
    }
    bitmap.extend_from_slice(&[1, 0, 24, 0]);
    bitmap.extend_from_slice(&[0; 24]);
    for [r, g, b] in [a, b, a] {
        bitmap.extend_from_slice(&[b, g, r]);
    }
    bitmap.extend_from_slice(&[0; 3]);
    std::fs::write(path, bitmap).unwrap();
}

#[test]
fn the_private_copy_keeps_the_chosen_sample_and_first_wallpaper_after_the_originals_move() {
    use crowbar_actions::appearance::drafts::PictureUse;

    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let source = home.path().join("Sea Glass.bmp");
    let second = home.path().join("Sun.bmp");
    image(&source, [20, 176, 200], [17, 68, 236]);
    image(&second, [231, 176, 109], [0, 0, 0]);
    let mut draft = Draft::blank();
    draft.name = "Harbor".into();
    draft.picture(&source, PictureUse::Study).unwrap();
    assert_eq!(draft.accent.rgb(), 0x14b0c8);
    assert_eq!(draft.samples()[1].rgb(), 0x1144ec);
    draft.accent = draft.samples()[1];
    draft.study = Study::Vivid;
    draft.variant = Appearance::Light;
    draft.picture(&second, PictureUse::Add).unwrap();
    assert_eq!(draft.selected(), Some(1));
    assert_eq!(draft.accent.rgb(), 0x1144ec);
    let mut saved = save_draft(&paths, &draft).unwrap();
    std::fs::remove_file(&source).unwrap();
    std::fs::remove_file(&second).unwrap();
    let reopened = open_draft(&paths, "harbor").unwrap();
    assert_eq!(reopened.pictures().len(), 2);
    assert_eq!(reopened.selected(), Some(1));
    assert_eq!(reopened.pictures()[0].preview(), draft.pictures()[0].preview());
    assert_eq!(reopened.colors(), Study::Vivid.palette(0x1144ec, Appearance::Light));
    assert_eq!(reopened.samples(), draft.samples());
    saved.select(0).unwrap();
    let edited = save_draft(&paths, &saved).unwrap();
    assert_eq!(edited.revision(), 2);
    let mut reopened = open_draft(&paths, "harbor").unwrap();
    assert_eq!(reopened.selected(), Some(0));
    reopened.remove(1).unwrap();
    reopened.remove(0).unwrap();
    assert_eq!(reopened.selected(), None);
    assert_eq!(reopened.colors(), draft.colors());
    save_draft(&paths, &reopened).unwrap();
    assert!(open_draft(&paths, "harbor").unwrap().pictures().is_empty());
    assert!(paths.theme_store().saved_appearance().unwrap().is_none());
}

#[test]
fn a_duplicate_preserves_authored_roles_and_cannot_overwrite_or_apply_its_source() {
    use crowbar_actions::appearance::{apply_theme, save_custom_theme};
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let store = paths.theme_store();
    let wallpaper = home.path().join("Wake.bmp");
    image(&wallpaper, [24, 16, 21], [76, 131, 207]);
    let colors = crowbar_theme::builtin::nord().colors;
    let original = save_custom_theme(&paths, "Estuary", colors.clone(), Appearance::Dark, &[wallpaper], false).unwrap();
    let active = apply_theme(&paths, "estuary", None).unwrap();
    let mut copy = Draft::duplicate(&paths, "estuary").unwrap();
    assert_eq!(copy.name, "Estuary copy");
    assert_eq!(copy.colors(), colors);
    assert_eq!(copy.pictures().len(), 1);
    assert_eq!(copy.accent.rgb(), colors.accent);
    copy.name = "Estuary".into();
    assert!(save_draft(&paths, &copy).is_err());
    copy.name = "Night Port".into();
    copy.variant = Appearance::Light;
    assert_ne!(copy.colors(), colors);
    save_draft(&paths, &copy).unwrap();
    let mut reopened = open_draft(&paths, "night-port").unwrap();
    assert_eq!(reopened.colors(), copy.colors());
    reopened.variant = Appearance::Dark;
    assert_eq!(reopened.colors(), colors);
    let mut reopened = save_draft(&paths, &reopened).unwrap();
    let rows = crowbar_actions::appearance::drafts::summaries(&paths).unwrap();
    assert_eq!(rows[0].result_accent.rgb(), colors.accent);
    reopened.accent = reopened.samples()[1];
    assert_ne!(reopened.colors(), colors);
    save_draft(&paths, &reopened).unwrap();
    assert_eq!(store.get_theme("estuary").unwrap(), original);
    assert_eq!(store.load_active(), active);
    assert!(store.get_theme("night-port").is_none());
}

#[test]
fn unsupported_linked_and_changed_sources_leave_the_last_save_and_the_working_copy_intact() {
    use crowbar_actions::appearance::drafts::PictureUse;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };

    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let path = home.path().join("blue.bmp");
    let link = home.path().join("link.bmp");
    let bad = home.path().join("broken.png");
    let huge = home.path().join("large.png");
    image(&path, [0, 0, 125], [201, 0, 0]);
    symlink(&path, &link).unwrap();
    fs::write(&bad, b"not an image").unwrap();
    fs::File::create(&huge).unwrap().set_len(64 * 1024 * 1024 + 1).unwrap();
    let mut draft = Draft::blank();
    draft.name = "Noon".into();
    draft.picture(&path, PictureUse::Study).unwrap();
    let mut saved = save_draft(&paths, &draft).unwrap();
    for rejected in [
        &link,
        &bad,
        &huge,
        &home.path().join("missing"),
        &home.path().to_owned(),
    ] {
        assert!(saved.picture(rejected, PictureUse::Study).is_err());
        assert_eq!(saved.colors(), draft.colors());
        assert_eq!(saved.pictures()[0].preview(), draft.pictures()[0].preview());
    }
    assert!(saved.picture(&path, PictureUse::Add).is_err());
    image(&path, [21, 166, 88], [23, 47, 235]);
    saved.picture(&path, PictureUse::Study).unwrap();
    image(&path, [23, 47, 235], [0, 0, 0]);
    let error = save_draft(&paths, &saved).unwrap_err();
    assert!(error.to_string().contains("changed"));
    assert_eq!(saved.accent.rgb(), 0x15a658);
    assert_eq!(open_draft(&paths, "noon").unwrap().accent.rgb(), 0x00007d);
    let folder = paths.config_dir().join("theme-drafts/noon");
    let file = folder.join("draft.json");
    let record = fs::read_to_string(&file).unwrap();
    assert!(!record.contains(home.path().to_str().unwrap()));
    assert_eq!(folder.metadata().unwrap().permissions().mode() & 0o077, 0);
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o077, 0);
    let mut data: serde_json::Value = serde_json::from_str(&record).unwrap();
    data["assets"][0]["name"] = serde_json::json!("../blue.bmp");
    fs::write(&file, data.to_string()).unwrap();
    assert!(open_draft(&paths, "noon").is_err());
    fs::write(&file, &record).unwrap();
    fs::write(folder.join("0/blue.bmp"), fs::read(&path).unwrap()).unwrap();
    assert!(open_draft(&paths, "noon").is_err());
}

#[test]
fn a_reopened_draft_keeps_its_reviewed_picture_for_a_copy_after_replacement() {
    use crowbar_actions::appearance::drafts::PictureUse;

    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let file = home.path().join("Dune.bmp");
    image(&file, [230, 150, 48], [99, 40, 0]);
    let mut draft = Draft::blank();
    draft.name = "Gale".into();
    draft.picture(&file, PictureUse::Study).unwrap();
    let mut other = save_draft(&paths, &draft).unwrap();
    let mut working = open_draft(&paths, "gale").unwrap();
    image(&file, [48, 150, 230], [0, 40, 99]);
    other.picture(&file, PictureUse::Study).unwrap();
    save_draft(&paths, &other).unwrap();
    std::fs::remove_file(file).unwrap();
    working.study = Study::Muted;
    assert_eq!(
        save_draft(&paths, &working).unwrap_err().kind,
        crowbar_actions::ErrorKind::Conflict
    );
    working.edit_copy();
    save_draft(&paths, &working).unwrap();
    let copy = open_draft(&paths, "gale-copy").unwrap();
    let newer = open_draft(&paths, "gale").unwrap();
    assert_eq!(copy.pictures()[0].preview(), draft.pictures()[0].preview());
    assert_eq!(copy.study, Study::Muted);
    assert_eq!(newer.pictures()[0].preview(), other.pictures()[0].preview());
    assert_ne!(copy.pictures()[0].preview(), newer.pictures()[0].preview());
    assert_eq!(newer.revision(), 2);
}

#[test]
fn deletion_requires_another_review_when_any_personal_wallpaper_changes() {
    use crowbar_actions::appearance::{delete_reviewed_theme, review_theme_removal, save_custom_theme};

    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let store = paths.theme_store();
    let first = home.path().join("First.bmp");
    let second = home.path().join("Second.bmp");
    image(&first, [1, 2, 3], [4, 5, 6]);
    image(&second, [3, 2, 1], [6, 5, 4]);
    for active in [false, true] {
        let theme = save_custom_theme(
            &paths,
            "Jetty",
            crowbar_theme::builtin::nord().colors,
            Appearance::Dark,
            &[first.clone(), second.clone()],
            active,
        )
        .unwrap();
        let before = store.load_active();
        let path = store
            .resolve_background_path(&theme, Some(&theme.backgrounds[1]))
            .unwrap();
        let review = review_theme_removal(&paths, "jetty").unwrap();
        image(&path, [9, 8, 7], [7, 8, 9]);
        let changed = std::fs::read(&path).unwrap();
        let error = delete_reviewed_theme(&paths, review).unwrap_err();
        assert_eq!(error.kind(), crowbar_actions::ErrorKind::Conflict);
        assert_eq!(store.load_active(), before);
        assert_eq!(std::fs::read(&path).unwrap(), changed);
        assert_eq!(store.get_theme("jetty").unwrap(), theme);
        let review = review_theme_removal(&paths, "jetty").unwrap();
        delete_reviewed_theme(&paths, review).unwrap();
        assert!(store.get_theme("jetty").is_none());
    }
}

#[test]
fn the_original_name_identifies_the_draft_that_still_owns_it() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let mut draft = Draft::blank();
    draft.name = "Sail".into();
    let mut saved = save_draft(&paths, &draft).unwrap();
    saved.name = "Coast".into();
    save_draft(&paths, &saved).unwrap();
    let error = save_draft(&paths, &draft).unwrap_err();
    assert_eq!(error.kind, crowbar_actions::ErrorKind::Conflict);
    assert_eq!(error.message, "Name reserved by “Coast”.");
    assert_eq!(open_draft(&paths, "sail").unwrap().name, "Coast");
}

#[test]
fn a_draft_name_with_consecutive_dots_explains_what_to_remove() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let mut draft = Draft::blank();
    draft.name = "Dusk... calm".into();
    let error = save_draft(&paths, &draft).unwrap_err();
    assert_eq!(error.kind, crowbar_actions::ErrorKind::InvalidInput);
    assert_eq!(error.message, "Remove consecutive dots.");
    draft.name = "Dusk. Calm".into();
    assert_eq!(save_draft(&paths, &draft).unwrap().id(), Some("dusk-calm"));
}

#[test]
fn a_recreated_draft_with_the_same_revision_keeps_its_own_artwork() {
    use crowbar_actions::appearance::drafts::{PictureUse, summaries};
    use std::fs;

    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let file = home.path().join("Dune.bmp");
    let new_draft = |color| {
        image(&file, color, [0, 40, 99]);
        let mut draft = Draft::blank();
        draft.name = "Sail".into();
        draft.picture(&file, PictureUse::Add).unwrap();
        save_draft(&paths, &draft).unwrap()
    };
    let first = new_draft([230, 150, 48]);
    let mut opened = open_draft(&paths, "sail").unwrap();
    let before = summaries(&paths).unwrap().remove(0);
    fs::rename(paths.config_dir().join("theme-drafts/sail"), home.path().join("old")).unwrap();
    let replacement = new_draft([48, 150, 230]);
    let after = summaries(&paths).unwrap().remove(0);
    assert_eq!(before.info, after.info);
    assert_ne!(first.pictures()[0].preview(), replacement.pictures()[0].preview());
    fs::remove_dir_all(home.path().join("old")).unwrap();
    fs::remove_file(file).unwrap();

    for mut draft in [first, opened.clone()] {
        draft.study = Study::Muted;
        assert_eq!(
            save_draft(&paths, &draft).unwrap_err().kind,
            crowbar_actions::ErrorKind::Conflict
        );
    }
    opened.study = Study::Vivid;
    opened.edit_copy();
    save_draft(&paths, &opened).unwrap();
    let copy = open_draft(&paths, "sail-copy").unwrap();
    assert_eq!(copy.pictures()[0].preview(), opened.pictures()[0].preview());
    assert_eq!(copy.study, Study::Vivid);
    let current = open_draft(&paths, "sail").unwrap();
    assert_eq!(current.pictures()[0].preview(), replacement.pictures()[0].preview());
    assert_eq!(current.revision(), 1);
    assert_eq!(current.study, Study::Natural);
}

#[test]
fn a_duplicate_can_be_saved_after_the_personal_source_is_deleted() {
    use crowbar_actions::appearance::{delete_custom_theme, save_custom_theme};

    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let file = home.path().join("Sun.bmp");
    image(&file, [230, 150, 48], [99, 40, 0]);
    let colors = crowbar_theme::builtin::nord().colors;
    save_custom_theme(
        &paths,
        "Port",
        colors.clone(),
        Appearance::Dark,
        std::slice::from_ref(&file),
        false,
    )
    .unwrap();
    let duplicate = Draft::duplicate(&paths, "port").unwrap();
    std::fs::remove_file(file).unwrap();
    delete_custom_theme(&paths, "port").unwrap();
    save_draft(&paths, &duplicate).unwrap();
    let copy = open_draft(&paths, "port-copy").unwrap();
    assert_eq!(copy.colors(), colors);
    assert_eq!(copy.pictures()[0].preview(), duplicate.pictures()[0].preview());
    assert!(paths.theme_store().get_theme("port").is_none());
    assert!(paths.theme_store().saved_appearance().unwrap().is_none());
}

#[test]
fn a_draft_distinguishes_unreadable_missing_and_damaged_manifests() {
    use crowbar_actions::ErrorKind;
    use std::{fs, os::unix::fs::PermissionsExt};

    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let mut draft = Draft::blank();
    draft.name = "Reef".into();
    let error = || open_draft(&paths, "reef").unwrap_err().kind;
    assert_eq!(error(), ErrorKind::Unavailable);
    save_draft(&paths, &draft).unwrap();
    let dir = paths.config_dir().join("theme-drafts/reef");
    let file = dir.join("draft.json");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::File::open(&file).is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied) {
        assert_eq!(error(), ErrorKind::PermissionDenied);
    }
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(open_draft(&paths, "reef").unwrap().name, "Reef");
    fs::write(&file, b"{}").unwrap();
    assert_eq!(error(), ErrorKind::CorruptState);
    fs::write(&file, vec![b' '; 32 * 1024 + 1]).unwrap();
    assert_eq!(error(), ErrorKind::CorruptState);
    fs::remove_dir_all(&dir).unwrap();
    fs::write(dir, b"").unwrap();
    assert_eq!(error(), ErrorKind::IoError);
}

#[test]
fn a_copy_of_a_long_name_keeps_its_own_id_and_can_be_saved_as_suggested() {
    for name in [
        "a".repeat(80),
        format!("{} copy", "b".repeat(59)),
        format!("{}{}", "é".repeat(21), "z".repeat(38)),
    ] {
        let home = tempfile::tempdir().unwrap();
        let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
        let mut draft = Draft::blank();
        draft.name = name.clone();
        let mut copy = save_draft(&paths, &draft).unwrap();
        let original = copy.id().unwrap().to_owned();
        copy.edit_copy();
        assert!(copy.name.ends_with(" copy"));
        let saved = save_draft(&paths, &copy).unwrap();
        assert!(saved.id().unwrap().ends_with("-copy"));
        assert_ne!(saved.id(), Some(original.as_str()));
        assert_eq!(open_draft(&paths, &original).unwrap().name, name);
    }
}

#[test]
fn semantic_colors_and_links_round_trip_as_one_reviewed_design_without_applying_it() {
    use crowbar_actions::appearance::drafts::{ColorChange, save_as_theme, summaries};
    use crowbar_theme::{
        color::Rgb,
        editing::{Link, Role},
    };
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let mut draft = Draft::blank();
    draft.name = "Couplet".into();
    for (role, rgb) in [
        (Role::Accent, 0xffcc66),
        (Role::Hover, 0xffeeb0),
        (Role::Keyword, 0xede8aa),
        (Role::Ansi15, 0xfefedd),
    ] {
        draft
            .change_color(ColorChange::Set {
                role,
                value: Rgb::from_color(rgb),
            })
            .unwrap();
    }
    draft.change_color(ColorChange::Lock { role: Role::Line }).unwrap();
    let dark = draft.colors();
    draft.change_color(ColorChange::Companion {}).unwrap();
    let light = draft.colors();
    assert_ne!(dark, light);
    let saved = save_draft(&paths, &draft).unwrap();
    let mut opened = open_draft(&paths, "couplet").unwrap();
    let row = summaries(&paths).unwrap().pop().unwrap();
    assert!(opened.matches_saved(&row));
    assert_eq!(row.result_accent.rgb(), light.accent);
    assert_eq!(opened.colors(), light);
    assert_eq!(opened.plan, saved.plan);
    assert_eq!(opened.variant, Appearance::Light);
    assert_eq!(opened.plan.link(opened.variant, Role::Line), Link::Locked);
    opened.change_color(ColorChange::Companion {}).unwrap();
    assert_eq!(opened.colors(), dark);
    assert_eq!(opened.plan.link(opened.variant, Role::Hover), Link::Custom);
    let updated = save_draft(&paths, &opened).unwrap();
    save_as_theme(&paths, &updated, "Folio").unwrap();
    let store = paths.theme_store();
    assert_eq!(store.get_theme("folio").unwrap().colors, dark);
    let mut copy = Draft::duplicate(&paths, "folio").unwrap();
    assert_eq!(copy.colors(), dark);
    assert_eq!(copy.plan.link(copy.variant, Role::Keyword), Link::Custom);
    copy.change_color(ColorChange::Relink { role: Role::Keyword }).unwrap();
    assert_eq!(copy.colors().inks().keyword, dark.focus);
    assert_eq!(copy.plan.link(copy.variant, Role::Line), Link::Linked);
    assert_eq!(store.get_theme("folio").unwrap().colors, dark);
    assert!(!store.appearance_directory().exists());
}

#[test]
fn replacing_only_the_link_state_invalidates_both_editor_saves() {
    use crowbar_actions::{
        ErrorKind,
        appearance::drafts::{ColorChange, save_as_theme, summaries},
    };
    use crowbar_theme::editing::Role;
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let mut draft = Draft::blank();
    draft.name = "Palette".into();
    let opened = save_draft(&paths, &draft).unwrap();
    std::fs::rename(
        paths.config_dir().join("theme-drafts/palette"),
        home.path().join("other"),
    )
    .unwrap();
    draft.change_color(ColorChange::Lock { role: Role::Ansi15 }).unwrap();
    let replacement = save_draft(&paths, &draft).unwrap();
    assert_eq!(opened.revision(), replacement.revision());
    assert_eq!(opened.colors(), replacement.colors());
    assert!(!opened.matches_saved(&summaries(&paths).unwrap()[0]));
    assert_eq!(save_draft(&paths, &opened).unwrap_err().kind, ErrorKind::Conflict);
    assert_eq!(
        save_as_theme(&paths, &opened, "Hearth").unwrap_err().kind,
        ErrorKind::Conflict
    );
    assert_eq!(open_draft(&paths, "palette").unwrap().plan, replacement.plan);
    assert!(paths.theme_store().get_theme("hearth").is_none());
}

#[test]
fn a_restored_palette_cannot_mask_changed_artwork_or_a_lock() {
    use crowbar_actions::appearance::drafts::{ColorChange, PictureUse};
    use crowbar_theme::editing::Role;
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let picture = home.path().join("Cove.bmp");
    let mut draft = Draft::blank();
    draft.name = "Cove".into();
    image(&picture, [0, 10, 80], [0, 30, 60]);
    draft.picture(&picture, PictureUse::Add).unwrap();
    assert!(!draft.unchanged());
    let mut saved = save_draft(&paths, &draft).unwrap();
    assert!(saved.unchanged());
    saved.change_color(ColorChange::Lock { role: Role::Comment }).unwrap();
    assert!(!saved.unchanged());
    saved.change_color(ColorChange::Unlock { role: Role::Comment }).unwrap();
    assert!(saved.unchanged());
    saved.remove(0).unwrap();
    image(&picture, [0, 20, 80], [0, 30, 60]);
    saved.picture(&picture, PictureUse::Add).unwrap();
    assert_eq!(saved.colors(), draft.colors());
    assert!(!saved.unchanged());
    assert!(open_draft(&paths, "cove").unwrap().unchanged());
}

#[test]
fn comparing_working_and_saved_tones_never_reopens_artwork_or_edits_either_draft() {
    use crowbar_actions::appearance::drafts::{ColorChange, PictureUse, summaries};
    use crowbar_theme::{color::Rgb, editing::Role};

    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let mut work = Draft::duplicate(&paths, "nullkeel-dark").unwrap();
    work.name = "Breakwater".into();
    work.change_color(ColorChange::Set {
        role: Role::Keyword,
        value: Rgb::from_color(0xcc8844),
    })
    .unwrap();
    work.change_color(ColorChange::Companion {}).unwrap();
    let source = home.path().join("Harbor.bmp");
    image(&source, [12, 104, 238], [34, 88, 145]);
    work.picture(&source, PictureUse::Add).unwrap();
    let mut work = save_draft(&paths, &work).unwrap();
    let rows = summaries(&paths).unwrap();
    let saved = &rows[0];
    assert_eq!(work.saved(), Some(saved));
    assert_eq!(work.variant, Appearance::Light);
    std::fs::remove_dir_all(paths.config_dir().join("theme-drafts")).unwrap();
    for tone in Appearance::ALL {
        let mut expected = work.clone();
        expected.variant = tone;
        assert_eq!(work.colors_for(tone), expected.colors());
        assert_eq!(saved.colors_for(tone), expected.colors());
        assert!(work.unchanged());
    }
    work.change_color(ColorChange::Set {
        role: Role::Ansi15,
        value: Rgb::from_color(0xaeddee),
    })
    .unwrap();
    assert_ne!(work.colors(), saved.colors_for(work.variant));
    assert_eq!(work.saved(), Some(saved));
    assert!(!work.unchanged());
    assert_eq!(saved.info.variant, work.variant);
    assert_eq!(work.revision(), 1);
    assert!(paths.theme_store().saved_appearance().unwrap().is_none());
}

#[test]
fn a_trial_uses_only_the_reviewed_private_tone_and_selected_picture_and_cannot_publish() {
    use crowbar_actions::appearance::{
        self, ThemeTrial,
        drafts::{PictureUse, save_as_theme},
    };
    use std::fs;

    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let mut draft = Draft::blank();
    draft.name = "Low tide".into();
    let first = home.path().join("Morning.bmp");
    let second = home.path().join("Private.bmp");
    image(&first, [191, 160, 100], [120, 120, 40]);
    image(&second, [24, 48, 72], [88, 0, 116]);
    draft.picture(&first, PictureUse::Add).unwrap();
    draft.picture(&second, PictureUse::Add).unwrap();
    let saved = save_draft(&paths, &draft).unwrap();
    let installed = save_as_theme(&paths, &saved, &saved.name).unwrap();
    let before = paths.theme_store().list_themes();
    let review = saved.saved().unwrap().review(Appearance::Light).unwrap();
    let dir = paths.config_dir().join("theme-drafts/low-tide");
    fs::remove_file(dir.join("0").join(saved.pictures()[0].name())).unwrap();
    let trial = ThemeTrial::stage_draft(&paths, &review).unwrap();
    assert_eq!(trial.draft(), Some(&review.choice));
    assert_ne!(trial.design().id, installed.id);
    assert_eq!(trial.design().appearance, Appearance::Light);
    assert_eq!(trial.design().colors, draft.colors_for(Appearance::Light));
    assert_eq!(trial.active(true).colors, crowbar_theme::ThemeColors::studio_neutral());
    let public = serde_json::to_string(&trial.active(false)).unwrap().to_lowercase();
    assert!(!public.contains("private.bmp") && !public.contains("low tide") && !public.contains("low-tide"));
    assert!(!trial.keeps_photo());
    let (info, pixels) = crowbar_theme::wallpaper::decode(trial.pixels().unwrap()).unwrap();
    assert_eq!(trial.wallpaper(), Some(&info));
    assert_eq!(&pixels[..4], &[24, 48, 72, 255]);
    assert_eq!(trial.active(false).background_revision, Some(info.revision));
    assert_eq!(trial.base_revision(), 0);
    assert!(
        trial
            .apply(&paths, false, || panic!("a draft trial must not enter the writer"))
            .is_err()
    );
    assert_eq!(paths.theme_store().list_themes(), before);
    assert!(paths.theme_store().saved_appearance().unwrap().is_none());
    assert!(
        appearance::history(&paths, &Default::default())
            .unwrap()
            .entries
            .is_empty()
    );
    fs::write(dir.join("1").join(saved.pictures()[1].name()), b"changed").unwrap();
    assert!(ThemeTrial::stage_draft(&paths, &review).is_err());
    let (base, _) = appearance::load_for_edit(&paths).unwrap();
    appearance::pin_wallpaper(&paths, &base, &first).unwrap();
    let pinned = ThemeTrial::stage_draft(&paths, &review).unwrap();
    assert!(pinned.keeps_photo());
    assert_eq!(pinned.pixels(), None);
    assert_eq!(pinned.active(false).background, None);
    assert_eq!(pinned.base_revision(), 1);
}

#[test]
fn a_trial_cannot_substitute_a_different_tone_revision_or_recreated_draft() {
    use crowbar_actions::{
        ErrorKind,
        appearance::{ThemeTrial, drafts::PictureUse},
    };

    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let build = |tint| {
        let mut draft = Draft::blank();
        draft.name = "Dune".into();
        let file = home.path().join("Photo.bmp");
        image(&file, tint, [22, 21, 20]);
        draft.picture(&file, PictureUse::Add).unwrap();
        save_draft(&paths, &draft).unwrap()
    };
    let first = build([100, 80, 32]);
    let review = first.saved().unwrap().review(Appearance::WarmPaper).unwrap();
    assert!(ThemeTrial::stage_draft(&paths, &review).is_ok());
    let mut different = review.clone();
    different.choice.variant = "dark".into();
    assert!(ThemeTrial::stage_draft(&paths, &different).is_err());
    save_draft(&paths, &first).unwrap();
    assert_eq!(
        ThemeTrial::stage_draft(&paths, &review).err().unwrap().kind,
        ErrorKind::Conflict
    );
    std::fs::remove_dir_all(paths.config_dir().join("theme-drafts/dune")).unwrap();
    let next = build([32, 80, 100]);
    assert_eq!(first.saved().unwrap().info, next.saved().unwrap().info);
    assert_eq!(
        ThemeTrial::stage_draft(&paths, &review).err().unwrap().kind,
        ErrorKind::Conflict
    );
    assert!(ThemeTrial::stage_draft(&paths, &next.saved().unwrap().review(Appearance::WarmPaper).unwrap()).is_ok());
}

#[test]
fn closing_the_simulator_during_staging_disconnects_before_the_launcher_replies() {
    use crowbar_actions::appearance::connect_draft_trial;
    use std::{
        io::{BufRead, BufReader, Read},
        os::unix::net::UnixListener,
        sync::mpsc,
        time::Duration,
    };
    let home = tempfile::tempdir().unwrap();
    let socket = home.path().join("service");
    let listener = UnixListener::bind(&socket).unwrap();
    let paths =
        AppearancePaths::in_dir(home.path().join("config"), home.path().join("system")).with_launcher_socket(socket);
    let mut work = Draft::blank();
    work.name = "Evening".into();
    let saved = save_draft(&paths, &work).unwrap();
    let row = saved.saved().unwrap();
    let pending = connect_draft_trial(&paths, row, Appearance::Dark).unwrap();
    let (peer, _) = listener.accept().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut stream = BufReader::new(peer);
    let (tx, rx) = mpsc::channel();
    let owner = pending.watch(move |state| tx.send(state).unwrap()).unwrap();
    let mut request = String::new();
    stream.read_line(&mut request).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&request).unwrap()["command"],
        serde_json::json!({
            "action":"preview_draft", "review":row.review(Appearance::Dark).unwrap(), "connected":true
        })
    );
    drop(owner);
    assert_eq!(stream.read(&mut [0]).unwrap(), 0);
    assert!(rx.recv_timeout(Duration::from_secs(3)).unwrap().is_err());
    assert!(paths.theme_store().saved_appearance().unwrap().is_none());
}
