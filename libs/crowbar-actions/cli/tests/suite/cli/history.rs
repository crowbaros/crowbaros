// SPDX-License-Identifier: MIT

mod lookup;

use super::*;
use serde_json::json;

fn run(home: &TempHome, args: &[&str], input: Option<&str>) -> String {
    let out = home.run(args, input);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn result(home: &TempHome, args: &[&str]) -> Value {
    let mut args = args.to_vec();
    args.push("--json");
    serde_json::from_str(&run(home, &args, None)).unwrap()
}

fn refused(home: &TempHome, args: &[&str], kind: ErrorKind) {
    let mut args = args.to_vec();
    args.push("--json");
    let out = home.run(&args, None);
    assert_eq!(
        out.status.code(),
        Some(i32::from(kind.exit_code())),
        "{args:?}: {out:?}"
    );
    assert!(out.stdout.is_empty());
    let err: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(err["error"]["kind"], kind.as_str());
}

fn two_edits(home: &TempHome) {
    result(home, &["appearance", "set", "--theme", "light", "--studio", "true"]);
    result(home, &["appearance", "set", "--theme", "warm-paper"]);
}

#[test]
fn a_broken_old_pin_can_be_released_without_reading_the_damaged_record() {
    for missing in [false, true] {
        let home = TempHome::new("broken-old-pin");
        two_edits(&home);
        for revision in ["1", "2"] {
            result(&home, &["appearance", "pin", revision]);
        }
        for i in 0..31 {
            let studio = if i % 2 == 0 { "false" } else { "true" };
            result(&home, &["appearance", "set", "--studio", studio]);
        }
        let directory = home.xdg_config.join("crowbaros/appearance");
        let head = directory.join("active.json");
        let bytes = fs::read(&head).unwrap();
        let current: Value = serde_json::from_slice(&bytes).unwrap();
        let broken = current["pins"]["1"].as_str().unwrap();
        let path = directory.join(format!("revision-{broken}.json"));
        if missing {
            fs::remove_file(&path).unwrap();
        } else {
            fs::write(&path, b"damaged").unwrap();
        }
        let active = result(&home, &["appearance", "get"]);
        for request in [
            &["appearance", "history", "--before", "4"][..],
            &["appearance", "restore", "1"],
            &["theme", "undo", "1"],
        ] {
            refused(&home, request, ErrorKind::CorruptState);
        }
        let failed = home.run(&["appearance", "history", "--before", "4", "--json"], None);
        let report: Value = serde_json::from_slice(&failed.stderr).unwrap();
        assert!(
            report["error"]["message"]
                .as_str()
                .unwrap()
                .contains("pinned revision 1")
        );
        assert!(!report.to_string().contains(home.root.to_str().unwrap()));
        assert_eq!(fs::read(&head).unwrap(), bytes);
        let undo = result(&home, &["theme", "undo", "33"]);
        assert_eq!(undo["status"], "applied");
        let restore = result(&home, &["appearance", "restore", "33"]);
        assert_eq!(restore["status"], "applied");
        assert_eq!(result(&home, &["appearance", "restore", "2"])["status"], "applied");
        assert_eq!(result(&home, &["theme", "undo"])["status"], "applied");
        let healthy = result(&home, &["appearance", "get"]);
        assert_eq!(healthy["theme_id"], active["theme_id"]);
        assert_eq!(healthy["studio"], active["studio"]);
        assert_eq!(healthy["revision"], 37);
        let recent = result(&home, &["appearance", "history"]);
        assert_eq!(recent["entries"].as_array().unwrap().len(), 30);
        assert_eq!(recent["next_before"], 8);
        let unpinned = result(&home, &["appearance", "pin", "1", "--remove"]);
        assert_eq!(unpinned, json!({"revision": 1, "pinned": false}));
        assert_eq!(result(&home, &["appearance", "get"]), healthy);
        let entries = result(&home, &["appearance", "history"]);
        assert_eq!(entries["entries"].as_array().unwrap().len(), 30);
        let old = result(&home, &["appearance", "history", "--before", "4"]);
        assert_eq!(old["entries"].as_array().unwrap().len(), 1);
        assert_eq!(old["entries"][0]["revision"], 2);
        assert_eq!(old["entries"][0]["pinned"], true);
        if !missing {
            assert_eq!(fs::read(&path).unwrap(), b"damaged");
        }
        refused(&home, &["appearance", "pin", "1", "--remove"], ErrorKind::InvalidInput);
        assert_eq!(result(&home, &["appearance", "restore", "2"])["status"], "applied");
        assert_eq!(result(&home, &["theme", "undo"])["status"], "applied");
        assert_eq!(result(&home, &["appearance", "get"])["revision"], 39);
    }
}

#[test]
fn history_is_read_only_and_pins_do_not_create_new_revisions() {
    let home = TempHome::new("history");
    let empty = result(&home, &["appearance", "history"]);
    assert_eq!(empty["entries"], json!([]));
    assert!(!home.xdg_config.exists());
    two_edits(&home);
    let pinned = result(&home, &["appearance", "pin", "1"]);
    assert_eq!(pinned, json!({"revision": 1, "pinned": true}));
    let entries = &result(&home, &["appearance", "history"])["entries"];
    assert_eq!(entries.as_array().unwrap().len(), 2);
    assert_eq!(entries[0]["revision"], 2);
    assert_eq!(entries[0]["before"], entries[1]["after"]);
    assert_eq!(entries[1]["before"]["theme_id"], "nullkeel-dark");
    assert_eq!(entries[1]["after"]["theme_id"], "nullkeel-light");
    assert_eq!(entries[1]["fields"], json!(["theme", "studio"]));
    assert_eq!(entries[1]["pinned"], true);
    assert_eq!(
        result(&home, &["appearance", "history", "--before=2"])["entries"],
        json!([entries[1]])
    );
    let human = run(&home, &["appearance", "history", "--before", "2"], None);
    assert!(
        human.contains("pinned")
            && human.contains("nullkeel-dark → nullkeel-light")
            && human.contains("Studio Mode off → on")
            && !human.contains("warm-paper"),
        "{human}"
    );
    let unpinned = result(&home, &["appearance", "pin", "1", "--remove"]);
    assert_eq!(unpinned, json!({"revision": 1, "pinned": false}));
    assert_eq!(result(&home, &["appearance", "history"])["entries"][1]["pinned"], false);
}

#[test]
fn undo_waits_for_a_decision_then_keeps_the_later_theme_and_rejects_stale_retries() {
    let home = TempHome::new("history-keep");
    two_edits(&home);
    let head = home.appearance_paths().theme_store().active_path();
    let before = fs::read(&head).unwrap();
    let question = result(&home, &["theme", "undo", "1"]);
    assert_eq!(question["status"], "needs-decision");
    assert_eq!(question["source_revision"], 1);
    assert_eq!(question["revision"], 2);
    assert_eq!(question["conflicts"], json!(["theme"]));
    assert_eq!(question["fields"], json!(["studio"]));
    let human = run(&home, &["theme", "undo", "1"], None);
    assert!(human.contains("Studio Mode") && human.contains("theme"), "{human}");
    for choice in ["keep", "replace"] {
        assert!(
            human.contains(&format!(
                "crowbar theme undo 1 --overlap {choice} --expected-revision 2"
            )),
            "{human}"
        );
    }
    assert_eq!(fs::read(&head).unwrap(), before);
    let answer = result(
        &home,
        &["theme", "undo", "1", "--overlap", "keep", "--expected-revision", "2"],
    );
    assert_eq!(answer["status"], "applied");
    assert_eq!(answer["revision"], 3);
    assert_eq!(answer["fields"], json!(["studio"]));
    let saved = result(&home, &["appearance", "get"]);
    assert_eq!(saved["studio"], false);
    assert_eq!(saved["theme"], "warm-paper");
    let after = fs::read(&head).unwrap();
    refused(
        &home,
        &["theme", "undo", "1", "--overlap=replace", "--expected-revision=2"],
        ErrorKind::Conflict,
    );
    refused(
        &home,
        &["appearance", "restore", "1", "--expected-revision", "2"],
        ErrorKind::Conflict,
    );
    assert_eq!(fs::read(&head).unwrap(), after);
}

#[test]
fn replacing_an_overlap_restoring_and_undoing_the_latest_each_record_one_change() {
    let home = TempHome::new("history-replace");
    two_edits(&home);
    let undo = run(
        &home,
        &["theme", "undo", "--input", "-", "--json"],
        Some(r#"{"revision":1,"overlap":"replace","expected_revision":2}"#),
    );
    let undo: Value = serde_json::from_str(&undo).unwrap();
    assert_eq!(undo["revision"], 3);
    assert_eq!(undo["fields"], json!(["theme", "studio"]));
    assert_eq!(result(&home, &["appearance", "get"])["theme"], "dark");
    let restored = result(&home, &["appearance", "restore", "1", "--expected-revision=3"]);
    assert_eq!(restored["revision"], 4);
    let saved = result(&home, &["appearance", "get"]);
    assert_eq!(saved["theme"], "light");
    assert_eq!(saved["studio"], true);
    assert_eq!(result(&home, &["appearance", "restore", "1"])["status"], "unchanged");
    let latest = result(&home, &["theme", "undo"]);
    assert_eq!(latest["source_revision"], 4);
    assert_eq!(latest["revision"], 5);
    let entries = &result(&home, &["appearance", "history"])["entries"];
    assert_eq!(entries[0]["source"], "undo");
    assert_eq!(entries[1]["source"], "restore");
    assert_eq!(entries[0]["after"], entries[2]["after"]);
}

#[test]
fn undo_a_builtin_wallpaper_after_a_theme_change_cycles_from_the_restored_choice() {
    let home = TempHome::new("history-background");
    result(&home, &["appearance", "set", "--wallpaper", "nightwatch"]);
    result(&home, &["appearance", "set", "--theme", "light"]);
    let undone = result(&home, &["theme", "undo", "1"]);
    assert_eq!(undone["fields"], json!(["wallpaper"]));
    assert_eq!(undone["theme_id"], "nullkeel-light");
    assert_eq!(undone["selected_background"], "signal-feather.png");
    assert_eq!(undone["background"], undone["selected_background"]);
    assert_eq!(
        result(&home, &["wallpaper", "next"])["selected_background"],
        "nightwatch.png"
    );
}

#[test]
fn undo_a_builtin_theme_while_keeping_a_later_wallpaper_cycles_from_the_kept_choice() {
    let home = TempHome::new("history-keep-background");
    result(
        &home,
        &["appearance", "set", "--theme", "light", "--wallpaper", "nightwatch"],
    );
    result(&home, &["appearance", "set", "--wallpaper", "quiet-signal"]);
    let question = result(&home, &["theme", "undo", "1"]);
    assert_eq!(question["conflicts"], json!(["wallpaper"]));
    let kept = result(
        &home,
        &["theme", "undo", "1", "--overlap", "keep", "--expected-revision", "2"],
    );
    assert_eq!(kept["fields"], json!(["theme"]));
    assert_eq!(kept["theme_id"], "nullkeel-dark");
    assert_eq!(kept["selected_background"], "quiet-signal.png");
    assert_eq!(kept["background"], kept["selected_background"]);
    assert_eq!(
        result(&home, &["wallpaper", "next"])["selected_background"],
        "signal-feather.png"
    );
}

#[test]
fn local_history_lists_picture_metadata_without_files_or_pixels() {
    use crowbar_actions::appearance::{load_for_edit, set_personal_wallpaper};
    let home = TempHome::new("history-wallpaper");
    let paths = home.appearance_paths();
    let (draft, _) = load_for_edit(&paths).unwrap();
    set_personal_wallpaper(&paths, &draft, 1, 1, &[25, 50, 75, 255]).unwrap();
    let history = result(&home, &["appearance", "history"]);
    let picture = &history["entries"][0]["after"]["picture"];
    assert_eq!(picture["origin"], "personal");
    assert_eq!(picture["width"], 1);
    assert_eq!(picture["height"], 1);
    assert_eq!(picture.as_object().unwrap().len(), 4);
    let human = run(&home, &["appearance", "history"], None);
    assert!(human.contains("signal-feather → personal picture"), "{human}");
    for text in [history.to_string(), human] {
        assert!(!text.contains(home.root.to_str().unwrap()));
        assert!(!text.contains(".rgba"));
        assert!(!text.contains("25,50,75,255"));
    }
}

#[test]
fn invalid_history_arguments_never_change_the_published_revision() {
    let home = TempHome::new("history-invalid");
    two_edits(&home);
    let head = home.appearance_paths().theme_store().active_path();
    let before = fs::read(&head).unwrap();
    for args in [
        &["appearance", "history", "1"][..],
        &["appearance", "history", "--before", "0"],
        &["appearance", "history", "--before", "2", "--before=1"],
        &["appearance", "pin"],
        &["appearance", "pin", "1", "--remove", "--remove"],
        &["appearance", "pin", "1", "--remove=false"],
        &["appearance", "restore", "-1"],
        &["appearance", "restore", "18446744073709551616"],
        &["appearance", "restore", "1", "--overlap", "keep"],
        &["theme", "undo", "1", "2"],
        &["theme", "undo", "1", "--overlap", "replace"],
        &["theme", "undo", "--overlap", "keep", "--expected-revision", "2"],
        &["theme", "undo", "1", "--overlap=unknown", "--expected-revision", "2"],
        &["theme", "undo", "--input", r#"{"revision":1,"force":true}"#],
    ] {
        refused(&home, args, ErrorKind::InvalidInput);
        assert_eq!(fs::read(&head).unwrap(), before, "{args:?}");
    }
}

#[test]
fn history_marks_agent_changes_without_recording_the_thread_id() {
    let home = TempHome::new("history-agent");
    let out = home.run_with_env(
        &["appearance", "set", "--theme", "light"],
        None,
        &[("CROWBAR_THREAD_ID", "example")],
    );
    assert!(out.status.success(), "{out:?}");
    result(&home, &["appearance", "set", "--studio", "true"]);
    let history = result(&home, &["appearance", "history"]);
    assert_eq!(history["entries"][0]["from_agent"], false);
    assert_eq!(history["entries"][1]["from_agent"], true);
    assert!(!history.to_string().contains("example"));
    let human = run(&home, &["appearance", "history"], None);
    assert!(human.contains("Agent") && !human.contains("example"), "{human}");
}

#[test]
fn history_help_spells_out_the_guarded_commands_and_json_input() {
    let home = TempHome::new("history-help");
    for (thing, act, flag) in [
        ("appearance", "history", "--before"),
        ("appearance", "pin", "--remove"),
        ("appearance", "pin", "--expected-revision"),
        ("appearance", "remove", "--expected-revision"),
        ("appearance", "restore", "--expected-revision"),
        ("theme", "undo", "--overlap"),
    ] {
        let help = run(&home, &[thing, act, "--help"], None);
        assert!(
            help.contains(&format!("crowbar {thing} {act}")) && help.contains(flag),
            "{help}"
        );
        assert!(help.contains("--input") && help.contains("--json"), "{help}");
    }
    assert!(!home.xdg_config.exists());
}

#[test]
fn explicit_null_cannot_select_another_revision_or_drop_a_guard() {
    for args in [
        &["theme", "undo", "--input", "null"][..],
        &["theme", "undo", "--input", r#"{"revision":null}"#],
        &["theme", "undo", "--input", r#"{"overlap":null}"#],
        &[
            "appearance",
            "restore",
            "--input",
            r#"{"revision":1,"expected_revision":null}"#,
        ],
        &["appearance", "history", "--input", r#"{"before":null}"#],
    ] {
        let home = TempHome::new("history-null");
        two_edits(&home);
        let head = home.appearance_paths().theme_store().active_path();
        let before = fs::read(&head).unwrap();
        refused(&home, args, ErrorKind::InvalidInput);
        assert_eq!(fs::read(&head).unwrap(), before, "{args:?}");
    }
}

#[test]
fn a_restore_survives_an_app_write_failure_and_sync_repairs_the_saved_choice() {
    let home = TempHome::new("history-sync");
    let css = home.xdg_config.join("gtk-4.0/colors.css");
    let foot = home.xdg_config.join("foot/theme.ini");
    result(&home, &["appearance", "set", "--theme", "light"]);
    let light_css = fs::read(&css).unwrap();
    let light_foot = fs::read(&foot).unwrap();
    result(&home, &["appearance", "set", "--theme", "warm-paper"]);
    assert_ne!(fs::read(&foot).unwrap(), light_foot);
    fs::remove_file(&css).unwrap();
    fs::create_dir(&css).unwrap();

    let restored = result(&home, &["appearance", "restore", "1", "--expected-revision", "2"]);
    assert_eq!(restored["status"], "applied");
    assert_eq!(restored["revision"], 3);
    assert_eq!(restored["applications"]["revision"], 3);
    assert_eq!(restored["applications"]["gtk4"], "write-failed");
    assert_eq!(restored["applications"]["foot"], "restart-required");
    assert_eq!(result(&home, &["appearance", "get"])["theme"], "light");
    assert_eq!(fs::read(&foot).unwrap(), light_foot);
    let warnings = restored["warnings"].as_array().unwrap();
    assert!(
        warnings
            .iter()
            .filter_map(Value::as_str)
            .any(|msg| msg.contains("GTK 4") && msg.contains("crowbar appearance sync")),
        "{warnings:?}"
    );
    assert!(
        warnings
            .iter()
            .filter_map(Value::as_str)
            .any(|msg| msg.contains("Reopen") && msg.contains("Foot")),
        "{warnings:?}"
    );
    assert!(!restored.to_string().contains(home.root.to_str().unwrap()));

    let before = result(&home, &["appearance", "history"]);
    assert_eq!(before["entries"][0]["source"], "restore");
    fs::remove_dir(&css).unwrap();
    let retry = result(&home, &["appearance", "sync"]);
    assert_eq!(retry["revision"], 3);
    assert_eq!(retry["gtk4"], "restart-required");
    assert_eq!(retry["foot"], "unchanged");
    assert_eq!(fs::read(&css).unwrap(), light_css);
    assert_eq!(result(&home, &["appearance", "history"]), before);
}

fn matches_active(home: &TempHome, outcome: &Value) {
    let saved = result(home, &["appearance", "get"]);
    for (key, value) in saved.as_object().unwrap() {
        assert_eq!(outcome.get(key), Some(value), "missing or incorrect {key}: {outcome}");
    }
}

#[test]
fn undo_and_restore_report_the_named_choice_and_only_the_app_updates_they_made() {
    let home = TempHome::new("history-named");
    let paths = home.appearance_paths();
    let store = paths.theme_store();
    let black = store.get_theme("nullkeel-black").unwrap();
    let picture = store.resolve_background_path(&black, Some("black.png")).unwrap();
    crowbar_actions::appearance::save_custom_theme(
        &paths,
        "Harbor",
        black.colors,
        black.appearance,
        &[picture.clone(), picture],
        false,
    )
    .unwrap();
    result(&home, &["theme", "apply", "nord"]);
    result(&home, &["theme", "apply", "harbor"]);
    let selected = result(&home, &["wallpaper", "set", "black-2.png"]);
    let before = fs::read(store.active_path()).unwrap();
    let question = result(&home, &["theme", "undo", "1"]);
    assert_eq!(question["status"], "needs-decision");
    assert_eq!(question["revision"], 3);
    matches_active(&home, &question);
    assert!(question.get("applications").is_none());
    let human = run(&home, &["theme", "undo", "1"], None);
    assert!(human.contains("harbor") && human.contains("black-2.png"), "{human}");
    let kept = result(
        &home,
        &["theme", "undo", "1", "--overlap", "keep", "--expected-revision", "3"],
    );
    assert_eq!(kept["status"], "unchanged");
    matches_active(&home, &kept);
    assert!(kept.get("applications").is_none());
    assert_eq!(fs::read(store.active_path()).unwrap(), before);
    let replaced = result(
        &home,
        &["theme", "undo", "1", "--overlap", "replace", "--expected-revision", "3"],
    );
    assert_eq!(replaced["theme_id"], "nullkeel-dark");
    assert_eq!(replaced["applications"]["revision"], 4);
    matches_active(&home, &replaced);
    let restored = result(&home, &["appearance", "restore", "3", "--expected-revision", "4"]);
    assert_eq!(restored["theme_id"], "harbor");
    assert_eq!(restored["personal_theme"], true);
    assert_eq!(restored["selected_background"], "black-2.png");
    assert_eq!(restored["wallpaper_origin"], "bundled");
    assert_eq!(restored["wallpaper_revision"], selected["wallpaper_revision"]);
    assert_eq!(restored["applications"]["revision"], 5);
    matches_active(&home, &restored);
    let next = result(&home, &["wallpaper", "next"]);
    assert_eq!(next["selected_background"], "black.png");
    let entries = &result(&home, &["appearance", "history"])["entries"];
    assert_eq!(entries[0]["source"], "wallpaper");
    assert_eq!(entries[3]["source"], "wallpaper");
    assert_eq!(entries[4]["source"], "theme");
    let human = run(&home, &["appearance", "history"], None);
    assert!(
        human.contains("UTC\twallpaper\tharbor, wallpaper black-2.png → black.png")
            && human.contains("UTC\twallpaper\tharbor, wallpaper black.png → black-2.png"),
        "{human}"
    );
    let undone = result(&home, &["theme", "undo"]);
    assert_eq!(undone["revision"], 7);
    assert_eq!(undone["fields"], json!(["wallpaper"]));
    assert_eq!(undone["wallpaper_revision"], selected["wallpaper_revision"]);
    assert!(undone.get("applications").is_none());
    matches_active(&home, &undone);
    assert_eq!(result(&home, &["appearance", "sync"])["revision"], 7);
    assert_eq!(
        result(&home, &["appearance", "history"])["entries"]
            .as_array()
            .unwrap()
            .len(),
        7
    );
}

#[test]
fn reset_works_offline_with_a_broken_personal_theme_and_a_blocked_app_file() {
    let home = TempHome::new("reset");
    result(
        &home,
        &[
            "appearance",
            "set",
            "--theme",
            "light",
            "--studio",
            "true",
            "--reduced-motion",
            "false",
        ],
    );
    result(&home, &["appearance", "pin", "1"]);
    let catalog = home.xdg_config.join("crowbaros/themes/nullkeel-dark");
    fs::create_dir_all(&catalog).unwrap();
    let broken = catalog.join("theme.json");
    fs::write(&broken, b"unfinished").unwrap();
    let foot = home.xdg_config.join("foot/theme.ini");
    fs::remove_file(&foot).unwrap();
    fs::create_dir(&foot).unwrap();
    for input in ["null", "[]", r#"{"theme":"light"}"#] {
        refused(
            &home,
            &["appearance", "reset", "--input", input],
            ErrorKind::InvalidInput,
        );
    }
    refused(&home, &["appearance", "reset", "dark"], ErrorKind::InvalidInput);
    assert_eq!(result(&home, &["appearance", "get"])["revision"], 1);
    let reset = result(&home, &["appearance", "reset"]);
    assert_eq!(reset["revision"], 2);
    assert_eq!(reset["automation_paused"], true);
    assert_eq!(reset["theme_id"], "nullkeel-dark");
    assert_eq!(reset["personal_theme"], false);
    assert_eq!(reset["studio"], false);
    assert_eq!(reset["reduced_motion"], false);
    assert_eq!(reset["background"], "signal-feather.png");
    assert_eq!(reset["wallpaper_origin"], "built-in");
    assert_eq!(reset["applications"]["revision"], 2);
    assert_eq!(reset["applications"]["foot"], "write-failed");
    assert!(reset["warnings"].as_array().is_some_and(|items| !items.is_empty()));
    assert!(!reset.to_string().contains(home.root.to_str().unwrap()));
    let changes = result(&home, &["appearance", "history"]);
    assert_eq!(changes["entries"][0]["source"], "reset");
    assert_eq!(changes["entries"][1]["pinned"], true);
    assert_eq!(fs::read(broken).unwrap(), b"unfinished");
    let restored = result(&home, &["appearance", "restore", "1"]);
    assert_eq!(restored["status"], "applied");
    let current = result(&home, &["appearance", "get"]);
    assert_eq!(current["theme_id"], "nullkeel-light");
    assert_eq!(current["automation_paused"], true);
    assert!(run(&home, &["appearance", "reset"], None).contains("automation-paused: true"));
}

#[test]
fn removing_one_reviewed_entry_never_changes_the_active_desktop_or_a_pin() {
    let home = TempHome::new("history-remove");
    two_edits(&home);
    let saved = result(&home, &["appearance", "get"]);
    refused(
        &home,
        &["appearance", "remove", "1", "--expected-revision", "1"],
        ErrorKind::Conflict,
    );
    for number in ["0", "2", "3"] {
        refused(&home, &["appearance", "remove", number], ErrorKind::InvalidInput);
    }
    result(&home, &["appearance", "pin", "1"]);
    refused(&home, &["appearance", "remove", "1"], ErrorKind::InvalidInput);
    result(&home, &["appearance", "pin", "1", "--remove"]);
    let response = run(
        &home,
        &["appearance", "remove", "--json", "--input", "-"],
        Some(r#"{"revision":1,"expected_revision":2}"#),
    );
    assert_eq!(
        serde_json::from_str::<Value>(&response).unwrap(),
        json!({"removed_revision":1, "revision":2})
    );
    assert_eq!(result(&home, &["appearance", "get"]), saved);
    let history = result(&home, &["appearance", "history"]);
    assert_eq!(history["entries"].as_array().unwrap().len(), 1);
    assert_eq!(history["entries"][0]["revision"], 2);
    for act in ["remove", "restore", "pin"] {
        refused(&home, &["appearance", act, "1"], ErrorKind::InvalidInput);
    }
    assert_eq!(result(&home, &["theme", "undo", "2"])["revision"], 3);
    assert!(
        run(&home, &["appearance", "remove", "2", "--expected-revision=3"], None)
            .contains("Removed appearance revision 2")
    );
}

#[test]
fn pin_and_unpin_reject_a_stale_history_review() {
    let home = TempHome::new("guarded-pin");
    two_edits(&home);
    refused(
        &home,
        &["appearance", "pin", "1", "--expected-revision=1"],
        ErrorKind::Conflict,
    );
    let pinned = result(&home, &["appearance", "pin", "1", "--expected-revision", "2"]);
    assert_eq!(pinned, json!({"revision": 1, "pinned": true}));
    refused(
        &home,
        &["appearance", "pin", "1", "--remove", "--expected-revision", "1"],
        ErrorKind::Conflict,
    );
    assert_eq!(result(&home, &["appearance", "history"])["entries"][1]["pinned"], true);
    let unpinned = result(&home, &["appearance", "pin", "1", "--expected-revision=2", "--remove"]);
    assert_eq!(unpinned, json!({"revision": 1, "pinned": false}));
}

#[test]
fn an_accent_has_the_same_source_in_the_terminal_and_action_results() {
    let home = TempHome::new("accent");
    let help = run(&home, &["appearance", "set", "--help"], None);
    for flag in ["--accent", "inherit", "--lock-accent", "--expected-revision"] {
        assert!(help.contains(flag), "{help}");
    }
    let first = result(
        &home,
        &["appearance", "set", "--accent", "#FF8C42", "--expected-revision=0"],
    );
    assert_eq!(first["accent"]["value"], "#ff8c42");
    assert_eq!(first["accent"]["source"], "adjustment");
    assert_eq!(first["theme_accent"], "#ff8c42");
    assert_eq!(first["revision"], 1);
    let local = run(&home, &["appearance", "get"], None);
    assert!(local.contains("#ff8c42 · This theme"), "{local}");
    let locked = result(&home, &["appearance", "set", "--lock-accent=true", "--studio", "true"]);
    assert_eq!(locked["accent"]["source"], "studio");
    assert_eq!(locked["accent"]["choice_source"], "locked");
    let human = run(&home, &["appearance", "get"], None);
    assert!(
        human.contains("Studio Mode") && human.contains("#ff8c42 · Locked across themes"),
        "{human}"
    );
    let cleared = result(&home, &["appearance", "set", "--accent=inherit", "--studio=false"]);
    assert_eq!(cleared["accent"]["source"], "locked");
    assert!(cleared["theme_accent"].is_null());
    let returned = result(
        &home,
        &[
            "appearance",
            "set",
            "--input",
            r#"{"lock_accent":false,"expected_revision":3}"#,
        ],
    );
    assert_eq!(returned["accent"]["source"], "author");
    let page = result(&home, &["appearance", "history"]);
    assert_eq!(page["entries"][0]["fields"], json!(["accent"]));
    assert_eq!(page["entries"][0]["before"]["accent"], cleared["accent"]);
    let report = run(&home, &["appearance", "history"], None);
    assert!(
        report.contains("#ff8c42 · Locked across themes") && report.contains("Theme default"),
        "{report}"
    );
    for word in ["red", "#123", "ff8c42", "#01020304", "#00000g", " #FF00FF"] {
        refused(&home, &["appearance", "set", "--accent", word], ErrorKind::InvalidInput);
    }
    refused(
        &home,
        &["appearance", "set", "--expected-revision", "0", "--lock-accent", "true"],
        ErrorKind::Conflict,
    );
    refused(
        &home,
        &["appearance", "set", "--expected-revision", "4"],
        ErrorKind::InvalidInput,
    );
    assert_eq!(result(&home, &["appearance", "get"])["revision"], 4);
    let undo = result(&home, &["theme", "undo"]);
    assert_eq!(undo["accent"], cleared["accent"]);
    assert_eq!(undo["applications"]["revision"], 5);
}

#[test]
fn accent_history_names_inactive_designs_even_when_the_active_colors_do_not_change() {
    use crowbar_actions::appearance::{AppearanceEdits, NoAnimations, Theme, load_for_edit, save_checked};
    let home = TempHome::new("other-accents");
    let paths = home.appearance_paths();
    let (previous, _) = load_for_edit(&paths).unwrap();
    let mut draft = previous.choice().personalization().draft();
    let mut light = Theme::Light.builtin();
    draft.values.set_accent(&light, Some("#587dfb".parse().unwrap()));
    light.builtin = false;
    draft.values.set_accent(&light, Some("#46c992".parse().unwrap()));
    let edits = AppearanceEdits {
        personalization: Some(draft),
        ..Default::default()
    };
    save_checked(&paths, previous.preferences(), &previous, edits, &NoAnimations).unwrap();
    let page = result(&home, &["appearance", "history"]);
    let row = &page["entries"][0];
    assert_eq!(row["before"], row["after"]);
    assert_eq!(row["after"]["theme_id"], "nullkeel-dark");
    assert_eq!(
        row["accent_changes"],
        json!([
            {"scope":"theme","theme_id":"nullkeel-light","personal_theme":false,"before":null,"after":"#587dfb"},
            {"scope":"theme","theme_id":"nullkeel-light","personal_theme":true,"before":null,"after":"#46c992"}
        ])
    );
    let report = run(&home, &["appearance", "history"], None);
    assert!(
        report.contains("Accent for installed nullkeel-light · inherited → #587dfb"),
        "{report}"
    );
    assert!(
        report.contains("Accent for personal nullkeel-light · inherited → #46c992"),
        "{report}"
    );
    assert!(!report.contains("updated accent"), "{report}");
}

#[test]
fn undo_distinguishes_an_accent_lock_from_a_later_local_change() {
    for decision in ["keep", "replace"] {
        let home = TempHome::new("accent-undo");
        result(
            &home,
            &["appearance", "set", "--accent", "#ff8c42", "--lock-accent", "true"],
        );
        result(&home, &["appearance", "set", "--accent", "#46c992"]);
        let head = home.appearance_paths().theme_store().active_path();
        let before = fs::read(&head).unwrap();
        let question = result(&home, &["theme", "undo", "1"]);
        assert_eq!(question["status"], "needs-decision");
        let lock = json!({"scope":"lock","before":"#ff8c42","after":null});
        let local =
            json!({"scope":"theme","theme_id":"nullkeel-dark","personal_theme":false,"before":"#46c992","after":null});
        assert_eq!(question["accent_changes"], json!([lock]));
        assert_eq!(question["accent_conflicts"], json!([local]));
        let report = run(&home, &["theme", "undo", "1"], None);
        assert!(report.contains("Accent lock · #ff8c42 → unlocked"), "{report}");
        assert!(
            report.contains("Accent for installed nullkeel-dark · #46c992 → inherited"),
            "{report}"
        );
        assert!(!report.contains("undo accent separately"), "{report}");
        assert_eq!(fs::read(&head).unwrap(), before);
        let answer = result(
            &home,
            &["theme", "undo", "1", "--overlap", decision, "--expected-revision", "2"],
        );
        assert_eq!(answer["status"], "applied");
        if decision == "keep" {
            assert_eq!(answer["accent_changes"], json!([lock]));
            assert_eq!(answer["accent_conflicts"], json!([local]));
            assert_eq!(answer["theme_accent"], "#46c992");
        } else {
            assert_eq!(answer["accent_changes"], json!([lock, local]));
            assert!(answer["theme_accent"].is_null());
            assert_eq!(answer["accent"]["choice_source"], "author");
        }
    }
}

#[test]
fn keeping_a_newer_accent_marks_the_proposed_replacement_as_skipped() {
    let home = TempHome::new("keep-accent");
    result(&home, &["appearance", "set", "--accent", "#ff8c42"]);
    result(&home, &["appearance", "set", "--accent", "#46c992"]);
    let report = run(
        &home,
        &["theme", "undo", "1", "--overlap", "keep", "--expected-revision", "2"],
        None,
    );
    assert!(
        report.contains("Skipped Accent for installed nullkeel-dark · #46c992 → inherited."),
        "{report}"
    );
    let current = result(&home, &["appearance", "get"]);
    assert_eq!(current["theme_accent"], "#46c992");
    assert_eq!(current["revision"], 2);
}

#[test]
fn a_masked_accent_edit_remains_visible_in_history_before_unlocking() {
    let home = TempHome::new("hidden-accent");
    let first = result(
        &home,
        &["appearance", "set", "--accent", "#ff8c42", "--lock-accent", "true"],
    );
    let next = result(&home, &["appearance", "set", "--accent", "#46c992"]);
    assert_eq!(first["accent"], next["accent"]);
    let page = result(&home, &["appearance", "history"]);
    let row = &page["entries"][0];
    assert_eq!(row["before"]["theme_accent"], first["theme_accent"]);
    assert_eq!(row["after"]["theme_accent"], next["theme_accent"]);
    assert_eq!(row["fields"], json!(["accent"]));
    let report = run(&home, &["appearance", "history"], None);
    assert!(report.contains("This theme: #46c992"), "{report}");
    let undo = result(&home, &["theme", "undo"]);
    assert_eq!(undo["accent"], first["accent"]);
    assert_eq!(undo["theme_accent"], first["theme_accent"]);
}

#[test]
fn style_flags_and_action_input_edit_the_same_controls_and_history_names_the_source() {
    let home = TempHome::new("desktop-style");
    let help = run(&home, &["appearance", "set", "--help"], None);
    let flags = [
        ("--style", "glass"),
        ("--density", "compact"),
        ("--bar-height", "small"),
        ("--dock-icons", "large"),
        ("--corners", "square"),
        ("--frame-border", "bold"),
        ("--shadow", "soft"),
        ("--opacity", "tinted"),
        ("--effects", "full"),
    ];
    let mut args = vec!["appearance", "set"];
    for (flag, value) in flags {
        assert!(help.contains(flag), "{flag} missing from {help}");
        args.extend([flag, value]);
    }
    let first = result(&home, &args);
    for (flag, value) in flags {
        let name = flag[2..].replace('-', "_");
        assert_eq!(first["visuals"][name], value);
    }
    let changed = result(
        &home,
        &[
            "appearance",
            "set",
            "--input",
            r#"{"visuals":{"corners":"inherit","style":"soft","effects":"minimal"}}"#,
        ],
    );
    assert_eq!(changed["visuals"]["corners"], "inherit");
    assert_eq!(changed["visuals"]["effects"], "minimal");
    assert_eq!(changed["visuals"]["opacity"], "tinted");
    assert_eq!(changed["visuals"]["shadow"], "soft");
    assert_eq!(changed["visuals"]["dock_icons"], "large");
    let summary = run(&home, &["appearance", "get"], None);
    assert!(
        summary.contains("Style: Soft") && summary.contains("Dock icons: Large"),
        "{summary}"
    );
    let report = run(&home, &["appearance", "history"], None);
    assert!(
        report.contains("Style Glass → Soft")
            && report.contains("Corners Square → Inherit")
            && report.contains("Effects Full → Minimal"),
        "{report}"
    );
    let undone = result(&home, &["theme", "undo"]);
    assert_eq!(undone["visuals"], first["visuals"]);
    for bad in [
        "--style=invalid",
        "--bar-height=100",
        "--dock-icons=huge",
        "--opacity=0",
        "--effects=blur",
    ] {
        refused(&home, &["appearance", "set", bad], ErrorKind::InvalidInput);
    }
    assert_eq!(result(&home, &["appearance", "get"])["revision"], 3);
}

#[test]
fn typography_flags_and_json_keep_the_requested_font_visible_through_switching_and_undo() {
    let home = TempHome::new("typography");
    let help = run(&home, &["appearance", "set", "--help"], None);
    let mut args = vec!["appearance", "set"];
    for (flag, value) in [
        ("--font-pair", "modern"),
        ("--interface-family", "ibm-plex-sans"),
        ("--interface-weight", "semibold"),
        ("--monospace-family", "space-mono"),
        ("--monospace-weight", "bold"),
        ("--lock-interface", "false"),
        ("--lock-monospace", "true"),
    ] {
        assert!(help.contains(flag), "{flag} missing from {help}");
        args.extend([flag, value]);
    }
    let first = result(&home, &args);
    let summary = run(&home, &["appearance", "get"], None);
    assert!(summary.contains("IBM Plex Sans · Semibold · This theme"), "{summary}");
    assert!(
        summary.contains("Space Mono · Bold · Locked across themes"),
        "{summary}"
    );
    let switched = result(
        &home,
        &[
            "appearance",
            "set",
            "--input",
            r#"{"theme":"light","typography":{"pairing":"traditional"}}"#,
        ],
    );
    assert_eq!(switched["typography"]["interface"]["family"], "source-sans-3");
    assert_eq!(switched["typography"]["monospace"]["family"], "space-mono");
    let shown = run(&home, &["appearance", "get"], None);
    assert!(shown.contains("Source Code Pro"), "{shown}");
    let history = run(&home, &["appearance", "history"], None);
    assert!(
        history.contains("Fonts for installed nullkeel-light") && history.contains("Source Code Pro"),
        "{history}"
    );
    let undone = result(&home, &["theme", "undo"]);
    assert_eq!(undone["typography"], first["typography"]);
    assert_eq!(undone["font_changes"][0]["theme_id"], "nullkeel-light");
    let reset = result(&home, &["appearance", "set", "--reset-fonts=both"]);
    assert_eq!(reset["typography"]["interface"]["source"], "default");
    assert_eq!(reset["typography"]["monospace"]["family"], "space-mono");
    for bad in [
        "--lock-interface=auto",
        "--monospace-size=small",
        "--interface-size=large",
        "--font-pair=unknown",
        "--interface-family=space-mono",
    ] {
        refused(&home, &["appearance", "set", bad], ErrorKind::InvalidInput);
    }
    refused(
        &home,
        &["appearance", "set", "--font-pair=modern", "--font-pair=industrial"],
        ErrorKind::InvalidInput,
    );
    assert_eq!(result(&home, &["appearance", "get"])["revision"], 4);
}

#[test]
fn the_text_size_flag_sets_one_size_that_outlives_a_theme_change_until_it_is_undone() {
    let home = TempHome::new("text-size");
    let help = run(&home, &["appearance", "set", "--help"], None);
    assert!(help.contains("--text-size <11|12|13|14|15|16|18|20>"), "{help}");
    assert_eq!(result(&home, &["appearance", "get"])["text_size"], 13);
    assert_eq!(
        result(&home, &["appearance", "set", "--text-size", "18"])["text_size"],
        18
    );
    let switched = result(&home, &["appearance", "set", "--theme", "light"]);
    assert_eq!(
        (&switched["theme"], &switched["text_size"]),
        (&json!("light"), &json!(18))
    );
    let summary = run(&home, &["appearance", "get"], None);
    assert!(summary.contains("text-size: 18 px"), "{summary}");
    let smaller = result(&home, &["appearance", "set", "--input", r#"{"text_size":11}"#]);
    assert_eq!(smaller["text_size"], 11);
    let history = result(&home, &["appearance", "history"]);
    assert_eq!(history["entries"][0]["fields"], json!(["text-size"]));
    assert_eq!(history["entries"][0]["before"]["text_size"], 18);
    assert_eq!(history["entries"][0]["after"]["text_size"], 11);
    let report = run(&home, &["appearance", "history"], None);
    assert!(report.contains("18 px → 11 px"), "{report}");
    assert_eq!(result(&home, &["theme", "undo"])["text_size"], 18);
    for bad in [
        "--text-size=17",
        "--text-size=large",
        "--text-size=",
        "--text-size=13.5",
    ] {
        refused(&home, &["appearance", "set", bad], ErrorKind::InvalidInput);
    }
    refused(
        &home,
        &["appearance", "set", "--text-size=12", "--text-size=14"],
        ErrorKind::InvalidInput,
    );
    refused(
        &home,
        &["appearance", "set", "--input", r#"{"text_size":17}"#],
        ErrorKind::InvalidInput,
    );
    assert_eq!(result(&home, &["appearance", "get"])["revision"], 4);
}

#[test]
fn icon_flags_match_json_and_report_the_effective_lock_in_history() {
    let home = TempHome::new("icon-choices");
    let help = run(&home, &["appearance", "set", "--help"], None);
    for flag in ["--icon-treatment", "--folder-color", "--lock-icons", "--reset-icons"] {
        assert!(help.contains(flag), "{flag} missing from {help}");
    }
    let first = result(
        &home,
        &[
            "appearance",
            "set",
            "--icon-treatment",
            "solid",
            "--folder-color=violet",
            "--lock-icons=true",
        ],
    );
    let summary = run(&home, &["appearance", "get"], None);
    for label in ["Solid · Locked across themes", "Violet · Locked across themes"] {
        assert!(summary.contains(label), "{summary}");
    }
    let switched = result(
        &home,
        &[
            "appearance",
            "set",
            "--input",
            r#"{"theme":"light","icons":{"treatment":"duotone"}}"#,
        ],
    );
    assert_eq!(switched["icons"]["treatment"]["choice"], "solid");
    assert_eq!(switched["icons"]["adjustment"]["treatment"], "duotone");
    let history = run(&home, &["appearance", "history"], None);
    assert!(
        history.contains("Icons for installed nullkeel-light") && history.contains("Duotone"),
        "{history}"
    );
    let undone = result(&home, &["theme", "undo"]);
    assert_eq!(undone["icons"], first["icons"]);
    assert_eq!(undone["icon_changes"][0]["theme_id"], "nullkeel-light");
    let cleared = result(
        &home,
        &["appearance", "set", "--reset-icons=both", "--lock-icons=false"],
    );
    assert_eq!(cleared["icons"]["treatment"]["source"], "default");
    assert_eq!(cleared["icons"]["folder"]["source"], "default");
    for bad in [
        "--lock-icons=maybe",
        "--folder-color=bright",
        "--icon-treatment=external",
    ] {
        refused(&home, &["appearance", "set", bad], ErrorKind::InvalidInput);
    }
    refused(
        &home,
        &["appearance", "set", "--folder-color=rose", "--folder-color=gold"],
        ErrorKind::InvalidInput,
    );
}

#[test]
fn cursor_icon_and_font_history_and_undo_fit_the_action_limit_even_when_all_designs_change() {
    use crowbar_actions::appearance::{
        AppearanceEdits, AppearanceSetArgs, NoAnimations, Theme, load_for_edit, save_checked,
    };
    let home = TempHome::new("many-designs");
    let paths = home.appearance_paths();
    let mut design = Theme::Dark.builtin();
    for turn in 0..2 {
        let (previous, _) = load_for_edit(&paths).unwrap();
        let mut draft = previous.choice().personalization().draft();
        let args: AppearanceSetArgs = serde_json::from_value(json!({
            "typography":{"pairing": if turn == 0 {"modern"} else {"traditional"},
                "interface_weight":"semibold","monospace_weight":"semibold",
                "lock_interface":true,"lock_monospace":true},
            "cursor":{"family":if turn == 0 {"outline"} else {"duotone"}, "size": if turn == 0 {48} else {40}, "lock_family":true,"lock_size":true},
            "icons":{"treatment":if turn == 0 {"duotone"} else {"outline"}, "folder":"neutral","lock":true}
        }))
        .unwrap();
        let mut fonts = Default::default();
        args.typography.apply(&mut fonts);
        let mut icons = Default::default();
        args.icons.apply(&mut icons);
        let mut cursor = Default::default();
        args.cursor.apply(&mut cursor);
        for index in 0..128 {
            if turn == 1 {
                design.id = format!("design-{index:057}");
                draft.values.set_accent(&design, None);
                draft.values.set_typography(&design, Default::default());
                draft.values.set_icons(&design, Default::default());
                draft.values.set_cursor(&design, Default::default());
            }
            design.id = format!("design-{:057}", index + turn * 128);
            draft.values.set_accent(&design, Some("#46c992".parse().unwrap()));
            draft.values.set_typography(&design, fonts);
            draft.values.set_icons(&design, icons);
            draft.values.set_cursor(&design, cursor);
        }
        let edits = AppearanceEdits {
            personalization: Some(draft),
            ..Default::default()
        };
        save_checked(&paths, previous.preferences(), &previous, edits, &NoAnimations).unwrap();
    }
    for command in [
        &["appearance", "history", "--json"][..],
        &["theme", "undo", "2", "--review", "--json"],
        &["theme", "undo", "--json"],
    ] {
        let reply = run(&home, command, None);
        assert!(reply.len() <= 256 * 1024, "{command:?} uses {} bytes", reply.len());
        let result: Value = serde_json::from_str(&reply).unwrap();
        let change = if command[1] == "history" {
            assert_eq!(result["next_before"], 2);
            &result["entries"][0]
        } else {
            assert_eq!(
                result["status"],
                if command.contains(&"--review") {
                    "review"
                } else {
                    "applied"
                }
            );
            &result
        };
        for (field, count) in [
            ("accent_changes", 256),
            ("font_changes", 257),
            ("icon_changes", 257),
            ("cursor_changes", 257),
        ] {
            assert_eq!(change[field].as_array().unwrap().len(), count, "{field}");
        }
    }
}

#[test]
fn cursor_flags_report_both_sources_and_undo_without_an_asset_path() {
    let home = TempHome::new("cursor-choices");
    let help = run(&home, &["appearance", "set", "--help"], None);
    for flag in [
        "--cursor-family",
        "--cursor-size",
        "--lock-cursor-family",
        "--lock-cursor-size",
        "--reset-cursor",
    ] {
        assert!(help.contains(flag), "{flag} missing from {help}");
    }
    let first = result(
        &home,
        &[
            "appearance",
            "set",
            "--cursor-family",
            "solid",
            "--cursor-size=40",
            "--lock-cursor-size=true",
        ],
    );
    let second = result(
        &home,
        &[
            "appearance",
            "set",
            "--input",
            r#"{"theme":"light","cursor":{"family":"duotone","size":20}}"#,
        ],
    );
    assert_eq!(second["cursor"]["size"]["value"], 40);
    let summary = run(&home, &["appearance", "get"], None);
    for text in [
        "Duotone · This theme",
        "40 px · Locked across themes · This theme: 20 px",
    ] {
        assert!(summary.contains(text), "{summary}");
    }
    let report = run(&home, &["appearance", "history"], None);
    assert!(
        report.contains("Cursor for installed nullkeel-light") && report.contains("Duotone"),
        "{report}"
    );
    let undo = result(&home, &["theme", "undo"]);
    assert_eq!(undo["cursor"], first["cursor"]);
    assert_eq!(undo["cursor_changes"][0]["theme_id"], "nullkeel-light");
    let cleared = result(
        &home,
        &["appearance", "set", "--reset-cursor=both", "--lock-cursor-size=false"],
    );
    assert_eq!(cleared["cursor"]["family"]["source"], "default");
    assert_eq!(cleared["cursor"]["size"]["value"], 24);
    for bad in [
        "--cursor-family=unknown",
        "--cursor-size=64",
        "--cursor-size=large",
        "--lock-cursor-size=maybe",
    ] {
        refused(&home, &["appearance", "set", bad], ErrorKind::InvalidInput);
    }
    refused(
        &home,
        &["appearance", "set", "--cursor-size=32", "--cursor-size=24"],
        ErrorKind::InvalidInput,
    );
}

#[test]
fn high_contrast_and_motion_are_independent_through_history_and_recovery() {
    let home = TempHome::new("high-contrast");
    let first = result(&home, &["appearance", "get"]);
    assert_eq!(first["high_contrast"], false);
    assert_eq!(first["reduced_motion"], true);
    for value in ["1", "high", ""] {
        refused(
            &home,
            &["appearance", "set", "--high-contrast", value],
            ErrorKind::InvalidInput,
        );
    }
    let saved = result(
        &home,
        &[
            "appearance",
            "set",
            "--high-contrast",
            "true",
            "--reduced-motion",
            "false",
            "--style",
            "glass",
        ],
    );
    assert_eq!(saved["high_contrast"], true);
    assert_eq!(saved["reduced_motion"], false);
    assert_eq!(saved["visuals"]["style"], "glass");
    assert_eq!(saved["accent"]["source"], "accessibility");
    let human = run(&home, &["appearance", "get"], None);
    assert!(human.contains("high-contrast: true"));
    assert!(human.contains("reduced-motion: false"));
    let second = result(&home, &["appearance", "set", "--theme", "light"]);
    assert_eq!(second["high_contrast"], true);
    assert_eq!(second["accent"]["source"], "accessibility");
    assert_ne!(second["accent"]["value"], saved["accent"]["value"]);
    let reset = result(&home, &["appearance", "reset"]);
    assert_eq!(reset["high_contrast"], true);
    assert_eq!(reset["reduced_motion"], false);
    assert_eq!(reset["theme"], "dark");
    let history = result(&home, &["appearance", "history"]);
    let entry = &history["entries"][2];
    assert!(entry["fields"].as_array().unwrap().contains(&json!("high-contrast")));
    assert_eq!(entry["before"]["high_contrast"], false);
    assert_eq!(entry["after"]["high_contrast"], true);
    let off = result(&home, &["appearance", "set", "--high-contrast", "false"]);
    assert_eq!(off["accent"]["value"], first["accent"]["value"]);
    assert_eq!(off["reduced_motion"], false);
}
