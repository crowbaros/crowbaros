// SPDX-License-Identifier: MIT

use super::{Fixture, ONE_BLUE_PIXEL_PNG, ONE_ORANGE_PIXEL_PNG, theme};
use crate::{
    ErrorKind,
    appearance::{
        AppearanceChange, ThemeTrial, WallpaperAddArgs, WallpaperChange, WallpaperKind, add_wallpaper, apply, get,
        keep_generated,
        library::{Picture, PictureUse, WorkingTheme, delete_theme},
        list_wallpapers, remove_wallpaper, set_personal_wallpaper, undo, wallpapers,
    },
};
use crowbar_theme::{
    builtin,
    store::{DesktopChange, LockEdit, SavedAppearance},
    wallpaper::{Dim, Fit, Origin, Plain, SetupEdits, Source},
};
use proptest::prelude::*;
use serde_json::json;
use std::{fs, path::Path};

fn show(name: &str) -> AppearanceChange {
    AppearanceChange {
        wallpaper: Some(WallpaperChange::from(name.to_owned())),
        ..Default::default()
    }
}

fn adjust(setup: SetupEdits) -> AppearanceChange {
    AppearanceChange {
        setup,
        ..Default::default()
    }
}

fn keep(on: bool) -> AppearanceChange {
    adjust(SetupEdits {
        keep: Some(on),
        ..Default::default()
    })
}

impl Fixture {
    fn add(&self, name: &str, image: &[u8]) -> Source {
        let path = self.picture(name, image);
        let args = WallpaperAddArgs { path, generated: false };
        add_wallpaper(&self.paths, &args).unwrap()
    }

    fn saved(&self) -> SavedAppearance {
        self.paths.theme_store().saved_appearance().unwrap().unwrap()
    }

    fn shows(&self) -> Option<String> {
        get(&self.paths).unwrap().wallpaper_choice
    }
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn adding_copies_a_picture_once_and_never_touches_the_original_or_the_desktop() {
    let fx = Fixture::new();
    let folder = fx.paths.pictures_dir().to_owned();
    let first = fx.add("Lake.png", &ONE_BLUE_PIXEL_PNG);
    assert_eq!(first, Source::Added("Lake.png".into()));
    assert_eq!(
        fx.add("Lake.png", &ONE_BLUE_PIXEL_PNG),
        first,
        "the same picture is not copied twice"
    );
    assert_eq!(fx.add("Other.png", &ONE_BLUE_PIXEL_PNG), first);
    let second = fx.add("Lake.png", &ONE_ORANGE_PIXEL_PNG);
    assert_eq!(second, Source::Added("Lake-2.png".into()));
    assert_eq!(names(&folder), ["Lake-2.png", "Lake.png"]);
    assert_eq!(fs::read(folder.join("Lake.png")).unwrap(), ONE_BLUE_PIXEL_PNG);
    assert_eq!(fs::read(fx.root.join("Lake.png")).unwrap(), ONE_ORANGE_PIXEL_PNG);
    assert!(fx.paths.theme_store().saved_appearance().unwrap().is_none());
    let wrong_name = fx.add("photo.jpg", &[&ONE_BLUE_PIXEL_PNG[..], b"\0"].concat());
    assert_eq!(
        wrong_name,
        Source::Added("photo.png".into()),
        "the name follows the contents"
    );
}

#[test]
fn a_picture_the_desktop_cannot_show_is_refused_with_a_reason_and_leaves_nothing_behind() {
    let fx = Fixture::new();
    let huge = {
        let mut header = ONE_BLUE_PIXEL_PNG.to_vec();
        header[16..20].copy_from_slice(&9000_u32.to_be_bytes());
        header[20..24].copy_from_slice(&9000_u32.to_be_bytes());
        let checksum = png_checksum(&header[12..29]);
        header[29..33].copy_from_slice(&checksum.to_be_bytes());
        header
    };
    for (name, bytes, reason) in [
        ("notes.png", b"not a picture".to_vec(), "damaged or not a PNG"),
        ("cut.png", ONE_BLUE_PIXEL_PNG[..50].to_vec(), "damaged"),
        ("huge.png", huge, "40 megapixels"),
    ] {
        let path = fx.picture(name, &bytes);
        let error = add_wallpaper(&fx.paths, &WallpaperAddArgs { path, generated: false }).unwrap_err();
        assert_eq!(error.kind, ErrorKind::InvalidInput, "{name}");
        assert!(error.message.contains(reason), "{name}: {}", error.message);
    }
    for path in ["relative.png".into(), fx.root.join("missing.png"), fx.root.clone()] {
        assert!(add_wallpaper(&fx.paths, &WallpaperAddArgs { path, generated: false }).is_err());
    }
    assert!(names(fx.paths.pictures_dir()).is_empty());
}

#[test]
fn only_a_file_the_list_shows_counts_as_the_same_picture() {
    let fx = Fixture::new();
    for generated in [false, true] {
        let folder = if generated {
            fx.paths.pictures_dir().join("Generated")
        } else {
            fx.paths.pictures_dir().to_owned()
        };
        fs::create_dir_all(&folder).unwrap();
        for name in [".hidden.png", "backup.bak", ".wallpaper-a1b2", "photo", "two..dots.png"] {
            fs::write(folder.join(name), ONE_BLUE_PIXEL_PNG).unwrap();
        }
        std::os::unix::fs::symlink(folder.join(".hidden.png"), folder.join("link.png")).unwrap();
        let path = fx.picture("Lake.png", &ONE_BLUE_PIXEL_PNG);
        let added = add_wallpaper(&fx.paths, &WallpaperAddArgs { path, generated }).unwrap();
        assert_eq!(added.file(), "Lake.png");
        let listed = |source: &Source| wallpapers(&fx.paths).iter().any(|file| file.places.contains(source));
        assert!(listed(&added));
        apply(&fx.paths, &show(&added.to_string())).unwrap();
        assert_eq!(fx.shows(), Some(added.to_string()));
        for hidden in ["backup.bak", "photo", "link.png"] {
            let source = match &added {
                Source::Generated(_) => Source::Generated(hidden.into()),
                _ => Source::Added(hidden.into()),
            };
            assert!(!listed(&source));
            assert!(remove_wallpaper(&fx.paths, &source).is_err(), "{hidden}");
            assert!(apply(&fx.paths, &show(&source.to_string())).is_err(), "{hidden}");
        }
        remove_wallpaper(&fx.paths, &added).unwrap();
    }
}

#[test]
fn a_picture_with_the_longest_name_can_be_added_twice_chosen_and_removed() {
    let fx = Fixture::new();
    for stem in ["n".repeat(251), format!("{}é", "漢".repeat(83))] {
        let mut added = Vec::new();
        for picture in 0_u8..3 {
            let bytes = [&ONE_BLUE_PIXEL_PNG[..], stem.as_bytes(), &[picture]].concat();
            added.push(fx.add(&format!("{stem}.png"), &bytes));
        }
        for (number, source) in added.iter().enumerate() {
            let ending = if number == 0 {
                ".png".to_owned()
            } else {
                format!("-{}.png", number + 1)
            };
            assert!(stem.starts_with(source.file().strip_suffix(&ending).unwrap()));
            apply(&fx.paths, &show(&source.to_string())).unwrap();
            assert_eq!(fx.shows(), Some(source.to_string()));
            remove_wallpaper(&fx.paths, source).unwrap();
        }
    }
    assert!(names(fx.paths.pictures_dir()).is_empty());
}

#[test]
fn every_one_of_the_persons_pictures_is_listed_however_many_there_are() {
    let fx = Fixture::new();
    let folder = fx.paths.pictures_dir();
    fs::create_dir_all(folder).unwrap();
    for index in 0..2500 {
        fs::write(folder.join(format!("{index}.png")), format!("{index:04}")).unwrap();
    }
    let files = wallpapers(&fx.paths);
    assert_eq!(files.iter().filter(|file| file.is_added()).count(), 2500);
}

#[test]
fn a_large_picture_is_saved_smaller_and_remembers_its_own_size() {
    let fx = Fixture::new();
    let wide = fx.root.join("Wide.png");
    image::RgbImage::from_pixel(5000, 10, image::Rgb([9, 80, 120]))
        .save(&wide)
        .unwrap();
    let source = add_wallpaper(
        &fx.paths,
        &WallpaperAddArgs {
            path: wide.clone(),
            generated: false,
        },
    )
    .unwrap();
    let info = |fx: &Fixture| fx.saved().wallpaper_info().unwrap().clone();
    apply(&fx.paths, &show(&source.to_string())).unwrap();
    let saved = info(&fx);
    assert!(saved.width < 5000);
    assert_eq!(saved.own_size(), (5000, 10));
    let store = fx.paths.theme_store();
    let colors = crowbar_theme::ActiveTheme::fallback().colors;
    store
        .save_custom_theme("Wide", colors, crowbar_theme::Appearance::Dark, &[wide])
        .unwrap();
    apply(&fx.paths, &theme("wide")).unwrap();
    assert_eq!(info(&fx).own_size(), (5000, 10));
    let small = fx.add("Small.png", &ONE_BLUE_PIXEL_PNG);
    apply(&fx.paths, &show(&small.to_string())).unwrap();
    assert_eq!((info(&fx).own_size(), info(&fx).reduced_from), ((1, 1), None));
}

#[test]
fn a_picture_with_the_same_saved_pixels_as_the_last_one_still_brings_its_own_size() {
    let fx = Fixture::new();
    let plain = |name: &str, width, height| {
        let path = fx.root.join(name);
        image::RgbImage::from_pixel(width, height, image::Rgb([9, 80, 120]))
            .save(&path)
            .unwrap();
        let args = WallpaperAddArgs { path, generated: false };
        (add_wallpaper(&fx.paths, &args).unwrap(), (width, height))
    };
    let pictures = [plain("Wide.png", 5000, 10), plain("Wider.png", 10_000, 20)];
    let mut pixels = Vec::new();
    for (source, own) in pictures.iter().chain(&pictures) {
        apply(&fx.paths, &show(&source.to_string())).unwrap();
        let saved = fx.saved().wallpaper_info().unwrap().clone();
        assert_eq!(saved.own_size(), *own, "{source}");
        pixels.push(((saved.width, saved.height), fx.pixels().unwrap()));
    }
    pixels.dedup();
    assert_eq!(pixels.len(), 1, "both are saved as the same pixels");
    let ((width, height), rgba) = &pixels[0];
    set_personal_wallpaper(&fx.paths, &fx.revision(), (*width, *height), *width, *height, rgba).unwrap();
    assert_eq!(fx.saved().wallpaper_info().unwrap().own_size(), (*width, *height));
    let (source, own) = &pictures[1];
    apply(&fx.paths, &show(&source.to_string())).unwrap();
    assert_eq!(fx.saved().wallpaper_info().unwrap().own_size(), *own);
}

#[test]
fn the_built_in_wallpaper_is_still_named_when_another_theme_is_applied_around_it() {
    for reset in [false, true] {
        let fx = Fixture::new();
        fx.save_own_themes();
        if reset {
            apply(&fx.paths, &theme("nord")).unwrap();
            fx.run("appearance", "reset", json!({})).unwrap();
        }
        let named = fx.shows();
        assert_eq!(named.as_deref(), Some("nullkeel-dark/signal-feather.png"));
        apply(&fx.paths, &keep(true)).unwrap();
        for id in ["fixture", "nord", "plain", "nullkeel-dark"] {
            let shown = apply(&fx.paths, &theme(id)).unwrap().appearance;
            assert_eq!(shown.wallpaper_choice, named, "{id}, reset {reset}");
            assert_eq!(shown.wallpaper_origin, WallpaperKind::BuiltIn);
            let list = fx.run("wallpaper", "list", json!({})).unwrap();
            let shown = list["shown"].as_str().unwrap();
            let entries = list["wallpapers"].as_array().unwrap();
            assert!(entries.iter().any(|entry| entry["wallpaper"] == shown), "{id}: {shown}");
        }
        apply(&fx.paths, &theme("fixture")).unwrap();
        apply(&fx.paths, &keep(false)).unwrap();
        assert_eq!(fx.shows(), named, "letting go leaves the wallpaper");
        apply(&fx.paths, &theme("nord")).unwrap();
        assert!(fx.shows().unwrap().starts_with("nord/"));
    }
}

fn png_checksum(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0xedb8_8320 & 0_u32.wrapping_sub(crc & 1))
        })
    })
}

#[test]
fn every_picture_is_listed_once_with_the_applied_theme_first() {
    let fx = Fixture::new();
    fx.save_own_themes();
    apply(&fx.paths, &theme("fixture")).unwrap();
    fx.add("Mine.png", &[&ONE_BLUE_PIXEL_PNG[..], b"mine"].concat());
    let generated = fx.paths.pictures_dir().join("Generated");
    fs::create_dir_all(&generated).unwrap();
    fs::write(generated.join("dawn.png"), [&ONE_BLUE_PIXEL_PNG[..], b"made"].concat()).unwrap();
    fs::write(fx.paths.pictures_dir().join("notes.txt"), "no picture").unwrap();
    fs::write(fx.paths.pictures_dir().join(".hidden.png"), ONE_BLUE_PIXEL_PNG).unwrap();
    std::os::unix::fs::symlink("/etc/hostname", fx.paths.pictures_dir().join("link.png")).unwrap();
    let files = wallpapers(&fx.paths);
    let ids: Vec<_> = files.iter().map(|file| file.source().to_string()).collect();
    assert_eq!(
        &ids[..4],
        [
            "fixture/first.png",
            "fixture/second.png",
            "@generated/dawn.png",
            "@added/Mine.png"
        ]
    );
    assert_eq!(
        files.len(),
        4,
        "the shipped pictures of this fixture have the same bytes"
    );
    let mut places: Vec<_> = files.iter().flat_map(|file| &file.places).collect();
    let listed = places.len();
    places.sort();
    places.dedup();
    assert_eq!(places.len(), listed);
    for theme in builtin::builtin_themes() {
        for name in &theme.backgrounds {
            let place = Source::Theme {
                id: theme.id.clone(),
                file: name.clone(),
            };
            assert_eq!(
                files.iter().filter(|file| file.places.contains(&place)).count(),
                1,
                "{place}"
            );
        }
    }
    let list = fx.run("wallpaper", "list", json!({})).unwrap();
    assert_eq!(list["shown"], "fixture/first.png");
    assert_eq!(list["wallpapers"][0]["wallpaper"], "@solid");
    assert!(!list.to_string().contains(fx.root.to_str().unwrap()));
}

#[test]
fn a_picture_of_another_theme_leaves_the_theme_alone_and_goes_with_the_next_one() {
    let fx = Fixture::new();
    fx.save_own_themes();
    apply(&fx.paths, &theme("nord")).unwrap();
    let chosen = apply(&fx.paths, &show("fixture/first.png")).unwrap();
    assert_eq!(chosen.appearance.theme_id, "nord");
    assert!(!chosen.appearance.theme_changed && !chosen.appearance.wallpaper_pinned);
    assert_eq!(chosen.appearance.selected_background, None);
    assert_eq!(fx.shows().as_deref(), Some("fixture/first.png"));
    assert_eq!(fx.pixels().unwrap(), super::BLUE);
    assert!(
        !apply(&fx.paths, &show("fixture/first.png")).unwrap().changed,
        "it is on the desktop already"
    );
    apply(&fx.paths, &theme("nord")).unwrap();
    assert_eq!(
        fx.shows().as_deref(),
        Some("fixture/first.png"),
        "the same theme leaves the choice"
    );
    apply(&fx.paths, &theme("tokyo-night")).unwrap();
    assert!(fx.shows().unwrap().starts_with("tokyo-night/"));
    undo(&fx.paths, None).unwrap();
    assert_eq!(fx.shows().as_deref(), Some("fixture/first.png"));
    assert_eq!(fx.pixels().unwrap(), super::BLUE);
}

#[test]
fn a_kept_wallpaper_of_any_kind_stays_through_theme_changes_until_it_follows_again() {
    let fx = Fixture::new();
    fx.save_own_themes();
    fx.add("Mine.png", &[&ONE_BLUE_PIXEL_PNG[..], b"mine"].concat());
    for choice in [
        "nord/quiet-signal.png",
        "fixture/first.png",
        "@added/Mine.png",
        "@gradient",
        "@solid",
    ] {
        apply(&fx.paths, &theme("nord")).unwrap();
        apply(&fx.paths, &show(choice)).unwrap();
        apply(&fx.paths, &keep(true)).unwrap();
        let (pixels, ground) = (fx.pixels(), fx.saved().active_without_path().ground());
        for id in ["nullkeel-light", "fixture", "tokyo-night"] {
            apply(&fx.paths, &theme(id)).unwrap();
            assert_eq!(fx.shows().as_deref(), Some(choice), "{choice} under {id}");
            assert_eq!(fx.pixels(), pixels);
            assert_eq!(fx.saved().active_without_path().ground(), ground);
        }
        let follow = AppearanceChange {
            wallpaper: Some(WallpaperChange::Follow),
            ..Default::default()
        };
        let followed = apply(&fx.paths, &follow).unwrap().appearance;
        assert!(!followed.wallpaper_pinned);
        assert!(fx.shows().unwrap().starts_with("tokyo-night/"), "{choice}");
    }
}

#[test]
fn a_picture_kept_on_a_trip_to_another_theme_is_the_themes_own_again_after_it() {
    let fx = Fixture::new();
    fx.save_own_themes();
    let home = AppearanceChange {
        theme: Some("fixture".into()),
        ..show("fixture/first.png")
    };
    apply(&fx.paths, &home).unwrap();
    let before = fx.saved();
    for change in [keep(true), theme("nord"), theme("fixture"), keep(false)] {
        apply(&fx.paths, &change).unwrap();
        assert_eq!(fx.shows().as_deref(), Some("fixture/first.png"));
        assert_eq!(fx.pixels().unwrap(), super::BLUE);
    }
    let after = fx.saved();
    assert_eq!(after.wallpaper(), before.wallpaper());
    assert_eq!(after.background(), Some("first.png"));
    assert_eq!(after.wallpaper_info(), before.wallpaper_info());
    let shown = get(&fx.paths).unwrap();
    assert_eq!(shown.selected_background.as_deref(), Some("first.png"));
    assert_eq!(shown.background_revision, shown.wallpaper_revision);
    apply(&fx.paths, &theme("nord")).unwrap();
    assert!(fx.shows().unwrap().starts_with("nord/"), "it left with its theme");
}

#[test]
fn the_list_names_the_wallpaper_on_the_desktop_only_while_it_has_it() {
    let fx = Fixture::new();
    let draw = |name: &str, color| {
        let path = fx.root.join(name);
        image::RgbImage::from_pixel(9, 9, image::Rgb(color))
            .save(&path)
            .unwrap();
        path
    };
    let path = draw("Mine.png", [9, 80, 120]);
    let own = add_wallpaper(&fx.paths, &WallpaperAddArgs { path, generated: false }).unwrap();
    let store = fx.paths.theme_store();
    let colors = builtin::nord().colors;
    let reef = draw("reef.png", [200, 90, 10]);
    let dark = crowbar_theme::Appearance::Dark;
    store.save_custom_theme("Reef", colors, dark, &[reef]).unwrap();
    let shown = || {
        let list = list_wallpapers(&fx.paths).unwrap();
        let listed = |id: &String| list.wallpapers.iter().any(|entry| entry.wallpaper == *id);
        assert!(list.shown.as_ref().is_none_or(listed));
        list.shown
    };
    for wallpaper in ["@gradient", "@added/Mine.png", "reef/reef.png"] {
        apply(&fx.paths, &show(wallpaper)).unwrap();
        assert_eq!(shown().as_deref(), Some(wallpaper));
    }
    let version = store.get_theme("reef").unwrap().version();
    delete_theme(&fx.paths, "reef", &version).unwrap();
    assert_eq!(fx.shows().as_deref(), Some("reef/reef.png"));
    assert_eq!(shown(), None);
    apply(&fx.paths, &show("@added/Mine.png")).unwrap();
    remove_wallpaper(&fx.paths, &own).unwrap();
    assert_eq!(shown(), None);
}

#[test]
fn a_new_picture_never_takes_the_name_of_one_the_lock_screen_still_shows() {
    let fx = Fixture::new();
    let own = fx.add("Dune.png", &ONE_BLUE_PIXEL_PNG);
    let pixels = Origin::Personal.encode(1, 1, [7; 16], &[7; 4]).unwrap();
    let publish = |lock| {
        let change = DesktopChange {
            lock,
            ..DesktopChange::default()
        };
        let mut writer = fx.paths.theme_store().lock_appearance().unwrap();
        assert!(writer.publish(change).unwrap());
    };
    publish(LockEdit::Picture {
        source: &own,
        pixels: &pixels,
    });
    remove_wallpaper(&fx.paths, &own).unwrap();
    assert_eq!(
        fx.add("Dune.png", &ONE_ORANGE_PIXEL_PNG),
        Source::Added("Dune-2.png".into())
    );
    publish(LockEdit::FollowDesktop);
    publish(LockEdit::Own);
    assert_eq!(fx.add("Dune.png", &ONE_BLUE_PIXEL_PNG), own);
}

#[test]
fn a_theme_applied_with_keep_leaves_the_wallpaper_that_was_on_show() {
    let fx = Fixture::new();
    fx.save_own_themes();
    fx.add("Mine.png", &[&ONE_BLUE_PIXEL_PNG[..], b"mine"].concat());
    let switch = AppearanceChange {
        setup: keep(true).setup,
        ..theme("tokyo-night")
    };
    let first = get(&fx.paths).unwrap();
    let kept = apply(&fx.paths, &switch).unwrap().appearance;
    assert_eq!(
        (kept.theme_id.as_str(), kept.wallpaper),
        ("tokyo-night", first.wallpaper)
    );
    assert_eq!((fx.shows(), fx.pixels()), (first.wallpaper_choice, None));
    for choice in ["fixture/first.png", "@added/Mine.png", "@gradient"] {
        apply(&fx.paths, &theme("nord")).unwrap();
        apply(&fx.paths, &show(choice)).unwrap();
        apply(&fx.paths, &keep(false)).unwrap();
        let ground = || fx.saved().active_without_path().ground();
        let (pixels, colors) = (fx.pixels(), ground());
        let kept = apply(&fx.paths, &switch).unwrap().appearance;
        assert!(kept.wallpaper_pinned && kept.theme_id == "tokyo-night");
        assert_eq!(kept.wallpaper_choice.as_deref(), Some(choice));
        assert_eq!((fx.pixels(), ground()), (pixels, colors));
    }
}

#[test]
fn a_kept_built_in_wallpaper_keeps_the_name_it_was_shown_by() {
    let fx = Fixture::new();
    fx.save_own_themes();
    apply(&fx.paths, &theme("plain")).unwrap();
    apply(&fx.paths, &keep(true)).unwrap();
    assert_eq!(fx.shows(), None, "a theme without pictures has no name for it");
    apply(&fx.paths, &theme("nullkeel-light")).unwrap();
    let named = fx.shows();
    assert_eq!(named.as_deref(), Some("nullkeel-light/signal-feather.png"));
    apply(&fx.paths, &theme("nullkeel-dark")).unwrap();
    assert_eq!(fx.shows(), named);
}

#[test]
fn following_the_theme_replaces_any_wallpaper_that_is_not_its_own() {
    let fx = Fixture::new();
    fx.save_own_themes();
    let follow = AppearanceChange {
        wallpaper: Some(WallpaperChange::Follow),
        ..Default::default()
    };
    for choice in ["fixture/first.png", "@solid"] {
        apply(&fx.paths, &theme("nord")).unwrap();
        apply(&fx.paths, &show(choice)).unwrap();
        apply(&fx.paths, &follow).unwrap();
        assert!(fx.shows().unwrap().starts_with("nord/"), "{choice}");
        let refused = apply(&fx.paths, &follow).unwrap_err();
        assert_eq!(refused.kind, ErrorKind::InvalidInput);
    }
    fx.pin([44; 4]);
    apply(&fx.paths, &keep(false)).unwrap();
    apply(&fx.paths, &follow).unwrap();
    assert!(fx.shows().unwrap().starts_with("nord/"));
}

#[test]
fn a_plain_wallpaper_takes_the_colors_of_each_theme_unless_it_is_kept() {
    let fx = Fixture::new();
    apply(&fx.paths, &theme("nord")).unwrap();
    let plain = apply(&fx.paths, &show("@gradient")).unwrap();
    assert_eq!(plain.appearance.wallpaper_origin, WallpaperKind::Plain);
    assert!(!plain.appearance.custom_wallpaper);
    assert_eq!(plain.revision.wallpaper_file(&fx.paths), None);
    let ground = |fx: &Fixture| fx.saved().active_without_path().ground().unwrap();
    let of = |id: &str| {
        let theme = fx.paths.theme_store().get_theme(id).unwrap();
        Plain::Gradient.ground(&theme.colors)
    };
    assert_eq!(ground(&fx), of("nord"));
    apply(&fx.paths, &theme("nullkeel-light")).unwrap();
    assert_eq!(ground(&fx), of("nullkeel-light"));
    apply(&fx.paths, &keep(true)).unwrap();
    apply(&fx.paths, &theme("nord")).unwrap();
    assert_eq!(ground(&fx), of("nullkeel-light"));
    let released = apply(&fx.paths, &keep(false)).unwrap();
    assert!(!released.appearance.wallpaper_pinned);
    assert_eq!(ground(&fx), of("nord"), "letting go returns to the theme's colors");
    undo(&fx.paths, None).unwrap();
    assert_eq!(ground(&fx), of("nullkeel-light"));
}

#[test]
fn a_theme_on_trial_shows_what_applying_it_would() {
    let fx = Fixture::new();
    fx.save_own_themes();
    apply(&fx.paths, &theme("nord")).unwrap();
    apply(
        &fx.paths,
        &adjust(SetupEdits {
            fit: Some(Fit::Fit),
            dim: Dim::new(25),
            ..Default::default()
        }),
    )
    .unwrap();
    for (choice, kept) in [
        ("@gradient", false),
        ("@gradient", true),
        ("fixture/first.png", false),
        ("fixture/first.png", true),
        ("quiet-signal.png", true),
    ] {
        apply(&fx.paths, &show(choice)).unwrap();
        apply(&fx.paths, &keep(kept)).unwrap();
        let trial = ThemeTrial::stage(&fx.paths, "tokyo-night", None).unwrap();
        let tried = trial.active();
        let shows_saved = trial.keeps_photo();
        let applied = apply(&fx.paths, &theme("tokyo-night")).unwrap();
        let active = fx.saved().active_without_path();
        assert_eq!(
            tried.wallpaper.plain.map(|plain| plain.kind),
            active.wallpaper.plain.map(|plain| plain.kind)
        );
        assert_eq!(tried.ground(), active.ground(), "{choice} {kept}");
        assert_eq!(tried.wallpaper.adjustments, active.wallpaper.adjustments);
        assert_eq!(tried.veil(), active.veil());
        assert_eq!(
            shows_saved || tried.ground().is_some(),
            kept || choice == "@gradient",
            "{choice} {kept}"
        );
        assert_eq!(applied.appearance.wallpaper_pinned, kept);
        undo(&fx.paths, None).unwrap();
    }
}

#[test]
fn only_the_persons_own_pictures_move_to_the_trash_and_the_desktop_keeps_its_picture() {
    let fx = Fixture::new();
    let own = fx.add("Mine.png", &ONE_BLUE_PIXEL_PNG);
    apply(&fx.paths, &show("@added/Mine.png")).unwrap();
    let shown = fx.pixels();
    remove_wallpaper(&fx.paths, &own).unwrap();
    assert!(names(fx.paths.pictures_dir()).is_empty());
    assert_eq!(names(&fx.paths.trash.join("files")), ["Mine.png"]);
    assert_eq!(fx.pixels(), shown);
    apply(&fx.paths, &keep(true)).unwrap();
    assert_eq!(fx.pixels(), shown);
    assert_eq!(
        remove_wallpaper(&fx.paths, &own).unwrap_err().kind,
        ErrorKind::InvalidInput
    );
    assert_eq!(
        apply(&fx.paths, &show("@added/Mine.png")).unwrap_err().kind,
        ErrorKind::InvalidInput
    );
    for id in ["nord/quiet-signal.png", "@added/../Mine.png", "../x.png", "@solid"] {
        let refused = fx.run("wallpaper", "remove", json!({ "wallpaper": id })).unwrap_err();
        assert_eq!(refused.kind, ErrorKind::InvalidInput, "{id}");
    }
}

#[test]
fn a_new_picture_never_takes_a_name_the_desktop_or_undo_still_uses() {
    let fx = Fixture::new();
    let first = fx.add("Dune.png", &ONE_BLUE_PIXEL_PNG);
    apply(&fx.paths, &show(&first.to_string())).unwrap();
    remove_wallpaper(&fx.paths, &first).unwrap();
    let second = fx.add("Dune.png", &ONE_ORANGE_PIXEL_PNG);
    assert_eq!(second, Source::Added("Dune-2.png".into()));
    apply(&fx.paths, &show(&second.to_string())).unwrap();
    remove_wallpaper(&fx.paths, &second).unwrap();
    let third = fx.add("Dune.png", &[&ONE_BLUE_PIXEL_PNG[..], b"third"].concat());
    assert_eq!(
        third,
        Source::Added("Dune-3.png".into()),
        "Undo returns to the first one"
    );
    let generated = fx.root.join("Dune.png");
    let args = WallpaperAddArgs {
        path: generated,
        generated: true,
    };
    let generated = add_wallpaper(&fx.paths, &args).unwrap();
    assert_eq!(
        generated,
        Source::Generated("Dune.png".into()),
        "another folder has its own names"
    );
}

#[test]
fn a_generated_picture_is_kept_under_the_words_it_was_made_from() {
    let fx = Fixture::new();
    let made = |image: &[u8]| -> Picture {
        let mut theme = WorkingTheme::blank();
        theme
            .picture(&fx.paths, &fx.picture("artwork.png", image), PictureUse::Add)
            .unwrap();
        theme.pictures()[0].clone()
    };
    let kept = keep_generated(
        &fx.paths,
        &made(&ONE_BLUE_PIXEL_PNG),
        "A misty coast at sunrise, soft light and gulls",
    )
    .unwrap();
    assert_eq!(kept, Source::Generated("a-misty-coast-at-sunrise.png".into()));
    assert!(fx.paths.pictures_dir().join("Generated").join(kept.file()).is_file());
    let nameless = made(&ONE_ORANGE_PIXEL_PNG);
    assert_eq!(
        keep_generated(&fx.paths, &nameless, "北欧").unwrap(),
        Source::Generated("wallpaper.png".into())
    );
    assert!(fx.paths.theme_store().saved_appearance().unwrap().is_none());
}

#[test]
fn the_agent_and_the_command_line_reach_every_adjustment() {
    let fx = Fixture::new();
    let set = fx
        .run(
            "wallpaper",
            "adjust",
            json!({"fit":"center","dim":30,"tint":true,"keep":true}),
        )
        .unwrap();
    assert_eq!(
        set["wallpaper_adjustments"],
        json!({"fit":"center","dim":30,"tint":true})
    );
    assert_eq!(set["wallpaper_pinned"], true);
    for bad in [
        json!({}),
        json!({"dim":81}),
        json!({"dim":null}),
        json!({"fit":"stretch"}),
        json!({"zoom":2}),
    ] {
        assert_eq!(
            fx.run("wallpaper", "adjust", bad).unwrap_err().kind,
            ErrorKind::InvalidInput
        );
    }
    let solid = fx.run("wallpaper", "set", json!({"background":"@solid"})).unwrap();
    assert_eq!(
        (&solid["wallpaper_choice"], &solid["wallpaper_origin"]),
        (&json!("@solid"), &json!("plain"))
    );
    let path = fx.picture("Dune.png", &ONE_BLUE_PIXEL_PNG);
    let added = fx
        .run("wallpaper", "add", json!({"path":path,"generated":true}))
        .unwrap();
    assert_eq!(added, json!({"wallpaper":"@generated/Dune.png"}));
    let shown = fx
        .run("wallpaper", "set", json!({"background":added["wallpaper"]}))
        .unwrap();
    assert_eq!(shown["wallpaper_choice"], "@generated/Dune.png");
    assert_eq!(
        shown["wallpaper_pinned"], true,
        "choosing a picture leaves whether it stays alone"
    );
    for bad in [
        "@pattern",
        "@added/none.png",
        "none/none.png",
        "none.png",
        "../etc/passwd",
    ] {
        assert!(
            fx.run("wallpaper", "set", json!({ "background": bad })).is_err(),
            "{bad}"
        );
    }
    let reset = fx.run("appearance", "reset", json!({})).unwrap();
    assert_eq!(
        reset["wallpaper_adjustments"],
        json!({"fit":"fill","dim":0,"tint":false})
    );
}

fn any_step() -> impl Strategy<Value = AppearanceChange> {
    prop_oneof![
        prop::sample::select(vec!["nord", "nullkeel-light", "fixture"]).prop_map(theme),
        prop::sample::select(vec![
            "@solid",
            "@gradient",
            "fixture/second.png",
            "nord/quiet-signal.png"
        ])
        .prop_map(show),
        any::<bool>().prop_map(keep),
        (0_u8..=80, any::<bool>()).prop_map(|(dim, tint)| adjust(SetupEdits {
            dim: Dim::new(dim),
            tint: Some(tint),
            ..Default::default()
        })),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn undo_restores_the_whole_wallpaper_after_any_change(steps in prop::collection::vec(any_step(), 1..6)) {
        let fx = Fixture::new();
        fx.save_own_themes();
        apply(&fx.paths, &theme("nord")).unwrap();
        for step in steps {
            let before = (fx.saved().wallpaper().clone(), fx.pixels(), fx.saved().theme_id().to_owned());
            if apply(&fx.paths, &step).unwrap().changed {
                let after = (fx.saved().wallpaper().clone(), fx.pixels(), fx.saved().theme_id().to_owned());
                undo(&fx.paths, None).unwrap();
                prop_assert_eq!(&(fx.saved().wallpaper().clone(), fx.pixels(), fx.saved().theme_id().to_owned()), &before);
                undo(&fx.paths, None).unwrap();
                prop_assert_eq!((fx.saved().wallpaper().clone(), fx.pixels(), fx.saved().theme_id().to_owned()), after);
            }
        }
    }
}
