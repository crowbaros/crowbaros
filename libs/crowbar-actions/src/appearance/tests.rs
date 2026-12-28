// SPDX-License-Identifier: MIT

mod live;
mod lock_screen;
mod trials;
mod wallpapers;

use super::{
    library::{open_theme, save_theme},
    *,
};
use crate::dispatch::run_json;
use crate::error::{ActionError, ErrorKind};
use crowbar_theme::{
    preferences::PreferenceEdits,
    store::{Application, WallpaperEdit},
    style::{Density, Style, StyleEdits},
};
use proptest::prelude::*;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{MetadataExt, symlink},
    path::PathBuf,
};
use tempfile::TempDir;

struct Fixture {
    root: PathBuf,
    paths: AppearancePaths,
    _dir: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_owned();
        let art = root.join("art");
        fs::create_dir_all(root.join("system-themes")).unwrap();
        fs::create_dir_all(&art).unwrap();
        for name in crowbar_theme::builtin::builtin_themes()
            .iter()
            .flat_map(|theme| &theme.backgrounds)
        {
            let image = if name == "nightwatch.png" {
                ONE_BLUE_PIXEL_PNG
            } else {
                ONE_ORANGE_PIXEL_PNG
            };
            fs::write(art.join(name), image).unwrap();
        }
        let store = crowbar_theme::ThemeStore::new(root.join("xdg/crowbaros"), root.join("system-themes"));
        Self {
            paths: AppearancePaths::from(&store.with_fixture_art(art)),
            root,
            _dir: dir,
        }
    }

    fn run(&self, thing: &str, act: &str, args: Value) -> Result<Value, ActionError> {
        run_json(thing, act, args, &self.paths).map(|(_, value)| value)
    }

    fn revision(&self) -> AppearanceRevision {
        load_for_edit(&self.paths).unwrap().0
    }

    fn picture(&self, name: &str, image: &[u8]) -> PathBuf {
        let path = self.root.join(name);
        fs::write(&path, image).unwrap();
        path
    }

    fn save_own_themes(&self) {
        let pictures = [
            self.picture("first.png", &ONE_BLUE_PIXEL_PNG),
            self.picture("second.png", &ONE_ORANGE_PIXEL_PNG),
        ];
        let colors = crowbar_theme::builtin::nord().colors;
        let store = self.paths.theme_store();
        let dark = crowbar_theme::Appearance::Dark;
        store
            .save_custom_theme("Fixture", colors.clone(), dark, &pictures)
            .unwrap();
        store.save_custom_theme("Plain", colors, dark, &[]).unwrap();
    }

    fn pin(&self, pixel: [u8; 4]) {
        set_personal_wallpaper(&self.paths, &self.revision(), (1, 1), 1, 1, &pixel).unwrap();
    }

    fn pixels(&self) -> Option<Vec<u8>> {
        let store = self.paths.theme_store();
        let bytes = store.display_appearance().unwrap().wallpaper_bytes(&store).unwrap()?;
        Some(crowbar_theme::wallpaper::decode(&bytes).unwrap().1.to_vec())
    }

    fn palettes(&self) -> [String; 4] {
        [
            self.paths.xdg_config_dir().join("foot/theme.ini"),
            self.paths.config_dir().join("ghostty.conf"),
            self.paths.xdg_config_dir().join("gtk-3.0/colors.css"),
            self.paths.xdg_config_dir().join("gtk-4.0/colors.css"),
        ]
        .map(|path| fs::read_to_string(path).unwrap())
    }
}

fn theme(id: &str) -> AppearanceChange {
    AppearanceChange {
        theme: Some(id.into()),
        ..Default::default()
    }
}

fn wallpaper(name: &str) -> AppearanceChange {
    AppearanceChange {
        wallpaper: Some(WallpaperChange::Background(name.into())),
        ..Default::default()
    }
}

fn themed(id: &str, name: &str) -> AppearanceChange {
    AppearanceChange {
        theme: Some(id.into()),
        ..wallpaper(name)
    }
}

fn motion(reduced: bool) -> AppearanceChange {
    AppearanceChange {
        preferences: PreferenceEdits {
            reduced_motion: Some(reduced),
            ..Default::default()
        },
        ..Default::default()
    }
}

const BLUE: [u8; 4] = [10, 100, 200, 255];
const ORANGE: [u8; 4] = [200, 100, 10, 255];

pub(super) const ONE_BLUE_PIXEL_PNG: [u8; 70] = [
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 31, 21, 196,
    137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 224, 74, 57, 241, 31, 0, 3, 232, 2, 54, 156, 126, 74, 199, 0, 0, 0,
    0, 73, 69, 78, 68, 174, 66, 96, 130,
];

pub(super) const ONE_ORANGE_PIXEL_PNG: [u8; 70] = [
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 31, 21, 196,
    137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 56, 145, 194, 245, 31, 0, 5, 100, 2, 54, 221, 224, 203, 169, 0, 0,
    0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

#[test]
fn every_reader_returns_the_defaults_without_creating_files() {
    let fx = Fixture::new();
    let dark = crowbar_theme::builtin::nullkeel_dark();
    let expected = json!({
        "revision": 0, "theme_id": "nullkeel-dark", "theme_name": "Nullkeel Dark", "appearance": "dark",
        "theme_changed": false, "accent": crowbar_theme::hex(dark.colors.accent), "contrast_adjusted": false,
        "background": "signal-feather.png", "background_revision": null, "selected_background": "signal-feather.png",
        "wallpaper": "signal-feather", "wallpaper_origin": "built-in", "wallpaper_revision": null,
        "wallpaper_pinned": false, "custom_wallpaper": false,
        "wallpaper_choice": "nullkeel-dark/signal-feather.png",
        "wallpaper_adjustments": {"fit": "fill", "dim": 0, "tint": false},
        "lock_screen": {
            "layout": "centered", "card_timeout": "30s", "card_reveal": "both", "clock_dim": 0, "hide_clock": false,
            "follows_desktop": true, "wallpaper": "signal-feather",
            "wallpaper_origin": "built-in", "wallpaper_revision": null, "wallpaper_choice": "nullkeel-dark/signal-feather.png",
            "wallpaper_adjustments": {"fit": "fill", "dim": 0, "tint": false}
        },
        "visuals": {
            "style": "crowbar", "density": "comfortable", "corners": "inherit", "frame_border": "inherit",
            "bar_and_dock": "inherit"
        },
        "typography": {"interface": "Manrope", "monospace": "IBM Plex Mono"},
        "text_size": 13,
        "icons": {"treatment": "outline", "folder": "accent", "apps": "own"},
        "cursor": {"family": "outline", "size": 24},
        "reduced_motion": true,
        "apps": {"foot": "new-window", "ghostty": "not-configured"},
        "can_undo": false, "changed_by_agent": false, "automation_paused": false
    });
    assert_eq!(serde_json::to_value(get(&fx.paths).unwrap()).unwrap(), expected);
    assert_eq!(fx.run("appearance", "get", json!({})).unwrap(), expected);
    assert_eq!(fx.run("theme", "list", json!({})).unwrap()["active"], expected);
    let (revision, active) = load_for_edit(&fx.paths).unwrap();
    assert_eq!(revision.choice().revision(), 0);
    assert!(revision.uses_builtin_wallpaper());
    assert_eq!(active.theme_id, "nullkeel-dark");
    assert!(!fx.paths.config_dir().exists());
}

#[test]
fn one_change_saves_a_theme_a_wallpaper_and_preferences_in_one_revision() {
    let fx = Fixture::new();
    let saved = fx
        .run(
            "appearance",
            "set",
            json!({
                "theme": "nullkeel-light", "wallpaper": "nightwatch.png", "reduced_motion": false, "text_size": 16,
                "visuals": {"style": "sharp", "density": "compact"},
                "typography": {"interface": "Inter"},
                "icons": {"treatment": "solid", "apps": "crowbaros-tela"}, "cursor": {"size": 32}
            }),
        )
        .unwrap();
    assert_eq!(saved["revision"], 1);
    assert_eq!(saved["theme_id"], "nullkeel-light");
    assert_eq!(saved["appearance"], "light");
    assert_eq!(saved["selected_background"], "nightwatch.png");
    assert_eq!(saved["wallpaper_origin"], "bundled");
    assert_eq!(saved["visuals"]["style"], "sharp");
    assert_eq!(saved["visuals"]["bar_and_dock"], "inherit");
    assert_eq!(
        saved["typography"],
        json!({"interface":"Inter","monospace":"IBM Plex Mono"})
    );
    assert_eq!(
        saved["icons"],
        json!({"treatment":"solid","folder":"accent","apps":"crowbaros-tela"})
    );
    assert_eq!(saved["cursor"], json!({"family":"outline","size":32}));
    assert_eq!(saved["text_size"], 16);
    assert_eq!(saved["reduced_motion"], false);
    assert_eq!(saved["can_undo"], true);
    assert_eq!(saved["applications"]["revision"], 1);
    assert_eq!(fx.pixels().unwrap(), BLUE);
    assert!(fx.palettes()[1].contains("background = #f4f7f9"));

    let dense = fx
        .run("appearance", "set", json!({"visuals":{"density":"spacious"}}))
        .unwrap();
    let mut expected = saved["visuals"].clone();
    expected["density"] = "spacious".into();
    assert_eq!(dense["visuals"], expected);
    for field in [
        "theme_id",
        "wallpaper_revision",
        "typography",
        "icons",
        "cursor",
        "text_size",
        "reduced_motion",
    ] {
        assert_eq!(dense[field], saved[field], "{field}");
    }
}

#[test]
fn a_change_that_names_nothing_or_something_unknown_saves_nothing() {
    let fx = Fixture::new();
    assert!(AppearanceChange::default().is_empty());
    let error = apply(&fx.paths, &AppearanceChange::default()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::InvalidInput);
    for invalid in [
        json!({}),
        json!({"expected_revision": 0}),
        json!({"theme": null}),
        json!({"theme": "light"}),
        json!({"theme": "../nord"}),
        json!({"wallpaper": "signal-feather"}),
        json!({"theme": "nord", "wallpaper": "../nightwatch.png"}),
        json!({"visuals": {}}),
        json!({"visuals": null}),
        json!({"visuals": {"density": null}}),
        json!({"visuals": {"style": "glass"}}),
        json!({"visuals": {"opacity": "tinted"}}),
        json!({"typography": {"lock_interface": true}}),
        json!({"icons": {"reset": "both"}}),
        json!({"cursor": {"lock_size": true}}),
        json!({"text_size": 17}),
        json!({"studio": true}),
        json!({"high_contrast": true}),
        json!({"accent": "#ff8c42"}),
        json!({"apps": {"foot": "always-dark"}}),
    ] {
        let error = fx.run("appearance", "set", invalid.clone()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::InvalidInput, "{invalid}");
    }
    assert!(!fx.paths.config_dir().exists());
}

#[test]
fn an_unreadable_or_newer_desktop_blocks_reads_and_changes_but_not_a_reset() {
    let fx = Fixture::new();
    let store = fx.paths.theme_store();
    apply(&fx.paths, &theme("nord")).unwrap();
    let file = store.active_path();
    let mut newer: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    newer["schema_version"] = 99.into();
    for bytes in [b"not valid json".to_vec(), serde_json::to_vec(&newer).unwrap()] {
        fs::write(&file, &bytes).unwrap();
        assert_eq!(get(&fx.paths).unwrap_err().kind, ErrorKind::CorruptState);
        assert_eq!(load_for_edit(&fx.paths).unwrap_err().kind, ErrorKind::CorruptState);
        assert_eq!(store.load_active(), crowbar_theme::ActiveTheme::fallback());
        for result in [apply(&fx.paths, &theme("nullkeel-light")), undo(&fx.paths, None)] {
            assert_eq!(result.unwrap_err().kind, ErrorKind::CorruptState);
        }
        assert_eq!(sync_apps(&fx.paths).unwrap_err().kind, ErrorKind::CorruptState);
        assert_eq!(fs::read(&file).unwrap(), bytes);
        let safe = reset(&fx.paths).unwrap();
        assert_eq!(safe.appearance.theme_id, "nullkeel-dark");
        assert!(!safe.appearance.can_undo);
        apply(&fx.paths, &theme("nord")).unwrap();
    }
}

#[test]
fn linked_desktops_are_refused_without_touching_the_target() {
    let fx = Fixture::new();
    let store = fx.paths.theme_store();
    apply(&fx.paths, &theme("nord")).unwrap();
    let file = fx.root.join("other");
    let active = store.active_path();
    fs::rename(&active, &file).unwrap();
    let bytes = fs::read(&file).unwrap();
    for hard in [false, true] {
        if hard {
            fs::hard_link(&file, &active).unwrap();
        } else {
            symlink(&file, &active).unwrap();
        }
        assert_eq!(get(&fx.paths).unwrap_err().kind, ErrorKind::CorruptState);
        let error = apply(&fx.paths, &theme("tokyo-night")).unwrap_err();
        assert_eq!(error.kind, ErrorKind::CorruptState);
        assert_eq!(fs::read(&file).unwrap(), bytes);
        fs::remove_file(&active).unwrap();
    }
}

#[test]
fn a_theme_change_keeps_a_pinned_picture_until_the_person_names_a_background() {
    let fx = Fixture::new();
    fx.save_own_themes();
    apply(&fx.paths, &themed("fixture", "second.png")).unwrap();
    fx.pin([61, 75, 37, 255]);
    for id in ["plain", "fixture"] {
        let saved = apply(&fx.paths, &theme(id)).unwrap().appearance;
        assert_eq!(saved.theme_id, id);
        assert_eq!(saved.wallpaper_origin, WallpaperKind::Personal);
        assert_eq!(saved.selected_background, None);
        assert_eq!(fx.pixels().unwrap(), [61, 75, 37, 255]);
    }
    let before = get(&fx.paths).unwrap();
    assert_eq!(before.background.as_deref(), Some("second.png"));
    assert_eq!(
        cycle_background_result(&fx.paths).unwrap_err().kind,
        ErrorKind::Conflict
    );
    assert_eq!(get(&fx.paths).unwrap(), before);
    let saved = apply(&fx.paths, &wallpaper("first.png")).unwrap().appearance;
    assert!(!saved.wallpaper_pinned);
    assert_eq!(saved.selected_background.as_deref(), Some("first.png"));
    assert_eq!(fx.pixels().unwrap(), BLUE);
}

#[test]
fn pin_and_follow_return_to_the_themes_own_picture_without_exposing_the_source() {
    let fx = Fixture::new();
    fx.save_own_themes();
    let photo = fx.picture("family-portrait.png", &ONE_BLUE_PIXEL_PNG);
    apply(&fx.paths, &themed("fixture", "second.png")).unwrap();
    let pinned = fx.run("wallpaper", "pin", json!({"path":photo})).unwrap();
    assert_eq!(pinned["wallpaper_pinned"], true);
    assert_eq!(pinned["wallpaper_origin"], "personal");
    assert_eq!(pinned["revision"], 2);
    assert!(pinned["selected_background"].is_null());
    assert!(!pinned.to_string().contains("family-portrait"));
    assert_eq!(fx.pixels().unwrap(), BLUE);
    fs::remove_file(&photo).unwrap();
    fx.run("theme", "apply", json!({"id":"plain"})).unwrap();
    let back = fx.run("theme", "apply", json!({"id":"fixture"})).unwrap();
    assert_eq!(back["wallpaper_revision"], pinned["wallpaper_revision"]);
    let followed = fx.run("wallpaper", "follow", json!({})).unwrap();
    assert_eq!(followed["wallpaper_pinned"], false);
    assert_eq!(followed["selected_background"], "second.png");
    assert_eq!(followed["revision"], 5);
    assert_eq!(fx.pixels().unwrap(), ORANGE);
    let saved = fs::read_to_string(fx.paths.theme_store().active_path()).unwrap();
    assert!(!saved.contains("family-portrait"));
    let error = fx.run("wallpaper", "follow", json!({})).unwrap_err();
    assert_eq!(error.message, "The desktop shows the theme's own wallpaper already.");
}

#[test]
fn a_picture_that_cannot_be_read_leaves_the_pinned_one_on_screen() {
    let fx = Fixture::new();
    fx.save_own_themes();
    apply(&fx.paths, &themed("fixture", "second.png")).unwrap();
    fx.pin([44; 4]);
    let saved = fx.revision();
    let folder = fx.paths.theme_store().user_themes_dir().join("fixture");
    let picture = folder.join("backgrounds/second.png");
    fs::write(&picture, b"not a picture").unwrap();
    for (act, args) in [("pin", json!({"path":picture})), ("follow", json!({}))] {
        let error = fx.run("wallpaper", act, args).unwrap_err();
        assert!(!error.message.contains(fx.root.to_str().unwrap()));
        assert_eq!(fx.revision(), saved);
        assert_eq!(fx.pixels().unwrap(), [44; 4]);
    }
    fs::write(&picture, ONE_ORANGE_PIXEL_PNG).unwrap();
    fx.run("wallpaper", "follow", json!({})).unwrap();
    assert_eq!(fx.pixels().unwrap(), ORANGE);
    fx.pin([44; 4]);
    fs::rename(folder, fx.root.join("away")).unwrap();
    let error = fx.run("wallpaper", "follow", json!({})).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Conflict);
    assert_eq!(fx.pixels().unwrap(), [44; 4]);
}

#[test]
fn unidentified_pixels_stay_private_until_released() {
    let fx = Fixture::new();
    let bytes = WallpaperOrigin::Ambiguous.encode(1, 1, [33; 16], &[21; 4]).unwrap();
    let mut lock = fx.paths.theme_store().lock_appearance().unwrap();
    lock.publish(crowbar_theme::store::DesktopChange {
        wallpaper: WallpaperEdit::Personal(&bytes),
        ..Default::default()
    })
    .unwrap();
    drop(lock);
    let current = fx.run("appearance", "get", json!({})).unwrap();
    assert_eq!(current["wallpaper_origin"], "ambiguous");
    assert_eq!(current["wallpaper_pinned"], true);
    assert!(cycle_background_result(&fx.paths).is_err());
    assert_eq!(fx.pixels().unwrap(), [21; 4]);
    let released = fx.run("wallpaper", "follow", json!({})).unwrap();
    assert_eq!(released["selected_background"], "signal-feather.png");
    assert_eq!(released["wallpaper_pinned"], false);
}

#[test]
fn a_theme_without_pictures_uses_the_built_in_one() {
    let fx = Fixture::new();
    fx.save_own_themes();
    fx.pin([76; 4]);
    let pinned = apply(&fx.paths, &theme("plain")).unwrap();
    assert!(pinned.appearance.wallpaper_pinned);
    let restored = follow_theme_wallpaper(&fx.paths, &pinned.revision).unwrap();
    assert_eq!(restored.appearance.theme_id, "plain");
    assert_eq!(restored.appearance.wallpaper_origin, WallpaperKind::BuiltIn);
    assert_eq!(fx.pixels(), None);
    let error = cycle_background_result(&fx.paths).unwrap_err();
    assert_eq!(error.message, "This theme has no backgrounds.");
}

#[test]
fn viewers_cannot_pin_or_release_over_a_picture_the_person_has_not_seen() {
    let fx = Fixture::new();
    fx.save_own_themes();
    apply(&fx.paths, &themed("fixture", "second.png")).unwrap();
    let initial = fx.revision();
    apply(&fx.paths, &motion(false)).unwrap();
    set_personal_wallpaper(&fx.paths, &initial, (1, 1), 1, 1, &[33; 4]).unwrap();
    let first = fx.revision();
    assert!(!first.choice().preferences().reduced_motion);
    set_personal_wallpaper(&fx.paths, &first, (1, 1), 1, 1, &[44; 4]).unwrap();
    let second = fx.revision();
    for error in [
        set_personal_wallpaper(&fx.paths, &first, (1, 1), 1, 1, &[55; 4]).unwrap_err(),
        follow_theme_wallpaper(&fx.paths, &first).map(drop).unwrap_err(),
        load_wallpaper_for_edit(&fx.paths, first.choice().wallpaper_status())
            .map(drop)
            .unwrap_err(),
    ] {
        assert_eq!(error.kind, ErrorKind::Conflict);
        assert_eq!(fx.revision(), second);
    }
    reset(&fx.paths).unwrap();
    let error = set_personal_wallpaper(&fx.paths, &initial, (1, 1), 1, 1, &[55; 4]).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Conflict);
}

#[test]
fn a_theme_returns_with_the_background_chosen_for_it_last() {
    let fx = Fixture::new();
    fx.save_own_themes();
    apply(&fx.paths, &themed("fixture", "second.png")).unwrap();
    apply(&fx.paths, &themed("nord", "quiet-signal.png")).unwrap();
    for reduced in [true, false, true] {
        apply(&fx.paths, &motion(reduced)).unwrap();
    }
    let trial = ThemeTrial::stage(&fx.paths, "fixture", None).unwrap();
    assert_eq!(trial.active().background.as_deref(), Some("second.png"));
    let back = apply(&fx.paths, &theme("fixture")).unwrap();
    assert_eq!(back.appearance.selected_background.as_deref(), Some("second.png"));
    assert_eq!(fx.pixels().unwrap(), ORANGE);
    let next = cycle_background_result(&fx.paths).unwrap().appearance;
    assert_eq!(next.selected_background.as_deref(), Some("first.png"));
    let last = cycle_background_result(&fx.paths).unwrap().appearance;
    assert_eq!(last.selected_background.as_deref(), Some("second.png"));
    let nord = apply(&fx.paths, &theme("nord")).unwrap().appearance;
    assert_eq!(nord.selected_background.as_deref(), Some("quiet-signal.png"));
}

#[test]
fn an_edited_theme_shows_its_changes_only_when_it_is_applied_again() {
    let fx = Fixture::new();
    fx.save_own_themes();
    let before = apply(&fx.paths, &themed("fixture", "second.png")).unwrap();
    let mut working = open_theme(&fx.paths, "fixture").unwrap();
    working.choose_accent("#ff8c42".parse().unwrap());
    save_theme(&fx.paths, &working).unwrap();
    let edited = get(&fx.paths).unwrap();
    assert!(edited.theme_changed);
    assert_eq!(edited.revision, before.appearance.revision);
    assert_eq!(fx.paths.theme_store().load_active().colors, before.active_theme.colors);
    let next = apply(&fx.paths, &wallpaper("first.png")).unwrap();
    assert!(next.appearance.theme_changed);
    assert_eq!(next.active_theme.colors, before.active_theme.colors);
    let applied = apply(&fx.paths, &theme("fixture")).unwrap();
    assert!(!applied.appearance.theme_changed);
    assert_eq!(applied.active_theme.colors, working.colors());
    assert_eq!(applied.appearance.selected_background.as_deref(), Some("first.png"));
}

#[test]
fn a_change_the_desktop_already_shows_keeps_undo_and_the_revision() {
    let fx = Fixture::new();
    fx.save_own_themes();
    for id in ["nord", "fixture"] {
        apply(&fx.paths, &theme(id)).unwrap();
    }
    let before = fx.revision();
    for change in [theme("fixture"), wallpaper("first.png"), motion(true)] {
        let again = apply(&fx.paths, &change).unwrap();
        assert!(!again.changed);
        assert_eq!(again.appearance.revision, 2);
        assert_eq!(fx.revision(), before);
    }
    assert_eq!(undo(&fx.paths, None).unwrap().appearance.theme_id, "nord");
    let safe = reset(&fx.paths).unwrap();
    assert!(!apply(&fx.paths, &theme("nullkeel-dark")).unwrap().changed);
    assert_eq!(fx.revision(), safe.revision);
}

#[test]
fn undo_returns_to_the_desktop_before_the_last_change_and_back() {
    let fx = Fixture::new();
    fx.save_own_themes();
    let nothing = fx.run("appearance", "undo", json!({})).unwrap_err();
    assert_eq!(nothing.message, "There is no change to undo.");
    let mut changes = crowbar_theme::ThemeSubscription::new(fx.paths.theme_store()).unwrap();
    let first = fx
        .run("appearance", "set", json!({"theme":"fixture","text_size":16}))
        .unwrap();
    let palettes = fx.palettes();
    let second = fx
        .run(
            "appearance",
            "set",
            json!({"theme":"nullkeel-light","visuals":{"style":"soft"},"text_size":13}),
        )
        .unwrap();
    changes.drain().unwrap();
    let stale = fx
        .run("appearance", "undo", json!({"expected_revision":1}))
        .unwrap_err();
    assert_eq!(stale.kind, ErrorKind::Conflict);
    let undone = fx.run("appearance", "undo", json!({"expected_revision":2})).unwrap();
    assert_eq!(undone["revision"], 3);
    assert_eq!(changes.drain().unwrap().unwrap().theme_id, "fixture");
    assert!(changes.drain().unwrap().is_none());
    for field in [
        "theme_id",
        "selected_background",
        "wallpaper_revision",
        "visuals",
        "text_size",
        "accent",
    ] {
        assert_eq!(undone[field], first[field], "{field}");
    }
    assert_eq!(fx.palettes(), palettes);
    assert_eq!(fx.pixels().unwrap(), BLUE);
    let redone = fx.run("appearance", "undo", json!({})).unwrap();
    assert_eq!(redone["theme_id"], second["theme_id"]);
    assert_eq!(redone["visuals"], second["visuals"]);
}

#[test]
fn a_reset_returns_to_the_embedded_look_and_keeps_themes_undo_and_reduced_motion() {
    let fx = Fixture::new();
    fx.save_own_themes();
    let mut edited = open_theme(&fx.paths, "nullkeel-dark").unwrap();
    edited.choose_accent("#ff8c42".parse().unwrap());
    save_theme(&fx.paths, &edited).unwrap();
    fx.run(
        "appearance",
        "set",
        json!({"theme":"nullkeel-dark","reduced_motion":false,"visuals":{"style":"soft"}}),
    )
    .unwrap();
    let library = fx.paths.theme_store().library();
    let safe = fx.run("appearance", "reset", json!({})).unwrap();
    assert_eq!(
        safe["accent"],
        crowbar_theme::hex(crowbar_theme::builtin::nullkeel_dark().colors.accent)
    );
    assert_eq!(safe["theme_changed"], true);
    assert_eq!(safe["visuals"]["style"], "crowbar");
    assert_eq!(safe["reduced_motion"], false);
    assert_eq!(safe["automation_paused"], true);
    assert_eq!(safe["selected_background"], "signal-feather.png");
    assert_eq!(fx.paths.theme_store().library(), library);
    let next = fx.run("wallpaper", "next", json!({})).unwrap();
    assert_eq!(next["selected_background"], "nightwatch.png");
    assert_eq!(next["automation_paused"], true);
    fx.run("appearance", "reset", json!({})).unwrap();
    let back = fx.run("appearance", "undo", json!({})).unwrap();
    assert_eq!(back["selected_background"], "nightwatch.png");
}

#[test]
fn preferences_keep_a_theme_that_left_the_library() {
    let fx = Fixture::new();
    fx.save_own_themes();
    let applied = apply(&fx.paths, &themed("fixture", "second.png")).unwrap();
    let folder = fx.paths.theme_store().user_themes_dir().join("fixture");
    fs::rename(folder, fx.root.join("away")).unwrap();
    let kept = apply(&fx.paths, &motion(false)).unwrap();
    assert!(!kept.appearance.reduced_motion && !kept.appearance.theme_changed);
    assert_eq!(kept.appearance.theme_id, "fixture");
    assert_eq!(kept.active_theme.colors, applied.active_theme.colors);
    assert_eq!(fx.pixels().unwrap(), ORANGE);
    let error = apply(&fx.paths, &theme("fixture")).unwrap_err();
    assert_eq!(error.message, "Theme not found.");
}

#[test]
fn applying_refuses_paths_strangers_and_deleted_themes_and_writes_nothing() {
    let fx = Fixture::new();
    fx.save_own_themes();
    let foreign = "This background does not belong to the theme.";
    for (id, background, refusal) in [
        ("../escape", None, "Theme not found."),
        ("", None, "Theme not found."),
        ("missing", Some("../first.png"), "Theme not found."),
        ("fixture", Some("../first.png"), foreign),
        ("fixture", Some("third.png"), foreign),
        ("nord", Some("first.png"), foreign),
    ] {
        let change = AppearanceChange {
            theme: Some(id.into()),
            wallpaper: background.map(|name| WallpaperChange::Background(name.into())),
            ..Default::default()
        };
        assert_eq!(
            apply(&fx.paths, &change).unwrap_err().message,
            refusal,
            "{id} {background:?}"
        );
        assert!(!fx.paths.theme_store().appearance_directory().exists());
    }
    let nord = fx.run("theme", "show", json!({"id":"nord"})).unwrap();
    fx.run(
        "theme",
        "delete",
        json!({"id":"nord","expected_version":nord["version"]}),
    )
    .unwrap();
    let error = apply(&fx.paths, &theme("nord")).unwrap_err();
    assert_eq!(error.message, "This theme was deleted. Restore it before applying it.");
}

#[test]
fn a_broken_background_changes_nothing() {
    let fx = Fixture::new();
    fx.save_own_themes();
    apply(&fx.paths, &theme("plain")).unwrap();
    let folder = fx.paths.theme_store().user_themes_dir().join("fixture/backgrounds");
    fs::write(folder.join("first.png"), b"not an image").unwrap();
    let before = fx.revision();
    assert!(apply(&fx.paths, &theme("fixture")).is_err());
    assert_eq!(fx.revision(), before);
    apply(&fx.paths, &themed("fixture", "second.png")).unwrap();
    assert_eq!(fx.pixels().unwrap(), ORANGE);
}

#[test]
fn a_damaged_or_linked_wallpaper_makes_the_desktop_unreadable() {
    let fx = Fixture::new();
    fx.pin([1; 4]);
    let folder = fx.paths.theme_store().appearance_directory();
    let path = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "rgba"))
        .unwrap();
    let target = fx.root.join("picture");
    fs::rename(&path, &target).unwrap();
    let check = || {
        assert_eq!(get(&fx.paths).unwrap_err().kind, ErrorKind::CorruptState);
        assert_eq!(load_for_edit(&fx.paths).unwrap_err().kind, ErrorKind::CorruptState);
        let error = apply(&fx.paths, &theme("nord")).unwrap_err();
        assert_eq!(error.kind, ErrorKind::CorruptState);
    };
    check();
    fs::write(&path, b"partial").unwrap();
    check();
    fs::remove_file(&path).unwrap();
    symlink(&target, &path).unwrap();
    check();
    fs::remove_file(&path).unwrap();
    fs::hard_link(target, &path).unwrap();
    check();
}

#[test]
fn an_app_file_that_cannot_be_written_is_a_warning_until_it_is_repaired() {
    let fx = Fixture::new();
    fx.save_own_themes();
    let css = fx.paths.xdg_config_dir().join("gtk-4.0/colors.css");
    fs::create_dir_all(&css).unwrap();
    for (thing, act, args) in [
        ("theme", "apply", json!({"id":"fixture"})),
        ("wallpaper", "next", json!({})),
        ("appearance", "set", json!({"theme":"nullkeel-light"})),
    ] {
        let saved = fx.run(thing, act, args).unwrap();
        assert_eq!(saved["applications"]["gtk4"], "write-failed");
        assert_eq!(saved["applications"]["revision"], saved["revision"]);
        let warning = saved["warnings"][0].as_str().unwrap();
        assert!(warning.starts_with("Appearance saved. GTK 4"), "{warning}");
        assert_eq!(
            serde_json::from_value::<Appearance>(saved).unwrap(),
            get(&fx.paths).unwrap()
        );
    }
    fs::remove_dir(&css).unwrap();
    let healed = apply(&fx.paths, &motion(false)).unwrap();
    assert_eq!(healed.theme_sync_warning, None);
    assert!(css.is_file());
}

#[test]
fn personal_terminal_configuration_is_left_alone_without_a_warning() {
    let fx = Fixture::new();
    let dir = fx.paths.xdg_config_dir();
    let files = [
        ("foot/foot.ini", "font=monospace:size=13\n"),
        ("ghostty/config.ghostty", "theme = my-own\n"),
    ];
    for (path, text) in files {
        fs::create_dir_all(dir.join(path).parent().unwrap()).unwrap();
        fs::write(dir.join(path), text).unwrap();
    }
    let saved = apply(&fx.paths, &theme("nord")).unwrap();
    assert_eq!(saved.theme_sync_warning, None);
    for app in Application::ALL {
        assert_eq!(
            saved.appearance.apps[&app],
            crowbar_theme::store::AppSupport::PersonalConfig
        );
    }
    for report in [saved.applications, sync_apps(&fx.paths).unwrap()] {
        assert_eq!(report.foot, AppStatus::PersonalConfig);
        assert_eq!(report.ghostty, AppStatus::PersonalConfig);
    }
    for (path, text) in files {
        assert_eq!(fs::read_to_string(dir.join(path)).unwrap(), text);
    }
    assert!(!dir.join("foot/theme.ini").exists());
    assert!(!dir.join("crowbaros/ghostty.conf").exists());
}

#[test]
fn changes_to_generated_files_stop_projection_even_when_the_entry_still_includes_them() {
    let fx = Fixture::new();
    let dir = fx.paths.xdg_config_dir().to_owned();
    let paths = fx
        .paths
        .clone()
        .with_session_bus(format!("unix:path={}", fx.root.join("missing").display()));
    fs::create_dir_all(dir.join("ghostty")).unwrap();
    fs::write(
        dir.join("ghostty/config"),
        "config-file = ../crowbaros/ghostty.conf\nfont-size = 13\n",
    )
    .unwrap();
    let first = apply(&paths, &theme("nord")).unwrap();
    assert_eq!(first.applications.ghostty, AppStatus::ReloadFailed);
    assert!(first.theme_sync_warning.is_some());
    let palette = [dir.join("foot/theme.ini"), dir.join("crowbaros/ghostty.conf")];
    for path in &palette {
        fs::write(path, "my colors\n").unwrap();
    }
    let result = apply(&paths, &theme("nullkeel-light")).unwrap();
    for report in [result.applications, sync_apps(&paths).unwrap()] {
        assert_eq!(report.ghostty, AppStatus::PersonalConfig);
        assert_eq!(report.foot, AppStatus::PersonalConfig);
    }
    for path in &palette {
        assert_eq!(fs::read_to_string(path).unwrap(), "my colors\n");
    }
    fs::remove_file(&palette[0]).unwrap();
    symlink(&palette[1], &palette[0]).unwrap();
    assert_eq!(sync_apps(&paths).unwrap().foot, AppStatus::WriteFailed);
    assert_eq!(fs::read_to_string(&palette[1]).unwrap(), "my colors\n");
}

#[test]
fn ghostty_reloads_only_when_its_palette_changes_or_needs_repair() {
    let fx = Fixture::new();
    let config = fx.paths.xdg_config_dir().join("ghostty");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("config"), "config-file = ../crowbaros/ghostty.conf").unwrap();
    let paths = fx
        .paths
        .clone()
        .with_session_bus(format!("unix:path={}", fx.root.join("unavailable").display()));
    apply(&paths, &theme("nord")).unwrap();
    for change in [motion(false), wallpaper("quiet-signal.png")] {
        let saved = apply(&paths, &change).unwrap();
        assert_eq!(saved.applications.ghostty, AppStatus::Unchanged);
    }
    assert_eq!(undo(&paths, None).unwrap().applications.ghostty, AppStatus::Unchanged);
    let palette = paths.config_dir().join("ghostty.conf");
    let original = fs::read(&palette).unwrap();
    fs::remove_file(&palette).unwrap();
    assert_eq!(
        undo(&paths, None).unwrap().applications.ghostty,
        AppStatus::ReloadFailed
    );
    assert_eq!(fs::read(palette).unwrap(), original);
}

#[test]
fn a_retry_waiting_for_the_writer_projects_the_new_desktop_and_keeps_personal_edits() {
    let fx = Fixture::new();
    let store = fx.paths.theme_store();
    let first = store.apply_theme("nullkeel-dark", None).unwrap();
    let path = fx.paths.xdg_config_dir().join("foot/theme.ini");
    let dark = fs::read_to_string(&path).unwrap();
    assert_eq!(dark, crowbar_theme::render_foot_ini(&first));
    let mut writer = store.lock_appearance().unwrap();
    let (sender, receiver) = std::sync::mpsc::sync_channel(0);
    let paths = fx.paths.clone();
    let worker = std::thread::spawn(move || {
        assert_eq!(paths.theme_store().display_appearance().unwrap().revision(), 1);
        sender.send(()).unwrap();
        sync_apps(&paths).unwrap()
    });
    receiver.recv().unwrap();
    writer
        .publish(crowbar_theme::store::DesktopChange {
            theme: Some(&crowbar_theme::builtin::nullkeel_light()),
            ..Default::default()
        })
        .unwrap();
    let latest = writer.current().clone();
    assert_eq!(fs::read_to_string(&path).unwrap(), dark);
    let settings = fx.paths.xdg_config_dir().join("gtk-3.0/settings.ini");
    fs::write(&settings, "[Settings]\ngtk-font-name=Inter 15\n").unwrap();
    drop(writer);
    let report = worker.join().unwrap();
    assert_eq!(report.revision, latest.revision());
    assert_eq!(report.foot, AppStatus::RestartRequired);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        crowbar_theme::render_foot_ini(&latest.active(&store))
    );
    assert_eq!(
        fs::read_to_string(&settings).unwrap(),
        "[Settings]\ngtk-font-name=Inter 15\ngtk-application-prefer-dark-theme=false\n"
    );
    let inode = fs::metadata(&path).unwrap().ino();
    assert_eq!(sync_apps(&fx.paths).unwrap().foot, AppStatus::Unchanged);
    assert_eq!(fs::metadata(&path).unwrap().ino(), inode);
    assert_eq!(store.display_appearance().unwrap(), latest);
}

#[test]
fn a_held_lock_delays_a_change_briefly_and_then_refuses_it() {
    let fx = Fixture::new();
    fx.save_own_themes();
    let expected = fx.revision();
    let held = fx.paths.theme_store().lock_appearance().unwrap();
    assert_eq!(load_for_edit(&fx.paths).unwrap().0.choice(), held.current());
    std::thread::scope(|scope| {
        let paths = &fx.paths;
        let writers = [
            scope.spawn(|| apply(paths, &theme("fixture")).map(drop).unwrap_err()),
            scope.spawn(|| apply(paths, &motion(false)).map(drop).unwrap_err()),
            scope.spawn(|| undo(paths, None).map(drop).unwrap_err()),
            scope.spawn(|| set_personal_wallpaper(paths, &expected, (1, 1), 1, 1, &[0; 4]).unwrap_err()),
        ];
        for writer in writers {
            assert_eq!(writer.join().unwrap().kind, ErrorKind::Conflict);
        }
    });
    assert_eq!(fx.revision(), expected);
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(100));
        drop(held);
    });
    apply(&fx.paths, &theme("fixture")).unwrap();
    release.join().unwrap();
}

#[test]
fn a_theme_prepared_before_other_changes_keeps_them_and_a_new_pinned_picture() {
    let fx = Fixture::new();
    fx.save_own_themes();
    let staged = selection::Selection::stage(&fx.paths, Some("fixture"), None, false).unwrap();
    apply(&fx.paths, &motion(false)).unwrap();
    let lock = revision::lock(&fx.paths).unwrap();
    assert!(staged.is_current(&fx.paths, &lock));
    let saved = staged
        .publish(&fx.paths, lock, selection::Edits::default())
        .unwrap()
        .appearance;
    assert!(!saved.reduced_motion);
    let staged = selection::Selection::stage(&fx.paths, Some("plain"), None, false).unwrap();
    fx.pin([5; 4]);
    assert!(!staged.is_current(&fx.paths, &revision::lock(&fx.paths).unwrap()));
    let saved = apply(&fx.paths, &theme("plain")).unwrap().appearance;
    assert_eq!(saved.theme_id, "plain");
    assert_eq!(fx.pixels().unwrap(), [5; 4]);
}

#[test]
fn a_theme_or_picture_replaced_while_it_is_prepared_is_not_saved() {
    let fx = Fixture::new();
    fx.save_own_themes();
    let store = fx.paths.theme_store();
    let folder = store.user_themes_dir().join("fixture");
    let current = |staged: &selection::Selection| staged.is_current(&fx.paths, &revision::lock(&fx.paths).unwrap());
    let staged = selection::Selection::stage(&fx.paths, Some("fixture"), None, false).unwrap();
    assert!(current(&staged));
    fs::write(folder.join("backgrounds/first.png"), ONE_ORANGE_PIXEL_PNG).unwrap();
    assert!(!current(&staged));
    let staged = selection::Selection::stage(&fx.paths, Some("fixture"), None, false).unwrap();
    let mut manifest: Value = serde_json::from_slice(&fs::read(folder.join("theme.json")).unwrap()).unwrap();
    manifest["name"] = "A different design".into();
    fs::write(folder.join("theme.json"), manifest.to_string()).unwrap();
    assert!(!current(&staged));
}

#[derive(Clone, Debug)]
enum Edit {
    Theme(&'static str),
    Style(Style),
    Density(Density),
    Motion(bool),
    TextSize(u8),
}

impl Edit {
    fn change(&self) -> AppearanceChange {
        let mut change = AppearanceChange::default();
        let preferences = &mut change.preferences;
        match self {
            Self::Theme(id) => change.theme = Some((*id).into()),
            Self::Style(style) => {
                preferences.visuals = StyleEdits {
                    style: Some(*style),
                    ..Default::default()
                }
            }
            Self::Density(density) => {
                preferences.visuals = StyleEdits {
                    density: Some(*density),
                    ..Default::default()
                }
            }
            Self::Motion(reduced) => preferences.reduced_motion = Some(*reduced),
            Self::TextSize(px) => preferences.text_size = TextSize::new(*px),
        }
        change
    }

    fn holds(&self, saved: &Appearance) -> bool {
        match self {
            Self::Theme(id) => saved.theme_id == *id,
            Self::Style(style) => saved.visuals.style == *style,
            Self::Density(density) => saved.visuals.density == *density,
            Self::Motion(reduced) => saved.reduced_motion == *reduced,
            Self::TextSize(px) => saved.text_size.px() == *px,
        }
    }

    fn slot(&self) -> usize {
        match self {
            Self::Theme(_) => 0,
            Self::Style(_) => 1,
            Self::Density(_) => 2,
            Self::Motion(_) => 3,
            Self::TextSize(_) => 4,
        }
    }
}

fn edit() -> impl Strategy<Value = Edit> {
    prop_oneof![
        prop::sample::select(vec!["nord", "nullkeel-light", "tokyo-night", "high-contrast-dark"]).prop_map(Edit::Theme),
        prop::sample::select(vec![Style::Crowbar, Style::Sharp, Style::Soft, Style::Minimal]).prop_map(Edit::Style),
        prop::sample::select(vec![Density::Compact, Density::Comfortable, Density::Spacious]).prop_map(Edit::Density),
        any::<bool>().prop_map(Edit::Motion),
        prop::sample::select(vec![11, 13, 16, 20]).prop_map(Edit::TextSize),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn the_last_change_of_every_setting_holds_and_undo_reverses_exactly_one(edits in prop::collection::vec(edit(), 1..7)) {
        let desktop = |saved: &Appearance| Appearance {
            revision: 0,
            can_undo: false,
            ..saved.clone()
        };
        let fx = Fixture::new();
        let mut before = None;
        let mut current = get(&fx.paths).unwrap();
        for edit in &edits {
            let saved = apply(&fx.paths, &edit.change()).unwrap().appearance;
            if desktop(&saved) != desktop(&current) {
                before = Some(current);
            }
            prop_assert_eq!(saved.can_undo, before.is_some());
            current = saved;
        }
        for slot in 0..5 {
            if let Some(last) = edits.iter().rev().find(|edit| edit.slot() == slot) {
                prop_assert!(last.holds(&current), "{:?}", last);
            }
        }
        let undone = undo(&fx.paths, None);
        if let Some(previous) = before {
            let undone = undone.unwrap().appearance;
            prop_assert_eq!(undone.revision, current.revision + 1);
            prop_assert_eq!(desktop(&undone), desktop(&previous));
        } else {
            prop_assert_eq!(undone.unwrap_err().message, "There is no change to undo.");
            prop_assert_eq!(get(&fx.paths).unwrap(), current);
        }
    }

    #[test]
    fn changes_to_different_settings_made_at_once_all_hold(
        id in prop::sample::select(vec!["nord", "nullkeel-light"]),
        style in prop::sample::select(vec![Style::Sharp, Style::Soft]),
        px in prop::sample::select(vec![11, 20]),
    ) {
        let fx = Fixture::new();
        let edits = [Edit::Theme(id), Edit::Style(style), Edit::TextSize(px), Edit::Motion(false)];
        std::thread::scope(|scope| {
            for edit in &edits {
                scope.spawn(|| {
                    let saved = std::iter::repeat_with(|| apply(&fx.paths, &edit.change()))
                        .take(60)
                        .find(|saved| !matches!(saved, Err(busy) if busy.kind == ErrorKind::Conflict));
                    saved.expect("the other changes never let go").unwrap();
                });
            }
        });
        let saved = get(&fx.paths).unwrap();
        prop_assert_eq!(saved.revision, 4);
        for edit in &edits {
            prop_assert!(edit.holds(&saved), "{:?}", edit);
        }
    }
}

#[test]
fn high_contrast_is_a_theme_that_reaches_every_app_and_undoes_like_any_other() {
    let fx = Fixture::new();
    apply(&fx.paths, &theme("nord")).unwrap();
    let ordinary = fx.palettes();
    let high = apply(&fx.paths, &theme("high-contrast-dark")).unwrap();
    assert_eq!(
        high.active_theme.contrast,
        crowbar_theme::accessibility::ContrastMode::High
    );
    assert!(!high.appearance.contrast_adjusted);
    assert!(fx.palettes().iter().zip(&ordinary).all(|(a, b)| a != b));
    undo(&fx.paths, None).unwrap();
    assert_eq!(fx.palettes(), ordinary);
}

#[test]
fn a_collection_theme_shows_the_pixels_of_its_own_wallpapers() {
    let fx = Fixture::new();
    let collection = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../crowbar-theme");
    let paths = AppearancePaths::in_dir(fx.paths.config_dir().to_owned(), collection.clone());
    let ember = apply(&paths, &theme("ember")).unwrap();
    assert_eq!(ember.active_theme.colors.accent, 0xff632b);
    assert_eq!(ember.appearance.selected_background.as_deref(), Some("open-vein.webp"));
    let bytes = ember
        .revision
        .choice()
        .wallpaper_bytes(&paths.theme_store())
        .unwrap()
        .unwrap();
    let (info, pixels) = crowbar_theme::wallpaper::decode(&bytes).unwrap();
    assert_eq!(info.origin, WallpaperOrigin::Bundled);
    let source = crowbar_theme::images::load(&collection.join("collection/ember/wallpapers/open-vein.webp")).unwrap();
    assert!(pixels == source.as_raw());
    let next = cycle_background_result(&paths).unwrap();
    assert_eq!(next.appearance.selected_background.as_deref(), Some("caldera.webp"));
    assert_eq!(next.active_theme.colors, ember.active_theme.colors);
}

#[test]
fn the_desktop_preview_shows_saved_pixels_after_the_file_is_replaced() {
    let fx = Fixture::new();
    fx.save_own_themes();
    let store = fx.paths.theme_store();
    let listed = store.get_theme("fixture").unwrap();
    apply(&fx.paths, &themed("fixture", "second.png")).unwrap();
    let base = fx.revision();
    assert_eq!(base.selected_background(), Some("second.png"));
    let path = store.user_themes_dir().join("fixture/backgrounds/second.png");
    fs::write(&path, ONE_BLUE_PIXEL_PNG).unwrap();
    assert_eq!(preview_background(&fx.paths, &listed, "second.png").unwrap().rgba, BLUE);
    let pixels = |revision: &AppearanceRevision| {
        let bytes = revision.choice().wallpaper_bytes(&store).unwrap().unwrap();
        crowbar_theme::wallpaper::decode(&bytes).unwrap().1.to_vec()
    };
    assert_eq!(pixels(&base), ORANGE);
    let mut renamed = listed;
    renamed.name = "Other".into();
    let error = preview_background(&fx.paths, &renamed, "second.png").unwrap_err();
    assert_eq!(error.kind, ErrorKind::Conflict);
    fx.pin([12, 22, 50, 255]);
    assert_eq!(pixels(&fx.revision()), [12, 22, 50, 255]);
}

#[test]
fn every_saved_selection_reports_its_theme_and_displayed_pixels() {
    use crowbar_theme::preferences::WallpaperSource;
    for case in crowbar_theme::saved_appearance_fixtures::cases() {
        let fx = Fixture::new();
        case.install(&fx.paths.theme_store()).unwrap();
        let saved = fx.run("appearance", "get", json!({})).unwrap();
        let (origin, pixels) = match &case.expected.wallpaper {
            WallpaperSource::BuiltIn { .. } => ("built-in", None),
            WallpaperSource::Plain(_) => ("plain", None),
            WallpaperSource::Pixels(info) => (
                match info.origin {
                    WallpaperOrigin::Personal => "personal",
                    WallpaperOrigin::Bundled => "bundled",
                    WallpaperOrigin::Ambiguous => "ambiguous",
                },
                Some(&info.revision),
            ),
        };
        assert_eq!(saved["theme_id"], case.expected.theme_id, "{}", case.name);
        assert_eq!(saved["background"], json!(case.expected.background), "{}", case.name);
        assert_eq!(
            saved["background_revision"],
            json!(case.expected.background_revision),
            "{}",
            case.name
        );
        assert_eq!(saved["selected_background"], json!(case.selected), "{}", case.name);
        assert_eq!(saved["wallpaper_origin"], origin, "{}", case.name);
        assert_eq!(saved["wallpaper_revision"], json!(pixels), "{}", case.name);
        assert_eq!(
            saved["wallpaper_pinned"],
            matches!(origin, "personal" | "ambiguous"),
            "{}",
            case.name
        );
        assert_eq!(saved["custom_wallpaper"], case.pixels.is_some(), "{}", case.name);
    }
}

#[test]
fn the_list_shows_every_theme_once_with_its_tone_origin_and_marks() {
    let fx = Fixture::new();
    fx.save_own_themes();
    let list = |args| fx.run("theme", "list", args).unwrap();
    let find = |page: &Value, id: &str| {
        let themes = page["themes"].as_array().unwrap();
        let found: Vec<_> = themes.iter().filter(|theme| theme["id"] == id).cloned().collect();
        assert!(found.len() < 2, "{id}");
        found.into_iter().next()
    };
    let page = list(json!({}));
    assert!(!page.to_string().contains(fx.root.to_str().unwrap()));
    assert_eq!(page["next_offset"], Value::Null);
    let own = fx.paths.theme_store().get_theme("fixture").unwrap();
    assert_eq!(
        find(&page, "fixture").unwrap(),
        json!({
            "id": "fixture", "name": "Fixture", "appearance": "dark", "origin": "personal", "modified": false,
            "hidden": false, "favorite": false, "recent_rank": null,
            "backgrounds": ["first.png", "second.png"], "version": own.version()
        })
    );
    assert_eq!(find(&page, "warm-paper").unwrap()["appearance"], "light");
    for id in ["fixture", "nord", "nord"] {
        fx.run("theme", "favorite", json!({"id":id})).unwrap();
    }
    fx.run("theme", "favorite", json!({"id":"fixture","remove":true}))
        .unwrap();
    assert!(fx.run("theme", "favorite", json!({"id":"missing"})).is_err());
    for id in ["nord", "fixture"] {
        fx.run("theme", "apply", json!({"id":id})).unwrap();
    }
    let version = find(&page, "nord").unwrap()["version"].clone();
    let args = json!({"id":"nord","expected_version":version,"accent":"#ff8c42"});
    fx.run("theme", "edit", args).unwrap();
    let page = list(json!({}));
    let nord = find(&page, "nord").unwrap();
    assert_eq!(nord["origin"], "shipped");
    assert_eq!(nord["modified"], true);
    assert_eq!(nord["favorite"], true);
    assert_eq!(nord["recent_rank"], 2);
    assert_eq!(find(&page, "fixture").unwrap()["recent_rank"], 1);
    fx.run(
        "theme",
        "delete",
        json!({"id":"nord","expected_version":nord["version"]}),
    )
    .unwrap();
    assert!(find(&list(json!({})), "nord").is_none());
    let hidden = find(&list(json!({"hidden":true})), "nord").unwrap();
    assert_eq!(hidden["hidden"], true);
    assert_eq!(hidden["modified"], false);
}

#[test]
fn named_actions_page_through_large_catalogs_within_the_reply_limit() {
    let fx = Fixture::new();
    let store = fx.paths.theme_store();
    let mut theme = crowbar_theme::builtin::nord();
    theme.name = "\u{1}".repeat(128);
    theme.author = "\u{1}".repeat(128);
    for n in 0..16 {
        theme.id = format!("huge-{n}");
        let dir = store.user_themes_dir().join(&theme.id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("theme.json"), serde_json::to_vec(&theme).unwrap()).unwrap();
    }
    let mut ids = Vec::new();
    loop {
        let (_, page) = run_json("theme", "list", json!({"offset":ids.len()}), &fx.paths).unwrap();
        assert!(serde_json::to_vec_pretty(&page).unwrap().len() < 256 * 1024);
        let themes = page["themes"].as_array().unwrap();
        assert!(!themes.is_empty());
        ids.extend(themes.iter().map(|theme| theme["id"].as_str().unwrap().to_owned()));
        if page["next_offset"].is_null() {
            break;
        }
        assert_eq!(page["next_offset"], ids.len());
    }
    assert_eq!(
        ids,
        store
            .list_themes()
            .into_iter()
            .map(|theme| theme.id)
            .collect::<Vec<_>>()
    );
    assert!(!store.appearance_directory().exists());
}

#[test]
fn paths_made_from_a_theme_store_give_that_store_back() {
    use crowbar_theme::ThemeStore;
    let root = PathBuf::from("/nonexistent/crowbaros-test");
    let system = root.join("system");
    let mut stores = vec![
        ThemeStore::new(root.join("xdg/crowbaros"), system.clone()),
        ThemeStore::new(root.join("xdg/crowbaros/"), system.clone()),
        ThemeStore::new(root.join("not-named-for-the-desktop"), system.clone()),
        ThemeStore::new(root.join("xdg/crowbaros"), system.clone()).with_xdg_config_dir(root.join("elsewhere")),
        ThemeStore::new(root.join("plain"), system.clone()).with_xdg_config_dir(root.join("xdg")),
        ThemeStore::new(PathBuf::from("/crowbaros"), system.clone()),
        ThemeStore::new(PathBuf::from("crowbaros"), system),
    ];
    stores.extend(ThemeStore::for_user().ok());
    for (at, store) in stores.iter().enumerate() {
        let paths = AppearancePaths::from(store);
        let through = paths.theme_store();
        assert!(
            through == *store
                && format!("{through:?}") == format!("{store:?}")
                && paths.config_dir() == store.config_dir()
                && paths.system_themes_dir() == store.system_dir()
                && paths.xdg_config_dir() == store.xdg_config_dir(),
            "store {at} reaches the actions with other directories"
        );
    }
}

#[test]
fn paths_in_a_folder_keep_the_per_app_theme_files_where_a_theme_store_does() {
    let root = PathBuf::from("/nonexistent/crowbaros-test");
    let system = root.join("system");
    for (config_dir, xdg_config_dir) in [
        (root.join("xdg/crowbaros"), root.join("xdg")),
        (root.join("xdg/crowbaros/"), root.join("xdg")),
        (root.join("plain"), root.join("plain")),
        (PathBuf::from("/crowbaros"), PathBuf::from("/")),
        (PathBuf::from("crowbaros"), PathBuf::from("")),
    ] {
        let paths = AppearancePaths::in_dir(config_dir.clone(), system.clone());
        assert_eq!(
            paths.xdg_config_dir().as_os_str(),
            xdg_config_dir.as_os_str(),
            "{config_dir:?}"
        );
        assert_eq!(paths.config_dir().as_os_str(), config_dir.as_os_str());
        assert_eq!(paths.system_themes_dir(), system);
        let moved = paths.with_xdg_config_dir(root.join("elsewhere"));
        assert_eq!(moved.xdg_config_dir(), root.join("elsewhere"));
        assert_eq!(moved.config_dir().as_os_str(), config_dir.as_os_str());
    }
}
