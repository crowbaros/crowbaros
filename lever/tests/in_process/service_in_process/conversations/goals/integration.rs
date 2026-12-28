mod settling;

use super::*;
use std::fs;

struct Selection {
    book: Book,
    thread: String,
    first: Value,
    other: Value,
    copies: Value,
}

impl Selection {
    fn new() -> Self {
        let mut book = Book::open();
        let thread = book.idle();
        let [first, other] = book.two_goals(&thread);
        fs::write(book.folder.join("map"), "North\nMiddle\nWest\n").unwrap();
        let made = book.call(json!({"op":"create-project-copy","project":book.project,"key":"map"}));
        assert_eq!(made["reply"], "project-copy", "{made}");
        let copy = &made["copy"];
        let folder = PathBuf::from(copy["working"]["path"].as_str().unwrap());
        fs::write(folder.join("map"), "South\nMiddle\nWest\n").unwrap();
        Self {
            book,
            thread,
            first,
            other,
            copies: json!([copy["id"]]),
        }
    }

    fn request(&self, goal: &Value, action: Value) -> Value {
        if goal.is_null() {
            return json!({"op":"integrate-copies","project":self.book.project,"action":action});
        }
        json!({"op":"integrate-copies","project":self.book.project,
            "goal":{"goal":goal["goal"],"expected_revision":goal["revision"]},"action":action})
    }

    fn apply_request(&mut self, goal: &Value) -> Value {
        let compare = self.request(goal, json!({"type":"compare","copies":self.copies}));
        let view = self.book.call(compare);
        assert_eq!(view["type"], "compared", "{view}");
        let selected = json!([view["changes"][0]["id"]]);
        let request = self.request(goal, json!({"type":"preview","copies":self.copies,"selected":selected}));
        let preview = self.book.call(request);
        assert!(preview["digest"].is_string(), "{preview}");
        self.request(
            goal,
            json!({"type":"apply","copies":self.copies,"selected":selected,"preview":preview["digest"]}),
        )
    }

    fn apply(&mut self, goal: &Value) -> Value {
        let request = self.apply_request(goal);
        let saved = self.book.call(request);
        assert_eq!(saved["state"], "applied", "{saved}");
        assert_eq!(saved["goal"]["goal"], goal["goal"], "{saved}");
        saved["point"].clone()
    }

    fn review(&mut self, point: &Value) -> Value {
        self.book
            .call(json!({"op":"integrate-copies","project":self.book.project,
            "action":{"type":"review","point":point}}))
    }

    fn recover(&mut self, point: &Value) {
        let review = self.review(point);
        assert!(review["recovery"]["digest"].is_string(), "{review}");
        let saved = self
            .book
            .call(json!({"op":"integrate-copies","project":self.book.project,
            "action":{"type":"recover","point":point,"preview":review["recovery"]["digest"]}}));
        assert_eq!(saved["state"], "recovered", "{saved}");
    }

    fn page(&mut self) -> Value {
        let page = self.book.call(self.book.goals(&self.thread));
        assert_eq!(page["reply"], "project-goals", "{page}");
        page
    }

    fn proof(&mut self, point: &Value) -> Value {
        let update = json!({"op":"update-project","project":self.book.project,
            "scripts":[{"id":"proof","name":"Proof","command":"printf ran > proof-ran"}]});
        let saved = self.book.call_as(TERMINAL, &update);
        assert_eq!(saved["reply"], "project-updated", "{saved}");
        self.request(
            &self.first,
            json!({"type":"check","point":point,"script":"proof","revision":saved["revision"]}),
        )
    }

    fn correction(&self) -> Value {
        self.book.change(
            &self.thread,
            3,
            json!({"kind":"correct","goal":self.first["goal"],
            "expected_revision":1,"text":"Hold the new map for review"}),
        )
    }

    fn edit(&mut self, text: &str) -> Vec<Value> {
        let path = self.book.folder.join("map");
        fs::write(&path, text).unwrap();
        self.book.harness.push_event(HarnessEvent::FilesEdited {
            thread_id: self.thread.clone(),
            paths: vec![path],
        });
        self.book
            .svc
            .on_harness_readable(&mut self.book.log)
            .broadcasts
            .into_iter()
            .map(|event| event.message)
            .collect()
    }
}

#[test]
fn goal_integration_a_second_edit_in_the_same_turn_invalidates_the_intervening_review() {
    let mut work = Selection::new();
    let send = work
        .book
        .goal_work(&work.thread, &work.other, "work", "Update the ending");
    let sent = work.book.call_as(TERMINAL, &send);
    assert_eq!(sent["turn"], 2, "{sent}");
    wait_for_project_prompt(
        &mut work.book.svc,
        &work.book.harness,
        &mut work.book.log,
        &work.thread,
        2,
    );
    let first = work.edit("North\nMiddle\nEast\n");
    assert!(first.iter().any(|event| event["event"] == "files-edited"), "{first:?}");
    let point = work.apply(&work.first.clone());
    let reviewed = work.review(&point);
    assert_eq!(reviewed["current"], true, "{reviewed}");
    assert_eq!(
        fs::read(work.book.folder.join("map")).unwrap(),
        b"South\nMiddle\nEast\n"
    );
    let repeated = work.edit("South\nMiddle\nLater\n");
    let later = work.review(&point);
    assert_eq!(later["current"], false, "{later}");
    assert!(
        repeated.iter().any(|event| event["thread"] == work.thread
            && (event["event"] == "files-edited"
                || event["event"] == "goals-changed" && event["project"] == work.book.project)),
        "The drawer never heard that the same path changed again: {repeated:?}"
    );
}

fn at_retention_limit() -> (Selection, Value) {
    let mut work = Selection::new();
    let first = work.first.clone();
    let other = work.other.clone();
    let expired = work.apply(&first);
    work.recover(&expired);
    let status = work.page();
    let id = first["goal"].as_str().unwrap();
    assert_eq!(status["status"][id]["integration"]["point"], expired, "{status}");
    for _ in 0..31 {
        let retained = work.apply(&other);
        work.recover(&retained);
    }
    assert_eq!(work.page()["status"][id]["integration"]["point"], expired);
    (work, expired)
}

#[test]
fn goal_integration_recovery_retention_drops_only_expired_goal_links() {
    let (mut work, expired) = at_retention_limit();
    let other = work.other.clone();
    let retained = work.apply(&other);
    work.recover(&retained);
    let id = work.first["goal"].as_str().unwrap().to_owned();
    let missing = work.review(&expired);
    assert_eq!(missing["reply"], "error", "{missing}");
    let review = work.review(&retained);
    assert_eq!(review["receipt"]["state"], "recovered", "{review}");
    let page = work.page();
    let status = &page["status"];
    assert_eq!(
        status[other["goal"].as_str().unwrap()]["integration"]["point"],
        retained,
        "{page}"
    );
    assert!(
        status[&id]["integration"].is_null(),
        "An expired point is still offered for review: {page}"
    );
}

#[test]
fn goal_integration_expiring_a_goal_link_during_unscoped_recovery_notifies_the_open_conversation() {
    let (mut work, expired) = at_retention_limit();
    let point = work.apply(&Value::Null);
    let review = work.review(&point);
    assert!(review["receipt"]["goal"].is_null(), "{review}");
    let request = work.request(
        &Value::Null,
        json!({"type":"recover","point":point,
        "preview":review["recovery"]["digest"]}),
    );
    assert!(work.book.ask(TERMINAL, &request).is_none());
    let mut notices = Vec::new();
    let deadline = Instant::now() + LIMIT;
    let done = loop {
        let effects = work.book.svc.on_wake(&mut work.book.log);
        notices.extend(effects.broadcasts);
        if let Some(reply) = effects.replies.into_iter().find(|reply| reply.peer_id == TERMINAL) {
            break reply.message;
        }
        assert!(Instant::now() < deadline, "The recovery did not finish");
        std::thread::yield_now();
    };
    assert_eq!(done["state"], "recovered", "{done}");
    let page = work.page();
    assert!(
        page["status"][work.first["goal"].as_str().unwrap()]["integration"].is_null(),
        "{page}"
    );
    assert!(
        page["status"][work.other["goal"].as_str().unwrap()]["integration"]["point"].is_string(),
        "{page}"
    );
    assert_eq!(work.review(&expired)["reply"], "error");
    assert!(
        notices.iter().any(|event| event.thread_id == "@projects"
            && event.message["event"] == "goals-changed"
            && event.message["thread"] == work.thread
            && event.message["project"] == work.book.project),
        "The goal list was not told that its recovery point expired"
    );
}

fn restarted_after_retention() -> (Selection, Value, Value) {
    let mut work = Selection::new();
    let first = work.first.clone();
    let other = work.other.clone();
    let expired = work.apply(&first);
    work.recover(&expired);
    let retained = work.apply(&other);
    drop(work.book.svc);

    let journal = rusqlite::Connection::open(work.book.state.0.join("recovery.db")).unwrap();
    journal.pragma_update(None, "foreign_keys", "ON").unwrap();
    assert_eq!(
        journal
            .execute("DELETE FROM points WHERE id=?1", [expired.as_str().unwrap()])
            .unwrap(),
        1
    );
    drop(journal);
    let links: i64 = work
        .book
        .db
        .query_row("SELECT count(*) FROM goal_integrations", [], |row| row.get(0))
        .unwrap();
    assert_eq!(links, 2);

    let (svc, harness, log, _) = build_service(&work.book.state, full_capabilities(), None);
    work.book.svc = svc;
    work.book.harness = harness;
    work.book.log = log;
    (work, expired, retained)
}

#[test]
fn goal_integration_restart_reconciles_only_links_lost_after_journal_retention() {
    let (mut work, _, retained) = restarted_after_retention();
    let review = work.review(&retained);
    assert_eq!(review["receipt"]["point"], retained, "{review}");
    assert_eq!(review["current"], true, "{review}");
    let page = work.page();
    let status = &page["status"];
    assert!(
        status[work.first["goal"].as_str().unwrap()]["integration"].is_null(),
        "{page}"
    );
    assert_eq!(
        status[work.other["goal"].as_str().unwrap()]["integration"]["point"],
        retained,
        "{page}"
    );
    assert_eq!(
        fs::read(work.book.folder.join("map")).unwrap(),
        b"South\nMiddle\nWest\n"
    );
}

#[test]
fn goal_integration_restart_refreshes_an_expired_link_without_opening_another_receipt() {
    let (mut work, expired, retained) = restarted_after_retention();
    let first = work.first["goal"].as_str().unwrap().to_owned();
    let initial = work.page();
    if !initial["status"][&first]["integration"].is_null() {
        assert_eq!(initial["status"][&first]["integration"]["point"], expired, "{initial}");
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let effects = work.book.svc.on_wake(&mut work.book.log);
            if effects.broadcasts.iter().any(|event| {
                event.thread_id == "@projects"
                    && event.message["event"] == "goals-changed"
                    && event.message["thread"] == work.thread
                    && event.message["project"] == work.book.project
            }) {
                break;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "No wake and goal update for the expired link");
            let mut fds: Vec<_> = work
                .book
                .svc
                .wait_poll_fds()
                .into_iter()
                .map(|fd| libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                })
                .collect();
            let limit = remaining.as_millis() as i32;
            let timeout = match work.book.svc.poll_timeout_ms() {
                -1 => limit,
                timeout => timeout.min(limit),
            };
            let ready = crowbar_lever::sys::poll(&mut fds, timeout).unwrap();
            assert!(
                ready > 0 || timeout < limit,
                "The recovery worker never woke Lever for the expired link"
            );
        }
    }
    let page = work.page();
    assert!(page["status"][&first]["integration"].is_null(), "{page}");
    assert_eq!(
        page["status"][work.other["goal"].as_str().unwrap()]["integration"]["point"],
        retained,
        "{page}"
    );
}

#[test]
fn goal_integration_a_changed_destination_refuses_the_command_without_recording_a_run() {
    let mut work = Selection::new();
    let point = work.apply(&work.first.clone());
    let check = work.proof(&point);
    thread_process(&mut work.book.svc, &mut work.book.log, &work.book.state, &work.thread);
    fs::write(work.book.folder.join("map"), "A later edit").unwrap();
    let refused = work.book.call_as(TERMINAL, &check);
    assert_eq!(refused["reply"], "project-script", "{refused}");
    assert_eq!(refused["status"], "failed", "{refused}");
    assert!(
        refused["diagnostic"]
            .as_str()
            .is_some_and(|reason| reason.contains("No command ran")),
        "{refused}"
    );
    assert!(!work.book.folder.join("proof-ran").exists());
    let review = work.review(&point);
    assert_eq!(review["current"], false, "{review}");
    assert_eq!(review["verified"], false, "{review}");
    assert!(review["receipt"]["check"].is_null(), "{review}");
}

fn correct_pending(work: &mut Selection, action: Value) {
    let peer = 41;
    assert_eq!(work.book.ask(peer, &action), None, "{action}");
    let before = work.page();
    assert_eq!(before["goals"][0]["scope"]["project_actions"], 1, "{before}");
    let corrected = work.book.call(work.correction());
    assert_eq!(corrected["reply"], "goal-changed", "{corrected}");
    assert_eq!(corrected["goal"]["revision"], 2, "{corrected}");
    let page = work.page();
    let scope = &page["goals"][0]["scope"];
    assert_eq!(
        scope["project_actions"].as_u64().unwrap_or_default(),
        0,
        "The old revision is still underway: {page}"
    );
    let pending = work
        .book
        .svc
        .take_peer_replies()
        .into_iter()
        .find(|reply| reply.peer_id == peer);
    let refused = pending.map_or_else(
        || project_reply(&mut work.book.svc, &mut work.book.log, peer),
        |reply| reply.message,
    );
    assert_eq!(refused["reply"], "error", "{refused}");
}

#[test]
fn goal_integration_a_correction_withdraws_an_application_still_checking_its_folders() {
    let mut work = Selection::new();
    let apply = work.apply_request(&work.first.clone());
    correct_pending(&mut work, apply);
    assert_eq!(
        fs::read(work.book.folder.join("map")).unwrap(),
        b"North\nMiddle\nWest\n"
    );
    let history = work
        .book
        .call(json!({"op":"integrate-copies","project":work.book.project,"action":{"type":"history"}}));
    assert_eq!(history["receipts"], json!([]), "{history}");
}

#[test]
fn goal_integration_a_correction_withdraws_a_check_still_checking_its_folders() {
    let mut work = Selection::new();
    let point = work.apply(&work.first.clone());
    let check = work.proof(&point);
    correct_pending(&mut work, check);
    assert!(!work.book.folder.join("proof-ran").exists());
    let review = work.review(&point);
    assert!(review["receipt"]["check"].is_null(), "{review}");
    assert_eq!(review["receipt"]["goal"]["current_revision"], 2, "{review}");
}

fn wait_for_worker(book: &Book, previous: &[i32]) {
    let mut workers = book.svc.wait_poll_fds().into_iter().filter(|fd| !previous.contains(fd));
    let fd = workers.next().expect("the request must have a wake descriptor");
    assert_eq!(workers.next(), None);
    let mut ready = [libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    }];
    assert_eq!(
        crowbar_lever::sys::poll(&mut ready, LIMIT.as_millis() as i32).unwrap(),
        1,
        "The worker did not report back"
    );
    assert_eq!(ready[0].revents & libc::POLLNVAL, 0);
}

fn start_action(book: &mut Book, peer: u64, request: &Value) {
    let before = book.svc.wait_poll_fds();
    assert_eq!(book.ask(peer, request), None, "{request}");
    wait_for_worker(book, &before);
    let effects = book.svc.on_wake(&mut book.log);
    assert!(
        effects.replies.iter().all(|reply| reply.peer_id != peer),
        "The folder check refused {request} before the worker could start: {:?}",
        effects.replies.iter().map(|reply| &reply.message).collect::<Vec<_>>()
    );
}

#[test]
fn goal_integration_an_interrupted_unscoped_write_notifies_watchers_after_the_peer_leaves() {
    let mut work = Selection::new();
    let point = work.apply(&work.first.clone());
    let made = work
        .book
        .call(json!({"op":"create-project-copy","project":work.book.project,"key":"index"}));
    assert_eq!(made["reply"], "project-copy", "{made}");
    let copy = &made["copy"];
    let folder = PathBuf::from(copy["working"]["path"].as_str().unwrap());
    let paths = ["index", "notes"];
    for path in paths {
        fs::write(folder.join(path), path).unwrap();
    }
    let copies = json!([copy["id"]]);
    let compare = work.request(&Value::Null, json!({"type":"compare","copies":copies}));
    let view = work.book.call(compare);
    assert_eq!(view["changes"].as_array().unwrap().len(), 2, "{view}");
    let selected = json!([view["changes"][0]["id"], view["changes"][1]["id"]]);
    let request = work.request(
        &Value::Null,
        json!({"type":"preview","copies":copies,"selected":selected}),
    );
    let preview = work.book.call(request);
    assert!(preview["digest"].is_string(), "{preview}");
    let apply = work.request(
        &Value::Null,
        json!({"type":"apply","copies":copies,"selected":selected,"preview":preview["digest"]}),
    );
    let book = &mut work.book;
    let previous = book.svc.wait_poll_fds();
    start_action(book, TERMINAL, &apply);
    let written = |book: &Book| paths.iter().filter(|path| book.folder.join(path).exists()).count();
    let deadline = Instant::now() + LIMIT;
    loop {
        wait_for_worker(book, &previous);
        if written(book) > 0 {
            break;
        }
        let effects = book.svc.on_wake(&mut book.log);
        assert!(effects.replies.iter().all(|reply| reply.peer_id != TERMINAL));
        assert!(Instant::now() < deadline, "The first write never reached the project");
    }
    assert_eq!(written(book), 1);
    book.svc.on_peer_gone(TERMINAL);
    let mut notices = Vec::new();
    loop {
        let effects = book.svc.on_wake(&mut book.log);
        assert!(effects.replies.iter().all(|reply| reply.peer_id != TERMINAL));
        notices.extend(effects.broadcasts);
        if book.svc.wait_poll_fds().iter().all(|fd| previous.contains(fd)) {
            break;
        }
        assert!(Instant::now() < deadline, "The interrupted application did not stop");
        wait_for_worker(book, &previous);
    }
    assert_eq!(written(book), 1);
    let history = book.call(json!({"op":"integrate-copies","project":book.project,"action":{"type":"history"}}));
    let interrupted = &history["receipts"][0];
    assert_eq!(interrupted["state"], "interrupted", "{history}");
    assert_eq!(interrupted["written"].as_array().unwrap().len(), 1);
    assert_eq!(interrupted["left"].as_array().unwrap().len(), 1);
    assert_eq!(history["receipts"][1]["point"], point, "{history}");
    for path in paths {
        assert_eq!(fs::read_to_string(folder.join(path)).unwrap(), path);
    }
    assert!(
        notices.iter().any(|event| event.thread_id == "@projects"
            && (event.message["event"] == "files-edited"
                || event.message["event"] == "goals-changed"
                    && event.message["project"] == book.project
                    && event.message["thread"] == work.thread)),
        "The partial application changed the destination silently"
    );
}

#[test]
fn goal_integration_disconnected_inspections_cannot_block_the_next_live_review() {
    let mut work = Selection::new();
    let point = work.apply(&work.first.clone());
    work.recover(&point);
    let apply = work.apply_request(&work.other.clone());
    let inspect = work.request(&work.first, json!({"type":"inspect","point":point}));
    let review = work.request(&work.first, json!({"type":"review","point":point}));
    let mut db = rusqlite::Connection::open(work.book.state.0.join("recovery.db")).unwrap();
    let book = &mut work.book;
    let previous = book.svc.wait_poll_fds();
    start_action(book, 40, &apply);
    wait_for_worker(book, &previous);
    let journal = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    let permit = book.svc.on_wake(&mut book.log);
    assert!(
        permit.replies.iter().all(|reply| reply.peer_id != 40),
        "The authorized application ended early: {:?}",
        permit.replies.iter().map(|reply| &reply.message).collect::<Vec<_>>()
    );
    for peer in 41..=43 {
        start_action(book, peer, &inspect);
        book.svc.on_peer_gone(peer);
    }
    let before = book.svc.wait_poll_fds();
    assert_eq!(book.ask(44, &review), None);
    wait_for_worker(book, &before);
    let mut heard = book.svc.on_wake(&mut book.log).replies;
    journal.rollback().unwrap();
    let deadline = Instant::now() + LIMIT;
    while ![40, 44]
        .iter()
        .all(|peer| heard.iter().any(|reply| reply.peer_id == *peer))
    {
        heard.extend(book.svc.on_wake(&mut book.log).replies);
        assert!(Instant::now() < deadline, "Both live requests must finish");
        std::thread::yield_now();
    }
    assert!(heard.iter().all(|reply| !(41..=43).contains(&reply.peer_id)));
    let applied = &heard.iter().find(|reply| reply.peer_id == 40).unwrap().message;
    assert_eq!(applied["state"], "applied", "{applied}");
    let reviewed = &heard.iter().find(|reply| reply.peer_id == 44).unwrap().message;
    assert_eq!(
        reviewed["type"], "review",
        "Disconnected inspections consumed the live review slot: {reviewed}"
    );
    assert_eq!(reviewed["receipt"]["point"], point, "{reviewed}");
}

#[test]
fn goal_integration_correcting_an_application_before_authorization_drops_the_old_scope() {
    let mut work = Selection::new();
    let apply = work.apply_request(&work.first.clone());
    let previous = work.book.svc.wait_poll_fds();
    start_action(&mut work.book, 41, &apply);
    wait_for_worker(&work.book, &previous);
    let corrected = work.book.call(work.correction());
    assert_eq!(corrected["reply"], "goal-changed", "{corrected}");
    let page = work.page();
    let refused = project_reply(&mut work.book.svc, &mut work.book.log, 41);
    assert_eq!(refused["reply"], "error", "{refused}");
    assert_eq!(
        fs::read(work.book.folder.join("map")).unwrap(),
        b"North\nMiddle\nWest\n"
    );
    assert_eq!(
        page["goals"][0]["scope"]["project_actions"]
            .as_u64()
            .unwrap_or_default(),
        0,
        "The corrected goal still presents the superseded application as active: {page}"
    );
}
