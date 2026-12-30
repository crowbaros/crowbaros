use super::*;

pub(super) struct Conversation {
    project: String,
    thread: String,
    goals: [Value; 2],
}

impl Conversation {
    pub(super) fn open(plan: &mut Plan) -> Self {
        plan.open(0);
        let project = plan
            .working
            .text("SELECT project_id FROM threads WHERE id=?1", &plan.working.parent);
        let pair = &mut plan.working.pair;
        let send = json!({"op":"send","project":project,"conversation":project,"draft_key":format!("{:032x}", 1),
            "text":"Check references and draft two endings.","cwd":pair.project,"mode":FULL,"instance":"fake"});
        let sent = by_person(pair, &send);
        let thread = sent["thread"].as_str().unwrap_or_else(|| panic!("{sent}")).to_owned();
        plan.working.opens(&thread, 1, MODEL);
        let goals = [(2, "Check references"), (3, "Draft endings")].map(|(key, text)| {
            let add = json!({"op":"change-goal","version":1,"project":project,"thread":thread,
                "key":format!("{key:032x}"),"change":{"kind":"add","turn":1,"text":text,
                    "stop_when":"The manuscript changes"}});
            let saved = person(&mut plan.working.pair, &add);
            assert_eq!(saved["reply"], "goal-changed", "{saved}");
            saved["goal"]["goal"].clone()
        });
        Self { project, thread, goals }
    }

    pub(super) fn status(&self, plan: &mut Plan) -> Value {
        let request = json!({"op":"project-goals","version":1,"project":self.project,"thread":self.thread});
        let pair = &mut plan.working.pair;
        let page = person(pair, &request);
        assert_eq!(page["reply"], "project-goals", "{page}");
        assert_eq!(page, by_person(pair, &request));
        page
    }

    fn delegate(&self, plan: &mut Plan, goal: usize, revision: u64, key: &str) -> Value {
        let args = json!({"key":key,"goal":{"goal":self.goals[goal],"expected_revision":revision},
            "assignments":[step("fake",key,&[])]});
        plan.working.calls_tool(&self.thread, "delegate", args)
    }

    fn admit(&self, plan: &mut Plan, goal: usize, revision: u64, key: &str) -> String {
        let reply = self.delegate(plan, goal, revision, key);
        let given = receipt(&reply);
        let task = &given["tasks"][0];
        assert_eq!(task["project_limit"], 1, "{given}");
        assert!(task.get("child").is_none());
        task["task"].as_str().unwrap().to_owned()
    }
}

fn other_project(plan: &mut Plan) -> String {
    let pair = &mut plan.working.pair;
    let art = pair._dir.0.join("Art");
    let opened = by_person(pair, &json!({"op":"open-project","path":art,"create":true}));
    assert_eq!(opened["reply"], "project-saved", "{opened}");
    let book = std::mem::replace(&mut pair.project, art);
    pair.harness.take_calls();
    offer_model(pair, "fake", MODEL);
    let send = json!({"op":"send","project":opened["project"],"text":"Check the cover.",
        "cwd":pair.project,"mode":FULL,"instance":"fake"});
    let sent = by_person(pair, &send);
    let parent = sent["thread"].as_str().unwrap_or_else(|| panic!("{sent}"));
    pair.project = book;
    plan.working.opens(parent, 1, MODEL);
    let member = give_to(&mut plan.working, parent, "cover");
    let child = member["child"].as_str().unwrap_or_else(|| panic!("{member}"));
    plan.working.opens(child, 1, MODEL);
    assert_eq!(
        capacity(&mut plan.working, parent)["project"],
        json!({"limit":3,"active":1,"queued":0})
    );
    child.to_owned()
}

fn finish_next(plan: &mut Plan, book: &Conversation, id: &str, left: usize) {
    let next = format!("assignment {id} takes the project place with {left} left");
    plan.until(&next, |plan| {
        let working = &plan.working;
        let state = working.text("SELECT state FROM tasks WHERE id=?1", id);
        if state != "starting" {
            assert_eq!(
                state,
                "working",
                "{next}: {}",
                working.text("SELECT error FROM tasks WHERE id=?1", id)
            );
            return true;
        }
        let running = working.text(
            "SELECT group_concat(t.id) FROM tasks t JOIN meta b ON b.key='task_project:'||t.group_id
             WHERE b.value=?1 AND t.ended_at IS NULL AND t.child_thread IS NOT NULL",
            &book.project,
        );
        assert!(running.is_empty(), "{next}: {running} went first");
        false
    });
    let child = child_of(&plan.working, id);
    let before = book.status(plan);
    let starting = &before["capacity"];
    assert_eq!(starting["running"], 0, "{before}");
    assert_eq!(starting["waiting"], left + 1);
    assert_eq!(starting["waiting_with_place"], 1);
    assert_eq!(starting["tasks"][0]["task"], id);
    assert_eq!(
        starting["tasks"][0]["waiting_for"],
        "Holding a project place · Waiting to start"
    );
    plan.working.opens(&child, 1, MODEL);
    let status = book.status(plan);
    let queue = &status["capacity"];
    assert_eq!(queue["running"], 1, "{status}");
    assert_eq!(queue["waiting"], left, "{status}");
    assert_eq!(queue["tasks"][0]["task"], id);
    assert!(queue["tasks"][0].get("waiting_for").is_none());
    plan.working.finishes(&child, 1);
    plan.until("the assignment releases its place", |plan| {
        plan.working.task_of(&child) == "done"
    });
    let calls = plan.working.pair.harness.calls();
    let starts = calls.iter().filter(|call| {
        matches!(call,
        RecordedCall::SendPrompt { thread_id, turn:1, .. } if thread_id == &child)
    });
    assert_eq!(starts.count(), 1);
}

#[test]
fn stopping_or_correcting_a_goal_withdraws_its_pending_role_lookup() {
    for change in ["stop", "correct", "stop another goal"] {
        let mut plan = limited(&[assign("fake")]);
        let book = Conversation::open(&mut plan);
        let session = plan.working.turn_to(&book.thread);
        let pair = &mut plan.working.pair;
        let mut member = step("fake", "citations", &[]);
        member["role"] = json!("reviewer");
        let args = json!({"key":"check","goal":{"goal":book.goals[0],"expected_revision":1},
            "assignments":[member]});
        let call = tool(pair, &session, "delegate", args);
        assert_eq!(pair.begin(&call), None);
        let action = match change {
            "stop" => json!({"kind":"stop","goal":book.goals[0],"expected_revision":1}),
            "correct" => json!({"kind":"correct","goal":book.goals[0],"expected_revision":1,
                "text":"Check the footnotes only."}),
            _ => json!({"kind":"stop","goal":book.goals[1],"expected_revision":1}),
        };
        let update = json!({"op":"change-goal","version":1,"project":book.project,"thread":book.thread,
            "key":format!("{:032x}", 4),"change":action});
        let saved = person(pair, &update);
        assert_eq!(saved["reply"], "goal-changed", "{saved}");
        let reply = pair.next();
        if change == "stop another goal" {
            assert_eq!(receipt(&reply)["tasks"][0]["project_limit"], 1);
            assert_eq!(pair.count("tasks"), 2);
        } else {
            refused(&reply, "stopped before it began");
            assert_eq!(pair.count("tasks"), 1);
        }
    }
}

#[test]
fn two_goals_and_an_independent_parent_drain_in_order_while_messages_and_another_project_proceed() {
    let mut plan = limited(&[assign("fake")]);
    let book = Conversation::open(&mut plan);
    let first = book.admit(&mut plan, 0, 1, "references");
    let parent = plan.working.pair.target.clone();
    let middle = give_to(&mut plan.working, &parent, "index");
    let index = middle["task"].as_str().unwrap();
    let second = book.admit(&mut plan, 1, 1, "endings");
    let last = book.admit(&mut plan, 0, 1, "footnotes");
    assert_eq!(book.admit(&mut plan, 0, 1, "references"), first);
    refused(
        &book.delegate(&mut plan, 1, 1, "extra"),
        "This parent has 0 of 3 places free.",
    );
    assert_eq!(plan.working.pair.count("tasks"), 5);
    let page = book.status(&mut plan);
    let queue = &page["capacity"];
    assert_eq!(queue["source"], "project");
    assert_eq!(queue["limit"], 1);
    assert_eq!(queue["running"], 1);
    assert_eq!(queue["waiting"], 4);
    assert_eq!(queue["tasks"][0]["task"], plan.ids[0]);
    assert_eq!(page["goals"][0]["stop_when"], "The manuscript changes");
    let order = [first.as_str(), index, &second, &last];
    for (i, id) in order.iter().enumerate() {
        let row = &queue["tasks"][i + 1];
        assert_eq!(row["task"], *id);
        assert_eq!(row["position"], i + 1);
        assert!(row["waiting_for"].as_str().unwrap().contains("place in this project"));
        assert!(row.get("brief").is_none());
        assert!(child_of(&plan.working, id).is_empty());
    }
    assert_eq!(queue["tasks"][1]["goal"], book.goals[0]);
    assert_eq!(queue["tasks"][2]["parent"], parent);
    assert!(queue["tasks"][2].get("goal").is_none());
    assert_eq!(queue["tasks"][3]["goal"], book.goals[1]);
    plan.working.finishes(&book.thread, 1);
    let question = "How many endings did I ask for?";
    let send = json!({"op":"send","thread":book.thread,"conversation":book.project,"draft_key":format!("{:032x}",4),
        "expected_mode":FULL,"workspace":{"type":"root","folder":plan.working.pair.project},"text":question});
    let sent = by_person(&mut plan.working.pair, &send);
    assert_eq!(sent["turn"], 2, "{sent}");
    assert!(plan.working.prompt_in(&book.thread, 2).unwrap().contains(question));
    plan.working.finishes(&book.thread, 2);
    assert_eq!(plan.working.turn_state(&book.thread, 2), "done");
    let cover = other_project(&mut plan);
    assert_eq!(book.status(&mut plan)["capacity"], *queue);
    plan.ends(0, "Index started.", TurnOutcome::Done);
    for (i, id) in order.iter().enumerate() {
        finish_next(&mut plan, &book, id, order.len() - i - 1);
    }
    let empty = book.status(&mut plan);
    assert_eq!(empty["capacity"]["running"], 0);
    assert_eq!(empty["capacity"]["waiting"], 0);
    assert_eq!(empty["capacity"]["tasks"], json!([]));
    assert_eq!(plan.working.task_of(&cover), "working");
    plan.working.finishes(&cover, 1);
    assert_eq!(plan.working.pair.count("tasks"), 6);
}

#[test]
fn a_stop_and_a_lost_correction_receipt_survive_restart_without_releasing_obsolete_briefs() {
    let mut plan = limited(&[assign("fake")]);
    let book = Conversation::open(&mut plan);
    let first = book.admit(&mut plan, 0, 1, "references");
    let second = book.admit(&mut plan, 1, 1, "endings");
    let parent = plan.working.pair.target.clone();
    let kept = give_to(&mut plan.working, &parent, "index");
    let index = kept["task"].as_str().unwrap();
    let change = |key, change: Value| {
        json!({
            "op":"change-goal","version":1,"project":book.project,"thread":book.thread,
            "key":format!("{key:032x}"),"change":change
        })
    };
    let stop = change(4, json!({"kind":"stop","goal":book.goals[0],"expected_revision":1}));
    let correct = change(
        5,
        json!({"kind":"correct","goal":book.goals[1],"expected_revision":1,
        "text":"Keep the second ending and restore the last sentence"}),
    );
    let stopped = by_person(&mut plan.working.pair, &stop);
    assert_eq!(stopped["goal"]["state"], "stopped", "{stopped}");
    let after = book.status(&mut plan);
    assert_eq!(after["capacity"]["waiting"], 2);
    assert_eq!(after["capacity"]["tasks"][1]["task"], second);
    let pair = &mut plan.working.pair;
    let lost = pair
        .service
        .handle_request(PERSON, false, false, &correct, &mut pair.log);
    assert!(lost.broadcasts.iter().any(|b| b.message["event"] == "goals-changed"));
    pair.service.on_peer_gone(PERSON);
    assert_eq!(book.delegate(&mut plan, 1, 1, "stale")["ok"], false);
    let replacement = book.admit(&mut plan, 1, 2, "revision");
    let status = book.status(&mut plan);
    let before = &status["capacity"];
    assert_eq!(before["running"], 1);
    assert_eq!(before["waiting"], 2);
    assert_eq!(before["tasks"][1]["task"], index);
    assert_eq!(before["tasks"][2]["task"], replacement);
    assert_eq!(before["tasks"][2]["revision"], 2);
    plan.working.finishes(&book.thread, 1);
    assert_eq!(plan.working.turn_state(&book.thread, 1), "done");
    let mut plan = restart_limited(plan);
    for change in [&stop, &correct] {
        let pair = &mut plan.working.pair;
        let replay = pair.service.handle_request(PERSON, true, false, change, &mut pair.log);
        assert!(replay.broadcasts.is_empty());
        let saved = replay.reply.unwrap();
        assert_eq!(saved["replayed"], true, "{saved}");
        assert_eq!(saved["goal"]["revision"], 2);
    }
    assert_eq!(give_to(&mut plan.working, &parent, "index")["task"], index);
    finish_next(&mut plan, &book, index, 1);
    finish_next(&mut plan, &book, &replacement, 0);
    let after = book.status(&mut plan);
    assert_eq!(after["capacity"]["source"], "default");
    assert_eq!(after["capacity"]["limit"], 1);
    assert_eq!(after["capacity"]["tasks"], json!([]));
    assert_eq!(after["goals"][0]["state"], "stopped");
    assert_eq!(after["goals"][1]["revision"], 2);
    assert_eq!(plan.working.pair.count("tasks"), 5);
    for stale in [first, second] {
        assert_eq!(
            plan.working.text("SELECT state FROM tasks WHERE id=?1", &stale),
            "stopped"
        );
        assert!(child_of(&plan.working, &stale).is_empty());
    }
}

fn restart_limited(plan: Plan) -> Plan {
    plan.restart(|store, harness, fulcrum, dir, log| {
        let mut service = serve_fleet(HarnessKind::OpenCode, store, harness, fulcrum, dir, log);
        let set = json!({"op":"set-delegation","expected":{},"delegation":{"per_project":1}});
        let saved = service.handle_request(PERSON, true, false, &set, log).reply.unwrap();
        assert_eq!(saved["reply"], "ok", "{saved}");
        service
    })
}

#[test]
fn an_interrupted_goal_cannot_spend_a_place_that_frees_up_after_restart() {
    let mut plan = limited(&[assign("fake")]);
    let book = Conversation::open(&mut plan);
    let task = book.admit(&mut plan, 0, 1, "references");
    let mut plan = restart_limited(plan);
    plan.until("the interrupted source holds its assignment", |plan| {
        plan.working.text("SELECT state FROM tasks WHERE id=?1", &task) == "failed"
    });
    let error = plan.working.text("SELECT error FROM tasks WHERE id=?1", &task);
    assert!(error.contains("Work was interrupted"), "{error}");
    assert!(child_of(&plan.working, &task).is_empty());
    assert_eq!(book.status(&mut plan)["capacity"]["tasks"], json!([]));
}

#[test]
fn room_for_a_goal_does_not_restore_lost_access_an_old_folder_or_a_disallowed_harness() {
    for change in [
        "Access or the harness changed",
        "folder changed",
        "does not allow delegation",
    ] {
        let mut plan = limited(&[assign("fake")]);
        let book = Conversation::open(&mut plan);
        let task = book.admit(&mut plan, 0, 1, "references");
        match change {
            "Access or the harness changed" => plan.working.reports(&book.thread, &book.thread, "ask-first"),
            "folder changed" => {
                let folder = &plan.working.pair.project;
                std::fs::rename(folder, folder.with_extension("original")).unwrap();
                std::fs::create_dir(folder).unwrap();
            }
            _ => {
                let pair = &mut plan.working.pair;
                let limit = json!({"op":"set-project-delegation","expected":[],
                    "projects":[{"folder":pair.project,"allowed":["codex"]}]});
                assert_eq!(by_person(pair, &limit)["reply"], "ok");
            }
        }
        settings(&mut plan.working, json!({"per_project":2}));
        plan.until("the changed assignment ends without starting", |plan| {
            plan.working.text("SELECT state FROM tasks WHERE id=?1", &task) == "failed"
        });
        let error = plan.working.text("SELECT error FROM tasks WHERE id=?1", &task);
        assert!(error.contains(change), "{error}");
        assert!(child_of(&plan.working, &task).is_empty());
        assert_eq!(plan.working.pair.count("tasks WHERE child_thread IS NOT NULL"), 1);
    }
}

#[test]
fn the_project_queue_and_next_step_use_the_same_limit_during_a_change() {
    let mut plan = limited(&[assign("fake")]);
    let book = Conversation::open(&mut plan);
    let task = book.admit(&mut plan, 0, 1, "references");
    plan.working.finishes(&book.thread, 1);
    let goal = book.goals[0].as_str().unwrap();
    let before = book.status(&mut plan);
    let old = before["status"][goal]["next"].as_str().unwrap();
    assert!(old.contains("Limit of 1"), "{before}");
    settings(&mut plan.working, json!({"per_project":2}));
    let page = book.status(&mut plan);
    assert_eq!(page["capacity"]["limit"], 2);
    let current = &page["status"][goal];
    assert_eq!(current["tasks"][0]["id"], task);
    assert_ne!(current["next"], old, "{page}");
    assert_eq!(current["next"], page["capacity"]["tasks"][1]["waiting_for"]);
    assert_eq!(current["tasks"][0]["waiting"], current["next"]);
}

#[test]
fn project_capacity_counts_native_work_until_the_last_helper_finishes() {
    let mut plan = limited(&[assign("fake")]);
    let book = Conversation::open(&mut plan);
    let child = plan.child(0).unwrap();
    plan.working.pair.selected(task_helper(&child, "working"));
    plan.working.finishes(&child, 1);
    assert_eq!(plan.working.turn_state(&child, 1), "done");
    let page = book.status(&mut plan);
    let queue = &page["capacity"];
    assert_eq!(queue["running"], 1, "{queue}");
    assert_eq!(queue["waiting_with_place"], 0);
    assert!(queue["tasks"][0].get("waiting_for").is_none());
    plan.working.pair.harness.push_event(task_helper(&child, "done"));
    plan.until("the task ends", |p| p.row(0).get("ended").is_some());
    let after = book.status(&mut plan);
    assert_eq!(after["capacity"]["running"], 0);
    assert_eq!(after["capacity"]["waiting"], 0);
}

#[test]
fn project_capacity_counts_a_harness_reporting_after_the_helper_finishes() {
    let mut plan = limited(&[assign("fake")]);
    let book = Conversation::open(&mut plan);
    let child = plan.child(0).unwrap();
    plan.working.pair.selected(task_helper(&child, "working"));
    plan.working.finishes(&child, 1);
    let pair = &mut plan.working.pair;
    pair.harness.push_events([
        task_helper(&child, "done"),
        HarnessEvent::TextChunk {
            thread_id: child.clone(),
            text: "Twelve pages.".into(),
        },
    ]);
    pair.service.on_harness_readable(&mut pair.log);
    assert_eq!(plan.working.turn_state(&child, 2), "working");
    let page = book.status(&mut plan);
    assert_eq!(page["capacity"]["running"], 1, "{}", page["capacity"]);
    assert_eq!(page["capacity"]["waiting_with_place"], 0);
    plan.working.finishes(&child, 2);
    plan.until("the report releases the place", |p| p.row(0).get("ended").is_some());
    assert_eq!(book.status(&mut plan)["capacity"]["running"], 0);
}

#[test]
fn project_capacity_stops_asking_while_an_answer_waits_to_be_saved() {
    for trigger in ["RAISE(ABORT,'full')", "RAISE(IGNORE)"] {
        for ended in [true, false] {
            permission_answer_while_saving(trigger, ended);
        }
    }
}

fn permission_answer_while_saving(trigger: &str, ended: bool) {
    let mut plan = limited(&[assign("fake")]);
    let book = Conversation::open(&mut plan);
    let child = plan.child(0).unwrap();
    plan.working.pair.harness.push_event(HarnessEvent::PermissionRequested {
        thread_id: child.clone(),
        harness_subagent_id: None,
        subagent_title: None,
        handle: 77,
        harness_call_id: "check".into(),
        kind: Some("command".into()),
        title: "Check the book".into(),
        detail: None,
        path: None,
        answers: vec![("once".into(), "Allow once".into())],
        questions: Vec::new(),
    });
    plan.working.rows_until(|w| w.pair.count("requests") == 1);
    let request = plan.working.text("SELECT id FROM requests WHERE thread_id=?1", &child);
    if ended {
        plan.working.finishes(&child, 1);
    }
    let before = book.status(&mut plan);
    assert_eq!(
        before["capacity"]["tasks"][0]["waiting_for"],
        "Holding a project place · Waiting for you"
    );
    let pair = &mut plan.working.pair;
    pair.db
        .execute_batch(&format!(
            "CREATE TRIGGER deny_answer BEFORE UPDATE ON requests BEGIN SELECT {trigger}; END;"
        ))
        .unwrap();
    let answer = person(
        pair,
        &json!({"op":"answer","thread":child,"request":request,"answer":"once"}),
    );
    assert_eq!(answer["reply"], "ok", "{answer}");
    let after = book.status(&mut plan);
    let status = &after["capacity"];
    assert_eq!(status["running"], u64::from(!ended), "{status}");
    assert_eq!(status["waiting_with_place"], u64::from(ended));
    assert_eq!(
        status["tasks"][0]["waiting_for"].as_str(),
        ended.then_some("Holding a project place · Saving the result")
    );
    plan.working.pair.db.execute_batch("DROP TRIGGER deny_answer").unwrap();
    if !ended {
        plan.working.finishes(&child, 1);
    }
    plan.until("the answer and outcome are saved", |p| p.row(0).get("ended").is_some());
    assert_eq!(book.status(&mut plan)["capacity"]["waiting_with_place"], 0);
    assert_eq!(
        plan.working
            .text("SELECT state||':'||answer FROM requests WHERE id=?1", &request),
        "answered:once"
    );
}

#[test]
fn project_capacity_notifies_both_desktop_transitions_for_an_independent_parent() {
    for nested in [false, true] {
        desktop_transitions(nested, None);
    }
}

#[test]
fn project_capacity_refreshes_when_a_desktop_answer_is_retired_on_completion() {
    for nested in [false, true] {
        desktop_transitions(nested, Some("RAISE(ABORT,'full')"));
    }
}

#[test]
fn project_capacity_retires_a_desktop_answer_even_when_storage_skips_the_delete() {
    for nested in [false, true] {
        desktop_transitions(nested, Some("RAISE(IGNORE)"));
    }
}

fn desktop_transitions(nested: bool, delay: Option<&str>) {
    use crate::common::fake_root_helper::{Answer, FakeRootHelper};
    use std::sync::mpsc;
    let mut plan = limited(&[assign("fake")]);
    let book = Conversation::open(&mut plan);
    let child = plan.child(0).unwrap();
    let parent = plan.working.parent.clone();
    if nested {
        settings(&mut plan.working, json!({"per_project":2}));
        let assignment = give_to(&mut plan.working, &child, "index");
        let other = assignment["child"].as_str().unwrap();
        plan.working.opens(other, 1, MODEL);
        plan.working.rows_from(other, "read_clipboard", json!({}));
        assert_eq!(plan.working.row_of(&parent, &child)["waiting"], true);
        let current = book.status(&mut plan);
        assert_eq!(current["capacity"]["limit"], 2);
        assert_eq!(current["capacity"]["waiting_with_place"], 1);
        assert_eq!(current["capacity"]["running"], 1);
    }
    let pair = &mut plan.working.pair;
    let (answer, hold) = mpsc::channel();
    let mut replies = Some(hold);
    let root = FakeRootHelper::spawn(&pair._dir.0.join("approval.sock"), move |_| {
        Answer::Hold(replies.take().unwrap())
    });
    pair.service.set_root_helper_socket(root.path.clone());
    let (auth, session) = mcp_credentials(&pair.harness, &child);
    let call = json!({"op":"mcp-call","tool":"run_as_root","auth":auth,"session":session,
        "arguments":{"argv":["true"]}});
    let outcome = pair.service.handle_request(81, false, true, &call, &mut pair.log);
    assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
    root.wait_for_requests(1);
    let mut changes = Vec::new();
    let mut record = |event: &crowbar_lever::service::Broadcast| {
        if event.thread_id == parent
            && event.message["event"] == "task"
            && event.message["task"]["child"]["thread"] == child
        {
            changes.push(event.message["task"]["waiting"] == true);
        }
    };
    outcome.broadcasts.iter().for_each(&mut record);
    let before = book.status(&mut plan);
    let (finish, active) = mpsc::channel();
    let pair = &mut plan.working.pair;
    if let Some(raise) = delay {
        pair.db
            .execute_batch(&format!(
                "CREATE TRIGGER deny_retirement BEFORE DELETE ON root_asks BEGIN SELECT {raise}; END;"
            ))
            .unwrap();
    }
    answer.send(Answer::Begin(Box::new(Answer::Hold(active)))).unwrap();
    let deadline = Instant::now() + LIMIT;
    if delay.is_some() {
        loop {
            let events = pair.service.on_wake(&mut pair.log).broadcasts;
            events.iter().for_each(&mut record);
            if events.iter().any(|e| {
                e.thread_id == parent && e.message["event"] == "task" && e.message["task"]["child"]["thread"] == child
            }) {
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert_eq!(pair.count("root_asks"), 1);
        let live = by_person(pair, &json!({"op":"decisions","version":1}));
        let rows = live["decisions"].as_array().unwrap();
        assert!(
            rows.iter().all(|row| row["link"]["target"]["kind"] != "desktop-ask"),
            "{live}"
        );
        let interim = book.status(&mut plan);
        assert_eq!(interim["capacity"]["running"], 1, "{interim}");
        assert_eq!(
            interim["capacity"]["waiting_with_place"],
            u64::from(nested),
            "{interim}"
        );
        plan.working
            .pair
            .db
            .execute_batch("DROP TRIGGER deny_retirement")
            .unwrap();
        finish.send(Answer::Stopped).unwrap();
    }
    let pair = &mut plan.working.pair;
    while pair.count("root_asks") != 0 {
        pair.service
            .on_wake(&mut pair.log)
            .broadcasts
            .iter()
            .for_each(&mut record);
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    let after = book.status(&mut plan);
    if delay.is_none() {
        finish.send(Answer::Stopped).unwrap();
    }
    assert_eq!(
        before["capacity"]["waiting_with_place"],
        1 + u64::from(nested),
        "{before}"
    );
    assert_eq!(after["capacity"]["running"], 1, "{after}");
    assert_eq!(after["capacity"]["waiting_with_place"], u64::from(nested));
    assert_eq!(changes, [true, nested], "nested={nested}, delay={delay:?}");
}

#[test]
fn project_capacity_a_finished_turn_waits_for_the_assignment_outcome_to_save() {
    let mut plan = limited(&[assign("fake")]);
    let book = Conversation::open(&mut plan);
    let child = plan.child(0).unwrap();
    let pair = &mut plan.working.pair;
    pair.db
        .execute_batch(
            "CREATE TRIGGER deny_outcome BEFORE UPDATE OF state ON tasks
         WHEN OLD.state='working' AND NEW.state='done'
         BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    pair.harness.push_events([
        HarnessEvent::TextChunk {
            thread_id: child.clone(),
            text: "Checked.".into(),
        },
        HarnessEvent::PromptFinished {
            thread_id: child.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ]);
    plan.working.rows_until(|w| w.turn_state(&child, 1) == "done");
    assert_eq!(plan.row(0)["state"], "working");
    let page = book.status(&mut plan);
    let capacity = &page["capacity"];
    assert_eq!(capacity["running"], 0, "{capacity}");
    assert_eq!(capacity["waiting_with_place"], 1);
    assert_eq!(
        capacity["tasks"][0]["waiting_for"],
        "Holding a project place · Saving the result"
    );
    plan.working.pair.db.execute_batch("DROP TRIGGER deny_outcome").unwrap();
    plan.until("the assignment is saved", |plan| plan.row(0)["state"] == "done");
    assert_eq!(book.status(&mut plan)["capacity"]["waiting_with_place"], 0);
}

#[test]
fn project_capacity_a_lost_prompt_receipt_does_not_put_a_running_assignment_back_in_line() {
    let mut plan = limited(&[assign("fake")]);
    let book = Conversation::open(&mut plan);
    let waiting = book.admit(&mut plan, 0, 1, "references");
    plan.ends(0, "Index started.", TurnOutcome::Done);
    plan.until("the task holds the project place", |plan| {
        !child_of(&plan.working, &waiting).is_empty()
    });
    let child = child_of(&plan.working, &waiting);
    assert_eq!(book.status(&mut plan)["capacity"]["waiting_with_place"], 1);
    plan.working
        .pair
        .db
        .execute_batch(
            "CREATE TRIGGER lose_prompt_receipt BEFORE UPDATE OF prompted ON turns
         WHEN NEW.prompted AND NOT OLD.prompted BEGIN SELECT RAISE(ABORT,'lost'); END;",
        )
        .unwrap();
    plan.working.opens(&child, 1, MODEL);
    assert_eq!(
        plan.working.text(
            "SELECT prompted||'' FROM turns WHERE thread_id=?1 AND turn_number=1",
            &child
        ),
        "0"
    );
    let page = book.status(&mut plan);
    let queue = &page["capacity"];
    assert_eq!(queue["running"], 1, "{queue}");
    assert_eq!(queue["waiting"], 0);
    assert_eq!(queue["waiting_with_place"], 0);
    assert_eq!(queue["tasks"][0]["task"], waiting);
    assert!(queue["tasks"][0].get("waiting_for").is_none());
}

#[test]
fn a_full_check_pool_leaves_the_start_waiting_without_a_position() {
    let mut plan = limited(&[assign("fake")]);
    let book = Conversation::open(&mut plan);
    let waiting = book.admit(&mut plan, 0, 1, "references");
    let next = book.admit(&mut plan, 1, 1, "ending");
    plan.rest();
    settings(&mut plan.working, json!({"per_project":2}));
    let pair = &mut plan.working.pair;
    let open = json!({"op":"open-project","path":pair.project});
    for peer in 100..108 {
        let check = pair.service.handle_request(peer, true, false, &open, &mut pair.log);
        assert!(check.reply.is_none(), "{:?}", check.reply);
    }
    pair.service.advance_waiting_tasks_after(Duration::ZERO, &mut pair.log);
    let page = book.status(&mut plan);
    let row = &page["capacity"]["tasks"][1];
    assert_eq!(row["task"], waiting);
    assert_eq!(row["waiting_for"], "Waiting to try the start again", "{row}");
    assert!(row.get("position").is_none());
    assert!(child_of(&plan.working, &waiting).is_empty());
    let queued = &page["capacity"]["tasks"][2];
    assert_eq!(queued["task"], next);
    assert_eq!(queued["position"], 1);
    assert_eq!(queued["waiting_for"], "Waiting for a start check", "{queued}");
    assert!(child_of(&plan.working, &next).is_empty());
    plan.until("a start proceeds once there is room for the check", |plan| {
        !child_of(&plan.working, &waiting).is_empty() || !child_of(&plan.working, &next).is_empty()
    });
    let children = [&waiting, &next].map(|id| child_of(&plan.working, id));
    let mut started = children.into_iter().filter(|id| !id.is_empty());
    let child = started.next().unwrap();
    assert!(started.next().is_none());
    plan.working.opens(&child, 1, MODEL);
    assert_eq!(book.status(&mut plan)["capacity"]["running"], 2);
}
