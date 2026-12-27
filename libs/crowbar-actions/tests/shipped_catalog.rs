// SPDX-License-Identifier: MIT
//! The recipes CrowbarOS ships, as the catalog shows them.
#![cfg(test)]

use crowbar_actions::vendor_apps::catalog::{CatalogApp, Machine, read};
use crowbar_actions::vendor_apps::recipe::{Format, Group, Places};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const FROM_VOID: &str = "Apps whose icon is from Void";

fn recipes() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("recipes")
}

fn shipped() -> Vec<CatalogApp> {
    let empty = tempfile::tempdir().unwrap();
    let places = Places {
        person: empty.path().join("person"),
        shipped: recipes(),
    };
    let machine = Machine::of(empty.path().into());
    let (apps, warnings) = read(&places, &machine);
    assert_eq!(warnings, [""; 0]);
    assert!(apps.len() >= 36);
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
        if entry.web().is_some() {
            continue;
        }
        let removal = entry.removal();
        let keeps = removal.is_some_and(|removal| !removal.keeps.is_empty());
        assert_eq!(keeps, removal.is_some_and(|removal| removal.holds.is_some()), "{name}");
        if !keeps {
            names_nothing_it_keeps.push(name.clone());
        }
    }
    assert_eq!(
        names_nothing_it_keeps,
        ["docker", "ghostty", "libreoffice", "tailscale"]
    );
}

#[test]
fn what_an_app_keeps_never_takes_in_a_folder_where_the_person_s_work_is_known_to_be() {
    let known: BTreeMap<&str, &[&str]> = BTreeMap::from([
        (
            "antigravity-cli",
            &[".gemini/antigravity-cli/brain", ".gemini/antigravity-cli/scratch"][..],
        ),
        ("blender", &[".config/blender"]),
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
        (
            "gimp",
            &[
                ".config/GIMP/3.2/backups",
                ".config/GIMP/3.2/brushes",
                ".config/GIMP/3.2/curves",
                ".config/GIMP/3.2/dynamics",
                ".config/GIMP/3.2/environ",
                ".config/GIMP/3.2/extensions",
                ".config/GIMP/3.2/filters",
                ".config/GIMP/3.2/fonts",
                ".config/GIMP/3.2/fractalexplorer",
                ".config/GIMP/3.2/gfig",
                ".config/GIMP/3.2/gflare",
                ".config/GIMP/3.2/gimpressionist",
                ".config/GIMP/3.2/gradients",
                ".config/GIMP/3.2/icons",
                ".config/GIMP/3.2/interpreters",
                ".config/GIMP/3.2/levels",
                ".config/GIMP/3.2/modules",
                ".config/GIMP/3.2/palettes",
                ".config/GIMP/3.2/patterns",
                ".config/GIMP/3.2/plug-ins",
                ".config/GIMP/3.2/scripts",
                ".config/GIMP/3.2/splashes",
                ".config/GIMP/3.2/templates",
                ".config/GIMP/3.2/themes",
                ".config/GIMP/3.2/tool-presets",
            ],
        ),
        (
            "kdenlive",
            &[
                ".local/share/kdenlive/library",
                ".local/share/kdenlive/titles",
                ".local/share/kdenlive/.backup",
                ".local/share/kdenlive/lumas",
                ".local/share/kdenlive/luts",
            ],
        ),
        ("libreoffice", &[".config/libreoffice/4/user"]),
        ("t3-code", &[".t3/worktrees", ".t3/scratch", ".t3/projects"]),
        ("vscode", &[".copilot/chats"]),
    ]);
    for app in shipped() {
        let removal = app.found.entry.removal().cloned().unwrap_or_default();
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
fn every_path_an_app_keeps_is_the_app_s_own_or_what_is_there_is_named() {
    let mut sorted: BTreeMap<String, BTreeMap<String, String>> =
        toml::from_str(include_str!("kept_paths.toml")).unwrap();
    for app in shipped() {
        let name = app.found.name.as_str();
        let removal = app.found.entry.removal().cloned().unwrap_or_default();
        let holds = removal.holds.unwrap_or_default();
        let paths = sorted.remove(name).unwrap_or_default();
        for (path, words) in paths.iter().filter(|(_, words)| *words != "the app's own") {
            for word in words.split(", ") {
                assert!(
                    holds.contains(word),
                    "{name} does not say that {word:?} is in {path}: {holds}"
                );
            }
        }
        assert_eq!(
            paths.into_keys().collect::<BTreeSet<_>>(),
            removal.keeps.into_iter().collect(),
            "{name}: find what of the person's is under each kept path, name it in `holds` or spare it in `work`, and say so in kept_paths.toml"
        );
    }
    assert_eq!(sorted.into_keys().collect::<Vec<_>>(), [""; 0], "no such recipe");
}

#[test]
fn a_browser_names_the_cache_that_goes_with_its_profile() {
    let mut profiles = 0;
    for app in shipped() {
        let entry = &app.found.entry;
        if entry.app.group != Some(Group::Browsers) {
            continue;
        }
        let keeps = entry.removal().cloned().unwrap_or_default().keeps;
        for profile in keeps.iter().filter_map(|path| path.strip_prefix(".config/")) {
            profiles += 1;
            let cache = format!(".cache/{profile}");
            assert!(keeps.contains(&cache), "{}: {cache}", app.found.name);
        }
    }
    assert!(profiles > 0);
}

#[test]
fn what_stays_outside_the_home_is_said_in_one_sentence() {
    for app in shipped() {
        let Some(stays) = app.found.entry.void().and_then(|void| void.stays.as_ref()) else {
            continue;
        };
        assert!(
            stays.ends_with('.') && !stays.contains(". "),
            "{}: {stays}",
            app.found.name
        );
    }
}

#[test]
fn apps_that_cannot_share_the_screen_say_so_in_the_same_words() {
    let of_the_window = "Apps can't share your screen on CrowbarOS yet, so you can't share it in a call.";
    let but_a_tab =
        "In a call you can share a browser tab. Sharing a window or the whole screen doesn't work on CrowbarOS yet.";
    let mut said = BTreeMap::new();
    for app in shipped() {
        let about_the_screen =
            |note: &&String| note.to_lowercase().contains("screen") && !note.contains("lock the screen");
        for note in app.found.entry.app.notes.iter().filter(about_the_screen) {
            said.insert(app.found.name.clone(), note.clone());
        }
    }
    let with = |words: &str| -> Vec<&str> {
        let apps = said.iter().filter(|(_, note)| *note == words);
        apps.map(|(name, _)| name.as_str()).collect()
    };
    assert_eq!(
        with(of_the_window),
        [
            "discord",
            "firefox",
            "microsoft-teams",
            "signal",
            "slack",
            "telegram",
            "zen",
            "zoom"
        ]
    );
    assert_eq!(
        with(but_a_tab),
        ["brave-browser", "google-chrome", "microsoft-edge", "vivaldi"]
    );
    assert_eq!(said.len(), 12, "{said:?}");
}

#[test]
fn an_app_with_no_window_or_with_another_name_in_the_launcher_says_what_the_person_has_to_know() {
    let apps = shipped();
    let app = |name: &str| &apps.iter().find(|app| app.found.name == name).unwrap().found.entry.app;
    for (name, says) in [
        ("cursor", "the launcher shows it under that name"),
        ("docker", "a service that runs as root from each start"),
        ("docker", "adds rules to the firewall"),
        ("syncthing", "To stop it, open Syncthing Web UI"),
    ] {
        assert!(app(name).notes.iter().any(|note| note.contains(says)), "{name}: {says}");
    }
    assert!(app("cursor").words.contains(&"grok".to_string()));
}

#[test]
fn an_app_that_shares_a_folder_with_another_says_so_before_how_to_delete_what_it_keeps() {
    let said: BTreeMap<String, String> = shipped()
        .into_iter()
        .filter_map(|app| {
            let holds = app.found.entry.removal()?.holds.clone()?;
            Some((app.found.name.clone(), holds))
        })
        .collect();
    for (app, says) in [
        ("chatgpt", "sign-in and chats in ~/.codex"),
        ("codex", "ChatGPT app uses them too"),
        ("claude-desktop", "not what is in ~/.claude,"),
        ("claude-code", "Claude Desktop uses them too"),
        ("vscode", "but not ~/.copilot"),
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
fn only_voids_blender_entry_skips_the_gnome_window_frame() {
    let apps = shipped();
    let blender = apps.iter().find(|app| app.found.name == "blender").unwrap();
    let void = blender.found.entry.void().unwrap();
    assert_eq!(void.packages, ["blender"]);
    let entry = void.entry.as_deref().unwrap();
    let system = Path::new("/usr/share/applications");
    for (path, expected) in [
        (system.join(entry), Some("CrowbarOS")),
        (system.join("other.desktop"), None),
        (Path::new("/usr/local/share/applications").join(entry), None),
        (Path::new("/home/alex/.local/share/applications").join(entry), None),
    ] {
        let command = crowbar_actions::apps::gio_launch(std::process::Command::new("gio"), &path, &[]);
        let original = command
            .get_envs()
            .find(|(name, _)| *name == "ORIGINAL_XDG_CURRENT_DESKTOP");
        assert_eq!(
            original.and_then(|(_, value)| value),
            expected.map(std::ffi::OsStr::new)
        );
    }
}

#[test]
fn the_void_apps_name_their_packages_and_none_is_another_app_of_the_same_name() {
    let mut packages = BTreeMap::new();
    for app in shipped() {
        let Some(void) = app.found.entry.void() else {
            continue;
        };
        for package in &void.packages {
            let other = packages.insert(package.clone(), app.found.name.clone());
            assert_eq!(other, None, "{package} is of two apps");
        }
    }
    assert_eq!(packages.get("notion"), None, "Void's notion is a window manager");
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
    assert_eq!(
        under_another_name,
        ["1password", "claude-desktop", "t3-code", "vscode", "zed"]
    );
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
    let from_void = listed_icons(FROM_VOID);
    let none = listed_icons("Apps with no icon here");
    assert_eq!(from_void.intersection(&none).next(), None);
    assert_eq!(&from_void | &none, without);
    for app in shipped() {
        let has_a_window = app.found.entry.void().is_some_and(|void| void.entry.is_some());
        assert_eq!(from_void.contains(&app.found.name), has_a_window, "{}", app.found.name);
    }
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
    let from_void = listed_icons(FROM_VOID);
    for app in shipped() {
        if from_void.contains(&app.found.name) {
            continue;
        }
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
