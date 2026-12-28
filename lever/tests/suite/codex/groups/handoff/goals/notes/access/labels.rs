use super::*;

const TASK: &str = "stepping stone";
const GROUP: &str = "Maple Bend";

fn labeled_request(briefs: &[&str]) -> Value {
    let mut request = parent_access("review", briefs);
    request["arguments"]["purpose"] = json!(GROUP);
    request["arguments"]["assignments"][0]["purpose"] = json!(TASK);
    request
}

fn no_labels(text: &str) {
    assert!(!text.contains(TASK) && !text.contains(GROUP), "{text}");
}

fn active_reviews(project: &mut Project, dir: &Path, route: Route) -> Value {
    let request = labeled_request(&["part 1", "part 2"]);
    let (_, receipt) = assign(project, dir, request, route);
    let tasks = &receipt["tasks"];
    assert_eq!(tasks.as_array().map(Vec::len), Some(2), "{receipt}");
    wait_until("both reviews to start", || {
        dir.join("ready-1").exists() && dir.join("ready-2").exists()
    });
    tasks.clone()
}

fn goal_labels(protected: bool) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, false);
    let route = if protected {
        Route::SelectedWithLookup
    } else {
        Route::Selected
    };
    let tasks = active_reviews(&mut project, &dir.0, route);
    atlas.change(&mut project, Change::Forget);
    let mut surface = handshake(&project.lever.surface);
    let drawer = call(
        &mut surface,
        json!({
            "op":"project-goals","version":1,"project":project.project,"thread":project.parent
        }),
    );
    let rows = &drawer["status"][project.goal.as_str().unwrap()]["tasks"];
    assert_eq!(rows.as_array().map(Vec::len), Some(2), "{drawer}");
    let terminal = crate::codex::groups::recovery::terminal(
        &dir.0,
        &project.lever,
        &["project", project.project.as_str().unwrap(), "--status"],
        "",
        true,
    );
    fs::write(dir.0.join("release-1"), "").unwrap();
    fs::write(dir.0.join("release-2"), "").unwrap();
    for (row, task) in rows.as_array().unwrap().iter().zip(tasks.as_array().unwrap()) {
        assert_eq!(row["id"], task["task"]);
        assert_eq!(row["child"]["thread"], task["child"]);
        assert!(terminal.contains(task["task"].as_str().unwrap()), "{terminal}");
    }
    let saved: (String, String) = store(&project.lever)
        .query_row(
            "SELECT t.purpose,g.purpose FROM tasks t JOIN task_groups g ON t.group_id=g.id WHERE t.id=?1",
            [tasks[0]["task"].as_str().unwrap()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(saved, (TASK.into(), GROUP.into()));
    if protected {
        no_labels(&format!("{rows} {terminal}"));
    } else {
        assert_eq!(rows[0]["purpose"], TASK);
        assert_eq!(rows[1]["purpose"], GROUP);
        assert!(terminal.contains(TASK) && terminal.contains(GROUP), "{terminal}");
    }
}

#[test]
fn goal_handoff_relay_the_goals_drawer_and_terminal_omit_labels_from_a_protected_brief() {
    goal_labels(true);
}

#[test]
fn goal_handoff_relay_ordinary_labels_remain_in_goals_when_an_unrelated_note_is_forgotten() {
    goal_labels(false);
}

#[test]
fn goal_handoff_relay_the_working_parent_and_its_saved_notice_receive_ids_without_a_forgotten_label() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, false);
    let tasks = active_reviews(&mut project, &dir.0, Route::SelectedWithLookup);
    atlas.change(&mut project, Change::Forget);
    let moved = open(&mut project.peer, &project.parent);
    assert_eq!(
        text_of(&turn_events(&mut project.peer, &project.parent, moved)),
        "answered"
    );
    let mut watcher = handshake(&project.lever.surface);
    resume(&mut watcher, &project.parent);
    let turn = project.linked("notice", "wait");
    read_until(&mut watcher, |e| {
        e["event"] == "text" && e["turn"] == turn && e["text"] == "waiting"
    });
    fs::write(dir.0.join("release-1"), "").unwrap();
    let event = read_until(&mut watcher, |e| {
        e["event"] == "note" && e["turn"] == turn && e["told"].is_object()
    });
    let id = tasks[0]["task"].as_str().unwrap();
    let notices = fs::read_to_string(other.0.join("notices")).unwrap();
    let sent: String = serde_json::from_str(notices.lines().last().unwrap()).unwrap();
    let (recorded, summary): (String, String) = store(&project.lever)
        .query_row(
            "SELECT raw_json,plain_text FROM notes WHERE thread_id=?1 AND turn_number=?2 AND at IS NOT NULL",
            rusqlite::params![project.parent, turn as i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    fs::write(dir.0.join("release-2"), "").unwrap();
    assert_eq!(serde_json::from_str::<String>(&recorded).unwrap(), sent);
    assert_eq!(event["text"], summary);
    assert!(sent.contains(id) && sent.contains("finished"), "{sent}");
    assert!(
        summary.contains("finished") && summary.contains("1 other task"),
        "{summary}"
    );
    no_labels(&format!("{sent} {summary} {event}"));
}

#[test]
fn goal_handoff_relay_a_failed_prerequisite_cannot_repeat_a_forgotten_label_in_the_reason() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, false);
    let mut request = labeled_request(&["Provider unavailable for this handoff", "Check the proof", "part 3"]);
    request["arguments"]["assignments"][1]["after"] = json!([1]);
    let (_, receipt) = assign(&mut project, &dir.0, request, Route::SelectedWithLookup);
    let tasks = &receipt["tasks"];
    assert_eq!(tasks.as_array().map(Vec::len), Some(3), "{receipt}");
    wait_until("one failed prerequisite and one active review", || {
        let status = project.status();
        let rows = status["tasks"].as_array().unwrap();
        rows.iter().filter(|row| row["state"] == "failed").count() == 2 && dir.0.join("ready-3").exists()
    });
    atlas.change(&mut project, Change::Forget);
    let moved = open(&mut project.peer, &project.parent);
    assert_eq!(
        text_of(&turn_events(&mut project.peer, &project.parent, moved)),
        "answered"
    );
    fs::write(dir.0.join("release-3"), "").unwrap();
    let results = report(&mut project.peer, &project.parent, moved);
    assert_eq!(results.len(), 3, "{results:?}");
    let page = delivery::read_again(&mut project, &other.0, &tasks[1]["task"]);
    assert_eq!(results[2]["state"], "done");
    for row in [&results[1], &page] {
        assert_eq!(row["id"], tasks[1]["task"], "{row}");
        assert_eq!(row["state"], "failed");
        assert_eq!(row["prompt_sent"], false);
        assert_eq!(row["after"][0]["task"], tasks[0]["task"], "{row}");
        assert!(
            row["error"].as_str().is_some_and(|reason| reason.contains("failed")),
            "{row}"
        );
    }
    let sent = prompts(&other.0);
    assert!(sent[0].contains(tasks[1]["task"].as_str().unwrap()));
    no_labels(&format!("{sent:?} {results:?} {page}"));
}
