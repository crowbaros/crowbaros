// SPDX-License-Identifier: MIT

use super::*;
use serde_json::json;

fn run(home: &TempHome, args: &[&str]) -> String {
    let out = home.run(args, None);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn result(home: &TempHome, args: &[&str]) -> Value {
    serde_json::from_str(&run(home, &[args, &["--json"]].concat())).unwrap()
}

fn refused(home: &TempHome, args: &[&str], kind: ErrorKind) {
    let out = home.run(&[args, &["--json"]].concat(), None);
    assert_eq!(
        out.status.code(),
        Some(i32::from(kind.exit_code())),
        "{args:?}: {out:?}"
    );
    assert!(out.stdout.is_empty());
    let err: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(err["error"]["kind"], kind.as_str());
}

fn without_report(mut saved: Value) -> Value {
    saved.as_object_mut().unwrap().remove("applications");
    saved
}

#[test]
fn every_preference_flag_sets_what_the_same_json_sets() {
    let flags = [
        ("--style", "soft"),
        ("--density", "compact"),
        ("--bar-and-dock", "large"),
        ("--corners", "square"),
        ("--frame-border", "bold"),
        ("--interface-font", "IBM Plex Mono"),
        ("--monospace-font", "Manrope"),
        ("--text-size", "16"),
        ("--icon-treatment", "solid"),
        ("--folder-color", "violet"),
        ("--app-icons", "own"),
        ("--cursor-family", "duotone"),
        ("--cursor-size", "40"),
        ("--reduced-motion", "false"),
        ("--expected-revision", "0"),
    ];
    let input = r#"{"visuals":{"style":"soft","density":"compact","bar_and_dock":"large",
        "corners":"square","frame_border":"bold"},
        "typography":{"interface":"IBM Plex Mono","monospace":"Manrope"},"text_size":16,
        "icons":{"treatment":"solid","folder":"violet","apps":"own"},
        "cursor":{"family":"duotone","size":40},"reduced_motion":false,"expected_revision":0}"#;
    let [by_flag, by_json] = ["flags", "json"].map(TempHome::new);
    let help = run(&by_flag, &["appearance", "set", "--help"]);
    let mut args = vec!["appearance", "set"];
    for (flag, value) in flags {
        assert!(help.contains(flag), "{flag} missing from {help}");
        args.extend([flag, value]);
    }
    for (flag, value) in flags {
        let twice = ["appearance", "set", flag, value, flag, value];
        refused(&by_flag, &twice, ErrorKind::InvalidInput);
    }
    let first = result(&by_flag, &args);
    assert_eq!(first, result(&by_json, &["appearance", "set", "--input", input]));
    assert_eq!(
        first["typography"],
        json!({"interface":"IBM Plex Mono","monospace":"Manrope"})
    );
    let summary = run(&by_flag, &["appearance", "get"]);
    for line in [
        "Style: Soft",
        "Bar and dock size: Large",
        "text-size: 16 px",
        "Open a new Foot window",
    ] {
        assert!(summary.contains(line), "{line} missing from {summary}");
    }
    let themed = result(&by_flag, &["appearance", "set", "--theme=nullkeel-light"]);
    for kept in [
        "visuals",
        "typography",
        "text_size",
        "icons",
        "cursor",
        "reduced_motion",
    ] {
        assert_eq!(themed[kept], first[kept], "{kept}");
    }
    let changed = result(&by_flag, &["appearance", "set", "--corners=inherit"]);
    assert_eq!(changed["visuals"]["corners"], "inherit");
    assert_eq!(changed["visuals"]["style"], "soft");
}

#[test]
fn a_bad_repeated_or_removed_setting_is_refused_and_saves_nothing() {
    let home = TempHome::new("bad-settings");
    result(&home, &["appearance", "set", "--text-size", "18"]);
    let head = home.appearance_paths().theme_store().active_path();
    let before = fs::read(&head).unwrap();
    for bad in [
        &["--style=glass"][..],
        &["--bar-and-dock=100"],
        &["--bar-height=small"],
        &["--shadow=soft"],
        &["--font-pair=modern"],
        &["--interface-weight=bold"],
        &["--interface-font=Nowhere Sans"],
        &["--monospace-font=a:b"],
        &["--app-icons=nowhere"],
        &["--app-icons=../etc"],
        &["--text-size=17"],
        &["--text-size=large"],
        &["--text-size="],
        &["--folder-color=bright"],
        &["--icon-treatment=external"],
        &["--cursor-size=64"],
        &["--cursor-size=large"],
        &["--reduced-motion=maybe"],
        &["--theme=light"],
        &["--theme=../nord"],
        &["--wallpaper=nightwatch"],
        &["--text-size=12", "--text-size=14"],
        &["--theme=nord", "--theme=nord"],
        &["--corners=soft", "--corners=soft"],
        &["--cursor-size=32", "--cursor-size=24"],
        &["--expected-revision=1"],
        &["--expected-revision=now", "--text-size=12"],
        &["--accent=#ff8c42"],
        &["--app=foot=nord"],
        &["--studio=true"],
        &["--high-contrast=true"],
        &["--effects=full"],
        &["--lock-icons=true"],
        &["--input", r#"{"text_size":17}"#],
        &["--input", r#"{"text_size":null}"#],
        &["--input", r#"{"text_size":15,"expected_revision":null}"#],
        &["--input", r#"{"visuals":{}}"#],
        &["--input", r#"{"icons":{"lock":true}}"#],
    ] {
        refused(&home, &[&["appearance", "set"], bad].concat(), ErrorKind::InvalidInput);
    }
    let stale = ["appearance", "set", "--expected-revision=0", "--text-size=12"];
    refused(&home, &stale, ErrorKind::Conflict);
    assert_eq!(fs::read(&head).unwrap(), before);
}

#[test]
fn undo_reverses_the_last_change_with_its_app_files_and_a_second_one_brings_it_back() {
    let home = TempHome::new("undo");
    refused(&home, &["appearance", "undo"], ErrorKind::InvalidInput);
    assert!(!home.appearance_paths().theme_store().appearance_directory().exists());
    let foot = home.xdg_config.join("foot/theme.ini");
    let css = home.xdg_config.join("gtk-4.0/colors.css");
    let first = result(&home, &["appearance", "set", "--theme", "nullkeel-light"]);
    let files = [&foot, &css].map(|path| fs::read(path).unwrap());
    let second = result(&home, &["appearance", "set", "--theme=nord", "--text-size=18"]);
    assert_ne!(fs::read(&foot).unwrap(), files[0]);
    for args in [
        &["1"][..],
        &["--expected-revision"],
        &["--expected-revision=last"],
        &["--expected-revision=2", "--expected-revision=2"],
        &["--input", "null"],
        &["--input", r#"{"expected_revision":null}"#],
        &["--input", r#"{"revision":1}"#],
    ] {
        refused(
            &home,
            &[&["appearance", "undo"], args].concat(),
            ErrorKind::InvalidInput,
        );
    }
    let stale = ["appearance", "undo", "--expected-revision", "1"];
    refused(&home, &stale, ErrorKind::Conflict);

    fs::remove_file(&css).unwrap();
    fs::create_dir(&css).unwrap();
    let undone = result(&home, &["appearance", "undo", "--expected-revision=2"]);
    assert_eq!(undone["revision"], 3);
    assert_eq!(
        (&undone["theme_id"], &undone["text_size"]),
        (&json!("nullkeel-light"), &json!(13))
    );
    assert_eq!(undone["wallpaper_revision"], first["wallpaper_revision"]);
    assert_eq!(undone["applications"]["revision"], 3);
    assert_eq!(undone["applications"]["gtk4"], "write-failed");
    assert_eq!(fs::read(&foot).unwrap(), files[0]);
    let warning = undone["warnings"][0].as_str().unwrap();
    assert!(warning.contains("GTK 4") && warning.contains("crowbar appearance sync"));
    assert!(!undone.to_string().contains(home.root.to_str().unwrap()));
    fs::remove_dir(&css).unwrap();
    let retry = result(&home, &["appearance", "sync"]);
    assert_eq!(
        (&retry["revision"], &retry["gtk4"]),
        (&json!(3), &json!("restart-required"))
    );
    assert_eq!(fs::read(&css).unwrap(), files[1]);

    let redone = result(&home, &["appearance", "undo", "--input", r#"{"expected_revision":3}"#]);
    let same = |mut value: Value| {
        value["revision"] = Value::Null;
        without_report(value)
    };
    assert_eq!(same(redone), same(second));
    let help = run(&home, &["appearance", "undo", "--help"]);
    assert!(
        help.contains("--expected-revision") && help.contains("--input"),
        "{help}"
    );
}

#[test]
fn a_change_made_by_an_agent_is_marked_without_the_name_of_its_thread() {
    let home = TempHome::new("agent-change");
    let env = [("CROWBAR_THREAD_ID", "example")];
    let out = home.run_with_env(&["appearance", "set", "--theme", "nord", "--json"], None, &env);
    assert!(out.status.success(), "{out:?}");
    let shown = result(&home, &["appearance", "get"]);
    assert_eq!(shown["changed_by_agent"], true);
    let record = fs::read_to_string(home.appearance_paths().theme_store().active_path()).unwrap();
    assert!(!shown.to_string().contains("example") && !record.contains("example"));
    let own = result(&home, &["appearance", "set", "--text-size=15"]);
    assert_eq!(own["changed_by_agent"], false);
}

#[test]
fn reset_works_offline_with_a_broken_personal_theme_and_a_blocked_app_file() {
    let home = TempHome::new("reset");
    let args = ["appearance", "set", "--theme=nullkeel-light", "--reduced-motion=false"];
    result(&home, &args);
    let catalog = home.xdg_config.join("crowbaros/themes/nullkeel-dark");
    fs::create_dir_all(&catalog).unwrap();
    let broken = catalog.join("theme.json");
    fs::write(&broken, b"unfinished").unwrap();
    let foot = home.xdg_config.join("foot/theme.ini");
    fs::remove_file(&foot).unwrap();
    fs::create_dir(&foot).unwrap();
    for input in ["null", "[]", r#"{"theme":"nord"}"#] {
        let args = ["appearance", "reset", "--input", input];
        refused(&home, &args, ErrorKind::InvalidInput);
    }
    refused(&home, &["appearance", "reset", "dark"], ErrorKind::InvalidInput);
    assert_eq!(result(&home, &["appearance", "get"])["revision"], 1);
    let reset = result(&home, &["appearance", "reset"]);
    assert_eq!(reset["revision"], 2);
    assert_eq!(reset["automation_paused"], true);
    assert_eq!(reset["theme_id"], "nullkeel-dark");
    assert_eq!(reset["reduced_motion"], false);
    assert_eq!(reset["background"], "signal-feather.png");
    assert_eq!(reset["wallpaper_origin"], "built-in");
    assert_eq!(reset["applications"]["revision"], 2);
    assert_eq!(reset["applications"]["foot"], "write-failed");
    assert!(reset["warnings"].as_array().is_some_and(|items| !items.is_empty()));
    assert!(!reset.to_string().contains(home.root.to_str().unwrap()));
    assert_eq!(fs::read(broken).unwrap(), b"unfinished");
    let back = result(&home, &["appearance", "undo"]);
    assert_eq!(back["theme_id"], "nullkeel-light");
    assert_eq!(back["automation_paused"], true);
    assert!(run(&home, &["appearance", "reset"]).contains("automation-paused: true"));
}

#[test]
fn an_unreadable_desktop_is_refused_until_a_reset_sets_it_aside() {
    let home = TempHome::new("unreadable");
    result(&home, &["appearance", "set", "--theme=nord"]);
    let head = home.appearance_paths().theme_store().active_path();
    fs::write(&head, b"{broken").unwrap();
    for args in [&["get"][..], &["undo"], &["set", "--theme=nord"], &["sync"]] {
        refused(&home, &[&["appearance"], args].concat(), ErrorKind::CorruptState);
    }
    let reset = result(&home, &["appearance", "reset"]);
    assert_eq!(
        (&reset["theme_id"], &reset["can_undo"]),
        (&json!("nullkeel-dark"), &json!(false))
    );
    assert_eq!(
        fs::read(head.with_file_name("active.unreadable.json")).unwrap(),
        b"{broken"
    );
    assert_eq!(
        result(&home, &["appearance", "set", "--theme=nord"])["theme_id"],
        "nord"
    );
}

#[test]
fn adding_fonts_names_the_files_it_left_out_and_removing_one_names_all_it_took() {
    let home = TempHome::new("fonts");
    let file = |name: &str, bytes: &[u8]| {
        let path = home.root.join(name);
        std::fs::write(&path, bytes).unwrap();
        path.display().to_string()
    };
    let font = file("small.ttf", &crowbar_theme::test_fonts::font(&["Small"], false));
    let (notes, words) = (file("notes.ttf", b"words"), file("words.otf", b"words"));
    let without_fontconfig = home.run(&["fonts", "add", &font, "--json"], None);
    if without_fontconfig.status.code() == Some(i32::from(ErrorKind::Unavailable.exit_code())) {
        return;
    }
    run(&home, &["fonts", "remove", "Small"]);
    let gone = home.root.join("gone.ttf").display().to_string();
    let said = run(&home, &["fonts", "add", &font, &notes, &gone]);
    assert_eq!(
        said.trim(),
        "Installed Small. Choose it with crowbar appearance set. Left out notes.ttf, which is not a font. Could not read gone.ttf."
    );
    let placed = home.root.join(".local/share/fonts/crowbaros-added/small.ttf");
    let (made, mut edited) = (std::fs::read(&placed).unwrap(), std::fs::read(&placed).unwrap());
    edited.push(0);
    std::fs::write(&placed, edited).unwrap();
    assert_eq!(
        run(&home, &["fonts", "remove", "Small"]).trim(),
        "Small is still installed. small.ttf was changed since it was added, so it stays."
    );
    assert_eq!(
        result(&home, &["fonts", "remove", "Small"]),
        json!({"names": ["Small"], "changed": false, "kept": ["small.ttf"]})
    );
    std::fs::write(&placed, made).unwrap();
    let again = result(&home, &["fonts", "add", &font, &notes, &words, &gone]);
    assert_eq!(
        again,
        json!({"names": ["Small"], "changed": false, "refused": ["notes.ttf", "words.otf"], "unread": ["gone.ttf"]})
    );
    refused(&home, &["fonts", "add", &notes], ErrorKind::InvalidInput);
    assert_eq!(
        result(&home, &["fonts", "remove", "Small"]),
        json!({"names": ["Small"], "changed": true})
    );
    assert_eq!(
        result(&home, &["fonts", "remove", "Small"]),
        json!({"names": ["Small"], "changed": false})
    );
}
