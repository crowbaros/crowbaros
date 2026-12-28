mod continuity;
mod notes;

use super::*;
use std::fs;

struct Project {
    lever: RunningLever,
    peer: UnixStream,
    project: Value,
    parent: String,
    goal: Value,
    folder: PathBuf,
}

fn receiver(other: &Path) -> Value {
    fs::write(other.join("record-parent"), "").unwrap();
    fs::write(other.join("full"), "").unwrap();
    fs::write(other.join("workspace"), "another").unwrap();
    codex_instance("other", "Other", other)
}

impl Project {
    fn new(dir: &Path, destination: Value) -> Self {
        Self::with_access(dir, destination, "unrestricted")
    }

    fn with_access(dir: &Path, destination: Value, mode: &str) -> Self {
        fs::write(dir.join("full"), "").unwrap();
        fs::write(dir.join("workspace"), "example").unwrap();
        let folder = dir.join("Book");
        fs::create_dir(&folder).unwrap();
        let lever = start_with_instances(dir, vec![destination]);
        let mut peer = handshake(&lever.person);
        let instances = call(&mut peer, json!({"op":"instances"}));
        assert_eq!(instances["reply"], "instances", "{instances}");
        let project = call(&mut peer, json!({"op":"open-project","path":folder}))["project"].clone();
        for instance in ["fixture", "other"] {
            call(&mut peer, json!({"op":"models","instance":instance,"cwd":folder}));
        }
        let first = call(
            &mut peer,
            json!({
                "op":"send","conversation":project,"project":project,"cwd":folder,"draft_key":"book",
                "instance":"fixture","model":"fixture","mode":mode,"text":"Earlier unrelated message"
            }),
        );
        assert_eq!(first["reply"], "sent", "{first}");
        let parent = first["thread"].as_str().unwrap().to_owned();
        assert_eq!(text_of(&turn_events(&mut peer, &parent, 1)), "answered");
        let saved = call(
            &mut peer,
            json!({
                "op":"change-goal","version":1,"thread":parent,"project":project,"key":format!("{:032x}",1),
                "change":{"kind":"add","turn":1,"text":"Review the index","stop_when":"Get approval before printing"}
            }),
        );
        assert_eq!(saved["reply"], "goal-changed", "{saved}");
        let goal = saved["goal"]["goal"].clone();
        Self {
            lever,
            peer,
            project,
            parent,
            goal,
            folder,
        }
    }

    fn linked(&mut self, key: &str, text: &str) -> u64 {
        let sent = call(
            &mut self.peer,
            json!({
                "op":"send","thread":self.parent,"conversation":self.project,"draft_key":key,"expected_mode":"unrestricted",
                "workspace":{"type":"root","folder":self.folder},"text":text,"goal":{"goal":self.goal,"expected_revision":1}
            }),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
        sent["turn"].as_u64().unwrap()
    }

    fn group(&mut self, dir: &Path, first: &str) -> (u64, Value) {
        let mut request = give("checks", &[first, "Review the cover"]);
        request["arguments"]["assignments"][0]["stop_when"] = json!("Stop at a missing name");
        fs::write(dir.join("tool-calls"), json!([request]).to_string()).unwrap();
        let n = self.linked("review", "Use the review tools");
        let receipt = tool_results(&mut self.peer, &self.parent, n);
        let tasks = receipt["replies"][0]["tasks"].clone();
        assert_eq!(tasks.as_array().map(Vec::len), Some(2), "{receipt}");
        let child = tasks[0]["child"].as_str().unwrap();
        let db = store(&self.lever);
        wait_until("one finished and one working assignment", || {
            let turn = &resume(&mut self.peer, child)["turns"][0];
            (turn["answer"] == "waiting" || turn["requests"][0]["state"] == "waiting")
                && db
                    .query_row("SELECT COUNT(*) FROM tasks WHERE state='done'", [], |r| {
                        r.get::<_, i64>(0)
                    })
                    .unwrap()
                    == 1
                && db
                    .query_row("SELECT COUNT(*) FROM tasks WHERE state='working'", [], |r| {
                        r.get::<_, i64>(0)
                    })
                    .unwrap()
                    == 1
        });
        let history = resume(&mut self.peer, child);
        let prompt = history["turns"][0]["message"].as_str().unwrap();
        assert!(fs::read_to_string(dir.join("reviews")).unwrap().contains(prompt));
        let assignment: Value = serde_json::from_str(prompt.lines().nth(1).unwrap()).unwrap();
        assert_eq!(assignment, json!({"brief":first,"stop_when":"Stop at a missing name"}));
        (n, tasks)
    }

    fn page(&mut self) -> Value {
        call(
            &mut self.peer,
            json!({"op":"project-goals","version":1,"project":self.project,"thread":self.parent}),
        )
    }

    fn status(&mut self) -> Value {
        self.page()["status"][self.goal.as_str().unwrap()].clone()
    }
}

#[test]
fn goal_handoff_will_not_widen_the_original_access_even_when_both_main_sessions_are_known() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::with_access(&dir.0, receiver(&other.0), "read-only");
    let n = open(&mut project.peer, &project.parent);
    let events = turn_events(&mut project.peer, &project.parent, n);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    assert!(events.last().unwrap().to_string().contains("same access"), "{events:?}");
    assert!(!other.0.join("parent-prompts").exists());
    let pending = resume(&mut project.peer, &project.parent);
    assert_eq!(pending["session_instance"], "fixture");
    assert!(pending["pending_move"].is_object());
    select(&mut project.peer, &project.parent, "fixture", "fixture");
    let original = resume(&mut project.peer, &project.parent);
    assert_eq!(original["mode"], "read-only");
    assert!(original["pending_move"].is_null());
    assert_eq!(project.page()["goals"][0]["stop_when"], "Get approval before printing");
}

#[test]
fn goal_handoff_rechecks_the_live_child_and_returns_each_result_once_to_the_chosen_parent() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let (source, tasks) = project.group(&dir.0, "Which change?");
    let child = tasks[0]["child"].as_str().unwrap();
    wait_until("the child's decision", || {
        project.status()["requests"][0]["thread"] == child
    });
    let decision = project.status()["requests"][0].clone();
    let instruction = project.linked("extra", "Leave the spine unchanged");
    assert_eq!(
        text_of(&turn_events(&mut project.peer, &project.parent, instruction)),
        "answered"
    );
    let edit = call(
        &mut project.peer,
        json!({
            "op":"change-goal","version":1,"thread":project.parent,"project":project.project,"key":format!("{:032x}",2),
            "change":{"kind":"edit","goal":project.goal,"expected_revision":1,"text":"Review the revised index"}
        }),
    );
    assert_eq!(edit["reply"], "goal-changed", "{edit}");
    let before = project.page()["goals"][0]["routes"].clone();
    let n = open(&mut project.peer, &project.parent);
    let events = turn_events(&mut project.peer, &project.parent, n);
    assert_eq!(text_of(&events), "answered", "{events:?}");
    let received = prompts(&other.0);
    assert_eq!(received.len(), 1);
    let prompt = &received[0];
    for expected in [
        "Review the revised index",
        "Get approval before printing",
        "Stop at a missing name",
        child,
        decision["request"].as_str().unwrap(),
        tasks[0]["task"].as_str().unwrap(),
        tasks[1]["task"].as_str().unwrap(),
    ] {
        assert!(prompt.contains(expected), "missing {expected}");
    }
    assert!(!prompt.contains("<thread-history>") && !prompt.contains("Earlier unrelated message"));
    let page = project.page();
    assert_eq!(page["goals"][0]["routes"], before);
    let status = &page["status"][project.goal.as_str().unwrap()];
    assert_eq!(status["requests"][0], decision);
    assert_eq!(status["instruction_turn"], instruction);
    let db = store(&project.lever);
    let saved: (String, String) = db
        .query_row(
            "SELECT w.instance,d.instance FROM goal_wakes w JOIN goal_recipients d ON d.group_id=w.group_id",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(saved, ("fixture".into(), "other".into()));
    let mut surface = handshake(&project.lever.surface);
    let reply = call(
        &mut surface,
        json!({
            "op":"answer","thread":child,"request":decision["request"],"answer":"reply","responses":{"part":"Recovery"}
        }),
    );
    assert_eq!(reply["reply"], "ok", "{reply}");
    let results = report(&mut project.peer, &project.parent, n);
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["answer"], "Checked recovery");
    assert_eq!(results[0]["conditions"]["stop_when"], "Stop at a missing name");
    assert_eq!(project.status()["decisions"][0], decision);
    let page = project.page();
    let returns = page["goals"][0]["continuations"].as_array().unwrap();
    assert_eq!(returns.len(), 2);
    assert!(
        returns
            .iter()
            .all(|row| row["source_turn"] == source && row["return_turn"] == n + 1)
    );
    let received = prompts(&other.0);
    assert_eq!(received.len(), 2);
    assert!(received[1].contains("Leave the spine unchanged"));
    assert!(received[1].contains("Get approval before printing"));
    expect_delivery(&db, "delivered");
}

#[test]
fn goal_handoff_a_forgotten_note_has_no_text_or_identifier_in_the_handoff_or_list() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let marker = "First atlas caption";
    let kept = call(
        &mut project.peer,
        json!({"op":"keep-note","project":project.project,"draft":{"kind":"fact","text":marker}}),
    );
    assert_eq!(kept["reply"], "note-kept", "{kept}");
    let note = kept["note"]["note"].as_str().unwrap();
    let n = project.linked("lookup", "Consult the project note");
    assert_eq!(text_of(&turn_events(&mut project.peer, &project.parent, n)), "1");
    let evidence = &project.status()["evidence"][0];
    assert_eq!(evidence["state"], "unchanged");
    assert_eq!(evidence["note"], note);
    let forgotten = call(
        &mut project.peer,
        json!({"op":"forget-note","project":project.project,"note":note,"expected_revision":1}),
    );
    assert_eq!(forgotten["reply"], "note-forgotten", "{forgotten}");
    project.lever.kill_and_wait();
    project.lever = start_with_instances(&dir.0, vec![receiver(&other.0)]);
    project.peer = handshake(&project.lever.person);
    let status = project.status();
    assert_eq!(status["evidence"][0]["state"], "unavailable");
    assert!(status["evidence"][0].get("note").is_none());
    call(
        &mut project.peer,
        json!({"op":"models","instance":"other","cwd":project.folder}),
    );
    let turn = open(&mut project.peer, &project.parent);
    assert_eq!(
        text_of(&turn_events(&mut project.peer, &project.parent, turn)),
        "answered"
    );
    let list = send_calls(
        &other.0,
        &mut project.peer,
        &project.parent,
        json!([{"name":"project_goal","arguments":{"action":"list"}}]),
    );
    let result = tool_results(&mut project.peer, &project.parent, list);
    let row = &result["replies"][0]["goals"][0];
    assert_eq!(row["status"]["evidence"][0]["state"], "unavailable", "{result}");
    let inputs = prompts(&other.0);
    assert!(inputs[0].contains("Review the index"));
    assert!(!inputs[0].contains("\"kind\":\"note\""));
    assert_eq!(inputs[1], "Use the review tools");
    for output in [status.to_string(), inputs.join("\n"), row.to_string()] {
        assert!(!output.contains(marker) && !output.contains(note));
    }
}

#[test]
fn goal_handoff_missing_main_session_support_withholds_the_account_and_keeps_the_choice_open() {
    let dir = TempDir::new();
    let mut project = Project::new(&dir.0, named_destination(&dir.0, true, 0));
    let (_, tasks) = project.group(&dir.0, "wait");
    let sent = call(
        &mut project.peer,
        json!({
            "op":"send","thread":project.parent,"instance":"other","model":"other-model",
            "mode":"full-access","text":"Check the destination"
        }),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let events = turn_events(&mut project.peer, &project.parent, sent["turn"].as_u64().unwrap());
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    assert!(
        events.last().unwrap().to_string().contains("main session"),
        "{events:?}"
    );
    let received = fs::read_to_string(dir.0.join("receiving.log")).unwrap();
    assert!(!received.contains("session/prompt") && !received.contains("Review the index"));
    assert!(resume(&mut project.peer, &project.parent)["pending_move"].is_object());
    assert_eq!(
        resume(&mut project.peer, tasks[0]["child"].as_str().unwrap())["turns"][0]["state"],
        "working"
    );
    select(&mut project.peer, &project.parent, "fixture", "fixture");
    assert_eq!(
        call(&mut project.peer, json!({"op":"stop","thread":project.parent}))["reply"],
        "ok"
    );
}

#[test]
fn goal_handoff_a_failed_provider_does_not_take_the_report_or_restart_an_interrupted_child() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let (_, tasks) = project.group(&dir.0, "wait");
    let sent = call(
        &mut project.peer,
        json!({
            "op":"send","thread":project.parent,"instance":"other","model":"fixture",
            "mode":"unrestricted","text":"Provider unavailable for this handoff"
        }),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let events = turn_events(&mut project.peer, &project.parent, sent["turn"].as_u64().unwrap());
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    let db = store(&project.lever);
    let unmoved = || {
        db.query_row(
            "SELECT instance='fixture' AND pending_move IS NULL AND recipient IS NULL FROM goal_wakes",
            [],
            |row| row.get::<_, bool>(0),
        )
        .unwrap()
    };
    assert!(unmoved());
    assert_eq!(prompts(&other.0).len(), 1);
    project.lever.kill_and_wait();
    project.lever = start_with_instances(&dir.0, vec![receiver(&other.0)]);
    project.peer = handshake(&project.lever.person);
    let history = resume(&mut project.peer, tasks[0]["child"].as_str().unwrap());
    assert_eq!(history["turns"].as_array().unwrap().len(), 1);
    assert_eq!(history["turns"][0]["state"], "interrupted");
    assert!(unmoved());
    assert_eq!(prompts(&other.0).len(), 1);
    let status = project.status();
    assert_eq!(status["tasks"].as_array().unwrap().len(), 2);
    assert!(status["tasks"].as_array().unwrap().iter().all(|task| {
        tasks
            .as_array()
            .unwrap()
            .iter()
            .any(|before| before["task"] == task["id"])
    }));
    assert_eq!(
        db.query_row("SELECT count(*) FROM tasks WHERE return_turn IS NOT NULL", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}
