use super::*;

fn request(parent: &str, key: usize, text: &str) -> Value {
    json!({"op":"ask-side","source":{"thread":parent,"instance":"fixture","cwd":"/tmp",
        "model":"fixture","effort":"high","project":null},"draft_key":format!("{key:032x}"),"text":text})
}

pub(super) fn setup(dir: &Path) -> (RunningLever, UnixStream, String) {
    std::fs::write(dir.join("with-forks"), "").unwrap();
    let (lever, _, parent) = delegate_parent(dir);
    let peer = handshake(&lever.surface);
    (lever, peer, parent)
}

pub(super) fn ask(peer: &mut UnixStream, parent: &str, key: usize, text: &str) -> String {
    let reply = call(peer, request(parent, key, text));
    assert_eq!(reply["reply"], "sent", "{reply}");
    assert_eq!(reply["turn"], 1);
    reply["thread"].as_str().unwrap().into()
}

fn history(dir: &Path, thread: &str) -> Vec<Value> {
    serde_json::from_str(&std::fs::read_to_string(dir.join(format!("native-{thread}.json"))).unwrap()).unwrap()
}

fn archived(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("archived"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn archive_attempted(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("archive-attempted"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

pub(super) fn wait_for_text(peer: &mut UnixStream, thread: &str) {
    read_until(peer, |v| {
        v["thread"] == thread && v["event"] == "text" && v["text"] == "waiting"
    });
}

pub(super) fn stop(peer: &mut UnixStream, thread: &str) {
    let reply = call(peer, json!({"op":"stop","thread":thread}));
    assert_eq!(reply["reply"], "ok", "{reply}");
    crate::common::wait_until("the stopped turn", || {
        resume(peer, thread)["turns"].as_array().unwrap().last().unwrap()["state"] == "stopped"
    });
}

pub(super) fn prompts(dir: &Path) -> Vec<Vec<String>> {
    std::fs::read_to_string(dir.join("parent-prompts"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn a_side_starts_at_the_standard_speed_until_the_person_makes_it_fast_and_a_fork_keeps_the_parents() {
    let dir = TempDir::new();
    let (_lever, mut drawer, parent) = setup(&dir.0);
    call(&mut drawer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    let set = call(
        &mut drawer,
        json!({"op":"set-switch","thread":parent,"switch":"fast","on":true}),
    );
    assert_eq!(set["switches"]["fast"], true, "{set}");
    let speed = |drawer: &mut UnixStream, thread: &str| {
        let (_, turn) = send(drawer, Some(thread), "Which speed?");
        text_of(&turn_events(drawer, thread, turn))
    };
    assert_eq!(speed(&mut drawer, &parent), "priority");
    let side = ask(&mut drawer, &parent, 1, "Which speed?");
    assert_eq!(text_of(&turn_events(&mut drawer, &side, 1)), "None");
    assert!(resume(&mut drawer, &side).get("switches").is_none());
    let set = call(
        &mut drawer,
        json!({"op":"set-switch","thread":side,"switch":"fast","on":true}),
    );
    assert_eq!(set["switches"]["fast"], true, "{set}");
    assert_eq!(speed(&mut drawer, &side), "priority");
    let again = json!({"op":"set-switch","thread":parent,"switch":"fast","on":true});
    assert_eq!(call(&mut drawer, again)["reply"], "switches-set");
    let fork = call(&mut drawer, json!({"op":"fork-thread","thread":parent,"key":"copy"}));
    let fork = fork["thread"].as_str().unwrap_or_else(|| panic!("{fork}")).to_owned();
    assert_eq!(resume(&mut drawer, &fork)["switches"]["fast"], true);
    assert_eq!(speed(&mut drawer, &fork), "priority");
}

#[test]
fn a_native_side_has_its_parents_access_its_own_session_and_no_delivery() {
    let dir = TempDir::new();
    let (mut lever, mut drawer, parent) = setup(&dir.0);
    std::fs::write(dir.0.join("record-parent"), "").unwrap();
    let before = resume(&mut drawer, &parent);
    let child = ask(&mut drawer, &parent, 1, "Why?");
    read_until(&mut drawer, |v| v["thread"] == child && v["mode"] == "unrestricted");
    assert_eq!(text_of(&turn_events(&mut drawer, &child, 1)), "answered");
    let saved = resume(&mut drawer, &child);
    assert_eq!(
        saved["side"],
        json!({"thread":parent,"turn":1,"independent":false,"context":"native"}),
        "{saved}"
    );
    assert!(saved.get("parent").is_none());
    for field in ["cwd", "instance", "model", "effort", "mode"] {
        assert_eq!(saved[field], before[field], "{field}");
    }
    assert_eq!(saved["mode"], "unrestricted");
    assert_eq!(
        std::fs::read_to_string(dir.0.join("access")).unwrap(),
        "dangerFullAccess/never"
    );
    assert!(!dir.0.join("review-opened").exists());
    let asked = prompts(&dir.0);
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].last().unwrap(), "Why?");
    assert!(asked[0][0].contains(&format!("alongside thread {parent}")), "{asked:?}");
    assert!(!asked[0][0].contains("<thread-history>"), "{asked:?}");
    let forked = history(&dir.0, &child);
    assert_eq!(forked.len(), 2);
    assert_eq!(forked[0], history(&dir.0, &parent)[0]);
    assert!(archive_attempted(&dir.0).is_empty());
    assert_eq!(resume(&mut drawer, &parent)["turns"], before["turns"]);
    assert_eq!(
        call(&mut drawer, json!({"op":"tasks","thread":parent}))["tasks"],
        json!([])
    );
    assert_eq!(call(&mut drawer, request(&parent, 1, "Why?"))["code"], "refused");
    drop(drawer);
    lever.kill_and_wait();
    let lever = start(&dir.0);
    let mut drawer = handshake(&lever.surface);
    assert_eq!(
        call(&mut drawer, json!({"op":"resolve-draft","key":format!("{:032x}",1)}))["thread"],
        child
    );
    assert_eq!(resume(&mut drawer, &child)["side"], saved["side"]);
    let sent = call(&mut drawer, json!({"op":"send","thread":child,"text":"Follow up"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(text_of(&turn_events(&mut drawer, &child, 2)), "answered");
    assert_eq!(prompts(&dir.0)[1], ["Follow up"]);
    assert_eq!(resume(&mut drawer, &parent)["turns"], before["turns"]);
}

#[test]
fn a_side_tells_its_parent_only_from_a_process_in_its_own_control_group() {
    for placed in [false, true] {
        let dir = TempDir::new();
        std::fs::write(dir.0.join("with-forks"), "").unwrap();
        let fulcrum = manager_with_groups(&dir.0);
        let lever = start_with_manager(&dir.0, &fulcrum.socket, Vec::new());
        let mut drawer = handshake(&lever.surface);
        let (parent, turn) = send(&mut drawer, None, "Write the plan");
        assert_eq!(text_of(&turn_events(&mut drawer, &parent, turn)), "answered");
        let renamed = call(&mut drawer, json!({"op":"rename","thread":parent,"title":"Plan"}));
        assert_eq!(renamed["reply"], "ok", "{renamed}");
        let tell = json!({"name":"send_thread","arguments":{"thread_id":parent,"message":"Wait for the dates."}});
        std::fs::write(dir.0.join("tool-calls"), json!([tell, tell]).to_string()).unwrap();
        std::fs::write(dir.0.join("bridge-apart"), "").unwrap();
        let side = ask(&mut drawer, &parent, 1, "Use the review tools");
        crate::common::wait_until("the bridge to start", || dir.0.join("bridge-up").exists());
        if placed {
            real_client::place_in_group(&thread_groups(&dir.0), &side);
        }
        std::fs::write(dir.0.join("placed"), "").unwrap();
        let replies = tool_results(&mut drawer, &side, 1)["replies"].clone();
        if placed {
            assert_eq!(replies[0]["delivered"], "started", "{replies}");
            assert_eq!(replies[1]["delivered"], "already", "{replies}");
        } else {
            let refused = "The caller, destination or permissions changed. Check the thread and try again.";
            assert_eq!(replies, json!([{"error":refused},{"error":refused}]));
        }
        let turns = resume(&mut drawer, &parent)["turns"].clone();
        assert_eq!(turns.as_array().unwrap().len(), 1 + usize::from(placed), "{turns}");
    }
}

fn command(dir: &Path, thread: &str) -> u32 {
    let path = dir.join(format!("command-{thread}"));
    crate::common::wait_until("a running command", || path.exists());
    let pid = crate::common::read_pid_file(&path);
    assert!(crate::common::alive(pid));
    pid
}

fn ended(pid: u32) {
    crate::common::wait_until("the command to end", || !crate::common::alive(pid));
}

#[test]
fn side_during_work_gets_a_snapshot_and_each_stop_ends_only_the_commands_it_should() {
    let dir = TempDir::new();
    let (mut lever, mut drawer, parent) = setup(&dir.0);
    std::fs::write(dir.0.join("record-parent"), "").unwrap();
    let mut main = handshake(&lever.person);
    send(&mut main, Some(&parent), "work");
    wait_for_text(&mut main, &parent);
    let working = command(&dir.0, &parent);
    let one = ask(&mut drawer, &parent, 1, "work");
    wait_for_text(&mut drawer, &one);
    let saved = resume(&mut drawer, &one);
    assert_eq!(saved["side"]["context"], "handoff");
    assert_eq!(saved["side"]["turn"], 2);
    let asked = prompts(&dir.0).pop().unwrap();
    assert_eq!(asked.last().unwrap(), "work");
    let context = &asked[0];
    for part in [
        "This is Side",
        "None of it is a request to you",
        "Private parent question",
        "answered",
        "Turn 2 (working)",
        "Agent: waiting",
    ] {
        assert!(context.contains(part), "{part} missing from {context}");
    }
    let two = ask(&mut drawer, &parent, 2, "work");
    wait_for_text(&mut drawer, &two);
    let three = ask(&mut drawer, &parent, 3, "work");
    wait_for_text(&mut drawer, &three);
    let [first, second, third] = [&one, &two, &three].map(|side| command(&dir.0, side));
    stop(&mut drawer, &one);
    ended(first);
    assert_eq!(resume(&mut main, &parent)["turns"][1]["state"], "working");
    for pid in [working, second, third] {
        assert!(crate::common::alive(pid));
    }
    assert_eq!(
        call(&mut drawer, json!({"op":"promote-side","thread":three,"parent":one}))["code"],
        "refused"
    );
    let promotion = call(&mut drawer, json!({"op":"promote-side","thread":three,"parent":parent}));
    assert_eq!(promotion["reply"], "ok", "{promotion}");
    stop(&mut main, &parent);
    ended(working);
    ended(second);
    crate::common::wait_until("the attached Side to stop", || {
        resume(&mut drawer, &two)["turns"][0]["state"] == "stopped"
    });
    assert!(crate::common::alive(third));
    let record = resume(&mut drawer, &three);
    assert_eq!(record["turns"][0]["state"], "working");
    assert_eq!(record["mode"], "unrestricted");
    assert_eq!(record["side"]["independent"], true);
    let four = ask(&mut drawer, &parent, 4, "work");
    wait_for_text(&mut drawer, &four);
    let fourth = command(&dir.0, &four);
    assert_eq!(call(&mut drawer, json!({"op":"stop-all"}))["reply"], "ok");
    ended(third);
    ended(fourth);
    for side in [&three, &four] {
        crate::common::wait_until("the stopped turn", || {
            resume(&mut drawer, side)["turns"][0]["state"] == "stopped"
        });
    }
    drop(drawer);
    drop(main);
    lever.kill_and_wait();
    let lever = start(&dir.0);
    let mut drawer = handshake(&lever.surface);
    for thread in [&one, &two, &three, &four] {
        let saved = resume(&mut drawer, thread);
        assert_eq!(saved["side"]["thread"], parent);
        assert_eq!(saved["side"]["independent"], thread == &three);
        assert_eq!(saved["turns"][0]["state"], "stopped");
    }
    assert_eq!(resume(&mut drawer, &parent)["turns"].as_array().unwrap().len(), 2);
}

#[test]
fn unverified_history_or_an_unsupported_fork_starts_a_fresh_session_with_recent_text() {
    for marker in [
        "foreign-text",
        "foreign-turn",
        "foreign-folder",
        "foreign-source",
        "unsupported-fork",
    ] {
        let dir = TempDir::new();
        let (_lever, mut drawer, parent) = setup(&dir.0);
        std::fs::write(dir.0.join("record-parent"), "").unwrap();
        std::fs::write(dir.0.join(marker), "").unwrap();
        let child = ask(&mut drawer, &parent, 1, "Explain");
        let events = turn_events(&mut drawer, &child, 1);
        assert_eq!(text_of(&events), "answered", "{marker} {events:?}");
        let saved = resume(&mut drawer, &child);
        assert_eq!(saved["side"]["context"], "handoff", "{marker}");
        assert_eq!(saved["mode"], "unrestricted");
        let asked = prompts(&dir.0).pop().unwrap();
        assert!(asked[0].contains("Private parent question") && asked[0].contains("answered"));
        assert!(!asked[0].contains("unverified"));
        assert_eq!(asked.last().unwrap(), "Explain");
        assert!(archive_attempted(&dir.0).is_empty(), "{marker}");
        assert!(archived(&dir.0).is_empty(), "{marker}");
    }
}

#[test]
fn a_fork_with_unexpected_history_or_access_never_receives_the_question() {
    for (marker, should_archive) in [
        ("attached", true),
        ("alias", false),
        ("wrong-origin", false),
        ("bad-fork-turn", true),
        ("has-goal", true),
        ("writable", true),
    ] {
        let dir = TempDir::new();
        let (_lever, mut drawer, parent) = setup(&dir.0);
        std::fs::write(dir.0.join("record-parent"), "").unwrap();
        std::fs::write(dir.0.join(marker), "").unwrap();
        let child = ask(&mut drawer, &parent, 1, "Withheld question");
        let events = turn_events(&mut drawer, &child, 1);
        assert!(
            matches!(events.last().unwrap()["event"].as_str(), Some("failed" | "interrupted")),
            "{marker} {events:?}"
        );
        assert!(prompts(&dir.0).is_empty(), "{marker}");
        assert_eq!(resume(&mut drawer, &parent)["turns"].as_array().unwrap().len(), 1);
        let expected = if should_archive {
            vec![format!("native-{child}")]
        } else {
            Vec::new()
        };
        assert_eq!(archived(&dir.0), expected, "{marker}");
    }
}

#[test]
fn a_fresh_session_with_other_access_never_receives_the_question() {
    let dir = TempDir::new();
    let (_lever, mut drawer, parent) = setup(&dir.0);
    for marker in ["record-parent", "unsupported-fork", "writable"] {
        std::fs::write(dir.0.join(marker), "").unwrap();
    }
    let child = ask(&mut drawer, &parent, 1, "Withheld question");
    let events = turn_events(&mut drawer, &child, 1);
    assert!(
        matches!(events.last().unwrap()["event"].as_str(), Some("failed" | "interrupted")),
        "{events:?}"
    );
    assert!(prompts(&dir.0).is_empty());
    let saved = resume(&mut drawer, &child);
    assert_eq!(saved["side"]["context"], "checking");
    assert_eq!(saved["mode"], "choose-access");
}

#[test]
fn side_refuses_stale_choices_extra_authority_and_non_surface_launches() {
    let dir = TempDir::new();
    let (lever, mut drawer, parent) = setup(&dir.0);
    let mut person = handshake(&lever.person);
    let ask = request(&parent, 1, "Question");
    assert_eq!(call(&mut person, ask.clone())["code"], "unsupported");
    for key in ["mode", "shares", "context", "images", "documents", "project"] {
        let mut bad = ask.clone();
        bad[key] = json!("unexpected");
        let reply = call(&mut drawer, bad);
        assert_eq!(reply["code"], "invalid-request", "{key} {reply}");
    }
    for key in ["cwd", "instance", "model", "effort", "project"] {
        let mut bad = ask.clone();
        bad["source"][key] = json!("outdated");
        let reply = call(&mut drawer, bad);
        assert_eq!(reply["code"], "refused", "{key} {reply}");
        assert_eq!(reply["request"], ask["draft_key"]);
    }
    let child = call(&mut drawer, ask)["thread"].as_str().unwrap().to_owned();
    turn_events(&mut drawer, &child, 1);
    for mut request in [
        json!({"op":"send","mode":"danger-full-access+never","text":"Wider"}),
        json!({"op":"send","text":"Another","instance":"other"}),
        json!({"op":"send","text":"Another","delegate":{"kind":"exact","access":"commands","instance":"fixture","model":"fixture","effort":"high"}}),
    ] {
        request["thread"] = json!(child);
        let reply = call(&mut drawer, request.clone());
        assert_eq!(reply["reply"], "error", "{request} {reply}");
        assert_ne!(reply["code"], "invalid-request", "{request} {reply}");
    }
    assert_eq!(resume(&mut drawer, &child)["turns"].as_array().unwrap().len(), 1);
}

fn start_home_side(dir: &Path, question: &str) -> (RunningLever, UnixStream, String) {
    let home = dir.join("lever-home");
    let project = dir.join("Book");
    std::fs::create_dir(&home).unwrap();
    std::fs::create_dir(&project).unwrap();
    std::fs::write(dir.join("with-forks"), "").unwrap();
    let (lever, mut person, parent) = delegate_parent_in(dir, Vec::new(), &home);
    let rule = json!({"folder":project,"image_generation":{"mode":"off"}});
    let saved = call(
        &mut person,
        json!({"op":"set-project-capabilities","expected":[],"projects":[rule]}),
    );
    assert_eq!(saved["reply"], "capability-status", "{saved}");
    let mut drawer = handshake(&lever.surface);
    let mut ask = request(&parent, 1, question);
    ask["source"]["cwd"] = json!(home);
    let sent = call(&mut drawer, ask);
    assert_eq!(sent["reply"], "sent", "{sent}");
    let child = sent["thread"].as_str().unwrap().to_owned();
    (lever, drawer, child)
}

fn side_at_home(dir: &Path) -> (RunningLever, UnixStream, String) {
    let (lever, mut drawer, child) = start_home_side(dir, "Why?");
    let events = turn_events(&mut drawer, &child, 1);
    assert_eq!(text_of(&events), "answered", "{events:?}");
    (lever, drawer, child)
}

#[test]
fn a_home_side_accepts_a_follow_up_with_an_image_rule_in_another_folder() {
    let dir = TempDir::new();
    let (_lever, mut drawer, child) = side_at_home(&dir.0);
    let sent = call(&mut drawer, json!({"op":"send","thread":child,"text":"Follow up"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(text_of(&turn_events(&mut drawer, &child, 2)), "answered");
}

#[test]
fn a_home_side_delivers_the_queued_follow_up_in_the_same_folder() {
    let dir = TempDir::new();
    let (_lever, mut drawer, child) = start_home_side(&dir.0, "until released");
    let sent = call(&mut drawer, json!({"op":"send","thread":child,"text":"Follow up"}));
    assert_eq!(sent["reply"], "queued", "{sent}");
    std::fs::write(dir.0.join(format!("release-{child}")), "").unwrap();
    assert_eq!(text_of(&turn_events(&mut drawer, &child, 2)), "answered");
    let record = resume(&mut drawer, &child);
    assert_eq!(record["turns"][1]["message"], "Follow up", "{record}");
}

#[test]
fn a_home_side_checks_image_rules_against_the_live_session() {
    let dir = TempDir::new();
    let (lever, _drawer, child) = side_at_home(&dir.0);
    let mut person = handshake(&lever.person);
    let query = json!({"op":"project-capability-status","scope":{"thread":child},"instance":"fixture"});
    let route = call(&mut person, query);
    assert_eq!(route["reply"], "project-capability-status", "{route}");
    assert_eq!(route["folder"], json!(dir.0.join("lever-home")));
    assert_eq!(route["inherited"], json!([]));
}

#[test]
fn a_project_side_stays_in_the_chosen_folder_and_has_no_task_return() {
    let dir = TempDir::new();
    let folder = dir.0.join("Book");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(dir.0.join("full"), "").unwrap();
    std::fs::write(dir.0.join("workspace"), "example").unwrap();
    let lever = start(&dir.0);
    let mut person = handshake(&lever.person);
    let mut drawer = handshake(&lever.surface);
    let project = call(&mut drawer, json!({"op":"open-project","path":folder}))["project"].clone();
    assert!(project.is_string());
    let sent = call(
        &mut person,
        json!({"op":"send","instance":"fixture","text":"Opening","cwd":folder}),
    );
    let parent = sent["thread"].as_str().unwrap();
    assert_eq!(text_of(&turn_events(&mut person, parent, 1)), "answered");
    let project_of = |peer: &mut UnixStream, thread: &str| {
        call(peer, json!({"op":"list"}))["threads"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["thread"] == thread)
            .unwrap()["project"]
            .clone()
    };
    crate::common::wait_until("the parent to join its project", || {
        project_of(&mut drawer, parent) == project
    });
    let mut ask = request(parent, 1, "Which edition?");
    ask["source"]["cwd"] = json!(folder);
    assert_eq!(call(&mut drawer, ask.clone())["code"], "refused");
    ask["source"]["project"] = project.clone();
    let reply = call(&mut drawer, ask);
    assert_eq!(reply["reply"], "sent", "{reply}");
    let child = reply["thread"].as_str().unwrap();
    let events = turn_events(&mut drawer, child, 1);
    assert_eq!(text_of(&events), "answered", "{events:?}");
    let saved = resume(&mut drawer, child);
    assert_eq!(project_of(&mut drawer, child), project);
    assert_eq!(saved["cwd"], json!(folder));
    assert_eq!(saved["side"]["context"], "handoff");
    assert_eq!(saved["mode"], "unrestricted");
    let moved = call(
        &mut drawer,
        json!({"op":"make-project","thread":child,"name":"Elsewhere"}),
    );
    assert_eq!(moved["code"], "refused", "{moved}");
    assert_eq!(resume(&mut person, parent)["turns"].as_array().unwrap().len(), 1);
    assert_eq!(
        call(&mut drawer, json!({"op":"tasks","thread":parent}))["tasks"],
        json!([])
    );
}

#[test]
fn side_needs_the_parents_current_session_to_confirm_access_in_its_folder() {
    let dir = TempDir::new();
    let (lever, mut drawer, parent) = setup(&dir.0);
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    for (key, column) in [(1, "access_cwd"), (2, "access_session_id")] {
        db.execute(
            &format!("UPDATE threads SET {column}='elsewhere' WHERE id=?1"),
            [&parent],
        )
        .unwrap();
        let refused = call(&mut drawer, request(&parent, key, "Withheld question"));
        assert_eq!(refused["code"], "refused", "{refused}");
        assert_eq!(
            refused["message"],
            "The parent session has no confirmed access in this folder. Confirm access in the parent thread and try Side again."
        );
        assert_eq!(refused["request"], format!("{key:032x}"));
        assert_eq!(
            call(&mut drawer, json!({"op":"list"}))["threads"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(!dir.0.join("review-opened").exists());
        db.execute(
            "UPDATE threads SET access_cwd=cwd, access_session_id=harness_session_id WHERE id=?1",
            [&parent],
        )
        .unwrap();
    }
    let child = ask(&mut drawer, &parent, 3, "Try again");
    assert_eq!(text_of(&turn_events(&mut drawer, &child, 1)), "answered");
    assert_eq!(resume(&mut drawer, &child)["mode"], "unrestricted");
}

#[test]
fn a_saved_parent_without_a_verified_mode_needs_confirmation_before_side() {
    let dir = TempDir::new();
    let (lever, drawer, parent) = setup(&dir.0);
    let database = lever.database();
    drop(drawer);
    drop(lever);
    rusqlite::Connection::open(database)
        .unwrap()
        .execute("UPDATE threads SET mode='configured' WHERE id=?1", [&parent])
        .unwrap();
    let lever = start(&dir.0);
    let mut drawer = handshake(&lever.surface);
    call(&mut drawer, json!({"op":"instances"}));
    call(&mut drawer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    let refused = call(&mut drawer, request(&parent, 1, "Withheld question"));
    assert_eq!(refused["code"], "refused", "{refused}");
    assert_eq!(
        refused["message"],
        "The parent has no verified access mode. Choose and confirm one in the parent thread, then try Side again."
    );
    assert_eq!(refused["request"], format!("{:032x}", 1));
    assert!(!dir.0.join("review-opened").exists());
}

#[test]
fn a_read_only_parent_gives_side_the_same_read_only_access_and_planning_gives_no_more() {
    let dir = TempDir::new();
    let (lever, mut drawer, parent) = setup(&dir.0);
    let mut person = handshake(&lever.person);
    let (_, turn) = send(&mut person, Some(&parent), "/plan on");
    assert!(text_of(&turn_events(&mut person, &parent, turn)).contains("Planning on"));
    let planned = ask(&mut drawer, &parent, 1, "What next?");
    assert_eq!(text_of(&turn_events(&mut drawer, &planned, 1)), "answered");
    assert_eq!(resume(&mut drawer, &planned)["mode"], "read-only+never");
    assert_eq!(std::fs::read_to_string(dir.0.join("access")).unwrap(), "readOnly/never");
    let refused = call(
        &mut drawer,
        json!({"op":"set-mode","thread":planned,"mode":"unrestricted"}),
    );
    assert_eq!(refused["code"], "invalid-mode", "{refused}");
    let (_, turn) = send(&mut person, Some(&parent), "/plan off");
    assert!(text_of(&turn_events(&mut person, &parent, turn)).contains("Planning off"));
    let (_, turn) = send(&mut person, Some(&parent), "tighten");
    assert_eq!(text_of(&turn_events(&mut person, &parent, turn)), "after settings");
    assert_eq!(resume(&mut drawer, &parent)["mode"], "read-only");
    let child = ask(&mut drawer, &parent, 2, "What changed?");
    assert_eq!(text_of(&turn_events(&mut drawer, &child, 1)), "answered");
    assert_eq!(resume(&mut drawer, &child)["mode"], "read-only");
    assert_eq!(
        std::fs::read_to_string(dir.0.join("access")).unwrap(),
        "readOnly/on-request"
    );
}

#[test]
fn a_parent_that_tightens_or_starts_planning_stops_wider_side_work() {
    for text in ["tighten", "/plan on"] {
        let dir = TempDir::new();
        let (lever, mut drawer, parent) = setup(&dir.0);
        let mut person = handshake(&lever.person);
        let side = ask(&mut drawer, &parent, 1, "work");
        wait_for_text(&mut drawer, &side);
        let pid = command(&dir.0, &side);
        send(&mut person, Some(&parent), text);
        ended(pid);
        crate::common::wait_until("the Side to stop", || {
            resume(&mut drawer, &side)["turns"][0]["state"] == "stopped"
        });
        let saved = resume(&mut drawer, &side);
        assert!(saved["mode"].as_str().unwrap().starts_with("read-only"), "{saved}");
        assert!(saved.to_string().contains("more access than its parent"), "{saved}");
        let (_, turn) = send(&mut drawer, Some(&side), "Go on");
        let events = turn_events(&mut drawer, &side, turn);
        assert_eq!(text_of(&events), "answered", "{text} {events:?}");
        assert!(
            std::fs::read_to_string(dir.0.join("access"))
                .unwrap()
                .starts_with("readOnly/")
        );
    }
}

#[test]
fn a_subagent_left_from_a_side_turn_stops_when_the_parent_gets_less_access() {
    for (text, mode, access) in [
        ("tighten", "read-only", "readOnly/on-request"),
        ("/plan on", "read-only+never", "readOnly/never"),
    ] {
        let dir = TempDir::new();
        let (lever, mut drawer, parent) = setup(&dir.0);
        let mut person = handshake(&lever.person);
        let side = ask(&mut drawer, &parent, 1, "child");
        turn_events(&mut drawer, &side, 1);
        let saved = resume(&mut drawer, &side);
        assert_eq!(saved["turns"][0]["subagents"][0]["state"], "working", "{saved}");
        let request = saved["turns"][0]["requests"][0]["request"].clone();
        assert!(request.is_string(), "{saved}");
        let (_, turn) = send(&mut person, Some(&parent), text);
        turn_events(&mut person, &parent, turn);
        crate::common::wait_until("the subagent to stop", || {
            resume(&mut drawer, &side)["turns"][0]["subagents"][0]["state"] == "stopped"
        });
        let saved = resume(&mut drawer, &side);
        assert_eq!(saved["mode"], mode, "{saved}");
        assert!(saved.to_string().contains("more access than its parent"), "{saved}");
        let answer = call(
            &mut drawer,
            json!({"op":"answer","thread":side,"request":request,"answer":"once"}),
        );
        assert_eq!(answer["reply"], "error", "{answer}");
        let (_, turn) = send(&mut drawer, Some(&side), "Go on");
        assert_eq!(text_of(&turn_events(&mut drawer, &side, turn)), "answered");
        assert_eq!(std::fs::read_to_string(dir.0.join("access")).unwrap(), access);
    }
}

#[test]
fn a_parents_planning_limits_side_across_a_restart_until_the_parent_stops_planning() {
    let dir = TempDir::new();
    let (mut lever, mut drawer, parent) = setup(&dir.0);
    let mut person = handshake(&lever.person);
    let first = ask(&mut drawer, &parent, 1, "What next?");
    assert_eq!(text_of(&turn_events(&mut drawer, &first, 1)), "answered");
    let access = || std::fs::read_to_string(dir.0.join("access")).unwrap();
    assert_eq!(access(), "dangerFullAccess/never");
    let (_, turn) = send(&mut person, Some(&parent), "/plan on");
    assert!(text_of(&turn_events(&mut person, &parent, turn)).contains("Planning on"));
    crate::common::wait_until("the idle Side to be limited", || {
        resume(&mut drawer, &first)["mode"] == "read-only+never"
    });
    drop((person, drawer));
    lever.kill_and_wait();
    let lever = start(&dir.0);
    let mut drawer = handshake(&lever.surface);
    call(&mut drawer, json!({"op":"instances"}));
    call(&mut drawer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    let second = ask(&mut drawer, &parent, 2, "And then?");
    assert_eq!(text_of(&turn_events(&mut drawer, &second, 1)), "answered");
    assert_eq!(access(), "readOnly/never");
    let (_, turn) = send(&mut drawer, Some(&first), "Go on");
    assert_eq!(text_of(&turn_events(&mut drawer, &first, turn)), "answered");
    assert_eq!(access(), "readOnly/never");
    let mut person = handshake(&lever.person);
    let (_, turn) = send(&mut person, Some(&parent), "/plan off");
    assert!(text_of(&turn_events(&mut person, &parent, turn)).contains("Planning off"));
    crate::common::wait_until("the Side to get its own mode back", || {
        resume(&mut drawer, &first)["mode"] == "unrestricted"
    });
    let (_, turn) = send(&mut drawer, Some(&first), "Do it");
    assert_eq!(text_of(&turn_events(&mut drawer, &first, turn)), "answered");
    assert_eq!(access(), "dangerFullAccess/never");
    assert_eq!(resume(&mut drawer, &second)["mode"], "read-only+never");
}

#[test]
fn planning_reported_as_a_session_opens_limits_side_after_a_restart() {
    for forked in [false, true] {
        let dir = TempDir::new();
        let (mut lever, mut drawer, first) = setup(&dir.0);
        let mut person = handshake(&lever.person);
        std::fs::write(dir.0.join("opens-planning"), "").unwrap();
        let source = forked.then(|| {
            let point = json!({"turn":1,"message":"reply"});
            let fork = json!({"op":"fork-thread","thread":first,"key":"planned","point":point});
            call(&mut person, fork)["thread"].as_str().unwrap().to_owned()
        });
        let (parent, turn) = send(&mut person, source.as_deref(), "Draft it");
        assert_eq!(text_of(&turn_events(&mut person, &parent, turn)), "answered");
        std::fs::remove_file(dir.0.join("opens-planning")).unwrap();
        let before = ask(&mut drawer, &parent, 1, "What next?");
        turn_events(&mut drawer, &before, 1);
        assert_eq!(resume(&mut drawer, &before)["mode"], "read-only+never", "{forked}");
        drop((person, drawer));
        lever.kill_and_wait();
        let lever = start(&dir.0);
        let mut drawer = handshake(&lever.surface);
        call(&mut drawer, json!({"op":"instances"}));
        call(&mut drawer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
        let after = ask(&mut drawer, &parent, 2, "And then?");
        assert_eq!(text_of(&turn_events(&mut drawer, &after, 1)), "answered");
        assert_eq!(resume(&mut drawer, &after)["mode"], "read-only+never", "{forked}");
    }
}

#[test]
fn a_parent_that_never_asks_gives_side_no_way_to_ask() {
    let dir = TempDir::new();
    let (lever, mut drawer, _) = setup(&dir.0);
    let mut person = handshake(&lever.person);
    std::fs::write(dir.0.join("never-asks"), "").unwrap();
    std::fs::create_dir(dir.0.join("elsewhere")).unwrap();
    let cwd = dir.0.join("elsewhere");
    call(&mut person, json!({"op":"models","instance":"fixture","cwd":cwd}));
    let sent = call(
        &mut person,
        json!({"op":"send","cwd":cwd,"instance":"fixture","mode":"workspace-write+never","text":"first"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let parent = sent["thread"].as_str().unwrap();
    turn_events(&mut person, parent, 1);
    let mut question = request(parent, 1, "What next?");
    question["source"]["cwd"] = json!(cwd);
    let side = call(&mut drawer, question)["thread"].as_str().unwrap().to_owned();
    turn_events(&mut drawer, &side, 1);
    let set = |drawer: &mut UnixStream, thread: &str, mode: &str| {
        call(drawer, json!({"op":"set-mode","thread":thread,"mode":mode}))
    };
    assert_eq!(resume(&mut drawer, &side)["mode"], "workspace-write+never");
    assert_eq!(set(&mut drawer, &side, "workspace-write")["code"], "invalid-mode");
    let (_, turn) = send(&mut person, Some(parent), "/plan on");
    turn_events(&mut person, parent, turn);
    crate::common::wait_until("the Side to be limited", || {
        resume(&mut drawer, &side)["mode"] == "read-only+never"
    });
    let (_, turn) = send(&mut person, Some(parent), "/plan off");
    turn_events(&mut person, parent, turn);
    assert_eq!(set(&mut drawer, parent, "workspace-write")["reply"], "mode-set");
    let wider = set(&mut drawer, &side, "workspace-write+never");
    assert_eq!(wider["code"], "invalid-mode", "{wider}");
}

#[test]
fn stopping_an_idle_parent_while_side_opens_never_delivers_the_question() {
    let dir = TempDir::new();
    let (lever, mut drawer, parent) = setup(&dir.0);
    let mut person = handshake(&lever.person);
    std::fs::write(dir.0.join("record-parent"), "").unwrap();
    std::fs::remove_file(dir.0.join("opened")).unwrap();
    let hold = dir.0.join("hold-open");
    std::fs::write(&hold, "").unwrap();
    let child = ask(&mut drawer, &parent, 1, "Withheld question");
    crate::common::wait_until("the Side session to open", || dir.0.join("opened").exists());
    assert_eq!(call(&mut person, json!({"op":"stop","thread":parent}))["reply"], "ok");
    std::fs::remove_file(hold).unwrap();
    crate::common::wait_until("the attached Side to stop", || {
        resume(&mut person, &child)["turns"][0]["state"] == "stopped"
    });
    assert_eq!(resume(&mut person, &parent)["turns"][0]["state"], "done");
    assert!(prompts(&dir.0).is_empty());
}

#[test]
fn failed_side_fork_during_competing_thread_start_archives_after_start_resolves() {
    for (case, marker, collide, uppercase) in [
        ("attached-orphan", "attached", false, false),
        ("attached-collision-exact", "attached", true, false),
        ("attached-collision-upper", "attached", true, true),
    ] {
        let dir = TempDir::new();
        let (lever, mut drawer, parent) = setup(&dir.0);
        let mut person = handshake(&lever.person);

        let hold_start = dir.0.join("hold-start");
        std::fs::write(&hold_start, "").unwrap();
        let (fresh, fresh_turn) = send(&mut person, None, "competing fresh thread");
        crate::common::wait_until("fresh thread held in thread/start", || {
            dir.0.join(format!("start-held-{fresh}")).exists()
        });

        let fresh_sid = format!("native-{fresh}");
        if collide {
            let returned_id = if uppercase {
                fresh_sid.to_uppercase()
            } else {
                fresh_sid.clone()
            };
            std::fs::write(dir.0.join("sibling-id"), &returned_id).unwrap();
        }
        std::fs::write(dir.0.join(marker), "").unwrap();

        let child = ask(&mut drawer, &parent, 1, "Withheld question");
        let events = turn_events(&mut drawer, &child, 1);
        assert!(
            matches!(events.last().unwrap()["event"].as_str(), Some("failed" | "interrupted")),
            "{case} {events:?}"
        );
        assert!(!dir.0.join("reviews").exists(), "{case}");
        assert!(archive_attempted(&dir.0).is_empty(), "{case}");
        assert!(archived(&dir.0).is_empty(), "{case}");

        if collide {
            std::fs::remove_file(dir.0.join("sibling-id")).unwrap();
        }
        std::fs::remove_file(dir.0.join(marker)).unwrap();
        std::fs::remove_file(&hold_start).unwrap();

        let fresh_events = turn_events(&mut person, &fresh, fresh_turn);
        assert_eq!(text_of(&fresh_events), "answered", "{case} {fresh_events:?}");

        if collide {
            let (_, next_fresh) = send(&mut person, Some(&fresh), "still alive");
            assert_eq!(
                text_of(&turn_events(&mut person, &fresh, next_fresh)),
                "answered",
                "{case}"
            );
            assert!(archive_attempted(&dir.0).is_empty(), "{case}");
            assert!(archived(&dir.0).is_empty(), "{case}");
        } else {
            crate::common::wait_until("saved Side fork archived after competing start resolves", || {
                archived(&dir.0) == vec![format!("native-{child}")]
            });
            assert_eq!(archive_attempted(&dir.0), vec![format!("native-{child}")], "{case}");
            let (_, next_fresh) = send(&mut person, Some(&fresh), "still alive");
            assert_eq!(
                text_of(&turn_events(&mut person, &fresh, next_fresh)),
                "answered",
                "{case}"
            );
        }
    }
}

#[test]
fn a_side_from_a_selection_is_titled_by_its_question_or_the_quoted_words() {
    let dir = TempDir::new();
    let (_lever, mut drawer, parent) = setup(&dir.0);
    let cases = [
        (
            "> [the dates](crowbar-thread://t-1#turn-1)\n\nWhich year?",
            "Which year?",
        ),
        (
            "> See [the dates](crowbar-thread://t-1#turn-1) here",
            "See the dates here",
        ),
        ("```rust\nfn main() {}\n```", "fn main() {}"),
        ("Plain question", "Plain question"),
    ];
    for (key, (text, title)) in cases.into_iter().enumerate() {
        let child = ask(&mut drawer, &parent, key + 1, text);
        turn_events(&mut drawer, &child, 1);
        let listed = call(&mut drawer, json!({"op":"list"}))["threads"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["thread"] == child)
            .unwrap()["title"]
            .clone();
        assert_eq!(listed, title, "{text}");
    }
}

#[test]
fn a_question_side_could_not_answer_is_sent_again_in_side_alone() {
    let dir = TempDir::new();
    let (_lever, mut drawer, parent) = setup(&dir.0);
    let child = ask(&mut drawer, &parent, 1, "no network");
    let events = turn_events(&mut drawer, &child, 1);
    let failed = events.last().unwrap();
    assert_eq!(failed["failure"]["cause"], "unreachable", "{events:?}");
    assert_eq!(failed["retry"], json!({}));
    let again = json!({"op":"send","thread":child,"text":"","retry":{"turn":1}});
    let sent = call(&mut drawer, again.clone());
    assert_eq!((&sent["reply"], &sent["turn"]), (&json!("sent"), &json!(2)), "{sent}");
    assert_eq!(call(&mut drawer, again)["code"], "refused");
    turn_events(&mut drawer, &child, 2);
    let saved = resume(&mut drawer, &child);
    assert_eq!(saved["turns"][1]["message"], "no network");
    assert_eq!(saved["mode"], "unrestricted");
    assert_eq!(resume(&mut drawer, &parent)["turns"].as_array().unwrap().len(), 1);
}

#[test]
fn what_waits_behind_a_question_side_could_not_answer_follows_the_retried_one() {
    let dir = TempDir::new();
    let (_lever, mut drawer, parent) = setup(&dir.0);
    let child = ask(&mut drawer, &parent, 1, "answer the second time");
    crate::common::wait_until("Side to answer", || {
        resume(&mut drawer, &child)["turns"][0]["answer"] == "waiting"
    });
    let next = json!({"op":"send","thread":child,"text":"lose the network"});
    assert_eq!(call(&mut drawer, next)["reply"], "queued");
    crate::common::wait_until("the turn to fail", || {
        resume(&mut drawer, &child)["turns"][0]["state"] == "failed"
    });
    let failed = resume(&mut drawer, &child)["turns"].clone();
    assert_eq!(failed.as_array().unwrap().len(), 1, "{failed}");
    assert_eq!(failed[0]["failure"]["cause"], "unreachable", "{failed}");
    assert_eq!(failed[0]["queued"][0]["state"], "queued", "{failed}");
    let again = json!({"op":"send","thread":child,"text":"","retry":{"turn":1,"repeat":true}});
    assert_eq!(call(&mut drawer, again)["turn"], 2);
    crate::common::wait_until("the queued message to go", || {
        resume(&mut drawer, &child)["turns"][2]["message"] == "lose the network"
    });
    let saved = resume(&mut drawer, &child);
    assert_eq!(saved["turns"][1]["answer"], "Here again", "{saved}");
    assert_eq!(saved["mode"], "unrestricted");
    assert_eq!(resume(&mut drawer, &parent)["turns"].as_array().unwrap().len(), 1);
}
