// SPDX-License-Identifier: MIT

use super::{TempHome, Value};
use serde_json::json;
use std::{fs, path::Path};

const EXAMPLES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../crowbar-theme/tests/fixtures/theme-v2"
);

#[test]
fn favorites_and_recent_themes_survive_restart_without_changing_the_active_appearance() {
    let home = TempHome::new("theme-favorites");
    let run = |args: &[&str], input| {
        let result = home.run(args, input);
        assert!(result.status.success(), "{args:?}");
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    };
    let favorite = run(&["theme", "favorite", "nord", "--json"], None);
    assert_eq!(favorite, json!({"id":"nord","favorite":true}));
    let entry = |id: &str| {
        let page = run(&["theme", "list", "--json"], None);
        page["themes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == id)
            .unwrap()
            .clone()
    };
    let nord = entry("nord");
    assert_eq!(nord["favorite"], true);
    assert_eq!(nord["recent_rank"], Value::Null);
    let paths = home.appearance_paths();
    assert!(!paths.theme_store().appearance_directory().exists());
    for id in ["nord", "nullkeel-light", "nullkeel-light"] {
        run(&["theme", "apply", id, "--json"], None);
    }
    assert_eq!(entry("nullkeel-light")["recent_rank"], 1);
    assert_eq!(entry("nord")["recent_rank"], 2);
    let saved = run(&["appearance", "get", "--json"], None);
    let off = run(
        &["theme", "favorite", "--json", "--input", "-"],
        Some(r#"{"id":"nord","remove":true}"#),
    );
    assert_eq!(off["favorite"], false);
    assert_eq!(entry("nord")["favorite"], false);
    assert_eq!(run(&["appearance", "get", "--json"], None), saved);
    let invalid = home.run(&["theme", "favorite", "--other", "--remove"], None);
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("Usage: crowbar theme favorite"));
    for args in [
        vec!["theme", "favorite", "unknown"],
        vec!["theme", "favorite", "../nord"],
        vec!["theme", "favorite", "nord", "--force"],
        vec!["theme", "favorite", "--input", r#"{"id":"nord","remove":null}"#],
        vec!["theme", "favorite", "--input", r#"{"id":"nord","path":"other"}"#],
    ] {
        assert!(!home.run(&args, None).status.success());
    }
}

#[test]
fn a_local_picture_survives_theme_switches_until_follow_restores_the_previous_selection() {
    let home = TempHome::new("wallpaper-pin");
    let paths = home.appearance_paths();
    let store = paths.theme_store();
    let source = home.root.join("portrait with spaces.png");
    let black = store.get_theme("nullkeel-black").unwrap();
    fs::copy(
        store.resolve_background_path(&black, Some("black.png")).unwrap(),
        &source,
    )
    .unwrap();
    let run = |args: &[&str], input| {
        let output = home.run(args, input);
        assert!(output.status.success());
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(!text.contains("portrait with spaces") && !text.contains(home.root.to_str().unwrap()));
        serde_json::from_str::<Value>(&text).unwrap()
    };
    let original = run(&["theme", "apply", "nord", "quiet-signal.png", "--json"], None);
    let pin = run(&["wallpaper", "pin", source.to_str().unwrap(), "--json"], None);
    assert_eq!(pin["revision"], 2);
    assert_eq!(pin["wallpaper_pinned"], true);
    assert_eq!(pin["wallpaper_origin"], "personal");
    let state = home.run(&["appearance", "get"], None);
    assert!(
        String::from_utf8(state.stdout)
            .unwrap()
            .contains("wallpaper-pinned: true")
    );
    let input = json!({"path":source}).to_string();
    let again = run(&["wallpaper", "pin", "--json", "--input", "-"], Some(&input));
    assert_eq!(again, pin);
    fs::remove_file(&source).unwrap();
    for id in ["nullkeel-black", "nord"] {
        let updated = run(&["theme", "apply", id, "--json"], None);
        assert_eq!(updated["wallpaper_revision"], again["wallpaper_revision"]);
        assert_eq!(updated["wallpaper_pinned"], true);
        assert_eq!(updated["selected_background"], Value::Null);
    }
    let previous = store.saved_appearance().unwrap().unwrap();
    for args in [
        vec!["wallpaper", "next", "--json"],
        vec!["wallpaper", "follow", "bad", "--json"],
        vec!["wallpaper", "follow", "--input", r#"{"force":true}"#, "--json"],
        vec!["wallpaper", "pin", "--input", r#"{"path":"missing.png"}"#, "--json"],
        vec!["wallpaper", "pin", source.to_str().unwrap(), "--json"],
    ] {
        let failed = home.run(&args, None);
        assert!(!failed.status.success());
        assert!(
            !String::from_utf8(failed.stderr)
                .unwrap()
                .contains("portrait with spaces")
        );
        assert_eq!(store.saved_appearance().unwrap().unwrap(), previous);
    }
    let follow = run(&["wallpaper", "follow", "--input", "-", "--json"], Some("{}"));
    assert_eq!(follow["revision"], 5);
    assert_eq!(follow["wallpaper_pinned"], false);
    assert_eq!(follow["wallpaper_origin"], "bundled");
    assert_eq!(follow["selected_background"], original["selected_background"]);
}

#[test]
fn named_choices_round_trip_between_the_command_and_the_library() {
    use crowbar_actions::appearance::{self, AppearanceChange, ThemeListArgs};

    let home = TempHome::new("named-themes");
    let paths = home.appearance_paths();
    let store = paths.theme_store();
    let run = |args: &[&str], input| {
        let output = home.run(args, input);
        assert!(output.status.success(), "{args:?} {output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    for (thing, act, expected) in [
        ("theme", "list", "[--offset"),
        ("theme", "apply", "<id> [<background>]"),
        ("wallpaper", "set", "<background|id|@solid|@gradient>"),
        ("wallpaper", "list", "--json"),
        ("wallpaper", "add", "<image> [--generated]"),
        ("wallpaper", "remove", "<id>"),
        ("wallpaper", "adjust", "[--fit fill|fit|center]"),
        ("wallpaper", "next", "--json"),
        ("wallpaper", "pin", "<image>"),
        ("wallpaper", "follow", "--json"),
    ] {
        let help = home.run(&[thing, act, "--help"], None);
        assert!(help.status.success());
        let text = String::from_utf8(help.stdout).unwrap();
        assert!(text.contains(expected) && text.contains("--input"), "{text}");
    }
    let initial = run(&["theme", "list", "--json"], None);
    assert_eq!(initial["active"]["revision"], 0);
    assert!(!home.xdg_config.exists());

    let black = store.get_theme("nullkeel-black").unwrap();
    assert_eq!(black.backgrounds, ["black.png", "quiet-signal.png"]);
    let harbor = run(&["theme", "create", "Harbor", "--from=nullkeel-black", "--json"], None);
    let page = run(&["theme", "list", "--offset", "1", "--json"], None);
    let args = ThemeListArgs {
        offset: 1,
        hidden: false,
    };
    let expected = appearance::list_themes(&paths, &args).unwrap();
    assert_eq!(page, serde_json::to_value(expected).unwrap());
    assert!(
        page["themes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == harbor["id"] && item["origin"] == "personal")
    );
    run(&["appearance", "set", "--text-size", "16", "--json"], None);
    for (revision, id, file) in [
        (2, "nord", "quiet-signal.png"),
        (3, "tokyo-night", "nightwatch.png"),
        (4, "harbor", "quiet-signal.png"),
    ] {
        let mut saved = run(&["theme", "apply", id, file, "--json"], None);
        let applications = saved.as_object_mut().unwrap().remove("applications").unwrap();
        assert_eq!(applications["revision"], revision);
        assert_eq!(applications["gtk4"], "restart-required");
        assert_eq!(saved["theme_id"], id);
        assert_eq!(saved["revision"], revision);
        assert_eq!(saved["appearance"], "dark");
        assert_eq!(saved["text_size"], 16);
        assert_eq!(saved["selected_background"], file);
        assert_eq!(saved, serde_json::to_value(appearance::get(&paths).unwrap()).unwrap());
        assert_eq!(saved, run(&["appearance", "get", "--json"], None));
        assert_eq!(saved, run(&["theme", "list", "--json"], None)["active"]);
    }
    let first = run(&["wallpaper", "set", "black.png", "--json"], None);
    assert_eq!(first["background"], "black.png");
    let second = run(&["wallpaper", "next", "--json"], None);
    assert_eq!(second["background"], "quiet-signal.png");
    assert_ne!(first["wallpaper_revision"], second["wallpaper_revision"]);
    let human = home.run(&["appearance", "get"], None);
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(
        text.contains("theme: harbor (Dark)") && text.contains("background: quiet-signal.png"),
        "{text}"
    );
    assert!(
        text.contains("wallpaper-origin: bundled") && text.contains("revision: 6"),
        "{text}"
    );
    let change = AppearanceChange {
        theme: Some("nord".into()),
        ..Default::default()
    };
    let applied = appearance::apply(&paths, &change).unwrap();
    assert_eq!(
        run(&["appearance", "get", "--json"], None),
        serde_json::to_value(applied.appearance).unwrap()
    );
    let from_stdin = run(
        &["theme", "apply", "--input", "-", "--json"],
        Some(r#"{"id":"harbor"}"#),
    );
    assert_eq!(from_stdin["background"], second["background"]);
    let set = run(
        &["wallpaper", "set", "--input", "-", "--json"],
        Some(r#"{"background":"black.png"}"#),
    );
    assert_eq!(set["selected_background"], "black.png");
    let head = fs::read(store.active_path()).unwrap();
    for args in [
        &["theme", "apply", "missing", "--json"][..],
        &["theme", "apply", "nord", "nightwatch.png", "--json"],
        &["theme", "apply", "harbor", "black.png", "extra", "--json"],
        &["theme", "list", "--offset", "-1", "--json"],
        &["wallpaper", "set", "nightwatch.png", "--json"],
        &["wallpaper", "set", "--json"],
        &["wallpaper", "next", "extra", "--json"],
        &["wallpaper", "next", "--input", "null", "--json"],
        &["theme", "list", "--input", "null", "--json"],
    ] {
        let out = home.run(args, None);
        assert_eq!(out.status.code(), Some(2), "{args:?} {out:?}");
        assert_eq!(fs::read(store.active_path()).unwrap(), head);
    }
}

#[test]
fn theme_validate_accepts_a_local_parent_by_flags_or_stdin_and_distinguishes_warnings() {
    let home = TempHome::new("theme-validation");
    let out = home.run(&["theme", "validate", "--help"], None);
    assert!(out.status.success());
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .contains("<path> [--parent <path>]")
    );
    let base = format!("{EXAMPLES}/valid/harbor");
    let amber = format!("{EXAMPLES}/valid/harbor-amber/theme.json");
    let args = ["theme", "validate", &amber, "--parent", &base, "--json"];
    let flags = home.run(&args, None);
    assert!(flags.status.success(), "{flags:?}");
    let report: Value = serde_json::from_slice(&flags.stdout).unwrap();
    assert_eq!(report["schema_version"], 2);
    assert_eq!(report["id"], "harbor-amber");
    assert_eq!(
        report["extends"],
        json!({"id":"harbor", "version":"1.0.0", "variant":"dark"})
    );
    assert_eq!(report["warnings"], json!([]));
    assert!(!report["export_restrictions"].as_array().unwrap().is_empty());
    let input = json!({"path": amber, "parent": base}).to_string();
    let stdin = home.run(&["theme", "validate", "--json", "--input", "-"], Some(&input));
    assert!(stdin.status.success(), "{stdin:?}");
    assert_eq!(flags.stdout, stdin.stdout);

    let dim = format!("{EXAMPLES}/valid/low-contrast.json");
    let out = home.run(&["theme", "validate", &format!("--parent={base}"), &dim], None);
    assert!(out.status.success(), "{out:?}");
    assert!(out.stderr.is_empty());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("Valid theme dim@1.0.0"), "{text}");
    assert!(
        text.contains("warning: variants.dark.colors.text on variants.dark.colors.canvas measures 1.000:1"),
        "{text}"
    );
    assert!(!home.xdg_config.exists());
}

#[test]
fn contrast_warnings_do_not_round_up_to_the_target() {
    let home = TempHome::new("contrast-warning");
    let base = Path::new(EXAMPLES).join("valid/harbor/theme.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(base).unwrap()).unwrap();
    let colors = &mut manifest["variants"]["dark"]["colors"];
    colors["text"] = json!("#767776");
    colors["canvas"] = json!("#ffffff");
    let path = home.root.join("theme.json");
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let out = home.run(&["theme", "validate", path.to_str().unwrap()], None);
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("variants.dark.colors.text on variants.dark.colors.canvas measures 4.496:1"),
        "{text}"
    );
}

#[test]
fn positional_theme_paths_resolve_in_the_callers_directory() {
    let local = std::process::Command::new(env!("CARGO_BIN_EXE_crowbar"))
        .current_dir(Path::new(EXAMPLES).join("valid/harbor"))
        .env_clear()
        .args(["theme", "validate", "./theme.json", "--json"])
        .output()
        .unwrap();
    assert!(local.status.success(), "{local:?}");
    assert_eq!(serde_json::from_slice::<Value>(&local.stdout).unwrap()["id"], "harbor");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_crowbar"))
        .current_dir(Path::new(EXAMPLES).join("valid"))
        .env_clear()
        .args(["theme", "validate", "harbor-amber", "--parent", "harbor/", "--json"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["id"], "harbor-amber");
    assert_eq!(report["extends"]["id"], "harbor");
}

#[test]
fn a_structural_error_names_the_field_and_never_changes_the_installed_theme() {
    let home = TempHome::new("bad-theme");
    let installed = home.xdg_config.join("crowbaros/themes/harbor");
    fs::create_dir_all(&installed).unwrap();
    let source = Path::new(EXAMPLES).join("valid/harbor/theme.json");
    let manifest = installed.join("theme.json");
    fs::copy(&source, &manifest).unwrap();
    let saved = home.run(&["appearance", "set", "--theme", "nullkeel-light"], None);
    assert!(saved.status.success());
    let store = home.appearance_paths().theme_store();
    let before = store.saved_appearance().unwrap().unwrap();
    let amber = format!("{EXAMPLES}/valid/harbor-amber");
    let bad = format!("{EXAMPLES}/invalid/duplicate-key.json");
    let parent = installed.to_str().unwrap();
    let directory_suffix = format!("{parent}/theme.json/.");
    for (args, reason) in [
        (vec![&amber[..]], "harbor@1.0.0 (dark)"),
        (vec![directory_suffix.as_str()], "expected a local bundle directory"),
        (
            vec![&bad, "--parent", parent],
            "variants.dark.colors.accent: duplicate key",
        ),
        (vec![&bad, "--parent", parent, "--parent", parent], "Usage"),
        (vec![&bad, "--install"], "Usage"),
        (vec![], "Usage"),
    ] {
        let mut command = vec!["theme", "validate", "--json"];
        command.extend(args);
        let out = home.run(&command, None);
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(out.stdout.is_empty());
        let error: Value = serde_json::from_slice(&out.stderr).unwrap();
        assert_eq!(error["error"]["kind"], "invalid-input");
        assert!(error["error"]["message"].as_str().unwrap().contains(reason), "{error}");
    }
    assert_eq!(fs::read(&manifest).unwrap(), fs::read(source).unwrap());
    assert_eq!(store.saved_appearance().unwrap(), Some(before));
    assert!(!home.xdg_config.join("crowbaros/themes/harbor-amber").exists());
}
