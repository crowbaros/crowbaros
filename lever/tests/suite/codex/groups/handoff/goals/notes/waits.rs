use super::*;

const CONTROL: &str = "Read the publication schedule";

fn timer(project: &mut Project, dir: &Path, repeat: bool, count: u64) -> Value {
    let mut args = json!({"on":"time","in_minutes":60,"note":ENTRY});
    if repeat {
        args["every_minutes"] = json!(30);
    }
    fs::write(
        dir.join("tool-calls"),
        json!([
            {"name":"find_notes","arguments":{}},
            {"name":"set_wait","arguments":args}
        ])
        .to_string(),
    )
    .unwrap();
    let n = project.linked("clock", "Use the review tools");
    let receipt = tool_results(&mut project.peer, &project.parent, n);
    let lookup = &receipt["replies"][0];
    assert_eq!(lookup["matches"], count, "{receipt}");
    assert_eq!(lookup["notes"].as_array().unwrap().len() as u64, count);
    assert_eq!(lookup["notes"][0]["text"], ENTRY, "{receipt}");
    let wait = &receipt["replies"][1];
    assert_eq!(wait["note"], ENTRY, "{receipt}");
    assert_eq!(wait["repeat"], repeat);
    assert!(wait["wait"].is_string() && wait["next"].is_number());
    wait["wait"].clone()
}

fn ordinary_wait(project: &mut Project, dir: &Path, args: Value) -> Value {
    let n = send_calls(
        dir,
        &mut project.peer,
        &project.parent,
        json!([{"name":"set_wait","arguments":args}]),
    );
    let receipt = tool_results(&mut project.peer, &project.parent, n);
    let wait = &receipt["replies"][0]["wait"];
    assert!(wait.is_string(), "{receipt}");
    wait.clone()
}

pub(super) fn restart(project: &mut Project, dir: &Path, other: &Path, due: usize) {
    project.lever.kill_and_wait();
    if due != 0 {
        let db = store(&project.lever);
        assert_eq!(
            db.execute("UPDATE waits SET next_at=unixepoch()-1 WHERE kind='time'", [])
                .unwrap(),
            due
        );
    }
    reopen(project, dir, other);
}

fn reopen(project: &mut Project, dir: &Path, other: &Path) {
    fs::write(dir.join("record-parent"), "").unwrap();
    project.lever = start_with_instances(dir, vec![receiver(other)]);
    project.peer = handshake(&project.lever.person);
    let instances = call(&mut project.peer, json!({"op":"instances"}));
    assert_eq!(instances["reply"], "instances", "{instances}");
}

pub(super) fn after_return(project: &mut Project, text: &str) {
    returned_to(&mut project.peer, &project.parent, text);
}

pub(super) fn returned_to(peer: &mut UnixStream, thread: &str, text: &str) {
    wait_until("the scheduled message to reach the Agent and finish", || {
        let history = resume(peer, thread);
        let Some(turn) = history["turns"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["origin"] == "wait")
        else {
            return false;
        };
        if turn["state"] == "working" {
            return false;
        }
        assert_eq!(turn["state"], "done", "{turn}");
        assert!(turn["message"].as_str().is_some_and(|s| s.contains(text)), "{turn}");
        true
    });
}

fn held_timer(project: &mut Project, id: &Value, atlas: &Atlas) {
    let listed = call(&mut project.peer, json!({"op":"waits"}));
    let timer = listed["waits"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["wait"] == *id)
        .unwrap();
    atlas.private(&timer.to_string());
    assert_eq!(timer["held"], "goal-note", "{timer}");
    assert_eq!(timer["turns"], 0);
    let page = project.page();
    let row = page["goals"][0]["continuations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["wait"] == *id)
        .unwrap();
    atlas.private(&row.to_string());
    assert_eq!(row["state"], "held", "{row}");
    assert!(row["return_turn"].is_null());
    explains_missing_note(&row["reason"]);
}

fn changed_timer(repeat: bool, change: Change) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, false);
    let id = timer(&mut project, &dir.0, repeat, 1);
    ordinary_wait(
        &mut project,
        &dir.0,
        json!({"on":"time","in_minutes":60,"note":CONTROL}),
    );
    atlas.change(&mut project, change);
    restart(&mut project, &dir.0, &other.0, 2);
    after_return(&mut project, CONTROL);
    let received = prompts(&dir.0);
    assert_eq!(received.len(), 1);
    assert!(received[0].contains(CONTROL));
    atlas.private(&received[0]);
    held_timer(&mut project, &id, &atlas);
}

#[test]
fn goal_handoff_revalidation_a_corrected_note_holds_a_due_one_time_wait_across_restart() {
    changed_timer(false, Change::Correct);
}

#[test]
fn goal_handoff_revalidation_a_forgotten_note_holds_a_due_repeating_wait_across_restart() {
    changed_timer(true, Change::Forget);
}

#[test]
fn goal_handoff_revalidation_reload_holds_a_future_timer_whose_linked_passage_is_already_hidden() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, true);
    let id = timer(&mut project, &dir.0, false, 1);
    project.lever.kill_and_wait();
    assert_eq!(
        store(&project.lever)
            .execute(
                "UPDATE threads SET archived=1 WHERE id=?1",
                [atlas.source.as_ref().unwrap()]
            )
            .unwrap(),
        1
    );
    reopen(&mut project, &dir.0, &other.0);
    held_timer(&mut project, &id, &atlas);
    let restored = call(
        &mut project.peer,
        json!({"op":"archive","thread":atlas.source,"archived":false}),
    );
    assert_eq!(restored["reply"], "archived", "{restored}");
    held_timer(&mut project, &id, &atlas);
    let spec: String = store(&project.lever)
        .query_row("SELECT spec FROM waits WHERE id=?1", [id.as_str().unwrap()], |row| {
            row.get(0)
        })
        .unwrap();
    atlas.private(&spec);
}

#[test]
fn goal_handoff_revalidation_a_hidden_timer_allows_other_waits_and_new_work_after_stop_and_restart() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, false);
    let id = timer(&mut project, &dir.0, false, 1);
    let editor = ordinary_wait(
        &mut project,
        &dir.0,
        json!({"on":"notification_arrived","app":"Editor"}),
    );
    assert_eq!(
        call(&mut project.peer, json!({"op":"stop","thread":project.parent}))["reply"],
        "ok"
    );
    let stopped = call(&mut project.peer, json!({"op":"waits"}));
    assert_eq!(stopped["waits"].as_array().unwrap().len(), 2);
    assert!(stopped["waits"].as_array().unwrap().iter().all(|w| w["held"] == "stop"));
    atlas.change(&mut project, Change::Forget);
    restart(&mut project, &dir.0, &other.0, 0);
    let stopped = call(&mut project.peer, json!({"op":"waits"}));
    assert_eq!(stopped["waits"].as_array().unwrap().len(), 2);
    assert!(stopped["waits"].as_array().unwrap().iter().all(|w| w["held"] == "stop"));
    atlas.private(&stopped.to_string());
    let fresh = ordinary_wait(
        &mut project,
        &dir.0,
        json!({"on":"notification_arrived","app":"Builder"}),
    );
    let listed = call(&mut project.peer, json!({"op":"waits"}));
    for wait in [editor, fresh] {
        assert!(
            listed["waits"]
                .as_array()
                .unwrap()
                .iter()
                .any(|w| w["wait"] == wait && w["held"].is_null()),
            "{listed}"
        );
    }
    held_timer(&mut project, &id, &atlas);
    let reply = call(
        &mut handshake(&project.lever.surface),
        json!({"op":"notified","app":"Editor"}),
    );
    assert_eq!(reply["reply"], "ok");
    after_return(&mut project, "Editor");
    let received = prompts(&dir.0);
    assert_eq!(received.len(), 2);
    assert!(received[1].contains("Editor"));
    atlas.private(&received[1]);
}

#[test]
fn goal_handoff_revalidation_six_current_notes_allow_a_timed_plan_to_return_once_after_restart() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    six_notes(&mut project);
    let id = timer(&mut project, &dir.0, false, 6);
    let status = project.status();
    assert_eq!(status["evidence"].as_array().unwrap().len(), 4);
    assert_eq!(status["earlier_evidence"], true);
    let before = call(&mut project.peer, json!({"op":"waits"}));
    assert_eq!(before["waits"][0]["note"], ENTRY);
    restart(&mut project, &dir.0, &other.0, 1);
    after_return(&mut project, ENTRY);
    let received = prompts(&dir.0);
    assert_eq!(received.len(), 1);
    assert!(received[0].contains(ENTRY) && received[0].contains("Get approval before printing"));
    let row = &project.page()["goals"][0]["continuations"][0];
    assert_eq!(row["wait"], id);
    assert_eq!(row["state"], "returned", "{row}");
    assert_eq!(call(&mut project.peer, json!({"op":"waits"}))["waits"], json!([]));
}

fn subscribed_wait(change: Change) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, change == Change::Archive);
    let turn = project.linked("plan", "Wait for the atlas proof");
    let receipt = tool_results(&mut project.peer, &project.parent, turn);
    let id = &receipt["replies"][0]["wait"];
    assert!(id.is_string());
    let mut watcher = handshake(&project.lever.surface);
    let listed = call(&mut watcher, json!({"op":"waits","watch":true}));
    assert_eq!(listed["reply"], "waits", "{listed}");
    assert_eq!(listed["waits"][0]["wait"], *id, "{listed}");
    assert_eq!(listed["waits"][0]["note"], ENTRY);
    atlas.change(&mut project, change);
    let next = ordinary_wait(
        &mut project,
        &dir.0,
        json!({"on":"notification_arrived","app":"Builder"}),
    );
    let mut refreshed = None;
    read_until(&mut watcher, |frame| {
        if frame["event"] != "wait" {
            return false;
        }
        let wait = &frame["wait"];
        if wait["wait"] == *id {
            atlas.private(&frame.to_string());
            refreshed = Some(wait.clone());
        }
        wait["wait"] == next
    });
    let update = refreshed.expect("The subscribed drawer still has the original plan");
    assert_eq!(update["thread"], project.parent);
    assert!(update["note"].is_null());
}

#[test]
fn goal_handoff_revalidation_forgetting_a_note_updates_an_already_subscribed_wait() {
    subscribed_wait(Change::Forget);
}

#[test]
fn goal_handoff_revalidation_archiving_a_linked_passage_updates_an_already_subscribed_wait() {
    subscribed_wait(Change::Archive);
}

#[test]
fn goal_handoff_access_a_stopped_wait_loses_its_plan_once_and_ignores_unrelated_notes() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, false);
    let turn = project.linked("plan", "Wait for the atlas proof");
    let receipt = tool_results(&mut project.peer, &project.parent, turn);
    let id = &receipt["replies"][0]["wait"];
    assert!(id.is_string(), "{receipt}");
    assert_eq!(
        call(&mut project.peer, json!({"op":"stop","thread":project.parent}))["reply"],
        "ok"
    );
    let mut drawer = handshake(&project.lever.surface);
    let query = json!({"op":"waits","watch":true});
    let before = call(&mut drawer, query.clone());
    assert_eq!(before["waits"][0]["wait"], *id);
    assert_eq!(before["waits"][0]["held"], "stop");
    assert_eq!(before["waits"][0]["note"], ENTRY);
    let changed = |event: &&Value| event["event"] == "wait" && event["wait"]["wait"] == *id;
    atlas.change(&mut project, Change::Forget);
    let (events, hidden) = drawer_events(&mut drawer, &query);
    let updates = events.iter().filter(changed).collect::<Vec<_>>();
    assert_eq!(updates.len(), 1, "{events:?}");
    assert_eq!(updates[0]["wait"]["held"], "stop");
    atlas.private(&updates[0].to_string());
    atlas.private(&hidden.to_string());
    let added = call(
        &mut project.peer,
        json!({"op":"keep-note","project":project.project,
        "draft":{"kind":"fact","text":"The cover is blue"}}),
    );
    assert_eq!(added["reply"], "note-kept", "{added}");
    let (events, after) = drawer_events(&mut drawer, &query);
    assert_eq!(after["waits"], hidden["waits"]);
    assert_eq!(events.iter().filter(changed).count(), 0, "{events:?}");
}
