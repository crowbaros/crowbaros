use super::folders::open;
use crate::common::*;
use serde_json::{Value, json};
use std::fs;
use std::os::unix::net::UnixStream;
use std::path::Path;

fn change(project: &Value, expected: &Value, start: &Value) -> Value {
    json!({"op":"set-project-start","project":project,"expected":expected,"start":start})
}

fn choices(peer: &mut UnixStream, path: &Path) -> Value {
    let models = ask_lever(peer, json!({"op":"models","cwd":path}));
    assert_eq!(models["reply"], "models", "{models}");
    let levels = ask_lever(peer, json!({"op":"efforts","cwd":path,"model":"writer"}));
    assert_eq!(levels["reply"], "efforts", "{levels}");
    models
}

fn send(peer: &mut UnixStream, request: Value, expected: &str) -> String {
    let reply = ask_lever(peer, request);
    assert_eq!(reply["reply"], "sent", "{reply}");
    let thread = reply["thread"].as_str().unwrap();
    let events = turn_events(peer, thread, reply["turn"].as_u64().unwrap());
    assert_eq!(text_of(&events), expected, "{events:?}");
    thread.to_string()
}

fn script(dir: &Path) -> std::path::PathBuf {
    write_script(
        dir,
        &json!({
            "modes":true,
            "models":[{"id":"reader","name":"Reader","efforts":["low"]},{"id":"writer","name":"Writer","efforts":["high","low"]}],
            "default_model":"reader",
            "turns":[{"steps":[{"kind":"text","text":"{model} {effort}"}]},{"steps":[{"kind":"text","text":"{model} {effort}"}]}]
        }),
    )
}

#[test]
fn upgrading_keeps_project_identity_and_thread_choices_without_creating_a_preference() {
    let dir = TempDir::new();
    let book = dir.0.join("lever-home/Book");
    fs::create_dir_all(&book).unwrap();
    let script = script(&dir.0);
    let launch = || RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut lever = launch();
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let thread = send(
        &mut peer,
        json!({"op":"send","project":project,"cwd":book,"model":"writer","effort":"high","text":"first"}),
        "writer high",
    );
    lever.signal(libc::SIGTERM);
    assert!(lever.wait().success());
    let db = rusqlite::Connection::open(lever.state.join("lever.sqlite")).unwrap();
    db.execute_batch(
        "DROP TABLE thread_launches;
         DROP TABLE launch_requests;
         DROP TABLE harness_catalogs;
         ALTER TABLE projects DROP COLUMN default_workspace;
         ALTER TABLE projects DROP COLUMN default_instance;
         ALTER TABLE projects DROP COLUMN default_model;
         ALTER TABLE projects DROP COLUMN default_effort;
         ALTER TABLE projects DROP COLUMN default_mode;
         UPDATE meta SET value = '28' WHERE key = 'schema_version';",
    )
    .unwrap();
    drop(db);

    let lever = launch();
    let mut peer = handshake(&lever.person);
    assert_eq!(open(&mut peer, &book), project);
    let projects = ask_lever(&mut peer, json!({"op":"projects"}));
    assert!(projects["projects"][0].get("start").is_none());
    choices(&mut peer, &book);
    let saved = ask_lever(&mut peer, change(&project, &json!({}), &json!({"model":"reader"})));
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    send(
        &mut peer,
        json!({"op":"send","thread":thread,"text":"next"}),
        "writer high",
    );
}

#[test]
fn an_effort_only_preference_uses_the_folder_default_and_an_ambiguous_folder_inherits_neither_project() {
    let dir = TempDir::new();
    let book = dir.0.join("lever-home/Book");
    let chapter = book.join("Chapter");
    fs::create_dir_all(&chapter).unwrap();
    let script = script(&dir.0);
    let lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let outer = open(&mut peer, &book);
    let inner = open(&mut peer, &chapter);
    choices(&mut peer, &book);
    let saved = ask_lever(&mut peer, change(&outer, &json!({}), &json!({"model":"writer"})));
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    choices(&mut peer, &chapter);
    let levels = ask_lever(&mut peer, json!({"op":"efforts","cwd":chapter,"model":"reader"}));
    assert_eq!(levels["reply"], "efforts", "{levels}");
    let start = json!({"effort":"low"});
    let saved = ask_lever(&mut peer, change(&inner, &json!({}), &start));
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    send(
        &mut peer,
        json!({"op":"send","project":inner,"cwd":chapter,"text":"chapter",
            "expected_start":{"instance":"opencode","effort":"low"}}),
        "reader low",
    );
    assert!(choices(&mut peer, &chapter).get("project_start").is_none());
    send(
        &mut peer,
        json!({"op":"send","cwd":chapter,"text":"ambiguous"}),
        "reader default",
    );
}

#[test]
fn preferences_survive_restart_and_only_apply_to_fresh_threads_in_the_chosen_project() {
    let dir = TempDir::new();
    let book = dir.0.join("lever-home/Book");
    let chapter = book.join("Chapter");
    let other = dir.0.join("lever-home/other/Book");
    fs::create_dir_all(&chapter).unwrap();
    fs::create_dir_all(&other).unwrap();
    let script = script(&dir.0);
    let launch = || RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut lever = launch();
    let mut settings = handshake(&lever.person);
    let mut drawer = handshake(&lever.surface);
    let project = open(&mut settings, &book);
    let second = open(&mut settings, &other);
    let global = json!({"instance":"opencode","model":"reader","effort":"low","mode":"full-access"});
    let start = json!({"instance":"opencode","model":"writer","effort":"high","mode":"ask-first"});
    let update = change(&project, &json!({}), &start);
    let _ = choices(&mut settings, &book);
    let result = ask_lever(&mut settings, json!({"op":"set-new-thread","new_thread":global}));
    assert_eq!(result["reply"], "new-thread", "{result}");
    ask_lever(&mut drawer, json!({"op":"projects","watch":true}));
    assert_eq!(ask_lever(&mut drawer, update.clone())["code"], "unsupported");
    let saved = ask_lever(&mut settings, update.clone());
    assert_eq!(saved["project"], project, "{saved}");
    let event = read_until(&mut drawer, |f| f["event"] == "projects");
    assert_eq!(event["projects"][0]["start"], start);
    assert!(event["projects"][1].get("start").is_none());
    assert_eq!(ask_lever(&mut settings, update)["code"], "project-error");
    let snapshot = ask_lever(&mut settings, json!({"op":"instances"}));
    lever.signal(libc::SIGTERM);
    assert!(lever.wait().success());
    let lever = launch();
    let mut settings = handshake(&lever.person);
    let mut drawer = handshake(&lever.surface);
    assert_eq!(
        ask_lever(&mut drawer, json!({"op":"projects"}))["projects"][0]["start"],
        start
    );
    assert_eq!(choices(&mut settings, &book)["project_start"], start);
    assert_eq!(choices(&mut settings, &chapter)["project_start"], start);
    assert!(choices(&mut settings, &other).get("project_start").is_none());
    let key = |attempt: usize| format!("{attempt:032x}");
    let check = |attempt| json!({"op":"resolve-draft","key":key(attempt)});
    let mut first =
        json!({"op":"send","project":project,"cwd":book,"expected_start":start,"text":"begin","draft_key":key(1)});
    let thread = send(&mut drawer, first.clone(), "writer high");
    assert_eq!(ask_lever(&mut drawer, check(1))["thread"], thread);
    let resumed = ask_lever(&mut settings, json!({"op":"resume","thread":thread}));
    assert_eq!(resumed["mode"], "ask-first");
    assert_eq!(resumed["cwd"], json!(book));
    send(
        &mut drawer,
        json!({"op":"send","cwd":chapter,"text":"chapter"}),
        "writer high",
    );
    let after = ask_lever(&mut settings, json!({"op":"instances"}));
    assert_eq!(after["new_thread"], global);
    assert_eq!(after["last_pick"], snapshot["last_pick"]);
    let mut explicit = first.clone();
    explicit["draft_key"] = json!(key(2));
    explicit["model"] = json!("reader");
    explicit["effort"] = json!("low");
    explicit["mode"] = json!("full-access");
    let chosen = send(&mut drawer, explicit, "reader low");
    assert_eq!(ask_lever(&mut drawer, check(2))["thread"], chosen);
    assert_ne!(thread, chosen);
    assert_eq!(
        ask_lever(&mut settings, json!({"op":"resume","thread":chosen}))["mode"],
        "full-access"
    );
    send(
        &mut drawer,
        json!({"op":"send","project":second,"cwd":other,"text":"independent"}),
        "reader low",
    );
    let reset = ask_lever(&mut settings, change(&project, &start, &json!({})));
    assert_eq!(reset["reply"], "project-saved");
    first["draft_key"] = json!(key(3));
    let refused = ask_lever(&mut drawer, first);
    assert_eq!(refused["code"], "project-error", "{refused}");
    assert_eq!(refused["request"], key(3), "{refused}");
    let stale = ask_lever(&mut drawer, check(3));
    assert_eq!(stale["reply"], "draft-resolved");
    assert!(stale["thread"].is_null());
    let retried = send(
        &mut drawer,
        json!({"op":"send","project":project,"cwd":book,"text":"again","draft_key":key(4)}),
        "reader low",
    );
    assert_eq!(ask_lever(&mut drawer, check(4))["thread"], retried);
    send(
        &mut drawer,
        json!({"op":"send","thread":thread,"text":"continue"}),
        "writer high",
    );
    assert_eq!(
        ask_lever(&mut settings, json!({"op":"resume","thread":thread}))["mode"],
        "ask-first"
    );
}

#[test]
fn stale_unsupported_or_broader_choices_cannot_start_a_turn_or_grant_access() {
    let dir = TempDir::new();
    let book = dir.0.join("lever-home/Book");
    fs::create_dir_all(&book).unwrap();
    let log = dir.0.join("stub.log");
    let script = script(&dir.0);
    let lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, Some(&log), None);
    let mut person = handshake(&lever.person);
    let project = open(&mut person, &book);
    choices(&mut person, &book);
    for (start, code) in [
        (json!({"model":"unknown"}), "invalid-model"),
        (json!({"model":"writer","effort":"unavailable"}), "invalid-effort"),
        (json!({"mode":"full-access"}), "invalid-mode"),
        (json!({"model":"  "}), "invalid-request"),
        (json!({"mode":"plan"}), "invalid-request"),
        (json!({"allowed":["opencode"]}), "invalid-request"),
        (json!({"shares":["screen"]}), "invalid-request"),
        (json!({"root":true}), "invalid-request"),
    ] {
        let answer = ask_lever(&mut person, change(&project, &json!({}), &start));
        assert_eq!(answer["code"], code, "{start}: {answer}");
    }
    let start = json!({"model":"writer","effort":"high"});
    let saved = ask_lever(&mut person, change(&project, &json!({}), &start));
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    let first = json!({"op":"send","project":project,"cwd":book,"text":"first"});
    for (field, value, code) in [
        ("expected_start", json!({}), "project-error"),
        ("model", json!("unknown"), "invalid-model"),
        ("effort", json!("unavailable"), "invalid-effort"),
        ("mode", json!("workspace-write"), "invalid-mode"),
    ] {
        let mut request = first.clone();
        request[field] = value;
        let reply = ask_lever(&mut person, request);
        assert_eq!(reply["code"], code, "{reply}");
    }
    fs::rename(&book, dir.0.join("saved")).unwrap();
    fs::create_dir(&book).unwrap();
    assert_eq!(ask_lever(&mut person, first)["code"], "project-error");
    assert_eq!(
        ask_lever(&mut person, change(&project, &start, &json!({"mode":"ask-first"})))["code"],
        "project-error"
    );
    assert_eq!(
        ask_lever(&mut person, change(&project, &start, &json!({"model":"writer"})))["reply"],
        "project-saved"
    );
    assert!(
        ask_lever(&mut person, json!({"op":"list"}))["threads"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        live_log_entries(&log)
            .iter()
            .all(|msg| msg["method"] != "session/prompt")
    );
}

#[test]
fn changing_the_inherited_harness_requires_a_fresh_check_before_starting_a_project() {
    let dir = TempDir::new();
    let book = dir.0.join("lever-home/Book");
    fs::create_dir_all(&book).unwrap();
    let script = script(&dir.0);
    let path = dir.0.join("settings.json");
    let harness = |id| json!({"id":id,"kind":"opencode","name":id,"program":stub_bin(),"args":["--script",script]});
    let settings = json!({"version":1,"instances":[harness("work"),harness("other")],
        "new_thread":{"instance":"work","mode":"full-access"}});
    fs::write(&path, settings.to_string()).unwrap();
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), path.display().to_string()],
        &[],
    );
    let mut person = handshake(&lever.person);
    let mut drawer = handshake(&lever.surface);
    let project = open(&mut person, &book);
    choices(&mut person, &book);
    let start = json!({"model":"writer","effort":"high","mode":"ask-first"});
    let saved = ask_lever(&mut person, change(&project, &json!({}), &start));
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    let old = choices(&mut person, &book)["project_start"].clone();
    let next = json!({"op":"set-new-thread","new_thread":{"instance":"other","mode":"full-access"}});
    assert_eq!(ask_lever(&mut person, next)["reply"], "new-thread");
    for (expected, instance) in [(&old, Some("work")), (&start, Some("work")), (&start, None)] {
        let mut stale = json!({"op":"send","cwd":book,"project":project,
            "expected_start":expected,"text":"Check this chapter"});
        if let Some(id) = instance {
            stale["instance"] = json!(id);
        }
        let reply = ask_lever(&mut drawer, stale);
        assert_eq!(reply["code"], "project-error", "{reply}");
    }
    assert!(
        ask_lever(&mut person, json!({"op":"list"}))["threads"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(old["instance"], "work");
    let fresh = choices(&mut person, &book)["project_start"].clone();
    assert_eq!(fresh["instance"], "other");
    let mut request = json!({"op":"send","cwd":book,"project":project,"expected_start":fresh,"text":"Check again"});
    let inherited = send(&mut drawer, request.clone(), "writer high");
    let resumed = ask_lever(&mut person, json!({"op":"resume","thread":inherited}));
    assert_eq!(resumed["mode"], "ask-first");
    assert_eq!(resumed["instance"], "other");
    request["instance"] = json!("work");
    let explicit = send(&mut drawer, request, "reader default");
    assert_eq!(
        ask_lever(&mut person, json!({"op":"resume","thread":explicit}))["instance"],
        "work"
    );
}

#[test]
fn a_project_uses_the_visible_folder_default_when_the_global_model_is_hidden() {
    let dir = TempDir::new();
    let book = dir.0.join("lever-home/Book");
    fs::create_dir_all(&book).unwrap();
    let script = script(&dir.0);
    let path = dir.0.join("settings.json");
    let settings = json!({"version":1,"instances":[{"id":"work","kind":"opencode","name":"Work","program":stub_bin(),
        "args":["--script",script],"models":{"hidden":["writer"]}}],
        "new_thread":{"instance":"work","model":"writer"}});
    fs::write(&path, settings.to_string()).unwrap();
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), path.display().to_string()],
        &[],
    );
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let offer = ask_lever(&mut peer, json!({"op":"models","cwd":book}));
    assert_eq!(offer["default"], "reader", "{offer}");
    assert_eq!(offer["models"].as_array().unwrap().len(), 1);
    assert_eq!(offer["models"][0]["id"], "reader");
    let request = json!({"op":"send","project":project,"cwd":book,"expected_start":{},"text":"first"});
    send(&mut peer, request, "reader default");
    let launch = ask_lever(&mut peer, json!({"op":"launch-thread","project":project}));
    assert_eq!(launch["model"], "reader", "{launch}");
    assert!(launch.get("effort").is_none());
    let explicit =
        json!({"op":"send","project":project,"cwd":book,"expected_start":{},"model":"writer","text":"second"});
    send(&mut peer, explicit, "writer default");
}

#[test]
fn intersecting_delegation_limits_survive_a_project_harness_choice_and_disablement() {
    let dir = TempDir::new();
    let outer = dir.0.join("lever-home/Books");
    let book = outer.join("Book");
    fs::create_dir_all(&book).unwrap();
    let script = script(&dir.0);
    let path = dir.0.join("settings.json");
    let harness = |id: &str| json!({"id":id,"kind":"acp","name":id,"program":stub_bin(),"args":["--script",script]});
    let work = harness("work");
    let other = harness("other");
    fs::write(
        &path,
        serde_json::to_vec(&json!({"version":1,"instances":[other,work]})).unwrap(),
    )
    .unwrap();
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), path.to_str().unwrap().into()],
        &[],
    );
    let mut person = handshake(&lever.person);
    let project = open(&mut person, &book);
    let rules = json!([{"folder":outer,"allowed":["other"]},{"folder":book,"allowed":["work"]}]);
    let result = ask_lever(
        &mut person,
        json!({"op":"set-project-delegation","expected":[],"projects":rules}),
    );
    assert_eq!(result["reply"], "ok", "{result}");
    let start = json!({"instance":"work"});
    let saved = ask_lever(&mut person, change(&project, &json!({}), &start));
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    assert_eq!(
        ask_lever(&mut person, json!({"op":"models","cwd":book}))["instance"],
        "work"
    );
    let request = json!({"op":"send","project":project,"cwd":book,"text":"book"});
    let sent = ask_lever(&mut person, request.clone());
    let thread = sent["thread"].as_str().unwrap();
    turn_events(&mut person, thread, 1);
    assert_eq!(
        ask_lever(&mut person, json!({"op":"resume","thread":thread}))["instance"],
        "work"
    );
    for id in ["work", "other"] {
        let targets = ask_lever(
            &mut person,
            json!({"op":"delegate-targets","thread":thread,"instance":id}),
        );
        assert_eq!(targets["targets"][0]["status"], "project-restricted", "{targets}");
    }
    let mut disabled = work;
    disabled["enabled"] = json!(false);
    let updated = ask_lever(&mut person, json!({"op":"update-instance","instance":disabled}));
    assert_eq!(updated["reply"], "instance", "{updated}");
    let refused = ask_lever(&mut person, request.clone());
    assert_eq!(refused["code"], "instance-off", "{refused}");
    assert_eq!(
        ask_lever(&mut person, json!({"op":"list"}))["threads"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let mut explicit = request;
    explicit["instance"] = json!("other");
    let sent = ask_lever(&mut person, explicit);
    let thread = sent["thread"].as_str().unwrap();
    turn_events(&mut person, thread, 1);
    assert_eq!(
        ask_lever(&mut person, json!({"op":"resume","thread":thread}))["instance"],
        "other"
    );
    assert_eq!(
        ask_lever(&mut person, change(&project, &start, &json!({})))["reply"],
        "project-saved"
    );
    let rejected = ask_lever(&mut person, change(&project, &json!({}), &start));
    assert_eq!(rejected["code"], "instance-off", "{rejected}");
}
