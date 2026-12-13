// SPDX-License-Identifier: MIT

use crowbar_theme::{ThemeStore, builtin};
use std::{fs, os::unix::fs::symlink};

#[test]
#[cfg(feature = "validation")]
fn installed_originals_match_the_resolver_including_the_start_of_each_cycle() {
    use crowbar_theme::BUILTIN_THEME_IDS;
    use crowbar_theme::validation::{LocalCatalog, resolve_bundle};
    use std::path::Path;

    const ORIGINALS: &str = include_str!("../collection/originals.txt");
    let tmp = tempfile::tempdir().unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let store = ThemeStore::new(tmp.path().to_owned(), root.to_owned());
    let themes = store.list_themes();
    assert_eq!(ORIGINALS.lines().count(), 7);
    assert_eq!(themes.len(), BUILTIN_THEME_IDS.len() + 14);
    for id in ORIGINALS.lines() {
        let folder = root.join("collection").join(id);
        let family = resolve_bundle(&folder, &LocalCatalog::new()).unwrap();
        assert!(family.report.warnings.is_empty());
        assert!(family.report.export_restrictions.is_empty());
        for (key, mut variant) in family.variants {
            let primary = family.report.default_variant == key;
            let installed = if primary { id.to_owned() } else { format!("{id}-{key}") };
            let entry = themes.iter().find(|t| t.id == installed).unwrap();
            assert!(entry.builtin);
            assert_eq!(entry.appearance, variant.appearance);
            assert_eq!(entry.colors, variant.colors);
            let start = variant
                .wallpapers
                .iter()
                .position(|w| Some(w) == variant.default_wallpaper.as_ref())
                .unwrap();
            variant.wallpapers.rotate_left(start);
            assert_eq!(entry.backgrounds.len(), 5);
            for (file, name) in entry.backgrounds.iter().zip(&variant.wallpapers) {
                let art = &family.wallpapers[name];
                assert_eq!(file, &art.file);
                let path = store.resolve_background_path(entry, Some(file)).unwrap();
                assert_eq!(path, folder.join("wallpapers").join(file));
                assert_eq!(fs::read(path).unwrap(), art.bytes);
            }
        }
    }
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
        include_bytes!("../collection/ember/theme.json"),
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
