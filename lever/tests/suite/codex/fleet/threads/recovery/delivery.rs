use super::*;
use crate::codex::codex_instance;
use crate::common::my_uid;
use crowbar_lever::settings::SETTINGS_VERSION;

fn pending(owner: &RunningLever, receiver: &RunningLever) -> (String, Box<ReviewThreadMove>) {
    let pair = pair_machines(owner, receiver);
    let (_sharing, to) = share(receiver, &pair.reversed(), true);
    let id = completed(owner, "Choose the heading");
    let review = proposed(owner, &to, &id);
    let mut relay = Relay::start(owner, review.clone());
    relay.ready();
    drop(packet(&mut relay.source));
    relay.disconnect();
    let (page, departures) = list_threads(owner, None, None);
    assert!(page.threads[0].archived);
    assert_eq!(departures[0].received, None);
    assert!(list_threads(receiver, None, None).0.threads.is_empty());
    (id, review)
}

#[test]
fn a_changed_default_does_not_strand_a_pending_move() {
    recover_to("fixture", true);
}

#[test]
fn a_removed_harness_does_not_strand_a_pending_move() {
    recover_to("other", false);
}

fn recover_to(expected: &str, keep: bool) {
    let a = TempDir::new();
    let b = TempDir::new();
    let c = TempDir::new();
    let owner = start(&a.0);
    let mut receiver = start(&b.0);
    let (id, original) = pending(&owner, &receiver);
    assert_eq!(original.transfer.instance, "fixture");
    receiver.kill_and_wait();
    let mut instances = vec![codex_instance("other", "Other", &c.0)];
    if keep {
        instances.push(codex_instance("fixture", "Fixture", &b.0));
    }
    let file = b.0.join("settings.json");
    let settings = json!({"version":SETTINGS_VERSION,"instances":instances,"new_thread":{"instance":"other"}});
    std::fs::write(&file, settings.to_string()).unwrap();
    let receiver = RunningLever::start_raw(
        &b.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), file.display().to_string()],
        &[],
    );
    let (_sharing, to) = share(&receiver, &original.destination.pair.reversed(), true);
    let other = completed(&owner, "Second heading");
    assert_eq!(proposed(&owner, &to, &other).transfer.instance, "other");
    let Answer::Review { review, retry: true } = ask(&owner, review_at(&to, &id)).unwrap() else {
        panic!("missing move retry")
    };
    assert_eq!(review.transfer, original.transfer);
    let target = move_to(&owner, &review);
    let moved = resume(&mut handshake(&receiver.person), &target);
    assert_eq!(moved["instance"], expected);
    assert_eq!(moved["mode"], CHOOSE_ACCESS);
    assert_eq!(moved["turns"][0]["message"], "Choose the heading");
    assert_eq!(move_to(&owner, &review), target);
    assert_eq!(list_threads(&receiver, None, None).0.threads.len(), 1);
}

#[test]
fn a_revoked_delivery_can_be_deleted_but_never_restored() {
    let a = TempDir::new();
    let b = TempDir::new();
    let mut owner = start(&a.0);
    let receiver = start(&b.0);
    let (id, review) = pending(&owner, &receiver);
    let pair = &review.destination.pair;
    let mut person = handshake(&owner.person);
    for changed in [vec![], vec!["t-another"]] {
        let stale = call(
            &mut person,
            json!({"op":"fleet","action":"revoke","pair":pair,"abandon_moves":changed}),
        );
        assert_eq!(stale["code"], "refused");
        assert!(list(&owner).contains(pair));
    }
    let removal = FleetRequest::Revoke {
        pair: pair.clone(),
        abandon_moves: vec![id.clone()],
    };
    assert_eq!(
        request(&mut person, removal),
        FleetReply::Revoked { pair: pair.clone() }
    );
    assert!(list_threads(&owner, None, None).1[0].abandoned);
    assert!(!list(&owner).contains(pair));
    owner.kill_and_wait();
    let owner = start(&a.0);
    let mut person = handshake(&owner.person);
    assert!(list_threads(&owner, None, None).1[0].abandoned);
    let restore = call(&mut person, json!({"op":"archive","thread":id,"archived":false}));
    assert_eq!(restore["reply"], "error", "{restore}");
    assert!(ask(&owner, Request::Move { review }).is_err());
    let warning = call(&mut person, json!({"op":"delete","thread":id}));
    assert_eq!(warning["code"], "confirm-archive-delete", "{warning}");
    assert_eq!(warning["thread"], id);
    assert!(
        warning["message"]
            .as_str()
            .unwrap()
            .contains("may already have this thread")
    );
    assert!(list_threads(&owner, None, None).1[0].abandoned);
    let deleted = call(&mut person, json!({"op":"delete","thread":id,"reviewed_archive":true}));
    assert_ne!(deleted["reply"], "error", "{deleted}");
    assert!(list_threads(&owner, None, None).0.threads.is_empty());
    let db = rusqlite::Connection::open(owner.database()).unwrap();
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM meta WHERE key IN ('thread_delivery:'||?1,'thread_departure:'||?1)",
            [&id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn a_moved_failure_still_warns_before_repeating_work() {
    let a = TempDir::new();
    let b = TempDir::new();
    let owner = start(&a.0);
    let receiver = start(&b.0);
    let pair = pair_machines(&owner, &receiver);
    let (_sharing, to) = share(&receiver, &pair.reversed(), true);
    let mut peer = handshake(&owner.person);
    let (id, turn) = send(&mut peer, None, "noisy command");
    let events = turn_events(&mut peer, &id, turn);
    assert!(
        events.last().unwrap()["retry"]["ask"]
            .as_str()
            .unwrap()
            .contains("serve")
    );
    let review = proposed(&owner, &to, &id);
    let target = move_to(&owner, &review);
    let mut person = handshake(&receiver.person);
    let access = call(&mut person, json!({"op":"set-mode","thread":target,"mode":"read-only"}));
    assert_ne!(access["reply"], "error", "{access}");
    let retry = call(
        &mut person,
        json!({"op":"send","thread":target,"text":"","retry":{"turn":1}}),
    );
    assert_eq!(retry["code"], "may-repeat", "{retry}");
    let moved = resume(&mut person, &target);
    assert_eq!(moved["turns"].as_array().unwrap().len(), 1);
    assert!(moved["turns"][0]["retry"]["ask"].is_string());
}

#[test]
fn a_large_move_can_keep_making_progress_past_the_first_connection_deadline() {
    let a = TempDir::new();
    let b = TempDir::new();
    let owner = start(&a.0);
    let receiver = start(&b.0);
    let pair = pair_machines(&owner, &receiver);
    let (_sharing, to) = share(&receiver, &pair.reversed(), true);
    let id = "t-book";
    unrelated_thread(&owner, id);
    let db = rusqlite::Connection::open(owner.database()).unwrap();
    let text = "b".repeat(1024 * 1024);
    db.execute(
        "INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,from_person)
        VALUES(?1,1,'Book',?2,'done',1,1)",
        rusqlite::params![id, text],
    )
    .unwrap();
    let review = proposed(&owner, &to, id);
    let mut relay = Relay::start(&owner, review.clone());
    relay.ready();
    relay.destination.write_all(&packet(&mut relay.source)).unwrap();
    for index in 0.. {
        let data = packet(&mut relay.source);
        if matches!(index, 4 | 12 | 20) {
            std::thread::sleep(Duration::from_secs(4));
        }
        relay.destination.write_all(&data).unwrap();
        relay.source.write_all(&packet(&mut relay.destination)).unwrap();
        if data.len() < 48 * 1024 + 18 {
            break;
        }
    }
    let response = read_until(&mut relay.peer, |value| value.get("reply").is_some());
    assert_eq!(response["result"], "moved", "{response}");
    let target = response["thread"].as_str().unwrap();
    let received = rusqlite::Connection::open(receiver.database()).unwrap();
    let answer: String = received
        .query_row("SELECT answer FROM turns WHERE thread_id=?1", [target], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(answer, text);
    assert_eq!(move_to(&owner, &review), target);
}

#[test]
fn a_restart_after_removing_trust_drops_only_the_lost_pairings_deliveries() {
    let a = TempDir::new();
    let b = TempDir::new();
    let c = TempDir::new();
    let mut owner = start(&a.0);
    let receiver = start(&b.0);
    let other = start(&c.0);
    let (lost, original) = pending(&owner, &receiver);
    let (kept, remaining) = pending(&owner, &other);
    interrupt_removal(&mut owner, &original.destination.pair);
    let owner = start(&a.0);
    let departures = list_threads(&owner, None, None).1;
    assert_eq!(departures.len(), 2);
    assert!(
        departures
            .iter()
            .any(|entry| entry.review.transfer.thread == lost && entry.abandoned)
    );
    assert!(
        departures
            .iter()
            .any(|entry| entry.review.transfer.thread == kept && entry.pending())
    );
    let mut local = handshake(&owner.person);
    assert_eq!(call(&mut local, json!({"op":"delete","thread":kept}))["reply"], "error");
    assert_eq!(
        call(&mut local, json!({"op":"delete","thread":kept,"reviewed_archive":true}))["reply"],
        "error"
    );
    assert_eq!(
        call(&mut local, json!({"op":"delete","thread":lost}))["code"],
        "confirm-archive-delete"
    );
    assert_ne!(
        call(&mut local, json!({"op":"delete","thread":lost,"reviewed_archive":true}))["reply"],
        "error"
    );
    let (_sharing, to) = share(&other, &remaining.destination.pair.reversed(), true);
    let Answer::Review { review, retry: true } = ask(&owner, review_at(&to, &kept)).unwrap() else {
        panic!("the other move must stay deliverable");
    };
    let received = move_to(&owner, &review);
    assert_eq!(list_threads(&other, None, None).0.threads[0].thread, received);
}

#[test]
fn a_new_conversation_changes_the_last_pick_without_changing_a_move_already_underway() {
    let a = TempDir::new();
    let b = TempDir::new();
    let c = TempDir::new();
    let owner = start(&a.0);
    let mut receiver = start(&b.0);
    let (id, original) = pending(&owner, &receiver);
    receiver.kill_and_wait();
    let file = b.0.join("settings.json");
    let settings = json!({"version":SETTINGS_VERSION,"instances":[
        codex_instance("fixture","Fixture",&b.0),codex_instance("other","Other",&c.0)
    ],"new_thread":{}});
    std::fs::write(&file, settings.to_string()).unwrap();
    let receiver = RunningLever::start_raw(
        &b.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), file.display().to_string()],
        &[],
    );
    let (_sharing, to) = share(&receiver, &original.destination.pair.reversed(), true);
    let second = completed(&owner, "Second heading");
    assert_eq!(proposed(&owner, &to, &second).transfer.instance, "fixture");
    let mut person = handshake(&receiver.person);
    let sent = call(
        &mut person,
        json!({"op":"send","instance":"other","cwd":"/tmp","text":"A different conversation"}),
    );
    assert_eq!(sent["reply"], "sent");
    let other = sent["thread"].as_str().unwrap();
    assert_eq!(turn_events(&mut person, other, 1).last().unwrap()["event"], "done");
    assert_eq!(proposed(&owner, &to, &second).transfer.instance, "other");
    let Answer::Review { review, retry: true } = ask(&owner, review_at(&to, &id)).unwrap() else {
        panic!("missing retry")
    };
    assert_eq!(review.transfer, original.transfer);
    let received = move_to(&owner, &review);
    assert_ne!(received, other);
    let moved = resume(&mut person, &received);
    assert_eq!(moved["instance"], "fixture");
    assert_eq!(moved["mode"], CHOOSE_ACCESS);
    assert_eq!(move_to(&owner, &review), received);
}

fn interrupt_removal(machine: &mut RunningLever, lost: &FleetPair) {
    let file = machine.state.join("fleet-v1.json");
    machine.kill_and_wait();
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    saved["pairs"]
        .as_array_mut()
        .unwrap()
        .retain(|pair| pair["pairing"] != lost.pairing);
    std::fs::write(&file, serde_json::to_vec(&saved).unwrap()).unwrap();
}

#[test]
fn a_restart_after_removing_trust_erases_the_lost_cache_even_without_a_pending_move() {
    let a = TempDir::new();
    let b = TempDir::new();
    let c = TempDir::new();
    let mut visitor = start(&a.0);
    let first = start(&b.0);
    let second = start(&c.0);
    let visit = |owner: &RunningLever| {
        let pair = pair_machines(owner, &visitor);
        unrelated_thread(owner, "t-same");
        let (_sharing, route) = share(owner, &pair, false);
        let page = refresh(&visitor, &route, None);
        assert_eq!(page.threads[0].thread, "t-same");
        (route, page)
    };
    let (lost, _) = visit(&first);
    let (kept, rows) = visit(&second);
    let count = |reader: &RunningLever, pair: &FleetPair| {
        rusqlite::Connection::open(reader.database())
            .unwrap()
            .query_row(
                "SELECT count(*) FROM meta WHERE key='thread_route:'||?1 OR instr(key,'thread_rows:'||?1||':')=1",
                [&pair.pairing],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
    };
    assert_eq!(count(&visitor, &lost.pair), 2);
    assert_eq!(count(&visitor, &kept.pair), 2);
    visitor.kill_and_wait();
    let file = visitor.state.join("fleet-v1.json");
    let saved = std::fs::read(&file).unwrap();
    std::fs::write(&file, b"{}").unwrap();
    let mut visitor = start(&a.0);
    assert_eq!(count(&visitor, &lost.pair), 2);
    assert_eq!(count(&visitor, &kept.pair), 2);
    std::fs::write(&file, saved).unwrap();
    interrupt_removal(&mut visitor, &lost.pair);
    let visitor = start(&a.0);
    assert_eq!(list(&visitor), std::slice::from_ref(&kept.pair));
    assert_eq!(list_threads(&visitor, Some(&kept.pair), None).0, rows);
    assert_eq!(count(&visitor, &kept.pair), 2);
    assert_eq!(count(&visitor, &lost.pair), 0);
}
