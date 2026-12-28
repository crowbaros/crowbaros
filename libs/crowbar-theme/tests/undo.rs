// SPDX-License-Identifier: MIT
#![cfg(test)]

use crowbar_theme::{
    ThemeStore, builtin,
    cursor::CursorEdits,
    icons::{FolderColor, IconEdits, Treatment},
    lock_screen::{CardReveal, CardTimeout, ClockDim, LockScreenLayout, LockWallpaper},
    preferences::{AppearancePreferences, PreferenceEdits},
    store::{AppearanceLock, DesktopChange, LockEdit, SavedAppearance, WallpaperEdit},
    style::{Density, Style, StyleEdits},
    typography::{FontEdits, FontName, TextSize},
    wallpaper::{Dim, Fit, Origin, Plain, SetupEdits, Source},
};
use proptest::prelude::*;
use std::{collections::BTreeSet, fs, io};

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
    Plain(Plain),
    Builtin,
}

#[derive(Clone, Debug, Default)]
enum Lock {
    #[default]
    Keep,
    FollowDesktop,
    Own,
    Personal(u8),
    Theme(usize, usize, u8),
    Plain(Plain),
}

#[derive(Clone, Debug)]
struct Step {
    theme: Option<usize>,
    picture: Picture,
    setup: SetupEdits,
    preferences: Option<PreferenceEdits>,
    lock: Lock,
    lock_setup: SetupEdits,
}

impl Default for Step {
    fn default() -> Self {
        Self {
            theme: None,
            picture: Picture::Keep,
            setup: SetupEdits::default(),
            preferences: None,
            lock: Lock::Keep,
            lock_setup: SetupEdits::default(),
        }
    }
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
    let lock = (
        proptest::option::of(prop::sample::select(LockScreenLayout::ALL.to_vec())),
        proptest::option::of(prop::sample::select(CardTimeout::ALL.to_vec())),
        proptest::option::of(prop::sample::select(CardReveal::ALL.to_vec())),
        proptest::option::of((0..=ClockDim::MAX).prop_map(|dim| ClockDim::new(dim).unwrap())),
        proptest::option::of(any::<bool>()),
    );
    (
        style,
        proptest::option::of(prop::sample::select(vec!["Manrope", "Inter", "Noto Sans CJK JP"])),
        proptest::option::of(prop::sample::select(Treatment::ALL.to_vec())),
        proptest::option::of(prop::sample::select(FolderColor::ALL.to_vec())),
        proptest::option::of(prop::sample::select(TextSize::STOPS.to_vec())),
        proptest::option::of(any::<bool>()),
        lock,
    )
        .prop_map(
            |(
                (style, density),
                font,
                treatment,
                folder,
                text_size,
                reduced_motion,
                (lock_layout, lock_card_timeout, lock_card_reveal, lock_clock_dim, lock_hide_clock),
            )| PreferenceEdits {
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
                lock_card_timeout,
                lock_card_reveal,
                lock_clock_dim,
                lock_hide_clock,
            },
        )
}

fn setup() -> impl Strategy<Value = SetupEdits> {
    let edits = (
        proptest::option::of(prop::sample::select(Fit::ALL.to_vec())),
        proptest::option::of((0..3_u8).prop_map(|step| Dim::new(step * 40).unwrap())),
        proptest::option::of(any::<bool>()),
        proptest::option::of(any::<bool>()),
    )
        .prop_map(|(fit, dim, tint, keep)| SetupEdits { fit, dim, tint, keep });
    prop_oneof![2 => Just(SetupEdits::default()), 1 => edits]
}

fn lock_edit() -> impl Strategy<Value = Lock> {
    prop_oneof![
        3 => Just(Lock::Keep),
        1 => Just(Lock::FollowDesktop),
        2 => Just(Lock::Own),
        1 => (0..3_u8).prop_map(Lock::Personal),
        1 => (0..THEMES.len(), 0..2_usize, 0..3_u8).prop_map(|(theme, name, pixel)| Lock::Theme(theme, name, pixel)),
        1 => prop::sample::select(Plain::ALL.to_vec()).prop_map(Lock::Plain),
    ]
}

fn step() -> impl Strategy<Value = Step> {
    let picture = prop_oneof![
        Just(Picture::Keep),
        (0..2_usize, 0..3_u8).prop_map(|(name, pixel)| Picture::Background(name, pixel)),
        (0..3_u8).prop_map(Picture::Personal),
        prop::sample::select(Plain::ALL.to_vec()).prop_map(Picture::Plain),
        Just(Picture::Builtin),
    ];
    (
        proptest::option::of(0..THEMES.len()),
        picture,
        setup(),
        proptest::option::of(edits()),
        lock_edit(),
        setup(),
    )
        .prop_map(|(theme, picture, setup, preferences, lock, lock_setup)| Step {
            theme,
            picture,
            setup,
            preferences,
            lock,
            lock_setup,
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
        Picture::Plain(kind) => WallpaperEdit::Plain(kind),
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
    let own_pixels = match step.lock {
        Lock::Personal(pixel) => encode(Origin::Personal, pixel),
        Lock::Theme(_, _, pixel) => encode(Origin::Bundled, pixel),
        _ => Vec::new(),
    };
    let source = match step.lock {
        Lock::Theme(theme, name, _) => art(theme, name),
        _ => Source::Added("unused.png".into()),
    };
    let own = match step.lock {
        Lock::Keep => LockEdit::Keep,
        Lock::FollowDesktop => LockEdit::FollowDesktop,
        Lock::Own => LockEdit::Own,
        Lock::Personal(_) => LockEdit::Personal(&own_pixels),
        Lock::Theme(..) => LockEdit::Picture {
            source: &source,
            pixels: &own_pixels,
        },
        Lock::Plain(kind) => LockEdit::Plain(kind),
    };
    lock.publish(DesktopChange {
        theme: theme.as_ref(),
        wallpaper,
        setup: step.setup,
        preferences,
        lock: own,
        lock_setup: step.lock_setup,
    })
}

fn art(theme: usize, name: usize) -> Source {
    let theme = builtin::builtin_theme(THEMES[theme]).unwrap();
    Source::Theme {
        file: theme.backgrounds[name].clone(),
        id: theme.id,
    }
}

type Desktop = (
    crowbar_theme::ActiveTheme,
    AppearancePreferences,
    crowbar_theme::ThemeColors,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
);

type OwnLock = Option<(LockWallpaper, Option<Vec<u8>>)>;

fn own_lock(saved: &SavedAppearance, store: &ThemeStore) -> OwnLock {
    let own = saved.lock_wallpaper()?;
    Some((own, saved.lock_wallpaper_bytes(store).unwrap()))
}

fn assert_lock(step: &Step, before: &OwnLock, saved: &SavedAppearance, store: &ThemeStore) {
    let after = own_lock(saved, store);
    let setup = SetupEdits {
        keep: None,
        ..step.lock_setup
    };
    if matches!(step.lock, Lock::Keep | Lock::FollowDesktop) && setup == SetupEdits::default() {
        let expected = before.clone().filter(|_| matches!(step.lock, Lock::Keep));
        assert_eq!(after, expected, "only an edit of the lock screen changes it");
        return;
    }
    let (own, pixels) = after.expect("the lock screen has its own wallpaper");
    let colors = saved.display_colors().colors;
    let desktop = saved.active_without_path();
    let kept = before.as_ref().filter(|_| !matches!(step.lock, Lock::FollowDesktop));
    let mut expected = kept.map_or(&desktop.wallpaper, |(own, _)| &own.setup).clone();
    setup.apply(&mut expected);
    assert_eq!(own.setup.adjustments, expected.adjustments);
    assert!(own.setup.keep);
    let shown = pixels
        .as_ref()
        .map(|bytes| crowbar_theme::wallpaper::decode(bytes).unwrap().1[0]);
    match step.lock {
        Lock::Personal(pixel) => assert_eq!((shown, own.setup.plain, own.setup.source), (Some(pixel), None, None)),
        Lock::Theme(theme, name, pixel) => {
            assert_eq!((shown, own.setup.plain), (Some(pixel), None));
            assert_eq!(own.setup.source, Some(art(theme, name)));
        }
        Lock::Plain(kind) => assert_eq!((shown, own.ground(&colors)), (None, Some(kind.ground(&colors)))),
        Lock::Keep | Lock::FollowDesktop | Lock::Own => match kept {
            Some((was, bytes)) => {
                assert_eq!(
                    (&own.setup.plain, &own.setup.source),
                    (&was.setup.plain, &was.setup.source)
                );
                assert_eq!((own.builtin, &pixels), (was.builtin, bytes));
            }
            None => {
                assert_eq!(own.ground(&colors), desktop.ground());
                assert_eq!(own.builtin, desktop.builtin_wallpaper);
                assert_eq!(pixels, saved.wallpaper_bytes(store).unwrap());
                assert_eq!(saved.lock_wallpaper_file(store), saved.wallpaper_file(store));
            }
        },
    }
}

fn desktop(saved: &SavedAppearance, store: &ThemeStore) -> Desktop {
    let mut active = saved.active_without_path();
    active.generation = 0;
    (
        active,
        *saved.preferences(),
        saved.colors().clone(),
        saved.wallpaper_bytes(store).unwrap(),
        saved.lock_wallpaper_bytes(store).unwrap(),
    )
}

fn store(root: &tempfile::TempDir) -> ThemeStore {
    ThemeStore::new(root.path().join("crowbaros"), root.path().join("system"))
}

fn pictures(store: &ThemeStore) -> BTreeSet<String> {
    let Ok(folder) = fs::read_dir(store.appearance_directory()) else {
        return BTreeSet::new();
    };
    folder
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".rgba"))
        .collect()
}

fn named(store: &ThemeStore) -> BTreeSet<String> {
    let Ok(bytes) = fs::read(store.active_path()) else {
        return BTreeSet::new();
    };
    let record: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    ["desktop", "previous"]
        .into_iter()
        .flat_map(|desktop| ["wallpaper", "lock_wallpaper"].map(|shown| format!("/{desktop}/{shown}/picture/id")))
        .filter_map(|pointer| Some(format!("wallpaper-{}.rgba", record.pointer(&pointer)?.as_str()?)))
        .collect()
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
            let chosen = step.theme.is_some()
                || step.preferences.is_some()
                || !matches!(step.picture, Picture::Keep)
                || !matches!(step.lock, Lock::Keep)
                || step.setup != SetupEdits::default()
                || step.lock_setup != SetupEdits::default();
            let was_locked = own_lock(lock.current(), &store);
            let replaced = named(&store);
            let changed = publish(&mut lock, step, index as u8).unwrap();
            assert_lock(step, &was_locked, lock.current(), &store);
            if changed {
                prop_assert_eq!(pictures(&store), &named(&store) | &replaced);
            }
            let after = desktop(lock.current(), &store);
            prop_assert_eq!(lock.current().revision(), revision + u64::from(changed));
            prop_assert_eq!(changed, before != after || (revision == 0 && chosen));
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
            prop_assert!(pictures(&store).is_superset(&named(&store)));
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
            lock_layout: Some(LockScreenLayout::Split),
            ..Default::default()
        }),
        lock: Lock::Theme(1, 0, 9),
        lock_setup: SetupEdits {
            dim: Dim::new(40),
            ..Default::default()
        },
        ..Step::default()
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
    assert_eq!(lock.current().lock_wallpaper(), None);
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
        picture: Picture::Personal(pixel),
        ..Step::default()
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
