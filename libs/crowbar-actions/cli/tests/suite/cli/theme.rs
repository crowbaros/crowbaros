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
    assert_eq!(favorite, json!({"id":"nord","personal_theme":false,"favorite":true}));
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
    assert_eq!(follow["revision"], 6);
    assert_eq!(follow["wallpaper_pinned"], false);
    assert_eq!(follow["wallpaper_origin"], "bundled");
    assert_eq!(follow["selected_background"], original["selected_background"]);
}

#[test]
fn named_choices_round_trip_between_the_command_and_the_library_under_studio_mode() {
    use crowbar_actions::appearance::{self, ThemeListArgs};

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
        ("wallpaper", "set", "<background>"),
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
    let picture = store.resolve_background_path(&black, Some("black.png")).unwrap();
    let custom = appearance::save_custom_theme(
        &paths,
        "Harbor",
        black.colors,
        black.appearance,
        &[picture.clone(), picture],
        false,
    )
    .unwrap();
    let page = run(&["theme", "list", "--offset", "1", "--json"], None);
    let expected = appearance::list_themes(&paths, &ThemeListArgs { offset: 1 }).unwrap();
    assert_eq!(page, serde_json::to_value(expected).unwrap());
    assert!(
        page["themes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == custom.id)
    );
    run(&["appearance", "set", "--studio", "true", "--json"], None);
    for (revision, id, file) in [
        (2, "nord", "quiet-signal.png"),
        (3, "tokyo-night", "nightwatch.png"),
        (4, "harbor", "black-2.png"),
    ] {
        let mut saved = run(&["theme", "apply", id, file, "--json"], None);
        let applications = saved.as_object_mut().unwrap().remove("applications").unwrap();
        assert_eq!(applications["revision"], revision);
        assert_eq!(applications["gtk4"], "restart-required");
        assert_eq!(saved["theme_id"], id);
        assert_eq!(saved["revision"], revision);
        assert_eq!(saved["theme"], "dark");
        assert_eq!(saved["studio"], true);
        assert_eq!(saved["personal_theme"], id == "harbor");
        assert_eq!(saved["selected_background"], file);
        assert_eq!(saved, serde_json::to_value(appearance::get(&paths).unwrap()).unwrap());
        assert_eq!(saved, run(&["appearance", "get", "--json"], None));
        assert_eq!(saved, run(&["theme", "list", "--json"], None)["active"]);
    }
    let first = run(&["wallpaper", "set", "black.png", "--json"], None);
    assert_eq!(first["background"], "black.png");
    let second = run(&["wallpaper", "next", "--json"], None);
    assert_eq!(second["background"], "black-2.png");
    assert_ne!(first["wallpaper_revision"], second["wallpaper_revision"]);
    let human = home.run(&["appearance", "get"], None);
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(
        text.contains("theme-id: harbor") && text.contains("background: black-2.png"),
        "{text}"
    );
    assert!(
        text.contains("wallpaper-origin: bundled") && text.contains("revision: 6"),
        "{text}"
    );
    let applied = appearance::apply_theme_result(&paths, "nord", None).unwrap();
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
        &["wallpaper", "set", "quiet-signal.png", "--json"],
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
    let saved = home.run(&["appearance", "set", "--theme", "light"], None);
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

#[test]
fn editable_theme_drafts_cross_command_invocations_without_replacing_a_theme() {
    let home = TempHome::new("editable-design");
    let run = |args: &[&str]| {
        let result = home.run(args, None);
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    };
    let before = run(&["appearance", "get", "--json"]);
    let created = run(&[
        "theme",
        "create",
        "Sea Glass",
        "--variant=light",
        "--accent",
        "#103b64",
        "--json",
    ]);
    assert_eq!(created["id"], "sea-glass");
    assert_eq!(created["pictures"], 0);
    let store = home.appearance_paths().theme_store();
    let black = store.get_theme("nullkeel-black").unwrap();
    let file = store.resolve_background_path(&black, Some("black.png")).unwrap();
    let input = home.root.join("Picture with spaces.png");
    fs::copy(file, &input).unwrap();
    let path = input.to_str().unwrap();
    let mut edit = run(&[
        "theme",
        "edit",
        "sea-glass",
        "--expected-revision",
        "1",
        "--image",
        path,
        "--study=monochrome",
        "--json",
    ]);
    assert_eq!(edit["study"], "monochrome");
    assert_eq!(edit["variant"], "light");
    assert_eq!(edit["pictures"], 1);
    assert_eq!(edit["revision"], 2);
    fs::remove_file(input).unwrap();
    let listed = run(&["theme", "drafts", "--offset=0", "--json"]);
    edit.as_object_mut().unwrap().remove("contrast").unwrap();
    assert_eq!(listed["drafts"], json!([edit]));
    assert!(!store.user_themes_dir().exists());
    let installed = run(&[
        "theme",
        "save",
        "sea-glass",
        "--expected-revision=2",
        "--name",
        "Ink",
        "--json",
    ]);
    assert_eq!(installed, json!({"name":"Ink","id":"ink"}));
    let copy = run(&["theme", "create", "Ink Wash", "--from", "ink", "--json"]);
    assert_eq!(copy["variant"], "light");
    assert_eq!(copy["pictures"], 1);
    for args in [
        vec!["create", "Ink"],
        vec!["create", "Blue", "--variant", "blue"],
        vec!["create", "--image", "x"],
        vec!["create", "Blue", "--from", "ink", "--image", "no"],
        vec!["create", "Blue", "--from", "ink", "--from", "ink"],
        vec!["edit", "ink-wash", "--name", "Blue"],
        vec!["edit", "ink-wash", "--expected-revision", "1", "--remove", "2"],
        vec!["edit", "sea-glass", "--expected-revision", "1", "--name", "Changed"],
        vec!["save", "ink-wash", "--expected-revision", "1", "--name", "Ink"],
        vec!["save", "ink-wash", "--expected-revision", "1", "--apply"],
        vec!["create", "--input", r#"{"name":"Other","image":"relative.png"}"#],
    ] {
        let args = [vec!["theme"], args].concat();
        assert!(!home.run(&args, None).status.success(), "{args:?}");
    }
    assert_eq!(run(&["appearance", "get", "--json"]), before);
    assert!(store.get_theme("sea-glass").is_none());
    assert_eq!(
        run(&["theme", "drafts", "--json"])["drafts"].as_array().unwrap().len(),
        2
    );
}

#[test]
fn theme_commands_inspect_and_edit_draft_roles_without_switching_the_desktop() {
    let home = TempHome::new("semantic-colors");
    let run = |args: &[&str]| {
        let result = home.run(args, None);
        assert!(
            result.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    };
    let before = run(&["appearance", "get", "--json"]);
    run(&["theme", "create", "Bluff", "--json"]);
    let inspect = || run(&["theme", "drafts", "--colors", "bluff", "--json"]);
    let update = |revision: &str, arguments: &[&str]| {
        let mut args = vec!["theme", "edit", "bluff", "--expected-revision", revision, "--json"];
        args.extend(arguments);
        run(&args)
    };
    update("1", &["--color", "accent=#ffbb44"]);
    update("2", &["--lock-color", "keyword"]);
    let source = inspect();
    assert_eq!(source["colors"]["roles"]["accent"]["value"], "#ffbb44");
    assert_eq!(source["colors"]["roles"]["keyword"]["link"], "locked");
    assert_eq!(source["colors"]["roles"].as_object().unwrap().len(), 36);
    assert_eq!(update("3", &["--companion"])["variant"], "light");
    let paired = inspect();
    assert_eq!(paired["colors"]["partner"], "dark");
    assert_eq!(
        paired["colors"]["roles"]["keyword"],
        source["colors"]["roles"]["keyword"]
    );
    for args in [
        vec!["--color", "keyword=#123456"],
        vec!["--relink", "keyword"],
        vec!["--relink", "ansi16"],
        vec!["--unlock-color", "keyword", "--companion"],
        vec!["--color", "keyword=#00000000"],
    ] {
        let mut edit = vec!["theme", "edit", "bluff", "--expected-revision", "4"];
        edit.extend(args);
        assert!(!home.run(&edit, None).status.success());
    }
    assert_eq!(inspect(), paired);
    update("4", &["--unlock-color", "keyword"]);
    update("5", &["--color", "text=#ffffff"]);
    let unsafe_design = inspect();
    let correction = &unsafe_design["colors"]["roles"]["text"]["correction"];
    assert!(correction.is_string());
    update("6", &["--correct"]);
    assert_eq!(inspect()["colors"]["roles"]["text"]["value"], *correction);
    update("7", &["--relink", "text"]);
    assert_eq!(inspect()["colors"]["roles"]["text"]["link"], "linked");
    let summary = home.run(&["theme", "drafts", "--colors=bluff"], None);
    let summary = String::from_utf8(summary.stdout).unwrap();
    assert!(summary.contains("Keyword") && summary.contains("Linked"));
    assert_eq!(run(&["appearance", "get", "--json"]), before);
}

#[test]
fn repeated_color_flags_set_the_roles_a_json_list_sets() {
    let home = TempHome::new("palette-flags");
    let run = |args: &[&str]| {
        let result = home.run(args, None);
        assert!(
            result.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    };
    let flags = ["--color", "canvas=#0c161c", "--color=text=#e8f1f2"];
    let list = r##"[{"role":"text","value":"#e8f1f2"},{"role":"canvas","value":"#0c161c"}]"##;
    let created = run(&[&["theme", "create", "Flags", "--json"], &flags[..]].concat());
    assert_eq!(created["revision"], 1);
    run(&[
        "theme",
        "create",
        "--json",
        "--input",
        &format!(r#"{{"name":"List","colors":{list}}}"#),
    ]);
    run(&["theme", "create", "Edited", "--json"]);
    let edited = run(&[
        &["theme", "edit", "edited", "--expected-revision=1", "--json"],
        &flags[..],
    ]
    .concat());
    assert_eq!(edited["revision"], 2);
    let colors = |id: &str| run(&["theme", "drafts", "--colors", id, "--json"])["colors"].clone();
    assert_eq!(colors("flags")["roles"]["canvas"]["value"], "#0c161c");
    for id in ["list", "edited"] {
        assert_eq!(colors(id), colors("flags"), "{id}");
    }
    for (args, named) in [
        (vec!["--color=muted=#93a4b3", "--color=muted=#93a4b3"], "muted: "),
        (vec!["--color=muted=#93a4b3", "--color=mutde=#93a4b3"], "mutde"),
        (vec!["--color=muted=#93a4b3", "--companion"], "one color operation"),
        (vec!["--color=muted"], "Usage: crowbar theme edit"),
    ] {
        let edit = [vec!["theme", "edit", "edited", "--expected-revision=2"], args].concat();
        let refused = home.run(&edit, None);
        assert!(!refused.status.success(), "{edit:?}");
        let message = String::from_utf8(refused.stderr).unwrap();
        assert!(message.contains(named), "{message}");
    }
    assert_eq!(colors("edited"), colors("flags"));
}

#[test]
fn generated_wallpapers_are_reviewable_and_revision_checked_across_commands() {
    let home = TempHome::new("draft-wallpaper");
    let run = |args: &[&str]| {
        let result = home.run(args, None);
        assert!(
            result.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    };
    let before = run(&["appearance", "get", "--json"]);
    run(&["theme", "create", "Hills", "--json"]);
    let list = || run(&["theme", "drafts", "--wallpapers", "hills", "--json"]);
    assert_eq!(list()["wallpapers"], json!([]));
    let edit = |revision: &str, args: &[&str]| {
        let mut command = vec!["theme", "edit", "hills", "--expected-revision", revision, "--json"];
        command.extend(args);
        run(&command)
    };
    let first = edit(
        "1",
        &[
            "--generate",
            "geometry",
            "--seed=4294967295",
            "--composition",
            "left",
            "--contrast",
            "high",
            "--complexity=low",
            "--color",
            "accent=#e5bb66",
        ],
    );
    assert_eq!(first["selected"], 0);
    let report = list();
    let art = &report["wallpapers"][0];
    assert_eq!(
        art["settings"],
        json!({"generator":"geometry","seed":4294967295_u32,"composition":"left","contrast":"high","complexity":"low"})
    );
    assert_eq!(art["colors"]["accent"], "#e5bb66");
    assert!(!report.to_string().contains("cbart"));
    for args in [
        vec!["--generate", "waves"],
        vec!["--seed", "1"],
        vec!["--generate", "grain", "--seed", "4294967296"],
        vec!["--generate", "waves", "--seed", "1", "--contrast", "off"],
        vec!["--generate", "waves", "--seed", "1", "--seed=2"],
        vec!["--generate", "waves", "--seed", "1", "--recolor"],
        vec!["--generate", "waves", "--seed", "1", "--replace=3"],
        vec!["--generate", "waves", "--seed", "1", "--remove=0"],
        vec!["--generate", "unknown", "--seed", "1"],
    ] {
        let mut command = vec!["theme", "edit", "hills", "--expected-revision", "2"];
        command.extend(args);
        assert!(!home.run(&command, None).status.success(), "{command:?}");
    }
    assert_eq!(report["drafts"][0]["revision"], 2);
    let reject = |generate: Value| {
        let input = json!({"id":"hills","expected_revision":2,"name":"Ridge","generate":generate}).to_string();
        assert!(
            !home.run(&["theme", "edit", "--input", &input], None).status.success(),
            "{input}"
        );
        assert_eq!(list(), report);
    };
    reject(json!(["waves", 1, "left", "low", "high", 0, false]));
    reject(Value::Null);
    reject(json!({"generator":{"waves":null},"seed":1,"replace":0}));
    reject(json!({"generator":"waves","seed":1,"composition":{"left":null}}));
    reject(json!({"generator":"waves","seed":1,"shader":"custom"}));
    for field in [
        "generator",
        "seed",
        "composition",
        "contrast",
        "complexity",
        "replace",
        "recolor",
    ] {
        let mut generate = json!({"generator":"waves","seed":1,"replace":0});
        generate[field] = Value::Null;
        reject(generate);
    }
    for recolor in [false, true] {
        reject(json!({"generator":"waves","seed":1,"recolor":recolor}));
    }
    assert!(
        !home
            .run(
                &[
                    "theme",
                    "edit",
                    "hills",
                    "--expected-revision=1",
                    "--generate=waves",
                    "--seed=1"
                ],
                None
            )
            .status
            .success()
    );
    assert_eq!(list(), report);
    let next = edit(
        "2",
        &["--generate=landscape", "--seed", "0", "--color", "accent=#627fc0"],
    );
    assert_eq!(next["selected"], 1);
    let updated = run(&[
        "theme",
        "edit",
        "--input",
        r#"{"id":"hills","expected_revision":3,"generate":{"generator":"waves","seed":8,"replace":0,"recolor":false}}"#,
        "--json",
    ]);
    assert_eq!(updated["pictures"], 2);
    assert_eq!(updated["selected"], 0);
    let after = list();
    assert_eq!(after["wallpapers"][0]["colors"], art["colors"]);
    assert_eq!(after["wallpapers"][0]["settings"]["composition"], "left");
    assert_eq!(after["wallpapers"][1]["settings"]["composition"], "right");
    assert_eq!(after["wallpapers"][1]["colors"]["accent"], "#627fc0");
    edit("4", &["--generate=waves", "--seed", "9", "--replace=0", "--recolor"]);
    assert_eq!(list()["wallpapers"][0]["colors"]["accent"], "#627fc0");
    let readable = home.run(&["theme", "drafts", "--wallpapers=hills"], None);
    assert!(readable.status.success());
    let message = String::from_utf8(readable.stdout).unwrap();
    assert!(
        message.contains("Waves") && message.contains("seed 9") && message.contains("Landscape"),
        "{message}"
    );
    let help = String::from_utf8(home.run(&["theme", "edit", "--help"], None).stdout).unwrap();
    assert!(help.contains("--generate") && help.contains("--composition") && help.contains("--recolor"));
    assert_eq!(run(&["appearance", "get", "--json"]), before);
}

#[test]
fn export_reviews_before_writing_and_stdin_cannot_change_the_approved_copy() {
    let home = TempHome::new("theme-export");
    let run = |args: &[&str]| {
        let result = home.run(args, None);
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    };
    let target = home.root.join("New release");
    run(&["theme", "create", "Bluff", "--json"]);
    for (revision, style) in [("1", "waves"), ("2", "grain")] {
        run(&[
            "theme",
            "edit",
            "bluff",
            "--expected-revision",
            revision,
            "--generate",
            style,
            "--seed",
            "47",
            "--json",
        ]);
    }
    let source = json!({"draft":"bluff","expected_revision":3,"author":"The coast","license":"CC-BY-4.0","include_generated":true});
    let mut args = json!({"source":source,"destination":target});
    let flags = [
        "theme",
        "export",
        "--draft",
        "bluff",
        "--expected-revision=3",
        "--author",
        "The coast",
        "--license",
        "CC-BY-4.0",
        "--include-generated",
        "--to",
        target.to_str().unwrap(),
    ];
    let page = home.run(&flags, None);
    assert!(page.status.success(), "{}", String::from_utf8_lossy(&page.stderr));
    let text = String::from_utf8(page.stdout).unwrap();
    assert!(text.contains("Nothing written") && text.contains("Include waves-1.cbart"));
    assert_eq!(
        text.matches("default grain-2 · order waves-1, grain-2").count(),
        3,
        "{text}"
    );
    let preview = run(&[&flags[..], &["--json"]].concat());
    assert!(text.contains(preview["review"].as_str().unwrap()));
    assert_eq!(
        preview,
        run(&["theme", "export", "--input", &args.to_string(), "--json"])
    );
    assert!(!target.exists());
    for extra in [
        vec!["--include-generated"],
        vec!["--to", "."],
        vec!["--bundle", "."],
        vec!["--author=Anonymous"],
        vec!["--include", "waves-1"],
        vec!["--confirm", "yes"],
        vec!["--force"],
    ] {
        assert!(!home.run(&[&flags[..], &extra].concat(), None).status.success());
    }
    args["confirm"] = preview["review"].clone();
    for (key, bad) in [
        ("source", json!(["bluff", 3, "The coast", "CC-BY-4.0", true])),
        ("confirm", Value::Null),
        ("destination", json!("relative")),
        ("overwrite", json!(true)),
    ] {
        let mut invalid = args.clone();
        invalid[key] = bad;
        assert!(
            !home
                .run(&["theme", "export", "--input", "-"], Some(&invalid.to_string()))
                .status
                .success()
        );
    }
    for (key, bad) in [
        ("draft", json!("../draft")),
        ("author", json!("Other")),
        ("license", json!("None")),
        ("expected_revision", json!(1)),
        ("include_generated", Value::Null),
        ("include_generated", json!(false)),
        ("with_photos", json!(true)),
    ] {
        let mut invalid = args.clone();
        invalid["source"][key] = bad;
        assert!(
            !home
                .run(&["theme", "export", "--input", "-"], Some(&invalid.to_string()))
                .status
                .success()
        );
    }
    assert!(!target.exists());
    let done = home.run(&["theme", "export", "--input", "-", "--json"], Some(&args.to_string()));
    assert!(done.status.success());
    assert_eq!(serde_json::from_slice::<Value>(&done.stdout).unwrap()["written"], true);
    let report = run(&["theme", "validate", target.to_str().unwrap(), "--json"]);
    assert_eq!(report["id"], "bluff");
    assert_eq!(report["export_restrictions"], json!([]));
    let copy = home.root.join("Second");
    let v2 = [
        "theme",
        "export",
        "--bundle",
        target.to_str().unwrap(),
        "--include=grain-2",
        "--include=waves-1",
        "--to",
        copy.to_str().unwrap(),
        "--json",
    ];
    let review = run(&v2);
    assert_eq!(review["included"], preview["included"]);
    run(&[&v2[..], &["--confirm", review["review"].as_str().unwrap()]].concat());
    assert_eq!(
        fs::read(target.join("theme.json")).unwrap(),
        fs::read(copy.join("theme.json")).unwrap()
    );
    assert!(!home.appearance_paths().theme_store().appearance_directory().exists());
}
