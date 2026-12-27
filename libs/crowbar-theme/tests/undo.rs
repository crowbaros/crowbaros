// SPDX-License-Identifier: MIT
#![cfg(test)]

use crowbar_theme::{
    ThemeStore, builtin,
    cursor::CursorEdits,
    icons::{FolderColor, IconEdits, Treatment},
    lock_screen::LockScreenLayout,
    preferences::{AppearancePreferences, PreferenceEdits},
    store::{AppearanceLock, DesktopChange, SavedAppearance, WallpaperEdit},
    style::{Density, Style, StyleEdits},
    typography::{FontEdits, FontName, TextSize},
    wallpaper::Origin,
};
use proptest::prelude::*;
use std::{fs, io};

const THEMES: [&str; 5] = [
    "nullkeel-dark",
    "nullkeel-light",
    "nord",
    "warm-paper",
    "high-contrast-dark",
];

#[derive(Clone, Debug)]
enum Picture {
    Keep,
    Background(usize, u8),
    Personal(u8),
    Builtin,
}

#[derive(Clone, Debug)]
struct Step {
    theme: Option<usize>,
    picture: Picture,
    preferences: Option<PreferenceEdits>,
}

fn edits() -> impl Strategy<Value = PreferenceEdits> {
    let style = (
        proptest::option::of(prop::sample::select(vec![
            Style::Crowbar,
            Style::Sharp,
            Style::Soft,
            Style::Minimal,
        ])),
        proptest::option::of(prop::sample::select(vec![Density::Compact, Density::Spacious])),
    );
    (
        style,
        proptest::option::of(prop::sample::select(vec!["Manrope", "Inter", "Noto Sans CJK JP"])),
        proptest::option::of(prop::sample::select(Treatment::ALL.to_vec())),
        proptest::option::of(prop::sample::select(FolderColor::ALL.to_vec())),
        proptest::option::of(prop::sample::select(TextSize::STOPS.to_vec())),
        proptest::option::of(any::<bool>()),
        proptest::option::of(prop::sample::select(LockScreenLayout::ALL.to_vec())),
    )
        .prop_map(
            |((style, density), font, treatment, folder, text_size, reduced_motion, lock_layout)| PreferenceEdits {
                visuals: StyleEdits {
                    style,
                    density,
                    ..Default::default()
                },
                typography: FontEdits {
                    interface: font.map(|name| FontName::new(name).unwrap()),
                    monospace: None,
                },
                icons: IconEdits {
                    treatment,
                    folder,
                    apps: None,
                },
                cursor: CursorEdits {
                    family: treatment,
                    size: None,
                },
                text_size,
                reduced_motion,
                lock_layout,
            },
        )
}

fn step() -> impl Strategy<Value = Step> {
    let picture = prop_oneof![
        Just(Picture::Keep),
        (0..2_usize, 0..3_u8).prop_map(|(name, pixel)| Picture::Background(name, pixel)),
        (0..3_u8).prop_map(Picture::Personal),
        Just(Picture::Builtin),
    ];
    (
        proptest::option::of(0..THEMES.len()),
        picture,
        proptest::option::of(edits()),
    )
        .prop_map(|(theme, picture, preferences)| Step {
            theme,
            picture,
            preferences,
        })
}

fn publish(lock: &mut AppearanceLock, step: &Step, copy: u8) -> io::Result<bool> {
    let theme = step.theme.map(|index| builtin::builtin_theme(THEMES[index]).unwrap());
    let shown = theme
        .clone()
        .unwrap_or_else(|| builtin::builtin_theme(lock.current().theme_id()).unwrap());
    let encode = |origin: Origin, pixel| origin.encode(1, 1, [copy; 16], &[pixel; 4]).unwrap();
    let pixels = match step.picture {
        Picture::Background(_, pixel) => encode(Origin::Bundled, pixel),
        Picture::Personal(pixel) => encode(Origin::Personal, pixel),
        _ => Vec::new(),
    };
    let wallpaper = match step.picture {
        Picture::Keep => WallpaperEdit::Keep,
        Picture::Builtin => WallpaperEdit::Builtin,
        Picture::Background(name, _) => WallpaperEdit::Background {
            name: &shown.backgrounds[name],
            pixels: &pixels,
        },
        Picture::Personal(_) => WallpaperEdit::Personal(&pixels),
    };
    let preferences = step.preferences.map(|edits| {
        let mut next = *lock.current().preferences();
        edits.apply(&mut next);
        next
    });
    lock.publish(DesktopChange {
        theme: theme.as_ref(),
        wallpaper,
        preferences,
        ..DesktopChange::default()
    })
}

type Desktop = (
    crowbar_theme::ActiveTheme,
    AppearancePreferences,
    crowbar_theme::ThemeColors,
    Option<Vec<u8>>,
);

fn desktop(saved: &SavedAppearance, store: &ThemeStore) -> Desktop {
    let mut active = saved.active_without_path();
    active.generation = 0;
    (
        active,
        *saved.preferences(),
        saved.colors().clone(),
        saved.wallpaper_bytes(store).unwrap(),
    )
}

fn store(root: &tempfile::TempDir) -> ThemeStore {
    ThemeStore::new(root.path().join("crowbaros"), root.path().join("system"))
}

fn pictures(store: &ThemeStore) -> usize {
    fs::read_dir(store.appearance_directory())
        .unwrap()
        .filter(|entry| {
            entry
                .as_ref()
                .unwrap()
                .path()
                .extension()
                .is_some_and(|ext| ext == "rgba")
        })
        .count()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn every_change_can_be_undone_and_redone_and_leaves_no_picture_behind(
        steps in proptest::collection::vec(step(), 1..12),
    ) {
        let root = tempfile::tempdir().unwrap();
        let store = store(&root);
        for (index, step) in steps.iter().enumerate() {
            let mut lock = store.lock_appearance().unwrap();
            let before = desktop(lock.current(), &store);
            let revision = lock.current().revision();
            let could_undo = lock.current().can_undo();
            let named = step.theme.is_some() || step.preferences.is_some() || !matches!(step.picture, Picture::Keep);
            let changed = publish(&mut lock, step, index as u8).unwrap();
            let after = desktop(lock.current(), &store);
            prop_assert_eq!(lock.current().revision(), revision + u64::from(changed));
            prop_assert_eq!(changed, before != after || (revision == 0 && named));
            prop_assert!(!publish(&mut lock, step, 200).unwrap(), "the same change saved twice");
            prop_assert_eq!(lock.current().revision(), revision + u64::from(changed));
            if before != after {
                let recent = lock.current().recent().to_vec();
                let foretold = lock.current().undone();
                lock.undo().unwrap();
                prop_assert_eq!(foretold.as_ref(), Some(lock.current()));
                prop_assert_eq!(desktop(lock.current(), &store), before);
                lock.undo().unwrap();
                prop_assert_eq!(desktop(lock.current(), &store), after);
                prop_assert_eq!(lock.current().revision(), revision + 3);
                prop_assert_eq!(&lock.current().recent()[0], &recent[0]);
            } else {
                prop_assert_eq!(lock.current().can_undo(), could_undo);
            }
            let saved = lock.current().clone();
            drop(lock);
            prop_assert_eq!(store.display_appearance().unwrap(), saved);
            if store.active_path().exists() {
                prop_assert!(pictures(&store) <= 3);
            }
        }
    }
}

#[test]
fn a_fresh_account_has_nothing_to_undo_until_its_desktop_changes() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let mut lock = store.lock_appearance().unwrap();
    assert!(!lock.current().can_undo());
    assert_eq!(lock.undo().unwrap_err().kind(), io::ErrorKind::InvalidInput);
    assert!(!store.appearance_directory().exists());
    let defaults = desktop(lock.current(), &store);
    assert!(!lock.publish(DesktopChange::default()).unwrap());
    assert!(!store.appearance_directory().exists());
    assert!(
        lock.save_preferences(|_| {}).unwrap(),
        "the first choice is saved even if it is the default"
    );
    assert!(!lock.current().can_undo());
    assert!(!lock.save_preferences(|_| {}).unwrap());
    assert!(lock.save_preferences(|choices| choices.reduced_motion = false).unwrap());
    assert!(lock.current().can_undo());
    lock.undo().unwrap();
    assert_eq!(desktop(lock.current(), &store), defaults);
}

#[test]
fn undo_after_a_reset_brings_the_desktop_back_and_keeps_automation_paused() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let mut lock = store.lock_appearance().unwrap();
    let step = Step {
        theme: Some(2),
        picture: Picture::Personal(7),
        preferences: Some(PreferenceEdits {
            reduced_motion: Some(false),
            text_size: TextSize::new(18),
            ..Default::default()
        }),
    };
    publish(&mut lock, &step, 1).unwrap();
    let mine = desktop(lock.current(), &store);
    drop(lock);
    let mut lock = store.reset_appearance(true).unwrap();
    assert!(lock.current().from_agent());
    assert_eq!(lock.current().theme_id(), "nullkeel-dark");
    assert_eq!(
        lock.current().preferences(),
        &AppearancePreferences {
            reduced_motion: false,
            ..Default::default()
        }
    );
    lock.undo().unwrap();
    assert_eq!(desktop(lock.current(), &store), mine);
    assert_eq!((lock.current().revision(), lock.current().last_reset()), (3, 2));
    assert!(lock.current().automation_paused());
}

#[test]
fn a_missing_earlier_picture_stops_undo_and_nothing_else() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let mut lock = store.lock_appearance().unwrap();
    let personal = |pixel| Step {
        theme: None,
        picture: Picture::Personal(pixel),
        preferences: None,
    };
    publish(&mut lock, &personal(1), 1).unwrap();
    let first = fs::read_dir(store.appearance_directory())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "rgba"))
        .unwrap();
    publish(&mut lock, &personal(2), 2).unwrap();
    fs::remove_file(first).unwrap();
    let before = lock.current().clone();
    assert!(lock.undo().is_err());
    assert_eq!(lock.current(), &before);
    assert_eq!(store.display_appearance().unwrap(), before);
    assert!(publish(&mut lock, &personal(3), 3).unwrap());
    lock.undo().unwrap();
    assert_eq!(lock.current().wallpaper_info(), before.wallpaper_info());
}

#[test]
fn an_unreadable_earlier_desktop_leaves_the_present_one_alone() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    store.apply_theme("nord", None).unwrap();
    store.apply_theme("warm-paper", None).unwrap();
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(store.active_path()).unwrap()).unwrap();
    for damage in [serde_json::json!({"theme": "gone"}), serde_json::json!(7), {
        let mut previous = record["previous"].clone();
        previous["theme"]["id"] = "../nord".into();
        previous
    }] {
        record["previous"] = damage;
        fs::write(store.active_path(), serde_json::to_vec(&record).unwrap()).unwrap();
        let saved = store.display_appearance().unwrap();
        assert_eq!(saved.theme_id(), "warm-paper");
        assert!(!saved.can_undo());
    }
    store.apply_theme("nord", None).unwrap();
    store.lock_appearance().unwrap().undo().unwrap();
    assert_eq!(store.display_appearance().unwrap().theme_id(), "warm-paper");
}
