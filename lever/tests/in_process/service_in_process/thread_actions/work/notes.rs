use super::*;
use crowbar_protocol::lever::DelegateAccess;

const NEVER: &str = "Only the main session of a turn the person started";

fn fact(text: &str) -> Value {
    json!({"kind":"fact","text":text})
}

impl Working {
    fn project(&self) -> String {
        self.text("SELECT project_id FROM threads WHERE id=?1", &self.parent)
    }

    fn notes(&mut self) -> Vec<Value> {
        let request = json!({"op":"project-notes","project":self.project()});
        person(&mut self.pair, &request)["notes"].as_array().unwrap().clone()
    }

    fn keeps(&mut self, draft: &Value) {
        let request = json!({"op":"keep-note","project":self.project(),"draft":draft});
        let kept = person(&mut self.pair, &request);
        assert_eq!(kept["reply"], "note-kept", "{kept}");
    }

    pub(super) fn asks(&mut self, session: &str, name: &str, arguments: Value) -> Result<Value, Value> {
        let call = tool(&self.pair, session, name, arguments);
        let pair = &mut self.pair;
        let outcome = pair
            .service
            .handle_request_from(TOOL, false, true, Some(pair.peer), &call, &mut pair.log);
        let mut events = outcome.broadcasts.into_iter().map(|event| event.message);
        match (outcome.reply, events.find(|event| event["event"] == "request")) {
            (None, Some(card)) => Ok(card),
            (Some(reply), None) => Err(reply),
            other => panic!("{other:?}"),
        }
    }

    fn finds(&mut self, session: &str) -> Value {
        let reply = self.asks(session, "find_notes", json!({})).unwrap_err();
        assert_eq!(reply["ok"], true, "{reply}");
        serde_json::from_str(reply["text"].as_str().unwrap()).unwrap()
    }

    fn suggests(&mut self, draft: Value) -> Value {
        self.asks("child", "keep_note", draft).unwrap()
    }

    fn may_not_suggest(&mut self, session: &str, case: &str) {
        let reply = self.asks(session, "keep_note", fact("Fold twice.")).unwrap_err();
        assert_eq!(reply["ok"], false, "{case}");
        assert!(reply["text"].as_str().unwrap().starts_with(NEVER), "{case} {reply}");
        assert!(self.notes().is_empty(), "{case}");
    }

    fn automatic_turn(&mut self, origin: &str) {
        let parent = self.parent.clone();
        offer_high(&self.pair, "main");
        assert!(self.prompt_in(&parent, 2).is_some(), "{origin}");
        let saved = self.text("SELECT origin FROM turns WHERE thread_id=?1 AND turn_number=2", &parent);
        assert_eq!(saved, origin);
    }

    fn suggestion_is_kept(&mut self, case: &str) {
        let before = self.notes().len();
        let card = self.suggests(fact(case));
        let kept = self.pair.answer(&card, "once");
        assert_eq!(kept["reply"], "note-kept", "{case} {kept}");
        assert_eq!(self.pair.next()["ok"], true, "{case}");
        assert_eq!(self.notes().len(), before + 1, "{case}");
    }

    fn reaches_no_other_thread(&mut self) {
        for (name, arguments) in [
            ("list_threads", json!({})),
            ("read_thread", json!({"thread_id":self.pair.target})),
            ("request_thread", json!({"reason":"Compare"})),
        ] {
            let reply = self.asks("child", name, arguments).unwrap_err();
            assert_eq!(reply["ok"], false, "{name}");
        }
    }
}

#[test]
fn a_child_doing_work_looks_notes_up_and_its_suggestion_waits_for_the_person_in_the_parent() {
    let mut working = Working::new("full-access");
    let (parent, child, target) = (
        working.parent.clone(),
        working.child.clone(),
        working.pair.target.clone(),
    );
    let linked = format!("crowbar-thread://{target}#turn-1");
    working.keeps(&json!({"kind":"decision","text":"Use A4.","source":linked}));
    working
        .pair
        .db
        .execute_batch(
            "INSERT INTO projects(id,name) VALUES('p-trips','Trips');
             INSERT INTO project_notes(id,project,kind,text,from_agent,created_at,updated_at,revision)
             VALUES('n-trips','p-trips','fact','The beach is north.',0,1,1,1);",
        )
        .unwrap();
    working.act_as_child();
    let found = working.finds("child");
    assert_eq!(found["matches"], 1, "{found}");
    assert_eq!(found["notes"][0]["source"], linked, "{found}");
    assert!(found["notes"][0].get("source_unavailable").is_none());
    working.reaches_no_other_thread();

    let elsewhere = json!({"kind":"fact","text":"Chosen","source":linked});
    let refused = working.asks("child", "keep_note", elsewhere).unwrap_err();
    assert!(
        refused["text"].as_str().unwrap().starts_with("That source is not"),
        "{refused}"
    );
    std::fs::write(working.pair.project.join("paper.md"), "Paper").unwrap();
    for source in ["https://example.org/paper", "paper.md"] {
        let card = working.suggests(json!({"kind":"fact","text":"Paper","source":source}));
        assert_eq!(card["note"]["source"], source);
        assert_eq!(working.pair.answer(&card, "no")["reply"], "ok");
        working.pair.next();
    }

    let own = format!("crowbar-thread://{child}#turn-1");
    let card = working.suggests(fact("The printer needs A4."));
    assert_eq!((&card["thread"], &card["note"]["source"]), (&json!(child), &json!(own)));
    let tasks = |working: &mut Working| {
        person(&mut working.pair, &json!({"op":"tasks","thread":parent}))["tasks"][0]["waiting"].clone()
    };
    assert_eq!(tasks(&mut working), true);
    let listed = person(&mut working.pair, &json!({"op":"list"}));
    let row = listed["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["thread"] == child);
    let row = row.unwrap_or_else(|| panic!("{listed}"));
    assert_eq!(row["parent"]["thread"], parent);
    assert_eq!(
        (&row["waiting"], &row["pending"][0]["title"]),
        (&json!(true), &json!("Keep this note?"))
    );
    assert_eq!(row["pending"][0]["link"]["request"], card["request"]);

    assert_eq!(working.pair.answer(&card, "once")["reply"], "note-kept");
    assert_ne!(tasks(&mut working), true);
    let told = working.pair.next();
    assert!(told["text"].as_str().unwrap().contains("\"kept\":true"), "{told}");
    let own_note = working.finds("child")["notes"][0].clone();
    assert_eq!(
        (&own_note["text"], &own_note["source"]),
        (&json!("The printer needs A4."), &json!(own))
    );
}

#[test]
fn only_a_child_that_changes_files_is_given_notes() {
    for access in DelegateAccess::ALL {
        let writes = !access.limited();
        for independent in [false, true] {
            let mut working = Working::new("full-access");
            working.keeps(&fact("Use A4."));
            if independent {
                assert_eq!(working.promote()["reply"], "ok", "{access:?}");
            }
            for table in ["tasks", "promotions"] {
                let change = format!("UPDATE {table} SET limited_to=?1");
                working.pair.db.execute(&change, [access.id()]).unwrap();
            }
            working.act_as_child();
            let found = working.asks("child", "find_notes", json!({})).unwrap_err();
            assert_eq!(found["ok"], writes, "{access:?} {independent} {found}");
            assert_eq!(
                found.to_string().contains("Use A4."),
                writes,
                "{access:?} {independent}"
            );
            let suggested = working.asks("child", "keep_note", fact("Fold twice."));
            assert_eq!(suggested.is_ok(), writes, "{access:?} {independent} {suggested:?}");
        }
    }
}

#[test]
fn a_child_reaches_the_person_only_from_work_given_in_a_turn_they_started() {
    for by in ["person", "person, then the parent ends", "report", "wait"] {
        let mut working = if by == "wait" {
            let mut pair = parent("full-access");
            let wait = tool(
                &pair,
                "main",
                "set_wait",
                json!({"on":"time","in_minutes":0.01,"note":"Review the project notes."}),
            );
            assert_eq!(pair.response(&wait)["ok"], true);
            finish_turn(&mut pair.service, &pair.harness, &mut pair.log, &pair.caller, 1);
            let mut early = Working {
                parent: pair.caller.clone(),
                child: String::new(),
                pair,
            };
            early.automatic_turn("wait");
            Working::from_pair(early.pair, "full-access")
        } else {
            Working::new("full-access")
        };
        let (parent, child) = (working.parent.clone(), working.child.clone());
        if by == "report" {
            working.end(&child, 1);
            working.end(&parent, 1);
            working.automatic_turn("task-result");
            let again = give(&working.pair, "two", Some(&child));
            assert_eq!(accepted(&working.pair.response(&again)), child);
            assert!(working.prompt(2).is_some());
        } else if by == "person, then the parent ends" {
            working.end(&parent, 1);
        }
        working.act_as_child();
        assert_eq!(working.finds("child")["matches"], 0, "{by}");
        if by.starts_with("person") {
            working.suggestion_is_kept(by);
        } else {
            working.may_not_suggest("child", by);
        }
    }
}

#[test]
fn a_native_helper_of_a_child_looks_notes_up_and_suggests_none() {
    let mut working = Working::new("full-access");
    let child = working.child.clone();
    working.act_as_child();
    working.pair.harness.register_subagent("helper", Some("child"));
    working.pair.selected(task_helper(&child, "working"));
    assert_eq!(working.finds("helper")["matches"], 0);
    working.may_not_suggest("helper", "helper");
    working.may_not_suggest("another", "a session Lever does not know");
}

#[test]
fn a_childs_suggestion_ends_unkept_with_its_work_and_outlasts_independence() {
    for ending in [
        "child ends",
        "stop child",
        "stop parent",
        "stop all",
        "less access",
        "removed",
        "independent",
    ] {
        let mut working = Working::new("full-access");
        let (parent, child) = (working.parent.clone(), working.child.clone());
        working.act_as_child();
        let card = working.suggests(fact("Fold twice."));
        match ending {
            "child ends" => working.end(&child, 1),
            "stop child" | "stop parent" | "stop all" => {
                let request = match ending {
                    "stop child" => json!({"op":"stop","thread":child}),
                    "stop parent" => json!({"op":"stop","thread":parent}),
                    _ => json!({"op":"stop-all"}),
                };
                assert_eq!(person(&mut working.pair, &request)["reply"], "ok", "{ending}");
            }
            "less access" => working.reports(&parent, "main", "ask-first"),
            "removed" => {
                let request = json!({"op":"remove-project","project":working.project()});
                assert_ne!(person(&mut working.pair, &request)["reply"], "error");
            }
            _ => assert_eq!(working.promote()["reply"], "ok"),
        }
        let reply = working.pair.answer(&card, "once");
        let state = working.text("SELECT state FROM requests WHERE thread_id=?1", &child);
        let expected = match ending {
            "independent" => (json!("note-kept"), "answered", 1),
            "removed" => (json!("invalid-answer"), "waiting", 0),
            _ => (json!("no-request"), "withdrawn", 0),
        };
        let said = if reply["reply"] == "error" {
            &reply["code"]
        } else {
            &reply["reply"]
        };
        assert_eq!((said, state.as_str()), (&expected.0, expected.1), "{ending} {reply}");
        assert_eq!(working.notes().len(), expected.2, "{ending}");
    }
}

#[test]
fn a_thread_that_began_as_a_child_suggests_in_the_persons_turns_and_reaches_no_more_threads() {
    for independent in [false, true] {
        let mut working = Working::new("full-access");
        let child = working.child.clone();
        working.end(&child, 1);
        if independent {
            assert_eq!(working.promote()["reply"], "ok");
        }
        let sent = person(&mut working.pair, &json!({"op":"send","thread":child,"text":"Go on"}));
        assert_eq!(sent["reply"], "sent", "{sent}");
        assert!(working.prompt(2).is_some());
        working.act_as_child();
        assert_eq!(working.finds("child")["matches"], 0);
        working.suggestion_is_kept("The person's own turn");
        working.reaches_no_other_thread();

        working.pair.harness.register_subagent("helper", Some("child"));
        working.pair.selected(task_helper(&child, "working"));
        finish_turn(
            &mut working.pair.service,
            &working.pair.harness,
            &mut working.pair.log,
            &child,
            2,
        );
        working.pair.selected(task_helper(&child, "done"));
        working.pair.selected(HarnessEvent::TextChunk {
            thread_id: child.clone(),
            text: "Going on".into(),
        });
        let origin = "SELECT origin FROM turns WHERE thread_id=?1 ORDER BY turn_number DESC LIMIT 1";
        assert_eq!(working.text(origin, &child), "harness");
        let reply = working.asks("child", "keep_note", fact("One")).unwrap_err();
        assert!(reply["text"].as_str().unwrap().starts_with(NEVER), "{reply}");
    }
}

#[test]
fn a_child_reused_after_its_parent_moved_reaches_neither_projects_notes() {
    let mut working = Working::new("full-access");
    let (parent, child) = (working.parent.clone(), working.child.clone());
    let old = working.project();
    working.keeps(&fact("Print on A4."));
    let folder = working.pair.project.clone();
    working.end(&child, 1);
    working.end(&parent, 1);
    let chosen = "UPDATE threads SET project_state='chosen'";
    working.pair.db.execute(chosen, []).unwrap();
    let outer = json!({"op":"open-project","path":folder.parent().unwrap()});
    let new = person(&mut working.pair, &outer)["project"]
        .as_str()
        .unwrap()
        .to_owned();
    let known = person(&mut working.pair, &json!({"op":"projects"}));
    let place = |id: &str| {
        let project = known["projects"].as_array().unwrap().iter().find(|p| p["id"] == *id);
        let project: crowbar_protocol::lever::ProjectSummary =
            serde_json::from_value(project.unwrap().clone()).unwrap();
        let identity = project.folder_identity(folder.to_str().unwrap()).unwrap();
        json!({"project":id,"cwd":folder,"folder_identity":identity})
    };
    let count = "SELECT CAST(COUNT(*) AS TEXT) FROM turns WHERE thread_id=?1";
    let deadline = Instant::now() + LIMIT;
    while working.state(&parent) != "working" {
        assert!(Instant::now() < deadline, "the child's report starts a turn");
        working.pair.service.on_wake(&mut working.pair.log);
        std::thread::sleep(Duration::from_millis(1));
    }
    offer_high(&working.pair, "main");
    working.prompt_in(&parent, 2);
    working.end(&parent, 2);
    let turns: u64 = working.text(count, &parent).parse().unwrap();
    let (from, to) = (place(&old), place(&new));
    let moves = json!({"op":"move-to-project","thread":parent,"turns":turns,"from":from,"to":to});
    let moved = person(&mut working.pair, &moves);
    assert_ne!(moved["reply"], "error", "{moved}");
    let project = "SELECT project_id FROM threads WHERE id=?1";
    assert_eq!(working.text(project, &parent), new);
    assert_eq!(working.text(project, &child), old);

    let sent = person(&mut working.pair, &json!({"op":"send","thread":parent,"text":"Go on"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    offer_high(&working.pair, "moved");
    let pair = &mut working.pair;
    drive_init_and_session(
        &mut pair.service,
        &pair.harness,
        &mut pair.log,
        &parent,
        "moved",
        "full-access",
    );
    assert!(working.prompt_in(&parent, turns + 1).is_some());
    (working.pair.auth, working.pair.token) = mcp_credentials(&working.pair.harness, &parent);
    let again = json!({"key":"again","assignments":[
        {"instance":"fake","model":MODEL,"effort":"high","brief":"Fix chapter three.","continue_child":child}]});
    let call = tool(&working.pair, "moved", "delegate", again);
    let reused = working.pair.response(&call);
    assert_eq!(reused["ok"], true, "{reused}");
    offer_high(&working.pair, "child");
    assert!(working.prompt(2).is_some());
    working.act_as_child();
    for (tool, arguments) in [("find_notes", json!({})), ("keep_note", fact("Fold twice."))] {
        let refused = working.asks("child", tool, arguments).unwrap_err();
        assert_eq!(refused["ok"], false, "{tool} {refused}");
        assert!(!refused.to_string().contains("A4"), "{refused}");
    }
    for (project, notes) in [(old, 1), (new, 0)] {
        let found = person(&mut working.pair, &json!({"op":"project-notes","project":project}));
        assert_eq!(found["total"], notes, "{found}");
    }
}
