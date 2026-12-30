use super::*;

struct Two {
    working: Working,
    second: String,
}

fn give_files(pair: &Pair, key: &str, files: &Value) -> Value {
    tool(
        pair,
        "main",
        "delegate",
        json!({"key":key,"assignments":[{"instance":"fake","model":MODEL,"effort":"high","brief":"Fix the notes.",
            "purpose":"Notes","files":files,"workspace":{"type":"root"}}]}),
    )
}

impl Two {
    fn new(files: &Value) -> (Self, Value) {
        let mut working = Working::new("full-access");
        let call = give_files(&working.pair, "two", files);
        let reply = working.pair.response(&call);
        let second = accepted(&reply);
        let receipt: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
        let pair = &mut working.pair;
        pair.harness.set_session_effort(
            "second",
            EffortSelector {
                current: "high".into(),
                options: vec![EffortOption {
                    id: "high".into(),
                    name: "High".into(),
                }],
            },
        );
        drive_init_and_session(
            &mut pair.service,
            &pair.harness,
            &mut pair.log,
            &second,
            "second",
            "full-access",
        );
        let prompt = working.prompt_in(&second, 1).unwrap();
        for file in files.as_array().unwrap() {
            assert!(prompt.contains(file.as_str().unwrap()), "{prompt}");
        }
        (Self { working, second }, receipt)
    }

    /// Writes a file in the project, and has the harness of `thread` say so.
    fn edit(&mut self, thread: &str, file: &str, text: &str) -> Vec<Value> {
        let pair = &mut self.working.pair;
        let path = pair.project.join(file);
        std::fs::write(&path, text).unwrap();
        pair.harness.push_event(HarnessEvent::FilesEdited {
            thread_id: thread.to_owned(),
            paths: vec![path],
        });
        let effects = pair.service.on_harness_readable(&mut pair.log);
        effects
            .broadcasts
            .iter()
            .filter(|event| event.message["event"] == "task")
            .map(|event| event.message["task"].clone())
            .collect()
    }

    fn shown(&mut self, field: &str) -> Vec<Value> {
        let parent = self.working.parent.clone();
        let reply = person(&mut self.working.pair, &json!({"op":"resume","thread":parent}));
        let tasks = reply["turns"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|turn| turn["tasks"].as_array().cloned().unwrap_or_default());
        tasks.map(|task| task[field].clone()).collect()
    }
}

#[test]
fn separate_edits_are_quiet_and_a_shared_file_names_both_children_and_keeps_the_persons_edit() {
    let (mut two, receipt) = Two::new(&json!([]));
    assert!(receipt.get("overlaps").is_none(), "{receipt}");
    let (first, second) = (two.working.child.clone(), two.second.clone());
    two.edit(&first, "chapter.md", "one\n");
    let told = two.edit(&second, "notes.md", "two\n");
    let own = told.iter().find(|task| task["child"]["thread"] == *second).unwrap();
    assert_eq!(own["changes"]["reported"], json!(["notes.md"]));
    assert!(told.iter().all(|task| task.get("overlaps").is_none()), "{told:?}");
    let named = |file| json!({"reported":[file],"reported_count":1,"unattributed":[],"unattributed_count":0});
    assert_eq!(two.shown("changes"), [named("chapter.md"), named("notes.md")]);

    let warned = two.edit(&second, "chapter.md", "one and two\n");
    assert_eq!(warned.len(), 2, "{warned:?}");
    for (task, other) in [(&first, &second), (&second, &first)] {
        let task = warned.iter().find(|t| t["child"]["thread"] == **task).unwrap();
        assert_eq!(task["state"], "working");
        assert_eq!(task["overlaps"][0]["thread"], **other);
        assert_eq!(task["overlaps"][0]["evidence"], "reported");
        assert_eq!(task["overlaps"][0]["files"], json!(["chapter.md"]));
    }
    assert_eq!(two.shown("changes"), [Value::Null, named("notes.md")]);
    let chapter = two.working.pair.project.join("chapter.md");
    std::fs::write(&chapter, "one, two and the person\n").unwrap();
    std::fs::write(two.working.pair.project.join("ideas.md"), "mine\n").unwrap();
    let parent = two.working.parent.clone();
    two.working.end(&first, 1);
    two.working.end(&second, 1);
    two.working.end(&parent, 1);
    let results = two.working.prompt_in(&parent, 2).unwrap();
    let evidence: Value = serde_json::from_str(
        results
            .lines()
            .find(|line| line.starts_with('['))
            .unwrap_or_else(|| panic!("{results}")),
    )
    .unwrap();
    assert_eq!(evidence[0]["files"]["reported"], json!(["chapter.md"]), "{results}");
    assert_eq!(evidence[0]["files"]["comparison"], "complete", "{results}");
    let unattributed = evidence[0]["files"]["unattributed"].to_string();
    assert!(unattributed.contains("ideas.md"), "{results}");
    assert_eq!(evidence[0]["overlaps"][0]["evidence"], "reported", "{results}");
    assert!(results.contains("keep the person’s"), "{results}");
    let bases = "SELECT group_concat(DISTINCT coalesce(base,'missing')) FROM turn_changes";
    let named_from: String = two.working.pair.db.query_row(bases, [], |row| row.get(0)).unwrap();
    assert_eq!(named_from, two.working.pair.project.display().to_string());
    assert_eq!(std::fs::read_to_string(&chapter).unwrap(), "one, two and the person\n");
}

#[test]
fn an_open_delegate_gets_the_same_edits_in_both_clients_and_a_new_row_when_the_other_thread_goes_away() {
    for reported in [false, true] {
        let (mut two, _) = Two::new(&json!(["chapter.md"]));
        let (first, second) = (two.working.child.clone(), two.second.clone());
        let mut rows = two.edit(&first, "chapter.md", "one\n");
        if reported {
            rows = two.edit(&second, "chapter.md", "both\n");
        }
        let parent = two.working.parent.clone();
        for (child, other) in [(&first, &second), (&second, &first)] {
            let row = rows.iter().find(|t| t["child"]["thread"] == *child).unwrap();
            assert_eq!(row["state"], "working", "{row}");
            let warning = &row["overlaps"][0];
            assert_eq!(warning["thread"], *other, "{row}");
            assert_eq!(warning["files"], json!(["chapter.md"]));
            assert_eq!(warning["evidence"], if reported { "reported" } else { "expected" });
            let pair = &mut two.working.pair;
            let snapshot = person(pair, &json!({"op":"task-parent","thread":child}));
            let history = person(pair, &json!({"op":"tasks","thread":parent,"watch":true}));
            for tasks in [&snapshot["parent"]["turns"][0]["tasks"], &history["tasks"]] {
                let same = tasks
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|task| task["id"] == row["id"])
                    .unwrap();
                assert_eq!(same["overlaps"], row["overlaps"]);
            }
        }
        let mut changed = two.working.finishes(&second, 1);
        if reported {
            let pair = &mut two.working.pair;
            let deleted = pair.service.handle_request(
                PERSON,
                true,
                false,
                &json!({"op":"delete","thread":second}),
                &mut pair.log,
            );
            assert!(deleted.reply.is_none(), "{:?}", deleted.reply);
            pair.harness.push_event(HarnessEvent::SessionDeleted {
                thread_id: second.clone(),
                result: Ok(()),
            });
            changed = two
                .working
                .rows_until(|work| work.text("SELECT count(*)||'' FROM threads WHERE id=?1", &second) == "0");
        }
        assert!(
            changed.iter().any(|row| {
                row["child"]["thread"] == first && row["state"] == "working" && row.get("overlaps").is_none()
            }),
            "{reported} {changed:?}"
        );
    }
}

#[test]
fn an_open_delegate_can_tell_when_its_parent_history_is_archived() {
    let mut working = Working::new("full-access");
    let (parent, child) = (working.parent.clone(), working.child.clone());
    working.end(&child, 1);
    working.end(&parent, 1);
    working.prompt_in(&parent, 2).unwrap();
    working.end(&parent, 2);
    for archived in [true, false] {
        archive(&mut working, &parent, archived);
        let history = person(&mut working.pair, &json!({"op":"tasks","thread":parent,"watch":true}));
        assert_eq!(history["reply"], "tasks", "{history}");
        assert_eq!(history["archived"].as_bool().unwrap_or(false), archived, "{history}");
        assert_eq!(history["tasks"][0]["child"]["thread"], child);
    }
}

#[test]
fn an_open_delegate_keeps_the_delivered_assignment_beyond_the_parents_recent_turns() {
    let (mut two, _) = Two::new(&json!([]));
    let (first, second, parent) = (
        two.working.child.clone(),
        two.second.clone(),
        two.working.parent.clone(),
    );
    two.edit(&first, "chapter.md", "one\n");
    two.edit(&second, "chapter.md", "both\n");
    two.working.end(&first, 1);
    two.working.end(&second, 1);
    two.working.end(&parent, 1);
    two.working.prompt_in(&parent, 2).unwrap();
    assert_eq!(
        two.working.text(
            "SELECT g.delivery FROM task_groups g JOIN tasks t ON t.group_id=g.id WHERE t.child_thread=?1",
            &first,
        ),
        "delivered"
    );
    let pair = &mut two.working.pair;
    pair.db
        .execute(
            "WITH RECURSIVE newer(n) AS (VALUES(3) UNION ALL SELECT n+1 FROM newer WHERE n<66)
         INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,ended_at)
         SELECT ?1,n,'Continue','Done','done',n,n FROM newer",
            [&parent],
        )
        .unwrap();
    let history = person(pair, &json!({"op":"tasks","thread":parent}));
    let row = history["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["child"]["thread"] == first)
        .unwrap();
    assert_eq!(row["state"], "done");
    assert_eq!(row["overlaps"][0]["thread"], second);
    let snapshot = person(pair, &json!({"op":"task-parent","thread":first}));
    let record = &snapshot["parent"];
    assert!(record["turns"][0]["turn"].as_u64().unwrap() > 1);
    let earlier = record["earlier_tasks"].as_array().cloned().unwrap_or_default();
    let matches: Vec<_> = earlier.iter().filter(|task| task["id"] == row["id"]).collect();
    assert_eq!(matches, [row], "{earlier:?}");
    let ordinary = person(pair, &json!({"op":"resume","thread":parent}));
    assert!(
        ordinary["earlier_tasks"]
            .as_array()
            .is_none_or(|tasks| tasks.iter().all(|task| task["id"] != row["id"]))
    );
}

#[test]
fn a_file_no_harness_accounts_for_shows_on_the_task_once_the_folder_is_compared() {
    let mut working = Working::new("full-access");
    let child = working.child.clone();
    std::fs::write(working.pair.project.join("by-command.md"), "one\n").unwrap();
    let pair = &mut working.pair;
    finish_turn(&mut pair.service, &pair.harness, &mut pair.log, &child, 1);
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let woken = working.pair.service.on_wake(&mut working.pair.log);
        let mut tasks = woken.broadcasts.iter().filter(|event| event.message["event"] == "task");
        if tasks.any(|event| event.message["task"]["changes"]["unattributed"] == json!(["by-command.md"])) {
            break;
        }
        assert!(Instant::now() < deadline, "no task named the file");
        std::thread::sleep(Duration::from_millis(1));
    }
    let compared = "SELECT (c.compared_at BETWEEN t.ended_at-1 AND unixepoch())||'' FROM turn_changes c
                    JOIN turns t ON t.id=c.turn_id WHERE t.thread_id=?1";
    assert_eq!(working.text(compared, &child), "1");
}

#[test]
fn a_report_names_each_change_and_says_nothing_of_files_when_there_is_none() {
    for changed in [false, true] {
        let mut working = Working::new("full-access");
        let (parent, child) = (working.parent.clone(), working.child.clone());
        if changed {
            let path = working.pair.project.join("left-alone.md");
            std::fs::write(&path, "one\n").unwrap();
            std::fs::write(working.pair.project.join("by-command.md"), "one\n").unwrap();
            working.pair.harness.push_event(HarnessEvent::FilesEdited {
                thread_id: child.clone(),
                paths: vec![path],
            });
            working.pair.service.on_harness_readable(&mut working.pair.log);
        }
        working.end(&child, 1);
        working.end(&parent, 1);
        let report = working.prompt_in(&parent, 2).unwrap();
        assert!(report.starts_with("Results for turn 1.\n"), "{report}");
        assert!(report.contains("\"comparison\":\"complete\""), "{report}");
        for said in [
            "\"reported\":[\"left-alone.md\"]",
            "\"unattributed\":[\"by-command.md\"]",
            "said to leave the project alone, tell the person which child",
            "Check what a child changed",
        ] {
            assert_eq!(report.contains(said), changed, "{said}: {report}");
        }
    }
}

#[test]
fn a_file_changed_when_background_work_reports_back_belongs_to_the_task() {
    let mut working = Working::new("full-access");
    let (parent, child) = (working.parent.clone(), working.child.clone());
    let helper = |state: &str| HarnessEvent::SubagentUpdated {
        thread_id: child.clone(),
        harness_subagent_id: "helper".into(),
        title: Some("Count the pages".into()),
        state: Some(state.into()),
        error: None,
        launch: None,
    };
    working.pair.harness.push_event(helper("working"));
    working.pair.service.on_harness_readable(&mut working.pair.log);
    let pair = &mut working.pair;
    finish_turn(&mut pair.service, &pair.harness, &mut pair.log, &child, 1);
    working.pair.service.on_wake(&mut working.pair.log);
    assert_eq!(working.task(), "working");
    let path = working.pair.project.join("pages.md");
    std::fs::write(&path, "twelve\n").unwrap();
    working.pair.harness.push_events([
        helper("done"),
        HarnessEvent::TextChunk {
            thread_id: child.clone(),
            text: "Twelve pages".into(),
        },
        HarnessEvent::FilesEdited {
            thread_id: child.clone(),
            paths: vec![path],
        },
    ]);
    working.pair.service.on_harness_readable(&mut working.pair.log);
    working.end(&child, 2);
    let task = person(&mut working.pair, &json!({"op":"tasks","thread":parent}))["tasks"][0].clone();
    assert_eq!(task["changes"]["reported"], json!(["pages.md"]), "{task}");
    working.end(&parent, 1);
    let report = working.prompt_in(&parent, 2).unwrap();
    assert!(report.contains("\"reported\":[\"pages.md\"]"), "{report}");
    assert!(report.contains("\"comparison\":\"partial\""), "{report}");
    assert!(report.contains("some changes may be missing"), "{report}");
}

#[test]
fn a_result_read_while_lever_still_compares_the_folder_comes_back_with_the_whole_comparison() {
    let mut working = Working::new("full-access");
    let (parent, child) = (working.parent.clone(), working.child.clone());
    std::fs::write(working.pair.project.join("by-command.md"), "one\n").unwrap();
    working.pair.service.hold_comparisons_for_test(true);
    working.end(&child, 1);
    let early = working.result();
    assert_eq!(early["files"]["comparison"], "unavailable", "{early}");
    assert_eq!(early["return_pending"], true, "{early}");
    working.pair.service.hold_comparisons_for_test(false);
    working.end(&parent, 1);
    let report = working.prompt_in(&parent, 2).unwrap();
    assert!(report.contains("\"comparison\":\"complete\""), "{report}");
    assert!(report.contains("by-command.md"), "{report}");
}

#[test]
fn a_result_read_after_the_comparison_is_not_reported_again() {
    let mut working = Working::new("full-access");
    let (parent, child) = (working.parent.clone(), working.child.clone());
    working.end(&child, 1);
    let deadline = Instant::now() + LIMIT;
    loop {
        let result = working.result();
        if result["files"]["comparison"] == "complete" {
            assert!(result.get("return_pending").is_none(), "{result}");
            break;
        }
        assert!(Instant::now() < deadline, "{result}");
    }
    working.end(&parent, 1);
    working.pair.service.on_wake(&mut working.pair.log);
    let delivery = "SELECT delivery FROM task_groups WHERE parent_thread=?1";
    assert_eq!(working.text(delivery, &parent), "manual");
    let turns = "SELECT count(*)||'' FROM turns WHERE thread_id=?1";
    assert_eq!(working.text(turns, &parent), "1");
}

#[test]
fn expected_files_warn_at_the_start_and_stop_still_ends_the_work() {
    let (mut two, _) = Two::new(&json!(["drafts"]));
    let first = two.working.child.clone();
    let warned = two.edit(&first, "drafts", "a file named as the folder\n");
    assert_eq!(warned.len(), 2, "{warned:?}");
    assert!(warned.iter().all(|t| t["overlaps"][0]["evidence"] == "expected"));
    let call = give_files(&two.working.pair, "three", &json!(["drafts/one.md"]));
    let reply = two.working.pair.response(&call);
    let receipt: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
    let evidence: Vec<_> = receipt["tasks"][0]["overlaps"].as_array().unwrap().iter().collect();
    assert_eq!(evidence.len(), 2, "{receipt}");
    assert!(evidence.iter().all(|o| o["evidence"] == "expected"), "{receipt}");
    let parent = two.working.parent.clone();
    let stopped = person(&mut two.working.pair, &json!({"op":"stop","thread":parent}));
    assert_eq!(stopped["reply"], "ok", "{stopped}");
}

#[test]
fn naming_files_does_not_keep_a_child_from_changing_others() {
    let (mut two, receipt) = Two::new(&json!(["drafts"]));
    assert_eq!(receipt["tasks"][0]["access"], "parent", "{receipt}");
    let second = two.second.clone();
    let told = two.edit(&second, "index.md", "one\n");
    let own = told.iter().find(|task| task["child"]["thread"] == *second).unwrap();
    assert_eq!(own["state"], "working", "{own}");
    assert_eq!(own["changes"]["reported"], json!(["index.md"]), "{own}");
    assert!(own.get("overlaps").is_none(), "{own}");
    two.working.child.clone_from(&second);
    two.working.end(&second, 1);
    assert_eq!(two.working.task(), "done");
}

#[test]
fn files_outside_the_folder_are_refused() {
    let working = &mut Working::new("full-access");
    for files in [
        json!(["../other"]),
        json!(["/etc/hosts"]),
        json!([""]),
        json!(["a\nb"]),
        json!("src"),
    ] {
        let call = give_files(&working.pair, "bad", &files);
        let reply = working.pair.response(&call);
        assert_eq!(reply["ok"], false, "{files} {reply}");
    }
}
