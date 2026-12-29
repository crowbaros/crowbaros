use super::*;

mod recovery;

fn start_acp(dir: &TempDir, modes: bool, prefix: &str) -> RunningLever {
    let script = crate::common::write_script(
        &dir.0,
        &json!({
            "load_session":false, "session_prefix":prefix,"modes":modes,"mode_values":["ask-first","full-access"],
            "models":[{"id":"editor","name":"Editor"}], "default_model":"editor",
            "turns":[{"match":"","steps":[{"kind":"title","title":"Editing a manuscript"},{"kind":"text","text":"Ready."}]}]
        }),
    );
    let instance = json!({"id":"editor","name":"Editor","kind":"acp","enabled":true,
            "program":crate::common::stub_bin(),"args":["--script",script,"--log",dir.0.join("editor.log")]});
    start_with_instances(&dir.0, vec![instance])
}

fn fresh_acp(dir: &TempDir, modes: bool) -> Project {
    let folder = dir.0.join("Draft");
    fs::create_dir(&folder).unwrap();
    let mut lever = start_acp(dir, modes, "original-");
    let mut peer = handshake(&lever.person);
    let project = call(&mut peer, json!({"op":"open-project","path":folder}))["project"].clone();
    let first = call(
        &mut peer,
        json!({"op":"send","conversation":project,"project":project,"cwd":folder,
        "instance":"editor","mode":"ask-first","draft_key":"first","text":"Unrelated earlier message"}),
    );
    assert_eq!(first["reply"], "sent", "{first}");
    let thread = first["thread"].as_str().unwrap();
    assert_eq!(text_of(&turn_events(&mut peer, thread, 1)), "Ready.");
    let added = call(
        &mut peer,
        json!({"op":"change-goal","version":1,"project":project,"thread":thread,
        "key":format!("{:032x}",1),"change":{"kind":"add","turn":1,"text":"Prepare the proof","stop_when":"Stop before printing"}}),
    );
    assert_eq!(added["reply"], "goal-changed", "{added}");
    lever.kill_and_wait();
    let lever = start_acp(dir, modes, "fresh-");
    Project {
        peer: handshake(&lever.person),
        lever,
        parent: thread.into(),
        goal: added["goal"]["goal"].clone(),
        project,
        folder,
    }
}

fn original_acp(modes: bool) {
    let dir = TempDir::new();
    let Project {
        lever: _lever,
        mut peer,
        parent,
        project,
        goal,
        ..
    } = fresh_acp(&dir, modes);
    let thread = parent.as_str();
    let mut explained = false;
    for (turn, text) in [(2, "What remains?"), (3, "Continue here")] {
        let sent = call(&mut peer, json!({"op":"send","thread":thread,"text":text}));
        assert_eq!(sent["turn"], turn, "{sent}");
        let events = turn_events(&mut peer, thread, turn);
        assert_eq!(text_of(&events), "Ready.", "{events:?}");
        explained |= events.iter().any(|event| {
            let text = event["text"].as_str().unwrap_or_default().to_lowercase();
            event["event"] == "note" && text.contains("goal") && text.contains("access")
        });
    }
    let received = crate::common::stub_prompts(&dir.0.join("editor.log"));
    let prompt = received.iter().find(|p| p.contains("What remains?")).unwrap();
    if modes {
        assert!(prompt.contains("Prepare the proof") && prompt.contains("Stop before printing"));
    } else {
        assert!(explained, "The person needs to know why the goal was withheld");
        assert_eq!(prompt, "What remains?");
        let page = call(
            &mut peer,
            json!({"op":"project-goals","version":1,"project":project,"thread":thread}),
        );
        assert_eq!(page["goals"][0]["goal"], goal);
        assert_eq!(page["goals"][0]["state"], "open");
    }
    assert!(!prompt.contains("<thread-history>") && !prompt.contains("Unrelated earlier message"));
    assert!(!prompt.contains("project_goal"));
    assert_eq!(received.last().unwrap(), "Continue here");
    let current = resume(&mut peer, thread);
    assert_eq!(current["session_instance"], "editor");
    assert_eq!(current["mode"], "ask-first");
}

#[test]
fn goal_handoff_a_fresh_session_on_the_original_acp_instance_receives_the_account_once() {
    original_acp(true);
}

#[test]
fn goal_handoff_recovery_an_acp_session_without_modes_can_continue_without_the_goal_account() {
    original_acp(false);
}

#[test]
fn goal_handoff_access_a_session_without_modes_explains_the_omitted_goals_only_once() {
    let dir = TempDir::new();
    let mut project = fresh_acp(&dir, false);
    let mut explanations = Vec::new();
    let mut send = |project: &mut Project, text: &str| {
        let sent = call(
            &mut project.peer,
            json!({"op":"send","thread":project.parent,"text":text}),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
        let turn = sent["turn"].as_u64().unwrap();
        let events = turn_events(&mut project.peer, &project.parent, turn);
        assert_eq!(text_of(&events), "Ready.", "{events:?}");
        for event in events {
            let text = event["text"].as_str().unwrap_or_default().to_lowercase();
            if event["event"] == "note" && text.contains("goal") && text.contains("access") {
                explanations.push(turn);
            }
        }
    };
    send(&mut project, "What remains?");
    send(&mut project, "Continue here");
    send(&mut project, "Check the title");
    project.lever.kill_and_wait();
    project.lever = start_acp(&dir, false, "second-");
    project.peer = handshake(&project.lever.person);
    send(&mut project, "Check the cover");
    send(&mut project, "Continue again");
    assert_eq!(
        crate::common::stub_prompts(&dir.0.join("editor.log")),
        [
            "Unrelated earlier message",
            "What remains?",
            "Continue here",
            "Check the title",
            "Check the cover",
            "Continue again"
        ]
    );
    assert_eq!(project.page()["goals"][0]["state"], "open");
    assert_eq!(explanations, [2, 5]);
}

#[test]
fn goal_handoff_revalidation_a_chosen_goal_requires_access_proof_and_explains_how_to_continue_without_it() {
    let dir = TempDir::new();
    let mut project = fresh_acp(&dir, false);
    let sent = call(
        &mut project.peer,
        json!({
            "op":"send","thread":project.parent,"conversation":project.project,"draft_key":"chosen","expected_mode":"ask-first",
            "workspace":{"type":"root","folder":project.folder},"text":"Check the selected proof",
            "goal":{"goal":project.goal,"expected_revision":1}
        }),
    );
    let failed = if sent["reply"] == "sent" {
        let events = turn_events(&mut project.peer, &project.parent, sent["turn"].as_u64().unwrap());
        let end = events.last().unwrap();
        assert_eq!(end["event"], "failed", "{events:?}");
        end.clone()
    } else {
        assert_eq!(sent["reply"], "error", "{sent}");
        sent
    };
    let ordinary = call(
        &mut project.peer,
        json!({"op":"send","thread":project.parent,"text":"Just talk here"}),
    );
    assert_eq!(ordinary["reply"], "sent", "{ordinary}");
    let events = turn_events(&mut project.peer, &project.parent, ordinary["turn"].as_u64().unwrap());
    assert_eq!(text_of(&events), "Ready.", "{events:?}");
    assert_eq!(
        crate::common::stub_prompts(&dir.0.join("editor.log")),
        ["Unrelated earlier message", "Just talk here"]
    );
    let page = project.page();
    assert_eq!(page["goals"][0]["goal"], project.goal);
    assert_eq!(page["goals"][0]["state"], "open");
    let reason = failed["message"].as_str().unwrap().to_lowercase();
    assert!(
        reason.contains("goal")
            && reason.contains("access")
            && ["confirm", "verify", "prove"].iter().any(|word| reason.contains(word)),
        "{reason}"
    );
    assert!(
        [
            "without",
            "choose another",
            "select another",
            "switch",
            "ordinary message",
            "deselect"
        ]
        .iter()
        .any(|word| reason.contains(word)),
        "{reason}"
    );
}

fn ordinary_history(remove: bool) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    if remove {
        let removed = call(
            &mut project.peer,
            json!({"op":"remove-project","project":project.project}),
        );
        assert_eq!(removed["reply"], "ok", "{removed}");
    } else {
        let finished = call(
            &mut project.peer,
            json!({"op":"change-goal","version":1,"project":project.project,"thread":project.parent,
                "key":format!("{:032x}",2),"change":{"kind":"finish","goal":project.goal,"expected_revision":1}}),
        );
        assert_eq!(finished["goal"]["state"], "finished", "{finished}");
    }
    let turn = open(&mut project.peer, &project.parent);
    let events = turn_events(&mut project.peer, &project.parent, turn);
    assert_eq!(text_of(&events), "answered", "{events:?}");
    let received = prompts(&other.0);
    assert_eq!(received.len(), 1);
    let prompt = &received[0];
    assert!(
        prompt.contains("<thread-history>") && prompt.contains("Earlier unrelated message"),
        "{prompt}"
    );
    assert!(!prompt.contains("Review the index") && !prompt.contains("Check the current project goals"));
}

#[test]
fn goal_handoff_a_finished_goal_leaves_the_ordinary_history_available() {
    ordinary_history(false);
}

#[test]
fn goal_handoff_removing_the_project_keeps_the_thread_movable_without_its_goals() {
    ordinary_history(true);
}

fn pinned_project(select_first: bool) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    if select_first {
        let finished = call(
            &mut project.peer,
            json!({"op":"change-goal","version":1,"project":project.project,"thread":project.parent,
                "key":format!("{:032x}",2),"change":{"kind":"finish","goal":project.goal,"expected_revision":1}}),
        );
        assert_eq!(finished["goal"]["state"], "finished", "{finished}");
    }
    select(&mut project.peer, &project.parent, "other", "fixture");
    if select_first {
        let reopened = call(
            &mut project.peer,
            json!({"op":"change-goal","version":1,"project":project.project,"thread":project.parent,
                "key":format!("{:032x}",3),"change":{"kind":"reopen","goal":project.goal,"expected_revision":2}}),
        );
        assert_eq!(reopened["goal"]["state"], "open", "{reopened}");
    }
    let target = dir.0.join("Different");
    let moved = call(
        &mut project.peer,
        json!({"op":"make-project","thread":project.parent,"path":target}),
    );
    assert_eq!(moved["code"], "refused", "{moved}");
    assert!(!target.exists());
    let history = resume(&mut project.peer, &project.parent);
    assert_eq!(history["cwd"], project.folder.to_str().unwrap());
    assert!(history["pending_move"].is_object());
    assert_eq!(project.page()["goals"][0]["goal"], project.goal);
    assert!(!other.0.join("parent-prompts").exists());
}

#[test]
fn goal_handoff_a_selected_destination_pins_the_project_even_with_no_children() {
    pinned_project(false);
}

#[test]
fn goal_handoff_reopening_a_goal_after_selection_also_pins_the_project() {
    pinned_project(true);
}

#[test]
fn goal_handoff_planning_on_either_side_preserves_the_original_access() {
    for source in [true, false] {
        let dir = TempDir::new();
        let other = TempDir::new();
        let mut project = Project::new(&dir.0, receiver(&other.0));
        if source {
            let sent = call(
                &mut project.peer,
                json!({"op":"send","thread":project.parent,"text":"/plan on"}),
            );
            let turn = sent["turn"].as_u64().unwrap();
            assert!(text_of(&turn_events(&mut project.peer, &project.parent, turn)).contains("Planning on"));
            let selected = call(
                &mut project.peer,
                json!({"op":"set-model","thread":project.parent,"instance":"other","model":"fixture"}),
            );
            assert_eq!(selected["code"], "refused", "{selected}");
            assert!(selected.to_string().contains("planning"), "{selected}");
        } else {
            fs::write(other.0.join("opens-planning"), "").unwrap();
            let turn = open(&mut project.peer, &project.parent);
            let events = turn_events(&mut project.peer, &project.parent, turn);
            assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
            assert!(events.last().unwrap().to_string().contains("same access"), "{events:?}");
        }
        assert!(!other.0.join("parent-prompts").exists());
        let history = resume(&mut project.peer, &project.parent);
        assert_eq!(history["session_instance"], "fixture", "{history}");
        assert_eq!(history["pending_move"].is_object(), !source);
    }
}

#[test]
fn goal_handoff_a_waiting_assignment_keeps_both_conditions_without_its_brief() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let mut request = give("ordered", &["wait", "Private instructions for the second reader"]);
    let next = &mut request["arguments"]["assignments"][1];
    next["after"] = json!([1]);
    next["done_when"] = json!("List both signed proofs");
    next["stop_when"] = json!("Stop at an unsigned proof");
    fs::write(dir.0.join("tool-calls"), json!([request]).to_string()).unwrap();
    let source = project.linked("proofs", "Use the review tools");
    let receipt = tool_results(&mut project.peer, &project.parent, source);
    let tasks = &receipt["replies"][0]["tasks"];
    assert_eq!(tasks[1]["after"], json!([tasks[0]["task"]]), "{receipt}");
    let child = tasks[0]["child"].as_str().unwrap();
    wait_until("the prerequisite to start", || {
        resume(&mut project.peer, child)["turns"][0]["answer"] == "waiting"
    });
    let turn = open(&mut project.peer, &project.parent);
    let events = turn_events(&mut project.peer, &project.parent, turn);
    assert_eq!(text_of(&events), "answered", "{events:?}");
    let received = prompts(&other.0);
    let prompt = &received[0];
    let assignments: Vec<Value> =
        serde_json::from_str(prompt.lines().find(|line| line.starts_with("[{")).unwrap()).unwrap();
    let waiting = &assignments[1];
    assert_eq!(waiting["id"], tasks[1]["task"]);
    assert_eq!(waiting["state"], "starting");
    assert_eq!(
        waiting["conditions"],
        json!({"done_when":"List both signed proofs","stop_when":"Stop at an unsigned proof"})
    );
    assert!(!prompt.contains("Private instructions for the second reader"));
    assert_eq!(
        call(&mut project.peer, json!({"op":"stop","thread":project.parent}))["reply"],
        "ok"
    );
}

#[test]
fn goal_handoff_a_childs_forgotten_note_stays_out_of_the_move_and_the_automatic_report() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let marker = "Atlas lists the brook under Alder";
    let kept = call(
        &mut project.peer,
        json!({"op":"keep-note","project":project.project,
        "draft":{"kind":"fact","text":marker,"source":format!("crowbar-thread://{}#turn-1",project.parent)}}),
    );
    assert_eq!(kept["reply"], "note-kept", "{kept}");
    let note = kept["note"]["note"].as_str().unwrap();
    let mut request = give("lookups", &["Which change?", "Quote the atlas entry"]);
    request["arguments"]["assignments"][1]["access"] = json!("parent");
    fs::write(dir.0.join("tool-calls"), json!([request]).to_string()).unwrap();
    let n = project.linked("atlas", "Use the review tools");
    let receipt = tool_results(&mut project.peer, &project.parent, n);
    let tasks = &receipt["replies"][0]["tasks"];
    assert_eq!(tasks.as_array().map(Vec::len), Some(2), "{receipt}");
    let reader = tasks[1]["child"].as_str().unwrap();
    wait_until("the child to finish reading while its sibling waits", || {
        let history = resume(&mut project.peer, reader);
        history["turns"][0]["state"] == "done" && project.status()["requests"][0]["thread"] == tasks[0]["child"]
    });
    assert_eq!(resume(&mut project.peer, reader)["turns"][0]["answer"], marker);
    let before = project.status();
    let decision = before["requests"][0].clone();
    let forgotten = call(
        &mut project.peer,
        json!({"op":"forget-note","project":project.project,"note":note,"expected_revision":1}),
    );
    assert_eq!(forgotten["reply"], "note-forgotten", "{forgotten}");
    let turn = open(&mut project.peer, &project.parent);
    let events = turn_events(&mut project.peer, &project.parent, turn);
    assert_eq!(text_of(&events), "answered", "{events:?}");
    let answer = call(
        &mut handshake(&project.lever.surface),
        json!({"op":"answer","thread":decision["thread"],
        "request":decision["request"],"answer":"reply","responses":{"part":"Recovery"}}),
    );
    assert_eq!(answer["reply"], "ok", "{answer}");
    let results = report(&mut project.peer, &project.parent, turn);
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["answer"], "Checked recovery");
    assert_eq!(results[1]["id"], tasks[1]["task"]);
    assert!(results[1]["answer"].is_null() && results[1]["next_task_result"].is_null());
    let received = prompts(&other.0);
    assert_eq!(received.len(), 2);
    for prompt in received {
        assert!(prompt.contains(tasks[1]["task"].as_str().unwrap()));
        assert!(!prompt.contains(marker) && !prompt.contains(note), "{prompt}");
    }
    assert_eq!(before["evidence"][0]["state"], "unavailable");
    assert!(!before.to_string().contains(marker) && !before.to_string().contains(note));
    let read = send_calls(
        &other.0,
        &mut project.peer,
        &project.parent,
        json!([{"name":"task_result","arguments":{"task":tasks[1]["task"]}}]),
    );
    let result = tool_results(&mut project.peer, &project.parent, read);
    assert_eq!(result["replies"][0]["id"], tasks[1]["task"], "{result}");
    assert!(!result.to_string().contains(marker) && !result.to_string().contains(note));
    assert_eq!(resume(&mut project.peer, reader)["turns"][0]["answer"], marker);
}

#[test]
fn goal_handoff_a_pending_decision_keeps_its_identity_without_replaying_a_childs_note() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let marker = "Which atlas shows the ford at Cedar?";
    let kept = call(
        &mut project.peer,
        json!({"op":"keep-note","project":project.project,"draft":{"kind":"fact","text":marker}}),
    );
    assert_eq!(kept["reply"], "note-kept", "{kept}");
    let note = kept["note"]["note"].as_str().unwrap();
    let mut request = give("pending", &["Ask about the atlas entry"]);
    request["arguments"]["assignments"][0]["access"] = json!("parent");
    fs::write(dir.0.join("tool-calls"), json!([request]).to_string()).unwrap();
    let n = project.linked("question", "Use the review tools");
    let receipt = tool_results(&mut project.peer, &project.parent, n);
    let task = &receipt["replies"][0]["tasks"][0];
    let child = task["child"].as_str().unwrap();
    wait_until("the child to ask about the note", || {
        project.status()["requests"][0]["thread"] == child
    });
    let decision = project.status()["requests"][0].clone();
    assert_eq!(resume(&mut project.peer, child)["turns"][0]["answer"], marker);
    let forgotten = call(
        &mut project.peer,
        json!({"op":"forget-note","project":project.project,"note":note,"expected_revision":1}),
    );
    assert_eq!(forgotten["reply"], "note-forgotten", "{forgotten}");
    let turn = open(&mut project.peer, &project.parent);
    let events = turn_events(&mut project.peer, &project.parent, turn);
    assert_eq!(text_of(&events), "answered", "{events:?}");
    let received = prompts(&other.0);
    let prompt = &received[0];
    let assignments: Vec<Value> =
        serde_json::from_str(prompt.lines().find(|line| line.starts_with("[{")).unwrap()).unwrap();
    let held = &assignments[0];
    assert_eq!(held["id"], task["task"]);
    assert_eq!(held["decisions"][0]["request"], decision["request"]);
    assert_eq!(held["decisions"][0]["questions"], json!([]));
    assert!(held["decisions"][0]["title"].is_null());
    assert_eq!(held["decisions_truncated"], true);
    assert!(held["progress"].is_null() && held["activity"].is_null());
    assert!(!prompt.contains(marker) && !prompt.contains(note));
    let answer = call(
        &mut handshake(&project.lever.surface),
        json!({"op":"answer","thread":child,"request":decision["request"],"answer":"reply","responses":{"part":"Recovery"}}),
    );
    assert_eq!(answer["reply"], "ok", "{answer}");
    let results = report(&mut project.peer, &project.parent, turn);
    assert_eq!(results[0]["id"], task["task"]);
    assert!(!results[0].to_string().contains(marker));
    assert_eq!(project.status()["decisions"][0], decision);
}

fn slash(project: &mut Project) -> u64 {
    move_with_command(project, "/custom")
}

fn move_with_command(project: &mut Project, command: &str) -> u64 {
    let sent = call(
        &mut project.peer,
        json!({"op":"send","thread":project.parent,"instance":"other",
        "model":"fixture","mode":"unrestricted","text":command}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let turn = sent["turn"].as_u64().unwrap();
    let events = turn_events(&mut project.peer, &project.parent, turn);
    assert_eq!(text_of(&events), "answered", "{events:?}");
    turn
}

fn ordinary(project: &mut Project) -> u64 {
    let sent = call(
        &mut project.peer,
        json!({"op":"send","thread":project.parent,"text":"Continue here"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let turn = sent["turn"].as_u64().unwrap();
    let events = turn_events(&mut project.peer, &project.parent, turn);
    assert_eq!(text_of(&events), "answered", "{events:?}");
    turn
}

#[test]
fn goal_handoff_an_unrelated_wait_neither_receives_nor_consumes_a_deferred_account() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let turn = send_calls(
        &dir.0,
        &mut project.peer,
        &project.parent,
        json!([{"name":"set_wait","arguments":{"on":"notification_arrived"}}]),
    );
    let reply = tool_results(&mut project.peer, &project.parent, turn);
    assert!(reply["replies"][0]["wait"].is_string(), "{reply}");
    let command = slash(&mut project);
    let mut surface = handshake(&project.lever.surface);
    assert_eq!(
        call(&mut surface, json!({"op":"notified","app":"Editor"}))["reply"],
        "ok"
    );
    let wait = turn_events(&mut project.peer, &project.parent, command + 1);
    assert_eq!(text_of(&wait), "answered", "{wait:?}");
    assert!(wait.iter().any(|event| event["origin"] == "wait"));
    assert_eq!(ordinary(&mut project), command + 2);
    let received = prompts(&other.0);
    assert_eq!(received.len(), 3);
    assert_eq!(received[0], "/custom");
    assert!(received[1].contains("Editor"));
    assert!(!received[1].contains("Review the index") && !received[1].contains("<thread-history>"));
    assert!(
        !received[1].contains("Check the current project goals"),
        "{}",
        received[1]
    );
    assert!(received[2].contains("Review the index") && received[2].contains("Get approval before printing"));
}

#[test]
fn goal_handoff_a_slash_command_leaves_the_report_for_the_successful_ordinary_message() {
    report_after_command("/custom");
}

#[test]
fn goal_handoff_an_inline_command_offered_by_the_destination_defers_the_report() {
    report_after_command("  Please /compact before lunch  ");
}

fn report_after_command(command: &str) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let (_, tasks) = project.group(&dir.0, "Which change?");
    let decision = project.status()["requests"][0].clone();
    assert_eq!(decision["thread"], tasks[0]["child"]);
    let db = store(&project.lever);
    let recipient = || {
        db.query_row(
            "SELECT instance FROM goal_recipients WHERE group_id IS NOT NULL",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap()
    };
    move_with_command(&mut project, command);
    assert_eq!(recipient(), "fixture");
    let turn = ordinary(&mut project);
    assert_eq!(recipient(), "other");
    let received = prompts(&other.0);
    assert_eq!(received.len(), 2);
    assert_eq!(received[0], command);
    assert!(received[1].contains("Review the index") && received[1].contains("Stop at a missing name"));
    let answer = call(
        &mut handshake(&project.lever.surface),
        json!({"op":"answer","thread":decision["thread"],
        "request":decision["request"],"answer":"reply","responses":{"part":"Recovery"}}),
    );
    assert_eq!(answer["reply"], "ok", "{answer}");
    let results = report(&mut project.peer, &project.parent, turn);
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["answer"], "Checked recovery");
    expect_delivery(&db, "delivered");
    assert_eq!(prompts(&other.0).len(), 3);
}

#[test]
fn goal_handoff_a_failed_ordinary_message_after_a_slash_command_cannot_redirect_later_returns() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    project.group(&dir.0, "wait");
    let command = slash(&mut project);
    let sent = call(
        &mut project.peer,
        json!({"op":"send","thread":project.parent,"text":"Provider unavailable for this handoff"}),
    );
    assert_eq!(sent["turn"], command + 1, "{sent}");
    let events = turn_events(&mut project.peer, &project.parent, command + 1);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    let db = store(&project.lever);
    let original = || {
        db.query_row(
            "SELECT instance='fixture' AND pending_move IS NULL AND recipient IS NULL FROM goal_wakes",
            [],
            |row| row.get::<_, bool>(0),
        )
        .unwrap()
    };
    assert!(original());
    assert_eq!(ordinary(&mut project), command + 2);
    assert!(original());
    assert_eq!(
        call(&mut project.peer, json!({"op":"stop","thread":project.parent}))["reply"],
        "ok"
    );
    expect_delivery(&db, "suppressed");
}
