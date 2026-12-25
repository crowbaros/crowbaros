// SPDX-License-Identifier: MIT
#![cfg(test)]

use crowbar_theme::{
    Appearance, BUILTIN_THEME_IDS, Theme, ThemeStore, ThemeWatcher, builtin,
    store::{
        LIBRARY_FILE_NAME, LibraryTheme, StagedTheme, ThemeOrigin,
        releases::{INDEX, Release, choice_id},
    },
};
use proptest::prelude::*;
use std::{
    collections::BTreeSet,
    fs, io,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
};

const COLLECTION: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/collection");

struct Home {
    root: tempfile::TempDir,
    store: ThemeStore,
}

impl Home {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let store = ThemeStore::new(root.path().join("crowbaros"), root.path().join("system"));
        Self { root, store }
    }

    fn with_nord() -> Self {
        let home = Self::new();
        let family = home.store.system_dir().join("collection/nord");
        fs::create_dir_all(family.join("wallpapers")).unwrap();
        fs::copy(Path::new(COLLECTION).join("nord/theme.json"), family.join("theme.json")).unwrap();
        for file in fs::read_dir(Path::new(COLLECTION).join("nord/wallpapers")).unwrap() {
            let name = file.unwrap().file_name();
            fs::write(family.join("wallpapers").join(&name), name.as_encoded_bytes()).unwrap();
        }
        home
    }

    fn entry(&self, id: &str) -> LibraryTheme {
        self.store.library_theme(id).unwrap()
    }

    fn save(&self, theme: &Theme, pictures: &[(&str, &[u8])], expected: Option<&str>) -> io::Result<LibraryTheme> {
        let pictures = pictures
            .iter()
            .map(|(name, bytes)| Ok(((*name).to_owned(), bytes.to_vec())));
        let staged = StagedTheme::write(&self.store, theme, pictures)?;
        self.store.lock_appearance()?.save_theme(staged, expected)
    }

    fn edit(&self, id: &str, edit: impl FnOnce(&mut Theme)) -> LibraryTheme {
        let mut theme = self.entry(id).theme;
        let version = theme.version();
        edit(&mut theme);
        self.save(&theme, &[], Some(&version)).unwrap()
    }

    fn reset(&self, id: &str) -> io::Result<LibraryTheme> {
        let version = self.entry(id).theme.version();
        self.store.lock_appearance()?.reset_theme(id, &version)
    }

    fn delete(&self, id: &str) -> io::Result<crowbar_theme::store::DeletedTheme> {
        let version = self.entry(id).theme.version();
        self.store.lock_appearance()?.delete_theme(id, &version)
    }

    fn folder(&self, id: &str) -> PathBuf {
        self.store.user_themes_dir().join(id)
    }

    fn leftovers(&self) -> Vec<String> {
        fs::read_dir(self.store.config_dir())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.starts_with('.'))
            .collect()
    }
}

#[derive(Clone, Copy, Debug)]
enum Act {
    Save(u32),
    Reset,
    Delete,
    Restore,
}

fn act() -> impl Strategy<Value = Act> {
    prop_oneof![
        (0..0xffffff_u32).prop_map(Act::Save),
        Just(Act::Reset),
        Just(Act::Delete),
        Just(Act::Restore),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn shipped_themes_are_never_lost_or_listed_twice(
        acts in proptest::collection::vec((0..3_usize, act()), 1..14),
    ) {
        let home = Home::with_nord();
        let ids = ["nord", "nullkeel-light", "nord-light"];
        let expected: BTreeSet<String> = home.store.library().into_iter().map(|entry| entry.theme.id).collect();
        let order = |store: &ThemeStore| store.library().into_iter().map(|entry| entry.theme.id).collect::<Vec<_>>();
        let first = order(&home.store);
        let originals = ids.map(|id| home.store.get_theme(id).unwrap());
        for (index, act) in acts {
            let (id, original) = (ids[index], &originals[index]);
            let before = home.entry(id);
            match act {
                Act::Save(accent) => {
                    let saved = home.edit(id, |theme| theme.colors.accent = accent);
                    prop_assert_eq!(saved.theme.colors.accent, accent);
                    prop_assert!(saved.modified);
                }
                Act::Reset => {
                    let result = home.reset(id);
                    prop_assert_eq!(result.is_ok(), before.modified);
                    if let Ok(entry) = result {
                        prop_assert_eq!(&entry.theme, original);
                    }
                }
                Act::Delete => {
                    let result = home.delete(id);
                    prop_assert_eq!(result.is_ok(), !before.hidden);
                    if result.is_ok() {
                        prop_assert_eq!(home.entry(id).theme, original.clone());
                        prop_assert!(home.entry(id).hidden);
                    }
                }
                Act::Restore => {
                    let result = home.store.restore_theme(id);
                    prop_assert_eq!(result.is_ok(), before.hidden);
                    if let Ok(entry) = result {
                        prop_assert_eq!(entry, LibraryTheme { hidden: false, ..before });
                    }
                }
            }
            let library = home.store.library();
            prop_assert_eq!(order(&home.store), first.clone());
            prop_assert_eq!(library.iter().map(|entry| entry.theme.id.clone()).collect::<BTreeSet<_>>(), expected.clone());
            prop_assert!(library.iter().all(|entry| entry.origin == ThemeOrigin::Shipped));
            let visible: Vec<_> = library.iter().filter(|entry| !entry.hidden).map(|entry| entry.theme.clone()).collect();
            prop_assert_eq!(home.store.list_themes(), visible);
            prop_assert_eq!(&home.store.original_theme(id).unwrap(), original);
            prop_assert!(home.leftovers().is_empty());
        }
    }
}

#[test]
fn an_edited_collection_theme_keeps_the_originals_pictures_and_native_drawing() {
    let home = Home::new();
    let family = home.store.system_dir().join("collection/dusk");
    fs::create_dir_all(family.join("wallpapers")).unwrap();
    fs::copy(Path::new(COLLECTION).join("dusk/theme.json"), family.join("theme.json")).unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(&fs::read(family.join("theme.json")).unwrap()).unwrap();
    for picture in manifest["wallpapers"].as_object().unwrap().values() {
        let name = picture["file"].as_str().unwrap();
        fs::write(family.join("wallpapers").join(name), name).unwrap();
    }
    let original = home.entry("dusk").theme;
    let first = original.backgrounds[0].clone();
    let mut theme = original.clone();
    theme.colors.accent = 0xffcc11;
    theme.backgrounds.push("harbor.png".into());
    let saved = home
        .save(&theme, &[("harbor.png", b"harbor")], Some(&original.version()))
        .unwrap();
    assert!(saved.modified && saved.origin == ThemeOrigin::Shipped);
    let theme = saved.theme;
    assert!(!home.folder("dusk").join("backgrounds").join(&first).exists());
    for (name, from) in [(first.as_str(), &family), ("harbor.png", &home.folder("dusk"))] {
        let path = home.store.resolve_background_path(&theme, Some(name)).unwrap();
        assert!(path.starts_with(from), "{name}");
    }
    assert_eq!(home.store.collection_family(&theme, &first), Some("dusk"));
    assert_eq!(home.store.collection_family(&theme, "harbor.png"), None);
    assert_eq!(theme.variant_label(), original.variant_label());

    let own = home.folder("dusk").join("backgrounds").join(&first);
    fs::write(&own, "mine").unwrap();
    assert_eq!(home.store.resolve_background_path(&theme, Some(&first)), Some(own));
    assert_eq!(home.store.collection_family(&theme, &first), None);

    fs::remove_file(family.join("theme.json")).unwrap();
    let alone = home.entry("dusk");
    assert_eq!((alone.origin, alone.modified), (ThemeOrigin::Personal, false));
    assert_eq!(alone.theme.backgrounds, [first.as_str(), "harbor.png"]);
    fs::remove_file(home.folder("dusk").join("backgrounds").join(&first)).unwrap();
    let alone = home.entry("dusk");
    assert_eq!(alone.theme.backgrounds, ["harbor.png"]);
    assert_eq!(
        home.store.resolve_background_path(&alone.theme, None),
        Some(home.folder("dusk").join("backgrounds/harbor.png"))
    );
    home.edit("dusk", |theme| theme.colors.accent = 0x11ccff);
    assert!(home.store.original_theme("dusk").is_none());
    assert!(!home.delete("dusk").unwrap().hidden);
    assert!(home.store.library_theme("dusk").is_none());
}

#[test]
fn an_edit_of_an_installed_theme_keeps_the_pictures_of_the_release_beneath_it() {
    let home = Home::new();
    let store = &home.store;
    let release = Release {
        family: "harbor".into(),
        version: Some("1.0.0".into()),
        sha256: "a".repeat(64),
        content_sha256: "b".repeat(64),
        remote: None,
        parents: Vec::new(),
        default_variant: "dark".into(),
        variants: [("dark", Appearance::Dark), ("light", Appearance::Light)]
            .map(|(key, appearance)| {
                let theme = Theme {
                    id: choice_id("harbor", key, "dark"),
                    backgrounds: vec!["sea.png".into()],
                    ..Theme::named("Harbor", appearance, builtin::nullkeel(appearance).colors).unwrap()
                };
                (key.into(), theme)
            })
            .into(),
    };
    let folder = store.config_dir().join("theme-releases/harbor");
    fs::create_dir_all(folder.join("source/wallpapers")).unwrap();
    fs::write(folder.join(INDEX), release.index("harbor").unwrap()).unwrap();
    fs::write(folder.join("source/wallpapers/sea.png"), b"sea").unwrap();

    let light = home.entry("harbor-light");
    assert_eq!((light.origin, light.modified), (ThemeOrigin::Installed, false));
    let edited = home.edit("harbor-light", |theme| theme.colors.accent = 0x123456);
    assert_eq!((edited.origin, edited.modified), (ThemeOrigin::Installed, true));
    let sea = store.resolve_background_path(&edited.theme, Some("sea.png")).unwrap();
    assert_eq!(fs::read(sea).unwrap(), b"sea");
    assert_eq!(store.release_id(&edited.theme), Some("harbor"));
    assert_eq!(home.reset("harbor-light").unwrap(), light);
}

#[test]
fn saving_never_changes_the_desktop_or_the_other_files_a_person_keeps() {
    let home = Home::new();
    let pictures: Vec<_> = ["One Day.png", "two.png"]
        .map(|name| home.root.path().join(name))
        .into_iter()
        .inspect(|path| fs::write(path, path.file_name().unwrap().as_encoded_bytes()).unwrap())
        .collect();
    let theme = home
        .store
        .save_custom_theme("Jetty", builtin::nord().colors, Appearance::Dark, &pictures)
        .unwrap();
    assert_eq!(theme.backgrounds, ["one-day.png", "two.png"]);
    home.store.apply_theme("jetty", None).unwrap();
    let desktop = home.store.display_appearance().unwrap();
    let folder = home.folder("jetty");
    fs::create_dir(folder.join(".git")).unwrap();
    fs::write(folder.join("README.md"), "mine").unwrap();
    fs::write(folder.join("backgrounds/spare.png"), "spare").unwrap();

    let version = theme.version();
    let mut next = theme.clone();
    next.name = "Pier".into();
    next.colors.accent = 0xffcc11;
    next.backgrounds = vec!["three.png".into(), "two.png".into()];
    let interrupted = folder.join("backgrounds/three.png");
    fs::write(&interrupted, "three").unwrap();
    fs::set_permissions(&interrupted, fs::Permissions::from_mode(0o600)).unwrap();
    let both: [(&str, &[u8]); 2] = [("three.png", b"three"), ("two.png", b"other")];
    let taken = home.save(&next, &both, Some(&version)).err().unwrap();
    assert_eq!(taken.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(home.entry("jetty").theme, theme);
    let saved = home.save(&next, &[("three.png", b"three")], Some(&version)).unwrap();
    assert_eq!((saved.theme.id.as_str(), saved.theme.name.as_str()), ("jetty", "Pier"));
    assert_ne!(saved.theme.version(), version);
    let mut names: Vec<_> = fs::read_dir(folder.join("backgrounds"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["spare.png", "three.png", "two.png"]);
    assert_eq!(fs::read_to_string(folder.join("README.md")).unwrap(), "mine");
    assert!(folder.join(".git").is_dir());
    assert_eq!(home.store.display_appearance().unwrap(), desktop);
    assert!(desktop.is_theme(&saved.theme) && !desktop.shows_edition(&saved.theme));
    let stale = home.save(&next, &[], Some(&version)).err().unwrap();
    assert_eq!(stale.kind(), io::ErrorKind::WouldBlock);
    for (path, mode) in [("theme.json", 0o600), ("backgrounds/three.png", 0o600), ("", 0o700)] {
        assert_eq!(
            folder.join(path).metadata().unwrap().permissions().mode() & 0o777,
            mode,
            "{path}"
        );
    }
    assert!(home.leftovers().is_empty());
}

#[test]
fn an_edited_theme_follows_the_pictures_its_original_has_now() {
    let home = Home::new();
    let folder = home.store.system_dir().join("harbor");
    let original = |file: &str| {
        let mut theme = Theme::named("Harbor", Appearance::Dark, builtin::nord().colors).unwrap();
        theme.backgrounds = vec![file.into()];
        fs::create_dir_all(folder.join("backgrounds")).unwrap();
        fs::write(folder.join("backgrounds").join(file), file).unwrap();
        fs::write(folder.join("theme.json"), serde_json::to_vec(&theme).unwrap()).unwrap();
    };
    original("sea.png");
    home.edit("harbor", |theme| theme.colors.accent = 0xffcc11);
    fs::remove_file(folder.join("backgrounds/sea.png")).unwrap();
    original("ocean.png");
    let edited = home.entry("harbor");
    assert!(edited.modified);
    assert_eq!(edited.theme.backgrounds, ["ocean.png"]);
    assert!(home.store.resolve_background_path(&edited.theme, None).is_some());
    let bare = home.edit("harbor", |theme| theme.backgrounds.clear());
    assert!(bare.theme.backgrounds.is_empty());
}

#[test]
fn a_theme_that_can_be_listed_can_be_edited_whatever_it_is_named() {
    let home = Home::new();
    let write = |id: &str, name: &str, author: &str, backgrounds: &[&str]| {
        let folder = home.folder(id);
        fs::create_dir_all(folder.join("backgrounds")).unwrap();
        for file in backgrounds {
            fs::write(folder.join("backgrounds").join(file), file).unwrap();
        }
        let theme = Theme {
            id: id.into(),
            name: name.into(),
            author: author.into(),
            backgrounds: backgrounds.iter().map(|name| (*name).to_owned()).collect(),
            ..builtin::nord()
        };
        fs::write(folder.join("theme.json"), serde_json::to_vec(&theme).unwrap()).unwrap();
    };
    write("shift", "Day / Night", "Mira\tVale", &["Night.PNG", "scan.jfif"]);
    write("wait", "Wait...", "", &["dusk.png", "dusk.png"]);
    for (id, files) in [("shift", vec!["Night.PNG", "scan.jfif"]), ("wait", vec!["dusk.png"])] {
        let before = home.entry(id).theme;
        let saved = home.edit(id, |theme| theme.colors.accent = 0xffcc11);
        assert_eq!(saved.theme.colors.accent, 0xffcc11);
        assert_eq!((&saved.theme.name, &saved.theme.author), (&before.name, &before.author));
        assert_eq!(saved.theme.backgrounds, files);
        for (what, edit) in [
            ("name", (|theme| theme.name = "a/b".into()) as fn(&mut Theme)),
            ("author", |theme| theme.author = "a\nb".into()),
            ("picture", |theme| theme.backgrounds.push("New.PNG".into())),
        ] {
            let mut bad = saved.theme.clone();
            edit(&mut bad);
            fs::write(home.folder(id).join("backgrounds/New.PNG"), "new").unwrap();
            let error = home.save(&bad, &[], Some(&saved.theme.version())).err().unwrap();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{what}");
        }
    }
}

#[test]
fn a_picture_can_be_swapped_for_another_of_the_same_name_in_one_save() {
    let home = Home::new();
    let source = |folder: &str| home.root.path().join(folder).join("Sea.png");
    for folder in ["first", "second"] {
        fs::create_dir(home.root.path().join(folder)).unwrap();
        fs::write(source(folder), folder).unwrap();
    }
    let theme = home
        .store
        .save_custom_theme("Jetty", builtin::nord().colors, Appearance::Dark, &[source("first")])
        .unwrap();
    assert_eq!(theme.backgrounds, ["sea.png"]);
    let pictures = home.folder("jetty").join("backgrounds");
    fs::write(pictures.join("sea-2.png"), "spare").unwrap();
    let mut next = theme.clone();
    next.backgrounds.clear();
    let name = home
        .store
        .background_name(&source("second"), Some("jetty"), &next.backgrounds)
        .unwrap();
    assert_eq!(name, "sea-3.png");
    next.backgrounds.push(name.clone());
    let saved = home.save(&next, &[(&name, b"second")], Some(&theme.version())).unwrap();
    let read = |name: &str| fs::read_to_string(pictures.join(name)).ok();
    assert_eq!(saved.theme.backgrounds, ["sea-3.png"]);
    assert_eq!(read("sea.png"), None);
    assert_eq!(read("sea-2.png").as_deref(), Some("spare"));
    assert_eq!(read("sea-3.png").as_deref(), Some("second"));
}

#[test]
fn a_name_or_folder_in_use_is_refused_even_when_hidden_or_unreadable() {
    let home = Home::new();
    home.delete("nord").unwrap();
    let named = |name: &str| Theme::named(name, Appearance::Dark, builtin::nord().colors).unwrap();
    for name in ["Nord", "nord", "NORD!", "Nullkeel Dark", "tokyo night"] {
        let error = home.save(&named(name), &[], None).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{name}");
    }
    let mut renamed = home.entry("gruvbox-dark").theme;
    let version = renamed.version();
    renamed.name = "Nullkeel Light".into();
    assert!(home.save(&renamed, &[], Some(&version)).is_err());
    let folder = home.folder("lagoon");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("theme.json"), "half").unwrap();
    assert!(home.save(&named("Lagoon"), &[], None).is_err());
    assert_eq!(fs::read(folder.join("theme.json")).unwrap(), b"half");
    fs::create_dir_all(home.folder("tokyo-night")).unwrap();
    let tokyo = home.entry("tokyo-night").theme;
    let error = home.save(&tokyo, &[], Some(&tokyo.version())).err().unwrap();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    for name in ["", "  ", "../escape", "bad/name", "a\nb", "...", "!!"] {
        assert!(
            Theme::named(name, Appearance::Dark, builtin::nord().colors).is_err(),
            "{name:?}"
        );
    }
}

#[test]
fn a_staged_theme_holds_only_safe_files_it_lists() {
    let home = Home::new();
    let theme = |backgrounds: &[&str]| {
        let mut theme = Theme::named("Jetty", Appearance::Dark, builtin::nord().colors).unwrap();
        theme.backgrounds = backgrounds.iter().map(|name| (*name).to_owned()).collect();
        theme
    };
    let good: &[u8] = b"picture";
    for (backgrounds, pictures) in [
        (vec!["one.png"], vec![("two.png", good)]),
        (vec!["one.png"], vec![("one.png", good), ("one.png", good)]),
        (vec!["one.png"], vec![("one.png", b"".as_slice())]),
        (vec!["../one.png"], vec![("../one.png", good)]),
        (vec!["one.txt"], vec![("one.txt", good)]),
        (vec!["one.png", "one.png"], vec![("one.png", good)]),
        (vec!["one.cbart"], vec![("one.cbart", good)]),
        (vec!["missing.png"], vec![]),
        (vec!["a.png"; 17], vec![]),
    ] {
        assert!(
            home.save(&theme(&backgrounds), &pictures, None).is_err(),
            "{backgrounds:?}"
        );
    }
    for edit in [
        (|theme: &mut Theme| theme.name = "  ".into()) as fn(&mut Theme),
        |theme| theme.author = "é".repeat(100),
        |theme| theme.credits = Some("a\nb".into()),
        |theme| theme.id = "../jetty".into(),
        |theme| theme.schema_version = 2,
    ] {
        let mut bad = theme(&[]);
        edit(&mut bad);
        assert!(home.save(&bad, &[], None).is_err(), "{bad:?}");
    }
    assert!(home.store.library_theme("jetty").is_none());
    assert!(home.leftovers().is_empty());
    let outside = home.root.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::remove_dir_all(home.store.user_themes_dir()).ok();
    symlink(&outside, home.store.user_themes_dir()).unwrap();
    assert!(home.save(&theme(&["one.png"]), &[("one.png", good)], None).is_err());
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
}

#[test]
fn the_desktop_moves_to_a_listed_theme_as_long_as_one_the_system_carries_is_listed() {
    use crowbar_theme::{Appearance, store::theme_after};
    let home = Home::new();
    let shipped = builtin::builtin_themes();
    for tone in Appearance::ALL {
        let mut library = home.store.library();
        for left in (0..shipped.len()).rev() {
            let next = theme_after(&library, "", tone);
            let entry = library.iter_mut().find(|entry| entry.theme.id == next.id).unwrap();
            assert!(!entry.hidden, "{}", next.id);
            entry.hidden = true;
            let same = |theme: &Theme| theme.appearance == tone;
            let had = library
                .iter()
                .any(|entry| (!entry.hidden || entry.theme.id == next.id) && same(&entry.theme));
            assert_eq!(same(&next), had, "{left} {}", next.id);
            assert_ne!(theme_after(&home.store.library(), &next.id, tone).id, next.id);
        }
        assert_eq!(theme_after(&library, "", tone).id, builtin::nullkeel(tone).id);
    }
}

#[test]
fn deleting_the_theme_on_screen_moves_the_desktop_and_undo_restores_its_look() {
    for (id, tone) in [
        ("warm-paper", "nullkeel-light"),
        ("nord", "nullkeel-dark"),
        ("nullkeel-dark", "nullkeel-black"),
        ("nullkeel-light", "nullkeel-paper"),
    ] {
        let home = Home::new();
        home.edit(id, |theme| theme.colors.accent = 0x0a5a6a);
        home.store.apply_theme(id, Some("quiet-signal.png")).unwrap();
        let before = home.store.display_appearance().unwrap();
        let deleted = home.delete(id).unwrap();
        assert!(deleted.hidden);
        assert_eq!(deleted.desktop_theme.as_deref(), Some(tone));
        let mut lock = home.store.lock_appearance().unwrap();
        assert_eq!(lock.current().revision(), before.revision() + 1);
        assert!(lock.current().shows_edition(&builtin::builtin_theme(tone).unwrap()));
        assert!(lock.current().wallpaper_info().is_none());
        lock.undo().unwrap();
        assert_eq!(lock.current().colors(), before.colors());
        assert_eq!(lock.current().background(), Some("quiet-signal.png"));
        assert!(!home.folder(id).exists());
        assert!(!home.store.list_themes().iter().any(|theme| theme.id == id));
    }
    let home = Home::new();
    home.store.apply_theme("nord", None).unwrap();
    assert_eq!(home.delete("gruvbox-dark").unwrap().desktop_theme, None);
    assert_eq!(home.store.display_appearance().unwrap().revision(), 1);
    let version = home.entry("nord").theme.version();
    fs::write(home.store.active_path(), b"partial").unwrap();
    assert!(home.store.lock_appearance().is_err());
    assert_eq!(home.entry("nord").theme.version(), version);
}

#[test]
fn a_theme_that_cannot_be_deleted_leaves_the_desktop_alone() {
    let home = Home::new();
    let own = home
        .store
        .save_custom_theme("Jetty", builtin::nord().colors, Appearance::Light, &[])
        .unwrap();
    home.edit("nord", |theme| theme.colors.accent = 0x0a5a6a);
    let themes = home.store.user_themes_dir();
    for id in [own.id.as_str(), "nord", "warm-paper"] {
        home.store.apply_theme(id, None).unwrap();
        let desktop = home.store.display_appearance().unwrap();
        fs::set_permissions(&themes, fs::Permissions::from_mode(0o500)).unwrap();
        let refused = home.delete(id);
        fs::set_permissions(&themes, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::PermissionDenied, "{id}");
        assert_eq!(home.store.display_appearance().unwrap(), desktop, "{id}");
        assert!(home.store.list_themes().iter().any(|theme| theme.id == id), "{id}");
    }
}

#[test]
fn an_applied_theme_without_the_picture_on_screen_has_changed() {
    let home = Home::new();
    let mut theme = Theme::named("Jetty", Appearance::Dark, builtin::nord().colors).unwrap();
    theme.backgrounds = vec!["one.png".into(), "two.png".into()];
    home.save(&theme, &[("one.png", b"one"), ("two.png", b"two")], None)
        .unwrap();
    home.store.apply_theme("jetty", Some("two.png")).unwrap();
    let shown = home.store.display_appearance().unwrap();
    assert!(shown.shows_edition(&home.entry("jetty").theme));
    home.edit("jetty", |theme| theme.backgrounds.reverse());
    assert!(shown.shows_edition(&home.entry("jetty").theme));
    home.edit("jetty", |theme| theme.backgrounds = vec!["one.png".into()]);
    assert!(!shown.shows_edition(&home.entry("jetty").theme));
}

#[test]
fn a_damaged_list_of_decisions_hides_nothing_and_is_never_replaced() {
    let home = Home::new();
    home.delete("nord").unwrap();
    home.store.set_favorite("gruvbox-dark", true).unwrap();
    let own = home
        .store
        .save_custom_theme("Jetty", builtin::nord().colors, Appearance::Dark, &[])
        .unwrap();
    let path = home.store.user_themes_dir().join(LIBRARY_FILE_NAME);
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    let good = fs::read(&path).unwrap();
    for bytes in [
        b"half".to_vec(),
        br#"{"schema_version":2}"#.to_vec(),
        br#"{"schema_version":1,"hidden":["../nord"]}"#.to_vec(),
        br#"{"schema_version":1,"favorites":["a/b"]}"#.to_vec(),
    ] {
        fs::write(&path, &bytes).unwrap();
        assert!(!home.entry("nord").hidden);
        assert_eq!(home.store.list_themes().len(), BUILTIN_THEME_IDS.len() + 1);
        assert!(home.store.favorites().is_err());
        assert!(home.store.set_favorite("nord", true).is_err());
        assert!(home.store.restore_theme("nord").is_err());
        home.store.apply_theme("tokyo-night", None).unwrap();
        assert!(home.delete("tokyo-night").is_err());
        assert_eq!(home.store.display_appearance().unwrap().theme_id(), "tokyo-night");
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
    home.delete(&own.id).unwrap();
    fs::remove_file(&path).unwrap();
    let other = home.root.path().join("other");
    fs::write(&other, &good).unwrap();
    symlink(&other, &path).unwrap();
    assert!(home.store.favorites().is_err());
    assert!(home.store.set_favorite("nord", true).is_err());
    assert_eq!(fs::read(&other).unwrap(), good);
}

#[test]
fn favorites_follow_a_theme_through_edits_and_are_forgotten_with_a_personal_one() {
    let home = Home::new();
    assert!(home.store.favorites().unwrap().is_empty());
    assert!(!home.store.config_dir().exists());
    assert!(home.store.set_favorite("../nord", true).is_err());
    let own = home
        .store
        .save_custom_theme("Jetty", builtin::nord().colors, Appearance::Dark, &[])
        .unwrap();
    for id in ["nord", "nord", &own.id] {
        home.store.set_favorite(id, true).unwrap();
    }
    home.edit("nord", |theme| theme.colors.accent = 0xffcc11);
    assert_eq!(home.store.favorites().unwrap(), ["nord", "jetty"]);
    home.reset("nord").unwrap();
    home.delete("nord").unwrap();
    home.store.restore_theme("nord").unwrap();
    home.delete("jetty").unwrap();
    assert_eq!(home.store.favorites().unwrap(), ["nord"]);
    assert!(!home.store.appearance_directory().exists());
}

#[test]
fn every_catalog_change_a_person_can_see_reaches_an_open_list() {
    let home = Home::with_nord();
    fs::create_dir_all(home.store.config_dir()).unwrap();
    let mut watcher = ThemeWatcher::with_catalog(home.store.clone()).unwrap();
    let mut seen = |what: &str| {
        assert!(watcher.drain_changed().unwrap(), "{what}");
        assert!(!watcher.drain_changed().unwrap(), "{what} was reported twice");
    };
    home.edit("nord", |theme| theme.colors.accent = 0xffcc11);
    seen("a first edit");
    home.edit("nord", |theme| theme.colors.accent = 0xffcc22);
    seen("a second edit");
    let mut theme = home.entry("nord").theme;
    let version = theme.version();
    theme.backgrounds.push("own.png".into());
    home.save(&theme, &[("own.png", b"own")], Some(&version)).unwrap();
    seen("a new picture");
    home.reset("nord").unwrap();
    seen("a reset");
    home.delete("nord").unwrap();
    seen("a hidden theme");
    home.store.restore_theme("nord").unwrap();
    seen("a restored theme");
    home.store.set_favorite("nord", true).unwrap();
    seen("a favorite");
    home.store.apply_theme("nord", None).unwrap();
    seen("a new desktop");
    home.store.lock_appearance().unwrap().undo().unwrap();
    seen("an Undo");
    home.store.reset_appearance(false).unwrap();
    seen("a recovery");
}
