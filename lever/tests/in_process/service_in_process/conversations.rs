mod goals;
mod workspace;

use super::*;
use crowbar_protocol::lever::DirectoryIdentity;
use serde_json::Value;
use std::time::Instant;

const DRAWER: u64 = 2;
const TERMINAL: u64 = 3;

struct Book {
    svc: Service,
    harness: FakeHarnessHandle,
    log: Log,
    db: rusqlite::Connection,
    project: String,
    folder: PathBuf,
    state: TempDir,
    dir: TempDir,
}

impl Book {
    fn open() -> Self {
        Self::with_stop_timeout(DEFAULT_STOP_TIMEOUT)
    }

    fn with_stop_timeout(stop_timeout: Duration) -> Self {
        Self::configured(stop_timeout, full_capabilities())
    }

    fn configured(stop_timeout: Duration, capabilities: HarnessCapabilities) -> Self {
        let dir = TempDir::new();
        let state = TempDir::new();
        let (mut svc, harness, mut log, database) =
            build_with_stop_timeout(&state, capabilities, None, fake_config(), stop_timeout);
        let folder = dir.0.join("Book");
        let open = json!({"op":"open-project","path":folder,"create":true});
        assert!(
            svc.handle_request(DRAWER, false, false, &open, &mut log)
                .reply
                .is_none()
        );
        let project = project_reply(&mut svc, &mut log, DRAWER)["project"]
            .as_str()
            .unwrap()
            .to_owned();
        let db = rusqlite::Connection::open(database).unwrap();
        Self {
            svc,
            harness,
            log,
            db,
            project,
            folder,
            state,
            dir,
        }
    }

    fn ask(&mut self, peer: u64, request: &Value) -> Option<Value> {
        self.svc
            .handle_request(peer, peer == TERMINAL, false, request, &mut self.log)
            .reply
    }

    fn call(&mut self, request: Value) -> Value {
        self.call_as(DRAWER, &request)
    }

    fn call_as(&mut self, peer: u64, request: &Value) -> Value {
        if let Some(reply) = self.ask(peer, request) {
            return reply;
        }
        let deadline = Instant::now() + LIMIT;
        loop {
            let effects = self.svc.on_wake(&mut self.log);
            if let Some(reply) = effects.replies.into_iter().find(|r| r.peer_id == peer) {
                return reply.message;
            }
            assert!(Instant::now() < deadline, "missing project reply");
            std::thread::yield_now();
        }
    }

    fn race(&mut self, requests: &[(u64, Value); 2]) -> Vec<(u64, Value)> {
        for (peer, request) in requests {
            assert!(self.ask(*peer, request).is_none());
        }
        let mut replies = Vec::new();
        let deadline = Instant::now() + LIMIT;
        while replies.len() < 2 {
            let effects = self.svc.on_wake(&mut self.log);
            replies.extend(effects.replies.into_iter().map(|r| (r.peer_id, r.message)));
            assert!(Instant::now() < deadline, "missing reply {replies:?}");
            std::thread::yield_now();
        }
        replies
    }

    fn first(&self, key: u64, message: &str) -> Value {
        json!({"op":"send","project":self.project,"conversation":self.project,"cwd":self.folder,
            "draft_key":format!("{key:032x}"),"text":message})
    }

    fn rows(&mut self) -> Vec<Value> {
        self.call(json!({"op":"list","archived":true}))["threads"]
            .as_array()
            .unwrap()
            .clone()
    }

    fn idle(&mut self) -> String {
        self.finish_first(self.first(1, "Read the index"))
    }

    fn finish_first(&mut self, message: Value) -> String {
        let sent = self.call(message);
        assert_eq!(sent["reply"], "sent", "{sent}");
        let id = sent["thread"].as_str().unwrap();
        drive_init_and_session(&mut self.svc, &self.harness, &mut self.log, id, "book", "ask-first");
        wait_for_project_prompt(&mut self.svc, &self.harness, &mut self.log, id, 1);
        finish_turn(&mut self.svc, &self.harness, &mut self.log, id, 1);
        self.harness.take_calls();
        id.to_owned()
    }

    fn assert_no_work(&self) {
        assert!(
            !self
                .harness
                .calls()
                .iter()
                .any(|call| matches!(call, RecordedCall::SendPrompt { .. } | RecordedCall::Spawn { .. }))
        );
    }
}

#[test]
fn racing_project_messages_commit_once_in_acceptance_order_across_clients_and_restart() {
    let mut book = Book::open();
    assert!(book.rows().is_empty());
    assert_eq!(book.harness.spawns(), 0);
    let requests = [
        (DRAWER, book.first(1, "Check the references")),
        (TERMINAL, book.first(2, "Prepare the PDF")),
    ];
    let replies = book.race(&requests);
    let (first, sent) = &replies[0];
    let (second, queued) = &replies[1];
    assert_ne!(first, second);
    assert_eq!(sent["reply"], "sent", "{replies:?}");
    assert_eq!(
        queued["reply"],
        if *second == DRAWER { "draft-resolved" } else { "queued" },
        "{replies:?}"
    );
    let id = sent["thread"].as_str().unwrap();
    assert_eq!(queued["thread"], id);
    let rows = book.rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["conversation"], true);
    assert_eq!(rows[0]["queued"], true);
    assert_eq!(rows[0]["project"], book.project);
    for (peer, request) in &requests {
        book.svc.on_peer_gone(*peer);
        let receipt = book.ask(*peer, request).unwrap();
        if peer == second && *peer == TERMINAL {
            assert_eq!(receipt["reply"], "queued", "{receipt}");
            assert_eq!(receipt["queued"], queued["queued"]);
        } else {
            assert_eq!(receipt["reply"], "draft-resolved", "{receipt}");
            assert_eq!(receipt["key"], request["draft_key"]);
        }
        assert_eq!(receipt["thread"], id);
    }
    drive_init_and_session(&mut book.svc, &book.harness, &mut book.log, id, "book", "ask-first");
    for turn in [1, 2] {
        wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, id, turn);
        finish_turn(&mut book.svc, &book.harness, &mut book.log, id, turn);
    }
    let ordered =
        [first, second].map(|peer| requests.iter().find(|(client, _)| client == peer).unwrap().1["text"].clone());
    let calls = book
        .harness
        .take_calls()
        .into_iter()
        .filter_map(|call| match call {
            RecordedCall::SendPrompt { text, .. } => Some(json!(text)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(calls, ordered);
    assert_eq!(book.harness.spawns(), 1);
    drop(book.svc);
    let (svc, harness, log, _) = build_service(&book.state, full_capabilities(), None);
    book.svc = svc;
    book.harness = harness;
    book.log = log;
    assert_eq!(book.rows().len(), 1);
    assert_eq!(book.rows()[0]["conversation"], true);
    for (peer, request) in requests {
        assert_eq!(book.ask(peer, &request).unwrap()["thread"], id);
        let resolved = book.call(json!({"op":"resolve-draft","key":request["draft_key"]}));
        assert_eq!(resolved["thread"], id);
    }
    assert_eq!(book.call(book.first(2, "A different message"))["reply"], "error");
    let saved = book.call(json!({"op":"resume","thread":id}));
    let messages = saved["turns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|turn| turn["message"].clone())
        .collect::<Vec<_>>();
    assert_eq!(messages, ordered);
    assert_eq!(book.harness.spawns(), 0);
}

#[test]
fn competing_first_messages_can_share_the_chosen_copy_but_cannot_change_its_source() {
    let mut book = Book::open();
    std::fs::write(book.folder.join("text"), "chapter").unwrap();
    let created = book.call(json!({"op":"create-project-copy","project":book.project,"key":"chapter"}));
    assert_eq!(created["reply"], "project-copy", "{created}");
    let copy = &created["copy"];
    let mut requests = [
        (DRAWER, book.first(1, "Review")),
        (TERMINAL, book.first(2, "Summarize")),
    ];
    let workspace = json!({"type":"existing_copy","id":copy["id"]});
    for (_, request) in &mut requests {
        request["workspace"] = workspace.clone();
    }
    let replies = book.race(&requests);
    assert_eq!(replies[0].1["reply"], "sent", "{replies:?}");
    assert_eq!(
        replies[1].1["reply"],
        if replies[1].0 == DRAWER {
            "draft-resolved"
        } else {
            "queued"
        },
        "{replies:?}"
    );
    assert_eq!(replies[0].1["thread"], replies[1].1["thread"]);
    let rows = book.rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["copy_id"], copy["id"]);
    assert_eq!(rows[0]["cwd"], copy["working"]["path"]);
    assert_eq!(rows[0]["queued"], true);
    let mut changed = book.first(3, "Do not redirect");
    changed["workspace"] = workspace;
    changed["cwd"] = json!(book.dir.0);
    assert_eq!(book.call(changed.clone())["reply"], "error");
    changed["cwd"] = json!(book.folder);
    changed["workspace"]["path"] = json!(book.dir.0);
    assert_eq!(book.call(changed)["reply"], "error");
    let mut root = book.first(4, "Do not adopt a copy");
    root["cwd"] = copy["working"]["path"].clone();
    assert_eq!(book.call(root)["reply"], "error");
    assert_eq!(book.harness.spawns(), 1);
}

#[test]
fn a_failed_receipt_rolls_back_the_project_binding_and_a_retry_can_still_start_it() {
    let mut book = Book::open();
    book.db
        .execute_batch("CREATE TRIGGER full BEFORE INSERT ON draft_sends BEGIN SELECT RAISE(ABORT, 'full'); END;")
        .unwrap();
    let request = book.first(1, "Read the index");
    let failed = book.call(request.clone());
    assert_eq!(failed["code"], "storage-error", "{failed}");
    assert_eq!(failed["request"], request["draft_key"]);
    assert!(book.rows().is_empty());
    assert_eq!(book.harness.spawns(), 0);
    book.db.execute_batch("DROP TRIGGER full").unwrap();
    assert_eq!(book.call(request)["reply"], "sent");
    assert_eq!(book.rows()[0]["conversation"], true);
    assert_eq!(book.harness.spawns(), 1);
}

#[test]
fn project_reads_renames_and_restore_keep_identity_and_never_start_work() {
    let mut book = Book::open();
    let id = book.idle();
    let rename = book.call(json!({"op":"update-project","project":book.project,"name":"Manual"}));
    assert_eq!(rename["reply"], "project-updated", "{rename}");
    assert_eq!(book.call(json!({"op":"projects"}))["projects"][0]["name"], "Manual");
    assert_eq!(book.call(json!({"op":"archive","thread":id}))["reply"], "archived");
    assert_eq!(book.call(book.first(2, "Do not replace it"))["reply"], "error");
    assert_eq!(book.rows()[0]["conversation"], true);
    assert_eq!(
        book.call(json!({"op":"archive","thread":id,"archived":false}))["reply"],
        "archived"
    );
    let preview = book.call(json!({"op":"preview-project-archive","project":book.project}));
    let archive = book.call(json!({"op":"archive-project","project":book.project,"revision":preview["revision"]}));
    assert_eq!(archive["reply"], "project-archived", "{archive}");
    assert_eq!(book.call(book.first(3, "Do not send"))["reply"], "error");
    let restored = book.call(json!({"op":"restore-project","project":book.project,"archive":archive["archive"]}));
    assert_eq!(restored["reply"], "project-archived", "{restored}");
    assert!(restored["archive"].is_null());
    let read = json!({"op":"resume","conversation":book.project,"thread":id});
    let opened = book.call_as(TERMINAL, &read);
    assert_eq!(opened["reply"], "resumed", "{opened}");
    assert_eq!(opened["turns"][0]["message"], "Read the index");
    let rows = book.rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["thread"], id);
    assert_eq!(rows[0]["conversation"], true);
    assert_eq!(rows[0]["turns"], 1);
    book.assert_no_work();
}

#[test]
fn moving_a_conversation_leaves_both_projects_unbound_even_if_the_move_is_undone() {
    let mut book = Book::open();
    let id = book.idle();
    let other = book.dir.0.join("Manual");
    let project = book.call(json!({"op":"open-project","path":other,"create":true}))["project"].clone();
    let original = json!({"project":book.project,"cwd":book.folder,"folder_identity":DirectoryIdentity::at(&book.folder).unwrap()});
    let destination = json!({"project":project,"cwd":other,"folder_identity":DirectoryIdentity::at(&other).unwrap()});
    for (from, to) in [(&original, &destination), (&destination, &original)] {
        let moved = book.call(json!({"op":"move-to-project","thread":id,"turns":1,"from":from,"to":to}));
        assert_eq!(moved["reply"], "project-saved", "{moved}");
        assert_ne!(book.rows()[0]["conversation"], true);
        for target in [&original, &destination] {
            let read = json!({"op":"resume","conversation":target["project"],"thread":id});
            let refused = book.call(read);
            assert_eq!(refused["code"], "no-thread", "{refused}");
            assert!(refused["turns"].is_null());
            let stale = json!({"op":"send","conversation":target["project"],"thread":id,"text":"Do not follow"});
            assert_eq!(book.call(stale)["reply"], "error");
        }
        let first = book.first(1, "Read the index");
        assert_eq!(book.call(first.clone())["reply"], "error");
        let receipt = book.call(json!({"op":"resolve-draft","key":first["draft_key"]}));
        assert_eq!(receipt["retired"], true, "{receipt}");
        assert!(receipt["thread"].is_null());
    }
    book.assert_no_work();
    let start = book.call(book.first(2, "New work"));
    assert_eq!(start["reply"], "sent", "{start}");
    assert_ne!(start["thread"], id);
    let rows = book.rows();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows.iter().filter(|row| row["conversation"] == true).count(), 1);
}

#[test]
fn deleting_an_idle_conversation_retires_its_receipts_and_next_send_begins_an_empty_thread() {
    let mut book = Book::open();
    let id = book.idle();
    assert!(book.ask(TERMINAL, &json!({"op":"delete","thread":id})).is_none());
    book.harness.push_event(HarnessEvent::SessionDeleted {
        thread_id: id.clone(),
        result: Ok(()),
    });
    let effects = book.svc.on_harness_readable(&mut book.log);
    assert!(effects.replies.iter().any(|r| r.message["reply"] == "deleted"));
    let old = book.first(1, "Read the index");
    assert_eq!(book.call(old.clone())["reply"], "error");
    let retired = book.call(json!({"op":"resolve-draft","key":old["draft_key"]}));
    assert!(retired["thread"].is_null());
    assert_eq!(retired["retired"], true);
    assert!(book.rows().is_empty());
    book.assert_no_work();
    let sent = book.call(book.first(2, "Begin again"));
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_ne!(sent["thread"], id);
    let rows = book.rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["turns"], 1);
    assert_eq!(rows[0]["conversation"], true);
}

#[test]
fn an_unavailable_folder_cannot_start_or_redirect_a_conversation() {
    let mut book = Book::open();
    let away = book.dir.0.join("Away");
    std::fs::rename(&book.folder, &away).unwrap();
    let request = book.first(1, "Read the index");
    assert_eq!(book.call(request.clone())["reply"], "error");
    assert!(book.rows().is_empty());
    assert_eq!(book.harness.spawns(), 0);
    std::fs::rename(&away, &book.folder).unwrap();
    assert_eq!(
        book.call(json!({"op":"open-project","path":book.folder}))["project"],
        book.project
    );
    let id = book.idle();
    std::fs::rename(&book.folder, &away).unwrap();
    let stale = json!({"op":"send","conversation":book.project,"thread":id,"text":"Continue"});
    assert_eq!(book.call(stale)["reply"], "error");
    assert_eq!(book.rows()[0]["turns"], 1);
    book.assert_no_work();
}

#[test]
fn a_conversation_never_adopts_an_ordinary_thread_or_a_thread_outside_the_project() {
    let mut book = Book::open();
    let mut ordinary = book.first(8, "Independent work");
    ordinary.as_object_mut().unwrap().remove("conversation");
    let first = book.call(ordinary);
    assert_eq!(first["reply"], "sent", "{first}");
    let unrelated = book.call(json!({"op":"send","text":"Separate question"}));
    assert_eq!(unrelated["reply"], "sent", "{unrelated}");
    let rows = book.rows();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r["conversation"] != true));
    assert!(
        rows.iter()
            .any(|r| r["thread"] == unrelated["thread"] && r["project"].is_null())
    );
    for target in [&first, &unrelated] {
        let send = json!({"op":"send","conversation":book.project,"thread":target["thread"],"text":"Do not adopt"});
        assert_eq!(book.call(send)["reply"], "error");
    }
    let new = book.call(book.first(9, "Start the project conversation"));
    assert_eq!(new["reply"], "sent", "{new}");
    let rows = book.rows();
    assert_eq!(rows.len(), 3);
    assert!(
        rows.iter()
            .all(|r| (r["conversation"] == true) == (r["thread"] == new["thread"]))
    );
}

#[test]
fn a_first_message_cannot_follow_a_different_access_choice_or_claim_a_settled_draft_key() {
    let mut book = Book::open();
    let key = format!("{:032x}", 7);
    let unsent = book.call(json!({"op":"resolve-draft","key":key}));
    assert!(unsent["thread"].is_null());
    assert_ne!(unsent["retired"], true);
    assert_eq!(book.call(book.first(7, "Closed"))["reply"], "error");
    let mut winner = book.first(1, "Start");
    winner["mode"] = json!("full-access");
    let sent = book.call(winner);
    assert_eq!(sent["reply"], "sent", "{sent}");
    let mut stale = book.first(2, "Stay restricted");
    stale["mode"] = json!("ask-first");
    assert_eq!(book.call(stale)["reply"], "error");
    let mut changed = book.first(3, "Choose a different folder");
    changed["cwd"] = json!(book.dir.0);
    assert_eq!(book.call(changed)["reply"], "error");
    let rows = book.rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["turns"], 1);
    assert_ne!(rows[0]["queued"], true);
    assert_eq!(book.harness.spawns(), 1);
}

#[test]
fn a_failed_queue_write_cannot_consume_a_project_message_key() {
    let mut book = Book::open();
    let sent = book.call(book.first(1, "Start"));
    assert_eq!(sent["reply"], "sent", "{sent}");
    book.db
        .execute_batch("CREATE TRIGGER full BEFORE INSERT ON queued BEGIN SELECT RAISE(ABORT, 'full'); END;")
        .unwrap();
    let second = book.first(2, "Read the notes");
    let failed = book.call(second.clone());
    assert_eq!(failed["code"], "storage-error", "{failed}");
    assert_ne!(book.rows()[0]["queued"], true);
    let receipts = book
        .db
        .query_row("SELECT count(*) FROM draft_sends", [], |r| r.get::<_, i64>(0))
        .unwrap();
    assert_eq!(receipts, 1);
    book.db.execute_batch("DROP TRIGGER full").unwrap();
    let queued = book.call_as(TERMINAL, &second);
    assert_eq!(queued["reply"], "queued", "{queued}");
    assert_eq!(queued["thread"], sent["thread"]);
    assert_eq!(book.call_as(TERMINAL, &second), queued);
    assert_eq!(book.call(second)["reply"], "draft-resolved");
    assert_eq!(book.rows()[0]["queued"], true);
}

#[test]
fn only_a_person_with_a_project_folder_and_message_key_can_start_a_conversation() {
    let mut book = Book::open();
    let request = book.first(1, "Check the index");
    for person_socket in [false, true] {
        let refused = book
            .svc
            .handle_thread_request(4, person_socket, "other", &request, &mut book.log);
        assert_eq!(refused.reply.unwrap()["code"], "unauthorized");
        let unknown = book
            .svc
            .handle_request_from(5, person_socket, false, None, &request, &mut book.log);
        assert_eq!(unknown.reply.unwrap()["code"], "unauthorized");
    }
    for field in ["draft_key", "project", "cwd"] {
        let mut missing = request.clone();
        missing.as_object_mut().unwrap().remove(field);
        let refused = book.call(missing);
        assert_eq!(refused["code"], "invalid-request", "{field}: {refused}");
    }
    let mut other = request;
    other["conversation"] = json!("another-project");
    assert_eq!(book.call(other)["code"], "invalid-request");
    assert!(book.rows().is_empty());
    book.assert_no_work();
}

#[test]
fn project_access_is_checked_against_the_mode_seen_by_the_sender_before_acceptance() {
    for exists in [true, false] {
        let mut book = Book::open();
        let mut message = if exists {
            let id = book.idle();
            json!({"op":"send","thread":id,"conversation":book.project,"draft_key":"later","text":"Review"})
        } else {
            book.first(2, "Review")
        };
        message["expected_mode"] = json!("full-access");
        let result = book.call_as(TERMINAL, &message);
        assert_eq!(result["code"], "invalid-mode", "{result}");
        assert!(result["message"].as_str().unwrap().contains("access"));
        assert_eq!(book.rows().len(), usize::from(exists));
        book.assert_no_work();
        message["expected_mode"] = json!("ask-first");
        let result = book.call_as(TERMINAL, &message);
        assert_eq!(result["reply"], "sent", "{result}");
        assert_eq!(book.rows()[0]["mode"], "ask-first");
        message["expected_mode"] = json!("full-access");
        assert_eq!(book.call_as(TERMINAL, &message)["reply"], "draft-resolved");
    }
}

#[test]
fn project_receipts_distinguish_a_withdrawn_or_dropped_message_from_a_delivered_one() {
    for stopped in [false, true] {
        let mut book = Book::open();
        let sent = book.call(book.first(1, "Review"));
        let mut follow = book.first(2, "Check");
        let waiting = book.call_as(TERMINAL, &follow);
        assert_eq!(waiting["reply"], "queued", "{waiting}");
        assert_eq!(waiting["thread"], sent["thread"]);
        let command = if stopped {
            json!({"op":"stop","thread":sent["thread"]})
        } else {
            json!({"op":"unqueue","thread":sent["thread"],"queued":waiting["queued"]})
        };
        let result = book.call(command);
        assert_ne!(result["reply"], "error", "{result}");
        let reply = book.call_as(TERMINAL, &follow);
        assert_eq!(reply["reply"], "error", "{reply}");
        assert!(reply["message"].as_str().unwrap().contains("new key"), "{reply}");
        let receipt = book.call(json!({"op":"resolve-draft","key":follow["draft_key"]}));
        assert!(receipt["thread"].is_null() && receipt["retired"] != true, "{receipt}");
        drop(book.svc);
        let (svc, harness, log, _) = build_service(&book.state, full_capabilities(), None);
        book.svc = svc;
        book.harness = harness;
        book.log = log;
        assert_eq!(book.call_as(TERMINAL, &follow)["reply"], "error");
        assert_eq!(book.rows()[0]["turns"], 1);
        book.assert_no_work();
        follow["draft_key"] = json!("fresh");
        let again = book.call_as(TERMINAL, &follow);
        assert_eq!(again["reply"], "sent", "{again}");
    }
}
