// SPDX-License-Identifier: MIT
#![cfg(test)]

use crowbar_theme::{
    ActiveTheme, Appearance, ThemeColors, ThemeStore, builtin, color,
    cursor::Cursor,
    icons::{FolderColor, IconStyle},
    preferences::AppearancePreferences,
    store::{AppSupport, Application, DesktopChange, EARLIER_DIRECTORY, FileStatus, SavedAppearance, WallpaperEdit},
    style::{Shadow, Style},
    typography::{Interface, Monospace, Weight},
    wallpaper::{Info, Origin},
};
use proptest::prelude::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

const CASES: [&str; 14] = [
    "plain",
    "locks",
    "adjustments",
    "studio",
    "high-contrast-dark",
    "high-contrast-light",
    "high-contrast-studio",
    "apps-palettes",
    "apps-unchanged",
    "glass",
    "classic",
    "paper",
    "pins",
    "reset",
];

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/appearance-v2")
        .join(name)
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap().map(Result::unwrap) {
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target);
        } else if entry.file_name() != "shown.json" {
            fs::write(target, fs::read(entry.path()).unwrap()).unwrap();
        }
    }
}

fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(dir)
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| entry.file_type().unwrap().is_file())
        .map(|entry| {
            (
                entry.file_name().into_string().unwrap(),
                fs::read(entry.path()).unwrap(),
            )
        })
        .collect()
}

struct Upgrade {
    _root: tempfile::TempDir,
    store: ThemeStore,
    shown: Value,
}

impl Upgrade {
    fn new(case: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let store = ThemeStore::new(root.path().join("crowbaros"), root.path().join("system"));
        copy(&fixture(case), &store.appearance_directory());
        let shown = serde_json::from_slice(&fs::read(fixture(case).join("shown.json")).unwrap()).unwrap();
        Self {
            _root: root,
            store,
            shown,
        }
    }

    fn saved(&self) -> SavedAppearance {
        self.store.saved_appearance().unwrap().unwrap()
    }

    fn text(&self, pointer: &str) -> &str {
        self.shown.pointer(pointer).unwrap().as_str().unwrap()
    }

    fn save(&self) -> std::io::Result<()> {
        let mut lock = self.store.lock_appearance()?;
        lock.save_preferences(|choices| choices.reduced_motion = !choices.reduced_motion)
            .map(|changed| assert!(changed))
    }
}

fn parsed<T: serde::de::DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap()
}

#[test]
fn every_version_2_desktop_looks_the_same_before_and_after_the_first_save() {
    for case in CASES {
        let upgrade = Upgrade::new(case);
        let before = files(&upgrade.store.appearance_directory());
        let saved = upgrade.saved();
        let active = saved.active_without_path();
        let choices = saved.preferences();
        assert_eq!(saved.revision(), upgrade.shown["revision"], "{case}");
        assert_eq!(saved.last_reset(), upgrade.shown["last_reset"], "{case}");
        let family = |name: &str| (upgrade.shown[name][0].clone(), upgrade.shown[name][1].clone());
        let (interface, monospace) = (choices.typography.interface, choices.typography.monospace);
        assert_eq!(
            (json!(interface.family.name()), json!(interface.weight)),
            family("interface"),
            "{case}"
        );
        assert_eq!(
            (json!(monospace.family.name()), json!(monospace.weight)),
            family("monospace"),
            "{case}"
        );
        let studio = upgrade.shown["preferences"]["studio"] == true;
        let folder = if studio {
            FolderColor::Neutral
        } else {
            parsed(&upgrade.shown["folder"])
        };
        assert_eq!(
            choices.icons,
            IconStyle {
                treatment: parsed(&upgrade.shown["treatment"]),
                folder,
            },
            "{case}"
        );
        assert_eq!(
            active.colors,
            parsed::<ThemeColors>(&upgrade.shown["active"]["colors"]),
            "{case}"
        );
        assert_eq!(choices.cursor, parsed::<Cursor>(&upgrade.shown["cursor"]), "{case}");
        assert_eq!(
            saved.wallpaper_info().cloned(),
            parsed::<Option<Info>>(&upgrade.shown["wallpaper"]),
            "{case}"
        );
        let size = upgrade.shown["preferences"]
            .get("text_size")
            .cloned()
            .unwrap_or(json!(13));
        assert_eq!(json!(choices.text_size), size, "{case}");
        let switched = studio || upgrade.shown["preferences"]["high_contrast"] == true;
        if !switched {
            assert_eq!(active.theme_id, upgrade.text("/active/theme_id"), "{case}");
            assert_eq!(saved.background(), upgrade.shown["background"].as_str(), "{case}");
            assert_eq!(
                choices.reduced_motion, upgrade.shown["preferences"]["reduced_motion"],
                "{case}"
            );
            assert!(!saved.can_undo(), "{case}");
        }
        assert_eq!(
            files(&upgrade.store.appearance_directory()),
            before,
            "{case} wrote while reading"
        );

        let pixels = saved.wallpaper_bytes(&upgrade.store).unwrap();
        upgrade.save().unwrap();
        let next = upgrade.saved();
        assert_eq!(next.revision(), saved.revision() + 1, "{case}");
        assert_eq!(next.last_reset(), saved.last_reset(), "{case}");
        assert_eq!(next.active_without_path().colors, active.colors, "{case}");
        assert_eq!(next.wallpaper_bytes(&upgrade.store).unwrap(), pixels, "{case}");
        let mut lock = upgrade.store.lock_appearance().unwrap();
        lock.undo().unwrap();
        assert_eq!(lock.current().preferences(), choices, "{case}");
    }
}

#[test]
fn a_switched_on_mode_becomes_its_theme_and_one_undo_returns_to_the_persons_own() {
    for (case, theme) in [
        ("studio", builtin::nullkeel_mono()),
        ("high-contrast-dark", builtin::high_contrast_dark()),
        ("high-contrast-light", builtin::high_contrast_light()),
        ("high-contrast-studio", builtin::high_contrast_dark()),
    ] {
        let upgrade = Upgrade::new(case);
        let mut lock = upgrade.store.lock_appearance().unwrap();
        let saved = lock.current().clone();
        assert!(saved.is_theme(&theme), "{case}");
        assert_eq!(saved.theme_name(), theme.name, "{case}");
        let studio = upgrade.shown["preferences"]["studio"] == true;
        assert_eq!(saved.shows_edition(&theme), !studio, "{case}");
        let high = case != "studio";
        assert_eq!(saved.preferences().reduced_motion, high, "{case}");
        assert_eq!(
            saved.display_colors().contrast == crowbar_theme::accessibility::ContrastMode::High,
            high
        );
        assert_eq!(saved.recent()[0], theme.id);
        let builtin = upgrade.text("/preferences/wallpaper");
        assert_eq!(saved.builtin_wallpaper().slug(), builtin, "{case}");
        let pixels = saved.wallpaper_bytes(&upgrade.store).unwrap();
        lock.undo().unwrap();
        let own = lock.current();
        assert_eq!(own.theme_id(), upgrade.text("/active/theme_id"), "{case}");
        assert_eq!(
            own.display_colors().colors,
            parsed::<ThemeColors>(&upgrade.shown["underlying"]),
            "{case}"
        );
        assert_eq!(
            own.preferences().reduced_motion,
            upgrade.shown["preferences"]["reduced_motion"],
            "{case}"
        );
        assert_eq!(
            own.preferences().icons.folder,
            parsed(&upgrade.shown["folder"]),
            "{case}"
        );
        assert_eq!(own.background(), upgrade.shown["background"].as_str(), "{case}");
        assert_eq!(own.wallpaper_bytes(&upgrade.store).unwrap(), pixels, "{case}");
    }
}

#[test]
fn removed_styles_become_the_nearest_shape_and_keep_the_persons_fine_tuning() {
    let glass = Upgrade::new("glass").saved().preferences().visuals;
    assert_eq!(glass.style, Style::Crowbar);
    assert_eq!(glass.shadow, Shadow::Deep);
    assert_eq!(json!(glass.density), "spacious");
    let classic = Upgrade::new("classic").saved().preferences().visuals;
    assert_eq!(classic.style, Style::Sharp);
    assert_eq!(classic.shadow, Shadow::None);
    assert_eq!(json!(classic.density), "compact");
}

#[test]
fn paper_is_light_and_remembers_the_background_it_had() {
    let upgrade = Upgrade::new("paper");
    let saved = upgrade.saved();
    assert_eq!(saved.appearance(), Appearance::Light);
    assert!(saved.shows_edition(&builtin::warm_paper()));
    assert_eq!(saved.background_for(&builtin::warm_paper()), Some("nightwatch.png"));
    upgrade.store.apply_theme("nord", None).unwrap();
    let saved = upgrade.saved();
    assert_eq!(saved.background_for(&builtin::warm_paper()), Some("nightwatch.png"));
    assert_eq!(saved.recent(), ["nord", "warm-paper"]);
}

fn assert_kept(upgrade: &Upgrade, before: &BTreeMap<String, Vec<u8>>) {
    let folder = upgrade.store.appearance_directory().join(EARLIER_DIRECTORY);
    let kept = files(&folder);
    for (name, bytes) in before.iter().filter(|(name, _)| !name.ends_with(".sha256")) {
        assert_eq!(kept.get(name), Some(bytes), "{name}");
    }
    assert_eq!(folder.metadata().unwrap().permissions().mode() & 0o777, 0o700);
    let left = files(&upgrade.store.appearance_directory());
    assert!(
        !left.keys().any(|name| name.starts_with("revision-")),
        "{:?}",
        left.keys()
    );
}

#[test]
fn the_first_save_sets_every_earlier_file_aside_and_later_ones_never_touch_them() {
    for case in ["plain", "pins"] {
        let upgrade = Upgrade::new(case);
        let dir = upgrade.store.appearance_directory();
        let before = files(&dir);
        upgrade.save().unwrap();
        assert_kept(&upgrade, &before);
        let folder = dir.join(EARLIER_DIRECTORY);
        let kept = files(&folder);
        for pixel in 0..4 {
            let bytes = Origin::Personal.encode(1, 1, [pixel; 16], &[pixel; 4]).unwrap();
            upgrade
                .store
                .lock_appearance()
                .unwrap()
                .publish(DesktopChange {
                    wallpaper: WallpaperEdit::Personal(&bytes),
                    ..Default::default()
                })
                .unwrap();
        }
        upgrade.store.reset_appearance(false).unwrap();
        assert_eq!(files(&folder), kept);
        let earlier = tempfile::tempdir().unwrap();
        let old = ThemeStore::new(earlier.path().join("crowbaros"), earlier.path().join("system"));
        copy(&folder, &old.appearance_directory());
        assert_eq!(
            old.saved_appearance().unwrap().unwrap().revision(),
            upgrade.shown["revision"]
        );
        old.saved_appearance().unwrap().unwrap().wallpaper_bytes(&old).unwrap();
    }
}

#[test]
fn an_interruption_while_setting_files_aside_leaves_the_earlier_desktop_until_it_finishes() {
    let before = files(&fixture("pins"));
    let mut targets: Vec<_> = before
        .keys()
        .filter(|name| name.contains('-') || *name == "active.json")
        .collect();
    targets.sort();
    assert!(targets.len() > 6);
    for target in targets {
        let upgrade = Upgrade::new("pins");
        let dir = upgrade.store.appearance_directory();
        let original = files(&dir);
        let shown = upgrade.saved();
        let obstacle = dir.join(EARLIER_DIRECTORY).join(target);
        fs::create_dir_all(&obstacle).unwrap();
        assert!(upgrade.save().is_err(), "{target}");
        assert_eq!(upgrade.saved(), shown, "{target}");
        assert_eq!(files(&dir)["active.json"], original["active.json"], "{target}");
        upgrade.saved().wallpaper_bytes(&upgrade.store).unwrap();
        fs::remove_dir(&obstacle).unwrap();
        upgrade.save().unwrap();
        assert_kept(&upgrade, &original);
        assert_eq!(upgrade.saved().revision(), shown.revision() + 1);
    }
}

#[test]
fn an_interruption_beside_the_publication_is_finished_by_the_next_save() {
    for published in [false, true] {
        let upgrade = Upgrade::new("pins");
        let dir = upgrade.store.appearance_directory();
        let original = files(&dir);
        let shown = upgrade.saved();
        let head: Value = serde_json::from_slice(&original["active.json"]).unwrap();
        let record = format!("revision-{}.json", head["record"].as_str().unwrap());
        upgrade.save().unwrap();
        let next = upgrade.saved();
        fs::write(dir.join(&record), &original[&record]).unwrap();
        if published {
            assert_eq!(upgrade.saved(), next);
        } else {
            fs::write(dir.join("active.json"), &original["active.json"]).unwrap();
            assert_eq!(upgrade.saved(), shown);
        }
        upgrade.store.apply_theme("nord", None).unwrap();
        assert_kept(&upgrade, &original);
        assert_eq!(upgrade.saved().theme_id(), "nord");
    }
}

#[test]
fn a_damaged_version_2_record_is_never_replaced_except_by_a_reset_that_keeps_it() {
    for (name, damage) in [
        ("revision-", b"damaged".as_slice()),
        ("active.json", b"{\"schema_version\":2}"),
    ] {
        let upgrade = Upgrade::new("plain");
        let dir = upgrade.store.appearance_directory();
        for file in files(&dir).into_keys().filter(|file| file.starts_with(name)) {
            fs::write(dir.join(file), damage).unwrap();
        }
        let before = files(&dir);
        assert!(upgrade.store.saved_appearance().is_err());
        assert_eq!(upgrade.store.load_active(), ActiveTheme::fallback());
        assert!(upgrade.save().is_err());
        assert_eq!(files(&dir), before);
        let revision = upgrade.store.reset_appearance(false).unwrap().current().revision();
        if name == "revision-" {
            assert_eq!(revision, upgrade.shown["revision"].as_u64().unwrap() + 1);
        }
        let folder = files(&dir.join(EARLIER_DIRECTORY));
        for (file, bytes) in &before {
            let aside = if file == "active.json" {
                fs::read(dir.join("active.unreadable.json")).unwrap()
            } else if file.ends_with(".sha256") {
                continue;
            } else {
                folder[file].clone()
            };
            assert_eq!(&aside, bytes, "{file}");
        }
    }
}

#[test]
fn a_reset_needs_no_place_for_the_earlier_files_and_still_keeps_each_of_them() {
    let upgrade = Upgrade::new("pins");
    let dir = upgrade.store.appearance_directory();
    let before = files(&dir);
    fs::write(dir.join(EARLIER_DIRECTORY), "mine").unwrap();
    assert!(upgrade.save().is_err());
    upgrade.store.reset_appearance(false).unwrap();
    assert!(upgrade.saved().shows_edition(&builtin::nullkeel_dark()));
    upgrade.save().unwrap();
    upgrade.save().unwrap();
    let left: Vec<_> = files(&dir).into_values().collect();
    for (name, bytes) in before {
        assert!(left.contains(&bytes), "{name}");
    }
    assert!(left.contains(&b"mine".to_vec()));
}

#[test]
fn a_terminal_the_person_opted_out_of_stays_as_it_is_for_good() {
    for own in [true, false] {
        let upgrade = Upgrade::new("apps-unchanged");
        let store = &upgrade.store;
        let foot = store.xdg_config_dir().join("foot/theme.ini");
        let ghostty = store.config_dir().join("ghostty.conf");
        if own {
            fs::create_dir_all(foot.parent().unwrap()).unwrap();
            fs::write(&foot, "background=123456\n").unwrap();
            fs::write(&ghostty, "background = 123456\n").unwrap();
        }
        let untouched = || {
            for path in [&foot, &ghostty] {
                assert_eq!(fs::read(path).is_ok(), own);
            }
            if own {
                assert_eq!(fs::read_to_string(&foot).unwrap(), "background=123456\n");
                assert_eq!(fs::read_to_string(&ghostty).unwrap(), "background = 123456\n");
            }
            assert!(!store.xdg_config_dir().join("foot/foot.ini").exists());
        };
        let lock = store.lock_appearance().unwrap();
        let report = lock.project_app_files();
        assert_eq!(
            (report.foot, report.ghostty),
            (FileStatus::Personal, FileStatus::Personal)
        );
        for app in Application::ALL {
            assert_eq!(
                AppSupport::inspect(store, lock.current(), app),
                AppSupport::PersonalConfig
            );
        }
        drop(lock);
        untouched();
        store.apply_theme("nullkeel-light", None).unwrap();
        untouched();
        let lock = store.reset_appearance(false).unwrap();
        lock.project_app_files();
        untouched();
    }
}

fn locked(value: Option<Value>, own: Option<Value>) -> Value {
    let mut scopes = serde_json::Map::new();
    for (scope, value) in [("locked", value), ("installed:nord", own)] {
        if let Some(value) = value {
            scopes.insert(scope.into(), value);
        }
    }
    scopes.insert(
        "installed:tokyo-night".into(),
        json!({"interface": null, "monospace": null, "family": null, "size": 48}),
    );
    scopes.into()
}

fn slug(value: impl serde::Serialize) -> Value {
    serde_json::to_value(value).unwrap()
}

fn choice<T: Clone + std::fmt::Debug + 'static>(values: &[T]) -> impl Strategy<Value = [Option<T>; 2]> + use<T> {
    let one = proptest::option::of(prop::sample::select(values.to_vec()));
    [one.clone(), one]
}

fn pick<T: Copy>([locked, own]: [Option<T>; 2]) -> Option<T> {
    locked.or(own)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn each_choice_is_the_lock_or_else_the_applied_themes_own(
        interface in choice(&[Interface::Inter, Interface::IbmPlexSans, Interface::SourceSans3]),
        monospace in choice(&[Monospace::JetBrainsMono, Monospace::SourceCodePro, Monospace::IbmPlexMono]),
        family in choice(&["solid", "duotone"]),
        size in choice(&[20_u8, 32, 48]),
        treatment in choice(&["solid", "duotone"]),
        folder in choice(&["rose", "neutral"]),
        accent in choice(&["#ff8c42", "#112233", "#2e3440", "#ffffff"]),
        personal in any::<bool>(),
        reduced_motion in any::<bool>(),
    ) {
        let root = tempfile::tempdir().unwrap();
        let store = ThemeStore::new(root.path().join("crowbaros"), root.path().join("system"));
        let dir = store.appearance_directory();
        copy(&fixture("plain"), &dir);
        let head: Value = serde_json::from_slice(&fs::read(dir.join("active.json")).unwrap()).unwrap();
        let name = |id: &str| dir.join(format!("revision-{id}.json"));
        let mut record: Value = serde_json::from_slice(&fs::read(name(head["record"].as_str().unwrap())).unwrap()).unwrap();
        let font = |family: Option<Value>| family.map_or(Value::Null, |family| json!({"family": family, "weight": "bold"}));
        let fonts = |index: usize| {
            Some(json!({"interface": font(interface[index].map(slug)), "monospace": font(monospace[index].map(slug))}))
        };
        let pointer = |index: usize| Some(json!({"family": family[index], "size": size[index]}));
        let icon_lock = treatment[0].zip(folder[0]);
        record["reduced_motion"] = reduced_motion.into();
        record["design"]["personal_theme"] = personal.into();
        record["personalization"] = json!({
            "fonts": locked(fonts(0), fonts(1)),
            "cursors": locked(pointer(0), pointer(1)),
            "icons": {
                "locked": icon_lock.map(|(treatment, folder)| json!({"treatment": treatment, "folder": folder})),
                "themes": {"installed:nord": {"treatment": treatment[1], "folder": folder[1]}},
            },
            "locked_accent": accent[0],
            "accents": accent[1].map_or(json!({}), |color| json!({"installed:nord": color})),
        });
        if personal {
            let text = serde_json::to_string(&record["personalization"]).unwrap().replace("installed:nord", "personal:nord");
            record["personalization"] = serde_json::from_str(&text).unwrap();
        }
        let bytes = serde_json::to_vec(&record).unwrap();
        let id = format!("{:x}", Sha256::digest(&bytes));
        fs::write(name(&id), bytes).unwrap();
        fs::write(dir.join("active.json"), json!({"schema_version": 2, "revision": head["revision"], "record": id, "pins": {}}).to_string()).unwrap();

        let saved = store.saved_appearance().unwrap().unwrap();
        let AppearancePreferences { typography, icons, cursor, reduced_motion: reduced, .. } = *saved.preferences();
        prop_assert_eq!(reduced, reduced_motion);
        prop_assert_eq!(typography.interface.family, pick(interface).unwrap_or_default());
        prop_assert_eq!(typography.monospace.family, pick(monospace).unwrap_or_default());
        prop_assert_eq!(typography.interface.weight == Weight::Bold, pick(interface).is_some());
        prop_assert_eq!(slug(cursor.family), pick(family).unwrap_or("outline"));
        prop_assert_eq!(slug(cursor.size), pick(size).unwrap_or(24));
        let own = (treatment[1].unwrap_or("outline"), folder[1].unwrap_or("accent"));
        let (treatment, folder) = icon_lock.unwrap_or(own);
        prop_assert_eq!((slug(icons.treatment), slug(icons.folder)), (json!(treatment), json!(folder)));

        let nord = builtin::nord().colors;
        let colors = saved.colors();
        match pick(accent).map(|text| color::parse_hex(text).unwrap()) {
            None => prop_assert_eq!(colors, &nord),
            Some(chosen) => {
                let ratio = |ink| [nord.canvas, nord.surface, nord.surface_elevated]
                    .map(|ground| crowbar_theme::contrast_ratio(ink, ground))
                    .into_iter()
                    .fold(21., f64::min);
                prop_assert!(ratio(colors.accent) >= 4.5);
                prop_assert!(ratio(chosen) < 4.5 || colors.accent == chosen);
                prop_assert!(crowbar_theme::contrast_ratio(colors.on_accent, colors.accent) >= 4.5);
                prop_assert_eq!(&saved.display_colors().colors, colors);
                let restored = ThemeColors { accent: nord.accent, on_accent: nord.on_accent, ..colors.clone() };
                prop_assert_eq!(restored, nord);
            }
        }
    }
}
