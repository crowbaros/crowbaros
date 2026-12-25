// SPDX-License-Identifier: MIT

mod afterglow;
mod dusk;
mod ember;
mod evergreen;
mod glacier;
mod graphite;
mod porcelain;

use crowbar_theme::{
    ThemeStore,
    procedural::{render, supports},
};
use std::path::Path;

fn capitalized(name: &str) -> String {
    name[..1].to_uppercase() + &name[1..]
}

fn assert_no_painter(family: &str, file: &str) {
    assert!(!supports(family, file), "{family} has a painter for {file:?}");
    assert!(render(family, file, 32, 18, &|| panic!("unknown artwork ran")).is_none());
}

#[test]
fn every_installed_variant_has_painters_for_its_exact_file_names_alone() {
    let config = tempfile::tempdir().unwrap();
    let system = Path::new(env!("CARGO_MANIFEST_DIR"));
    let store = ThemeStore::new(config.path().to_owned(), system.to_owned());
    let mut installed = Vec::new();
    for (family, variant) in [
        ("afterglow", "afterglow-daylight"),
        ("dusk", "dusk-daylight"),
        ("ember", "ember-daylight"),
        ("evergreen", "evergreen-daylight"),
        ("glacier", "glacier-daylight"),
        ("graphite", "graphite-daylight"),
        ("porcelain", "porcelain-dark"),
    ] {
        for id in [family, variant] {
            let files = store.get_theme(id).unwrap().backgrounds;
            assert_eq!(files.len(), 5, "{id}");
            for file in &files {
                assert!(supports(family, file), "{id} has no painter for {file}");
                for unknown in [variant, "unknown", &capitalized(family)] {
                    assert_no_painter(unknown, file);
                }
                for unknown in [
                    file.strip_suffix(".webp").unwrap(),
                    &capitalized(file),
                    &format!("wallpapers/{file}"),
                    &format!("../{file}"),
                    &format!("{file}\0"),
                ] {
                    assert_no_painter(family, unknown);
                }
            }
            installed.push((family, files));
        }
    }
    for (family, own) in &installed {
        for (_, files) in &installed {
            for file in files.iter().filter(|file| !own.contains(file)) {
                assert_no_painter(family, file);
            }
        }
    }
}
