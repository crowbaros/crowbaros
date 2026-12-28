use super::*;

mod access;
mod delivery;
mod plans;
mod waits;

const ENTRY: &str = "Atlas shows a stepping stone at Maple Bend";
const UPDATE: &str = "Atlas now shows a bridge farther upstream";

fn drawer_events(drawer: &mut UnixStream, request: &Value) -> (Vec<Value>, Value) {
    write_frame(drawer, request).unwrap();
    let mut events = Vec::new();
    let reply = read_until(drawer, |frame| {
        if frame.get("reply").is_some() {
            return true;
        }
        events.push(frame.clone());
        false
    });
    (events, reply)
}

fn six_notes(project: &mut Project) {
    for n in 1..=5 {
        let kept = call(
            &mut project.peer,
            json!({
                "op":"keep-note","project":project.project,"draft":{"kind":"fact","text":format!("Atlas reference {n}")}
            }),
        );
        assert_eq!(kept["reply"], "note-kept", "{kept}");
    }
    Atlas::keep(project, false);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    Keep,
    Forget,
    Correct,
    Archive,
    Delete,
}

struct Atlas {
    note: String,
    source: Option<String>,
}

impl Atlas {
    fn keep(project: &mut Project, passage: bool) -> Self {
        let mut draft = json!({"kind":"fact","text":ENTRY});
        let source = passage.then(|| {
            let sent = call(
                &mut project.peer,
                json!({"op":"send","instance":"fixture","model":"fixture","mode":"unrestricted",
                "project":project.project,"cwd":project.folder,"text":"Check the first map"}),
            );
            assert_eq!(sent["reply"], "sent", "{sent}");
            let thread = sent["thread"].as_str().unwrap();
            assert_ne!(thread, project.parent);
            assert_eq!(text_of(&turn_events(&mut project.peer, thread, 1)), "answered");
            draft["source"] = json!(format!("crowbar-thread://{thread}#turn-1"));
            thread.to_owned()
        });
        let kept = call(
            &mut project.peer,
            json!({"op":"keep-note","project":project.project,"draft":draft}),
        );
        assert_eq!(kept["reply"], "note-kept", "{kept}");
        Self {
            note: kept["note"]["note"].as_str().unwrap().to_owned(),
            source,
        }
    }

    fn change(&self, project: &mut Project, change: Change) {
        let (request, expected) = match change {
            Change::Keep => return,
            Change::Forget => (
                json!({"op":"forget-note","project":project.project,
                "note":self.note,"expected_revision":1}),
                "note-forgotten",
            ),
            Change::Correct => (
                json!({"op":"keep-note","project":project.project,
                "note":self.note,"expected_revision":1,"draft":{"kind":"fact","text":UPDATE}}),
                "note-kept",
            ),
            Change::Archive => (
                json!({"op":"archive","thread":self.source.as_ref().unwrap(),"archived":true}),
                "archived",
            ),
            Change::Delete => (json!({"op":"delete","thread":self.source.as_ref().unwrap()}), "deleted"),
        };
        let reply = call(&mut project.peer, request);
        assert_eq!(reply["reply"], expected, "{reply}");
    }

    fn private(&self, text: &str) {
        assert!(
            !text.contains(ENTRY) && !text.contains(UPDATE) && !text.contains(&self.note),
            "{text}"
        );
    }
}

fn explains_missing_note(value: &Value) {
    let reason = value.as_str().unwrap_or_default().to_lowercase();
    assert!(
        reason.contains("note") && reason.split_whitespace().count() > 2,
        "{value}"
    );
}

fn refused_before_dispatch(project: &Project, dir: &Path, receipt: &Value) {
    explains_missing_note(&receipt["error"]);
    assert!(
        receipt["error"].as_str().unwrap().to_lowercase().contains("read-only"),
        "{receipt}"
    );
    assert!(receipt["tasks"].is_null(), "{receipt}");
    let counts: (i64, i64) = store(&project.lever)
        .query_row(
            "SELECT (SELECT count(*) FROM threads),(SELECT count(*) FROM task_groups)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(counts, (1, 0));
    assert!(!dir.join("reviews").exists());
}

fn assignment_results(change: Change) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, change == Change::Archive);
    let mut request = give(
        "check-atlas",
        &["Quote the atlas entry", "Which change?", "Compare both reviews"],
    );
    let choices = &mut request["arguments"]["assignments"];
    choices[0]["access"] = json!("parent");
    choices[2]["access"] = json!("parent");
    choices[2]["after"] = json!([1, 2]);
    fs::write(dir.0.join("tool-calls"), json!([request]).to_string()).unwrap();
    let source = project.linked("check", "Use the review tools");
    let receipt = tool_results(&mut project.peer, &project.parent, source);
    let tasks = &receipt["replies"][0]["tasks"];
    assert_eq!(tasks.as_array().map(Vec::len), Some(3), "{receipt}");
    let reader = tasks[0]["child"].as_str().unwrap();
    wait_until("a finished reader and a pending decision", || {
        resume(&mut project.peer, reader)["turns"][0]["state"] == "done"
            && project.status()["requests"][0]["thread"] == tasks[1]["child"]
    });
    assert_eq!(resume(&mut project.peer, reader)["turns"][0]["answer"], ENTRY);
    let decision = project.status()["requests"][0].clone();
    atlas.change(&mut project, change);
    let answer = call(
        &mut handshake(&project.lever.surface),
        json!({"op":"answer","thread":decision["thread"],"request":decision["request"],
        "answer":"reply","responses":{"part":"Recovery"}}),
    );
    assert_eq!(answer["reply"], "ok", "{answer}");
    let results = report(&mut project.peer, &project.parent, source);
    assert_eq!(results.len(), 3);
    for (index, result) in results.iter().enumerate() {
        assert_eq!(result["id"], tasks[index]["task"]);
        assert_eq!(result["state"], "done", "{result}");
    }
    assert_eq!(results[1]["answer"], "Checked recovery");
    assert_eq!(results[2]["answer"], "answered");
    let guides = fs::read_to_string(dir.0.join("guides")).unwrap();
    let before: Vec<Value> = serde_json::from_str(guides.lines().last().unwrap()).unwrap();
    assert_eq!(before.len(), 2);
    assert_eq!(before[0]["task"], tasks[0]["task"]);
    assert_eq!(before[1]["answer"], "Checked recovery");
    let read = send_calls(
        &dir.0,
        &mut project.peer,
        &project.parent,
        json!([{"name":"task_result","arguments":{"task":tasks[0]["task"]}}]),
    );
    let result = tool_results(&mut project.peer, &project.parent, read);
    let direct = &result["replies"][0];
    assert_eq!(direct["id"], tasks[0]["task"], "{result}");
    for row in [&results[0], direct, &before[0]] {
        if change == Change::Keep {
            assert_eq!(row["answer"], ENTRY, "{row}");
        } else {
            atlas.private(&row.to_string());
            assert!(row["answer"].is_null() && row["partial"].is_null() && row["next_task_result"].is_null());
            explains_missing_note(&row["note"]);
        }
    }
    expect_delivery(&store(&project.lever), "delivered");
    assert_eq!(read, source + 2);
    assert_eq!(resume(&mut project.peer, reader)["turns"][0]["answer"], ENTRY);
}

#[test]
fn goal_handoff_recovery_a_current_note_allows_one_report_the_prerequisite_and_task_result() {
    assignment_results(Change::Keep);
}

#[test]
fn goal_handoff_recovery_a_forgotten_note_is_explained_to_the_parent_and_next_assignment() {
    assignment_results(Change::Forget);
}

#[test]
fn goal_handoff_recovery_a_changed_note_cannot_supply_an_answer_or_a_prerequisite() {
    assignment_results(Change::Correct);
}

#[test]
fn goal_handoff_recovery_an_archived_source_cannot_supply_an_answer_or_a_prerequisite() {
    assignment_results(Change::Archive);
}
