// SPDX-License-Identifier: MIT
//! The recipes CrowbarOS ships, as the catalog shows them.
#![cfg(test)]

use crowbar_actions::vendor_apps::catalog::{CatalogApp, Machine, read};
use crowbar_actions::vendor_apps::recipe::Places;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn recipes() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("recipes")
}

fn shipped() -> Vec<CatalogApp> {
    let empty = tempfile::tempdir().unwrap();
    let places = Places {
        person: empty.path().join("person"),
        shipped: recipes(),
    };
    let machine = Machine {
        home: empty.path().into(),
    };
    let (apps, warnings) = read(&places, &machine);
    assert_eq!(warnings, [""; 0]);
    assert!(apps.len() >= 11);
    apps
}

fn listed_icons(heading: &str) -> BTreeSet<String> {
    let text = std::fs::read_to_string(recipes().join("ICONS.md")).unwrap();
    let (_, section) = text.split_once(&format!("## {heading}\n")).unwrap();
    let section = section.split("\n## ").next().unwrap();
    section
        .lines()
        .filter_map(|line| line.strip_prefix("| `")?.split_once('`'))
        .map(|(name, _)| name.to_string())
        .collect()
}

#[test]
fn every_shipped_app_has_what_the_catalog_shows_of_it() {
    let mut names_nothing_it_keeps = Vec::new();
    for app in shipped() {
        let entry = &app.found.entry;
        let name = &app.found.name;
        assert!(entry.app.group.is_some(), "{name} has no `app.group`");
        assert!(entry.app.maker.is_some(), "{name} has no `app.maker`");
        assert!(
            !entry
                .description
                .to_lowercase()
                .contains(&entry.app.name.to_lowercase()),
            "{name}'s `description` repeats its name"
        );
        let removal = entry.download().remove.as_ref();
        let keeps = removal.is_some_and(|removal| !removal.keeps.is_empty());
        assert_eq!(keeps, removal.is_some_and(|removal| removal.holds.is_some()), "{name}");
        if !keeps {
            names_nothing_it_keeps.push(name.clone());
        }
    }
    assert_eq!(names_nothing_it_keeps, ["ghostty"]);
}

#[test]
fn every_icon_has_a_source_and_every_app_with_none_has_a_reason() {
    let mut icons = BTreeSet::new();
    let mut without = BTreeSet::new();
    for app in shipped() {
        let name = &app.found.name;
        let there: Vec<String> = ["svg", "png"]
            .map(|extension| format!("{name}.{extension}"))
            .into_iter()
            .filter(|file| recipes().join(file).is_file())
            .collect();
        assert!(there.len() <= 1, "{there:?}");
        if there.is_empty() {
            without.insert(name.clone());
        }
        icons.extend(there);
    }
    assert_eq!(listed_icons("Icons"), icons);
    assert_eq!(listed_icons("Apps with no icon here"), without);
    let images = std::fs::read_dir(recipes())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|file| file.ends_with(".svg") || file.ends_with(".png"))
        .collect();
    assert_eq!(icons, images);
}

#[cfg(feature = "icons")]
#[test]
fn every_shipped_icon_draws_at_each_size_it_is_shown_at() {
    let without = listed_icons("Apps with no icon here");
    for app in shipped() {
        for edge in [48, 72, 256] {
            let drawn = app.draw_icon(edge);
            if without.contains(&app.found.name) {
                assert_eq!(drawn, None);
                continue;
            }
            let pixels = drawn.unwrap_or_else(|| panic!("{} does not draw at {edge}", app.found.name));
            assert_eq!(pixels.len(), (edge * edge * 4) as usize);
            let inked = pixels.iter().skip(3).step_by(4).filter(|alpha| **alpha > 128).count();
            assert!(
                inked * 10 > pixels.len() / 4,
                "{} is nearly empty at {edge}",
                app.found.name
            );
        }
    }
}
