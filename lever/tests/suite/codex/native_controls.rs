use super::*;
use crate::common::wait_until;

#[test]
fn only_the_selected_live_child_takes_the_persons_words_and_stop() {
    let dir = TempDir::new();
    let mut lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let (thread, _) = send(&mut peer, None, "network: helper starts, helper says, parent says");
    read_until(&mut peer, |v| v["event"] == "text");
    let resume_before = resume(&mut peer, &thread);
    let row = &resume_before["turns"][0]["subagents"][0];
    let controls = &row["controls"];
    assert_eq!(controls["stop"], true, "{row}");
    assert_eq!(controls["steer"], true);
    let mut request = json!({"op":"steer-subagent","thread":thread,"subagent":row["subagent"],"run":controls["run"],"text":"Read chapter two."});
    for (name, bad) in [
        ("thread", json!("other")),
        ("subagent", json!("worker")),
        ("run", json!(0)),
        ("text", json!("  ")),
        ("mode", json!("full-access")),
    ] {
        let mut stale = request.clone();
        stale[name] = bad;
        assert_eq!(call(&mut peer, stale)["reply"], "error", "{name}");
    }
    let mut drawer = handshake(&lever.surface);
    assert_eq!(call(&mut drawer, request.clone())["reply"], "ok");
    request["text"] = json!("wrong turn");
    assert_eq!(call(&mut peer, request.clone())["reply"], "error");
    let live = resume(&mut peer, &thread);
    let turn = &live["turns"][0];
    let messages = &turn["subagents"][0]["messages"];
    assert_eq!(messages[1]["role"], "person", "{messages}");
    assert_eq!(messages[1]["text"], "Read chapter two.");
    assert_eq!(messages.as_array().unwrap().len(), 2);
    assert!(!turn["steers"].to_string().contains("chapter"));
    assert!(!live.to_string().contains("wrong turn"));
    let stop = json!({"op":"stop-subagent","thread":thread,"subagent":row["subagent"],"run":controls["run"]});
    assert_eq!(call(&mut peer, stop.clone())["reply"], "ok");
    wait_until("the parent to hear about its stopped helper", || {
        std::fs::read_to_string(dir.0.join("notices")).is_ok_and(|text| text.contains("stopped"))
    });
    let notice = std::fs::read_to_string(dir.0.join("notices")).unwrap();
    assert!(notice.contains("stopped") && !notice.contains("chapter"), "{notice}");
    assert_eq!(std::fs::read_to_string(dir.0.join("interrupts")).unwrap(), "helper\n");
    let live = resume(&mut peer, &thread);
    assert_eq!(live["turns"][0]["state"], "working");
    assert_eq!(live["turns"][0]["subagents"][0]["state"], "stopped");
    assert_eq!(call(&mut peer, stop)["reply"], "error");
    assert_eq!(call(&mut peer, request)["reply"], "error");
    lever.kill_and_wait();
    let restarted = start(&dir.0);
    let mut peer = handshake(&restarted.surface);
    let saved = resume(&mut peer, &thread);
    let helper = &saved["turns"][0]["subagents"][0];
    assert_eq!(helper["state"], "stopped");
    assert_eq!(helper["messages"], *messages);
    assert!(helper.get("controls").is_none());
    assert!(!saved["turns"][0]["steers"].to_string().contains("chapter"));
}

#[test]
fn a_wider_stop_interrupts_the_parent_without_repeating_an_individual_helper_stop() {
    for numbered in [false, true] {
        let dir = TempDir::new();
        let hold = dir.0.join("hold-interrupt");
        let interrupts = dir.0.join("interrupts");
        std::fs::write(&hold, "").unwrap();
        let lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        let (thread, turn) = send(&mut peer, None, "network: helper starts, parent says");
        read_until(&mut peer, |v| v["event"] == "text");
        let before = resume(&mut peer, &thread);
        let helper = &before["turns"][0]["subagents"][0];
        let stop =
            json!({"op":"stop-subagent","thread":thread,"subagent":helper["subagent"],"run":helper["controls"]["run"]});
        assert_eq!(call(&mut peer, stop)["reply"], "ok");
        wait_until("Codex to receive the helper Stop", || {
            std::fs::read_to_string(&interrupts).is_ok_and(|log| log == "helper\n")
        });
        let mut stop = json!({"op":"stop","thread":thread});
        if numbered {
            stop["turn"] = json!(turn);
        }
        assert_eq!(call(&mut peer, stop)["reply"], "ok");
        std::fs::remove_file(hold).unwrap();
        assert_eq!(read_until(&mut peer, |v| v["event"] == "stopped")["thread"], thread);
        assert_eq!(std::fs::read_to_string(&interrupts).unwrap(), "helper\nparent\n");
        let saved = resume(&mut peer, &thread);
        assert_eq!(saved["turns"][0]["subagents"][0]["state"], "stopped", "{saved}");
    }
}

#[test]
fn a_subagents_stop_is_only_acknowledged_after_the_selected_run_is_saved() {
    for block_update in [false, true] {
        let dir = TempDir::new();
        let hold = dir.0.join("hold-interrupt");
        std::fs::write(&hold, "").unwrap();
        let mut lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        let (thread, _) = send(&mut peer, None, "network: helper starts, sibling starts, parent says");
        read_until(&mut peer, |v| v["event"] == "text");
        let before = resume(&mut peer, &thread);
        let helper = &before["turns"][0]["subagents"][0];
        let stop =
            json!({"op":"stop-subagent","thread":thread,"subagent":helper["subagent"],"run":helper["controls"]["run"]});
        let db = rusqlite::Connection::open(lever.database()).unwrap();
        db.execute_batch(
            "CREATE TRIGGER full BEFORE INSERT ON meta WHEN NEW.key GLOB 'stopping_subagent:*'
         BEGIN SELECT RAISE(ABORT,'full'); END",
        )
        .unwrap();
        if block_update {
            db.execute_batch(
                "CREATE TRIGGER untouchable BEFORE UPDATE ON subagents BEGIN SELECT RAISE(ABORT,'busy'); END",
            )
            .unwrap();
        }
        let reply = call(&mut peer, stop);
        assert_eq!(reply["code"], "storage-error", "{reply}");
        db.execute_batch("DROP TRIGGER full; DROP TRIGGER IF EXISTS untouchable")
            .unwrap();
        wait_until("the selected Stop to be saved before confirmation", || {
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM meta WHERE key='stopping_subagent:'||?1)",
                [helper["subagent"].as_str().unwrap()],
                |row| row.get::<_, bool>(0),
            )
            .unwrap()
        });
        lever.kill_and_wait();
        std::fs::remove_file(hold).unwrap();
        let restarted = start(&dir.0);
        let after = resume(&mut handshake(&restarted.surface), &thread);
        let turn = &after["turns"][0];
        assert_eq!(turn["state"], "interrupted");
        assert_eq!(turn["subagents"][0]["state"], "stopped");
        assert_eq!(turn["subagents"][1]["state"], "interrupted");
    }
}

#[test]
fn a_refused_individual_stop_is_cleared_even_while_helper_status_writes_fail() {
    let dir = TempDir::new();
    let mut lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let (thread, _) = send(&mut peer, None, "network: helper starts, parent says");
    read_until(&mut peer, |v| v["event"] == "text");
    let before = resume(&mut peer, &thread);
    let helper = &before["turns"][0]["subagents"][0];
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.execute_batch("CREATE TRIGGER untouchable BEFORE UPDATE ON subagents BEGIN SELECT RAISE(ABORT,'busy'); END")
        .unwrap();
    std::fs::write(dir.0.join("unsupported"), "turn/interrupt\n").unwrap();
    let stop =
        json!({"op":"stop-subagent","thread":thread,"subagent":helper["subagent"],"run":helper["controls"]["run"]});
    let mut other = handshake(&lever.surface);
    let reply = call(&mut other, stop);
    assert_eq!(reply["reply"], "ok", "{reply}");
    wait_until("the helper to decline Stop", || {
        let live = resume(&mut other, &thread);
        let controls = &live["turns"][0]["subagents"][0]["controls"];
        controls["stop"] == false && controls["stopping"] != true && controls["reason"].is_string()
    });
    write_frame(&mut peer, &json!({"op":"resume","thread":thread})).unwrap();
    let mut changes = Vec::new();
    read_until(&mut peer, |frame| {
        if frame["event"] == "subagent" && frame["subagent"] == helper["subagent"] {
            changes.push(frame["controls"].clone());
        }
        frame.get("reply").is_some()
    });
    db.execute_batch("DROP TRIGGER untouchable").unwrap();
    lever.kill_and_wait();
    let restarted = start(&dir.0);
    let after = resume(&mut handshake(&restarted.surface), &thread);
    let turn = &after["turns"][0];
    assert_eq!(turn["state"], "interrupted");
    assert_eq!(changes.len(), 2, "{changes:?}");
    assert_eq!(changes[0]["stopping"], true);
    assert_eq!(changes[1]["stop"], false);
    assert_ne!(changes[1]["stopping"], true);
    assert_eq!(turn["subagents"][0]["state"], "interrupted");
}

#[test]
fn a_stop_that_reaches_a_nested_helper_on_its_first_turn_outlasts_lever() {
    let dir = TempDir::new();
    std::fs::write(dir.0.join("late-reader"), "early").unwrap();
    let mut lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let input = "network: helper starts, sibling starts, nested announced, parent says";
    let (thread, _) = send(&mut peer, None, input);
    read_until(&mut peer, |v| v["event"] == "text");
    let mut other = handshake(&lever.surface);
    let before = resume(&mut other, &thread);
    let helper = &before["turns"][0]["subagents"][0];
    let stop =
        json!({"op":"stop-subagent","thread":thread,"subagent":helper["subagent"],"run":helper["controls"]["run"]});
    assert_eq!(call(&mut other, stop)["reply"], "ok");
    read_until(&mut peer, |v| v["event"] == "subagent" && v["state"] == "stopped");
    std::fs::write(dir.0.join("start-reader"), "").unwrap();
    read_until(&mut peer, |v| v["event"] == "text" && v["text"] == "Late start.");
    assert_eq!(
        resume(&mut other, &thread)["turns"][0]["subagents"][2]["state"],
        "working"
    );
    lever.kill_and_wait();
    let restarted = start(&dir.0);
    let saved = resume(&mut handshake(&restarted.surface), &thread);
    let rows = &saved["turns"][0]["subagents"];
    let states = [0, 1, 2].map(|n| rows[n]["state"].as_str().unwrap());
    assert_eq!(states, ["stopped", "interrupted", "stopped"], "{rows}");
}

#[test]
fn a_late_reader_of_a_stopped_helper_loses_tools_and_receives_its_own_interrupt() {
    for (announcement, input) in [
        ("late", "network: helper starts, sibling starts, parent says"),
        (
            "early",
            "network: helper starts, sibling starts, nested announced, parent says",
        ),
    ] {
        let dir = TempDir::new();
        std::fs::write(dir.0.join("late-reader"), announcement).unwrap();
        let lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        let (thread, _) = send(&mut peer, None, input);
        read_until(&mut peer, |v| v["event"] == "text");
        let mut other = handshake(&lever.surface);
        let before = resume(&mut other, &thread);
        let helper = &before["turns"][0]["subagents"][0];
        let stop =
            json!({"op":"stop-subagent","thread":thread,"subagent":helper["subagent"],"run":helper["controls"]["run"]});
        assert_eq!(call(&mut other, stop)["reply"], "ok");
        read_until(&mut peer, |v| v["event"] == "subagent" && v["state"] == "stopped");
        if announcement == "late" {
            read_until(&mut peer, |v| v["event"] == "subagent" && v["title"] == "Late reader");
        } else {
            let reader = &before["turns"][0]["subagents"][2];
            assert_eq!(reader["title"], "Late reader");
            assert!(reader.get("controls").is_none(), "{reader}");
        }
        std::fs::write(dir.0.join("start-reader"), "").unwrap();
        read_until(&mut peer, |v| v["event"] == "text" && v["text"] == "Late start.");
        let during = resume(&mut other, &thread);
        std::fs::write(dir.0.join("check-access"), "").unwrap();
        read_until(&mut peer, |v| v["event"] == "text" && v["text"] == "Access checked.");
        assert_eq!(
            std::fs::read_to_string(dir.0.join("access-after-stop")).unwrap(),
            "[true, false]"
        );
        assert!(during["turns"][0]["subagents"][2].get("controls").is_none(), "{during}");
        read_until(&mut peer, |v| {
            v["event"] == "subagent" && v["state"] == "stopped" && v["title"] == "Late reader"
        });
        let after = resume(&mut other, &thread);
        let turn = &after["turns"][0];
        let rows = &turn["subagents"];
        assert_eq!(turn["state"], "working");
        assert_eq!(rows[0]["state"], "stopped");
        assert_eq!(rows[1]["state"], "working");
        assert_eq!(rows[1]["controls"]["steer"], true);
        assert_eq!(rows[2]["state"], "stopped");
        assert_eq!(
            std::fs::read_to_string(dir.0.join("interrupts")).unwrap(),
            "helper\nnested\n"
        );
    }
}

#[test]
fn an_unsupported_first_stop_notice_withdraws_messages_from_a_working_sibling() {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let (thread, _) = send(&mut peer, None, "network: helper starts, sibling starts, parent says");
    read_until(&mut peer, |v| v["event"] == "text");
    let mut other = handshake(&lever.surface);
    let before = resume(&mut other, &thread);
    let helper = &before["turns"][0]["subagents"][0];
    let sibling = &before["turns"][0]["subagents"][1];
    assert_eq!(sibling["controls"]["steer"], true);
    std::fs::write(dir.0.join("unsupported"), "turn/steer\n").unwrap();
    let stop =
        json!({"op":"stop-subagent","thread":thread,"subagent":helper["subagent"],"run":helper["controls"]["run"]});
    assert_eq!(call(&mut other, stop)["reply"], "ok");
    let mut controls = Value::Null;
    read_until(&mut peer, |v| {
        if v["event"] == "subagent" && v["subagent"] == sibling["subagent"] {
            controls = v["controls"].clone();
        }
        v["event"] == "text" && v["text"] == "Notice refused."
    });
    assert_eq!(controls["steer"], false, "{controls}");
    assert_eq!(controls["stop"], true);
    let reason = controls["reason"].as_str().unwrap();
    assert!(reason.contains("notify") && reason.contains("parent"), "{reason}");
    let saved = resume(&mut other, &thread);
    let turn = &saved["turns"][0];
    assert_eq!(turn["state"], "working");
    assert_eq!(turn["subagents"][0]["state"], "stopped");
    assert_eq!(turn["subagents"][1]["controls"], controls);
    let stale = json!({"op":"steer-subagent","thread":thread,"subagent":sibling["subagent"],
        "run":sibling["controls"]["run"],"text":"Check the index."});
    assert_eq!(call(&mut other, stale)["reply"], "error");
    assert_eq!(
        std::fs::read_to_string(dir.0.join("refused-methods")).unwrap(),
        "turn/steer\n"
    );
    assert!(!dir.0.join("notices").exists());
}

#[test]
fn stop_warns_when_codex_cannot_notify_the_parent() {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let (thread, _) = send(&mut peer, None, "network: helper starts, helper says, parent says");
    read_until(&mut peer, |v| v["event"] == "text");
    let mut other = handshake(&lever.surface);
    let before = resume(&mut other, &thread);
    let helper = &before["turns"][0]["subagents"][0];
    std::fs::write(dir.0.join("unsupported"), "turn/steer\n").unwrap();
    let request = json!({"op":"steer-subagent","thread":thread,"subagent":helper["subagent"],
        "run":helper["controls"]["run"],"text":"Check the index."});
    assert_eq!(call(&mut other, request)["reply"], "error");
    let update = read_until(&mut peer, |v| {
        v["event"] == "subagent" && v["controls"]["steer"] == false
    });
    let controls = &update["controls"];
    assert_eq!(controls["stop"], true);
    assert_eq!(
        resume(&mut other, &thread)["turns"][0]["subagents"][0]["controls"],
        *controls
    );
    let terminal = promotion::terminal(&dir.0, &lever);
    let (ok, shown) = terminal(&["subagent", &thread, helper["subagent"].as_str().unwrap()], "");
    let reason = controls["reason"].as_str().unwrap();
    assert!(
        ok && shown
            .split_once("stop-subagent")
            .is_some_and(|(before, _)| before.contains(reason)),
        "{shown}"
    );
    let stop = json!({"op":"stop-subagent","thread":thread,"subagent":helper["subagent"],"run":controls["run"]});
    assert_eq!(call(&mut other, stop)["reply"], "ok");
    read_until(&mut peer, |v| v["event"] == "subagent" && v["state"] == "stopped");
    let live = resume(&mut other, &thread);
    assert_eq!(live["turns"][0]["state"], "working");
    assert_eq!(std::fs::read_to_string(dir.0.join("interrupts")).unwrap(), "helper\n");
    assert_eq!(
        std::fs::read_to_string(dir.0.join("refused-methods")).unwrap(),
        "turn/steer\n"
    );
    assert!(!dir.0.join("notices").exists());
    assert!(
        reason.contains("messages") && reason.contains("notify") && reason.contains("parent"),
        "{reason}"
    );
}

#[test]
fn focused_terminal_reads_and_messages_one_subagent_and_uses_its_own_stop() {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let terminal = promotion::terminal(&dir.0, &lever);
    let mut peer = handshake(&lever.person);
    let (thread, _) = send(&mut peer, None, "network: helper starts, helper says, parent says");
    read_until(&mut peer, |v| v["event"] == "text");
    let saved = resume(&mut peer, &thread);
    let row = &saved["turns"][0]["subagents"][0];
    let id = row["subagent"].as_str().unwrap();
    let run = row["controls"]["run"].to_string();
    let (ok, shown) = terminal(&["subagent", &thread, id], "Check the index.\n");
    assert!(
        ok && shown.contains("Still here.") && !shown.contains("network: helper"),
        "{shown}"
    );
    let (ok, shown) = terminal(&["subagent", &thread, id], "");
    assert!(
        ok && shown.contains("[you] Check the index.") && shown.contains(&format!("stop-subagent {thread} {id} {run}")),
        "{shown}"
    );
    assert!(!terminal(&["stop-subagent", &thread, id, "0"], "").0);
    assert!(terminal(&["steer-subagent", &thread, id, &run, "Check the next page."], "").0);
    assert!(terminal(&["stop-subagent", &thread, id, &run], "").0);
    read_until(&mut peer, |v| v["event"] == "subagent" && v["state"] == "stopped");
    let (ok, shown) = terminal(&["subagent", &thread, id], "");
    assert!(
        ok && shown.contains("[you] Check the next page.") && !shown.contains("stop-subagent"),
        "{shown}"
    );
    assert_eq!(resume(&mut peer, &thread)["turns"][0]["state"], "working");
}

#[test]
fn a_previous_helper_turn_cannot_steer_or_stop_a_later_turn_of_the_same_helper() {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "network: helper starts, helper says, parent ends");
    turn_events(&mut peer, &thread, turn);
    let before = resume(&mut peer, &thread);
    let prior = &before["turns"][0]["subagents"][0]["controls"]["run"];
    assert!(prior.is_u64());
    send(
        &mut peer,
        Some(&thread),
        "network: helper ends, parent follows, helper continues, helper says, parent says",
    );
    read_until(&mut peer, |v| v["event"] == "text");
    let live = resume(&mut peer, &thread);
    let current = live["turns"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|turn| turn["subagents"].as_array().into_iter().flatten())
        .find(|row| row["state"] == "working")
        .unwrap();
    let fresh = &current["controls"]["run"];
    assert!(fresh.is_u64() && fresh != prior, "{current}");
    let mut stale = json!({"op":"stop-subagent","thread":thread,"subagent":current["subagent"],"run":prior});
    assert_eq!(call(&mut peer, stale.clone())["reply"], "error");
    stale["op"] = json!("steer-subagent");
    stale["text"] = json!("Check the map.");
    assert_eq!(call(&mut peer, stale.clone())["reply"], "error");
    stale["run"] = fresh.clone();
    assert_eq!(call(&mut peer, stale)["reply"], "ok");
    assert!(!dir.0.join("interrupts").exists());
}

#[test]
fn unsupported_methods_withdraw_only_the_affected_live_controls() {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let mut watcher = handshake(&lever.person);
    let (thread, _) = send(&mut watcher, None, "network: helper starts, helper says, parent says");
    read_until(&mut watcher, |v| v["event"] == "text");
    let opened = resume(&mut watcher, &thread);
    let row = &opened["turns"][0]["subagents"][0];
    let mut peer = handshake(&lever.surface);
    std::fs::write(dir.0.join("unsupported"), "turn/steer\nturn/interrupt\n").unwrap();
    let target = json!({"thread":thread,"subagent":row["subagent"],"run":row["controls"]["run"]});
    let mut steer = target.clone();
    steer["op"] = json!("steer-subagent");
    steer["text"] = json!("Check the last page.");
    assert_eq!(call(&mut peer, steer.clone())["reply"], "error");
    write_frame(&mut watcher, &json!({"op":"resume","thread":thread})).unwrap();
    let mut live = Value::Null;
    let saved = read_until(&mut watcher, |v| {
        if v["event"] == "subagent" && v["subagent"] == row["subagent"] {
            live = v["controls"].clone();
        }
        v.get("reply").is_some()
    });
    assert_eq!(live["steer"], false, "No live withdrawal of messages: {live}");
    assert_eq!(live["stop"], true);
    assert!(live["reason"].is_string());
    assert_eq!(saved["turns"][0]["subagents"][0]["controls"], live);
    assert!(!saved.to_string().contains("Check the last page."));
    let mut stop = target;
    stop["op"] = json!("stop-subagent");
    assert_eq!(call(&mut peer, stop.clone())["reply"], "ok");
    let withdrawn = read_until(&mut watcher, |v| {
        v["event"] == "subagent"
            && v["subagent"] == row["subagent"]
            && v["controls"]["stop"] == false
            && v["controls"]["stopping"] != true
    });
    assert_eq!(withdrawn["controls"]["steer"], false);
    assert!(withdrawn["controls"]["reason"].is_string());
    assert_eq!(call(&mut peer, stop)["reply"], "error");
    assert_eq!(call(&mut peer, steer)["reply"], "error");
    let saved = resume(&mut watcher, &thread);
    assert_eq!(saved["turns"][0]["state"], "working");
    assert_eq!(saved["turns"][0]["subagents"][0]["state"], "working");
    assert_eq!(
        std::fs::read_to_string(dir.0.join("refused-methods")).unwrap(),
        "turn/steer\nturn/interrupt\n"
    );
    assert!(!dir.0.join("notices").exists());
}

#[test]
fn a_child_acknowledgment_after_parent_completion_still_records_the_persons_message() {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "network: helper starts, helper says, parent says");
    read_until(&mut peer, |v| v["event"] == "text");
    let before = resume(&mut peer, &thread);
    let row = &before["turns"][0]["subagents"][0];
    let mut other = handshake(&lever.surface);
    let text = "Finish the parent before confirming.";
    let ack = call(
        &mut other,
        json!({"op":"steer-subagent","thread":thread,
        "subagent":row["subagent"],"run":row["controls"]["run"],"text":text}),
    );
    assert_eq!(ack["reply"], "ok", "{ack}");
    turn_events(&mut peer, &thread, turn);
    let saved = resume(&mut other, &thread);
    let finished = &saved["turns"][0];
    assert_eq!(finished["state"], "done");
    let child = &finished["subagents"][0];
    assert_eq!(child["state"], "working");
    assert_eq!(child["messages"][1]["role"], "person");
    assert_eq!(child["messages"][1]["text"], text);
    assert!(!finished["steers"].to_string().contains(text));
}

#[test]
fn a_helper_waiting_for_its_launch_shows_no_controls_until_it_has_an_owner() {
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "network: helper starts, helper ends, parent ends");
    turn_events(&mut peer, &thread, turn);
    let (_, turn) = send(
        &mut peer,
        Some(&thread),
        "network: helper continues, helper says, parent follows, parent ends",
    );
    let mut events = Vec::new();
    read_until(&mut peer, |v| {
        if v["event"] == "subagent" && v["state"] == "working" {
            events.push(v.clone());
        }
        v["event"] == "done" && v["turn"] == turn
    });
    assert!(events.len() >= 2, "{events:?}");
    assert!(events[0].get("controls").is_none(), "{events:?}");
    let resolved = events.last().unwrap();
    assert_eq!(resolved["subagent"], events[0]["subagent"]);
    assert_eq!(resolved["controls"]["stop"], true, "{events:?}");
    assert_eq!(resolved["controls"]["steer"], true);
    let saved = resume(&mut peer, &thread);
    assert_eq!(saved["turns"][1]["subagents"][0]["controls"], resolved["controls"]);
}

fn stop_sender(dir: &TempDir, steps: &str, after: &str) -> (RunningLever, UnixStream, String, rusqlite::Connection) {
    std::fs::write(dir.0.join("hold-interrupt"), "").unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "network: helper starts, helper ends, parent ends");
    turn_events(&mut peer, &thread, turn);
    let input = format!("network: sibling starts, helper continues, {steps}, parent says, sibling follows{after}");
    send(&mut peer, Some(&thread), &input);
    read_until(&mut peer, |v| v["event"] == "text" && v["text"] == "Still here. ");
    let mut other = handshake(&lever.surface);
    let before = resume(&mut other, &thread);
    let sender = &before["turns"][1]["subagents"][0];
    assert_eq!(sender["title"], "Sibling", "{before}");
    let stop =
        json!({"op":"stop-subagent","thread":thread,"subagent":sender["subagent"],"run":sender["controls"]["run"]});
    assert_eq!(call(&mut other, stop)["reply"], "ok");
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    (lever, peer, thread, db)
}

fn block_reader_stop(db: &rusqlite::Connection) {
    db.execute_batch(
        "CREATE TRIGGER full BEFORE INSERT ON meta
         WHEN NEW.key = (SELECT 'stopping_subagent:' || id FROM subagents WHERE title='Reader' AND state='working')
         BEGIN SELECT RAISE(ABORT,'full'); END;",
    )
    .unwrap();
}

fn name_sender(dir: &TempDir, peer: &mut UnixStream) {
    std::fs::write(dir.0.join("name-sender"), "").unwrap();
    let named = read_until(peer, |v| {
        matches!(v["event"].as_str(), Some("done" | "failed" | "stopped" | "interrupted"))
            || v["event"] == "text" && v["text"] == "Sender named."
    });
    assert_eq!(named["text"], "Sender named.", "{named}");
}

#[test]
fn a_stopped_sender_stops_nested_helpers_when_their_launcher_is_identified() {
    for (steps, launcher_state, retry) in [
        ("nested named", "stopped", true),
        ("nested named, helper ends", "done", true),
        ("nested named", "stopped", false),
        ("nested named, helper ends", "done", false),
    ] {
        let dir = TempDir::new();
        let (mut lever, mut peer, thread, db) = stop_sender(&dir, steps, "");
        let mut other = handshake(&lever.surface);
        if retry {
            block_reader_stop(&db);
        }
        name_sender(&dir, &mut peer);
        if retry {
            let owners = || {
                db.query_row(
                    "SELECT count(*) FROM subagents WHERE title='Reader' AND owner_turn=2",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap()
            };
            assert_eq!(owners(), 0);
            let live = resume(&mut other, &thread);
            assert_eq!(live["turns"][1]["state"], "working", "{live}");
            db.execute_batch("DROP TRIGGER full").unwrap();
            wait_until("the reader to gain its stopped owner", || owners() == 1);
        }
        let during = resume(&mut other, &thread);
        let reader = &during["turns"][1]["subagents"][2];
        assert_eq!(reader["title"], "Reader", "{during}");
        assert!(reader.get("controls").is_none(), "{reader}");
        lever.kill_and_wait();
        let restarted = start(&dir.0);
        let saved = resume(&mut handshake(&restarted.surface), &thread);
        let rows = &saved["turns"][1]["subagents"];
        let states = [0, 1, 2].map(|n| rows[n]["state"].as_str().unwrap());
        assert_eq!(states, ["stopped", launcher_state, "stopped"], "{rows}");
    }
}

#[test]
fn replacing_a_helper_in_the_same_read_keeps_its_original_launchers_stop() {
    let dir = TempDir::new();
    let (mut lever, mut peer, thread, db) = stop_sender(&dir, "nested named, helper ends", "");
    std::fs::write(dir.0.join("replace-helper"), "").unwrap();
    std::fs::write(dir.0.join("name-sender"), "").unwrap();
    read_until(&mut peer, |v| {
        v["event"] == "subagent" && v["title"] == "Subagent" && v["state"] == "working"
    });
    let live = resume(&mut handshake(&lever.surface), &thread);
    let rows = &live["turns"][1]["subagents"];
    assert_eq!(rows[2]["title"], "Reader", "{rows}");
    assert_eq!(rows[1]["state"], "working", "{rows}");
    assert_eq!(rows[1]["controls"]["stop"], true, "{rows}");
    let pending: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM meta WHERE key='stopping_subagent:' || id)
             FROM subagents WHERE title='Reader'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(pending, "{rows}");
    lever.kill_and_wait();
    let restarted = start(&dir.0);
    let saved = resume(&mut handshake(&restarted.surface), &thread);
    let rows = &saved["turns"][1]["subagents"];
    let states = [0, 1, 2].map(|n| rows[n]["state"].as_str().unwrap());
    assert_eq!(states, ["stopped", "interrupted", "stopped"], "{rows}");
}

#[test]
fn a_late_child_of_a_stopped_helper_inherits_the_stop_during_launch_retry() {
    for (steps, retry) in [
        ("nested named", false),
        ("nested named, helper ends", false),
        ("nested named", true),
        ("nested named, helper ends", true),
    ] {
        let dir = TempDir::new();
        let (mut lever, mut peer, thread, db) = stop_sender(&dir, steps, ", late joins");
        if retry {
            block_reader_stop(&db);
        }
        name_sender(&dir, &mut peer);
        read_until(&mut peer, |v| v["event"] == "text" && v["text"] == "Late joined.");
        let (owner, stopping): (i64, bool) = db
            .query_row(
                "SELECT turn_number, EXISTS(SELECT 1 FROM meta WHERE key='stopping_subagent:' || s.id)
                 FROM subagents s WHERE title='Late'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(owner, 2);
        assert!(stopping, "the late child escaped Stop, {steps}, retry={retry}");
        if retry {
            db.execute_batch("DROP TRIGGER full").unwrap();
            wait_until("the launch to be saved", || {
                db.query_row(
                    "SELECT owner_turn IS 2 FROM subagents WHERE title='Reader'",
                    [],
                    |row| row.get(0),
                )
                .unwrap()
            });
        }
        lever.kill_and_wait();
        let restarted = start(&dir.0);
        let saved = resume(&mut handshake(&restarted.surface), &thread);
        let rows = saved["turns"][1]["subagents"].as_array().unwrap();
        let late = rows.iter().find(|r| r["title"] == "Late").unwrap();
        assert_eq!(late["state"], "stopped", "{saved}");
        if steps == "nested named" {
            assert_eq!(late["parent"], rows[1]["subagent"], "{rows:?}");
        }
    }
}

#[test]
fn a_helper_that_ends_during_launch_retry_is_never_announced_as_working_again() {
    let dir = TempDir::new();
    let (lever, mut peer, thread, db) = stop_sender(&dir, "nested named", "");
    block_reader_stop(&db);
    db.execute_batch(
        "CREATE TRIGGER busy BEFORE UPDATE OF state ON subagents
         WHEN OLD.title='Reader' AND NEW.state!='working' BEGIN SELECT RAISE(ABORT,'busy'); END;",
    )
    .unwrap();
    name_sender(&dir, &mut peer);
    std::fs::remove_file(dir.0.join("hold-interrupt")).unwrap();
    let ended = read_until(&mut peer, |v| {
        v["event"] == "subagent" && v["title"] == "Reader" && v["state"] == "stopped"
    });
    db.execute_batch("DROP TRIGGER full; DROP TRIGGER busy").unwrap();
    let retried = read_until(&mut peer, |v| {
        v["event"] == "subagent" && v["subagent"] == ended["subagent"]
    });
    assert_eq!(retried["state"], "stopped", "{retried}");
    let saved = resume(&mut handshake(&lever.surface), &thread);
    assert_eq!(saved["turns"][1]["subagents"][2]["state"], "stopped", "{saved}");
}
