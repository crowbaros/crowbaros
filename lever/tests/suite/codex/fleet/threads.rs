mod recovery;

use super::*;
use crowbar_protocol::lever::{
    CHOOSE_ACCESS, FLEET_THREAD_PAGE, FleetThreadCall, PairedThreadPage, PairedThreadsReply as Answer,
    PairedThreadsRequest as Request, ReviewThreadMove, ThreadDeparture,
};

pub(super) fn share(owner: &RunningLever, pair: &FleetPair, accept_moves: bool) -> (UnixStream, FleetDestination) {
    let mut peer = handshake(&owner.person);
    let action = FleetRequest::ShareThreads {
        pair: pair.clone(),
        listen: loopback(),
        accept_moves,
    };
    let FleetReply::SharingThreads {
        pair: selected,
        address,
        accept_moves: accepted,
    } = request(&mut peer, action)
    else {
        panic!("missing thread route")
    };
    assert_eq!(selected, *pair);
    assert_eq!(accepted, accept_moves);
    write(&mut peer, FleetRequest::Wait {});
    (
        peer,
        FleetDestination {
            pair: pair.reversed(),
            address,
        },
    )
}

pub(super) fn ask(machine: &RunningLever, action: Request) -> Result<Answer, String> {
    let mut person = handshake(&machine.person);
    ClientRequest::PairedThreads(Box::new(action))
        .write_to(&mut person)
        .unwrap();
    loop {
        let frame: ServerMessage = crowbar_ipc::frames::read_frame(&mut person, 512 * 1024).unwrap();
        match frame {
            ServerMessage::Reply(Reply::PairedThreads(result)) => return Ok(*result),
            ServerMessage::Reply(Reply::Error { message, .. }) => return Err(message),
            ServerMessage::Reply(_) => panic!("expected a paired thread reply"),
            ServerMessage::Event(_) => (),
        }
    }
}

fn list_threads(
    machine: &RunningLever,
    owner: Option<&FleetPair>,
    after: Option<String>,
) -> (PairedThreadPage, Vec<ThreadDeparture>) {
    let Answer::Listed {
        owner: selected,
        page,
        departures,
    } = ask(
        machine,
        Request::List {
            owner: owner.cloned(),
            after: after.clone(),
        },
    )
    .unwrap()
    else {
        panic!("missing saved page")
    };
    assert_eq!(selected.as_ref(), owner);
    assert!(page.follows(after.as_deref()));
    (page, departures)
}

fn refresh(machine: &RunningLever, destination: &FleetDestination, after: Option<String>) -> PairedThreadPage {
    let Answer::Refreshed {
        destination: selected,
        page,
    } = ask(
        machine,
        Request::Refresh {
            destination: destination.clone(),
            after: after.clone(),
        },
    )
    .unwrap()
    else {
        panic!("missing live page")
    };
    assert_eq!(&selected, destination);
    assert!(page.follows(after.as_deref()));
    page
}

fn review_at(destination: &FleetDestination, thread: &str) -> Request {
    Request::Review {
        destination: destination.clone(),
        thread: thread.into(),
    }
}

fn proposed(machine: &RunningLever, destination: &FleetDestination, thread: &str) -> Box<ReviewThreadMove> {
    let Answer::Review { review, retry: false } = ask(machine, review_at(destination, thread)).unwrap() else {
        panic!("missing move review")
    };
    assert_eq!(&review.destination, destination);
    assert_eq!(review.transfer.thread, thread);
    assert!(review.transfer.goes_to(&destination.pair));
    review
}

fn move_to(machine: &RunningLever, review: &ReviewThreadMove) -> String {
    let Answer::Moved { transfer, thread } = ask(
        machine,
        Request::Move {
            review: Box::new(review.clone()),
        },
    )
    .unwrap() else {
        panic!("missing move receipt")
    };
    assert_eq!(transfer, review.transfer);
    thread
}

fn completed(owner: &RunningLever, text: &str) -> String {
    let mut person = handshake(&owner.person);
    let (thread, turn) = send(&mut person, None, text);
    assert_eq!(turn_events(&mut person, &thread, turn).last().unwrap()["event"], "done");
    let renamed = call(&mut person, json!({"op":"rename","thread":thread,"title":"Heading"}));
    assert_eq!(renamed["reply"], "ok", "{renamed}");
    thread
}

#[test]
fn every_owner_has_a_separate_inventory_including_no_project_offline_and_equal_ids() {
    let a = TempDir::new();
    let b = TempDir::new();
    let owner = start(&a.0);
    let mut reader = start(&b.0);
    let id = completed(&owner, "Choose the heading");
    unrelated_thread(&reader, &id);
    let pair = pair_machines(&owner, &reader);
    let local = list_threads(&reader, None, None).0;
    let Answer::Owners { local: here, peers } = ask(&reader, Request::Owners {}).unwrap() else {
        panic!()
    };
    assert_eq!(here.as_ref(), Some(&pair.peer));
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].pair, pair.reversed());
    assert_eq!(peers[0].address, None);
    assert_eq!(local.threads[0].thread, id);
    assert_eq!(local.threads[0].project, None);
    assert!(list_threads(&reader, Some(&pair.reversed()), None).0.threads.is_empty());
    let (sharing, to) = share(&owner, &pair, false);
    let live = refresh(&reader, &to, None);
    assert_eq!(live.threads.len(), 1);
    assert_eq!(live.threads[0].thread, id);
    assert_eq!(live.threads[0].project, None);
    assert_ne!(live.threads[0].title, local.threads[0].title);
    let open = Request::Open {
        destination: to.clone(),
        thread: id.clone(),
        before: None,
    };
    let Answer::Opened { record, destination } = ask(&reader, open.clone()).unwrap() else {
        panic!()
    };
    assert_eq!(destination, to);
    assert_eq!(record.row.thread, id);
    assert_eq!(record.turns[0].message, "Choose the heading");
    assert!(!record.withheld);
    assert!(ask(&reader, review_at(&to, &id)).unwrap_err().contains("Allow moves"));
    assert_eq!(list_threads(&reader, None, None).0, local);
    assert_eq!(list_threads(&owner, None, None).0, live);
    drop(sharing);
    reader.kill_and_wait();
    let reader = start(&b.0);
    let Answer::Owners { peers, .. } = ask(&reader, Request::Owners {}).unwrap() else {
        panic!()
    };
    assert_eq!(peers[0].destination(), Some(to.clone()));
    assert!(ask(&reader, open).is_err());
    assert!(
        ask(
            &reader,
            Request::Refresh {
                destination: to.clone(),
                after: None
            }
        )
        .is_err()
    );
    assert_eq!(list_threads(&reader, Some(&to.pair), None).0, live);
    assert_eq!(list_threads(&reader, None, None).0, local);
    let c = TempDir::new();
    let other = start(&c.0);
    unrelated_thread(&other, &id);
    let other_pair = pair_machines(&other, &reader);
    let (_sharing, second) = share(&other, &other_pair, false);
    assert_eq!(to.pair.peer.name, second.pair.peer.name);
    assert_ne!(to.pair.peer.id, second.pair.peer.id);
    let other_rows = refresh(&reader, &second, None);
    assert_eq!(other_rows.threads[0].thread, id);
    assert_ne!(other_rows.threads[0].title, live.threads[0].title);
    let wrong_address = FleetDestination {
        pair: to.pair.clone(),
        address: second.address,
    };
    assert!(
        ask(
            &reader,
            Request::Refresh {
                destination: wrong_address,
                after: None
            }
        )
        .is_err()
    );
    assert_eq!(list_threads(&reader, Some(&to.pair), None).0, live);
    assert_eq!(list_threads(&reader, Some(&second.pair), None).0, other_rows);
    assert_eq!(list_threads(&reader, None, None).0, local);
    revoke(&reader, &to.pair);
    let db = rusqlite::Connection::open(reader.database()).unwrap();
    let saved: i64 = db
        .query_row(
            "SELECT count(*) FROM meta WHERE key='thread_route:'||?1 OR instr(key,'thread_rows:'||?1||':')=1",
            [&pair.pairing],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(saved, 0);
    assert!(
        ask(
            &reader,
            Request::List {
                owner: Some(to.pair),
                after: None
            }
        )
        .is_err()
    );
    let Answer::Owners { peers, .. } = ask(&reader, Request::Owners {}).unwrap() else {
        panic!()
    };
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].destination().as_ref(), Some(&second));
    assert_eq!(list_threads(&reader, Some(&second.pair), None).0, other_rows);
    revoke(&owner, &pair);
    let repaired = pair_machines(&owner, &reader);
    assert_eq!(repaired.local.id, pair.local.id);
    assert_ne!(repaired.pairing, pair.pairing);
    assert!(
        list_threads(&reader, Some(&repaired.reversed()), None)
            .0
            .threads
            .is_empty()
    );
    let Answer::Owners { peers, .. } = ask(&reader, Request::Owners {}).unwrap() else {
        panic!()
    };
    assert_eq!(
        peers.iter().find(|p| p.pair == repaired.reversed()).unwrap().address,
        None
    );
}

#[test]
fn a_reviewed_move_keeps_one_owner_and_requires_fresh_local_access() {
    let a = TempDir::new();
    let b = TempDir::new();
    let mut owner = start(&a.0);
    std::fs::write(b.0.join("record-parent"), "").unwrap();
    let mut reader = start(&b.0);
    let pair = pair_machines(&owner, &reader);
    let id = completed(&owner, "Choose the heading");
    unrelated_thread(&reader, &id);
    let mut source = handshake(&owner.person);
    let original = resume(&mut source, &id);
    let (_sharing, to) = share(&reader, &pair.reversed(), true);
    let review = proposed(&owner, &to, &id);
    assert_eq!(review.project, None);
    assert_eq!(review.turns, 1);
    assert_eq!(review.withheld, 0);
    assert_eq!(list_threads(&reader, None, None).0.threads.len(), 1);
    assert!(!list_threads(&owner, None, None).0.threads[0].archived);
    let mut other_harness = review.clone();
    other_harness.transfer.instance = "unreviewed".into();
    assert!(ask(&owner, Request::Move { review: other_harness }).is_err());
    let mut edited = review.clone();
    edited.title.push('!');
    assert!(ask(&owner, Request::Move { review: edited }).is_err());
    let (thread, turn) = send(&mut source, Some(&id), "Keep the heading");
    turn_events(&mut source, &thread, turn);
    assert!(ask(&owner, Request::Move { review }).is_err());
    assert!(!list_threads(&owner, None, None).0.threads[0].archived);
    assert_eq!(list_threads(&reader, None, None).0.threads.len(), 1);
    let review = proposed(&owner, &to, &id);
    assert_eq!(review.turns, 2);
    let target = move_to(&owner, &review);
    assert_ne!(target, id);
    assert_eq!(move_to(&owner, &review), target);
    let (local, departures) = list_threads(&owner, None, None);
    assert!(local.threads[0].archived);
    assert_eq!(departures[0].review, *review);
    assert_eq!(departures[0].received.as_ref(), Some(&target));
    owner.kill_and_wait();
    reader.kill_and_wait();
    let owner = start(&a.0);
    let alternate = TempDir::new();
    let other = super::super::codex_instance("other", "Other", &alternate.0);
    let reader = super::super::start_with_instances(&b.0, vec![other]);
    let mut source = handshake(&owner.person);
    let mut recipient = handshake(&reader.person);
    assert_eq!(resume(&mut recipient, &id)["turns"], json!([]));
    let moved = resume(&mut recipient, &target);
    assert_eq!(moved["mode"], CHOOSE_ACCESS, "{moved}");
    assert_eq!(moved["turns"][0]["message"], original["turns"][0]["message"]);
    assert_eq!(moved["turns"][0]["answer"], original["turns"][0]["answer"]);
    assert_eq!(moved["turns"][1]["message"], "Keep the heading");
    let archive = call(&mut source, json!({"op":"list","archived":true}));
    assert_eq!(archive["threads"][0]["moved_away"], true, "{archive}");
    let restore = call(&mut source, json!({"op":"archive","thread":id,"archived":false}));
    assert_eq!(restore["reply"], "error", "{restore}");
    let send_here = call(&mut source, json!({"op":"send","thread":id,"text":"Do not run"}));
    assert_eq!(send_here["reply"], "error", "{send_here}");
    let blocked = call(&mut recipient, json!({"op":"send","thread":target,"text":"Do not run"}));
    assert_eq!(blocked["reply"], "error", "{blocked}");
    let using_other = call(
        &mut recipient,
        json!({"op":"send","thread":target,"text":"Do not run","instance":"other"}),
    );
    assert_eq!(using_other["reply"], "error", "{using_other}");
    assert_eq!(resume(&mut recipient, &target)["mode"], CHOOSE_ACCESS);
    assert!(!alternate.0.join("access").exists());
    assert!(super::super::side::prompts(&b.0).is_empty());
    let continued = call(
        &mut recipient,
        json!({"op":"send","thread":target,"text":"Choose the last line","mode":"read-only"}),
    );
    assert_eq!(continued["reply"], "sent", "{continued}");
    assert_eq!(continued["turn"], 3);
    assert_eq!(turn_events(&mut recipient, &target, 3).last().unwrap()["event"], "done");
    assert_eq!(resume(&mut recipient, &target)["mode"], "read-only");
    let next = call(
        &mut recipient,
        json!({"op":"send","thread":target,"text":"Finish the paragraph"}),
    );
    assert_eq!(next["turn"], 4, "{next}");
    assert_eq!(turn_events(&mut recipient, &target, 4).last().unwrap()["event"], "done");
    let prompts = super::super::side::prompts(&b.0);
    assert_eq!(prompts.len(), 2);
    let first = prompts[0].join("\n");
    assert_eq!(first.matches("<thread-history>").count(), 1);
    assert!(first.contains("from a paired machine"));
    assert!(first.contains("Choose the heading"));
    assert!(first.contains("Keep the heading"));
    assert!(first.contains("Choose the last line"));
    assert!(!prompts[1].join("\n").contains("<thread-history>"));
    assert_eq!(list_threads(&reader, None, None).0.threads.len(), 2);
    assert_eq!(list_threads(&owner, None, None).1, departures);
}

#[test]
fn a_link_and_read_only_routes_never_move_work_or_unlock_decisions() {
    let a = TempDir::new();
    let b = TempDir::new();
    let owner = start(&a.0);
    let visitor = start(&b.0);
    let pair = pair_machines(&owner, &visitor);
    let project = projects::project(&owner, &a.0.join("lever-home/Manuscript"), None);
    let local = projects::project(&visitor, &b.0.join("lever-home/Notes"), None);
    let mut person = handshake(&owner.person);
    let created = call(
        &mut person,
        json!({"op":"launch-thread","project":project,"message":"Choose the heading"}),
    );
    let id = created["thread_id"].as_str().unwrap();
    wait_until("project turn", || {
        resume(&mut person, id)["turns"][0]["state"] == "done"
    });
    let (_route, project_route) = projects::share(&owner, &pair, &project);
    let (offer, _) = projects::inspect(&visitor, &project_route);
    projects::link(&visitor, &local, &project_route, &offer);
    assert!(
        ask(
            &visitor,
            Request::Refresh {
                destination: project_route,
                after: None
            }
        )
        .is_err()
    );
    let (_view, from) = share(&owner, &pair, false);
    let (_receive, to) = share(&visitor, &pair.reversed(), true);
    let db = rusqlite::Connection::open(owner.database()).unwrap();
    db.execute(
        "INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,from_person,shares)
        VALUES(?1,2,'Private attachment','Private answer','done',2,1,'[]')",
        [id],
    )
    .unwrap();
    db.execute(
        "INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,from_person)
        VALUES(?1,3,'Private question','Private decision','done',3,1),
              (?1,4,'Next message',?2,'done',4,1)",
        rusqlite::params![id, "a".repeat(99_000)],
    )
    .unwrap();
    db.execute(
        "INSERT INTO requests(id,thread_id,turn_number,kind,title,answers,state,seq)
        VALUES('protected',?1,3,'root','Private request','[]','answered',1)",
        [id],
    )
    .unwrap();
    let live = refresh(&visitor, &from, None);
    assert_eq!(live.threads.len(), 1);
    assert_eq!(live.threads[0].project.as_deref(), Some("Manuscript"));
    let Answer::Opened { record, .. } = ask(
        &visitor,
        Request::Open {
            destination: from.clone(),
            thread: id.into(),
            before: None,
        },
    )
    .unwrap() else {
        panic!()
    };
    assert!(record.withheld);
    assert_eq!(record.turns.len(), 2);
    assert!(record.turns[1].partial);
    assert!(!serde_json::to_string(&record).unwrap().contains("Private"));
    assert!(list_threads(&visitor, None, None).0.threads.is_empty());
    let preview = proposed(&owner, &to, id);
    assert_eq!(preview.project.as_deref(), Some("Manuscript"));
    assert_eq!((preview.turns, preview.withheld), (2, 2));
    assert!(list_threads(&visitor, None, None).0.threads.is_empty());
    rejected(
        &mut person,
        contact(
            &to,
            FleetCall::Threads(Box::new(FleetThreadCall::Take {
                transfer: preview.transfer.clone(),
            })),
        ),
    );
    rejected(
        &mut handshake(&owner.surface),
        FleetRequest::ShareThreads {
            pair: pair.clone(),
            listen: loopback(),
            accept_moves: true,
        },
    );
    let moved = move_to(&owner, &preview);
    assert!(refresh(&visitor, &from, None).threads.is_empty());
    assert!(
        ask(
            &visitor,
            Request::Open {
                destination: from,
                thread: id.into(),
                before: None
            }
        )
        .is_err()
    );
    let db = rusqlite::Connection::open(visitor.database()).unwrap();
    let target: (Option<String>, String, String, Option<String>, String) = db
        .query_row(
            "SELECT project_id,cwd,mode,harness_session_id,project_state FROM threads WHERE id=?1",
            [&moved],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap();
    assert_eq!(target.0, None);
    assert!(!target.1.contains("Manuscript"));
    assert_eq!(target.2, CHOOSE_ACCESS);
    assert!(target.3.is_none_or(|session| session.is_empty()));
    assert_eq!(target.4, "chosen");
    for table in ["requests", "acts", "root_asks", "queued", "waits"] {
        let count: i64 = db
            .query_row(
                &format!("SELECT count(*) FROM {table} WHERE thread_id=?1"),
                [&moved],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }
    let last: String = db
        .query_row(
            "SELECT answer FROM turns WHERE thread_id=?1 AND turn_number=2",
            [&moved],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(last.len(), 99_000);
    let here = list_threads(&visitor, None, None).0;
    assert_eq!(here.threads.len(), 1);
    assert_eq!(here.threads[0].project, None);
    assert_eq!(here.threads[0].thread, moved);
}

#[test]
fn an_unresolved_question_stays_on_its_owner_and_never_enters_a_move() {
    let a = TempDir::new();
    let b = TempDir::new();
    let owner = start(&a.0);
    let visitor = start(&b.0);
    let pair = pair_machines(&owner, &visitor);
    let (_view, from) = share(&owner, &pair, false);
    let (_route, to) = share(&visitor, &pair.reversed(), true);
    let mut person = handshake(&owner.person);
    let (id, _) = send(&mut person, None, "Review questions");
    let request = waiting(&mut person);
    let db = rusqlite::Connection::open(owner.database()).unwrap();
    db.execute(
        "UPDATE threads SET title='Private title',title_by='person' WHERE id=?1",
        [&id],
    )
    .unwrap();
    let local = list_threads(&owner, None, None).0;
    assert_eq!(local.threads[0].thread, id);
    assert_eq!(local.threads[0].title, "Private title");
    let live = refresh(&visitor, &from, None);
    assert!(live.threads[0].waiting);
    assert!(live.threads[0].title.is_empty());
    let Answer::Opened { record, .. } = ask(
        &visitor,
        Request::Open {
            destination: from,
            thread: id.clone(),
            before: None,
        },
    )
    .unwrap() else {
        panic!()
    };
    assert!(record.withheld);
    assert!(record.turns.is_empty());
    assert!(ask(&owner, review_at(&to, &id)).is_err());
    assert_eq!(resume(&mut person, &id)["turns"][0]["state"], "working");
    let (_route, question) = route(&owner, &pair, &id);
    let decision = pending(&visitor, &question);
    assert_eq!(decision.ticket.request, request["request"]);
    assert!(list_threads(&visitor, None, None).0.threads.is_empty());
}

#[test]
fn inventory_pages_cover_every_id_once_and_refresh_prunes_removed_rows() {
    let a = TempDir::new();
    let b = TempDir::new();
    let owner = start(&a.0);
    let reader = start(&b.0);
    let pair = pair_machines(&owner, &reader);
    let (_sharing, to) = share(&owner, &pair, false);
    let n = 2 * FLEET_THREAD_PAGE + 3;
    for i in 0..n {
        unrelated_thread(&owner, &format!("t-{i:04}"));
    }
    let mut after = None;
    let mut ids = Vec::new();
    loop {
        let live = refresh(&reader, &to, after.clone());
        let cached = list_threads(&reader, Some(&to.pair), after).0;
        assert_eq!(cached.threads, live.threads);
        ids.extend(live.threads.into_iter().map(|row| row.thread));
        after = live.next;
        if after.is_none() {
            break;
        }
    }
    assert_eq!(ids, (0..n).map(|i| format!("t-{i:04}")).collect::<Vec<_>>());
    let db = rusqlite::Connection::open(owner.database()).unwrap();
    db.execute("DELETE FROM threads WHERE id!='t-0002'", []).unwrap();
    let one = refresh(&reader, &to, None);
    assert_eq!(one.threads.len(), 1);
    assert_eq!(list_threads(&reader, Some(&to.pair), None).0, one);
}

#[test]
fn a_read_can_page_past_withheld_turns_and_a_move_never_uses_a_truncated_preview() {
    let a = TempDir::new();
    let b = TempDir::new();
    let owner = start(&a.0);
    let visitor = start(&b.0);
    let pair = pair_machines(&owner, &visitor);
    let (_read, from) = share(&owner, &pair, false);
    let (_receive, to) = share(&visitor, &pair.reversed(), true);
    let id = "t-reading";
    unrelated_thread(&owner, id);
    let db = rusqlite::Connection::open(owner.database()).unwrap();
    db.execute(
        "WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n<20)
        INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,from_person,shares)
        SELECT ?1,n,'Heading '||n,'Reply '||n,'done',n,1,CASE WHEN n BETWEEN 5 AND 12 THEN '[]' END FROM seq",
        [id],
    )
    .unwrap();
    let mut before = None;
    for (start, end, cursor) in [(13, 20, Some(13)), (1, 0, Some(5)), (1, 4, None)] {
        let Answer::Opened { record, .. } = ask(
            &visitor,
            Request::Open {
                destination: from.clone(),
                thread: id.into(),
                before,
            },
        )
        .unwrap() else {
            panic!("missing remote messages")
        };
        let numbers: Vec<_> = record.turns.iter().map(|t| t.turn).collect();
        assert_eq!(numbers, (start..=end).collect::<Vec<_>>());
        assert_eq!(record.withheld, start > end);
        assert_eq!(record.before, cursor);
        before = cursor;
    }
    let size = crowbar_protocol::lever::MovedHistory::MAX_BYTES;
    db.execute(
        "UPDATE turns SET answer=printf('%.*c',?2,'a') WHERE thread_id=?1 AND turn_number=20",
        rusqlite::params![id, size as i64],
    )
    .unwrap();
    let refusal = ask(&owner, review_at(&to, id)).unwrap_err();
    assert!(refusal.contains("too large"), "{refusal}");
    let (local, departures) = list_threads(&owner, None, None);
    assert!(!local.threads[0].archived);
    assert!(departures.is_empty());
    assert!(list_threads(&visitor, None, None).0.threads.is_empty());
}

#[test]
fn a_peer_sees_the_status_but_not_the_text_until_the_last_subagent_finishes() {
    let a = TempDir::new();
    let b = TempDir::new();
    let owner = start(&a.0);
    let visitor = start(&b.0);
    let pair = pair_machines(&owner, &visitor);
    let (_route, destination) = share(&owner, &pair, false);
    let id = completed(&owner, "Choose a heading");
    let db = rusqlite::Connection::open(owner.database()).unwrap();
    db.execute(
        "INSERT INTO subagents(id,thread_id,turn_number,harness_instance,harness_session_id,title,state,created_at,seq)
        VALUES('sub',?1,1,'fixture','sub-session','Check','working',1,1)",
        [&id],
    )
    .unwrap();
    let read = || {
        let Answer::Opened { record, .. } = ask(
            &visitor,
            Request::Open {
                destination: destination.clone(),
                thread: id.clone(),
                before: None,
            },
        )
        .unwrap() else {
            panic!("no thread");
        };
        record
    };
    let pending = read();
    assert_eq!(pending.row.state.as_str(), "working");
    assert!(pending.row.title.is_empty() && pending.turns.is_empty() && pending.withheld);
    db.execute("UPDATE subagents SET state='done',ended_at=2 WHERE id='sub'", [])
        .unwrap();
    let done = read();
    assert_eq!(done.row.title, "Heading");
    assert!(!done.withheld);
    assert_eq!(done.turns[0].message, "Choose a heading");
}

#[test]
fn a_handoff_and_a_thread_route_share_only_the_pairing_and_revocation() {
    let a = TempDir::new();
    let b = TempDir::new();
    let (source, _, parent) = super::super::delegate_parent(&a.0);
    let (owner, _, thread) = super::super::delegate_parent(&b.0);
    let pair = pair_machines(&source, &owner);
    let (_threads, route) = share(&owner, &pair.reversed(), true);
    let mut tasks = handshake(&owner.person);
    let FleetReply::AcceptingTasks { address, .. } = request(
        &mut tasks,
        FleetRequest::AcceptTasks {
            pair: pair.reversed(),
            thread: thread.clone(),
            listen: loopback(),
        },
    ) else {
        panic!("missing assignment route")
    };
    write(&mut tasks, FleetRequest::Wait {});
    let handoff = |destination| FleetRequest::Handoffs {
        parent: parent.clone(),
        thread: thread.clone(),
        destination,
    };
    let mut control = handshake(&source.person);
    rejected(&mut control, handoff(route.clone()));
    let destination = FleetDestination {
        pair: pair.clone(),
        address,
    };
    assert!(
        ask(
            &source,
            Request::Refresh {
                destination: destination.clone(),
                after: None
            }
        )
        .is_err()
    );
    assert!(ask(&source, review_at(&destination, &parent)).is_err());
    let offered = request(&mut control, handoff(destination));
    assert!(matches!(
        offered,
        FleetReply::Received {
            response: FleetReport::Task(_),
            ..
        }
    ));
    write(&mut control, FleetRequest::Wait {});
    assert_eq!(refresh(&source, &route, None).threads[0].thread, thread);
    assert_eq!(list_threads(&source, Some(&pair), None).0.threads[0].thread, thread);
    let review = proposed(&source, &route, &parent);
    assert_eq!(review.transfer.thread, parent);
    revoke(&source, &pair);
    assert!(read(&mut control).is_err());
    assert!(ask(&source, Request::Move { review }).is_err());
    let (local, departures) = list_threads(&source, None, None);
    assert!(departures.is_empty());
    assert_eq!(local.threads.len(), 1);
    assert_eq!(local.threads[0].thread, parent);
    assert!(!local.threads[0].archived);
    assert_eq!(list_threads(&owner, None, None).0.threads.len(), 1);
    let db = rusqlite::Connection::open(source.database()).unwrap();
    let cached: i64 = db
        .query_row(
            "SELECT count(*) FROM meta WHERE key GLOB 'thread_route:*' OR key GLOB 'thread_rows:*'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(cached, 0);
}
