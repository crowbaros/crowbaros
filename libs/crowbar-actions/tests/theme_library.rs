// SPDX-License-Identifier: MIT
#![cfg(test)]

use crowbar_actions::{
    ErrorKind,
    appearance::{
        self, AppearanceChange, AppearancePaths, WallpaperKind,
        library::{
            ColorChange, PictureUse, ThemeOrigin, WorkingTheme, delete_theme, open_theme, reset_theme, restore_theme,
            save_and_apply, save_theme,
        },
    },
};
use crowbar_theme::{
    Appearance, Theme, ThemeStore, builtin,
    color::Rgb,
    editing::{Link, Role, look_alike},
    extract::Study,
};
use proptest::prelude::*;
use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

struct Home {
    dir: tempfile::TempDir,
    paths: AppearancePaths,
}

impl Home {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppearancePaths::in_dir(dir.path().join("config"), dir.path().join("system"));
        Self { dir, paths }
    }

    fn store(&self) -> ThemeStore {
        self.paths.theme_store()
    }

    fn open(&self, id: &str) -> WorkingTheme {
        open_theme(&self.paths, id).unwrap()
    }

    fn save(&self, theme: &WorkingTheme) -> WorkingTheme {
        save_theme(&self.paths, theme).unwrap()
    }

    fn refuse(&self, theme: &WorkingTheme) -> ErrorKind {
        save_theme(&self.paths, theme).unwrap_err().kind
    }

    fn picture(&self, name: &str, a: [u8; 3], b: [u8; 3]) -> PathBuf {
        let path = self.dir.path().join(name);
        image(&path, a, b);
        path
    }

    fn add(&self, theme: &mut WorkingTheme, path: &Path, usage: PictureUse) {
        theme.picture(&self.paths, path, usage).unwrap();
    }

    fn untouched(&self) {
        assert!(!self.store().appearance_directory().exists());
    }
}

fn image(path: &Path, a: [u8; 3], b: [u8; 3]) {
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
    fs::write(path, bitmap).unwrap();
}

fn named(name: &str) -> WorkingTheme {
    let mut theme = WorkingTheme::blank();
    theme.name = name.into();
    theme
}

fn set(role: Role, rgb: u32) -> ColorChange {
    ColorChange::Set {
        role,
        value: Rgb::from_color(rgb),
    }
}

fn apply(home: &Home, id: &str) -> u64 {
    let change = AppearanceChange {
        theme: Some(id.into()),
        ..Default::default()
    };
    appearance::apply(&home.paths, &change).unwrap().appearance.revision
}

fn edits() -> impl Strategy<Value = Vec<(Role, u32)>> {
    proptest::collection::vec((proptest::sample::select(Role::ALL.to_vec()), 0..=0xff_ffff_u32), 0..6)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn an_open_theme_has_the_colors_it_was_saved_with(
        base in proptest::sample::select(vec![None, Some("nullkeel-light"), Some("nord"), Some("high-contrast-dark")]),
        appearance in proptest::sample::select(Appearance::ALL.to_vec()),
        study in proptest::sample::select(Study::ALL.to_vec()),
        accent in proptest::option::of(0..=0xff_ffff_u32),
        first in edits(),
        second in edits(),
    ) {
        let home = Home::new();
        let mut theme = named("Couplet");
        if let Some(id) = base {
            let colors = home.store().get_theme(id).unwrap().colors;
            home.store().save_custom_theme("Base", colors, appearance, &[]).unwrap();
            theme = home.open("base");
        }
        theme.appearance = appearance;
        theme.study = study;
        theme.accent = accent.map_or(theme.accent, Rgb::from_color);
        for round in [first, second] {
            for (role, rgb) in round {
                theme.change_color(set(role, rgb)).unwrap();
            }
            let saved = home.save(&theme);
            prop_assert!(saved.unchanged());
            prop_assert_eq!(saved.colors(), theme.colors());
            theme = home.open(saved.id().unwrap());
            prop_assert!(theme.unchanged());
            prop_assert_eq!(theme.colors(), saved.colors());
            prop_assert_eq!(theme.version(), saved.version());
            prop_assert_eq!(theme.appearance, appearance);
        }
        home.untouched();
    }
}

#[test]
fn a_new_theme_joins_the_library_and_leaves_the_desktop_as_it_is() {
    let home = Home::new();
    let mut design = named("Sail Cloth");
    design.appearance = Appearance::Light;
    design.study = Study::Muted;
    design.accent = design.samples()[2];
    assert_eq!((design.id(), design.version(), design.unchanged()), (None, None, false));
    let saved = home.save(&design);
    assert_eq!(saved.id(), Some("sail-cloth"));
    assert!(saved.unchanged());
    let entry = home.store().library_theme("sail-cloth").unwrap();
    assert_eq!((entry.origin, entry.modified), (ThemeOrigin::Personal, false));
    assert_eq!(entry.theme.name, "Sail Cloth");
    assert_eq!(entry.theme.appearance, Appearance::Light);
    assert_eq!(entry.theme.colors, design.colors());
    assert_eq!(Some(entry.theme.version()), saved.version());
    home.untouched();
}

#[test]
fn a_theme_keeps_its_id_through_renames_and_only_its_opened_version_can_be_saved() {
    let home = Home::new();
    for invalid in ["", "..", "💛", "Field/Day", "two\nlines", &"x".repeat(81)] {
        assert_eq!(home.refuse(&named(invalid)), ErrorKind::InvalidInput, "{invalid:?}");
    }
    let error = save_theme(&home.paths, &named("Dusk... calm")).unwrap_err();
    assert_eq!(error.message, "Remove consecutive dots.");
    assert_eq!(home.refuse(&named("Nord")), ErrorKind::Conflict);
    let mut first = home.save(&named("Harbor"));
    let mut second = home.open("harbor");
    assert_eq!(home.refuse(&named("harbor")), ErrorKind::Conflict);
    home.save(&named("Sea Glass"));
    first.name = "sea glass".into();
    assert_eq!(home.refuse(&first), ErrorKind::Conflict);
    first.name = "Port".into();
    first.study = Study::Vivid;
    let saved = home.save(&first);
    assert_eq!(saved.id(), Some("harbor"));
    assert_ne!(saved.version(), second.version());
    second.study = Study::Monochrome;
    assert_eq!(home.refuse(&second), ErrorKind::Conflict);
    assert_eq!((second.name.as_str(), second.study), ("Harbor", Study::Monochrome));
    assert_eq!(home.refuse(&named("PORT")), ErrorKind::Conflict);
    assert_eq!(home.refuse(&named("Harbor")), ErrorKind::Conflict);
    let reopened = home.open("harbor");
    assert_eq!(reopened.name, "Port");
    assert_eq!(reopened.colors(), first.colors());
    let error = open_theme(&home.paths, "../harbor").unwrap_err();
    assert_eq!(
        (error.kind, error.message.as_str()),
        (ErrorKind::InvalidInput, "Theme not found.")
    );
}

#[test]
fn a_shipped_theme_is_edited_in_place_reset_deleted_and_restored() {
    let home = Home::new();
    let entry = || home.store().library_theme("nord").unwrap();
    let original = entry();
    let mut theme = home.open("nord");
    assert!(theme.unchanged());
    assert_eq!(home.save(&theme).version(), theme.version());
    assert!(!entry().modified);
    theme.change_color(set(Role::Accent, 0xff8800)).unwrap();
    let saved = home.save(&theme);
    assert_eq!(saved.id(), Some("nord"));
    assert_eq!((entry().origin, entry().modified), (ThemeOrigin::Shipped, true));
    assert_eq!(entry().theme.colors.accent, 0xff8800);
    assert_eq!(entry().theme.credits, original.theme.palette_credit().unwrap());

    let version = saved.version().unwrap();
    let stale = original.theme.version();
    for act in [
        reset_theme(&home.paths, "nord", &stale).map(drop),
        delete_theme(&home.paths, "nord", &stale).map(drop),
    ] {
        assert_eq!(act.unwrap_err().kind, ErrorKind::Conflict);
    }
    assert_eq!(reset_theme(&home.paths, "nord", &version).unwrap(), original);
    let error = reset_theme(&home.paths, "nord", &stale).unwrap_err();
    assert_eq!(error.kind, ErrorKind::InvalidInput);
    assert_eq!(home.refuse(&saved.clone()), ErrorKind::Conflict);

    let opened = home.open("nord");
    let deleted = delete_theme(&home.paths, "nord", &stale).unwrap();
    assert_eq!((deleted.hidden, deleted.desktop_theme), (true, None));
    assert!(entry().hidden);
    for error in [
        open_theme(&home.paths, "nord").unwrap_err(),
        save_theme(&home.paths, &opened).unwrap_err(),
        save_theme(&home.paths, &named("Nord")).unwrap_err(),
    ] {
        assert_eq!(error.kind, ErrorKind::Conflict);
        assert!(error.message.contains("Restore it"), "{}", error.message);
    }
    assert!(!restore_theme(&home.paths, "nord").unwrap().hidden);
    assert_eq!(home.open("nord").colors(), original.theme.colors);
    assert!(restore_theme(&home.paths, "nord").is_err());
    home.untouched();
}

#[test]
fn deleting_a_theme_the_desktop_shows_moves_it_to_nullkeel_and_undo_returns_the_look_alone() {
    let home = Home::new();
    let mut theme = named("Jetty");
    theme.appearance = Appearance::Light;
    let saved = home.save(&theme);
    apply(&home, "jetty");
    let deleted = delete_theme(&home.paths, "jetty", &saved.version().unwrap()).unwrap();
    assert_eq!(
        (deleted.hidden, deleted.desktop_theme.as_deref()),
        (false, Some("nullkeel-light"))
    );
    assert!(home.store().library_theme("jetty").is_none());
    assert_eq!(appearance::get(&home.paths).unwrap().theme_id, "nullkeel-light");
    let palette = home.paths.config_dir().join("ghostty.conf");
    let nullkeel = fs::read_to_string(&palette).unwrap();
    let undone = appearance::undo(&home.paths, None).unwrap().appearance;
    assert_eq!((undone.theme_id.as_str(), undone.theme_changed), ("jetty", false));
    assert_ne!(fs::read_to_string(&palette).unwrap(), nullkeel);
    let mut late = saved;
    late.study = Study::Vivid;
    assert_eq!(home.refuse(&late), ErrorKind::Conflict);
}

#[test]
fn saving_changes_the_desktop_only_when_the_theme_is_applied_with_it() {
    let home = Home::new();
    let mut theme = home.open("nord");
    apply(&home, "nord");
    theme.change_color(set(Role::Accent, 0xff8800)).unwrap();
    let mut theme = home.save(&theme);
    let shown = appearance::get(&home.paths).unwrap();
    assert!(shown.theme_changed && shown.accent != Rgb::from_color(0xff8800));
    theme.change_color(set(Role::Accent, 0x00cc66)).unwrap();
    let (theme, applied) = save_and_apply(&home.paths, &theme, Some(shown.revision)).unwrap();
    let applied = applied.unwrap().appearance;
    assert_eq!((applied.revision, applied.theme_changed), (shown.revision + 1, false));
    assert_eq!(applied.accent.rgb(), 0x00cc66);
    let (_, again) = save_and_apply(&home.paths, &theme, None).unwrap();
    assert!(!again.unwrap().changed);

    let mut newer = theme.clone();
    newer.change_color(set(Role::Accent, 0x88bbff)).unwrap();
    let (saved, refused) = save_and_apply(&home.paths, &newer, Some(shown.revision)).unwrap();
    assert_eq!(refused.unwrap_err().kind, ErrorKind::Conflict);
    assert!(saved.unchanged());
    assert_eq!(home.open("nord").colors().accent, 0x88bbff);
    assert_eq!(appearance::get(&home.paths).unwrap().accent.rgb(), 0x00cc66);
    let mut stale = theme;
    stale.name = "Fjord".into();
    assert_eq!(
        save_and_apply(&home.paths, &stale, None).err().unwrap().kind,
        ErrorKind::Conflict
    );
    let (saved, applied) = save_and_apply(&home.paths, &saved, None).unwrap();
    assert_eq!(applied.unwrap().appearance.accent.rgb(), 0x88bbff);
    assert_eq!(saved.id(), Some("nord"));
}

#[test]
fn applying_shows_the_picture_put_first_and_keeps_a_pinned_one() {
    let home = Home::new();
    let first = home.picture("Morning.bmp", [191, 160, 100], [120, 120, 40]);
    let second = home.picture("Evening.bmp", [24, 48, 72], [88, 0, 116]);
    let mut theme = named("Low tide");
    home.add(&mut theme, &first, PictureUse::Add);
    let (mut theme, applied) = save_and_apply(&home.paths, &theme, None).unwrap();
    let shown = applied.unwrap().appearance;
    assert_eq!(shown.selected_background.as_deref(), Some("morning.bmp"));
    home.add(&mut theme, &second, PictureUse::Add);
    let (mut theme, applied) = save_and_apply(&home.paths, &theme, None).unwrap();
    assert_eq!(
        applied.unwrap().appearance.selected_background.as_deref(),
        Some("evening.bmp")
    );
    let (revision, _) = appearance::load_for_edit(&home.paths).unwrap();
    appearance::set_personal_wallpaper(&home.paths, &revision, 1, 1, &[7; 4]).unwrap();
    theme.select(1).unwrap();
    let (theme, applied) = save_and_apply(&home.paths, &theme, None).unwrap();
    let shown = applied.unwrap().appearance;
    assert_eq!(shown.wallpaper_origin, WallpaperKind::Personal);
    assert_eq!(
        home.store().get_theme(theme.id().unwrap()).unwrap().backgrounds,
        ["morning.bmp", "evening.bmp"]
    );
}

#[test]
fn new_pictures_in_the_applied_theme_reach_the_desktop_when_it_is_applied_again() {
    for (id, applied_first, picture) in [
        (None, true, "Shore.bmp"),
        (Some("nullkeel-dark"), true, "Shore.bmp"),
        (Some("nullkeel-dark"), false, "Shore.bmp"),
        (Some("nullkeel-dark"), true, "signal-feather.png"),
    ] {
        let home = Home::new();
        let mut theme = id.map_or_else(|| home.save(&named("Shore")), |id| home.open(id));
        let id = theme.id().unwrap().to_owned();
        if applied_first {
            apply(&home, &id);
        }
        while !theme.pictures().is_empty() {
            theme.remove(0).unwrap();
        }
        let source = home.picture(picture, [20, 176, 200], [17, 68, 236]);
        home.add(&mut theme, &source, PictureUse::Add);
        home.save(&theme);
        apply(&home, &id);
        let shown = appearance::get(&home.paths).unwrap();
        let listed = home.store().get_theme(&id).unwrap().backgrounds;
        assert_eq!(shown.selected_background, listed.first().cloned(), "{id} {picture}");
        assert_eq!(shown.wallpaper_origin, WallpaperKind::Bundled, "{id} {picture}");
        assert!(!shown.theme_changed);
    }
}

#[test]
fn a_saved_theme_keeps_the_chosen_colors_and_pictures_after_their_files_move() {
    let home = Home::new();
    let source = home.picture("Sea Glass.bmp", [20, 176, 200], [17, 68, 236]);
    let second = home.picture("Sun.bmp", [231, 176, 109], [0, 0, 0]);
    let mut theme = named("Harbor");
    home.add(&mut theme, &source, PictureUse::Study);
    assert_eq!(theme.accent.rgb(), 0x1144ec);
    assert_eq!(theme.samples()[1].rgb(), 0x14b0c8);
    theme.accent = theme.samples()[1];
    theme.study = Study::Vivid;
    theme.appearance = Appearance::Light;
    home.add(&mut theme, &second, PictureUse::Add);
    assert_eq!(theme.selected(), Some(1));
    assert_eq!(theme.accent.rgb(), 0x14b0c8);
    home.save(&theme);
    fs::remove_file(&source).unwrap();
    fs::remove_file(&second).unwrap();
    let mut reopened = home.open("harbor");
    assert_eq!(reopened.colors(), Study::Vivid.palette(0x14b0c8, Appearance::Light));
    let listed = |theme: &WorkingTheme| theme.pictures().iter().map(|p| p.name().to_owned()).collect::<Vec<_>>();
    assert_eq!(listed(&reopened), ["sun.bmp", "sea-glass.bmp"]);
    assert_eq!(reopened.pictures()[1].preview(), theme.pictures()[0].preview());
    reopened.select(1).unwrap();
    assert!(!reopened.unchanged());
    let mut edited = home.save(&reopened);
    assert_eq!(listed(&edited), ["sea-glass.bmp", "sun.bmp"]);
    edited.remove(1).unwrap();
    edited.remove(0).unwrap();
    assert_eq!(edited.selected(), None);
    assert_eq!(edited.colors(), theme.colors());
    home.save(&edited);
    assert!(home.open("harbor").pictures().is_empty());
    home.untouched();
}

#[test]
fn unsupported_linked_and_changed_pictures_leave_the_library_and_the_working_theme_intact() {
    let home = Home::new();
    let path = home.picture("blue.bmp", [0, 0, 125], [201, 0, 0]);
    let link = home.dir.path().join("link.bmp");
    let bad = home.dir.path().join("broken.png");
    let huge = home.dir.path().join("large.png");
    symlink(&path, &link).unwrap();
    fs::write(&bad, b"not an image").unwrap();
    fs::File::create(&huge).unwrap().set_len(64 * 1024 * 1024 + 1).unwrap();
    let mut theme = named("Noon");
    home.add(&mut theme, &path, PictureUse::Study);
    let mut saved = home.save(&theme);
    for rejected in [
        &link,
        &bad,
        &huge,
        &home.dir.path().join("missing"),
        &home.dir.path().to_owned(),
        &PathBuf::from("blue.bmp"),
    ] {
        assert!(saved.picture(&home.paths, rejected, PictureUse::Study).is_err());
        assert!(saved.unchanged());
    }
    assert!(saved.picture(&home.paths, &path, PictureUse::Add).is_err());
    image(&path, [21, 166, 88], [23, 47, 235]);
    home.add(&mut saved, &path, PictureUse::Study);
    image(&path, [23, 47, 235], [0, 0, 0]);
    let error = save_theme(&home.paths, &saved).unwrap_err();
    assert_eq!(error.message, "A picture changed. Choose it again before saving.");
    assert_eq!(saved.accent.rgb(), 0x172feb);
    let kept = home.open("noon");
    assert_eq!(kept.accent.rgb(), theme.colors().accent);
    assert_eq!(kept.pictures()[0].preview(), theme.pictures()[0].preview());
}

#[test]
fn a_copy_keeps_the_colors_credit_and_pictures_it_was_made_from() {
    let home = Home::new();
    let file = home.picture("Wake.bmp", [24, 16, 21], [76, 131, 207]);
    let colors = builtin::nord().colors;
    let theme = home
        .store()
        .save_custom_theme("Estuary", colors.clone(), Appearance::Dark, std::slice::from_ref(&file))
        .unwrap();
    fs::remove_file(file).unwrap();
    apply(&home, "estuary");
    let before = appearance::get(&home.paths).unwrap();
    let source = home.open("estuary");
    let mut copy = source.duplicate();
    assert_eq!((copy.name.as_str(), copy.id()), ("Estuary copy", None));
    copy.name = "Estuary".into();
    assert_eq!(home.refuse(&copy), ErrorKind::Conflict);
    copy.name = "Night Port".into();
    copy.appearance = Appearance::Light;
    assert_ne!(copy.colors(), colors);
    copy.appearance = Appearance::Dark;
    assert_eq!(copy.colors(), colors);
    assert_eq!(home.store().get_theme("estuary"), Some(theme.clone()));
    assert_eq!(appearance::get(&home.paths).unwrap(), before);
    delete_theme(&home.paths, "estuary", &theme.version()).unwrap();
    let saved = home.save(&copy);
    assert_eq!(saved.colors(), colors);
    assert_eq!(
        home.open("night-port").pictures()[0].preview(),
        source.pictures()[0].preview()
    );

    let nord = home.open("nord").duplicate();
    home.save(&nord);
    let credit = home.store().get_theme("nord").unwrap().palette_credit().unwrap();
    assert!(credit.is_some());
    assert_eq!(home.store().get_theme("nord-copy").unwrap().credits, credit);
}

#[test]
fn an_open_theme_keeps_its_pictures_for_a_copy_after_it_changed_elsewhere() {
    let home = Home::new();
    let file = home.picture("Dune.bmp", [230, 150, 48], [99, 40, 0]);
    let mut theme = named("Gale");
    home.add(&mut theme, &file, PictureUse::Study);
    let mut other = home.save(&theme);
    let mut working = home.open("gale");
    image(&file, [48, 150, 230], [0, 40, 99]);
    home.add(&mut other, &file, PictureUse::Study);
    home.save(&other);
    fs::remove_file(file).unwrap();
    working.study = Study::Muted;
    assert_eq!(home.refuse(&working), ErrorKind::Conflict);
    let copy = home.save(&working.duplicate());
    assert_eq!(copy.id(), Some("gale-copy"));
    let newer = home.open("gale");
    assert_eq!(
        home.open("gale-copy").pictures()[0].preview(),
        theme.pictures()[0].preview()
    );
    assert_eq!(newer.pictures()[0].preview(), other.pictures()[0].preview());
    assert_ne!(copy.colors(), newer.colors());
}

#[test]
fn a_copy_of_a_long_name_keeps_its_own_id_and_can_be_saved_as_suggested() {
    for name in [
        "a".repeat(64),
        format!("{} copy", "b".repeat(59)),
        format!("{}{}", "é".repeat(21), "z".repeat(38)),
    ] {
        let home = Home::new();
        let original = home.save(&named(&name));
        for (copy, ending) in [(original.duplicate(), "-copy"), (original.counterpart(), "-light")] {
            let saved = home.save(&copy);
            assert!(saved.id().unwrap().ends_with(ending), "{name}");
            assert_ne!(saved.id(), original.id());
        }
        assert_eq!(home.open(original.id().unwrap()).name, name);
    }
}

#[test]
fn a_counterpart_is_a_new_readable_theme_in_the_opposite_tone() {
    let home = Home::new();
    let file = home.picture("Harbor.bmp", [12, 104, 238], [34, 88, 145]);
    let mut theme = home.open("nord");
    theme.change_color(set(Role::Keyword, 0xcc8844)).unwrap();
    home.add(&mut theme, &file, PictureUse::Add);
    let partner = theme.counterpart();
    assert_eq!((partner.id(), partner.name.as_str()), (None, "Nord Light"));
    assert_eq!(partner.appearance, Appearance::Light);
    assert_eq!(partner.pictures().len(), theme.pictures().len());
    let saved = home.save(&partner);
    let listed: Theme = home.store().get_theme(saved.id().unwrap()).unwrap();
    assert_eq!(listed.appearance, Appearance::Light);
    assert_eq!(
        listed.credits,
        home.store().get_theme("nord").unwrap().palette_credit().unwrap()
    );
    assert_eq!(saved.contrast().failing, 0);
}

#[test]
fn relinked_roles_and_returned_pictures_show_whether_anything_is_left_to_save() {
    let home = Home::new();
    let picture = home.picture("Cove.bmp", [0, 10, 80], [0, 30, 60]);
    let mut theme = named("Cove");
    home.add(&mut theme, &picture, PictureUse::Add);
    assert!(!theme.unchanged());
    let mut saved = home.save(&theme);
    let keyword = Rgb::from_color(Role::Keyword.rgb(&saved.colors()));
    saved.change_color(set(Role::Keyword, 0x88ccee)).unwrap();
    assert!(!saved.unchanged());
    assert_eq!(saved.roles()[&Role::Keyword].link, Link::Custom);
    saved.change_color(ColorChange::Relink { role: Role::Keyword }).unwrap();
    assert_eq!(saved.roles()[&Role::Keyword].value, keyword);
    assert!(saved.unchanged());
    saved.remove(0).unwrap();
    assert!(!saved.unchanged());
    image(&picture, [0, 20, 80], [0, 30, 60]);
    home.add(&mut saved, &picture, PictureUse::Add);
    assert_eq!(saved.pictures()[0].name(), "cove-2.bmp");
    assert!(!saved.unchanged());
    assert!(home.open("cove").unchanged());
}

#[test]
fn a_new_picture_never_passes_for_the_one_the_desktop_shows() {
    let home = Home::new();
    let shown = home.picture("a.bmp", [230, 150, 48], [99, 40, 0]);
    let other = home.picture("b.bmp", [20, 90, 160], [4, 12, 40]);
    let changed = || appearance::get(&home.paths).unwrap().theme_changed;
    let mut cove = named("Cove");
    home.add(&mut cove, &shown, PictureUse::Study);
    let mut cove = home.save(&cove);
    apply(&home, "cove");
    home.add(&mut cove, &other, PictureUse::Add);
    cove.remove(0).unwrap();
    cove = home.save(&cove);
    image(&shown, [8, 200, 90], [0, 70, 30]);
    home.add(&mut cove, &shown, PictureUse::Add);
    let index = cove
        .pictures()
        .iter()
        .position(|picture| picture.name() == "b.bmp")
        .unwrap();
    cove.remove(index).unwrap();
    cove = home.save(&cove);
    assert_eq!(cove.pictures()[0].name(), "a-2.bmp");
    assert!(changed());
    apply(&home, "cove");
    assert!(!changed());

    apply(&home, "nord");
    cove = home.open("cove");
    cove.remove(0).unwrap();
    cove = home.save(&cove);
    let again = home.dir.path().join("a-2.bmp");
    image(&again, [120, 10, 200], [40, 0, 70]);
    home.add(&mut cove, &again, PictureUse::Add);
    home.save(&cove);
    appearance::undo(&home.paths, None).unwrap();
    assert_eq!(appearance::get(&home.paths).unwrap().theme_id, "cove");
    assert!(changed());
}

#[test]
fn going_back_past_a_save_brings_every_picture_back_and_saves_over_the_latest_version() {
    let home = Home::new();
    let file = home.picture("sea.bmp", [230, 150, 48], [99, 40, 0]);
    let mut theme = named("Bay");
    home.add(&mut theme, &file, PictureUse::Study);
    let first = home.save(&theme);
    let mut second = first.clone();
    second.remove(0).unwrap();
    second = home.save(&second);
    image(&file, [20, 90, 160], [4, 12, 40]);
    home.add(&mut second, &file, PictureUse::Add);
    second.name = "Cove".into();
    second = home.save(&second);
    assert_ne!(second.pictures()[0].name(), first.pictures()[0].name());
    let back = second.returned_to(&first);
    assert!(!back.unchanged());
    assert_eq!(back.version(), second.version());
    let saved = home.save(&back);
    assert_eq!((saved.id(), saved.name.as_str()), (Some("bay"), "Bay"));
    assert_eq!(home.open("bay").pictures()[0].preview(), first.pictures()[0].preview());
}

#[test]
fn a_study_gives_the_same_palette_in_an_open_theme_and_from_the_command() {
    use crowbar_actions::appearance::library::{ThemeEditArgs, edit};

    let home = Home::new();
    for (index, study) in Study::ALL.into_iter().enumerate() {
        for changed in [false, true] {
            let mut saved = named(&format!("Fjord {index} {changed}"));
            saved.study = Study::Vivid;
            let id = home.save(&saved).id().unwrap().to_owned();
            let mut open = home.open(&id);
            assert_eq!(open.mood(), None);
            if changed {
                open.change_color(set(Role::Accent, 0xcc7722)).unwrap();
                open.change_color(set(Role::Ansi4, 0x3377cc)).unwrap();
                home.save(&open);
            }
            open = home.open(&id);
            let mut working = open.clone();
            working.restudy(study);
            assert_eq!(working.mood(), Some(study));
            assert_ne!(working.colors(), open.colors(), "{study:?}");
            let args: ThemeEditArgs = serde_json::from_value(serde_json::json!({
                "id": id, "expected_version": open.version(), "study": study
            }))
            .unwrap();
            edit(&home.paths, &args).unwrap();
            assert_eq!(home.open(&id).colors(), working.colors(), "{study:?}");
        }
    }
}

#[test]
fn every_shipped_theme_reads_well_in_every_tone_and_mood_and_offers_accents_that_differ() {
    let dir = tempfile::tempdir().unwrap();
    let system = Path::new(env!("CARGO_MANIFEST_DIR")).join("../crowbar-theme");
    let library = AppearancePaths::in_dir(dir.path().join("config"), system)
        .theme_store()
        .library();
    assert!(library.len() > 40);
    for entry in library {
        for tone in Appearance::ALL {
            for study in Study::ALL {
                let mut open = WorkingTheme::colors_of(&entry.theme);
                open.appearance = tone;
                open.restudy(study);
                let report = open.contrast();
                assert_eq!(report.failing, 0, "{} {tone:?} {study:?} {report:?}", entry.theme.id);
                let accents = open.accents();
                for (index, (sample, shown)) in accents.iter().enumerate() {
                    let mut trial = open.clone();
                    trial.choose_accent(*sample);
                    assert_eq!(trial.colors().accent, shown.rgb(), "{}", entry.theme.id);
                    let others = &accents[..index];
                    assert!(!others.iter().any(|(_, other)| look_alike(other.rgb(), shown.rgb())));
                }
                let present = open.colors().accent;
                assert!(
                    accents.iter().any(|(_, shown)| shown.rgb() == present),
                    "{}",
                    entry.theme.id
                );
            }
        }
    }
}

#[test]
fn an_accent_recolors_a_derived_palette_and_leaves_the_rest_of_a_finished_one() {
    let home = Home::new();
    let accent = Rgb::from_color(0xcc7722);
    let mut nord = home.open("nord");
    let before = nord.colors();
    nord.choose_accent(accent);
    let after = nord.colors();
    assert_eq!((nord.mood(), nord.accent_sample()), (None, accent));
    assert_eq!(after.accent, accent.rgb());
    for role in [Role::Canvas, Role::Surface, Role::Text, Role::Danger, Role::Ansi4] {
        assert_eq!(role.rgb(&after), role.rgb(&before), "{role}");
    }
    nord.restudy(Study::Muted);
    assert_eq!(
        nord.colors().canvas,
        Study::Muted.palette(accent.rgb(), nord.appearance).canvas
    );
    nord.change_color(set(Role::Accent, 0x118855)).unwrap();
    let green = Rgb::from_color(0x3366aa);
    nord.choose_accent(green);
    assert_eq!(nord.link(Role::Accent), Link::Linked);
    assert_eq!(
        nord.colors().canvas,
        Study::Muted.palette(green.rgb(), nord.appearance).canvas
    );
}

#[test]
fn a_wallpaper_gives_its_colors_and_stays_where_it_is() {
    let home = Home::new();
    let mut theme = named("Gale");
    assert_eq!(theme.use_picture_colors().unwrap_err().message, "Add a picture first.");
    for (name, a, b) in [
        ("dune.bmp", [230, 150, 48], [99, 40, 0]),
        ("sea.bmp", [20, 90, 160], [4, 12, 40]),
    ] {
        let file = home.picture(name, a, b);
        home.add(&mut theme, &file, PictureUse::Add);
    }
    home.save(&theme);
    let mut theme = home.open("gale");
    let before = theme.colors();
    theme.select(1).unwrap();
    assert_eq!(theme.pictures()[1].name(), "dune.bmp");
    theme.use_picture_colors().unwrap();
    assert_eq!(theme.samples()[0], Rgb::from_rgb(230, 150, 48));
    assert_eq!(theme.accent_sample(), theme.samples()[0]);
    assert_ne!(theme.colors(), before);
    assert_eq!(theme.selected(), Some(1));
    assert_eq!(theme.pictures().len(), 2);
}
