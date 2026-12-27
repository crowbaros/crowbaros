// SPDX-License-Identifier: MIT
#![cfg(test)]

use crowbar_actions::{
    ErrorKind,
    appearance::{
        self, AppearanceChange, AppearancePaths, WallpaperChange, WallpaperKind,
        library::{
            ColorChange, OnDesktop, Picture, PictureUse, ThemeEditArgs, ThemeOrigin, WorkingTheme, delete_theme,
            edit as edit_theme, open_theme, reset_theme, restore_theme, save_and_apply, save_theme,
        },
    },
};
use crowbar_theme::{
    Appearance, Theme, ThemeColors, ThemeStore, builtin,
    color::Rgb,
    editing::{Link, Role, look_alike},
    extract::Study,
    wallpaper::{Dim, Fit, Plain, SetupEdits, Source},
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
        study in proptest::option::of(proptest::sample::select(Study::ALL.to_vec())),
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
        theme.set_tone(appearance);
        if let Some(study) = study {
            theme.restudy(study);
        }
        if let Some(accent) = accent {
            theme.choose_accent(Rgb::from_color(accent));
        }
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
            prop_assert_eq!(theme.appearance(), appearance);
        }
        home.untouched();
    }
}

#[test]
fn a_new_theme_joins_the_library_and_leaves_the_desktop_as_it_is() {
    let home = Home::new();
    let mut design = named("Sail Cloth");
    design.set_tone(Appearance::Light);
    design.restudy(Study::Muted);
    design.choose_accent(design.samples()[2]);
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
    first.restudy(Study::Vivid);
    let saved = home.save(&first);
    assert_eq!(saved.id(), Some("harbor"));
    assert_ne!(saved.version(), second.version());
    second.restudy(Study::Monochrome);
    assert_eq!(home.refuse(&second), ErrorKind::Conflict);
    assert_eq!(
        (second.name.as_str(), second.mood()),
        ("Harbor", Some(Study::Monochrome))
    );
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
    theme.set_tone(Appearance::Light);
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
    late.restudy(Study::Vivid);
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
    appearance::set_personal_wallpaper(&home.paths, &revision, (1, 1), 1, 1, &[7; 4]).unwrap();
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
    assert_eq!(theme.accent_sample().rgb(), 0x1144ec);
    assert_eq!(theme.samples()[1].rgb(), 0x14b0c8);
    theme.choose_accent(theme.samples()[1]);
    theme.restudy(Study::Vivid);
    theme.set_tone(Appearance::Light);
    home.add(&mut theme, &second, PictureUse::Add);
    assert_eq!(theme.selected(), Some(1));
    assert_eq!(theme.accent_sample().rgb(), 0x14b0c8);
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
    assert_eq!(saved.accent_sample().rgb(), 0x172feb);
    let kept = home.open("noon");
    assert_eq!(kept.accent_sample().rgb(), theme.colors().accent);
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
    let mut other = copy.clone();
    other.set_tone(Appearance::Light);
    assert_ne!(other.colors(), colors);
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
    working.restudy(Study::Muted);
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
fn a_theme_made_from_another_takes_its_wallpaper_and_leaves_a_plain_one_until_one_is_chosen() {
    let home = Home::new();
    let mut theme = named("Bay");
    for (name, color) in [("a.bmp", 40), ("b.bmp", 120)] {
        home.add(
            &mut theme,
            &home.picture(name, [color; 3], [color, 0, 0]),
            PictureUse::Add,
        );
    }
    home.save(&theme);
    apply(&home, "bay");
    let choose = |wallpaper| {
        let change = AppearanceChange {
            wallpaper: Some(wallpaper),
            ..Default::default()
        };
        appearance::apply(&home.paths, &change).unwrap();
        home.store().display_appearance().unwrap()
    };
    assert_eq!(home.store().get_theme("bay").unwrap().backgrounds, ["b.bmp", "a.bmp"]);
    let picture = choose(WallpaperChange::Background("a.bmp".into()));
    let opened = home.open("bay");
    let plain = choose(WallpaperChange::Plain(Plain::Gradient));
    for make in [WorkingTheme::duplicate, WorkingTheme::counterpart] {
        let mut made = make(&opened);
        assert_eq!(made.wallpaper(), Some("a.bmp"));
        let saved = home.save(&made);
        assert_eq!(saved.pictures()[0].name(), "a.bmp");
        made.follow_wallpaper(&plain);
        assert!(made.wallpaper().is_none() && made.leaves_wallpaper(&plain));
        made.follow_wallpaper(&picture);
        assert_eq!(made.selected(), Some(0));
        made.follow_wallpaper(&plain);
        assert_eq!(made.selected(), None);
        made.select(1).unwrap();
        for desktop in [&plain, &picture, &plain] {
            made.follow_wallpaper(desktop);
            assert_eq!(made.selected(), Some(1));
        }
        let mut made = make(&opened);
        made.select(0).unwrap();
        made.follow_wallpaper(&plain);
        made.select(1).unwrap();
        made.follow_wallpaper(&plain);
        assert_eq!(made.selected(), Some(1), "it was chosen over the plain one");
    }
    choose(WallpaperChange::Background("a.bmp".into()));
    let mut copy = opened.duplicate();
    copy.name = "Bay".into();
    delete_theme(&home.paths, "bay", &opened.version().unwrap()).unwrap();
    let mut saved = home.save(&copy);
    assert_ne!(saved.wallpaper(), Some("a.bmp"), "the desktop used that name");
    let plain = choose(WallpaperChange::Plain(Plain::Solid));
    saved.follow_wallpaper(&plain);
    assert_eq!(saved.selected(), None);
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
    assert_eq!(partner.appearance(), Appearance::Light);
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
fn a_new_picture_never_takes_the_name_of_one_the_desktop_shows_with_another_theme() {
    let home = Home::new();
    let file = home.picture("a.bmp", [230, 150, 48], [99, 40, 0]);
    let mut cove = named("Cove");
    home.add(&mut cove, &file, PictureUse::Add);
    let mut cove = home.save(&cove);
    let choose = |wallpaper| AppearanceChange {
        theme: Some("nord".into()),
        wallpaper: Some(wallpaper),
        ..Default::default()
    };
    let shown = WallpaperChange::Picture("cove/a.bmp".parse().unwrap());
    for wallpaper in [shown, WallpaperChange::Plain(Plain::Solid)] {
        appearance::apply(&home.paths, &choose(wallpaper)).unwrap();
        cove.remove(0).unwrap();
        home.save(&cove);
        cove = home.open("cove");
        home.add(&mut cove, &file, PictureUse::Add);
        assert_eq!(cove.pictures()[0].name(), "a-2.bmp");
        cove = home.save(&cove);
    }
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
    let home = Home::new();
    for (index, study) in Study::ALL.into_iter().enumerate() {
        for changed in [false, true] {
            let mut saved = named(&format!("Fjord {index} {changed}"));
            saved.restudy(Study::Vivid);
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
            edit_theme(&home.paths, &args).unwrap();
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
                open.set_tone(tone);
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

#[derive(Clone, Copy, Debug)]
enum Fresh {
    Mood(Study),
    Tone,
    Accent(u32),
    Picture,
}

fn fresh() -> impl Strategy<Value = Fresh> {
    prop_oneof![
        proptest::sample::select(Study::ALL.to_vec()).prop_map(Fresh::Mood),
        Just(Fresh::Tone),
        (0..=0xff_ffff_u32).prop_map(Fresh::Accent),
        Just(Fresh::Picture),
    ]
}

fn random_palette(inks: [u32; 32], tone: Appearance) -> ThemeColors {
    let mut colors = Study::Natural.palette(inks[0], tone);
    let [
        canvas,
        surface,
        elevated,
        text,
        muted,
        line,
        accent,
        on_accent,
        focus,
        danger,
        warning,
        success,
        ansi @ ..,
    ] = inks;
    (colors.canvas, colors.surface, colors.surface_elevated) = (canvas, surface, elevated);
    (colors.text, colors.muted, colors.line) = (text, muted, line);
    (colors.accent, colors.on_accent, colors.focus) = (accent, on_accent, focus);
    (colors.danger, colors.warning, colors.success) = (danger, warning, success);
    colors.ansi.copy_from_slice(&ansi[..16]);
    colors
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn a_mood_tone_accent_or_picture_replaces_the_whole_palette_in_an_open_theme_and_from_the_command(
        shipped in proptest::option::weighted(0.7, any::<proptest::sample::Index>()),
        inks in proptest::array::uniform32(0..=0xff_ffff_u32),
        tone in proptest::sample::select(Appearance::ALL.to_vec()),
        saved in edits(),
        unsaved in edits(),
        repaired in any::<bool>(),
        act in fresh(),
    ) {
        let home = Home::new();
        let (tone, colors) = match shipped {
            Some(index) => {
                let theme = index.get(&builtin::builtin_themes()).clone();
                (theme.appearance, theme.colors)
            }
            None => (tone, random_palette(inks, tone)),
        };
        home.store().save_custom_theme("Bay", colors, tone, &[]).unwrap();
        let mut theme = home.open("bay");
        let picture = home.picture("sea.bmp", [20, 90, 160], [4, 12, 40]);
        home.add(&mut theme, &picture, PictureUse::Add);
        let edit = |theme: &mut WorkingTheme, edits: Vec<(Role, u32)>| {
            for (role, rgb) in edits {
                theme.change_color(set(role, rgb)).unwrap();
            }
        };
        edit(&mut theme, saved);
        home.save(&theme);
        theme = home.open("bay");
        edit(&mut theme, unsaved);
        if repaired {
            let _ = theme.change_color(ColorChange::Correct {});
        }
        let before = theme.clone();
        let accent = theme.accent_sample().rgb();
        let mut args = serde_json::json!({});
        let expected = match act {
            Fresh::Mood(study) => {
                theme.restudy(study);
                args["study"] = serde_json::json!(study);
                study.palette(accent, tone)
            }
            Fresh::Tone => {
                theme.set_tone(tone.opposite());
                args["appearance"] = serde_json::json!(tone.opposite());
                Study::Natural.palette(accent, tone.opposite())
            }
            Fresh::Accent(accent) => {
                theme.choose_accent(Rgb::from_color(accent));
                args["accent"] = serde_json::json!(Rgb::from_color(accent));
                Study::Natural.palette(accent, tone)
            }
            Fresh::Picture => {
                theme.use_picture_colors().unwrap();
                args["image"] = serde_json::json!(home.picture("same.bmp", [20, 90, 160], [4, 12, 40]));
                Study::Natural.palette(theme.samples()[0].rgb(), tone)
            }
        };
        prop_assert_eq!(theme.colors(), expected.clone());
        prop_assert!(Role::ALL.iter().all(|&role| theme.link(role) == Link::Linked));
        prop_assert_eq!(theme.contrast().failing, 0);
        prop_assert_eq!(theme.returned_to(&before).colors(), before.colors());

        let opened = home.save(&before);
        args["id"] = "bay".into();
        args["expected_version"] = opened.version().into();
        let args: ThemeEditArgs = serde_json::from_value(args).unwrap();
        edit_theme(&home.paths, &args).unwrap();
        prop_assert_eq!(home.open("bay").colors(), expected);
    }
}

#[test]
fn setting_the_accent_role_keeps_the_rest_of_a_finished_palette() {
    let home = Home::new();
    let mut nord = home.open("nord");
    let before = nord.colors();
    nord.change_color(set(Role::Accent, 0xcc7722)).unwrap();
    let after = nord.colors();
    assert_eq!((nord.mood(), nord.accent_sample().rgb()), (None, 0xcc7722));
    for role in [Role::Canvas, Role::Surface, Role::Text, Role::Danger, Role::Ansi4] {
        assert_eq!(role.rgb(&after), role.rgb(&before), "{role}");
    }
}

#[derive(Clone, Copy, Debug)]
enum Act {
    Select(usize),
    Add,
    Arrive,
    Remove(usize),
    Color(u32),
    Save,
    Reopen,
    Undo,
    Elsewhere(usize),
    Pin,
    Release,
    Other,
    Away,
    Plain(Plain),
    FromReef,
    Setup(SetupEdits),
    Follow,
    Apply,
}

fn acts() -> impl Strategy<Value = Vec<Act>> {
    let act = prop_oneof![
        3 => (0..3_usize).prop_map(Act::Select),
        1 => Just(Act::Add),
        2 => Just(Act::Arrive),
        3 => (0..3_usize).prop_map(Act::Remove),
        1 => (0..=0xff_ffff_u32).prop_map(Act::Color),
        3 => Just(Act::Save),
        2 => Just(Act::Reopen),
        1 => Just(Act::Undo),
        2 => (0..3_usize).prop_map(Act::Elsewhere),
        1 => Just(Act::Pin),
        1 => Just(Act::Release),
        1 => Just(Act::Other),
        1 => Just(Act::Away),
        1 => proptest::sample::select(Plain::ALL.to_vec()).prop_map(Act::Plain),
        1 => Just(Act::FromReef),
        1 => (any::<bool>(), any::<bool>()).prop_map(|(keep, tint)| Act::Setup(SetupEdits {
            keep: Some(keep),
            tint: Some(tint),
            fit: tint.then_some(Fit::Center),
            dim: Dim::new(if tint { 0 } else { 40 }),
        })),
        2 => Just(Act::Follow),
        2 => Just(Act::Apply),
    ];
    proptest::collection::vec(act, 1..12)
}

type Checked = Result<(), TestCaseError>;

fn arriving(home: &Home, number: u8) -> [Picture; 2] {
    let folder = home.dir.path().join(format!("came{number}"));
    fs::create_dir(&folder).unwrap();
    let mut source = WorkingTheme::blank();
    for (name, shade) in [("b.bmp", 60), ("new1.bmp", 61)] {
        let file = folder.join(name);
        image(&file, [number, 3, shade], [90, number, 7]);
        home.add(&mut source, &file, PictureUse::Add);
    }
    source.pictures().to_vec().try_into().unwrap()
}

fn back_as_opened(home: &Home, followed: u64, theme: &WorkingTheme, steps: Option<&[WorkingTheme]>) -> Checked {
    let Some(steps) = steps else { return Ok(()) };
    let undone = steps
        .iter()
        .rev()
        .fold(theme.clone(), |theme, step| theme.returned_to(step));
    let reverted = steps
        .first()
        .map_or_else(|| theme.clone(), |step| theme.returned_to(step));
    let desktop = home.store().display_appearance().unwrap();
    let fresh = home.open("bay");
    for mut back in [undone, reverted] {
        if desktop.revision() != followed {
            back.follow_wallpaper(&desktop);
        }
        prop_assert!(back.same_as(&fresh));
        prop_assert_eq!(back.chose_wallpaper(), fresh.chose_wallpaper());
        prop_assert_eq!(back.unchanged(), fresh.unchanged());
    }
    Ok(())
}

fn counts_as_applied_exactly_when_applying_changes_nothing(bare: bool, acts: Vec<Act>) -> Checked {
    let home = Home::new();
    let mut theme = named("Bay");
    for (name, color) in [("a.bmp", 40), ("b.bmp", 120)].into_iter().filter(|_| !bare) {
        home.add(
            &mut theme,
            &home.picture(name, [color; 3], [color, 0, 0]),
            PictureUse::Add,
        );
    }
    theme = home.save(&theme);
    let mut reef = named("Reef");
    home.add(
        &mut reef,
        &home.picture("reef.bmp", [200, 90, 10], [3, 9, 80]),
        PictureUse::Add,
    );
    home.save(&reef);
    let mut steps: Vec<WorkingTheme> = Vec::new();
    let mut opened: Option<usize> = None;
    let mut added = 0;
    let mut followed = 0;
    let choose = |wallpaper| {
        appearance::apply(
            &home.paths,
            &AppearanceChange {
                wallpaper: Some(wallpaper),
                ..Default::default()
            },
        )
    };
    let applied = |theme: &WorkingTheme| {
        let store = home.store();
        let desktop = store.display_appearance().unwrap();
        OnDesktop::read(&home.paths, &desktop, &store.library()).is_some_and(|shown| shown.shows(theme))
    };
    let setup = |setup| {
        appearance::apply(
            &home.paths,
            &AppearanceChange {
                setup,
                ..Default::default()
            },
        )
        .unwrap();
    };
    let keep = |on| {
        setup(SetupEdits {
            keep: Some(on),
            ..Default::default()
        });
    };
    let shown_by_id = || appearance::load_for_edit(&home.paths).unwrap().0.wallpaper_source();
    let is_listed = |source: &Source| match source {
        Source::Theme { id, file } => home
            .store()
            .get_theme(id)
            .is_some_and(|theme| theme.backgrounds.contains(file)),
        _ => true,
    };
    let seen = || {
        let store = home.store();
        let desktop = store.display_appearance().unwrap();
        let entry = store.library_theme("bay").unwrap().theme;
        let pixels = desktop.wallpaper_bytes(&store).unwrap();
        (desktop, pixels, entry.version())
    };
    for act in [Act::Apply].into_iter().chain(acts).chain([Act::Apply]) {
        let mut before = theme.clone();
        match act {
            Act::Select(index) => {
                let _ = theme.select(index);
            }
            Act::Add => {
                added += 1;
                let file = home.picture(&format!("new{added}.bmp"), [added, 90, 200], [0, added, 9]);
                home.add(&mut theme, &file, PictureUse::Add);
            }
            Act::Arrive => {
                added += 1;
                let shown = home.store().display_appearance().unwrap();
                let came = arriving(&home, added);
                let digests = came.each_ref().map(|picture| picture.preview().digest);
                let had = theme.pictures().len();
                let joined = theme.add_pictures(&home.paths, came.into()).unwrap();
                prop_assert_eq!((joined.added, joined.known), (2, 0));
                let new = &theme.pictures()[had..];
                prop_assert!(new.iter().map(|picture| picture.preview().digest).eq(digests));
                let taken = shown.shown_backgrounds("bay");
                prop_assert!(
                    new.iter()
                        .all(|picture| !taken.iter().any(|name| name == picture.name()))
                );
                prop_assert_eq!(theme.chose_wallpaper(), before.chose_wallpaper());
                match before.selected() {
                    Some(index) => prop_assert_eq!(theme.selected(), Some(index)),
                    None => prop_assert_eq!(theme.selected().is_none(), theme.leaves_wallpaper(&shown)),
                }
            }
            Act::Remove(index) => {
                let _ = theme.remove(index);
            }
            Act::Color(rgb) => theme.change_color(set(Role::Danger, rgb)).unwrap(),
            Act::Save => theme = home.save(&theme),
            Act::Reopen => {
                theme = home.open("bay");
                let desktop = home.store().display_appearance().unwrap();
                followed = desktop.revision();
                if theme.pictures().is_empty() {
                    steps
                        .iter_mut()
                        .chain([&mut before])
                        .for_each(|step| step.follow_wallpaper(&desktop));
                }
            }
            Act::Undo => {
                if let Some(step) = steps.pop() {
                    theme = theme.returned_to(&step);
                }
                opened = opened.filter(|&at| at <= steps.len());
                back_as_opened(&home, followed, &theme, opened.map(|at| &steps[at..]))?;
                continue;
            }
            Act::Elsewhere(index) => {
                let listed = home.store().get_theme("bay").unwrap().backgrounds;
                if let Some(name) = listed.get(index) {
                    let _ = choose(WallpaperChange::Background(name.clone()));
                }
            }
            Act::Pin => {
                let (revision, _) = appearance::load_for_edit(&home.paths).unwrap();
                appearance::set_personal_wallpaper(&home.paths, &revision, (1, 1), 1, 1, &[7; 4]).unwrap();
            }
            Act::Release => {
                let _ = choose(WallpaperChange::Follow);
            }
            Act::Other => {
                apply(&home, "nord");
            }
            Act::Away => {
                keep(true);
                apply(&home, "nord");
                apply(&home, "bay");
                keep(false);
            }
            Act::Plain(kind) => {
                choose(WallpaperChange::Plain(kind)).unwrap();
            }
            Act::FromReef => {
                choose(WallpaperChange::Picture("reef/reef.bmp".parse().unwrap())).unwrap();
            }
            Act::Setup(edits) => setup(edits),
            Act::Follow => {
                let desktop = home.store().display_appearance().unwrap();
                steps
                    .iter_mut()
                    .chain([&mut theme])
                    .for_each(|theme| theme.follow_wallpaper(&desktop));
                followed = desktop.revision();
                prop_assert!(before.chose_wallpaper() || !theme.chose_wallpaper());
                back_as_opened(&home, followed, &theme, opened.map(|at| &steps[at..]))?;
                continue;
            }
            Act::Apply => {
                let (says, was, was_shown) = (applied(&theme), seen(), shown_by_id());
                let chosen = theme.wallpaper().map(str::to_owned);
                let (saved, result) = save_and_apply(&home.paths, &theme, None).unwrap();
                result.unwrap();
                prop_assert_eq!(says, was == seen(), "{:?}", chosen);
                prop_assert!(applied(&saved));
                let desktop = home.store().display_appearance().unwrap();
                let (shown, before) = (desktop.wallpaper(), was.0.wallpaper());
                prop_assert_eq!(shown.adjustments, before.adjustments);
                let left_alone = chosen.is_none() && !theme.pictures().is_empty();
                if before.keep || (left_alone && followed == was.0.revision()) {
                    prop_assert_eq!((&shown.plain, shown.keep), (&before.plain, before.keep));
                    if was_shown.as_ref().is_some_and(is_listed) {
                        prop_assert_eq!(shown_by_id(), was_shown);
                    }
                    prop_assert_eq!(desktop.wallpaper_info(), was.0.wallpaper_info());
                } else if chosen.is_some() {
                    prop_assert_eq!((&shown.plain, &shown.source, shown.keep), (&None, &None, false));
                    prop_assert_eq!(desktop.background(), chosen.as_deref());
                }
                theme = saved;
            }
        }
        if !before.same_as(&theme) {
            steps.push(before);
        }
        match act {
            Act::Reopen => opened = Some(steps.len()),
            Act::Save | Act::Apply => opened = None,
            _ => {}
        }
        back_as_opened(&home, followed, &theme, opened.map(|at| &steps[at..]))?;
        let desktop = home.store().display_appearance().unwrap();
        if desktop.theme_id() == "bay"
            && let Some(source) = shown_by_id().filter(is_listed)
            && let Source::Theme { id, file } = &source
            && id == "bay"
        {
            let opened = home.open("bay");
            prop_assert_eq!(opened.wallpaper(), Some(file.as_str()));
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn a_theme_counts_as_applied_exactly_when_applying_it_would_change_nothing(
        bare in any::<bool>(),
        acts in acts(),
    ) {
        counts_as_applied_exactly_when_applying_changes_nothing(bare, acts)?;
    }
}

#[test]
fn a_picture_pinned_after_the_first_wallpaper_was_chosen_again_leaves_the_theme_applied() {
    let acts = [
        Act::Select(1),
        Act::Save,
        Act::Reopen,
        Act::Elsewhere(0),
        Act::Pin,
        Act::Remove(2),
    ];
    counts_as_applied_exactly_when_applying_changes_nothing(false, acts.into()).unwrap();
}

#[test]
fn removed_wallpapers_that_come_back_are_nobodys_choice() {
    for undo in [vec![Act::Undo; 2], vec![Act::Arrive, Act::Follow]] {
        let removed = [Act::Reopen, Act::Remove(0), Act::Remove(0), Act::Follow];
        counts_as_applied_exactly_when_applying_changes_nothing(false, removed.into_iter().chain(undo).collect())
            .unwrap();
    }
}

#[test]
fn nobody_chose_what_a_theme_without_saved_wallpapers_shows_by_itself() {
    let home = Home::new();
    home.save(&named("Bay"));
    apply(&home, "bay");
    let own = home.store().display_appearance().unwrap();
    let gradient = AppearanceChange {
        wallpaper: Some(WallpaperChange::Plain(Plain::Gradient)),
        ..Default::default()
    };
    appearance::apply(&home.paths, &gradient).unwrap();
    let gradient = home.store().display_appearance().unwrap();
    appearance::undo(&home.paths, None).unwrap();
    let bare = home.open("bay");
    let came = [1, 2].map(|number| arriving(&home, number));
    let with = |theme: &WorkingTheme, came: &[[Picture; 2]]| {
        let mut theme = theme.clone();
        theme.add_pictures(&home.paths, came.concat()).unwrap();
        theme
    };
    let gives_way = |mut theme: WorkingTheme| {
        for _ in 0..2 {
            assert!(theme.selected() == Some(0) && !theme.chose_wallpaper());
            theme.follow_wallpaper(&own);
        }
        theme.follow_wallpaper(&gradient);
        assert_eq!(theme.selected(), None);
    };

    let two = with(&bare, &came[..1]);
    gives_way(two.clone());
    let mut fewer = two.clone();
    fewer.remove(0).unwrap();
    gives_way(fewer.clone());
    fewer.remove(0).unwrap();
    gives_way(fewer.returned_to(&two));

    let mut mine = bare.clone();
    home.add(
        &mut mine,
        &home.picture("mine.bmp", [1, 2, 3], [4, 5, 6]),
        PictureUse::Add,
    );
    let undone = home.save(&mine).returned_to(&bare);
    gives_way(with(&undone, &came[..1]));

    home.save(&home.open("bay").returned_to(&bare));
    let mut four = with(&home.open("bay"), &came);
    four.select(2).unwrap();
    four.remove(0).unwrap();
    four.remove(1).unwrap();
    let last = four.wallpaper().unwrap().to_owned();
    assert_eq!(four.pictures()[1].name(), last);
    let saved = home.save(&four);
    assert_eq!((saved.selected(), saved.wallpaper()), (Some(0), Some(last.as_str())));
    assert!(!saved.chose_wallpaper());
}

#[test]
fn a_theme_that_lost_the_wallpaper_remembered_under_a_pinned_picture_is_not_applied_yet() {
    let home = Home::new();
    let mut theme = named("Bay");
    for (name, color) in [("a.bmp", 40), ("b.bmp", 120)] {
        home.add(
            &mut theme,
            &home.picture(name, [color; 3], [color, 0, 0]),
            PictureUse::Add,
        );
    }
    home.save(&theme);
    apply(&home, "bay");
    let (revision, _) = appearance::load_for_edit(&home.paths).unwrap();
    appearance::set_personal_wallpaper(&home.paths, &revision, (1, 1), 1, 1, &[7; 4]).unwrap();
    let applied = |theme: &WorkingTheme| {
        let store = home.store();
        let desktop = store.display_appearance().unwrap();
        OnDesktop::read(&home.paths, &desktop, &store.library()).is_some_and(|shown| shown.shows(theme))
    };
    theme = home.open("bay");
    assert_eq!(theme.wallpaper(), Some("b.bmp"));
    assert!(applied(&theme));
    theme.remove(0).unwrap();
    theme = home.save(&theme);
    assert!(!applied(&theme));
    let (saved, result) = save_and_apply(&home.paths, &theme, None).unwrap();
    result.unwrap();
    assert!(applied(&saved));
    let desktop = home.store().display_appearance().unwrap();
    assert!(desktop.wallpaper_pinned());
    assert_eq!(desktop.background(), Some("a.bmp"));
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

#[test]
fn applying_a_theme_under_a_pinned_wallpaper_leaves_nothing_to_save() {
    let home = Home::new();
    let mut theme = named("Bay");
    for (name, color) in [("a.bmp", 40), ("b.bmp", 120)] {
        home.add(
            &mut theme,
            &home.picture(name, [color; 3], [color, 0, 0]),
            PictureUse::Add,
        );
    }
    let mut theme = home.save(&theme);
    apply(&home, "bay");
    let change = |change: AppearanceChange| appearance::apply(&home.paths, &change).unwrap();
    change(AppearanceChange {
        wallpaper: Some(WallpaperChange::Background("a.bmp".into())),
        ..Default::default()
    });
    theme.select(1).unwrap();
    theme = home.save(&theme);
    change(AppearanceChange {
        setup: SetupEdits {
            keep: Some(true),
            ..Default::default()
        },
        ..Default::default()
    });
    theme.select(1).unwrap();
    let (saved, result) = save_and_apply(&home.paths, &theme, None).unwrap();
    result.unwrap();
    assert!(saved.unchanged());
}

fn applied_bay(home: &Home) -> WorkingTheme {
    let mut theme = named("Bay");
    for (name, color) in [("a.bmp", 40), ("b.bmp", 120)] {
        home.add(
            &mut theme,
            &home.picture(name, [color; 3], [color, 0, 0]),
            PictureUse::Add,
        );
    }
    home.save(&theme);
    apply(home, "bay");
    home.open("bay")
}

fn show_wallpaper(home: &Home, wallpaper: WallpaperChange) {
    let change = AppearanceChange {
        wallpaper: Some(wallpaper),
        ..Default::default()
    };
    appearance::apply(&home.paths, &change).unwrap();
}

#[test]
fn a_wallpaper_chosen_again_and_pinned_over_leaves_the_theme_applied() {
    let acts = [
        Act::Select(1),
        Act::Save,
        Act::Reopen,
        Act::Add,
        Act::Reopen,
        Act::Elsewhere(0),
        Act::Pin,
    ];
    counts_as_applied_exactly_when_applying_changes_nothing(false, acts.into()).unwrap();
}

#[test]
fn wallpapers_that_arrive_after_the_desktop_changed_leave_the_earlier_ones_nobodys_choice() {
    let plain = Act::Plain(Plain::Solid);
    let other = Act::Elsewhere(1);
    for elsewhere in [vec![plain], vec![other], vec![plain, Act::Arrive, other]] {
        let acts = [
            vec![Act::Reopen, Act::Remove(0), Act::Remove(0)],
            elsewhere,
            vec![Act::Arrive],
        ];
        counts_as_applied_exactly_when_applying_changes_nothing(false, acts.concat()).unwrap();
    }
}

#[test]
fn going_back_past_an_apply_to_no_selected_wallpaper_selects_the_one_on_the_desktop() {
    let acts = [
        Act::Plain(Plain::Solid),
        Act::Reopen,
        Act::Select(0),
        Act::Apply,
        Act::Reopen,
        Act::Undo,
        Act::Remove(0),
    ];
    counts_as_applied_exactly_when_applying_changes_nothing(false, acts.into()).unwrap();
}

#[test]
fn wallpapers_that_arrive_under_a_plain_background_leave_it_alone() {
    let home = Home::new();
    let opened = applied_bay(&home);
    show_wallpaper(&home, WallpaperChange::Plain(Plain::Solid));
    let mut theme = opened.clone();
    theme.remove(0).unwrap();
    theme.remove(0).unwrap();
    theme.add_pictures(&home.paths, arriving(&home, 1).into()).unwrap();
    assert_eq!(theme.selected(), None);

    let mut chosen = theme.clone();
    chosen.select(0).unwrap();
    chosen.remove(0).unwrap();
    assert_eq!((chosen.selected(), chosen.chose_wallpaper()), (None, false));

    let (saved, result) = save_and_apply(&home.paths, &theme, None).unwrap();
    result.unwrap();
    for theme in [theme, saved] {
        let back = theme.returned_to(&opened);
        assert_eq!((back.selected(), back.chose_wallpaper()), (None, false));
        assert_eq!(back.pictures().len(), 2);
    }
    let desktop = home.store().display_appearance().unwrap();
    assert!(desktop.wallpaper().plain.is_some());
}

#[test]
fn a_wallpaper_applied_before_the_desktop_went_plain_is_no_longer_a_choice_to_go_back_to() {
    let home = Home::new();
    let mut theme = applied_bay(&home);
    theme.select(1).unwrap();
    let (applied, result) = save_and_apply(&home.paths, &theme, None).unwrap();
    result.unwrap();
    show_wallpaper(&home, WallpaperChange::Plain(Plain::Solid));
    let back = home.open("bay").returned_to(&applied);
    assert_eq!((back.selected(), back.chose_wallpaper()), (None, false));
}

#[test]
fn going_back_to_no_selected_wallpaper_follows_a_desktop_that_changed_since() {
    let arrived = [
        Act::Reopen,
        Act::Remove(0),
        Act::Remove(0),
        Act::Plain(Plain::Solid),
        Act::Arrive,
    ];
    let saved = [
        Act::Release,
        Act::Save,
        Act::Color(1),
        Act::Reopen,
        Act::Undo,
        Act::Remove(0),
    ];
    let applied = saved.map(|act| if matches!(act, Act::Save) { Act::Apply } else { act });
    let mut failed = Vec::new();
    for (bare, start, then) in [
        (false, &arrived[..], &[Act::Release, Act::Reopen, Act::Undo][..]),
        (false, &arrived, &[Act::Release, Act::Reopen, Act::Undo, Act::Remove(0)]),
        (false, &arrived, &[Act::Elsewhere(0), Act::Reopen, Act::Undo]),
        (false, &arrived, &saved),
        (true, &[Act::Plain(Plain::Solid), Act::Reopen, Act::Arrive], &saved),
        (true, &[Act::Plain(Plain::Solid), Act::Reopen, Act::Arrive], &applied),
        (false, &arrived, &applied),
        (true, &[Act::Plain(Plain::Solid), Act::Arrive], &applied),
        (false, &[Act::Plain(Plain::Solid), Act::Reopen], &applied),
        (
            false,
            &[Act::Plain(Plain::Solid), Act::Reopen, Act::Elsewhere(0)],
            &applied[1..],
        ),
    ] {
        let acts = [start, then].concat();
        if let Err(error) = counts_as_applied_exactly_when_applying_changes_nothing(bare, acts.clone()) {
            failed.push(format!("{bare} {acts:?}: {error}"));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

#[test]
fn a_theme_whose_wallpapers_changed_under_a_kept_one_is_not_applied_once_that_is_released() {
    let keep = |on| {
        Act::Setup(SetupEdits {
            keep: Some(on),
            ..Default::default()
        })
    };
    for (bare, acts) in [
        (true, vec![keep(true), Act::Add, Act::Apply, keep(false)]),
        (
            false,
            vec![keep(true), Act::Remove(0), Act::Remove(0), Act::Apply, keep(false)],
        ),
    ] {
        counts_as_applied_exactly_when_applying_changes_nothing(bare, acts).unwrap();
    }
}

#[test]
fn wallpapers_of_an_earlier_opening_follow_the_desktop_of_a_theme_that_saved_none() {
    let arrived = [Act::Plain(Plain::Solid), Act::Arrive];
    for then in [
        vec![Act::Reopen, Act::Release, Act::Reopen, Act::Undo],
        vec![Act::Release, Act::Reopen, Act::Undo],
    ] {
        let acts = arrived.into_iter().chain(then).collect();
        counts_as_applied_exactly_when_applying_changes_nothing(true, acts).unwrap();
    }
}

#[test]
fn a_save_under_a_plain_desktop_makes_no_earlier_wallpaper_a_choice() {
    let home = Home::new();
    let mut theme = applied_bay(&home);
    theme.select(1).unwrap();
    let (mut theme, result) = save_and_apply(&home.paths, &theme, None).unwrap();
    result.unwrap();
    theme.remove(0).unwrap();
    let left = theme.clone();
    assert_eq!((left.selected(), left.chose_wallpaper()), (Some(0), false));
    theme.remove(0).unwrap();
    theme = home.save(&theme);
    home.add(
        &mut theme,
        &home.picture("more.bmp", [190; 3], [15; 3]),
        PictureUse::Add,
    );
    show_wallpaper(&home, WallpaperChange::Plain(Plain::Solid));
    let saved = home.save(&theme);
    let back = saved.returned_to(&left);
    assert_eq!((back.selected(), back.chose_wallpaper()), (None, false));
}

#[test]
fn an_apply_that_leaves_the_wallpaper_alone_makes_no_earlier_one_a_choice() {
    let home = Home::new();
    let first = applied_bay(&home);
    show_wallpaper(&home, WallpaperChange::Plain(Plain::Solid));
    let mut theme = home.open("bay");
    show_wallpaper(&home, WallpaperChange::Background("a.bmp".into()));
    theme.change_color(set(Role::Danger, 0xcc7722)).unwrap();
    let (saved, result) = save_and_apply(&home.paths, &theme, None).unwrap();
    result.unwrap();
    let back = saved.returned_to(&first);
    assert_eq!((back.wallpaper(), back.chose_wallpaper()), (Some("a.bmp"), false));
}

#[test]
fn going_back_past_a_save_that_gave_another_wallpaper_chooses_the_earlier_one() {
    let applied = |home: &Home, theme: &WorkingTheme| {
        let (saved, result) = save_and_apply(&home.paths, theme, None).unwrap();
        result.unwrap();
        saved
    };
    let choice = |theme: &WorkingTheme| (theme.wallpaper().map(str::to_owned), theme.chose_wallpaper());
    let earlier = (Some("b.bmp".to_owned()), true);

    let home = Home::new();
    let opened = applied_bay(&home);
    let mut colored = opened.clone();
    colored.change_color(set(Role::Danger, 0xcc7722)).unwrap();
    let mut other = colored.clone();
    other.select(1).unwrap();
    let mut saved = applied(&home, &other);
    assert_eq!(choice(&saved.returned_to(&colored)), earlier);
    assert_eq!(choice(&saved.returned_to(&colored).returned_to(&opened)), earlier);
    saved.change_color(set(Role::Danger, 0x3377cc)).unwrap();
    saved = home.save(&saved);
    assert_eq!(choice(&saved.returned_to(&opened)), earlier);
    saved.change_color(set(Role::Danger, 0x77cc33)).unwrap();
    saved = applied(&home, &saved);
    assert_eq!(choice(&saved.returned_to(&opened)), earlier);

    saved.remove(0).unwrap();
    saved.remove(0).unwrap();
    show_wallpaper(&home, WallpaperChange::Plain(Plain::Solid));
    saved.add_pictures(&home.paths, arriving(&home, 1).into()).unwrap();
    assert_eq!(choice(&saved.returned_to(&opened)), (None, false));

    let home = Home::new();
    let opened = applied_bay(&home);
    let mut fewer = opened.clone();
    fewer.remove(0).unwrap();
    assert_eq!(choice(&home.save(&fewer).returned_to(&opened)), earlier);

    let home = Home::new();
    home.save(&named("Bay"));
    apply(&home, "bay");
    let mut came = home.open("bay");
    came.add_pictures(&home.paths, arriving(&home, 1).into()).unwrap();
    let mut fewer = came.clone();
    fewer.remove(0).unwrap();
    assert_eq!(choice(&home.save(&fewer).returned_to(&came)), earlier);
}
