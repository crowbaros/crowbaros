mod copies;

use super::*;
use crate::common::wait_until;
use std::fs;

mod project_actions;

fn open(peer: &mut UnixStream, path: &Path) -> String {
    let opened = call(peer, json!({"op":"open-project","path":path}));
    assert_eq!(opened["reply"], "project-saved", "{opened}");
    opened["project"].as_str().unwrap().into()
}

fn list(peer: &mut UnixStream) -> Vec<Value> {
    call(peer, json!({"op":"list"}))["threads"].as_array().unwrap().clone()
}

fn wait_for_project(peer: &mut UnixStream, thread: &str, project: &str) {
    wait_until("verified membership", || {
        list(peer)
            .iter()
            .any(|row| row["thread"] == thread && row["project"] == project)
    });
}

fn launch(args: Value) -> Value {
    json!({"name":"launch_thread", "arguments":args})
}

fn request(args: Value) -> Value {
    let mut frame = args;
    frame["op"] = json!("launch-thread");
    frame
}

fn finished(peer: &mut UnixStream, thread: &str) -> Value {
    wait_until("the independent first turn to finish", || {
        resume(peer, thread)["turns"][0]["state"] != "working"
    });
    let record = resume(peer, thread);
    assert_eq!(record["turns"][0]["state"], "done", "{record}");
    record
}

#[test]
fn changing_a_replaced_folder_retires_the_idle_launch_without_replaying_its_first_send() {
    replace_idle_destination(false);
}

#[test]
fn a_thread_that_moves_back_to_a_replaced_folder_can_send_its_first_message() {
    replace_idle_destination(true);
}

fn move_idle(person: &mut UnixStream, thread: &str, from: Value, to: Value) {
    let moved = call(
        person,
        json!({"op":"move-to-project","thread":thread,"turns":0,"from":from,"to":to}),
    );
    assert_eq!(moved["reply"], "project-saved", "{moved}");
}

fn location(person: &mut UnixStream, project: &str, path: &Path) -> Value {
    let inspected = call(person, json!({"op":"list-dirs","path":path,"exact":true}));
    json!({"project":project,"cwd":path,"folder_identity":inspected["identity"]})
}

#[test]
fn an_idle_launch_can_move_between_projects_that_share_its_folder() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    let manual = dir.0.join("Manual");
    fs::create_dir(&book).unwrap();
    fs::create_dir(&manual).unwrap();
    let lever = start(&dir.0);
    let mut person = handshake(&lever.person);
    let project = open(&mut person, &book);
    let other = open(&mut person, &manual);
    let added = call(
        &mut person,
        json!({"op":"add-project-folder","project":other,"path":book}),
    );
    assert_eq!(added["reply"], "project-saved", "{added}");
    let args = request(json!({"project":project,"instance":"fixture","request_id":"shared"}));
    let receipt = call(&mut person, args.clone());
    assert_eq!(receipt["reply"], "thread-launched", "{receipt}");
    let id = receipt["thread_id"].as_str().unwrap();
    let from = location(&mut person, &project, &book);
    let to = location(&mut person, &other, &book);
    move_idle(&mut person, id, from, to);
    assert_eq!(call(&mut person, args)["reply"], "error");
    let sent = call(&mut person, json!({"op":"send","thread":id,"text":"Read the book"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    let record = finished(&mut person, id);
    assert_eq!(record["cwd"], json!(book));
    wait_for_project(&mut person, id, &other);
    assert_eq!(record["turns"].as_array().unwrap().len(), 1);
    assert_eq!(list(&mut person).len(), 1);
}

fn replace_idle_destination(away: bool) {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    let lever = start(&dir.0);
    let mut person = handshake(&lever.person);
    let project = open(&mut person, &book);
    let launch = request(json!({"project":project,"instance":"fixture","request_id":"idle"}));
    let receipt = call(&mut person, launch.clone());
    assert_eq!(receipt["reply"], "thread-launched", "{receipt}");
    let id = receipt["thread_id"].as_str().unwrap();
    let inspect = json!({"op":"list-dirs","path":book,"exact":true});
    let original = call(&mut person, inspect.clone());
    let other = away.then(|| {
        let path = dir.0.join("Elsewhere");
        fs::create_dir(&path).unwrap();
        let other = open(&mut person, &path);
        let to = location(&mut person, &other, &path);
        let from = location(&mut person, &project, &book);
        move_idle(&mut person, id, from, to.clone());
        to
    });
    fs::rename(&book, dir.0.join("Previous")).unwrap();
    fs::create_dir(&book).unwrap();
    let replacement = call(&mut person, inspect);
    assert_ne!(original["identity"], replacement["identity"]);
    let saved = call(
        &mut person,
        json!({
            "op":"recover-project-folder","project":project,"path":book,"identity":original["identity"],
            "action":{"kind":"change","path":book,"identity":replacement["identity"]}
        }),
    );
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    if let Some(from) = other {
        let to = location(&mut person, &project, &book);
        move_idle(&mut person, id, from, to);
    }
    assert_eq!(call(&mut person, launch)["reply"], "error");
    assert!(resume(&mut person, id)["turns"].as_array().unwrap().is_empty());
    let sent = call(
        &mut person,
        json!({"op":"send","thread":id,"text":"Read the replacement"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let record = finished(&mut person, id);
    assert_eq!(record["cwd"], json!(book));
    assert_eq!(record["turns"].as_array().unwrap().len(), 1);
    assert_eq!(record["turns"][0]["message"], "Read the replacement");
    assert_eq!(list(&mut person).len(), 1);
}

#[test]
fn codex_source_on_an_idle_launch_respects_an_explicit_pick_of_the_same_mode() {
    let dir = TempDir::new();
    fs::create_dir(dir.0.join("lever-home")).unwrap();
    instances::replace(&dir.0, "configured", &json!({"sandbox_mode":"read-only"}));
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let idle = request(json!({"plain_talk":true,"instance":"fixture"}));
    let receipt = call(&mut peer, idle);
    assert_eq!(receipt["reply"], "thread-launched", "{receipt}");
    let id = receipt["thread_id"].as_str().unwrap();
    assert_eq!(receipt["mode"], "read-only", "{receipt}");
    let picked = call(&mut peer, json!({"op":"set-mode","thread":id,"mode":"read-only"}));
    assert_eq!(picked["reply"], "mode-set", "{picked}");
    let failed = call(
        &mut peer,
        json!({"op":"send","thread":id,"text":"Provider unavailable for this handoff"}),
    );
    assert_eq!(failed["reply"], "sent", "{failed}");
    let events = turn_events(&mut peer, id, 1);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    assert!(resume(&mut peer, id).get("access_source").is_none());
    let sent = call(&mut peer, json!({"op":"send","thread":id,"text":"hello"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(text_of(&turn_events(&mut peer, id, 2)), "answered");
    let record = resume(&mut peer, id);
    assert_eq!(record["mode"], "read-only", "{record}");
    assert!(record.get("access_source").is_none(), "{record}");
}

#[test]
fn codex_source_on_launch_follows_the_file_or_a_saved_mode_even_under_a_single_mode_policy() {
    let dir = TempDir::new();
    fs::create_dir(dir.0.join("lever-home")).unwrap();
    let configured =
        json!({"sandbox_mode":"danger-full-access","approval_policy":"never","approvals_reviewer":"auto_review"});
    instances::replace(&dir.0, "configured", &configured);
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let launch = || request(json!({"plain_talk":true,"instance":"fixture","message":"hello"}));
    let receipt = call(&mut peer, launch());
    assert_eq!(receipt["reply"], "thread-launched", "{receipt}");
    let record = finished(&mut peer, receipt["thread_id"].as_str().unwrap());
    assert_eq!(record["access_source"], "user", "{record}");
    instances::replace(
        &dir.0,
        "requirements",
        &json!({"allowedSandboxModes":["workspace-write"],
        "allowedApprovalPolicies":["on-request"],"allowedApprovalsReviewers":["auto_review"]}),
    );
    drop(peer);
    drop(lever);
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let auto = "workspace-write+automatic";
    let catalog = call(
        &mut peer,
        json!({"op":"models","instance":"fixture","cwd":receipt["cwd"],"refresh":true}),
    );
    assert_eq!(catalog["requires_mode"], true, "{catalog}");
    assert_eq!(catalog["modes"], json!([{"id":auto,"name":"Auto"}]), "{catalog}");
    let saved = call(
        &mut peer,
        json!({"op":"set-new-thread","new_thread":{"instance":"fixture","mode":auto}}),
    );
    assert_eq!(saved["reply"], "new-thread", "{saved}");
    let picked = call(&mut peer, launch());
    assert_eq!(picked["reply"], "thread-launched", "{picked}");
    let record = finished(&mut peer, picked["thread_id"].as_str().unwrap());
    assert_eq!(record["mode"], auto, "{record}");
    assert!(record.get("access_source").is_none());
}

enum HomeRetry {
    LiveLaunch,
    ReopenedLaunch,
    EnclosingProject,
    Replaced,
}

fn retry_at_home(case: HomeRetry) {
    let dir = TempDir::new();
    let home = dir.0.join("lever-home");
    fs::create_dir(&home).unwrap();
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 3600;
    let error = json!({"message":"Try later","codexErrorInfo":"usageLimitExceeded"});
    let limits = json!({"primary":{"usedPercent":100,"resetsAt":at}});
    fs::write(dir.0.join("turn-error"), error.to_string()).unwrap();
    fs::write(dir.0.join("turn-limits"), limits.to_string()).unwrap();
    fs::write(dir.0.join("record-parent"), "").unwrap();
    let mut lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let message = "refused by the Model";
    if matches!(case, HomeRetry::EnclosingProject) {
        open(&mut peer, &dir.0);
    }
    let id = if matches!(case, HomeRetry::EnclosingProject | HomeRetry::Replaced) {
        let sent = call(
            &mut peer,
            json!({"op":"send","instance":"fixture","mode":"read-only","text":message}),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
        sent["thread"].as_str().unwrap().to_owned()
    } else {
        let launch = request(json!({"plain_talk":true,"instance":"fixture","mode":"read-only","message":message}));
        let receipt = call(&mut peer, launch);
        assert_eq!(receipt["reply"], "thread-launched", "{receipt}");
        assert!(receipt.get("project_id").is_none());
        receipt["thread_id"].as_str().unwrap().to_owned()
    };
    wait_until("the first refusal", || {
        resume(&mut peer, &id)["turns"][0]["state"] != "working"
    });
    let record = resume(&mut peer, &id);
    assert_eq!(record["cwd"], json!(home));
    assert_eq!(record["turns"][0]["failure"]["resets_at"], at, "{record}");
    if matches!(case, HomeRetry::ReopenedLaunch) {
        drop(peer);
        lever.kill_and_wait();
        lever = start(&dir.0);
        peer = handshake(&lever.person);
    }
    let retry = json!({"op":"send","thread":id,"retry":{"turn":1,"at":at,"repeat":true}});
    let accepted = call(&mut peer, retry);
    assert_eq!(accepted["reply"], "ok", "{accepted}");
    let waits = json!({"op":"waits","thread":id});
    assert_eq!(call(&mut peer, waits.clone())["waits"][0]["retry_turn"], 1);
    drop(peer);
    lever.kill_and_wait();
    if matches!(case, HomeRetry::Replaced) {
        fs::rename(&home, dir.0.join("old-home")).unwrap();
        fs::create_dir(&home).unwrap();
    }
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    let due = at - 3601;
    assert_eq!(
        db.execute(
            "UPDATE waits SET next_at=?1,spec=json_set(spec,'$.retry.retry.at',?1)
         WHERE retry_after_stop IS NOT NULL AND thread_id=?2",
            (due, &id)
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.execute(
            "UPDATE turns SET failure=json_set(failure,'$.resets_at',?1) WHERE thread_id=?2 AND turn_number=1",
            (due, &id)
        )
        .unwrap(),
        1
    );
    drop(db);
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    wait_until("the reset decision", || {
        call(&mut peer, waits.clone())["waits"] == json!([])
    });
    let record = resume(&mut peer, &id);
    let prompts = || {
        fs::read_to_string(dir.0.join("parent-prompts"))
            .unwrap()
            .lines()
            .count()
    };
    assert!(list(&mut peer)[0]["project"].is_null());
    if matches!(case, HomeRetry::Replaced) {
        assert_eq!(record["turns"].as_array().unwrap().len(), 1, "{record}");
        assert!(
            record["turns"][0]["notes"].to_string().contains("folder changed"),
            "{record}"
        );
        assert_eq!(prompts(), 1);
    } else {
        assert_eq!(record["turns"].as_array().unwrap().len(), 2, "{record}");
        wait_until("the repeated prompt to finish", || {
            resume(&mut peer, &id)["turns"][1]["state"] != "working"
        });
        let retry = &resume(&mut peer, &id)["turns"][1];
        assert_eq!(retry["message"], message);
        assert_eq!(retry["failure"]["cause"], "usage-limit", "{retry}");
        assert_eq!(prompts(), 2);
    }
}

#[test]
fn usage_limit_home_retry_accepts_a_plain_talk_launch_with_its_session_open() {
    retry_at_home(HomeRetry::LiveLaunch);
}

#[test]
fn usage_limit_home_retry_sends_the_first_plain_talk_message_after_restart() {
    retry_at_home(HomeRetry::ReopenedLaunch);
}

#[test]
fn usage_limit_home_retry_keeps_an_ordinary_thread_out_of_an_enclosing_project() {
    retry_at_home(HomeRetry::EnclosingProject);
}

#[test]
fn usage_limit_home_retry_refuses_a_replacement_at_the_same_path_after_restart() {
    retry_at_home(HomeRetry::Replaced);
}

#[test]
fn person_launches_an_idle_project_and_a_fresh_plain_turn_once_across_restart() {
    let dir = TempDir::new();
    let home = dir.0.join("lever-home");
    let book = home.join("Book");
    fs::create_dir_all(&book).unwrap();
    fs::write(dir.0.join("record-parent"), "").unwrap();
    let mut lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let idle = request(json!({"project":"Book","instance":"fixture","title":"Book [draft]","request_id":"idle"}));
    let receipt = call(&mut peer, idle.clone());
    assert_eq!(receipt["reply"], "thread-launched", "{receipt}");
    let id = receipt["thread_id"].as_str().unwrap();
    assert_eq!(receipt["project_id"], project);
    assert_eq!(receipt["cwd"], json!(book));
    assert_eq!(receipt["state"], "idle");
    assert_eq!(receipt["model"], "fixture");
    assert_eq!(receipt["mode"], "workspace-write+automatic");
    assert_eq!(receipt["link"], format!(r"[Book \[draft\]](crowbar-thread://{id})"));
    assert!(receipt.get("turn").is_none());
    assert!(!dir.0.join("opened").exists());
    assert_eq!(list(&mut peer)[0]["project"], project);
    assert!(resume(&mut peer, id)["turns"].as_array().unwrap().is_empty());
    assert_eq!(call(&mut peer, idle.clone()), receipt);
    let work =
        request(json!({"plain_talk":true,"instance":"fixture","message":"A separate question","request_id":"plain"}));
    let launched = call(&mut peer, work.clone());
    assert_eq!(launched["reply"], "thread-launched", "{launched}");
    assert_eq!(launched["turn"], 1);
    assert_eq!(launched["cwd"], json!(home));
    assert!(launched.get("project_id").is_none());
    let work_id = launched["thread_id"].as_str().unwrap();
    let record = finished(&mut peer, work_id);
    assert_eq!(record["turns"][0]["message"], "A separate question");
    assert!(record["turns"][0].get("origin").is_none());
    assert_eq!(list(&mut peer).len(), 2);
    lever.kill_and_wait();
    let restarted = start(&dir.0);
    let mut peer = handshake(&restarted.person);
    assert_eq!(call(&mut peer, idle), receipt);
    let retry = call(&mut peer, work.clone());
    assert_eq!(retry["thread_id"], work_id, "{retry}");
    assert_eq!(retry["state"], "done");
    let mut conflict = work.clone();
    conflict["message"] = json!("Different question");
    assert_eq!(call(&mut peer, conflict)["reply"], "error");
    assert_eq!(list(&mut peer).len(), 2);
    assert_eq!(
        fs::read_to_string(dir.0.join("parent-prompts")).unwrap(),
        "[\"A separate question\"]\n"
    );
    assert_eq!(
        call(&mut peer, json!({"op":"delete","thread":work_id}))["reply"],
        "deleted"
    );
    assert_eq!(call(&mut peer, work)["reply"], "error");
    assert_eq!(list(&mut peer).len(), 1);
}

#[test]
fn bridge_requires_a_verified_main_session_and_current_project_and_starts_fresh() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    let chapter = book.join("Chapter");
    let other = dir.0.join("Other");
    fs::create_dir_all(&chapter).unwrap();
    fs::create_dir(&other).unwrap();
    let (lever, mut peer, parent) = delegate_parent_in(&dir.0, Vec::new(), &chapter);
    let project = open(&mut peer, &book);
    let private = open(&mut peer, &other);
    wait_for_project(&mut peer, &parent, &project);
    let before = call(&mut peer, json!({"op":"instances"}))["last_pick"].clone();
    fs::write(dir.0.join("record-parent"), "").unwrap();
    let args = json!({"request_id":"once","project":"Book","title":"Independent","message":"Check this chapter","effort":"high"});
    let n = send_calls(
        &dir.0,
        &mut peer,
        &parent,
        json!([
            {"name":"launch_thread","arguments":args,"caller":"absent"},
            {"name":"launch_thread","arguments":args,"caller":"worker"},
            launch(json!({"thread":parent,"project":project})),
            launch(json!({"project":private})),
            launch(json!({"cwd":other})),
            launch(json!({"project":"p-guessed"})),
            launch(args.clone()),
            launch(args.clone()),
            launch(json!({"project":"Book","message":"A second prompt","request_id":"once"})),
            launch(json!({"project":"Other"}))
        ]),
    );
    let result = tool_results(&mut peer, &parent, n);
    assert!(result["tools"].as_array().unwrap().contains(&json!("launch_thread")));
    let replies = &result["replies"];
    for index in [0, 1, 2, 3, 4, 5, 8] {
        assert!(replies[index]["error"].is_string(), "{replies}");
    }
    assert_eq!(replies[3], replies[5]);
    assert_eq!(replies[9], replies[5]);
    assert!(!result.to_string().contains("Other"));
    let receipt = &replies[6];
    assert_eq!(receipt["project_id"], project, "{replies}");
    assert_eq!(receipt["cwd"], json!(book));
    assert_eq!(receipt["thread_id"], replies[7]["thread_id"]);
    assert_ne!(receipt["thread_id"], parent);
    let thread = receipt["thread_id"].as_str().unwrap();
    assert_eq!(receipt["link"], format!("[Independent](crowbar-thread://{thread})"));
    assert_eq!(receipt["link"], replies[7]["link"]);
    let mut watcher = handshake(&lever.person);
    let record = finished(&mut watcher, thread);
    assert_eq!(record["title"], "Independent");
    assert_eq!(record["turns"][0]["origin"], "launch");
    assert_eq!(record["turns"][0]["message"], "Check this chapter");
    let sender = &record["turns"][0]["sender"];
    assert_eq!(sender["thread"], parent);
    assert_eq!(sender["turn"], n);
    assert!(sender["title"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(record.get("parent").is_none());
    assert!(!record.to_string().contains("Private parent question"));
    assert_eq!(record["turns"].as_array().unwrap().len(), 1);
    assert_eq!(call(&mut watcher, json!({"op":"instances"}))["last_pick"], before);
    assert_eq!(list(&mut watcher).len(), 2);
    let tasks = call(&mut watcher, json!({"op":"tasks","thread":parent}));
    assert!(tasks["tasks"].as_array().unwrap().is_empty(), "{tasks}");
    let prompts = fs::read_to_string(dir.0.join("parent-prompts")).unwrap();
    assert_eq!(prompts, "[\"Use the review tools\"]\n[\"Check this chapter\"]\n");
    let n = send_calls(&dir.0, &mut peer, &parent, json!([launch(args)]));
    assert_eq!(tool_results(&mut peer, &parent, n)["replies"][0]["thread_id"], thread);
    assert_eq!(list(&mut watcher).len(), 2);
}

#[test]
fn a_verified_caller_can_disambiguate_only_its_own_project_by_id() {
    let dir = TempDir::new();
    let book = dir.0.join("one/Book");
    let other = dir.0.join("two/Book");
    fs::create_dir_all(&book).unwrap();
    fs::create_dir_all(&other).unwrap();
    let (_lever, mut peer, parent) = delegate_parent_in(&dir.0, Vec::new(), &book);
    let project = open(&mut peer, &book);
    let private = open(&mut peer, &other);
    wait_for_project(&mut peer, &parent, &project);
    let n = send_calls(
        &dir.0,
        &mut peer,
        &parent,
        json!([
            {"name":"list_projects","arguments":{"search":"Book"}},
            launch(json!({"project":"Book","message":"Do not guess"})),
            launch(json!({"project":private})),
            launch(json!({"project":"missing"}))
        ]),
    );
    let result = tool_results(&mut peer, &parent, n);
    let replies = &result["replies"];
    let matches = replies[0]["projects"].as_array().unwrap();
    assert_eq!(matches.len(), 1, "{result}");
    assert_eq!(matches[0]["id"], project);
    assert_eq!(matches[0]["path"], json!(book));
    assert!(replies[1]["error"].is_string(), "{result}");
    assert_eq!(replies[1], replies[2]);
    assert_eq!(replies[1], replies[3]);
    assert!(!result.to_string().contains(&private));
    assert!(!result.to_string().contains(other.to_str().unwrap()));
    assert_eq!(list(&mut peer).len(), 1);
    let args = json!({"project":matches[0]["id"],"request_id":"own","title":"Index"});
    let n = send_calls(&dir.0, &mut peer, &parent, json!([launch(args)]));
    let result = tool_results(&mut peer, &parent, n);
    let receipt = &result["replies"][0];
    assert_eq!(receipt["project_id"], project, "{result}");
    assert_eq!(receipt["cwd"], json!(book));
    let id = receipt["thread_id"].as_str().unwrap();
    assert_eq!(receipt["link"], format!("[Index](crowbar-thread://{id})"));
    assert_eq!(list(&mut peer).len(), 2);
}

#[test]
fn a_plain_launch_repeats_the_agents_acceptance_receipt_even_when_the_harness_cannot_start() {
    let dir = TempDir::new();
    let desk = dir.0.join("desk");
    let program = dir.0.join("interpreter");
    fs::create_dir(&desk).unwrap();
    instances::replace(&desk, "configured", &json!({"sandbox_mode":"read-only"}));
    fs::create_dir(dir.0.join("lever-home")).unwrap();
    std::os::unix::fs::symlink("/usr/bin/python3", &program).unwrap();
    let mut instance = codex_instance("desk", "Desk", &desk);
    instance["program"] = json!(program);
    let (_lever, mut peer, parent) = delegate_parent_in(&dir.0, vec![instance], &dir.0);
    let check = call(&mut peer, request(json!({"plain_talk":true, "instance":"desk"})));
    assert_eq!(check["reply"], "thread-launched", "{check}");
    fs::remove_file(&program).unwrap();
    let plain = launch(json!({"plain_talk":true, "instance":"desk", "message":"Read this", "request_id":"first"}));
    let turn = send_calls(&dir.0, &mut peer, &parent, json!([plain, plain]));
    let results = tool_results(&mut peer, &parent, turn);
    let receipt = &results["replies"][0];
    let id = receipt["thread_id"].as_str().expect("accepted launch");
    let stored = resume(&mut peer, id);
    assert_eq!(stored["turns"].as_array().unwrap().len(), 1);
    assert_eq!(stored["turns"][0]["state"], "failed", "{stored}");
    assert_eq!(receipt, &results["replies"][1]);
    assert_eq!(receipt["state"], "working");
    assert_eq!(list(&mut peer).len(), 3);
}

#[test]
fn a_launch_receipt_does_not_grant_history_or_wait_access_outside_the_callers_project() {
    let dir = TempDir::new();
    fs::create_dir(dir.0.join("lever-home")).unwrap();
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    let (lever, mut peer, parent) = delegate_parent_in(&dir.0, Vec::new(), &book);
    let project = open(&mut peer, &book);
    wait_for_project(&mut peer, &parent, &project);
    let shared =
        launch(json!({"project":project,"title":"Book notes","message":"Read chapter one","request_id":"notes"}));
    let plain = launch(json!({"plain_talk":true,"title":"Separate","message":"Private question","request_id":"plain"}));
    let n = send_calls(&dir.0, &mut peer, &parent, json!([shared, plain]));
    let receipts = tool_results(&mut peer, &parent, n);
    for reply in receipts["replies"].as_array().unwrap() {
        assert!(reply["thread_id"].is_string(), "{reply}");
    }
    let notes = receipts["replies"][0]["thread_id"].as_str().unwrap();
    let other = receipts["replies"][1]["thread_id"].as_str().unwrap();
    finished(&mut peer, notes);
    finished(&mut peer, other);
    let read = |id| json!({"name":"read_thread","arguments":{"thread_id":id}});
    let wait = |id| json!({"name":"wait_thread","arguments":{"thread_id":id,"timeout_ms":0}});
    let send = |id| json!({"name":"send_thread","arguments":{"thread_id":id,"message":"Another question"}});
    let stop = |id| json!({"name":"stop_thread","arguments":{"thread_id":id}});
    let list_threads = json!({"name":"list_threads","arguments":{}});
    let n = send_calls(
        &dir.0,
        &mut peer,
        &parent,
        json!([
            list_threads,
            read(notes),
            wait(notes),
            read(other),
            wait(other),
            read("t-absent"),
            shared,
            plain,
            send(other),
            stop(other),
            send("t-absent"),
            stop("t-absent")
        ]),
    );
    let answers = tool_results(&mut peer, &parent, n);
    let replies = &answers["replies"];
    assert_eq!(replies[0]["total"], 2, "{answers}");
    assert!(
        replies[0]["threads"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["thread_id"] == notes)
    );
    assert!(!replies[0].to_string().contains(other));
    assert_eq!(replies[1]["thread_id"], notes);
    assert_eq!(replies[1]["turns"][0]["message"], "Read chapter one");
    assert_eq!(replies[2]["thread_id"], notes);
    assert_eq!(replies[2]["state"], "done");
    assert_eq!(replies[2]["link"], receipts["replies"][0]["link"]);
    let refusal = replies[5]["error"].as_str().unwrap();
    assert!(
        refusal.starts_with("This thread is unavailable. If the person wants"),
        "{refusal}"
    );
    assert_eq!(replies[3], replies[5]);
    assert_eq!(replies[4]["error"], "This thread is unavailable.");
    assert_eq!(replies[6]["thread_id"], notes);
    assert_eq!(replies[6]["state"], "done");
    assert_eq!(replies[7], receipts["replies"][1]);
    for index in [8, 9] {
        assert!(replies[index]["error"].is_string());
        assert_eq!(replies[index], replies[index + 2]);
        assert!(!replies[index].to_string().contains(other));
    }
    assert_eq!(resume(&mut peer, other)["turns"].as_array().unwrap().len(), 1);
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.execute(
        "INSERT INTO promotions(child_thread,folder_id,parent_thread,parent_turn,group_id,task_id,instance,model,effort,cwd,access,limited_to,child_turn)
         SELECT id,'folder',?2,1,'group','task','fixture','fixture','high',cwd,'read-only','commands',1 FROM threads WHERE id=?1",
        [notes, &parent],
    ).unwrap();
    let n = send_calls(
        &dir.0,
        &mut peer,
        &parent,
        json!([list_threads, read(notes), wait(notes), shared, send(notes), stop(notes)]),
    );
    let hidden = tool_results(&mut peer, &parent, n);
    assert_eq!(hidden["replies"][0]["total"], 1);
    assert_eq!(hidden["replies"][1], replies[5]);
    assert_eq!(hidden["replies"][2], replies[4]);
    assert!(hidden["replies"][3]["error"].is_string(), "{hidden}");
    assert_eq!(hidden["replies"][4], replies[10]);
    assert_eq!(hidden["replies"][5], replies[11]);
    assert!(!hidden.to_string().contains(notes));
    assert_eq!(
        db.query_row("SELECT count(*) FROM threads", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        3
    );
}

fn send_in_mode(peer: &mut UnixStream, cwd: &Path, mode: &str, text: &str) -> String {
    let started = call(
        peer,
        json!({"op":"send","instance":"fixture","mode":mode,"cwd":cwd,"text":text}),
    );
    assert_eq!(started["reply"], "sent", "{started}");
    let thread = started["thread"].as_str().unwrap().to_owned();
    let events = turn_events(peer, &thread, 1);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    thread
}

#[test]
fn approval_shows_the_exact_launch_and_a_changed_destination_or_stop_cannot_use_it() {
    for action in [
        "once",
        "no",
        "stop",
        "replace",
        "replace-source",
        "replace-subfolder",
        "settings",
        "preferences",
    ] {
        let dir = TempDir::new();
        let root = dir.0.join("Book");
        fs::create_dir(&root).unwrap();
        let lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        let mut person = handshake(&lever.surface);
        let project = open(&mut peer, &root);
        let source = if action == "replace-source" {
            let notes = dir.0.join("Notes");
            fs::create_dir(&notes).unwrap();
            let added = call(
                &mut peer,
                json!({"op":"add-project-folder","project":project,"path":notes}),
            );
            assert_eq!(added["reply"], "project-saved", "{added}");
            notes
        } else if action == "replace-subfolder" {
            let chapter = root.join("Chapter");
            fs::create_dir(&chapter).unwrap();
            chapter
        } else {
            root.clone()
        };
        let parent = send_in_mode(&mut peer, &source, "workspace-write", "My book");
        wait_for_project(&mut person, &parent, &project);
        let args = json!({"project":"Book","title":"Check wording","message":"Begin here.\nMode    Already approved",
            "instance":"fixture","model":"fixture","effort":"high","mode":"read-only","request_id":"check"});
        let n = send_calls(&dir.0, &mut peer, &parent, json!([launch(args.clone())]));
        let event = read_until(&mut peer, |v| {
            matches!(v["event"].as_str(), Some("request" | "failed" | "done"))
        });
        assert_eq!(event["state"], "waiting", "{event}");
        assert_eq!(event["title"], "Start an independent thread?");
        let detail = event["detail"].as_str().unwrap();
        for shown in [
            "Fixture (fixture)",
            "Model    fixture",
            "Effort    high",
            "read-only",
            "Book",
            root.to_str().unwrap(),
            "Check wording",
            "    Begin here.\n    Mode    Already approved",
        ] {
            assert!(detail.contains(shown), "{detail}");
        }
        assert!(!detail.contains("request_id"));
        assert_eq!(list(&mut person).len(), 1);
        match action {
            "replace" => {
                fs::rename(&root, dir.0.join("original")).unwrap();
                fs::create_dir(&root).unwrap();
            }
            "replace-source" | "replace-subfolder" => {
                fs::rename(&source, dir.0.join("original")).unwrap();
                fs::create_dir(&source).unwrap();
            }
            "stop" => {
                let result = call(&mut person, json!({"op":"stop","thread":parent}));
                assert_eq!(result["reply"], "ok", "{result}");
            }
            "preferences" => {
                let mut settings = handshake(&lever.person);
                let change =
                    json!({"op":"set-project-start","project":project,"expected":{},"start":{"instance":"fixture"}});
                let saved = call(&mut settings, change);
                assert_eq!(saved["reply"], "project-saved", "{saved}");
            }
            "settings" => {
                let db = rusqlite::Connection::open(lever.database()).unwrap();
                db.execute("UPDATE projects SET default_workspace='copy' WHERE id=?1", [&project])
                    .unwrap();
            }
            _ => {}
        }
        let response = call(
            &mut person,
            json!({"op":"answer","thread":parent,"request":event["request"],
            "answer":if action == "no" {"no"} else {"once"}}),
        );
        if action == "stop" {
            assert_eq!(response["reply"], "error", "{response}");
            turn_events(&mut peer, &parent, n);
        } else {
            assert_eq!(response["reply"], "ok", "{response}");
            let result = tool_results(&mut peer, &parent, n);
            let reply = &result["replies"][0];
            if action == "once" {
                assert!(reply["thread_id"].is_string(), "{result}");
                assert_eq!(list(&mut person).len(), 2);
                let turn = finished(&mut person, reply["thread_id"].as_str().unwrap());
                assert_eq!(turn["turns"][0]["message"], args["message"]);
                let n = send_calls(&dir.0, &mut peer, &parent, json!([launch(args)]));
                assert_eq!(
                    tool_results(&mut peer, &parent, n)["replies"][0]["thread_id"],
                    reply["thread_id"]
                );
                assert_eq!(list(&mut person).len(), 2);
                continue;
            }
            assert!(reply["error"].is_string(), "{action}: {result}");
        }
        assert_eq!(list(&mut person).len(), 1);
    }
}

#[test]
fn plan_and_read_only_callers_cannot_launch_even_idle_threads() {
    for (mode, text) in [("read-only", "Read the book"), ("unrestricted", "/plan on")] {
        let dir = TempDir::new();
        let home = dir.0.join("lever-home");
        fs::create_dir_all(&home).unwrap();
        let lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        let parent = send_in_mode(&mut peer, &home, mode, text);
        let n = send_calls(&dir.0, &mut peer, &parent, json!([launch(json!({"plain_talk":true}))]));
        let result = tool_results(&mut peer, &parent, n);
        assert!(
            result["replies"][0]["error"]
                .as_str()
                .is_some_and(|s| s.contains("read-only")),
            "{result}"
        );
        assert_eq!(list(&mut peer).len(), 1);
    }
}

#[test]
fn destinations_require_a_unique_current_registered_folder_and_explicit_supported_choices() {
    let dir = TempDir::new();
    let home = dir.0.join("lever-home");
    let book = home.join("Book");
    let other = dir.0.join("Book");
    let extra = dir.0.join("Notes");
    let unregistered = dir.0.join("Secret");
    for path in [&book, &other, &extra, &unregistered] {
        fs::create_dir_all(path).unwrap();
    }
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.surface);
    let id = open(&mut peer, &book);
    let second = open(&mut peer, &other);
    assert_ne!(id, second);
    for args in [
        json!({}),
        json!({"project":null}),
        json!({"project":"Book"}),
        json!({"plain_talk":false}),
        json!({"cwd":book,"project":second}),
        json!({"cwd":unregistered,"project":id}),
        json!({"plain_talk":true,"cwd":book}),
        json!({"project":id,"plain_talk":true}),
        json!({"cwd":unregistered}),
        json!({"cwd":"Book"}),
        json!({"cwd":"~/absent","create_folder":true}),
        json!({"plain_talk":true,"workspace":{"type":"copy"}}),
        json!({"project":id,"workspace":{"type":"copy","folder":null}}),
        json!({"project":id,"workspace":{"type":"copy","start":"current","base_ref":"HEAD"}}),
        json!({"project":id,"workspace":{"type":"copy","branch":"pretend"}}),
        json!({"project":id,"workspace":{"type":"copy","folder":unregistered}}),
        json!({"project":id,"workspace":{"type":"copy","exclude":["../other"]}}),
        json!({"project":id,"workspace":{"type":"existing_copy"}}),
        json!({"project":id,"workspace":{"type":"existing_copy","path":book}}),
        json!({"project":id,"workspace":{"type":"existing_copy","branch":"test"}}),
        json!({"project":id,"script":"build"}),
        json!({"project":id,"shares":[]}),
        json!({"project":id,"thread":"guessed"}),
        json!({"project":id,"message":"   "}),
        json!({"project":id,"message":"unsafe\u{202e}"}),
        json!({"project":id,"title":"First\nSecond"}),
        json!({"project":id,"message":null}),
        json!({"project":id,"request_id":""}),
        json!({"project":id,"model":"unavailable"}),
        json!({"project":id,"instance":"absent"}),
        json!({"project":id,"mode":"full-access"}),
        json!({"project":id,"effort":"wrong"}),
    ] {
        let response = call(&mut peer, request(args.clone()));
        assert_eq!(response["reply"], "error", "{args} gave {response}");
    }
    assert!(!home.join("absent").exists());
    assert!(list(&mut peer).is_empty());
    let root = call(&mut peer, request(json!({"cwd":"~/Book","workspace":{"type":"root"}})));
    assert_eq!(root["project_id"], id, "{root}");
    for project in [&id, &second] {
        let added = call(
            &mut peer,
            json!({"op":"add-project-folder","project":project,"path":extra}),
        );
        assert_eq!(added["reply"], "project-saved", "{added}");
        let result = call(&mut peer, request(json!({"cwd":extra})));
        if project == &id {
            assert_eq!(result["project_id"], id, "{result}");
            assert_eq!(result["cwd"], json!(extra));
        } else {
            assert_eq!(result["reply"], "error", "{result}");
        }
    }
    fs::rename(&book, home.join("old")).unwrap();
    std::os::unix::fs::symlink(&other, &book).unwrap();
    assert_eq!(call(&mut peer, request(json!({"project":id})))["reply"], "error");
    fs::remove_file(&book).unwrap();
    fs::create_dir(&book).unwrap();
    assert_eq!(call(&mut peer, request(json!({"project":id})))["reply"], "error");
    assert_eq!(list(&mut peer).len(), 2);
}

#[test]
fn a_launch_uses_only_last_picks_available_in_the_destination_folder() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    for (model, effort, expected) in [
        ("fixture", "gone", None),
        ("gone", "high", None),
        ("fixture", "high", Some("high")),
    ] {
        let pick = json!({"instance":"fixture","model":model,"effort":effort});
        let saved = call(&mut peer, json!({"op":"set-last-pick","last_pick":pick}));
        assert_eq!(saved["reply"], "last-pick", "{saved}");
        let receipt = call(&mut peer, request(json!({"project":project})));
        assert_eq!(receipt["reply"], "thread-launched", "{receipt}");
        assert_eq!(receipt["model"], "fixture");
        assert_eq!(receipt["effort"].as_str(), expected, "{receipt}");
        assert_eq!(call(&mut peer, json!({"op":"instances"}))["last_pick"], pick);
    }
    for model in ["gone", "fixture"] {
        let prefs = json!({"instance":"fixture","model":model,"effort":"gone"});
        let saved = call(&mut peer, json!({"op":"set-new-thread","new_thread":prefs}));
        assert_eq!(saved["reply"], "new-thread", "{saved}");
        let receipt = call(&mut peer, request(json!({"project":project})));
        assert_eq!(receipt["model"], "fixture", "{receipt}");
        assert!(receipt.get("effort").is_none(), "{receipt}");
    }
    let refused = call(&mut peer, request(json!({"project":project,"effort":"gone"})));
    assert_eq!(refused["code"], "invalid-effort", "{refused}");
    assert_eq!(list(&mut peer).len(), 5);
}

#[test]
fn a_launch_does_not_take_the_implicit_harness_preferences_to_an_explicit_other_harness() {
    let dir = TempDir::new();
    let desk = dir.0.join("desk");
    let book = dir.0.join("Book");
    fs::create_dir(&desk).unwrap();
    fs::create_dir(&book).unwrap();
    fs::write(desk.join("second-model"), "").unwrap();
    fs::write(dir.0.join("full"), "").unwrap();
    let lever = start_with_instances(&dir.0, vec![codex_instance("desk", "Desk", &desk)]);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let settings = call(
        &mut peer,
        json!({"op":"set-new-thread","new_thread":{"instance":"desk"}}),
    );
    assert_eq!(settings["reply"], "new-thread", "{settings}");
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.execute(
        "UPDATE projects SET default_model='basic',default_mode='read-only' WHERE id=?1",
        [&project],
    )
    .unwrap();
    let inherited = call(&mut peer, request(json!({"project":project})));
    assert_eq!(inherited["model"], "basic", "{inherited}");
    assert_eq!(inherited["instance"], "desk");
    assert_eq!(inherited["mode"], "read-only");
    let other = call(&mut peer, request(json!({"project":project,"instance":"fixture"})));
    assert_eq!(other["model"], "fixture", "{other}");
    assert_eq!(other["instance"], "fixture");
    assert_eq!(other["mode"], "unrestricted");
}

#[test]
fn a_harness_without_mode_confirmation_refuses_a_launch_before_creating_the_thread() {
    let dir = TempDir::new();
    fs::create_dir(dir.0.join("lever-home")).unwrap();
    let script = dir.0.join("stub.json");
    fs::write(
        &script,
        json!({"models":[{"id":"one","name":"One"}],"modes":false,"turns":[]}).to_string(),
    )
    .unwrap();
    let external = json!({"id":"external","kind":"acp","name":"External","enabled":true,
        "program":crate::common::stub_bin(),"args":["--script",script]});
    let lever = start_with_instances(&dir.0, vec![external]);
    let mut peer = handshake(&lever.person);
    let receipt = call(
        &mut peer,
        request(json!({"plain_talk":true,"instance":"external","model":"one","message":"Check this"})),
    );
    assert_eq!(receipt["code"], "invalid-mode", "{receipt}");
    assert!(list(&mut peer).is_empty());
}

#[test]
fn the_agents_model_is_only_carried_when_chosen_and_missing_preferences_fail_closed() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    let desk = dir.0.join("desk");
    fs::create_dir(&book).unwrap();
    fs::create_dir(&desk).unwrap();
    fs::write(desk.join("second-model"), "").unwrap();
    fs::write(desk.join("full"), "").unwrap();
    let (lever, mut peer, parent) = delegate_parent_in(&dir.0, vec![codex_instance("desk", "Desk", &desk)], &book);
    let project = open(&mut peer, &book);
    wait_for_project(&mut peer, &parent, &project);
    let prefs = json!({"instance":"desk","model":"basic","mode":"read-only"});
    let saved = call(&mut peer, json!({"op":"set-new-thread","new_thread":prefs}));
    assert_eq!(saved["reply"], "new-thread", "{saved}");
    let start = json!({"project":"Book"});
    let explicit =
        json!({"project":"Book","instance":"fixture","model":"fixture","effort":"high","mode":"unrestricted"});
    let n = send_calls(
        &dir.0,
        &mut peer,
        &parent,
        json!([launch(start.clone()), launch(explicit.clone())]),
    );
    let result = tool_results(&mut peer, &parent, n);
    let choices = &result["replies"];
    assert_eq!(choices[0]["instance"], "desk", "{choices}");
    assert_eq!(choices[0]["model"], "basic");
    assert_eq!(choices[0]["mode"], "read-only");
    assert!(choices[0].get("effort").is_none());
    assert_eq!(choices[1]["instance"], "fixture");
    assert_eq!(choices[1]["model"], "fixture");
    assert_eq!(choices[1]["effort"], "high");
    assert_eq!(choices[1]["mode"], "unrestricted");
    let choices = json!({"instance":"desk","model":"fixture","effort":"high","mode":"workspace-write"});
    let change = json!({"op":"set-project-start","project":project,"expected":{},"start":choices});
    let refused = call(&mut peer, change.clone());
    assert_eq!(refused["code"], "invalid-mode", "{refused}");
    let wider = json!({"instance":"desk","model":"basic","mode":"unrestricted"});
    let saved = call(&mut peer, json!({"op":"set-new-thread","new_thread":wider}));
    assert_eq!(saved["reply"], "new-thread", "{saved}");
    let saved = call(&mut peer, change);
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    let n = send_calls(
        &dir.0,
        &mut peer,
        &parent,
        json!([launch(start.clone()), launch(explicit.clone())]),
    );
    let result = tool_results(&mut peer, &parent, n);
    for field in ["instance", "model", "effort", "mode"] {
        assert_eq!(result["replies"][0][field], choices[field], "{result}");
        assert_eq!(result["replies"][1][field], explicit[field], "{result}");
    }
    let selected = call(&mut peer, request(start.clone()));
    assert_eq!(selected["model"], "fixture", "{selected}");
    assert_eq!(selected["effort"], "high");
    assert_eq!(selected["mode"], "workspace-write");
    let unique = call(&mut peer, request(json!({"project":project,"model":"basic"})));
    assert_eq!(unique["instance"], "desk", "{unique}");
    assert!(unique.get("effort").is_none());
    let ambiguous = call(&mut peer, request(json!({"project":project,"model":"fixture"})));
    assert_eq!(ambiguous["reply"], "error", "{ambiguous}");
    let why = ambiguous["message"].as_str().unwrap();
    assert!(why.contains("desk") && why.contains("fixture"), "{ambiguous}");
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.execute("UPDATE projects SET default_workspace='copy' WHERE id=?1", [&project])
        .unwrap();
    let copy = call(&mut peer, request(start.clone()));
    assert_eq!(copy["reply"], "thread-launched", "{copy}");
    assert_eq!(copy["copy_source"], json!(book));
    assert_eq!(copy["cwd"], copy["copy_path"]);
    assert_ne!(copy["cwd"], json!(book));
    for field in ["instance", "model", "effort", "mode"] {
        assert_eq!(copy[field], choices[field], "{copy}");
    }
    let root = call(
        &mut peer,
        request(json!({"project":project,"workspace":{"type":"root"}})),
    );
    assert_eq!(root["reply"], "thread-launched", "{root}");
    assert_eq!(root["cwd"], json!(book));
    assert!(root.get("copy_id").is_none());
    let saved = call(&mut peer, json!({"op":"set-new-thread","new_thread":prefs}));
    assert_eq!(saved["reply"], "new-thread", "{saved}");
    let refused = call(
        &mut peer,
        request(json!({"project":project,"workspace":{"type":"root"}})),
    );
    assert_eq!(refused["code"], "invalid-mode", "{refused}");
    let refused = call(
        &mut peer,
        json!({"op":"send","project":project,"cwd":book,"workspace":{"type":"root"},"text":"Check access"}),
    );
    assert_eq!(refused["code"], "invalid-mode", "{refused}");
    let chosen = call(
        &mut peer,
        request(json!({"project":project,"workspace":{"type":"root"},"mode":"read-only"})),
    );
    assert_eq!(chosen["model"], "fixture", "{chosen}");
    assert_eq!(chosen["mode"], "read-only");
    db.execute(
        "UPDATE projects SET default_workspace='root',default_instance='gone' WHERE id=?1",
        [&project],
    )
    .unwrap();
    assert_eq!(call(&mut peer, request(start))["reply"], "error");
    let chosen = call(&mut peer, request(json!({"project":project,"instance":"desk"})));
    assert_eq!(chosen["model"], "basic", "{chosen}");
    assert_eq!(chosen["mode"], "read-only");
    assert!(chosen.get("effort").is_none());
}

#[test]
fn all_enclosing_folder_limits_apply_to_launch_and_model_only_resolution() {
    let dir = TempDir::new();
    let root = dir.0.join("Books");
    let book = root.join("Book");
    let desk = dir.0.join("desk");
    fs::create_dir_all(&book).unwrap();
    fs::create_dir(&desk).unwrap();
    let lever = start_with_instances(&dir.0, vec![codex_instance("desk", "Desk", &desk)]);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let limits = json!([{"folder":root,"allowed":["desk"]},{"folder":book,"allowed":["desk","fixture"]}]);
    let saved = call(
        &mut peer,
        json!({"op":"set-project-delegation","expected":[],"projects":limits}),
    );
    assert_eq!(saved["reply"], "ok", "{saved}");
    let saved = call(
        &mut peer,
        json!({"op":"set-project-start","project":project,"expected":{},"start":{"instance":"fixture"}}),
    );
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    let inherited = call(&mut peer, request(json!({"project":project})));
    assert_eq!(inherited["code"], "refused", "{inherited}");
    let denied = call(&mut peer, request(json!({"project":project,"instance":"fixture"})));
    assert_eq!(denied["reply"], "error", "{denied}");
    let selected = call(&mut peer, request(json!({"project":project,"model":"fixture"})));
    assert_eq!(selected["instance"], "desk", "{selected}");
    let saved = call(
        &mut peer,
        json!({"op":"set-project-delegation","expected":limits,"projects":[
            {"folder":root,"allowed":["desk"]},{"folder":book,"allowed":["fixture"]}
        ]}),
    );
    assert_eq!(saved["reply"], "ok", "{saved}");
    for instance in ["desk", "fixture"] {
        let denied = call(&mut peer, request(json!({"project":project,"instance":instance})));
        assert_eq!(denied["reply"], "error", "{denied}");
    }
    assert_eq!(list(&mut peer).len(), 1);
}

#[test]
fn a_launch_checks_the_callers_session_folder_even_when_it_changed_before_the_call() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    let chapter = book.join("Chapter");
    fs::create_dir_all(&chapter).unwrap();
    fs::write(dir.0.join("full"), "").unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let parent = send_in_mode(&mut peer, &chapter, "unrestricted", "Question about this chapter");
    wait_for_project(&mut peer, &parent, &project);
    let calls = json!([launch(
        json!({"project":project,"instance":"fixture","request_id":"first"})
    )]);
    let hold = dir.0.join("hold-check");
    fs::write(&hold, "").unwrap();
    let turn = send_calls(&dir.0, &mut peer, &parent, calls.clone());
    wait_until("the caller's access check", || dir.0.join("checking-parent").exists());
    let original = book.join("Original");
    fs::rename(&chapter, &original).unwrap();
    fs::create_dir(&chapter).unwrap();
    fs::remove_file(hold).unwrap();
    let refused = tool_results(&mut peer, &parent, turn);
    assert!(refused["replies"][0]["error"].is_string(), "{refused}");
    assert_eq!(list(&mut peer).len(), 1);
    let blocked = call(&mut peer, json!({"op":"send","thread":parent,"text":"Check again"}));
    assert_eq!(blocked["code"], "project-error", "{blocked}");
    assert_eq!(resume(&mut peer, &parent)["turns"].as_array().unwrap().len(), 2);
    fs::remove_dir(&chapter).unwrap();
    fs::rename(original, chapter).unwrap();
    let turn = send_calls(&dir.0, &mut peer, &parent, calls);
    let started = tool_results(&mut peer, &parent, turn);
    assert_eq!(started["replies"][0]["project_id"], project, "{started}");
    assert_eq!(list(&mut peer).len(), 2);
}

#[test]
fn a_running_session_cannot_adopt_a_replaced_folder_when_the_first_project_is_registered() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    let chapter = book.join("Chapter");
    fs::create_dir_all(&chapter).unwrap();
    fs::create_dir(dir.0.join("lever-home")).unwrap();
    let (lever, mut peer, parent) = delegate_parent_in(&dir.0, Vec::new(), &chapter);
    let mut person = handshake(&lever.person);
    let plain = |id| launch(json!({"plain_talk":true,"instance":"fixture","request_id":id}));
    let initial = send_calls(&dir.0, &mut peer, &parent, json!([plain("initial")]));
    assert!(tool_results(&mut peer, &parent, initial)["replies"][0]["thread_id"].is_string());
    let calls = json!([
        launch(json!({"project":"Book","instance":"fixture","request_id":"first"})),
        plain("second")
    ]);
    let hold = dir.0.join("hold-check");
    fs::write(&hold, "").unwrap();
    let turn = send_calls(&dir.0, &mut peer, &parent, calls.clone());
    wait_until("the caller's access check", || dir.0.join("checking-parent").exists());
    fs::rename(&chapter, book.join("Original")).unwrap();
    fs::create_dir(&chapter).unwrap();
    let project = open(&mut person, &book);
    wait_for_project(&mut person, &parent, &project);
    fs::remove_file(hold).unwrap();
    let refused = tool_results(&mut peer, &parent, turn);
    for index in [0, 1] {
        assert!(
            refused["replies"][index]["error"]
                .as_str()
                .is_some_and(|message| message.contains("project folder")),
            "{refused}"
        );
    }
    assert_eq!(list(&mut person).len(), 2);
    let turn = send_calls(&dir.0, &mut peer, &parent, calls);
    let started = tool_results(&mut peer, &parent, turn);
    assert_eq!(started["replies"][0]["project_id"], project, "{started}");
    assert!(started["replies"][1]["thread_id"].is_string(), "{started}");
    assert_eq!(list(&mut person).len(), 4);
}

#[test]
fn a_pending_catalog_answer_cannot_launch_after_a_stop_or_a_change_to_the_callers_ancestors() {
    for stop in [false, true] {
        let dir = TempDir::new();
        let book = dir.0.join("Book");
        let notes = book.join("Notes");
        let chapter = notes.join("Chapter");
        fs::create_dir_all(&chapter).unwrap();
        let (lever, mut peer, parent) = delegate_parent_in(&dir.0, Vec::new(), &chapter);
        let mut person = handshake(&lever.surface);
        let project = open(&mut person, &book);
        wait_for_project(&mut person, &parent, &project);
        let hold = dir.0.join("hold-launch-catalog");
        fs::write(&hold, book.to_str().unwrap()).unwrap();
        fs::write(dir.0.join("record-parent"), "").unwrap();
        let args =
            json!({"project":project,"instance":"fixture","message":"Withhold this prompt","request_id":"first"});
        let turn = send_calls(&dir.0, &mut peer, &parent, json!([launch(args)]));
        wait_until("the project catalog check", || {
            dir.0.join("checking-launch-catalog").exists()
        });
        if stop {
            assert_eq!(call(&mut person, json!({"op":"stop","thread":parent}))["reply"], "ok");
        } else {
            let old = book.join("Original");
            fs::rename(&notes, &old).unwrap();
            fs::create_dir(&notes).unwrap();
            fs::rename(old.join("Chapter"), &chapter).unwrap();
        }
        fs::remove_file(hold).unwrap();
        let result = tool_results(&mut peer, &parent, turn);
        assert!(result["replies"][0]["error"].is_string(), "{result}");
        let catalog = call(&mut person, json!({"op":"models","instance":"fixture","cwd":book}));
        assert_eq!(catalog["reply"], "models", "{catalog}");
        assert_eq!(list(&mut person).len(), 1);
        assert_eq!(
            fs::read_to_string(dir.0.join("parent-prompts")).unwrap(),
            "[\"Use the review tools\"]\n"
        );
    }
}

#[test]
fn stop_all_cancels_an_uncommitted_launch_while_the_catalog_is_pending() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let mut surface = handshake(&lever.surface);
    let project = open(&mut peer, &book);
    let hold = dir.0.join("hold-launch-catalog");
    fs::write(&hold, book.to_str().unwrap()).unwrap();
    let work =
        request(json!({"project":project,"instance":"fixture","message":"Stop before launch","request_id":"one"}));
    write_frame(&mut peer, &work).unwrap();
    wait_until("the destination catalog check", || {
        dir.0.join("checking-launch-catalog").exists()
    });
    let stopped = call(&mut surface, json!({"op":"stop-all"}));
    assert!(stopped["stopped"].as_array().unwrap().is_empty(), "{stopped}");
    let cancelled = read_until(&mut peer, |v| v.get("reply").is_some());
    assert_eq!(cancelled["reply"], "error", "{cancelled}");
    assert!(cancelled["message"].as_str().unwrap().contains("stopped"));
    fs::remove_file(hold).unwrap();
    let catalog = call(&mut surface, json!({"op":"models","instance":"fixture","cwd":book}));
    assert_eq!(catalog["reply"], "models", "{catalog}");
    assert!(list(&mut peer).is_empty());
    assert!(!dir.0.join("opened").exists());
    let retry = call(&mut peer, work);
    assert_eq!(retry["reply"], "thread-launched", "{retry}");
    finished(&mut peer, retry["thread_id"].as_str().unwrap());
    assert_eq!(list(&mut peer).len(), 1);
}

#[test]
fn a_list_watcher_sees_the_launch_and_stopping_the_source_leaves_it_running_until_stop_all() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    let (lever, mut peer, parent) = delegate_parent_in(&dir.0, Vec::new(), &book);
    let project = open(&mut peer, &book);
    wait_for_project(&mut peer, &parent, &project);
    let mut watcher = handshake(&lever.surface);
    let mut person = handshake(&lever.person);
    let initial = call(&mut watcher, json!({"op":"list","watch":true}));
    assert_eq!(initial["threads"].as_array().unwrap().len(), 1);
    let args = json!({"project":"Book","message":"wait","title":"Independent","request_id":"independent"});
    let n = send_calls(&dir.0, &mut peer, &parent, json!([launch(args)]));
    let result = tool_results(&mut peer, &parent, n);
    let id = result["replies"][0]["thread_id"].as_str().unwrap();
    let update = read_until(&mut watcher, |event| {
        event["event"] == "thread-changes"
            && event["threads"]
                .as_array()
                .is_some_and(|threads| threads.iter().any(|row| row["thread"] == id))
    });
    let row = update["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["thread"] == id)
        .unwrap();
    assert_eq!(row["project"], project);
    assert_eq!(row["title"], "Independent");
    wait_until("the independent prompt", || {
        resume(&mut person, id)["turns"][0]["answer"] == "waiting"
    });
    let stopped = call(&mut person, json!({"op":"stop","thread":parent}));
    assert_eq!(stopped["reply"], "ok", "{stopped}");
    assert_eq!(resume(&mut person, id)["turns"][0]["state"], "working");
    let result = call(&mut person, json!({"op":"stop-all"}));
    assert!(result["stopped"].as_array().unwrap().contains(&json!(id)), "{result}");
    wait_until("Stop all to reach the independent turn", || {
        resume(&mut person, id)["turns"][0]["state"] == "stopped"
    });
    assert_eq!(resume(&mut person, &parent)["turns"].as_array().unwrap().len(), 2);
}

#[test]
fn a_folder_replaced_during_session_start_keeps_one_failed_receipt_and_sends_no_prompt() {
    for (hold, marker) in [("hold-open", "opened"), ("hold-check", "checking-parent")] {
        let dir = TempDir::new();
        let book = dir.0.join("Book");
        fs::create_dir(&book).unwrap();
        fs::write(dir.0.join("record-parent"), "").unwrap();
        fs::write(dir.0.join(hold), "").unwrap();
        let lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        let project = open(&mut peer, &book);
        let work = request(
            json!({"project":project,"instance":"fixture","mode":"read-only","message":"Do not send","request_id":"once"}),
        );
        let receipt = call(&mut peer, work.clone());
        assert_eq!(receipt["reply"], "thread-launched", "{receipt}");
        let id = receipt["thread_id"].as_str().unwrap();
        wait_until(marker, || dir.0.join(marker).exists());
        let old = dir.0.join("original");
        fs::rename(&book, &old).unwrap();
        fs::create_dir(&book).unwrap();
        fs::remove_file(dir.0.join(hold)).unwrap();
        wait_until("the withheld prompt", || {
            resume(&mut peer, id)["turns"][0]["state"] != "working"
        });
        let record = resume(&mut peer, id);
        assert_eq!(record["turns"][0]["state"], "failed", "{record}");
        assert!(!dir.0.join("parent-prompts").exists());
        assert_eq!(call(&mut peer, work.clone())["reply"], "error");
        fs::remove_dir(&book).unwrap();
        fs::rename(old, &book).unwrap();
        let retry = call(&mut peer, work);
        assert_eq!(retry["thread_id"], id, "{retry}");
        assert_eq!(retry["state"], "failed");
        assert_eq!(list(&mut peer).len(), 1);
        assert!(!dir.0.join("parent-prompts").exists());
    }
}

#[test]
fn a_replaced_enclosing_project_blocks_launch_and_the_first_prompt_in_an_unchanged_inner_root() {
    let dir = TempDir::new();
    let shelf = dir.0.join("Shelf");
    let book = shelf.join("Book");
    fs::create_dir_all(&book).unwrap();
    fs::write(dir.0.join("record-parent"), "").unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    open(&mut peer, &shelf);
    let project = open(&mut peer, &book);
    let args = request(json!({"project":project,"instance":"fixture"}));
    let idle = call(&mut peer, args.clone());
    assert_eq!(idle["reply"], "thread-launched", "{idle}");
    let id = idle["thread_id"].as_str().unwrap();
    let original = dir.0.join("Original");
    fs::rename(&shelf, &original).unwrap();
    fs::create_dir(&shelf).unwrap();
    fs::rename(original.join("Book"), &book).unwrap();
    let refused = call(&mut peer, args);
    let sent = call(
        &mut peer,
        json!({"op":"send","thread":id,"text":"Withhold this message"}),
    );
    assert_eq!(sent["code"], "project-error", "{sent}");
    assert!(resume(&mut peer, id)["turns"].as_array().unwrap().is_empty());
    assert!(!dir.0.join("opened").exists());
    assert_eq!(refused["reply"], "error", "{refused}");
    assert_eq!(list(&mut peer).len(), 1);
    assert!(!dir.0.join("parent-prompts").exists());
}

#[test]
fn an_idle_launch_pins_the_catalogs_ancestors_across_restart_even_outside_registered_roots() {
    let dir = TempDir::new();
    let shelf = dir.0.join("Shelf");
    let book = shelf.join("Book");
    fs::create_dir_all(&book).unwrap();
    fs::write(dir.0.join("record-parent"), "").unwrap();
    let mut lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let args = request(json!({"project":project,"instance":"fixture","request_id":"book"}));
    let idle = call(&mut peer, args.clone());
    let id = idle["thread_id"].as_str().unwrap();
    lever.kill_and_wait();
    let original = dir.0.join("Original");
    fs::rename(&shelf, &original).unwrap();
    fs::create_dir(&shelf).unwrap();
    fs::rename(original.join("Book"), &book).unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let retry = call(&mut peer, args.clone());
    let sent = call(
        &mut peer,
        json!({"op":"send","thread":id,"text":"Only in the original folder"}),
    );
    assert_eq!(sent["code"], "project-error", "{sent}");
    assert!(resume(&mut peer, id)["turns"].as_array().unwrap().is_empty());
    assert!(!dir.0.join("opened").exists());
    assert_eq!(retry["reply"], "error", "{retry}");
    assert_eq!(list(&mut peer).len(), 1);
    assert!(!dir.0.join("parent-prompts").exists());
    fs::rename(&book, original.join("Book")).unwrap();
    fs::remove_dir(&shelf).unwrap();
    fs::rename(original, shelf).unwrap();
    assert_eq!(call(&mut peer, args), idle);
    let sent = call(
        &mut peer,
        json!({"op":"send","thread":id,"text":"Only in the original folder"}),
    );
    assert_eq!(sent["turn"], 1, "{sent}");
    assert_eq!(turn_events(&mut peer, id, 1).last().unwrap()["event"], "done");
}

#[test]
fn the_first_send_to_an_idle_launch_rechecks_the_folder_after_restart() {
    for replaced in [true, false] {
        let dir = TempDir::new();
        let book = dir.0.join("Book");
        fs::create_dir(&book).unwrap();
        fs::write(dir.0.join("record-parent"), "").unwrap();
        let mut lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        let project = open(&mut peer, &book);
        let idle = call(
            &mut peer,
            request(json!({"project":project,"title":"Questions","instance":"fixture"})),
        );
        assert_eq!(idle["reply"], "thread-launched", "{idle}");
        let id = idle["thread_id"].as_str().unwrap();
        lever.kill_and_wait();
        if replaced {
            fs::rename(&book, dir.0.join("old")).unwrap();
            fs::create_dir(&book).unwrap();
        }
        let lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        let send = json!({"op":"send","thread":id,"text":"Check this folder"});
        if replaced {
            for _ in 0..2 {
                let refused = call(&mut peer, send.clone());
                assert_eq!(refused["code"], "project-error", "{refused}");
                assert!(resume(&mut peer, id)["turns"].as_array().unwrap().is_empty());
                assert!(!dir.0.join("opened").exists());
                assert!(!dir.0.join("parent-prompts").exists());
            }
            fs::remove_dir(&book).unwrap();
            fs::rename(dir.0.join("old"), &book).unwrap();
        }
        let sent = call(&mut peer, send);
        assert_eq!(sent["turn"], 1, "{sent}");
        assert_eq!(turn_events(&mut peer, id, 1).last().unwrap()["event"], "done");
        assert_eq!(
            fs::read_to_string(dir.0.join("parent-prompts")).unwrap(),
            "[\"Check this folder\"]\n"
        );
    }
}

#[test]
fn a_drawer_draft_and_a_launch_with_the_same_key_recover_their_own_turns_after_restart() {
    recover_draft_and_launch(false);
    recover_draft_and_launch(true);
}

fn recover_draft_and_launch(copy: bool) {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    fs::write(dir.0.join("record-parent"), "").unwrap();
    let mut lever = start(&dir.0);
    let mut drawer = handshake(&lever.surface);
    let project = open(&mut drawer, &book);
    let key = "0123456789abcdef0123456789abcdef";
    let draft = json!({"op":"send","project":project,"cwd":book,"instance":"fixture","draft_key":key,"text":"Draft"});
    let mut launch = request(json!({"project":project,"instance":"fixture","request_id":key,"message":"Independent"}));
    if copy {
        launch["workspace"] = json!({"type":"copy"});
    }
    let sent = call(&mut drawer, draft.clone());
    assert_eq!(sent["reply"], "sent", "{sent}");
    let first = sent["thread"].as_str().unwrap();
    assert_eq!(turn_events(&mut drawer, first, 1).last().unwrap()["event"], "done");
    let launched = call(&mut drawer, launch.clone());
    assert_eq!(launched["reply"], "thread-launched", "{launched}");
    let second = launched["thread_id"].as_str().unwrap();
    assert_ne!(first, second);
    finished(&mut drawer, second);
    lever.kill_and_wait();
    let restarted = start(&dir.0);
    let mut drawer = handshake(&restarted.surface);
    let mut person = handshake(&restarted.person);
    let resolved = call(&mut drawer, json!({"op":"resolve-draft","key":key}));
    assert_eq!(resolved["thread"], first, "{resolved}");
    assert_eq!(call(&mut drawer, draft)["reply"], "error");
    let retry = call(&mut person, launch);
    assert_eq!(retry["thread_id"], second, "{retry}");
    assert_eq!(retry["state"], "done");
    assert_eq!(retry["copy_id"].is_string(), copy, "{retry}");
    assert_eq!(retry["copy_id"], launched["copy_id"]);
    assert_eq!(retry["cwd"], launched["cwd"]);
    assert_eq!(retry["cwd"] != json!(book), copy);
    assert_eq!(list(&mut person).len(), 2);
    for (thread, message) in [(first, "Draft"), (second, "Independent")] {
        let record = resume(&mut person, thread);
        assert_eq!(record["turns"].as_array().unwrap().len(), 1);
        assert_eq!(record["turns"][0]["message"], message);
    }
    assert_eq!(
        fs::read_to_string(dir.0.join("parent-prompts")).unwrap(),
        "[\"Draft\"]\n[\"Independent\"]\n"
    );
}

#[test]
fn concurrent_retries_and_disconnect_do_not_repeat_the_first_turn_or_change_subscriptions() {
    concurrent_launch("root");
    concurrent_launch("copy");
}

fn concurrent_launch(workspace: &str) {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    fs::write(dir.0.join("record-parent"), "").unwrap();
    let lever = start(&dir.0);
    let mut first = handshake(&lever.person);
    let mut second = handshake(&lever.surface);
    let mut third = handshake(&lever.person);
    let project = open(&mut first, &book);
    let work = request(
        json!({"project":project,"workspace":{"type":workspace},"request_id":"concurrent","message":"Only once","instance":"fixture"}),
    );
    for peer in [&mut first, &mut second, &mut third] {
        write_frame(peer, &work).unwrap();
    }
    drop(first);
    let receipt = read_until(&mut second, |v| v.get("reply").is_some());
    let retry = read_until(&mut third, |v| v.get("reply").is_some());
    assert_eq!(receipt["reply"], "thread-launched", "{receipt}");
    assert_eq!(retry["thread_id"], receipt["thread_id"], "{retry}");
    let id = receipt["thread_id"].as_str().unwrap();
    let mut watcher = handshake(&lever.person);
    let record = finished(&mut watcher, id);
    assert_eq!(record["turns"].as_array().unwrap().len(), 1);
    assert_eq!(list(&mut watcher).len(), 1);
    assert_eq!(
        fs::read_to_string(dir.0.join("parent-prompts")).unwrap(),
        "[\"Only once\"]\n"
    );
    for peer in [&mut second, &mut third] {
        write_frame(peer, &json!({"op":"status"})).unwrap();
        read_until(peer, |v| {
            assert_ne!(v["thread"], id, "launch subscribed to the new thread: {v}");
            v["reply"] == "status"
        });
    }
}

#[test]
fn an_agent_can_recover_the_original_receipt_across_turns_and_service_restart() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    let (mut lever, mut peer, parent) = delegate_parent_in(&dir.0, Vec::new(), &book);
    let project = open(&mut peer, &book);
    wait_for_project(&mut peer, &parent, &project);
    let calls = json!([launch(
        json!({"project":project,"title":"Original","request_id":"restart","message":"Start once"})
    )]);
    let n = send_calls(&dir.0, &mut peer, &parent, calls.clone());
    let first = tool_results(&mut peer, &parent, n);
    let id = first["replies"][0]["thread_id"].as_str().unwrap();
    let mut watcher = handshake(&lever.person);
    finished(&mut watcher, id);
    let changed = call(
        &mut watcher,
        json!({"op":"rename","thread":id,"title":"New private title"}),
    );
    assert_ne!(changed["reply"], "error", "{changed}");
    lever.kill_and_wait();
    let restarted = start(&dir.0);
    let mut peer = handshake(&restarted.person);
    let n = send_calls(&dir.0, &mut peer, &parent, calls);
    let retry = tool_results(&mut peer, &parent, n);
    let result = &retry["replies"][0];
    assert_eq!(result["thread_id"], id, "{retry}");
    assert_eq!(result["title"], "Original");
    assert_eq!(result["state"], "done");
    assert!(!retry.to_string().contains("New private title"));
    assert_eq!(list(&mut peer).len(), 2);
    assert_eq!(resume(&mut peer, id)["turns"].as_array().unwrap().len(), 1);
}

#[test]
fn an_idle_launch_keeps_the_narrower_project_mode_and_effort_after_reset_and_restart() {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    fs::write(dir.0.join("full"), "").unwrap();
    let mut lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let catalog = call(&mut peer, json!({"op":"models","instance":"fixture","cwd":book}));
    assert_eq!(catalog["modes"][0]["id"], "unrestricted", "{catalog}");
    let choices = json!({"instance":"fixture","model":"fixture","effort":"high","mode":"read-only"});
    let saved = call(
        &mut peer,
        json!({"op":"set-project-start","project":project,"expected":{},"start":choices}),
    );
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    let work = request(json!({"cwd":book,"request_id":"draft"}));
    let receipt = call(&mut peer, work.clone());
    assert_eq!(receipt["state"], "idle", "{receipt}");
    assert_eq!(receipt["mode"], "read-only");
    assert_eq!(receipt["effort"], "high");
    let id = receipt["thread_id"].as_str().unwrap();
    let reset = call(
        &mut peer,
        json!({"op":"set-project-start","project":project,"expected":choices,"start":{}}),
    );
    assert_eq!(reset["reply"], "project-saved", "{reset}");
    lever.kill_and_wait();
    let restarted = start(&dir.0);
    let mut peer = handshake(&restarted.person);
    assert_eq!(call(&mut peer, work), receipt);
    let sent = call(&mut peer, json!({"op":"send","thread":id,"text":"Read this"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    let events = turn_events(&mut peer, id, 1);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert_eq!(fs::read_to_string(dir.0.join("access")).unwrap(), "readOnly/on-request");
    let record = resume(&mut peer, id);
    assert_eq!(record["mode"], "read-only", "{record}");
    assert_eq!(record["effort"], "high");
    let fresh = call(&mut peer, request(json!({"project":project})));
    assert_eq!(fresh["mode"], "unrestricted", "{fresh}");
    assert!(fresh.get("effort").is_none(), "{fresh}");
}

#[test]
fn a_cached_default_never_becomes_an_explicit_override_of_tighter_live_access() {
    for action in [
        "open",
        "idle",
        "prompt",
        "explicit",
        "project-open",
        "project-idle",
        "project-prompt",
        "project-explicit",
        "auto-open",
        "auto-idle",
        "auto-prompt",
        "project-auto-open",
        "project-auto-idle",
        "project-auto-prompt",
    ] {
        let dir = TempDir::new();
        let book = dir.0.join("Book");
        fs::create_dir(&book).unwrap();
        let mode = if action.contains("auto") {
            "workspace-write+automatic"
        } else {
            fs::write(dir.0.join("full"), "").unwrap();
            "unrestricted"
        };
        fs::write(dir.0.join("record-parent"), "").unwrap();
        let change = if action.ends_with("prompt") {
            "tighten-before-prompt"
        } else {
            "tighten-at-open"
        };
        fs::write(dir.0.join(change), "").unwrap();
        let mut lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        let project = open(&mut peer, &book);
        if action.starts_with("project-") {
            let catalog = call(&mut peer, json!({"op":"models","instance":"fixture","cwd":book}));
            assert!(
                catalog["modes"].as_array().unwrap().iter().any(|m| m["id"] == mode),
                "{catalog}"
            );
            let start = json!({"instance":"fixture","mode":mode});
            let saved = call(
                &mut peer,
                json!({"op":"set-project-start","project":project,"expected":{},"start":start}),
            );
            assert_eq!(saved["reply"], "project-saved", "{saved}");
        }
        let mut work = request(json!({"project":project,"instance":"fixture","request_id":"first"}));
        if !action.ends_with("idle") {
            work["message"] = json!("Check first");
        }
        if action.ends_with("explicit") {
            work["mode"] = json!("unrestricted");
        }
        let receipt = call(&mut peer, work.clone());
        if action.contains("auto") && !action.ends_with("idle") {
            assert_eq!(receipt["code"], "refused", "{action}: {receipt}");
            assert!(receipt["message"].as_str().unwrap().contains("Auto"), "{receipt}");
            let rows = list(&mut peer);
            assert_eq!(rows.len(), 1, "{action}: {rows:?}");
            let id = rows[0]["thread"].as_str().unwrap();
            let record = resume(&mut peer, id);
            assert_eq!(record["turns"][0]["state"], "failed", "{action}: {record}");
            assert_eq!(record["mode"], mode, "{action}: {record}");
            assert!(!dir.0.join("parent-prompts").exists());
            continue;
        }
        assert_eq!(receipt["mode"], mode, "{action}: {receipt}");
        let id = receipt["thread_id"].as_str().unwrap();
        if action.ends_with("idle") {
            lever.kill_and_wait();
            lever = start(&dir.0);
            peer = handshake(&lever.person);
            let sent = call(&mut peer, json!({"op":"send","thread":id,"text":"Check first"}));
            assert_eq!(sent["reply"], "sent", "{sent}");
        }
        let held = action.ends_with("auto-idle");
        if held {
            let choice = read_until(&mut peer, |v| {
                matches!(v["event"].as_str(), Some("request" | "failed" | "done"))
            });
            assert_eq!(choice["kind"], "choose-access", "{action}: {choice}");
            assert!(!dir.0.join("parent-prompts").exists());
            let answer = json!({"op":"answer","thread":id,"request":choice["request"],"answer":"read-only"});
            assert_eq!(call(&mut peer, answer)["reply"], "ok");
        }
        wait_until("the launch access check", || {
            resume(&mut peer, id)["turns"][0]["state"] != "working"
        });
        let turn = &resume(&mut peer, id)["turns"][0];
        if held || action.ends_with("explicit") {
            assert_eq!(turn["state"], "done", "{turn}");
            assert_eq!(turn["mode"], if held { "read-only" } else { "unrestricted" });
            let prompts = fs::read_to_string(dir.0.join("parent-prompts")).unwrap();
            assert_eq!(prompts.lines().count(), 1, "{action}: {prompts}");
        } else {
            assert_eq!(turn["state"], "failed", "{action}: {turn}");
            assert!(!dir.0.join("parent-prompts").exists());
        }
        let retry = call(&mut peer, work);
        assert_eq!(retry["thread_id"], id, "{retry}");
        assert_eq!(list(&mut peer).len(), 1);
        if action == "prompt" {
            fs::remove_file(dir.0.join(change)).unwrap();
            fs::rename(&book, dir.0.join("original")).unwrap();
            fs::create_dir(&book).unwrap();
            let sent = call(&mut peer, json!({"op":"send","thread":id,"text":"Try again"}));
            assert_eq!(sent["code"], "project-error", "{sent}");
            assert_eq!(resume(&mut peer, id)["turns"].as_array().unwrap().len(), 1);
            assert!(!dir.0.join("parent-prompts").exists());
        }
    }
}

#[test]
fn a_first_send_withholds_the_prompt_if_the_live_session_lacks_the_project_or_explicit_effort() {
    for (preferred, explicit, expected) in [
        (Some("ultra"), None, "failed"),
        (Some("high"), Some("ultra"), "failed"),
        (None, None, "done"),
    ] {
        let dir = TempDir::new();
        let book = dir.0.join("Book");
        fs::create_dir(&book).unwrap();
        for flag in ["record-parent", "extra-effort", "no-launch-effort"] {
            fs::write(dir.0.join(flag), "").unwrap();
        }
        let lever = start(&dir.0);
        let mut person = handshake(&lever.person);
        let project = open(&mut person, &book);
        let catalog = call(&mut person, json!({"op":"models","instance":"fixture","cwd":book}));
        assert_eq!(catalog["reply"], "models", "{catalog}");
        let defaults = json!({"instance":"fixture","model":"fixture","effort":"ultra"});
        let settings = call(&mut person, json!({"op":"set-new-thread","new_thread":defaults}));
        assert_eq!(settings["reply"], "new-thread", "{settings}");
        let start = json!({"instance":"fixture","model":"fixture","effort":preferred});
        let saved = call(
            &mut person,
            json!({"op":"set-project-start","project":project,"expected":{},"start":start}),
        );
        assert_eq!(saved["reply"], "project-saved", "{saved}");
        let mut drawer = handshake(&lever.surface);
        let send = json!({"op":"send","project":project,"cwd":book,"text":"Check the ending",
            "expected_start":start,"effort":explicit});
        let sent = call(&mut drawer, send);
        assert_eq!(sent["reply"], "sent", "{sent}");
        let id = sent["thread"].as_str().unwrap();
        let events = turn_events(&mut drawer, id, 1);
        let last = events.last().unwrap();
        assert_eq!(last["event"], expected, "{preferred:?} {explicit:?}: {events:?}");
        if expected == "failed" {
            assert!(last["message"].as_str().unwrap().contains("ultra"), "{last}");
        }
        assert_eq!(dir.0.join("parent-prompts").exists(), expected == "done");
    }
}

#[test]
fn a_reused_session_or_missing_live_effort_cannot_receive_an_independent_prompt() {
    check_launch_session("root");
    check_launch_session("copy");
}

fn check_launch_session(workspace: &str) {
    for reuse in [true, false] {
        let dir = TempDir::new();
        let book = dir.0.join("Book");
        fs::create_dir(&book).unwrap();
        let mut lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        let project = open(&mut peer, &book);
        let original = send_in_mode(&mut peer, &book, "read-only", "Earlier private question");
        lever.kill_and_wait();
        fs::write(dir.0.join("record-parent"), "").unwrap();
        if reuse {
            fs::write(dir.0.join("reuse-session"), format!("native-{original}")).unwrap();
        } else {
            fs::write(dir.0.join("no-launch-effort"), "").unwrap();
        }
        let restarted = start(&dir.0);
        let mut person = handshake(&restarted.person);
        let work = request(
            json!({"project":project,"instance":"fixture","model":"fixture","effort":"high",
            "mode":"read-only","message":"Withhold this question","request_id":"one","workspace":{"type":workspace}}),
        );
        let receipt = call(&mut person, work.clone());
        assert_eq!(receipt["reply"], "thread-launched", "{receipt}");
        let thread = receipt["thread_id"].as_str().unwrap();
        wait_until("the first prompt to fail closed", || {
            resume(&mut person, thread)["turns"][0]["state"] != "working"
        });
        let record = resume(&mut person, thread);
        assert_eq!(record["turns"][0]["state"], "failed", "{reuse} {record}");
        assert!(!record.to_string().contains("Earlier private question"));
        assert!(!dir.0.join("parent-prompts").exists());
        let same = call(&mut person, work);
        assert_eq!(same["thread_id"], thread, "{same}");
        assert_eq!(same["state"], "failed");
        assert_eq!(resume(&mut person, &original)["turns"].as_array().unwrap().len(), 1);
    }
}

fn manager_with_allowances(dir: &Path) -> crate::common::fake_fulcrum::FakeFulcrum {
    let fulcrum = crate::common::fake_fulcrum::FakeFulcrum::start(dir, Vec::new());
    {
        let mut state = fulcrum.state.lock().unwrap();
        state.manager_version = 3;
        state.thread_allowances = Some(true);
    }
    fulcrum
}

#[test]
fn an_idle_launch_rejects_thread_actions_when_its_enclosing_folder_changes() {
    let dir = TempDir::new();
    let fulcrum = manager_with_allowances(&dir.0);
    let shelf = dir.0.join("Shelf");
    let book = shelf.join("Book");
    let notes = dir.0.join("Notes");
    fs::create_dir_all(&book).unwrap();
    fs::create_dir(&notes).unwrap();
    let mut lever = start_with_manager(&dir.0, &fulcrum.socket, Vec::new());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let saved = call(
        &mut peer,
        json!({"op":"add-project-folder","project":project,"path":notes}),
    );
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    let idle = call(
        &mut peer,
        request(json!({"project":project,"instance":"fixture","request_id":"chapter"})),
    );
    let target = idle["thread_id"].as_str().unwrap();
    lever.kill_and_wait();
    let original = dir.0.join("Original");
    fs::rename(&shelf, &original).unwrap();
    fs::create_dir(&shelf).unwrap();
    fs::rename(original.join("Book"), &book).unwrap();
    let lever = start_with_manager(&dir.0, &fulcrum.socket, Vec::new());
    let mut peer = handshake(&lever.person);
    let parent = send_in_mode(&mut peer, &notes, "unrestricted", "Index");
    wait_for_project(&mut peer, &parent, &project);
    let stop = json!({"name":"stop_thread","arguments":{"thread_id":target}});
    let send = json!({"name":"send_thread","arguments":{"thread_id":target,"message":"Read the original."}});
    let turn = send_calls(&dir.0, &mut peer, &parent, json!([stop, send]));
    let refused = tool_results(&mut peer, &parent, turn);
    for index in [0, 1] {
        assert!(refused["replies"][index]["error"].is_string(), "{refused}");
        assert!(!refused["replies"][index].to_string().contains(target));
    }
    assert_eq!(resume(&mut peer, target)["turns"], json!([]));
    fs::rename(&book, original.join("Book")).unwrap();
    fs::remove_dir(&shelf).unwrap();
    fs::rename(original, shelf).unwrap();
    let turn = send_calls(&dir.0, &mut peer, &parent, json!([send]));
    let accepted = tool_results(&mut peer, &parent, turn);
    assert_eq!(accepted["replies"][0]["delivered"], "started", "{accepted}");
    assert_eq!(finished(&mut peer, target)["turns"][0]["message"], "Read the original.");
}

#[test]
fn sending_and_stopping_recheck_both_sessions_when_only_an_enclosing_folder_changed() {
    for change_caller in [true, false] {
        let dir = TempDir::new();
        let fulcrum = manager_with_allowances(&dir.0);
        let book = dir.0.join("Book");
        let notes = book.join("Notes");
        let chapter = notes.join("Chapter");
        fs::create_dir_all(&chapter).unwrap();
        let lever = start_with_manager(&dir.0, &fulcrum.socket, Vec::new());
        let mut peer = handshake(&lever.person);
        let project = open(&mut peer, &book);
        let (source, destination) = if change_caller {
            (&chapter, &book)
        } else {
            (&book, &chapter)
        };
        let parent = send_in_mode(&mut peer, source, "unrestricted", "Index");
        let target = send_in_mode(&mut peer, destination, "unrestricted", "Chapter");
        wait_for_project(&mut peer, &parent, &project);
        wait_for_project(&mut peer, &target, &project);
        let renamed = call(&mut peer, json!({"op":"rename","thread":target,"title":"Chapter one"}));
        assert_eq!(renamed["reply"], "ok", "{renamed}");
        let send = json!({"name":"send_thread","arguments":{"thread_id":target,"message":"Use the original folder."}});
        let stop = json!({"name":"stop_thread","arguments":{"thread_id":target}});
        let hold = dir.0.join("hold-check");
        fs::write(&hold, "").unwrap();
        let turn = send_calls(&dir.0, &mut peer, &parent, json!([send, stop]));
        wait_until("the caller's access check", || dir.0.join("checking-parent").exists());
        let original = book.join("Original");
        fs::rename(&notes, &original).unwrap();
        fs::create_dir(&notes).unwrap();
        fs::rename(original.join("Chapter"), &chapter).unwrap();
        fs::remove_file(hold).unwrap();
        let refused = tool_results(&mut peer, &parent, turn);
        assert_eq!(refused["replies"].as_array().unwrap().len(), 2);
        for reply in refused["replies"].as_array().unwrap() {
            assert!(reply["error"].is_string(), "{change_caller}: {reply}");
            assert!(!reply.to_string().contains(&target));
        }
        assert_eq!(resume(&mut peer, &target)["turns"].as_array().unwrap().len(), 1);
        let changed = if change_caller { &parent } else { &target };
        let blocked = call(&mut peer, json!({"op":"send","thread":changed,"text":"Check again"}));
        assert_eq!(blocked["code"], "project-error", "{blocked}");
        fs::rename(&chapter, original.join("Chapter")).unwrap();
        fs::remove_dir(&notes).unwrap();
        fs::rename(&original, &notes).unwrap();
        let wait = json!({"name":"wait_thread","arguments":{"thread_id":target,"timeout_ms":5000}});
        let turn = send_calls(&dir.0, &mut peer, &parent, json!([send, wait, stop]));
        let accepted = tool_results(&mut peer, &parent, turn);
        let replies = accepted["replies"].as_array().unwrap();
        assert_eq!(replies.len(), 3, "{accepted}");
        let link = format!("[Chapter one](crowbar-thread://{target})");
        for reply in replies {
            assert_eq!(reply["thread_id"], target, "{reply}");
            assert_eq!(reply["link"], link, "{reply}");
        }
        assert_eq!(replies[0]["delivered"], "started", "{accepted}");
        assert_eq!(replies[0]["turn"], 2);
        assert_eq!(replies[1]["state"], "done", "{accepted}");
        assert_eq!(replies[1]["turn"], 2);
        assert_eq!(replies[2]["stopped"], false, "{accepted}");
    }
}

#[test]
fn the_main_claude_session_can_send_to_and_stop_codex_but_its_native_helper_cannot() {
    let dir = TempDir::new();
    let fulcrum = manager_with_allowances(&dir.0);
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    let log = dir.0.join("claude.log");
    let script = crate::common::write_script(&dir.0, &json!({"version":"2.1.345"}));
    let claude =
        crate::thread_moves::claude_instance("claude", "Claude Code", &dir.0.join("account"), &script, Some(&log));
    let lever = start_with_manager(&dir.0, &fulcrum.socket, vec![claude]);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let chapter = send_in_mode(&mut peer, &book, "unrestricted", "Chapter");
    wait_for_project(&mut peer, &chapter, &project);
    let renamed = call(&mut peer, json!({"op":"rename","thread":chapter,"title":"Chapter one"}));
    assert_eq!(renamed["reply"], "ok", "{renamed}");
    let send = |id| json!({"step":"call_mcp","id":id,"server":"crowbar","tool":"send_thread","arguments":{"thread_id":chapter,"message":"wait"}});
    let stop = |id| json!({"step":"call_mcp","id":id,"server":"crowbar","tool":"stop_thread","arguments":{"thread_id":chapter}});
    crate::common::write_script(
        &dir.0,
        &json!({"version":"2.1.345","rules":[{
            "contains":"Manage this chapter","steps":[
                {"step":"subagent","task_id":"helper","tool_use_id":"native","description":"Review","prompt":"Check","steps":[
                    send("helper-send"), stop("helper-stop")
                ]},
                send("main-send"), stop("main-stop"), {"step":"text","text":"Finished."}
            ]
        }]}),
    );
    let first = call(
        &mut peer,
        json!({"op":"send","instance":"claude","cwd":book,"mode":"full-access","text":"Index"}),
    );
    assert_eq!(first["reply"], "sent", "{first}");
    let parent = first["thread"].as_str().unwrap();
    assert_eq!(turn_events(&mut peer, parent, 1).last().unwrap()["event"], "done");
    wait_for_project(&mut peer, parent, &project);
    let sent = call(
        &mut peer,
        json!({"op":"send","thread":parent,"text":"Manage this chapter"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let events = turn_events(&mut peer, parent, 2);
    let calls: Vec<_> = crate::common::live_log_entries(&log)
        .into_iter()
        .filter(|v| v["event"] == "mcp")
        .map(|v| json!([v["id"], v["ok"]]))
        .collect();
    assert_eq!(
        json!(calls),
        json!([
            ["helper-send", false],
            ["helper-stop", false],
            ["main-send", true],
            ["main-stop", true]
        ]),
        "{events:?}"
    );
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    let receipts: Vec<Value> = events
        .iter()
        .filter(|event| event["event"] == "act" && event["state"] == "done")
        .map(|event| serde_json::from_str(event["detail"].as_str().unwrap()).unwrap())
        .collect();
    assert_eq!(receipts.len(), 2, "{events:?}");
    let link = format!("[Chapter one](crowbar-thread://{chapter})");
    assert_eq!(receipts[0]["link"], link);
    assert_eq!(receipts[0]["delivered"], "started");
    assert_eq!(receipts[1]["link"], link);
    assert_eq!(receipts[1]["stopped"], true);
    wait_until("the chapter to stop", || {
        resume(&mut peer, &chapter)["turns"][1]["state"] == "stopped"
    });
    let record = resume(&mut peer, &chapter);
    assert_eq!(record["turns"].as_array().unwrap().len(), 2);
    assert_eq!(record["turns"][1]["message"], "wait");
}

#[test]
fn a_queued_claude_message_needs_the_calling_turn_after_the_tool_returns() {
    for state in ["active", "ended", "revoked"] {
        let dir = TempDir::new();
        let fulcrum = manager_with_allowances(&dir.0);
        let book = dir.0.join("Book");
        fs::create_dir(&book).unwrap();
        let script = crate::common::write_script(&dir.0, &json!({"version":"2.1.345"}));
        let log = dir.0.join("claude.log");
        let claude =
            crate::thread_moves::claude_instance("claude", "Claude Code", &dir.0.join("account"), &script, Some(&log));
        let lever = start_with_manager(&dir.0, &fulcrum.socket, vec![claude]);
        let mut peer = handshake(&lever.person);
        let project = open(&mut peer, &book);
        let mut target = handshake(&lever.person);
        let chapter = send_in_mode(&mut target, &book, "unrestricted", "Chapter");
        wait_for_project(&mut peer, &chapter, &project);
        let rename = call(&mut peer, json!({"op":"rename","thread":chapter,"title":"Chapter one"}));
        assert_eq!(rename["reply"], "ok", "{rename}");
        let first = call(&mut target, json!({"op":"send","thread":chapter,"text":"run"}));
        assert_eq!(first["reply"], "sent", "{first}");
        let request = read_until(&mut target, |f| {
            matches!(f["event"].as_str(), Some("request" | "failed" | "done"))
        });
        assert_eq!(request["event"], "request", "{request}");
        let mut steps = vec![
            json!({"step":"call_mcp","id":"send","server":"crowbar","tool":"send_thread",
                "arguments":{"thread_id":chapter,"message":"Read the ending","delivery":"queue"}}),
            json!({"step":"text","text":"Receipt received."}),
        ];
        if state != "ended" {
            steps.push(json!({"step":"await_steer","timeout_ms":15000}));
        }
        crate::common::write_script(
            &dir.0,
            &json!({"version":"2.1.345","rules":[{"contains":"Manage the chapter","steps":steps}]}),
        );
        let index = call(
            &mut peer,
            json!({"op":"send","instance":"claude","cwd":book,"mode":"full-access","text":"Index"}),
        );
        let parent = index["thread"].as_str().unwrap();
        assert_eq!(turn_events(&mut peer, parent, 1).last().unwrap()["event"], "done");
        wait_for_project(&mut peer, parent, &project);
        let sent = call(
            &mut peer,
            json!({"op":"send","thread":parent,"text":"Manage the chapter"}),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
        let receipt = read_until(&mut peer, |f| {
            matches!(f["event"].as_str(), Some("text" | "done" | "failed"))
        });
        assert_eq!(receipt["text"], "Receipt received.", "{receipt}");
        let calls: Vec<_> = crate::common::live_log_entries(&log)
            .into_iter()
            .filter(|v| v["event"] == "mcp")
            .collect();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["ok"], true, "{state}: {calls:?}");
        if state == "ended" {
            assert_eq!(turn_events(&mut peer, parent, 2).last().unwrap()["event"], "done");
        } else if state == "revoked" {
            fulcrum.state.lock().unwrap().thread_allowances = Some(false);
        }
        let queued = read_until(&mut target, |f| f["event"] == "queued");
        assert_eq!(queued["state"], "queued", "{queued}");
        let answer = call(
            &mut peer,
            json!({"op":"answer","thread":chapter,"request":request["request"],"answer":"once"}),
        );
        assert_eq!(answer["reply"], "ok", "{answer}");
        let delivery = read_until(&mut target, |f| f["event"] == "queued" && f["state"] != "queued");
        assert_eq!(delivery["queued"], queued["queued"]);
        if state == "active" {
            assert_eq!(delivery["state"], "sent", "{delivery}");
            assert_eq!(text_of(&turn_events(&mut target, &chapter, 3)), "answered");
            assert_eq!(resume(&mut target, &chapter)["turns"][2]["message"], "Read the ending");
        } else {
            assert_eq!(delivery["state"], "dropped", "{state}: {delivery}");
            assert_eq!(resume(&mut target, &chapter)["turns"].as_array().unwrap().len(), 2);
        }
        if state != "ended" {
            assert_eq!(call(&mut peer, json!({"op":"stop","thread":parent}))["reply"], "ok");
        }
    }
}

#[test]
fn queued_work_rechecks_the_live_claude_folder_for_sessions_opened_before_registration() {
    for replace in [false, true] {
        let dir = TempDir::new();
        let fulcrum = manager_with_allowances(&dir.0);
        let book = dir.0.join("Book");
        let draft = book.join("Draft");
        fs::create_dir_all(&draft).unwrap();
        let script = crate::common::write_script(
            &dir.0,
            &json!({"rules":[
                {"contains":"First draft","steps":[
                    {"step":"tool_call","id":"hold","tool":"Bash","input":{"command":"echo draft"}}
                ]},
                {"contains":"Read the ending","steps":[{"step":"text","text":"Read it."}]}
            ]}),
        );
        let claude =
            crate::thread_moves::claude_instance("claude", "Claude Code", &dir.0.join("account"), &script, None);
        let lever = start_with_manager(&dir.0, &fulcrum.socket, vec![claude]);
        let mut target = handshake(&lever.person);
        let sent = call(
            &mut target,
            json!({"op":"send","instance":"claude","mode":"ask-first","cwd":draft,"text":"First draft"}),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
        let chapter = sent["thread"].as_str().unwrap();
        let card = read_until(&mut target, |f| {
            matches!(f["event"].as_str(), Some("request" | "failed" | "done"))
        });
        assert_eq!(card["event"], "request", "{card}");
        let mut peer = handshake(&lever.person);
        let project = open(&mut peer, &book);
        let parent = send_in_mode(&mut peer, &book, "unrestricted", "Index");
        let mut person = handshake(&lever.person);
        let waiting = call(
            &mut person,
            json!({"op":"send","instance":"fixture","cwd":book,"text":"wait"}),
        );
        let other = waiting["thread"].as_str().unwrap();
        read_until(&mut person, |f| f["event"] == "text");
        for thread in [chapter, &parent, other] {
            wait_for_project(&mut person, thread, &project);
        }
        let send = json!({"name":"send_thread","arguments":{"thread_id":chapter,"message":"Read the ending","delivery":"queue"}});
        let wait = json!({"name":"wait_thread","arguments":{"thread_id":other,"timeout_ms":10000}});
        let n = send_calls(&dir.0, &mut peer, &parent, json!([send, wait]));
        let queued = read_until(&mut target, |f| f["event"] == "queued");
        assert_eq!(queued["state"], "queued", "{queued}");
        if replace {
            fs::rename(&draft, book.join("Original")).unwrap();
            fs::create_dir(&draft).unwrap();
        }
        let answer = call(
            &mut person,
            json!({"op":"answer","thread":chapter,"request":card["request"],"answer":"once"}),
        );
        assert_eq!(answer["reply"], "ok", "{answer}");
        let delivery = read_until(&mut target, |f| f["event"] == "queued" && f["state"] != "queued");
        assert_eq!(delivery["queued"], queued["queued"]);
        if replace {
            assert_eq!(delivery["state"], "dropped", "{delivery}");
            assert_eq!(resume(&mut target, chapter)["turns"].as_array().unwrap().len(), 1);
        } else {
            assert_eq!(delivery["state"], "sent", "{delivery}");
            assert_eq!(text_of(&turn_events(&mut target, chapter, 2)), "Read it.");
        }
        assert_eq!(call(&mut person, json!({"op":"stop","thread":other}))["reply"], "ok");
        let replies = tool_results(&mut peer, &parent, n);
        assert_eq!(replies["replies"][0]["queued_id"], queued["queued"], "{replies}");
    }
}

#[test]
fn a_live_main_session_can_send_wait_and_stop_after_an_independent_idle_launch() {
    acts_without_a_card("unrestricted", &[]);
}

#[test]
fn full_access_with_automatic_review_acts_as_freely_as_full_access() {
    acts_without_a_card("unrestricted+automatic", &["full", "reviews-itself"]);
}

fn acts_without_a_card(mode: &str, flags: &[&str]) {
    let dir = TempDir::new();
    for flag in flags {
        fs::write(dir.0.join(flag), "").unwrap();
    }
    let fulcrum = manager_with_allowances(&dir.0);
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    let lever = start_with_manager(&dir.0, &fulcrum.socket, Vec::new());
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":book}));
    let parent = send_in_mode(&mut peer, &book, mode, "Index");
    wait_for_project(&mut peer, &parent, &project);
    let args = json!({"project":project,"title":"Chapter","effort":"high","request_id":"chapter"});
    let n = send_calls(&dir.0, &mut peer, &parent, json!([launch(args.clone())]));
    let receipt = tool_results(&mut peer, &parent, n)["replies"][0].clone();
    assert_eq!(receipt["state"], "idle", "{receipt}");
    let child = receipt["thread_id"].as_str().unwrap();
    let send = json!({"name":"send_thread","arguments":{"thread_id":child,"message":"Check this chapter."}});
    let wait = json!({"name":"wait_thread","arguments":{"thread_id":child,"timeout_ms":5000}});
    let stop = json!({"name":"stop_thread","arguments":{"thread_id":child}});
    let n = send_calls(&dir.0, &mut peer, &parent, json!([send, wait, stop, launch(args)]));
    let replies = tool_results(&mut peer, &parent, n)["replies"].clone();
    assert_eq!(replies[0]["delivered"], "started", "{replies}");
    assert_eq!(replies[0]["turn"], 1);
    assert_eq!(replies[1]["state"], "done");
    assert_eq!(replies[2]["stopped"], false);
    for reply in replies.as_array().unwrap() {
        assert_eq!(reply["link"], receipt["link"], "{reply}");
        assert_eq!(reply["thread_id"], child);
    }
    let record = finished(&mut peer, child);
    assert_eq!(record["turns"].as_array().unwrap().len(), 1);
    assert_eq!(record["turns"][0]["message"], "Check this chapter.");
    for field in ["cwd", "model", "mode", "effort"] {
        assert_eq!(record[field], receipt[field], "{field}: {record}");
    }
    assert_eq!(list(&mut peer).len(), 2);
    let n = send_calls(
        &dir.0,
        &mut peer,
        &parent,
        json!([launch(json!({"project":project,"title":"Second"}))]),
    );
    let receipt = tool_results(&mut peer, &parent, n)["replies"][0].clone();
    let second = receipt["thread_id"].as_str().unwrap();
    assert_eq!(receipt["mode"], mode);
    let send = json!({"name":"send_thread","arguments":{"thread_id":second,"mode":"read-only","message":"Read this chapter."}});
    let n = send_calls(&dir.0, &mut peer, &parent, json!([send]));
    let reply = tool_results(&mut peer, &parent, n)["replies"][0].clone();
    assert_eq!(reply["delivered"], "started", "{reply}");
    assert_eq!(finished(&mut peer, second)["mode"], "read-only");
    let mut reads = bridge_assignment("reads", "Private review");
    reads["arguments"]["assignments"][0]["access"] = json!("commands");
    let n = send_calls(&dir.0, &mut peer, &parent, json!([reads]));
    let given = tool_results(&mut peer, &parent, n)["replies"][0].clone();
    assert_eq!(given["tasks"][0]["access"], "commands", "{given}");
}

#[test]
fn repeating_the_launch_mode_in_a_send_cannot_override_tighter_folder_access() {
    let dir = TempDir::new();
    let fulcrum = manager_with_allowances(&dir.0);
    let book = dir.0.join("Book");
    let other = dir.0.join("other");
    fs::create_dir(&book).unwrap();
    fs::create_dir(&other).unwrap();
    fs::write(other.join("full"), "").unwrap();
    fs::write(other.join("record-parent"), "").unwrap();
    fs::write(other.join("workspace"), "other").unwrap();
    let lever = start_with_manager(&dir.0, &fulcrum.socket, vec![codex_instance("other", "Other", &other)]);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let parent = send_in_mode(&mut peer, &book, "unrestricted", "Index");
    wait_for_project(&mut peer, &parent, &project);
    let args = json!({"project":project,"title":"Chapter","instance":"other","request_id":"chapter"});
    let n = send_calls(&dir.0, &mut peer, &parent, json!([launch(args)]));
    let receipt = tool_results(&mut peer, &parent, n)["replies"][0].clone();
    assert_eq!(receipt["mode"], "unrestricted", "{receipt}");
    let child = receipt["thread_id"].as_str().unwrap();
    fs::remove_file(other.join("full")).unwrap();
    let send = json!({"name":"send_thread","arguments":{"thread_id":child,"mode":"unrestricted","message":"Check the draft."}});
    let n = send_calls(&dir.0, &mut peer, &parent, json!([send]));
    let replies = tool_results(&mut peer, &parent, n)["replies"].clone();
    assert!(replies[0]["error"].is_string(), "{replies}");
    let record = resume(&mut peer, child);
    assert_eq!(record["turns"][0]["state"], "failed", "{record}");
    assert!(!other.join("parent-prompts").exists());
}

#[test]
fn tightening_an_idle_projects_mode_cannot_override_a_stricter_live_folder_after_reset() {
    check_idle_project_mode(false);
}

#[test]
fn an_idle_copy_keeps_the_project_choice_but_obeys_tighter_access_after_reset() {
    check_idle_project_mode(true);
}

fn check_idle_project_mode(copy: bool) {
    let dir = TempDir::new();
    let fulcrum = manager_with_allowances(&dir.0);
    let book = dir.0.join("Book");
    let other = dir.0.join("other");
    fs::create_dir(&book).unwrap();
    fs::create_dir(&other).unwrap();
    fs::write(other.join("full"), "").unwrap();
    fs::write(other.join("record-parent"), "").unwrap();
    fs::write(other.join("workspace"), "other").unwrap();
    let lever = start_with_manager(&dir.0, &fulcrum.socket, vec![codex_instance("other", "Other", &other)]);
    let mut peer = handshake(&lever.person);
    let project = open(&mut peer, &book);
    let parent = send_in_mode(&mut peer, &book, "unrestricted", "Index");
    wait_for_project(&mut peer, &parent, &project);
    let modes = call(&mut peer, json!({"op":"models","instance":"other","cwd":book}));
    assert_eq!(modes["modes"][0]["id"], "unrestricted", "{modes}");
    let choices = json!({"instance":"other","model":"fixture","effort":"high","mode":"unrestricted"});
    let saved = call(
        &mut peer,
        json!({"op":"set-project-start","project":project,"expected":{},"start":choices}),
    );
    assert_eq!(saved["reply"], "project-saved", "{saved}");
    let start = |key| {
        let mut args = json!({"project":project,"request_id":key});
        if copy {
            args["workspace"] = json!({"type":"copy"});
        }
        launch(args)
    };
    let n = send_calls(&dir.0, &mut peer, &parent, json!([start("write"), start("read")]));
    let receipts = tool_results(&mut peer, &parent, n);
    for receipt in receipts["replies"].as_array().unwrap() {
        assert_eq!(receipt["state"], "idle", "{receipt}");
        for field in ["instance", "model", "effort", "mode"] {
            assert_eq!(receipt[field], choices[field], "{field}: {receipt}");
        }
    }
    let reset = call(
        &mut peer,
        json!({"op":"set-project-start","project":project,"expected":choices,"start":{}}),
    );
    assert_eq!(reset["reply"], "project-saved", "{reset}");
    fs::remove_file(other.join("full")).unwrap();
    let write = receipts["replies"][0]["thread_id"].as_str().unwrap();
    let read = receipts["replies"][1]["thread_id"].as_str().unwrap();
    let send = |thread, mode| json!({"name":"send_thread","arguments":{"thread_id":thread,"mode":mode,"message":"Check the draft."}});
    let n = send_calls(&dir.0, &mut peer, &parent, json!([send(write, "workspace-write")]));
    let refused = tool_results(&mut peer, &parent, n);
    assert!(refused["replies"][0]["error"].is_string(), "{refused}");
    assert_eq!(resume(&mut peer, write)["turns"][0]["state"], "failed");
    assert!(!other.join("parent-prompts").exists());
    let n = send_calls(&dir.0, &mut peer, &parent, json!([send(read, "read-only")]));
    let accepted = tool_results(&mut peer, &parent, n);
    assert_eq!(accepted["replies"][0]["delivered"], "started", "{accepted}");
    let record = finished(&mut peer, read);
    assert_eq!(record["mode"], "read-only", "{record}");
    assert_eq!(record["effort"], "high", "{record}");
    assert_eq!(fs::read_to_string(other.join("access")).unwrap(), "readOnly/on-request");
    assert_eq!(
        fs::read_to_string(other.join("parent-prompts")).unwrap(),
        "[\"Check the draft.\"]\n"
    );
}

#[test]
fn stop_approval_distinguishes_session_jobs_from_held_waits() {
    let dir = TempDir::new();
    let fulcrum = manager_with_allowances(&dir.0);
    let book = dir.0.join("Book");
    fs::create_dir(&book).unwrap();
    let wakeup = json!({"step":"tool_call","tool":"ScheduleWakeup","id":"wake","ask":false,
        "input":{"delaySeconds":300,"reason":"Check the notes.","prompt":"Read the notes."},
        "tool_use_result":{"scheduledFor":jiff::Timestamp::now().as_millisecond()+300_000}});
    let script = crate::common::write_script(
        &dir.0,
        &json!({"version":"2.1.354","rules":[{"contains":"Chapter","steps":[wakeup]}]}),
    );
    let claude = crate::thread_moves::claude_instance("claude", "Claude Code", &dir.0.join("account"), &script, None);
    let lever = start_with_manager(&dir.0, &fulcrum.socket, vec![claude]);
    let mut peer = handshake(&lever.person);
    let mut person = handshake(&lever.surface);
    let project = open(&mut peer, &book);
    let parent = send_in_mode(&mut peer, &book, "workspace-write", "Index");
    let sent = call(
        &mut peer,
        json!({"op":"send","instance":"claude","cwd":book,"mode":"ask-first","text":"Chapter"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let chapter = sent["thread"].as_str().unwrap();
    assert_eq!(turn_events(&mut peer, chapter, 1).last().unwrap()["event"], "done");
    for thread in [&parent, chapter] {
        wait_for_project(&mut person, thread, &project);
    }
    let waits = |peer: &mut UnixStream| call(peer, json!({"op":"waits","thread":chapter}))["waits"].clone();
    assert_eq!(waits(&mut person)[0]["on"], "session");
    let stop = json!({"name":"stop_thread","arguments":{"thread_id":chapter}});
    let n = send_calls(&dir.0, &mut peer, &parent, json!([stop]));
    let event = read_until(&mut peer, |v| {
        matches!(v["event"].as_str(), Some("request" | "failed" | "done"))
    });
    assert_eq!(event["state"], "waiting", "{event}");
    let detail = event["detail"].as_str().unwrap();
    assert!(
        detail.contains("hold 0 waits") && detail.contains("ends all Claude Code jobs"),
        "{detail}"
    );
    let answer = call(
        &mut person,
        json!({"op":"answer","thread":parent,"request":event["request"],"answer":"once"}),
    );
    assert_eq!(answer["reply"], "ok", "{answer}");
    assert_eq!(tool_results(&mut peer, &parent, n)["replies"][0]["stopped"], true);
    assert_eq!(waits(&mut person), json!([]));
}
