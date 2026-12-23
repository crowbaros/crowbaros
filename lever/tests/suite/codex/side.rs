use super::*;

fn request(parent: &str, key: usize, text: &str) -> Value {
    json!({"op":"ask-side","source":{"thread":parent,"instance":"fixture","cwd":"/tmp",
        "model":"fixture","effort":"high","project":null},"draft_key":format!("{key:032x}"),"text":text})
}

pub(super) fn setup(dir: &Path) -> (RunningLever, UnixStream, String) {
    std::fs::write(dir.join("with-forks"), "").unwrap();
    let (lever, _, parent) = review_parent(dir);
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

#[test]
fn a_side_asks_for_the_standard_speed_whatever_the_parent_runs_at_and_a_fork_keeps_it() {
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
    for change in [
        json!({"op":"send","thread":side,"switches":{"fast":true},"text":"Which speed?"}),
        json!({"op":"set-switch","thread":side,"switch":"fast","on":true}),
    ] {
        assert_eq!(call(&mut drawer, change.clone())["reply"], "error", "{change}");
    }
    assert!(resume(&mut drawer, &side).get("switches").is_none());
    let again = json!({"op":"set-switch","thread":parent,"switch":"fast","on":true});
    assert_eq!(call(&mut drawer, again)["reply"], "switches-set");
    let fork = call(&mut drawer, json!({"op":"fork-thread","thread":parent,"key":"copy"}));
    let fork = fork["thread"].as_str().unwrap_or_else(|| panic!("{fork}")).to_owned();
    assert_eq!(resume(&mut drawer, &fork)["switches"]["fast"], true);
    assert_eq!(speed(&mut drawer, &fork), "priority");
}

#[test]
fn native_side_is_read_only_and_has_its_own_session_and_no_delivery() {
    let dir = TempDir::new();
    let (mut lever, mut drawer, parent) = setup(&dir.0);
    let before = resume(&mut drawer, &parent);
    let child = ask(&mut drawer, &parent, 1, "Why?");
    let events = turn_events(&mut drawer, &child, 1);
    assert_eq!(text_of(&events), "answered", "{events:?}");
    let saved = resume(&mut drawer, &child);
    assert_eq!(
        saved["side"],
        json!({"thread":parent,"turn":1,"independent":false,"context":"native"}),
        "{saved}"
    );
    assert!(saved.get("parent").is_none());
    assert_eq!(saved["mode"], "read-only+never");
    for field in ["cwd", "instance", "model", "effort"] {
        assert_eq!(saved[field], before[field], "{field}");
    }
    assert_eq!(std::fs::read_to_string(dir.0.join("access")).unwrap(), "readOnly/never");
    assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "Why?\n");
    let forked = history(&dir.0, &child);
    assert_eq!(forked.len(), 2);
    assert_eq!(forked[0], history(&dir.0, &parent)[0]);
    assert!(archive_attempted(&dir.0).is_empty());
    assert!(archived(&dir.0).is_empty());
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
    call(&mut drawer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    let sent = call(&mut drawer, json!({"op":"send","thread":child,"text":"Follow up"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    let events = turn_events(&mut drawer, &child, 2);
    assert_eq!(text_of(&events), "answered", "{events:?}");
    assert_eq!(
        std::fs::read_to_string(dir.0.join("reviews")).unwrap(),
        "Why?\nFollow up\n"
    );
    assert_eq!(resume(&mut drawer, &parent)["turns"], before["turns"]);
}

fn wait_for_text(peer: &mut UnixStream, thread: &str) {
    read_until(peer, |v| {
        v["thread"] == thread && v["event"] == "text" && v["text"] == "waiting"
    });
}

fn stop(peer: &mut UnixStream, thread: &str) {
    let reply = call(peer, json!({"op":"stop","thread":thread}));
    assert_eq!(reply["reply"], "ok", "{reply}");
    crate::common::wait_until("the stopped turn", || {
        resume(peer, thread)["turns"].as_array().unwrap().last().unwrap()["state"] == "stopped"
    });
}

#[test]
fn a_side_question_during_work_gets_a_snapshot_and_stop_follows_attachment() {
    let dir = TempDir::new();
    let (mut lever, mut drawer, parent) = setup(&dir.0);
    let mut main = handshake(&lever.person);
    send(&mut main, Some(&parent), "wait");
    wait_for_text(&mut main, &parent);
    let one = ask(&mut drawer, &parent, 1, "wait");
    wait_for_text(&mut drawer, &one);
    let saved = resume(&mut drawer, &one);
    assert_eq!(saved["side"]["context"], "handoff");
    assert_eq!(saved["side"]["turn"], 2);
    assert_eq!(saved["turns"][0]["message"], "wait");
    let prompt = std::fs::read_to_string(dir.0.join("reviews")).unwrap();
    assert!(prompt.starts_with("<thread-history>"), "{prompt}");
    assert!(
        prompt.contains("Private parent question") && prompt.contains("answered"),
        "{prompt}"
    );
    assert!(
        prompt.contains("Turn 2 (working)") && prompt.contains("Agent: waiting"),
        "{prompt}"
    );
    assert!(prompt.ends_with("</thread-history>\n\nwait\n"), "{prompt}");
    let two = ask(&mut drawer, &parent, 2, "wait");
    wait_for_text(&mut drawer, &two);
    stop(&mut drawer, &one);
    assert_eq!(resume(&mut main, &parent)["turns"][1]["state"], "working");
    assert_eq!(resume(&mut drawer, &two)["turns"][0]["state"], "working");
    let three = ask(&mut drawer, &parent, 3, "wait");
    wait_for_text(&mut drawer, &three);
    assert_eq!(
        call(&mut drawer, json!({"op":"promote-side","thread":three,"parent":one}))["code"],
        "refused"
    );
    let promotion = call(&mut drawer, json!({"op":"promote-side","thread":three,"parent":parent}));
    assert_eq!(promotion["reply"], "ok", "{promotion}");
    stop(&mut main, &parent);
    crate::common::wait_until("the attached Side to stop", || {
        resume(&mut drawer, &two)["turns"][0]["state"] == "stopped"
    });
    let record = resume(&mut drawer, &three);
    assert_eq!(record["turns"][0]["state"], "working");
    assert_eq!(record["mode"], "read-only+never");
    assert_eq!(record["side"]["independent"], true);
    stop(&mut drawer, &three);
    drop(drawer);
    drop(main);
    lever.kill_and_wait();
    let lever = start(&dir.0);
    let mut drawer = handshake(&lever.surface);
    for thread in [&one, &two, &three] {
        let saved = resume(&mut drawer, thread);
        assert_eq!(saved["side"]["thread"], parent);
        assert_eq!(saved["side"]["independent"], thread == &three);
        assert_eq!(saved["turns"][0]["state"], "stopped");
    }
    assert_eq!(resume(&mut drawer, &parent)["turns"].as_array().unwrap().len(), 2);
}

#[test]
fn unverified_history_or_an_unsupported_fork_uses_a_fresh_read_only_session() {
    for marker in [
        "foreign-text",
        "foreign-turn",
        "foreign-folder",
        "foreign-source",
        "unsupported-fork",
    ] {
        let dir = TempDir::new();
        let (_lever, mut drawer, parent) = setup(&dir.0);
        drawer
            .set_read_timeout(Some(std::time::Duration::from_secs(8)))
            .unwrap();
        std::fs::write(dir.0.join(marker), "").unwrap();
        let child = ask(&mut drawer, &parent, 1, "Explain");
        let events = turn_events(&mut drawer, &child, 1);
        assert_eq!(text_of(&events), "answered", "{marker} {events:?}");
        let saved = resume(&mut drawer, &child);
        assert_eq!(saved["side"]["context"], "handoff", "{marker}");
        assert_eq!(saved["mode"], "read-only+never");
        let prompt = std::fs::read_to_string(dir.0.join("reviews")).unwrap();
        assert!(prompt.contains("Private parent question") && prompt.contains("answered"));
        assert!(prompt.ends_with("</thread-history>\n\nExplain\n"));
        assert!(!prompt.contains("unverified"));
        assert!(
            std::fs::read_to_string(dir.0.join("review-sessions"))
                .unwrap()
                .ends_with("thread/start\n")
        );
        assert!(archive_attempted(&dir.0).is_empty(), "{marker}");
        assert!(archived(&dir.0).is_empty(), "{marker}");
    }
}

#[test]
fn a_fork_with_unexpected_history_tools_or_access_never_receives_the_question() {
    for (marker, should_archive) in [
        ("attached", true),
        ("alias", false),
        ("alias-upper", false),
        ("wrong-origin", false),
        ("missing-origin", false),
        ("null-origin", false),
        ("non-object-fork", false),
        ("bad-fork-turn", true),
        ("has-goal", true),
        ("goal-error", true),
        ("tools-error", true),
        ("unknown-origin", true),
        ("different-model", true),
        ("different-effort", true),
        ("extra-network", true),
        ("writable", true),
        ("active-tool", true),
        ("missing-server", true),
        ("unknown-tools", true),
        ("changed-during-check", true),
        ("helper-during-check", true),
        ("required-approval", false),
    ] {
        let dir = TempDir::new();
        let (_lever, mut drawer, parent) = setup(&dir.0);
        drawer
            .set_read_timeout(Some(std::time::Duration::from_secs(8)))
            .unwrap();
        std::fs::write(dir.0.join(marker), "").unwrap();
        let child = ask(&mut drawer, &parent, 1, "Withheld question");
        let events = turn_events(&mut drawer, &child, 1);
        assert!(
            matches!(events.last().unwrap()["event"].as_str(), Some("failed" | "interrupted")),
            "{marker} {events:?}"
        );
        assert!(!dir.0.join("reviews").exists(), "{marker}");
        assert_eq!(resume(&mut drawer, &parent)["turns"].as_array().unwrap().len(), 1);
        let expected = if should_archive {
            vec![format!("native-{child}")]
        } else {
            Vec::new()
        };
        assert_eq!(archived(&dir.0), expected, "{marker}");
        assert_eq!(archive_attempted(&dir.0), expected, "{marker}");
    }
}

#[test]
fn stop_for_access_during_side_check_with_archive_hang_withholds_the_question() {
    let dir = TempDir::new();
    let (mut lever, _, parent) = setup(&dir.0);
    lever.kill_and_wait();
    let lever = start(&dir.0);
    let mut drawer = handshake(&lever.surface);
    drawer
        .set_read_timeout(Some(std::time::Duration::from_secs(8)))
        .unwrap();
    call(&mut drawer, json!({"op":"instances"}));
    call(&mut drawer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));

    std::fs::write(dir.0.join("changed-during-check"), "").unwrap();
    std::fs::write(dir.0.join("archive-hang"), "").unwrap();
    let child = ask(&mut drawer, &parent, 1, "Withheld question");
    let events = turn_events(&mut drawer, &child, 1);
    assert!(
        matches!(events.last().unwrap()["event"].as_str(), Some("failed" | "interrupted")),
        "{events:?}"
    );
    assert!(!dir.0.join("reviews").exists());
    assert_eq!(resume(&mut drawer, &child)["side"]["context"], "checking");
    assert_eq!(archive_attempted(&dir.0), vec![format!("native-{child}")]);
    assert!(archived(&dir.0).is_empty());

    std::fs::remove_file(dir.0.join("archive-hang")).unwrap();
    let (_, turn) = send(&mut drawer, Some(&parent), "Continue");
    assert_eq!(text_of(&turn_events(&mut drawer, &parent, turn)), "answered");
    crate::common::wait_until("the resumed parent to archive the unused Side fork", || {
        !archived(&dir.0).is_empty()
    });
    assert_eq!(archived(&dir.0), vec![format!("native-{child}")]);
    assert_eq!(archive_attempted(&dir.0), vec![format!("native-{child}"); 2]);
    assert!(!dir.0.join("reviews").exists());
}

#[test]
fn access_violation_before_fork_reply_still_archives_the_created_fork_and_preserves_the_error() {
    for (marker, expected_message, should_archive) in [
        ("changed-before-fork-reply", "changed settings before identifying", true),
        ("helper-before-fork-reply", "started a helper", true),
        ("changed-before-fork-hang", "changed settings before identifying", false),
    ] {
        let dir = TempDir::new();
        let (_lever, mut drawer, parent) = setup(&dir.0);
        drawer
            .set_read_timeout(Some(std::time::Duration::from_secs(8)))
            .unwrap();
        std::fs::write(dir.0.join(marker), "").unwrap();
        let child = ask(&mut drawer, &parent, 1, "Withheld question");
        let events = turn_events(&mut drawer, &child, 1);
        let last = events.last().unwrap();
        assert_eq!(last["event"], "failed", "{marker} {events:?}");
        assert!(
            last["message"].as_str().unwrap_or_default().contains(expected_message),
            "{marker} {last}"
        );
        assert!(!dir.0.join("reviews").exists(), "{marker}");
        assert_eq!(resume(&mut drawer, &parent)["turns"].as_array().unwrap().len(), 1);
        let expected = if should_archive {
            vec![format!("native-{child}")]
        } else {
            Vec::new()
        };
        assert_eq!(archived(&dir.0), expected, "{marker}");
        assert_eq!(archive_attempted(&dir.0), expected, "{marker}");
    }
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
    assert!(!dir.0.join("review-opened").exists());
    let child = call(&mut drawer, ask)["thread"].as_str().unwrap().to_owned();
    turn_events(&mut drawer, &child, 1);
    for mut request in [
        json!({"op":"send","mode":"danger-full-access+never","text":"Wider"}),
        json!({"op":"send","text":"Another","model":"other"}),
        json!({"op":"send","text":"Another","effort":"low"}),
        json!({"op":"send","cwd":"/","text":"Another"}),
    ] {
        request["thread"] = json!(child);
        let reply = call(&mut drawer, request);
        assert_eq!(reply["reply"], "error", "{reply}");
    }
    assert_eq!(std::fs::read_to_string(dir.0.join("reviews")).unwrap(), "Question\n");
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
    call(&mut drawer, json!({"op":"instances"}));
    call(&mut drawer, json!({"op":"models","instance":"fixture","cwd":folder}));
    let mut ask = request(parent, 1, "Which edition?");
    ask["source"]["cwd"] = json!(folder);
    assert_eq!(call(&mut drawer, ask.clone())["code"], "refused");
    assert!(!dir.0.join("review-opened").exists());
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
    assert_eq!(saved["mode"], "read-only+never");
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
    let db = rusqlite::Connection::open(lever.state.join("lever.sqlite")).unwrap();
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
    assert_eq!(resume(&mut drawer, &child)["mode"], "read-only+never");
}

#[test]
fn a_saved_parent_without_a_verified_mode_needs_confirmation_before_side() {
    let dir = TempDir::new();
    let (lever, drawer, parent) = setup(&dir.0);
    let database = lever.state.join("lever.sqlite");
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
fn a_more_restrictive_parent_refuses_side_before_starting_any_child_session() {
    let dir = TempDir::new();
    let (lever, mut drawer, parent) = setup(&dir.0);
    let mut person = handshake(&lever.person);
    let (_, turn) = send(&mut person, Some(&parent), "tighten");
    assert_eq!(text_of(&turn_events(&mut person, &parent, turn)), "after settings");
    assert_eq!(resume(&mut drawer, &parent)["mode"], "read-only");
    let refused = call(&mut drawer, request(&parent, 1, "Withheld question"));
    assert_eq!(refused["code"], "refused", "{refused}");
    assert_eq!(
        refused["message"],
        "The parent thread allows sandbox requests. Side runs read-only without them. Ask in the parent to keep its current access."
    );
    assert_eq!(refused["request"], format!("{:032x}", 1));
    assert_eq!(
        call(&mut drawer, json!({"op":"list"}))["threads"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(!dir.0.join("review-opened").exists());
    assert!(!dir.0.join("reviews").exists());
}

#[test]
fn stopping_an_idle_parent_during_access_checks_never_delivers_the_pending_side_prompt() {
    let dir = TempDir::new();
    let (lever, mut drawer, parent) = setup(&dir.0);
    let mut person = handshake(&lever.person);
    let hold = dir.0.join("hold-review");
    std::fs::write(&hold, "").unwrap();
    let child = ask(&mut drawer, &parent, 1, "Withheld question");
    crate::common::wait_until("checking Side tools", || dir.0.join("checking-review").exists());
    assert_eq!(call(&mut person, json!({"op":"stop","thread":parent}))["reply"], "ok");
    std::fs::remove_file(hold).unwrap();
    crate::common::wait_until("the attached Side to stop", || {
        resume(&mut person, &child)["turns"][0]["state"] == "stopped"
    });
    assert_eq!(resume(&mut person, &parent)["turns"][0]["state"], "done");
    assert_eq!(resume(&mut person, &child)["side"]["context"], "checking");
    assert!(!dir.0.join("reviews").exists());
    crate::common::wait_until("the stopped Side fork to archive", || {
        archived(&dir.0) == vec![format!("native-{child}")]
    });
    assert_eq!(archive_attempted(&dir.0), vec![format!("native-{child}")]);
}

#[test]
fn failed_side_fork_during_competing_thread_start_archives_after_start_resolves() {
    for (case, marker, collide, uppercase) in [
        ("attached-orphan", "attached", false, false),
        ("access-orphan", "changed-during-check", false, false),
        ("attached-collision-exact", "attached", true, false),
        ("attached-collision-upper", "attached", true, true),
    ] {
        let dir = TempDir::new();
        let (lever, mut drawer, parent) = setup(&dir.0);
        let mut person = handshake(&lever.person);
        drawer
            .set_read_timeout(Some(std::time::Duration::from_secs(8)))
            .unwrap();
        person
            .set_read_timeout(Some(std::time::Duration::from_secs(8)))
            .unwrap();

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
fn a_side_whose_session_cannot_be_confirmed_names_a_read_only_session() {
    let dir = TempDir::new();
    let (_lever, mut drawer, parent) = setup(&dir.0);
    std::fs::write(dir.0.join("extra-network"), "").unwrap();
    let child = ask(&mut drawer, &parent, 1, "Withheld question");
    let events = turn_events(&mut drawer, &child, 1);
    let last = events.last().unwrap();
    assert_eq!(last["event"], "failed", "{events:?}");
    let message = last["message"].as_str().unwrap();
    assert!(
        message.contains("Codex did not confirm the requested read-only session."),
        "{message}"
    );
    assert!(!message.contains("review"), "{message}");
}

#[test]
fn a_question_side_could_not_answer_is_sent_again_in_side_alone() {
    let dir = TempDir::new();
    let (_lever, mut drawer, parent) = setup(&dir.0);
    let before = resume(&mut drawer, &parent)["turns"].clone();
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
    assert_eq!(saved["mode"], "read-only+never");
    assert_eq!(resume(&mut drawer, &parent)["turns"], before);
}

#[test]
fn what_waits_behind_a_question_side_could_not_answer_follows_the_retried_one() {
    let dir = TempDir::new();
    let (_lever, mut drawer, parent) = setup(&dir.0);
    let before = resume(&mut drawer, &parent)["turns"].clone();
    let child = ask(&mut drawer, &parent, 1, "answer the second time");
    crate::common::wait_within(std::time::Duration::from_secs(5), "Side to answer", || {
        resume(&mut drawer, &child)["turns"][0]["answer"] == "waiting"
    });
    let next = json!({"op":"send","thread":child,"text":"lose the network"});
    assert_eq!(call(&mut drawer, next)["reply"], "queued");
    crate::common::wait_within(std::time::Duration::from_secs(5), "the turn to fail", || {
        resume(&mut drawer, &child)["turns"][0]["state"] == "failed"
    });
    let failed = resume(&mut drawer, &child)["turns"].clone();
    assert_eq!(failed.as_array().unwrap().len(), 1, "{failed}");
    assert_eq!(failed[0]["failure"]["cause"], "unreachable", "{failed}");
    assert_eq!(failed[0]["queued"][0]["state"], "queued", "{failed}");
    let again = json!({"op":"send","thread":child,"text":"","retry":{"turn":1,"repeat":true}});
    assert_eq!(call(&mut drawer, again)["turn"], 2);
    crate::common::wait_within(std::time::Duration::from_secs(5), "the queued message to go", || {
        resume(&mut drawer, &child)["turns"][2]["message"] == "lose the network"
    });
    let saved = resume(&mut drawer, &child);
    assert_eq!(saved["turns"][1]["answer"], "Here again", "{saved}");
    assert_eq!(saved["mode"], "read-only+never");
    assert_eq!(resume(&mut drawer, &parent)["turns"], before);
}
