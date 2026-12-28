// SPDX-License-Identifier: MIT
#![cfg(test)]

use crowbar_theme::{
    ActiveTheme, Theme, ThemeStore, builtin,
    lock_screen::{CardReveal, CardTimeout, ClockDim, LockScreen, LockScreenLayout},
    preferences::{AppearancePreferences, PreferenceEdits, Wallpaper},
    store::{DesktopChange, LockEdit, SavedAppearance, WallpaperEdit},
    wallpaper::{Dim, Fit, HEADER_LEN, Origin, Plain, SetupEdits, Source},
};
use std::{fs, os::unix::fs::symlink, path::PathBuf};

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

    fn change(&self, change: DesktopChange<'_>) -> SavedAppearance {
        let mut lock = self.store.lock_appearance().unwrap();
        assert!(lock.publish(change).unwrap());
        lock.current().clone()
    }

    fn lock(&self, lock: LockEdit<'_>) -> SavedAppearance {
        self.change(DesktopChange {
            lock,
            ..DesktopChange::default()
        })
    }

    fn apply(&self, theme: &Theme) -> SavedAppearance {
        self.change(DesktopChange {
            theme: Some(theme),
            wallpaper: WallpaperEdit::Builtin,
            ..DesktopChange::default()
        })
    }

    fn undo(&self) -> SavedAppearance {
        let mut lock = self.store.lock_appearance().unwrap();
        lock.undo().unwrap();
        lock.current().clone()
    }

    fn pictures(&self) -> Vec<PathBuf> {
        fs::read_dir(self.store.appearance_directory())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "rgba"))
            .collect()
    }
}

fn pixels(origin: Origin, byte: u8) -> Vec<u8> {
    origin.encode(1, 1, [byte; 16], &[byte; 4]).unwrap()
}

fn art(id: &str, file: &str) -> Source {
    Source::Theme {
        id: id.into(),
        file: file.into(),
    }
}

#[test]
fn a_layout_has_one_name_everywhere_it_is_written() {
    assert_eq!(AppearancePreferences::default().lock_layout, LockScreenLayout::Centered);
    let home = Home::new();
    let mut before = AppearancePreferences::default();
    for (layout, name) in LockScreenLayout::ALL
        .into_iter()
        .zip(["centered", "left", "split", "minimal"])
        .rev()
    {
        assert_eq!(layout.to_string(), name);
        assert_eq!(name.parse(), Ok(layout));
        assert_eq!(serde_json::to_value(layout).unwrap(), name);
        let wanted = AppearancePreferences {
            lock_layout: layout,
            ..before
        };
        let edits = PreferenceEdits::between(&before, &wanted);
        assert_eq!(
            serde_json::to_value(edits).unwrap(),
            serde_json::json!({"lock_layout": name})
        );
        edits.apply(&mut before);
        home.store
            .lock_appearance()
            .unwrap()
            .save_preferences(|saved| edits.apply(saved))
            .unwrap();
        let saved = home.store.display_appearance().unwrap();
        assert_eq!(saved.preferences(), &wanted);
        assert_eq!(saved.active_without_path().lock_screen.layout, layout);
    }
    assert!("Centered".parse::<LockScreenLayout>().is_err());
}

#[test]
fn clock_dimming_and_card_edits_round_trip_independently() {
    for percent in 0..=u8::MAX {
        let dim = ClockDim::new(percent);
        let wire = serde_json::json!({"lock_clock_dim": percent});
        let edits = serde_json::from_value::<PreferenceEdits>(wire.clone());
        assert_eq!(dim.is_ok(), percent <= 50);
        assert_eq!(edits.is_ok(), dim.is_ok());
        let Ok(dim) = dim else { continue };
        assert_eq!(serde_json::to_value(edits.unwrap()).unwrap(), wire);
        for timeout in CardTimeout::ALL {
            for reveal in CardReveal::ALL {
                for hide_clock in [true, false] {
                    let wanted = AppearancePreferences {
                        lock_card_timeout: timeout,
                        lock_card_reveal: reveal,
                        lock_clock_dim: dim,
                        lock_hide_clock: hide_clock,
                        ..Default::default()
                    };
                    let mut before = AppearancePreferences::default();
                    let edits = PreferenceEdits::between(&before, &wanted);
                    assert_eq!(edits.lock_card_timeout.is_some(), timeout != CardTimeout::Seconds30);
                    assert_eq!(edits.lock_card_reveal.is_some(), reveal != CardReveal::Both);
                    assert_eq!(edits.lock_clock_dim.is_some(), percent != 0);
                    assert_eq!(edits.lock_hide_clock.is_some(), hide_clock);
                    edits.apply(&mut before);
                    assert_eq!(before, wanted);
                }
            }
        }
    }
}

#[test]
fn a_record_from_before_the_lock_screen_choices_loads_centered_and_following() {
    let home = Home::new();
    home.store.apply_theme("nord", None).unwrap();
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(home.store.active_path()).unwrap()).unwrap();
    assert!(record["desktop"].get("lock_wallpaper").is_none());
    let preferences = record["desktop"]["preferences"].as_object_mut().unwrap();
    for key in [
        "lock_layout",
        "lock_card_timeout",
        "lock_card_reveal",
        "lock_clock_dim",
        "lock_hide_clock",
    ] {
        preferences.remove(key).unwrap();
    }
    fs::write(home.store.active_path(), record.to_string()).unwrap();
    let saved = home.store.saved_appearance().unwrap().unwrap();
    assert_eq!(saved.theme_id(), "nord");
    assert_eq!(saved.active_without_path().lock_screen, LockScreen::default());
    assert_eq!(saved.preferences().lock_card_timeout, CardTimeout::Seconds30);
    assert!(!saved.preferences().lock_hide_clock);
    record["desktop"]["preferences"]["lock_card_timeout"] = serde_json::json!("never");
    fs::write(home.store.active_path(), record.to_string()).unwrap();
    let saved = home.store.saved_appearance().unwrap().unwrap();
    let screen = saved.active_without_path().lock_screen;
    assert_eq!(screen.card_timeout, CardTimeout::Never);
    assert!(!screen.hide_clock);
}

#[test]
fn an_own_wallpaper_stays_through_theme_changes_until_the_lock_screen_follows_again() {
    let photo = pixels(Origin::Personal, 3);
    let theme_art = pixels(Origin::Bundled, 4);
    let own = Source::Added("photo.jpg".into());
    let other = art("nord", "quiet-signal.png");
    let applied = art("tokyo-night", "signal-feather.png");
    for (edit, source, bytes) in [
        (LockEdit::Personal(&photo), None, Some(&photo)),
        (
            LockEdit::Picture {
                source: &own,
                pixels: &photo,
            },
            Some(&own),
            Some(&photo),
        ),
        (
            LockEdit::Picture {
                source: &other,
                pixels: &theme_art,
            },
            Some(&other),
            Some(&theme_art),
        ),
        (
            LockEdit::Picture {
                source: &applied,
                pixels: &theme_art,
            },
            Some(&applied),
            Some(&theme_art),
        ),
        (LockEdit::Plain(Plain::Gradient), None, None),
    ] {
        let home = Home::new();
        home.apply(&builtin::tokyo_night());
        let chosen = home.change(DesktopChange {
            lock: edit,
            lock_setup: SetupEdits {
                fit: Some(Fit::Center),
                dim: Dim::new(35),
                tint: Some(true),
                keep: None,
            },
            ..DesktopChange::default()
        });
        let shown = chosen.lock_wallpaper().unwrap();
        assert_eq!(shown.setup.source.as_ref(), source);
        assert!(chosen.wallpaper().is_default(), "the desktop stays as it is");
        let ground = shown.ground(&builtin::tokyo_night().colors);
        for theme in [builtin::warm_paper(), builtin::tokyo_night(), builtin::nord()] {
            let after = home.apply(&theme);
            assert_eq!(after.lock_wallpaper().as_ref(), Some(&shown));
            assert_eq!(shown.ground(&after.display_colors().colors), ground);
            assert_eq!(after.lock_wallpaper_bytes(&home.store).unwrap().as_ref(), bytes);
        }
        let follows = home.lock(LockEdit::FollowDesktop);
        assert!(follows.active_without_path().lock_screen.follows_desktop());
        assert_eq!(home.undo().lock_wallpaper(), Some(shown));
        assert_eq!(home.undo().lock_wallpaper(), None);
    }
}

#[test]
fn an_own_wallpaper_copies_the_desktop_the_same_change_leaves_and_stores_its_pixels_once() {
    let home = Home::new();
    home.apply(&builtin::nord());
    let picture = pixels(Origin::Bundled, 7);
    let theme = builtin::tokyo_night();
    let saved = home.change(DesktopChange {
        theme: Some(&theme),
        wallpaper: WallpaperEdit::Background {
            name: "nightwatch.png",
            pixels: &picture,
        },
        setup: SetupEdits {
            fit: Some(Fit::Fit),
            ..SetupEdits::default()
        },
        lock: LockEdit::Own,
        lock_setup: SetupEdits {
            dim: Dim::new(20),
            ..SetupEdits::default()
        },
        ..DesktopChange::default()
    });
    let own = saved.lock_wallpaper().unwrap();
    assert_eq!(own.setup.source, Some(art("tokyo-night", "nightwatch.png")));
    assert_eq!(own.setup.adjustments.fit, Fit::Fit);
    assert_eq!(own.setup.adjustments.dim.percent(), 20);
    assert_eq!(saved.wallpaper().adjustments.dim.percent(), 0);
    assert_eq!(saved.lock_wallpaper_bytes(&home.store).unwrap(), Some(picture));
    assert_eq!(home.pictures().len(), 1);
    let info = saved.lock_wallpaper_info().unwrap();
    assert_eq!(own.artwork(info), Some(("tokyo-night", "nightwatch.png")));
    let before = home.undo();
    assert_eq!((before.theme_id(), before.lock_wallpaper()), ("nord", None));
}

#[test]
fn a_copy_names_built_in_artwork_only_when_the_theme_really_shows_it() {
    let home = Home::new();
    home.store.reset_appearance(false).unwrap();
    let saved = home.lock(LockEdit::Own);
    let own = saved.lock_wallpaper().unwrap();
    assert_eq!(own.builtin, Wallpaper::SignalFeather);
    assert_eq!(own.setup.source, Some(art("nullkeel-dark", "signal-feather.png")));
    assert_eq!(saved.lock_wallpaper_info(), None);

    let folder = home.store.user_themes_dir().join("harbor");
    let harbor = Theme {
        id: "harbor".into(),
        backgrounds: vec!["signal-feather.png".into()],
        ..builtin::nord()
    };
    fs::create_dir_all(folder.join("backgrounds")).unwrap();
    fs::write(folder.join("theme.json"), serde_json::to_vec(&harbor).unwrap()).unwrap();
    fs::write(folder.join("backgrounds/signal-feather.png"), b"other artwork").unwrap();
    home.apply(&harbor);
    home.lock(LockEdit::FollowDesktop);
    let own = home.lock(LockEdit::Own).lock_wallpaper().unwrap();
    assert_eq!((own.builtin, own.setup.source), (Wallpaper::SignalFeather, None));
}

#[test]
fn a_reset_centers_the_lock_screen_and_follows_the_desktop_and_undo_brings_the_choice_back() {
    let home = Home::new();
    let photo = pixels(Origin::Personal, 5);
    let mine = home.change(DesktopChange {
        preferences: Some(AppearancePreferences {
            lock_layout: LockScreenLayout::Minimal,
            ..Default::default()
        }),
        lock: LockEdit::Personal(&photo),
        ..DesktopChange::default()
    });
    for _ in 0..2 {
        home.store.reset_appearance(false).unwrap();
        let saved = home.store.display_appearance().unwrap();
        assert_eq!(saved.active_without_path().lock_screen, LockScreen::default());
    }
    let back = home.undo();
    assert_eq!(
        back.active_without_path().lock_screen,
        mine.active_without_path().lock_screen
    );
    assert_eq!(back.lock_wallpaper_bytes(&home.store).unwrap(), Some(photo));
}

#[test]
fn a_damaged_lock_screen_picture_never_stops_the_desktop_or_another_choice() {
    for damage in ["missing", "header", "short", "pixels", "link", "symlink"] {
        let home = Home::new();
        let photo = pixels(Origin::Personal, 6);
        home.apply(&builtin::nord());
        let chosen = home.lock(LockEdit::Personal(&photo));
        let path = chosen.lock_wallpaper_file(&home.store).unwrap();
        let external = home.root.path().join("unrelated");
        fs::write(&external, &photo).unwrap();
        match damage {
            "missing" => fs::remove_file(&path).unwrap(),
            "header" => fs::write(&path, b"damaged").unwrap(),
            "short" => fs::write(&path, &photo[..photo.len() - 1]).unwrap(),
            "pixels" => fs::write(&path, pixels(Origin::Personal, 8)).unwrap(),
            "link" => fs::hard_link(&path, home.root.path().join("linked")).unwrap(),
            _ => {
                fs::remove_file(&path).unwrap();
                symlink(&external, &path).unwrap();
            }
        }
        let saved = home.store.saved_appearance().unwrap().unwrap();
        assert_eq!(saved, chosen, "{damage}");
        assert_eq!(home.store.load_active().theme_id, "nord", "{damage}");
        assert!(saved.lock_wallpaper_bytes(&home.store).is_err(), "{damage}");
        assert_eq!(
            home.apply(&builtin::warm_paper()).lock_wallpaper(),
            chosen.lock_wallpaper()
        );
        assert_eq!(home.undo().theme_id(), "nord", "{damage}");
        assert_eq!(home.lock(LockEdit::FollowDesktop).lock_wallpaper(), None);
        assert_eq!(home.undo().lock_wallpaper(), chosen.lock_wallpaper(), "{damage}");
        home.store.reset_appearance(false).unwrap();
        assert_eq!(home.undo().theme_id(), "nord", "{damage}");
        let repaired = home.lock(LockEdit::Personal(&photo));
        assert_eq!(repaired.lock_wallpaper_bytes(&home.store).unwrap(), Some(photo.clone()));
        assert_eq!(fs::read(&external).unwrap(), photo);
    }
}

fn again(picture: &[u8]) -> Vec<u8> {
    let mut same = picture.to_vec();
    same[HEADER_LEN - 1] ^= 1;
    same
}

#[test]
fn a_picture_with_a_damaged_header_is_written_again_when_it_is_chosen_again() {
    let home = Home::new();
    let photo = pixels(Origin::Personal, 6);
    let chosen = home.lock(LockEdit::Personal(&photo));
    let mut damaged = photo.clone();
    damaged[HEADER_LEN - 1] ^= 2;
    fs::write(chosen.lock_wallpaper_file(&home.store).unwrap(), damaged).unwrap();
    let photo = again(&photo);
    let repaired = home.lock(LockEdit::Personal(&photo));
    assert_eq!(repaired.lock_wallpaper_bytes(&home.store).unwrap(), Some(photo));
}

#[test]
fn the_same_picture_of_another_theme_has_a_revision_of_its_own() {
    let home = Home::new();
    let picture = pixels(Origin::Bundled, 6);
    home.change(DesktopChange {
        wallpaper: WallpaperEdit::Picture {
            source: &art("dusk", "isle.webp"),
            pixels: &picture,
        },
        ..DesktopChange::default()
    });
    let saved = home.lock(LockEdit::Picture {
        source: &art("dawn", "isle.webp"),
        pixels: &again(&picture),
    });
    let lock = saved.lock_wallpaper_info().unwrap();
    assert_ne!(saved.wallpaper_info().unwrap().revision, lock.revision);
    assert_eq!(
        saved.lock_wallpaper().unwrap().artwork(lock),
        Some(("dawn", "isle.webp"))
    );
}

#[test]
fn a_lock_screen_wallpaper_this_build_cannot_read_follows_the_desktop() {
    let home = Home::new();
    home.store.apply_theme("nord", None).unwrap();
    home.lock(LockEdit::Personal(&pixels(Origin::Personal, 6)));
    let record: serde_json::Value = serde_json::from_slice(&fs::read(home.store.active_path()).unwrap()).unwrap();
    let own = &record["desktop"]["lock_wallpaper"];
    let edited = |at: &str, value: serde_json::Value| {
        let mut own = own.clone();
        assert_ne!(own.pointer(at), Some(&value));
        let (parent, key) = at.rsplit_once('/').unwrap();
        own.pointer_mut(parent).unwrap()[key] = value;
        own
    };
    for damage in [
        serde_json::json!(7),
        serde_json::json!({"scene": "dawn"}),
        edited("/picture/id", "../photo".into()),
        edited("/picture/info/revision", "newest".into()),
        edited("/picture/info/width", 0.into()),
        edited("/picture/info/height", 100_000.into()),
        edited("/picture/info/reduced_from", serde_json::json!([1, 0])),
        edited("/setup/keep", false.into()),
        edited("/setup/plain", serde_json::json!({"kind": "solid"})),
    ] {
        let mut record = record.clone();
        record["desktop"]["lock_wallpaper"] = damage;
        fs::write(home.store.active_path(), record.to_string()).unwrap();
        let saved = home.store.saved_appearance().unwrap().unwrap();
        assert_eq!((saved.theme_id(), saved.lock_wallpaper()), ("nord", None), "{record}");
        assert!(saved.can_undo());
        home.lock(LockEdit::Plain(Plain::Solid));
    }
}

#[test]
fn a_lock_screen_picture_says_where_its_pixels_come_from() {
    let home = Home::new();
    let bundled = pixels(Origin::Bundled, 1);
    let personal = pixels(Origin::Personal, 1);
    let theme = art("nord", "quiet-signal.png");
    let added = Source::Added("photo.jpg".into());
    let mut lock = home.store.lock_appearance().unwrap();
    for edit in [
        LockEdit::Personal(&bundled),
        LockEdit::Personal(b"not pixels"),
        LockEdit::Picture {
            source: &theme,
            pixels: &personal,
        },
        LockEdit::Picture {
            source: &added,
            pixels: &bundled,
        },
    ] {
        let change = DesktopChange {
            lock: edit,
            ..DesktopChange::default()
        };
        assert!(lock.publish(change).is_err());
    }
    assert_eq!(lock.current().revision(), 0);
    assert!(!home.store.appearance_directory().exists());
}

#[test]
fn the_names_of_pictures_on_the_lock_screen_stay_taken_until_undo_cannot_return_to_them() {
    let home = Home::new();
    home.apply(&builtin::warm_paper());
    let source = art("nord", "quiet-signal.png");
    let picture = pixels(Origin::Bundled, 2);
    let taken = |saved: &SavedAppearance| {
        assert_eq!(
            saved.wallpaper_sources().any(|shown| *shown == source),
            saved.shown_backgrounds("nord").contains(&"quiet-signal.png".into())
        );
        saved.wallpaper_sources().any(|shown| *shown == source)
    };
    let shown = home.lock(LockEdit::Picture {
        source: &source,
        pixels: &picture,
    });
    assert!(taken(&shown));
    assert!(taken(&home.lock(LockEdit::Plain(Plain::Solid))));
    assert!(!taken(&home.lock(LockEdit::FollowDesktop)));
}

#[test]
fn an_edited_fit_of_a_following_lock_screen_leaves_the_desktop_alone() {
    let home = Home::new();
    let photo = pixels(Origin::Personal, 9);
    home.change(DesktopChange {
        wallpaper: WallpaperEdit::Personal(&photo),
        setup: SetupEdits {
            tint: Some(true),
            ..SetupEdits::default()
        },
        ..DesktopChange::default()
    });
    let before = home.store.display_appearance().unwrap();
    let after = home.change(DesktopChange {
        lock_setup: SetupEdits {
            dim: Dim::new(60),
            ..SetupEdits::default()
        },
        ..DesktopChange::default()
    });
    let desktop = |saved: &SavedAppearance| ActiveTheme {
        lock_screen: LockScreen::default(),
        generation: 0,
        ..saved.active_without_path()
    };
    assert_eq!(desktop(&after), desktop(&before));
    let own = after.lock_wallpaper().unwrap();
    assert_eq!(own.setup.adjustments.dim.percent(), 60);
    assert!(own.setup.adjustments.tint);
    assert_eq!(after.lock_wallpaper_bytes(&home.store).unwrap(), Some(photo));
    let keep = DesktopChange {
        lock_setup: SetupEdits {
            keep: Some(false),
            ..SetupEdits::default()
        },
        ..DesktopChange::default()
    };
    assert!(!home.store.lock_appearance().unwrap().publish(keep).unwrap());
}
