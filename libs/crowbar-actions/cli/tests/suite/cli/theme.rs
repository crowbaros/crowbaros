// SPDX-License-Identifier: MIT

use super::{TempHome, Value};
use serde_json::json;
use std::{fs, path::Path};

const EXAMPLES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../crowbar-theme/tests/fixtures/theme-v2"
);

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
    fs::write(home.appearance_json(), b"private preferences").unwrap();
    fs::write(home.current_theme_json(), b"active theme").unwrap();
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
    assert_eq!(fs::read(home.appearance_json()).unwrap(), b"private preferences");
    assert_eq!(fs::read(home.current_theme_json()).unwrap(), b"active theme");
    assert!(!home.xdg_config.join("crowbaros/themes/harbor-amber").exists());
}
