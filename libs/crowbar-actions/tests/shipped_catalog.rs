// SPDX-License-Identifier: MIT
//! The recipes CrowbarOS ships, as the catalog shows them.
#![cfg(test)]

use crowbar_actions::vendor_apps::catalog::{CatalogApp, Machine, read};
use crowbar_actions::vendor_apps::recipe::{Format, Places};
use std::collections::{BTreeMap, BTreeSet};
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
    assert!(apps.len() >= 26);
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
        assert_eq!(
            entry.app.maker.is_some(),
            entry.download().is_some(),
            "a download names its `app.maker`, and {name}"
        );
        assert!(
            !entry
                .description
                .to_lowercase()
                .contains(&entry.app.name.to_lowercase()),
            "{name}'s `description` repeats its name"
        );
        let Some(recipe) = entry.download() else {
            continue;
        };
        let removal = recipe.remove.as_ref();
        let keeps = removal.is_some_and(|removal| !removal.keeps.is_empty());
        assert_eq!(keeps, removal.is_some_and(|removal| removal.holds.is_some()), "{name}");
        if !keeps {
            names_nothing_it_keeps.push(name.clone());
        }
    }
    assert_eq!(names_nothing_it_keeps, ["ghostty"]);
}

#[test]
fn what_an_app_keeps_never_takes_in_a_folder_where_the_person_s_work_is_known_to_be() {
    let known: BTreeMap<&str, &[&str]> = BTreeMap::from([
        (
            "antigravity-cli",
            &[".gemini/antigravity-cli/brain", ".gemini/antigravity-cli/scratch"][..],
        ),
        (
            "chatgpt",
            &[
                ".codex/worktrees",
                ".codex/generated_images",
                ".codex/visualizations",
                ".codex-workspaces",
                ".config/Codex/artifact-sessions",
            ],
        ),
        ("claude-code", &[".claude/worktrees"]),
        (
            "claude-desktop",
            &[
                ".config/Claude/scratch-workspaces",
                ".config/Claude/local-agent-mode-sessions",
                ".config/Claude/cowork-user-files",
                ".config/Claude/cowork-managed",
                ".config/Claude/saved-changes",
                ".config/Claude/glacier",
            ],
        ),
        ("codex", &[".codex/worktrees", ".codex/generated_images"]),
        ("cursor", &[".cursor/worktrees", ".cursor/projects"]),
        ("t3-code", &[".t3/worktrees", ".t3/scratch", ".t3/projects"]),
        ("vscode", &[".copilot/chats"]),
    ]);
    for app in shipped() {
        let Some(recipe) = app.found.entry.download() else {
            continue;
        };
        let removal = recipe.remove.clone().unwrap_or_default();
        let work = known.get(app.found.name.as_str()).copied().unwrap_or_default();
        assert_eq!(removal.work, work, "{}", app.found.name);
        for kept in &removal.keeps {
            for work in known.values().copied().flatten() {
                assert!(
                    !Path::new(work).starts_with(kept),
                    "{}: {kept} holds {work}",
                    app.found.name
                );
            }
        }
    }
}

#[test]
fn an_app_that_shares_a_folder_with_another_says_so_before_how_to_delete_what_it_keeps() {
    let said: BTreeMap<String, String> = shipped()
        .into_iter()
        .filter_map(|app| {
            let holds = app.found.entry.download()?.remove.as_ref()?.holds.clone()?;
            Some((app.found.name.clone(), holds))
        })
        .collect();
    for (app, says) in [
        ("chatgpt", "sign-in and chats in ~/.codex"),
        ("codex", "ChatGPT app uses them too"),
        ("claude-desktop", "not what is in ~/.claude,"),
        ("claude-code", "Claude Desktop uses them too"),
        ("vscode", "not what is in ~/.copilot,"),
    ] {
        assert!(said[app].contains(says), "{app}: {}", said[app]);
    }
}

#[test]
fn the_web_apps_are_those_people_are_offered_and_no_two_open_alike() {
    let apps = shipped();
    let web: Vec<_> = apps
        .iter()
        .filter_map(|app| Some((app.found.name.as_str(), app.found.entry.web()?)))
        .collect();
    let names: Vec<&str> = web.iter().map(|(name, _)| *name).collect();
    assert_eq!(
        names,
        [
            "discord",
            "figma",
            "linear",
            "microsoft-teams",
            "notion",
            "todoist",
            "whatsapp",
            "zoom"
        ]
    );
    for (name, site) in &web {
        let alike: Vec<_> = web.iter().filter(|(_, other)| other.is_at(&site.address)).collect();
        assert_eq!(alike.len(), 1, "{name}: {alike:?}");
    }
}

#[test]
fn a_program_that_looks_for_its_makers_launcher_entry_finds_it_under_the_recipe_s_name() {
    let mut under_another_name = Vec::new();
    let mut unnamed_in_the_recipe = Vec::new();
    for app in shipped() {
        let name = app.found.name;
        let Some(recipe) = app.found.entry.download() else {
            continue;
        };
        let entry = recipe.desktop.as_ref().and_then(|desktop| desktop.entry.as_ref());
        match entry.map(|entry| Path::new(entry).file_stem().unwrap()) {
            Some(entry) if entry != name.as_str() => under_another_name.push(name),
            None if recipe.format == Format::Appimage => unnamed_in_the_recipe.push(name),
            _ => {}
        }
    }
    assert_eq!(under_another_name, ["claude-desktop", "t3-code", "vscode", "zed"]);
    assert_eq!(unnamed_in_the_recipe, ["ghostty", "obsidian", "zen"]);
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
