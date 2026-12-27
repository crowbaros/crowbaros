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
        json!({"kind":"stop","goal":"g-one","expected_revision":1}),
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
    book.check_unavailable(&requests);
    assert_eq!(
        book.call(json!({"op":"archive","thread":thread,"archived":false}))["reply"],
        "archived"
    );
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
