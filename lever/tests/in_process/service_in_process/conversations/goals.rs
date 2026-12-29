mod handoff;
mod integration;
mod native;
mod routing;
mod status;
mod workflow;

use super::*;

impl Book {
    fn goals(&self, thread: &str) -> Value {
        json!({"op":"project-goals","version":1,"project":self.project,"thread":thread,"request":"read-goals"})
    }

    fn change(&self, thread: &str, key: usize, change: Value) -> Value {
        json!({"op":"change-goal","version":1,"project":self.project,"thread":thread,
            "key":format!("{key:032x}"),"change":change})
    }

    fn check_unavailable(&mut self, requests: &[Value]) {
        for request in requests {
            for peer in [TERMINAL, DRAWER] {
                let reply = self.call_as(peer, request);
                assert_eq!(reply["reply"], "error", "{reply}");
                for field in ["goal", "goals", "latest", "thread"] {
                    assert!(reply.get(field).is_none(), "{reply}");
                }
                assert!(!reply.to_string().contains("Index the chapter"));
            }
        }
    }
}

#[test]
fn two_goals_from_one_message_survive_a_reply_a_correction_a_lost_receipt_and_restart() {
    let mut book = Book::open();
    let message = "Check the references and compare two endings";
    let sent = book.call(book.first(1, message));
    let thread = sent["thread"].as_str().unwrap();
    drive_init_and_session(&mut book.svc, &book.harness, &mut book.log, thread, "book", "ask-first");
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, thread, 1);
    let status = book.goals(thread);
    let empty = book.call(status.clone());
    assert_eq!(empty["reply"], "project-goals", "{empty}");
    assert_eq!(empty["request"], "read-goals");
    assert_eq!(empty["goals"], json!([]));
    assert_eq!(empty["latest"], json!({"turn":1,"message":message,"shortened":false}));
    assert_eq!(empty["idle"], false);

    let first = book.change(thread, 1, json!({"kind":"add","turn":1,"text":"Check references"}));
    let saved = book.svc.handle_request(DRAWER, false, false, &first, &mut book.log);
    let changed = saved
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "goals-changed")
        .unwrap();
    assert_eq!(changed.thread_id, "@projects");
    assert_eq!(
        changed.message,
        json!({"event":"goals-changed","project":book.project,"thread":thread,"version":1})
    );
    let first_reply = saved.reply.unwrap();
    assert_eq!(first_reply["reply"], "goal-changed", "{first_reply}");
    assert_eq!(first_reply["replayed"], false);
    let references = &first_reply["goal"];
    assert_eq!(references["actor"], "drawer");
    assert_eq!(references["source"], message);
    assert_eq!(references["state"], "open");
    let second = book.change(
        thread,
        2,
        json!({"kind":"add","turn":1,"text":"Compare endings",
        "done_when":"Two versions","stop_when":"Leave the original alone"}),
    );
    let endings = book.call_as(TERMINAL, &second)["goal"].clone();
    assert_eq!(endings["turn"], 1);
    assert_ne!(endings["goal"], references["goal"]);
    assert_eq!(endings["actor"], "terminal");
    let finish = book.change(
        thread,
        3,
        json!({"kind":"finish","goal":references["goal"],"expected_revision":1}),
    );
    assert_eq!(book.call(finish.clone())["reply"], "error");
    finish_turn(&mut book.svc, &book.harness, &mut book.log, thread, 1);
    book.harness.take_calls();
    let read = book.call_as(TERMINAL, &status);
    assert_eq!(read["idle"], true);
    assert_eq!(read["goals"], json!([references, endings]));
    assert_eq!(book.call(status.clone()), read);

    let edit = book.change(
        thread,
        4,
        json!({"kind":"edit","goal":endings["goal"],"expected_revision":1,
        "text":"Keep the second ending","done_when":""}),
    );
    let edited = book.call_as(DRAWER, &edit)["goal"].clone();
    assert_eq!(edited["actor"], "drawer");
    assert_eq!(edited["revision"], 2);
    assert_eq!(edited["change"], "edit");
    assert_eq!(edited["source"], message);
    assert!(edited.get("done_when").is_none());
    assert_eq!(edited["stop_when"], "Leave the original alone");
    let mut stale = edit.clone();
    stale["key"] = json!(format!("{:032x}", 5));
    stale["change"]["text"] = json!("Keep both");
    let refused = book.call_as(TERMINAL, &stale);
    assert_eq!(refused["reply"], "error", "{refused}");
    assert_eq!(refused["request"], stale["key"]);
    assert_eq!(refused["code"], "refused");
    assert_eq!(book.call(status.clone())["goals"], json!([references, edited]));
    let finished = book.call_as(TERMINAL, &finish)["goal"].clone();
    assert_eq!(finished["state"], "finished");
    assert_eq!(book.rows()[0]["turns"], 1);
    book.assert_no_work();

    drop(book.svc);
    let (svc, harness, log, _) = build_service(&book.state, full_capabilities(), None);
    book.svc = svc;
    book.harness = harness;
    book.log = log;
    let receipt = book.svc.handle_request(TERMINAL, true, false, &first, &mut book.log);
    assert!(receipt.broadcasts.iter().all(|b| b.message["event"] != "goals-changed"));
    let replay = receipt.reply.unwrap();
    assert_eq!(replay["replayed"], true);
    assert_eq!(&replay["goal"], references);
    let mut conflict = first.clone();
    conflict["change"]["text"] = json!("Replace the original");
    assert_eq!(book.call(conflict)["reply"], "error");
    let mut history = status.clone();
    history["goal"] = endings["goal"].clone();
    assert_eq!(book.call(history)["goals"], json!([endings, edited]));
    assert_eq!(book.call(status.clone())["goals"], json!([finished, edited]));
    let reopen = book.change(
        thread,
        6,
        json!({"kind":"reopen","goal":references["goal"],"expected_revision":2}),
    );
    let reopened = book.call(reopen)["goal"].clone();
    assert_eq!(reopened["state"], "open");
    assert_eq!(reopened["revision"], 3);
    assert_eq!(book.call(finish)["goal"], finished);
    let close = json!({"op":"finish-thread","thread":thread,"turns":1,"finished":true});
    assert_eq!(book.call(close)["reply"], "thread-finished");
    assert_eq!(book.call(status)["goals"], json!([reopened, edited]));
    assert_eq!(
        book.call(json!({"op":"project-notes","project":book.project}))["notes"],
        json!([])
    );
    let draft = book.call(json!({"op":"resolve-draft","key":first["key"]}));
    assert_eq!(draft["thread"], thread);
    assert_eq!(book.rows()[0]["turns"], 1);
    assert_eq!(book.harness.spawns(), 0);
    book.assert_no_work();
}

#[test]
fn goals_are_only_on_person_sockets_and_require_a_valid_version_and_exact_target() {
    let mut book = Book::open();
    let thread = book.idle();
    let status = book.goals(&thread);
    let add = book.change(&thread, 1, json!({"kind":"add","turn":1,"text":"Index the chapter"}));
    for request in [&status, &add] {
        for terminal in [false, true] {
            let other = book
                .svc
                .handle_thread_request(4, terminal, &thread, request, &mut book.log);
            let unknown = book
                .svc
                .handle_request_from(5, terminal, false, None, request, &mut book.log);
            for outcome in [other, unknown] {
                assert_eq!(outcome.reply.unwrap()["code"], "unauthorized");
                assert!(outcome.broadcasts.iter().all(|b| b.message["event"] != "goals-changed"));
            }
        }
        for (field, value) in [
            ("version", json!(0)),
            ("version", Value::Null),
            ("unknown", json!(1)),
            ("project", json!("")),
            ("thread", Value::Null),
        ] {
            let mut invalid = request.clone();
            invalid[field] = value;
            assert_eq!(book.call(invalid)["code"], "invalid-request");
        }
        for field in ["project", "thread"] {
            let mut other = request.clone();
            other[field] = json!("other");
            book.check_unavailable(&[other]);
        }
    }
    for change in [
        json!({"kind":"add","turn":0,"text":"Review"}),
        json!({"kind":"add","turn":u64::MAX,"text":"Review"}),
        json!({"kind":"edit","goal":"g-one","text":"Review"}),
        json!({"kind":"finish","goal":"g-one","expected_revision":0}),
        json!({"kind":"reopen","goal":"g-one","expected_revision":1,"text":"Review"}),
        json!({"kind":"stop","goal":"g-one","expected_revision":0}),
        json!({"kind":"resume","goal":"g-one","expected_revision":1,"auto":true}),
    ] {
        assert_eq!(book.call(book.change(&thread, 2, change))["code"], "invalid-request");
    }
    let mut invalid = add;
    invalid["key"] = json!("short");
    let error = book.call(invalid);
    assert_eq!(error["code"], "invalid-request");
    assert_eq!(error["message"], "Expected a goal key of 32 hexadecimal digits.");
    assert_eq!(book.call(status)["goals"], json!([]));
    book.assert_no_work();
}

#[test]
fn goal_reads_history_and_receipts_follow_the_live_conversation_through_restore_and_retirement() {
    let mut book = Book::open();
    let thread = book.idle();
    let add = book.change(&thread, 1, json!({"kind":"add","turn":1,"text":"Index the chapter"}));
    let saved = book.call(add.clone())["goal"].clone();
    let status = book.goals(&thread);
    let mut history = status.clone();
    history["goal"] = saved["goal"].clone();
    let requests = [status.clone(), history, add];
    let archive = json!({"op":"archive","thread":thread});
    assert_eq!(book.call(archive)["reply"], "archived");
    let unavailable = book.call_as(DRAWER, &requests[2]);
    assert_eq!(unavailable["code"], "project-changed");
    assert_eq!(unavailable["request"], requests[2]["key"]);
    book.check_unavailable(&requests);
    assert_eq!(
        book.call(json!({"op":"archive","thread":thread,"archived":false}))["reply"],
        "archived"
    );
    let restored = book.call_as(DRAWER, &requests[2]);
    assert_eq!(restored["replayed"], true);
    assert_eq!(restored["goal"], saved);
    assert_eq!(book.call(status.clone())["goals"], json!([saved]));
    let preview = book.call(json!({"op":"preview-project-archive","project":book.project}));
    let archive = book.call(json!({"op":"archive-project","project":book.project,"revision":preview["revision"]}));
    assert_eq!(archive["reply"], "project-archived");
    book.check_unavailable(&requests);
    let restore = book.call(json!({"op":"restore-project","project":book.project,"archive":archive["archive"]}));
    assert_eq!(restore["reply"], "project-archived");
    assert_eq!(book.call(status.clone())["goals"], json!([saved]));

    let other = book.dir.0.join("Manual");
    let project = book.call(json!({"op":"open-project","path":other,"create":true}))["project"].clone();
    let from = json!({"project":book.project,"cwd":book.folder,"folder_identity":DirectoryIdentity::at(&book.folder).unwrap()});
    let to = json!({"project":project,"cwd":other,"folder_identity":DirectoryIdentity::at(&other).unwrap()});
    let moved = book.call(json!({"op":"move-to-project","thread":thread,"turns":1,"from":from,"to":to}));
    assert_eq!(moved["reply"], "project-saved", "{moved}");
    book.check_unavailable(&requests);
    let changed = requests.map(|mut request| {
        request["project"] = project.clone();
        request
    });
    book.check_unavailable(&changed);
    assert_eq!(
        book.db
            .query_row("SELECT count(*) FROM goal_revisions", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    book.assert_no_work();
}

#[test]
fn a_deleting_or_unbound_conversation_cannot_expose_goal_text_or_accept_late_changes() {
    for delete in [false, true] {
        let mut book = Book::open();
        let thread = book.idle();
        let add = book.change(&thread, 1, json!({"kind":"add","turn":1,"text":"Index the chapter"}));
        let saved = book.call(add.clone())["goal"].clone();
        let status = book.goals(&thread);
        let mut history = status.clone();
        history["goal"] = saved["goal"].clone();
        let finish = book.change(
            &thread,
            2,
            json!({"kind":"finish","goal":saved["goal"],"expected_revision":1}),
        );
        let requests = [status, history, add, finish];
        if delete {
            assert!(book.ask(TERMINAL, &json!({"op":"delete","thread":thread})).is_none());
            book.check_unavailable(&requests);
            book.harness.push_event(HarnessEvent::SessionDeleted {
                thread_id: thread.clone(),
                result: Ok(()),
            });
            let effects = book.svc.on_harness_readable(&mut book.log);
            assert!(effects.replies.iter().any(|r| r.message["reply"] == "deleted"));
        } else {
            book.db.pragma_update(None, "foreign_keys", true).unwrap();
            book.db
                .execute("UPDATE threads SET project_id=NULL WHERE id=?1", [&thread])
                .unwrap();
        }
        book.check_unavailable(&requests);
        assert_eq!(
            book.db
                .query_row("SELECT count(*) FROM goal_revisions", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
        book.assert_no_work();
    }
}

impl Book {
    fn working_side(&mut self, parent: &str) -> String {
        let source = self.call(json!({"op":"resume","thread":parent}));
        let side = self.call(
            json!({"op":"ask-side","draft_key":format!("{:032x}", 9),"text":"Check the title",
            "source":{"thread":parent,"cwd":source["cwd"],"project":self.project,
                "instance":source["instance"],"model":"","effort":""}}),
        );
        assert_eq!(side["reply"], "sent", "{side}");
        let child = side["thread"].as_str().unwrap();
        drive_init_and_session(&mut self.svc, &self.harness, &mut self.log, child, "aside", "ask-first");
        wait_for_project_prompt(&mut self.svc, &self.harness, &mut self.log, child, 1);
        self.harness.take_calls();
        child.to_owned()
    }
}

#[test]
fn a_working_side_blocks_finishing_and_reopening_goals_until_it_is_independent() {
    let mut book = Book::open();
    let thread = book.idle();
    let status = book.goals(&thread);
    let add = |text| json!({"kind":"add","turn":1,"text":text});
    let open = book.call(book.change(&thread, 1, add("Check references")))["goal"].clone();
    let other = book.call(book.change(&thread, 2, add("Compare endings")))["goal"].clone();
    let done = book.change(
        &thread,
        3,
        json!({"kind":"finish","goal":other["goal"],"expected_revision":1}),
    );
    let finished = book.call(done.clone())["goal"].clone();
    assert_eq!(finished["state"], "finished");
    let finish = book.change(
        &thread,
        4,
        json!({"kind":"finish","goal":open["goal"],"expected_revision":1}),
    );
    let reopen = book.change(
        &thread,
        5,
        json!({"kind":"reopen","goal":other["goal"],"expected_revision":2}),
    );
    let child = book.working_side(&thread);
    let mark = json!({"op":"finish-thread","thread":thread,"turns":1,"finished":true});
    assert_eq!(book.call(mark)["code"], "working");
    let busy = book.call(status.clone());
    let first = book.call_as(TERMINAL, &finish);
    let second = book.call(reopen.clone());
    assert_eq!(
        (&busy["idle"], &first["reply"], &second["reply"]),
        (&json!(false), &json!("error"), &json!("error"))
    );
    assert_eq!(book.call(done)["replayed"], true);
    assert_eq!(book.call(status.clone())["goals"], json!([open, finished]));
    assert_eq!(
        book.call(json!({"op":"promote-side","thread":child,"parent":thread}))["reply"],
        "ok"
    );
    assert_eq!(book.call_as(TERMINAL, &status)["idle"], true);
    assert_eq!(book.call(finish)["goal"]["state"], "finished");
    assert_eq!(book.call_as(TERMINAL, &reopen)["goal"]["state"], "open");
    assert!(
        book.rows()
            .iter()
            .any(|row| row["thread"] == child && row["working"] == true)
    );
    book.assert_no_work();
}

#[test]
fn an_attached_queue_keeps_a_conversation_busy_after_the_turn_ends() {
    let mut book = Book::open();
    let thread = book.idle();
    let status = book.goals(&thread);
    let child = book.working_side(&thread);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &child, 1);
    assert_eq!(book.call(status.clone())["idle"], true);
    book.db.execute(
        "INSERT INTO queued(id,thread_id,turn_number,text,state,created_at) VALUES ('next',?1,1,'Continue','queued',5)",
        [&child],
    ).unwrap();
    let add = book.change(&thread, 1, json!({"kind":"add","turn":1,"text":"Check references"}));
    let goal = book.call(add)["goal"].clone();
    let finish = book.change(
        &thread,
        2,
        json!({"kind":"finish","goal":goal["goal"],"expected_revision":1}),
    );
    let idle = book.call(status.clone())["idle"].clone();
    let reply = book.call(finish.clone());
    assert_eq!((idle, &reply["reply"]), (json!(false), &json!("error")));
    book.db.execute("DELETE FROM queued WHERE id='next'", []).unwrap();
    assert_eq!(book.call(status)["idle"], true);
    assert_eq!(book.call(finish)["goal"]["state"], "finished");
    book.assert_no_work();
}

#[test]
fn an_older_goal_source_is_checked_separately_from_the_latest_person_turn_and_its_steers() {
    let mut book = Book::open();
    let thread = book.idle();
    let sent = book.call(json!({"op":"send","thread":thread,"text":"Read the cover"}));
    assert_eq!(sent["turn"], 2, "{sent}");
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    book.harness.take_calls();
    book.db.execute(
        "INSERT INTO steers(thread_id,seq,turn_number,text,at,created_at) VALUES (?1,1,2,'Check the date too',0,20)",
        [&thread],
    ).unwrap();
    let mut read = book.goals(&thread);
    assert_eq!(book.call(read.clone())["latest"]["message"], "Read the cover");
    read["source_turn"] = json!(1);
    let confirmed = book.call(read.clone());
    assert_eq!(
        confirmed["source"],
        json!({"turn":1,"message":"Read the index","shortened":false}),
        "{confirmed}"
    );
    assert_eq!(confirmed["latest"]["turn"], 2);
    book.db.pragma_update(None, "foreign_keys", true).unwrap();
    book.db
        .execute("DELETE FROM turns WHERE thread_id=?1 AND turn_number=1", [&thread])
        .unwrap();
    let lost = book.call(read.clone());
    assert_eq!(lost["latest"], confirmed["latest"]);
    assert!(lost.get("source").is_none());
    for invalid in [0, u64::MAX] {
        read["source_turn"] = json!(invalid);
        assert_eq!(book.call(read.clone())["code"], "invalid-request");
    }
    book.assert_no_work();
}

impl Book {
    fn goal_work(&self, thread: &str, goal: &Value, key: &str, message: &str) -> Value {
        json!({"op":"send","conversation":self.project,"thread":thread,"draft_key":key,
            "workspace":{"type":"root","folder":self.folder},"expected_mode":"ask-first",
            "text":message,"goal":{"goal":goal["goal"],"expected_revision":goal["revision"]}})
    }

    fn two_goals(&mut self, thread: &str) -> [Value; 2] {
        [1, 2].map(|key| {
            let request = self.change(thread, key, json!({"kind":"add","turn":1,"text":"Read the index"}));
            self.call(request)["goal"].clone()
        })
    }
}

#[test]
fn stopping_the_direct_turn_holds_its_wait_and_only_drops_its_own_queue_before_a_late_reply() {
    let mut book = Book::open();
    let thread = book.idle();
    let [first, second] = book.two_goals(&thread);
    let side = book.working_side(&thread);
    let start = book.goal_work(&thread, &first, "working", "Check the references");
    let sent = book.call_as(TERMINAL, &start);
    assert_eq!(sent["turn"], 2, "{sent}");
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    let (auth, session) = mcp_credentials(&book.harness, &thread);
    let wait = json!({"op":"mcp-call", "auth":auth, "session":session, "tool":"set_wait",
        "arguments":{"on":"notification_arrived","repeat":true}});
    let kept = book
        .svc
        .handle_request(5, false, true, &wait, &mut book.log)
        .reply
        .unwrap();
    assert_eq!(kept["ok"], true, "{kept}");
    let withdraw = book.goal_work(&thread, &first, "withdraw", "Edit the references");
    let queued = book.call_as(TERMINAL, &withdraw);
    assert_eq!(queued["reply"], "queued", "{queued}");
    let other = book.goal_work(&thread, &second, "continue", "Compare endings");
    let next = book.call_as(TERMINAL, &other);
    assert_eq!(next["reply"], "queued", "{next}");
    let status = book.goals(&thread);
    let before = book.call(status.clone());
    assert_eq!(before["goals"][0]["scope"]["turn"], 2);
    assert_eq!(before["goals"][0]["scope"]["waits"], 1);
    assert_eq!(before["goals"][0]["scope"]["queued"], 1);
    assert_eq!(before["goals"][1]["scope"]["queued"], 1);
    assert!(before["goals"][1]["scope"].get("turn").is_none());
    let stop = book.change(
        &thread,
        3,
        json!({"kind":"stop","goal":first["goal"],"expected_revision":1}),
    );
    let outcome = book.svc.handle_request(DRAWER, false, false, &stop, &mut book.log);
    let receipt = outcome.reply.unwrap();
    assert_eq!(receipt["goal"]["state"], "stopped", "{receipt}");
    assert_eq!(receipt["goal"]["actor"], "drawer");
    let drops: Vec<_> = outcome
        .broadcasts
        .iter()
        .filter(|event| event.message["event"] == "queued" && event.message["state"] == "dropped")
        .map(|event| event.message["queued"].clone())
        .collect();
    assert_eq!(drops, [queued["queued"].clone()]);
    let calls = book.harness.take_calls();
    let cancellations: Vec<_> = calls
        .iter()
        .filter_map(|call| match call {
            RecordedCall::CancelSession { session_id } => Some(session_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(cancellations, ["book"]);
    let late = book
        .svc
        .handle_request(5, false, true, &wait, &mut book.log)
        .reply
        .unwrap();
    assert_ne!(late["ok"], true);
    let replay = book.call_as(TERMINAL, &stop);
    assert_eq!(replay["replayed"], true);
    assert_eq!(replay["goal"], receipt["goal"]);
    assert_eq!(book.call_as(TERMINAL, &withdraw)["reply"], "error");
    assert_eq!(book.call_as(TERMINAL, &start)["reply"], "draft-resolved");
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    assert!(book.harness.calls().iter().any(|call|
        matches!(call, RecordedCall::SendPrompt { text, turn:3, .. } if text.contains("Compare endings") && !text.contains("Edit the references"))
    ));
    let held = book
        .db
        .query_row(
            "SELECT held,pending IS NULL FROM waits WHERE thread_id=?1",
            [&thread],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)),
        )
        .unwrap();
    assert_eq!(held, ("goal".into(), true));
    let after = book.call(status.clone());
    assert_eq!(after["goals"][1]["scope"]["turn"], 3);
    assert!(after["goals"][0].get("scope").is_none());
    assert_eq!(
        book.call(json!({"op":"resume","thread":side}))["turns"][0]["state"],
        "working"
    );
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &side, 1);
    book.harness.take_calls();
    let resume = book.change(
        &thread,
        4,
        json!({"kind":"resume","goal":first["goal"],"expected_revision":2}),
    );
    let reopened = book.call_as(TERMINAL, &resume)["goal"].clone();
    assert_eq!(reopened["state"], "open");
    assert_eq!(reopened["revision"], 3);
    let fresh = book.goal_work(&thread, &reopened, "new", "Check the final page");
    let mut wrong = fresh.clone();
    wrong["expected_mode"] = json!("full-access");
    assert_eq!(book.call(wrong)["code"], "invalid-mode");
    assert_eq!(
        book.call(book.goal_work(&thread, &first, "old", "Do this again"))["reply"],
        "error"
    );
    book.assert_no_work();
    assert_eq!(book.call_as(TERMINAL, &fresh)["turn"], 4);
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 4);
    assert_eq!(book.call_as(TERMINAL, &stop)["replayed"], true);
    assert_eq!(book.call(status)["goals"][0]["scope"]["turn"], 4);
    assert!(
        !book
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::CancelSession { .. }))
    );
}

#[test]
fn a_stopped_acknowledgement_starts_the_other_goals_queued_turn() {
    let mut book = Book::open();
    let thread = book.idle();
    let [first, second] = book.two_goals(&thread);
    let start = book.goal_work(&thread, &first, "working", "Check the references");
    let sent = book.call_as(TERMINAL, &start);
    assert_eq!(sent["turn"], 2, "{sent}");
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    let other = book.goal_work(&thread, &second, "continue", "Compare endings");
    let queued = book.call_as(TERMINAL, &other);
    assert_eq!(queued["reply"], "queued", "{queued}");
    let stop = book.change(
        &thread,
        3,
        json!({"kind":"stop","goal":first["goal"],"expected_revision":1}),
    );
    let stopped = book.call(stop);
    assert_eq!(stopped["goal"]["state"], "stopped", "{stopped}");
    assert!(
        book.harness
            .take_calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::CancelSession { session_id } if session_id == "book"))
    );
    book.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: thread.clone(),
        turn: 2,
        outcome: TurnOutcome::Stopped,
    });
    book.svc.on_harness_readable(&mut book.log);
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    let prompts: Vec<_> = book
        .harness
        .take_calls()
        .into_iter()
        .filter_map(|call| match call {
            RecordedCall::SendPrompt { turn, text, .. } => Some((turn, text)),
            _ => None,
        })
        .collect();
    assert_eq!(prompts, [(3, "Compare endings".to_owned())]);
    let status = book.call(book.goals(&thread));
    assert_eq!(status["goals"][0]["state"], "stopped");
    assert_eq!(status["goals"][1]["scope"]["turn"], 3);
    let resumed = book.call(json!({"op":"resume","thread":thread}));
    assert_eq!(resumed["turns"][1]["state"], "stopped");
}

#[test]
fn goal_stop_scope_rejects_a_late_helper_and_request_after_done_and_resume() {
    let mut book = Book::open();
    let thread = book.idle();
    let [first, _] = book.two_goals(&thread);
    let start = book.goal_work(&thread, &first, "working", "Check the references");
    let sent = book.call_as(TERMINAL, &start);
    assert_eq!(sent["turn"], 2, "{sent}");
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    let stop = book.change(
        &thread,
        3,
        json!({"kind":"stop","goal":first["goal"],"expected_revision":1}),
    );
    assert_eq!(book.call(stop)["goal"]["state"], "stopped");
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    let resume = book.change(
        &thread,
        4,
        json!({"kind":"resume","goal":first["goal"],"expected_revision":2}),
    );
    assert_eq!(book.call(resume)["goal"]["state"], "open");
    book.harness.take_calls();
    book.harness.register_subagent("helper", None);
    book.harness
        .push_events([command_request(&thread, 87), task_helper(&thread, "working")]);
    let late = book.svc.on_harness_readable(&mut book.log);
    let answers = permission_answers(&book.harness);
    assert_eq!(task_cancellations(&book.harness), ["helper"]);
    assert_eq!(answers, [(87, None)]);
    assert!(!asks_the_person(&late));
    let history = book.call(json!({"op":"resume","thread":thread}));
    assert_eq!(history["turns"][1]["state"], "done");
    assert_eq!(history["turns"].as_array().unwrap().len(), 2);
}

#[test]
fn goal_work_requires_a_person_and_the_exact_message_receipt_conversation_revision_and_access() {
    let mut book = Book::open();
    let thread = book.idle();
    let [goal, other] = book.two_goals(&thread);
    let send = book.goal_work(&thread, &goal, "source", "Review the source");
    let stop = book.change(
        &thread,
        3,
        json!({"kind":"stop","goal":goal["goal"],"expected_revision":1}),
    );
    for request in [&send, &stop] {
        let denied = book.svc.handle_thread_request(7, true, &thread, request, &mut book.log);
        assert_eq!(denied.reply.unwrap()["code"], "unauthorized");
    }
    for field in ["conversation", "thread", "draft_key", "workspace", "expected_mode"] {
        let mut missing = send.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert_eq!(book.call(missing)["reply"], "error", "{field}");
    }
    for wrong in [
        json!({"goal":goal["goal"],"expected_revision":0}),
        json!({"goal":goal["goal"],"expected_revision":2}),
        json!({"goal":goal["goal"],"expected_revision":1,"inferred":true}),
        json!({"goal":"g-unknown","expected_revision":1}),
        json!([goal, other]),
    ] {
        let mut invalid = send.clone();
        invalid["goal"] = wrong;
        assert_eq!(book.call(invalid)["reply"], "error");
    }
    book.assert_no_work();
    let first = book.call_as(TERMINAL, &send);
    assert_eq!(first["turn"], 2, "{first}");
    let conflict = book.goal_work(&thread, &other, "source", "Review the source");
    assert_eq!(book.call(conflict)["reply"], "error");
    let edit = book.change(
        &thread,
        4,
        json!({"kind":"edit","goal":goal["goal"],"expected_revision":1,"text":"Review extra pages"}),
    );
    assert_eq!(book.call(edit)["goal"]["revision"], 2);
    assert_eq!(book.call(stop)["code"], "refused");
    assert_eq!(book.call(send)["reply"], "draft-resolved");
    let page = book.call(book.goals(&thread));
    assert_eq!(page["goals"][0]["scope"]["turn"], 2);
    assert_eq!(page["goals"][1], other);
    assert!(
        !book
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::CancelSession { .. }))
    );
}
