// SPDX-License-Identifier: MIT

use crowbar_theme::{ThemeStore, builtin};
use std::{fs, os::unix::fs::symlink};

#[test]
#[cfg(feature = "validation")]
fn installed_families_match_the_resolver_including_the_start_of_each_cycle() {
    use crowbar_theme::validation::{LocalCatalog, resolve_bundle};
    use std::path::Path;

    const ORIGINALS: &str = include_str!("../../collection/originals.txt");
    let tmp = tempfile::tempdir().unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let store = ThemeStore::new(tmp.path().to_owned(), root.to_owned());
    let themes = store.list_themes();
    assert_eq!(ORIGINALS.lines().count(), 7);
    let community = [
        "catppuccin",
        "dracula",
        "gruvbox",
        "nord",
        "one-dark",
        "rose-pine",
        "solarized",
        "tokyo-night",
    ];
    assert_eq!(themes.len(), 44);
    let mut ids = std::collections::BTreeSet::new();
    let mut names = std::collections::BTreeSet::new();
    for theme in &themes {
        assert!(ids.insert(&theme.id));
        assert!(names.insert(&theme.name));
        let credit = theme.palette_credit().unwrap().unwrap();
        assert!(
            credit.contains(&theme.id) && credit.contains(&theme.author) && credit.contains("MIT"),
            "{credit}"
        );
        assert!(credit.chars().count() <= 128);
        let mut personal = theme.clone();
        personal.builtin = false;
        assert_eq!(personal.palette_credit().unwrap(), None);
    }
    let mut installed_variants = std::collections::BTreeSet::new();
    for id in ORIGINALS.lines().chain(community) {
        let folder = root.join("collection").join(id);
        let family = resolve_bundle(&folder, &LocalCatalog::new()).unwrap();
        assert!(family.report.warnings.is_empty());
        assert!(family.report.export_restrictions.is_empty());
        for (key, mut variant) in family.variants {
            let primary = family.report.default_variant == key;
            let installed = match (id, key.as_str()) {
                ("tokyo-night", "night") | ("nord" | "one-dark", "dark") => id.to_owned(),
                ("one-dark", "light") => "one-light".to_owned(),
                _ if primary && !community.contains(&id) => id.to_owned(),
                _ => format!("{id}-{key}"),
            };
            assert!(installed_variants.insert(installed.clone()));
            let entry = themes.iter().find(|t| t.id == installed).unwrap();
            assert!(entry.builtin);
            assert_eq!(entry.root_dir.as_deref(), Some(folder.as_path()), "{installed}");
            assert_eq!(family.attribution.author.as_ref(), Some(&entry.author));
            assert_eq!(entry.appearance, variant.appearance);
            let label = entry.variant_label().to_lowercase().replace(' ', "-").replace('é', "e");
            assert_eq!(label, key, "{installed}");
            assert_eq!(entry.colors, variant.colors);
            let start = variant
                .wallpapers
                .iter()
                .position(|w| Some(w) == variant.default_wallpaper.as_ref())
                .unwrap();
            variant.wallpapers.rotate_left(start);
            let original = !community.contains(&id);
            assert_eq!(entry.backgrounds.len(), if original { 5 } else { 2 });
            assert_eq!(entry.backgrounds.len(), variant.wallpapers.len());
            for (file, name) in entry.backgrounds.iter().zip(&variant.wallpapers) {
                let art = &family.wallpapers[name];
                assert_eq!(file, &art.file);
                assert_eq!(store.collection_family(entry, file), original.then_some(id));
                let path = store.resolve_background_path(entry, Some(file)).unwrap();
                assert_eq!(path, folder.join("wallpapers").join(file));
                assert_eq!(fs::read(path).unwrap(), art.bytes);
            }
        }
    }
    assert_eq!(installed_variants.len(), 38);
}

#[test]
fn the_community_catalog_has_one_choice_per_variant_and_uses_the_authored_names() {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().to_owned(), env!("CARGO_MANIFEST_DIR").into());
    let all = store.list_themes();
    assert_eq!(all.len(), 44);
    for (id, name) in [
        ("catppuccin-latte", "Catppuccin Latte"),
        ("catppuccin-frappe", "Catppuccin Frappé"),
        ("catppuccin-macchiato", "Catppuccin Macchiato"),
        ("catppuccin-mocha", "Catppuccin Mocha"),
        ("tokyo-night", "Tokyo Night"),
        ("tokyo-night-storm", "Tokyo Night Storm"),
        ("tokyo-night-light", "Tokyo Night Light"),
        ("nord", "Nord"),
        ("nord-light", "Nord Light"),
        ("gruvbox-dark", "Gruvbox Dark"),
        ("gruvbox-dark-hard", "Gruvbox Dark Hard"),
        ("gruvbox-dark-soft", "Gruvbox Dark Soft"),
        ("gruvbox-light", "Gruvbox Light"),
        ("gruvbox-light-hard", "Gruvbox Light Hard"),
        ("gruvbox-light-soft", "Gruvbox Light Soft"),
        ("rose-pine-main", "Rosé Pine"),
        ("rose-pine-moon", "Rosé Pine Moon"),
        ("rose-pine-dawn", "Rosé Pine Dawn"),
        ("dracula-classic", "Dracula Classic"),
        ("dracula-alucard", "Alucard Classic"),
        ("one-dark", "One Dark"),
        ("one-light", "One Light"),
        ("solarized-dark", "Solarized Dark"),
        ("solarized-light", "Solarized Light"),
    ] {
        let theme = all.iter().find(|theme| theme.id == id).unwrap();
        assert_eq!(theme.name, name);
        assert!(theme.builtin);
        assert_eq!(theme.backgrounds.len(), 2);
        assert!(theme.backgrounds.iter().all(|name| name.ends_with(".webp")));
    }
}

#[test]
fn variant_names_survive_missing_families_without_labeling_a_personal_override_as_the_original() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(tmp.path().join("config/crowbaros"), tmp.path().join("themes"));
    for (id, variant) in [
        ("nullkeel-black", "Black"),
        ("nullkeel-paper", "Paper"),
        ("nullkeel-mono", "Mono"),
        ("warm-paper", "Warm Paper"),
    ] {
        assert_eq!(store.get_theme(id).unwrap().variant_label(), variant);
    }
    let root = store.system_dir().join("collection/rose-pine");
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("theme.json"),
        include_bytes!("../../collection/rose-pine/theme.json"),
    )
    .unwrap();
    let moon = store.get_theme("rose-pine-moon").unwrap();
    assert_eq!(moon.variant_label(), "Moon");
    store.apply_theme(&moon.id, None, Some(true)).unwrap();
    fs::remove_file(root.join("theme.json")).unwrap();
    assert!(store.get_theme(&moon.id).is_none());
    let saved = store.display_appearance().unwrap();
    assert_eq!(saved.variant_label(), "Moon");
    let personal = store.user_themes_dir().join(&moon.id);
    fs::create_dir_all(&personal).unwrap();
    fs::write(personal.join("theme.json"), serde_json::to_vec(&moon).unwrap()).unwrap();
    assert_eq!(store.get_theme(&moon.id).unwrap().variant_label(), "Dark");
    assert_eq!(saved.variant_label(), "Moon");
    store.apply_theme(&moon.id, None, None).unwrap();
    assert_eq!(store.display_appearance().unwrap().variant_label(), "Dark");
}

#[test]
fn the_reviewed_palette_survives_unavailable_community_art_and_an_absent_catalog() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(tmp.path().join("config"), tmp.path().join("themes"));
    assert_eq!(store.list_themes().len(), 10);
    let embedded = store.get_theme("nord").unwrap();
    assert!(embedded.root_dir.is_none());
    assert_eq!(embedded.backgrounds, ["signal-feather.png", "quiet-signal.png"]);
    let root = store.system_dir().join("collection/nord");
    let art = root.join("wallpapers");
    fs::create_dir_all(&art).unwrap();
    fs::write(
        root.join("theme.json"),
        include_bytes!("../../collection/nord/theme.json"),
    )
    .unwrap();
    let light = store.get_theme("nord-light").unwrap();
    assert!(light.backgrounds.is_empty());
    let dark = store.get_theme("nord").unwrap();
    assert_eq!(dark.colors, embedded.colors);
    assert!(dark.backgrounds.is_empty());
    assert!(
        store
            .resolve_background_path(&dark, Some("signal-feather.png"))
            .is_none()
    );
    fs::write(art.join("short-day.webp"), b"available").unwrap();
    symlink(art.join("short-day.webp"), art.join("long-night.webp")).unwrap();
    for id in ["nord", "nord-light"] {
        let theme = store.get_theme(id).unwrap();
        assert_eq!(theme.backgrounds, ["short-day.webp"]);
        assert!(store.collection_family(&theme, "short-day.webp").is_none());
    }
    fs::remove_file(root.join("theme.json")).unwrap();
    assert_eq!(store.get_theme("nord"), Some(embedded));
    assert!(store.get_theme("nord-light").is_none());
}

#[test]
fn an_unusable_family_cannot_replace_embedded_choices_or_add_unlisted_variants() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(tmp.path().join("config"), tmp.path().join("themes"));
    let root = store.system_dir().join("collection/nord");
    let manifest = root.join("theme.json");
    let source = include_str!("../../collection/nord/theme.json");
    fs::create_dir_all(&root).unwrap();
    let check = || {
        assert_eq!(store.list_themes().len(), 10);
        assert_eq!(store.get_theme("nord"), Some(builtin::nord()));
        assert!(store.get_theme("nord-light").is_none());
    };
    fs::write(&manifest, "{").unwrap();
    check();
    let mut wrong_id: serde_json::Value = serde_json::from_str(source).unwrap();
    let mut unknown_variant = wrong_id.clone();
    let mut invalid_file = wrong_id.clone();
    wrong_id["id"] = "one-dark".into();
    unknown_variant["variants"]["daylight"] = unknown_variant["variants"]["light"].clone();
    invalid_file["wallpapers"]["short-day"]["file"] = "../short-day.webp".into();
    for data in [wrong_id, unknown_variant, invalid_file] {
        fs::write(&manifest, data.to_string()).unwrap();
        check();
    }
    fs::write(&manifest, source).unwrap();
    let other = tmp.path().join("other.json");
    fs::hard_link(&manifest, &other).unwrap();
    check();
    fs::remove_file(&manifest).unwrap();
    symlink(&other, &manifest).unwrap();
    check();
}

#[test]
fn missing_and_linked_art_are_skipped_and_existing_selections_still_win() {
    let tmp = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(tmp.path().join("config"), tmp.path().join("themes"));
    let root = store.system_dir().join("collection/ember");
    let art = root.join("wallpapers");
    fs::create_dir_all(&art).unwrap();
    fs::write(
        root.join("theme.json"),
        include_bytes!("../../collection/ember/theme.json"),
    )
    .unwrap();
    fs::write(art.join("caldera.webp"), b"present").unwrap();
    symlink(art.join("caldera.webp"), art.join("open-vein.webp")).unwrap();
    let theme = store.get_theme("ember").unwrap();
    assert_eq!(theme.backgrounds, ["caldera.webp"]);
    assert!(store.resolve_background_path(&theme, Some("open-vein.webp")).is_none());
    fs::remove_file(art.join("caldera.webp")).unwrap();
    assert!(store.get_theme("ember").unwrap().backgrounds.is_empty());
    let mut custom = builtin::nord();
    custom.id = "ember".into();
    for folder in [store.system_dir().join("ember"), store.user_themes_dir().join("ember")] {
        fs::create_dir_all(&folder).unwrap();
        custom.colors.accent += 1;
        fs::write(folder.join("theme.json"), serde_json::to_vec(&custom).unwrap()).unwrap();
        let selected = store.get_theme("ember").unwrap();
        assert_eq!(selected.colors, custom.colors);
        assert_eq!(selected.root_dir, Some(folder));
    }
    assert!(!store.get_theme("ember").unwrap().builtin);
    assert!(store.get_theme("ember-daylight").unwrap().builtin);
}
