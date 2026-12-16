// SPDX-License-Identifier: MIT

use super::{TempHome, Value};
use crowbar_actions::appearance::{self, AppReport, AppStatus};
use crowbar_ipc::line::{read_request_line, write_json_line};
use crowbar_protocol::launcher::{MAX_PERSON_REQUEST_BYTES, SOCKET_ENV};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use serde_json::json;
use std::{os::unix::net::UnixListener, process::Output, time::Duration};

const ID: &str = "3af88b65005bb172f48b3939a834d933";

fn run(home: &TempHome, args: &[&str], command: Value, reply: Value) -> Output {
    let path = home.root.join("launcher");
    let listener = UnixListener::bind(&path).unwrap();
    let thread = std::thread::spawn(move || {
        let mut fds = [PollFd::new(&listener, PollFlags::IN)];
        let timeout = Timespec::try_from(Duration::from_secs(5)).unwrap();
        assert_eq!(poll(&mut fds, Some(&timeout)).unwrap(), 1, "missing launcher command");
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let line = read_request_line(&mut stream, MAX_PERSON_REQUEST_BYTES).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&line).unwrap(),
            json!({"op":"theme_trial","command":command})
        );
        if !reply.is_null() {
            write_json_line(&mut stream, &reply).unwrap();
        }
    });
    let output = home.run_with_env(args, None, &[(SOCKET_ENV, path.to_str().unwrap())]);
    thread.join().unwrap();
    std::fs::remove_file(path).unwrap();
    output
}

fn read(out: Output) -> Value {
    assert!(out.status.success(), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

fn trial() -> Value {
    json!({"trial_id":ID,"sequence":2,"base_revision":0,"theme_id":"nord","background":"quiet-signal.png","keeps_photo":false,"expires_in_seconds":29})
}

#[test]
fn preview_and_cancel_are_discoverable_and_leave_the_saved_appearance_alone() {
    let home = TempHome::new("trials");
    let catalog = read(home.run(&["describe"], None));
    let action = |act: &str| {
        catalog["actions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["thing"] == "theme" && a["act"] == act)
            .unwrap()
    };
    for act in ["preview", "cancel", "apply"] {
        let d = action(act);
        assert_eq!(d["mutates"], true);
        assert_eq!(d["needs_root"], false);
        let out = home.run(&["theme", act, "--help"], None);
        assert!(out.status.success());
        assert!(String::from_utf8(out.stdout).unwrap().contains("--input"));
    }
    assert_eq!(
        action("cancel")["input_schema"]["properties"]["trial_id"],
        action("apply")["input_schema"]["properties"]["trial_id"]
    );
    let preview = json!({"action":"preview","id":"nord","background":"quiet-signal.png"});
    let mut receipt = trial();
    receipt["ok"] = json!(true);
    let result = run(
        &home,
        &["theme", "preview", "nord", "quiet-signal.png", "--json"],
        preview.clone(),
        receipt.clone(),
    );
    assert_eq!(read(result), trial());
    let from_agent = run(
        &home,
        &[
            "theme",
            "preview",
            "--json",
            "--input",
            r#"{"id":"nord","background":"quiet-signal.png"}"#,
        ],
        preview.clone(),
        receipt.clone(),
    );
    assert_eq!(read(from_agent), trial());
    let human = run(
        &home,
        &["theme", "preview", "nord", "quiet-signal.png"],
        preview,
        receipt,
    );
    let help = String::from_utf8(human.stdout).unwrap();
    assert!(
        help.contains(&format!("crowbar theme apply nord --trial {ID}"))
            && help.contains(&format!("crowbar theme cancel {ID}")),
        "{help}"
    );
    let active = read(run(
        &home,
        &["appearance", "get", "--json"],
        json!({"action":"current"}),
        json!({"ok":true,"trial":trial()}),
    ));
    assert_eq!(active["theme_id"], "nullkeel-dark");
    assert_eq!(active["revision"], 0);
    assert_eq!(active["trial"], trial());
    let result = read(run(
        &home,
        &["theme", "cancel", ID, "--json"],
        json!({"action":"cancel","trial_id":ID}),
        json!({"ok":true,"revision":3}),
    ));
    assert_eq!(result, json!({"revision":3}));
    assert!(!home.xdg_config.exists());
}

#[test]
fn apply_returns_the_launchers_revision_and_app_warning_without_a_second_local_write() {
    let home = TempHome::new("trial-apply");
    let mut saved = appearance::get(&home.appearance_paths()).unwrap();
    saved.theme_id = "nord".into();
    saved.revision = 14;
    let report = AppReport {
        revision: 14,
        gtk3: AppStatus::WriteFailed,
        ..Default::default()
    };
    let reply = json!({"ok":true,"appearance":saved,"applications":report});
    for (args, command) in [
        (
            vec!["theme", "apply", "nord", "--trial", ID, "--json"],
            json!({"action":"apply","id":"nord","trial_id":ID}),
        ),
        (
            vec!["theme", "apply", "nord", "--json"],
            json!({"action":"apply","id":"nord"}),
        ),
        (
            vec![
                "theme",
                "apply",
                "--input",
                r#"{"id":"nord","trial_id":"3af88b65005bb172f48b3939a834d933"}"#,
                "--json",
            ],
            json!({"action":"apply","id":"nord","trial_id":ID}),
        ),
    ] {
        let result = read(run(&home, &args, command, reply.clone()));
        assert_eq!(result["revision"], 14);
        assert_eq!(result["applications"]["gtk3"], "write-failed");
        assert!(result["warnings"][0].as_str().unwrap().contains("GTK 3"));
        assert!(!home.xdg_config.exists());
    }
}

#[test]
fn an_invalid_expired_or_lost_trial_cannot_turn_into_a_fresh_apply() {
    let home = TempHome::new("trial-errors");
    for args in [
        &["theme", "preview", "--input", "null"][..],
        &["theme", "preview", "--input", r#"{"id":"nord","background":null}"#],
        &["theme", "preview", "--input", r#"{"id":"nord","connected":true}"#],
        &["theme", "preview", "../nord"],
        &["theme", "preview", "nord", "../private.png"],
        &["theme", "cancel", "wrong"],
        &["theme", "cancel", "--input", "null"],
        &["theme", "apply", "nord", "--trial", "short"],
        &["theme", "apply", "--input", r#"{"id":"nord","trial_id":null}"#],
    ] {
        assert_eq!(home.run(args, None).status.code(), Some(2), "{args:?}");
    }
    for args in [
        &["theme", "preview", "nord"][..],
        &["theme", "apply", "nord", "--trial", ID],
        &["theme", "cancel", ID],
    ] {
        assert_eq!(
            home.run_with_env(args, None, &[(SOCKET_ENV, home.root.join("absent").to_str().unwrap())])
                .status
                .code(),
            Some(4),
            "{args:?}"
        );
    }
    let args = ["theme", "apply", "nord", "--trial", ID, "--json"];
    let apply = json!({"action":"apply","id":"nord","trial_id":ID});
    let conflict = run(
        &home,
        &args,
        apply.clone(),
        json!({"ok":false,"error":{"kind":"conflict","message":"Expired."}}),
    );
    assert_eq!(conflict.status.code(), Some(3));
    let wrong = run(&home, &args, apply, json!({"ok":true,"theme_id":"nord","revision":1}));
    assert!(!wrong.status.success());
    let fallback = run(
        &home,
        &["theme", "apply", "nord"],
        json!({"action":"apply","id":"nord"}),
        json!({"ok":true}),
    );
    assert!(!fallback.status.success());
    let preview = json!({"action":"preview","id":"nord"});
    for field in ["trial_id", "theme_id", "background", "sequence", "expires_in_seconds"] {
        let mut reply = trial();
        reply["ok"] = json!(true);
        reply[field] = match field {
            "trial_id" => json!("bogus"),
            "theme_id" => json!("different"),
            "background" => json!("../bad.png"),
            _ => json!(0),
        };
        let out = run(&home, &["theme", "preview", "nord"], preview.clone(), reply);
        assert!(!out.status.success());
    }
    assert!(!home.xdg_config.exists());
}

#[test]
fn a_temporary_home_without_xdg_config_never_applies_to_the_login_account() {
    use std::io::Read;
    use std::os::unix::net::UnixStream;
    let home = TempHome::new("temporary-home");
    let runtime = home.root.join("runtime");
    let path = crowbar_protocol::launcher::socket_for_caller(None, Some(runtime.clone().into_os_string()), 0);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let listener = UnixListener::bind(&path).unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        stream.read(&mut [0]).unwrap()
    });
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_crowbar"))
        .env_clear()
        .env("HOME", &home.root)
        .env("XDG_RUNTIME_DIR", &runtime)
        .args(["theme", "apply", "nord", "--json"])
        .output()
        .unwrap();
    drop(UnixStream::connect(path));
    assert_eq!(server.join().unwrap(), 0, "the login launcher received a command");
    assert_eq!(read(result)["theme_id"], "nord");
    let store =
        appearance::AppearancePaths::in_dir(home.root.join(".config/crowbaros"), home.root.join("system-themes"));
    assert_eq!(appearance::get(&store).unwrap().theme_id, "nord");
}

#[test]
fn saved_appearance_survives_a_busy_or_restarting_preview_service() {
    let home = TempHome::new("trial-status");
    let saved = read(home.run(&["theme", "apply", "nord", "--json"], None));
    for reply in [
        json!({"ok":false,"error":"The launcher is busy."}),
        json!({"ok":false,"error":{"kind":"unavailable","message":"Unavailable."}}),
        Value::Null,
    ] {
        let status = read(run(
            &home,
            &["appearance", "get", "--json"],
            json!({"action":"current"}),
            reply,
        ));
        assert_eq!(status["theme_id"], "nord");
        assert_eq!(status["revision"], saved["revision"]);
        assert!(status.get("trial").is_none());
    }
    let denied = run(
        &home,
        &["appearance", "get", "--json"],
        json!({"action":"current"}),
        json!({"ok":false,"error":{"kind":"permission-denied","message":"Wrong account."}}),
    );
    assert_eq!(denied.status.code(), Some(5));
}

#[test]
fn missing_preview_arguments_show_catalog_and_draft_choices() {
    let home = TempHome::new("preview-usage");
    let out = home.run(&["theme", "preview"], None);
    assert_eq!(out.status.code(), Some(2));
    let usage = String::from_utf8(out.stderr).unwrap();
    assert!(usage.contains("theme preview <id> [<background>]"), "{usage}");
    assert!(
        usage.contains("theme preview --draft <id> --expected-revision"),
        "{usage}"
    );
}

#[test]
fn private_preview_requires_a_reviewed_draft_and_never_offers_to_apply() {
    use appearance::drafts::{Draft, save_draft};

    let home = TempHome::new("draft-preview");
    let paths = home.appearance_paths();
    let mut draft = Draft::blank();
    draft.name = "Foam".into();
    let saved = save_draft(&paths, &draft).unwrap();
    let catalog = read(home.run(&["describe"], None));
    let descriptor = catalog["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["thing"] == "theme" && entry["act"] == "preview")
        .unwrap();
    assert_eq!(
        descriptor["input_schema"]["properties"]["draft"]["required"],
        json!(["expected_revision"])
    );
    let help = home.run(&["theme", "preview", "--help"], None);
    assert!(String::from_utf8(help.stdout).unwrap().contains("--draft"));
    let command = |tone| {
        let review = saved.saved().unwrap().review(tone).unwrap();
        let info = json!({"trial_id":ID,"sequence":2,"base_revision":0,"theme_id":review.preview_id(),"draft":review.choice,
            "background":null,"keeps_photo":false,"expires_in_seconds":29});
        (json!({"action":"preview_draft","review":review}), info)
    };
    let (request, info) = command(saved.plan.clone().companion(saved.variant));
    let mut receipt = info.clone();
    receipt["ok"] = json!(true);
    let flags = [
        "theme",
        "preview",
        "--draft",
        "foam",
        "--expected-revision",
        "1",
        "--variant=light",
        "--json",
    ];
    assert_eq!(read(run(&home, &flags, request.clone(), receipt.clone())), info);
    let input = [
        "theme",
        "preview",
        "--input",
        r#"{"id":"foam","draft":{"expected_revision":1,"variant":"light"}}"#,
        "--json",
    ];
    assert_eq!(read(run(&home, &input, request.clone(), receipt.clone())), info);
    let shown = run(&home, &flags[..7], request.clone(), receipt.clone());
    assert!(shown.status.success(), "{shown:?}");
    let text = String::from_utf8(shown.stdout).unwrap();
    assert!(
        text.contains("foam")
            && text.contains("light")
            && text.contains("theme cancel")
            && !text.contains("theme apply"),
        "{text}"
    );
    let (default, mut reply) = command(saved.variant);
    reply["ok"] = json!(true);
    assert!(
        run(
            &home,
            &["theme", "preview", "--expected-revision=1", "--draft=foam"],
            default,
            reply
        )
        .status
        .success()
    );
    for args in [
        vec!["--draft", "foam"],
        vec!["--draft", "foam", "--expected-revision", "2"],
        vec!["--draft", "foam", "--expected-revision", "1", "extra.png"],
        vec!["--draft", "foam", "--expected-revision", "1", "--variant", "night"],
        vec![
            "--input",
            r#"{"id":"foam","draft":{"expected_revision":1},"background":"west.png"}"#,
        ],
        vec![
            "--input",
            r#"{"id":"foam","draft":{"expected_revision":1,"variant":null}}"#,
        ],
        vec![
            "--input",
            r#"{"id":"foam","draft":{"expected_revision":1,"apply":true}}"#,
        ],
        vec!["--input", r#"{"id":"foam","draft":null}"#],
    ] {
        let args = [vec!["theme", "preview"], args].concat();
        assert!(!home.run(&args, None).status.success(), "{args:?}");
    }
    for bad in [
        json!(null),
        json!({"id":"foam","revision":2,"variant":"light"}),
        json!({"id":"foam","revision":1,"variant":"dark"}),
    ] {
        receipt["draft"] = bad;
        assert!(!run(&home, &flags, request.clone(), receipt.clone()).status.success());
    }
    assert!(paths.theme_store().saved_appearance().unwrap().is_none());
    assert!(paths.theme_store().get_theme("foam").is_none());
}

#[test]
fn a_draft_must_leave_preview_before_the_separate_publish_and_apply_step() {
    let home = TempHome::new("chosen-preview");
    let paths = home.appearance_paths();
    let options = appearance::drafts::suggest(&paths, Some("nord")).unwrap();
    let id = &options.choices[0].id;
    let draft = appearance::drafts::open_draft(&paths, id).unwrap();
    let review = draft.saved().unwrap().review(draft.variant).unwrap();
    let receipt = json!({"ok":true,"trial":{
        "trial_id":ID,"sequence":2,"base_revision":0,"theme_id":review.preview_id(),
        "draft":review.choice,"background":null,"keeps_photo":false,"expires_in_seconds":29
    }});
    let args = [
        "theme",
        "apply",
        "--draft",
        id,
        "--expected-revision=1",
        "--expected-appearance=0",
        "--json",
    ];
    let out = run(&home, &args, json!({"action":"current"}), receipt);
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(error["error"]["kind"], "conflict", "{error}");
    assert!(error["error"]["message"].as_str().unwrap().contains("preview"));
    assert!(paths.theme_store().saved_appearance().unwrap().is_none());
    assert!(paths.theme_store().get_theme("nord-honey").is_none());
    let saved = read(run(
        &home,
        &args,
        json!({"action":"current"}),
        json!({"ok":true,"trial":null}),
    ));
    assert_eq!(saved["revision"], 1);
    assert_eq!(saved["theme_id"], "nord-honey");
}
