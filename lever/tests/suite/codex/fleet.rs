mod home;
mod projects;
mod tasks;
mod threads;

use super::{call, send, start};
use crate::common::{RunningLever, TempDir, handshake, read_until, resume, text_of, turn_events, wait_until};
use crowbar_protocol::lever::{
    ClientRequest, FleetAnswer, FleetCall, FleetDecision, FleetDestination, FleetPair, FleetReply, FleetReport,
    FleetRequest, FleetTicket, Reply, SecretValue, ServerMessage,
};
use serde_json::{Value, json};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;

fn loopback() -> SocketAddr {
    (Ipv4Addr::LOCALHOST, 0).into()
}

fn write(peer: &mut UnixStream, request: FleetRequest) {
    ClientRequest::Fleet(Box::new(request)).write_to(peer).unwrap();
}

fn read(peer: &mut UnixStream) -> Result<FleetReply, String> {
    loop {
        let frame: ServerMessage = crowbar_ipc::frames::read_frame(peer, 512 * 1024).unwrap();
        match frame {
            ServerMessage::Reply(Reply::Fleet(result)) => return Ok(*result),
            ServerMessage::Reply(Reply::Error { message, .. }) => return Err(message),
            ServerMessage::Reply(_) => panic!("expected a fleet reply"),
            ServerMessage::Event(_) => (),
        }
    }
}

fn request(peer: &mut UnixStream, action: FleetRequest) -> FleetReply {
    write(peer, action);
    read(peer).unwrap()
}

fn rejected(peer: &mut UnixStream, action: FleetRequest) {
    write(peer, action);
    assert!(read(peer).is_err());
}

fn list(lever: &RunningLever) -> Vec<FleetPair> {
    let mut peer = handshake(&lever.person);
    let FleetReply::List { local, pairs } = request(&mut peer, FleetRequest::List {}) else {
        panic!("expected local pairings");
    };
    assert!(pairs.iter().all(|p| Some(&p.local) == local.as_ref()));
    pairs
}

fn offer(owner: &mut UnixStream) -> (SocketAddr, SecretValue) {
    let action = FleetRequest::Offer {
        name: "Writer".into(),
        listen: loopback(),
    };
    let FleetReply::Offered {
        local,
        address,
        code,
        seconds,
    } = request(owner, action)
    else {
        panic!("expected a one-time code");
    };
    assert_eq!(local.name, "Writer");
    assert_eq!(seconds, 300);
    assert_eq!(code.as_str().len(), 43);
    assert!(address.ip().is_loopback());
    assert_ne!(address.port(), 0);
    (address, code)
}

fn join(address: SocketAddr, code: SecretValue) -> FleetRequest {
    FleetRequest::Join {
        name: "Reader".into(),
        address,
        code,
    }
}

fn review(owner: &mut UnixStream, reader: &mut UnixStream) -> (FleetPair, SecretValue) {
    let (address, code) = offer(owner);
    write(owner, FleetRequest::Wait {});
    write(reader, join(address, code.clone()));
    let FleetReply::Review { pair } = read(owner).unwrap() else {
        panic!("missing owner review")
    };
    let FleetReply::Review { pair: other } = read(reader).unwrap() else {
        panic!("missing reader review")
    };
    assert_eq!(pair.reversed(), other);
    assert_eq!(pair.peer.name, "Reader");
    assert_ne!(pair.local.id, pair.peer.id);
    (pair, code)
}

fn pair_machines(owner: &RunningLever, reader: &RunningLever) -> FleetPair {
    let mut a = handshake(&owner.person);
    let mut b = handshake(&reader.person);
    let (pair, code) = review(&mut a, &mut b);
    assert!(!list(owner).contains(&pair));
    assert!(!list(reader).contains(&pair.reversed()));
    write(&mut a, FleetRequest::Confirm { pair: pair.clone() });
    write(&mut b, FleetRequest::Confirm { pair: pair.reversed() });
    assert_eq!(read(&mut a).unwrap(), FleetReply::Paired { pair: pair.clone() });
    assert_eq!(read(&mut b).unwrap(), FleetReply::Paired { pair: pair.reversed() });
    for lever in [owner, reader] {
        let path = lever.state.join("fleet-v1.json");
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o077, 0);
        let saved = std::fs::read_to_string(path).unwrap();
        assert!(!saved.contains(code.as_str()));
        assert!(!lever.log_text().contains(code.as_str()));
    }
    pair
}

fn revoke(lever: &RunningLever, pair: &FleetPair) {
    let mut person = handshake(&lever.person);
    let action = FleetRequest::Revoke {
        pair: pair.clone(),
        abandon_moves: Vec::new(),
    };
    assert_eq!(request(&mut person, action), FleetReply::Revoked { pair: pair.clone() });
    assert!(!list(lever).contains(pair));
}

fn route(owner: &RunningLever, pair: &FleetPair, thread: &str) -> (UnixStream, FleetDestination) {
    let mut person = handshake(&owner.person);
    let action = FleetRequest::Route {
        pair: pair.clone(),
        thread: thread.into(),
        listen: loopback(),
    };
    let FleetReply::Routing {
        pair: bound,
        thread: routed,
        address,
    } = request(&mut person, action)
    else {
        panic!("expected a route");
    };
    assert_eq!(bound, *pair);
    assert_eq!(routed, thread);
    assert!(address.ip().is_loopback());
    write(&mut person, FleetRequest::Wait {});
    (
        person,
        FleetDestination {
            pair: pair.reversed(),
            address,
        },
    )
}

fn contact(destination: &FleetDestination, operation: FleetCall) -> FleetRequest {
    FleetRequest::Contact {
        destination: destination.clone(),
        operation,
    }
}

fn report(lever: &RunningLever, selected: &FleetDestination, operation: FleetCall) -> FleetReport {
    let mut person = handshake(&lever.person);
    let FleetReply::Received { destination, response } = request(&mut person, contact(selected, operation)) else {
        panic!("expected the selected peer's response");
    };
    assert_eq!(destination, *selected);
    response
}

fn pending(reader: &RunningLever, destination: &FleetDestination) -> FleetDecision {
    let FleetReport::Question(decision) = report(reader, destination, FleetCall::Pending {}) else {
        panic!("a question should be waiting");
    };
    assert!(decision.ticket.comes_from(&destination.pair));
    *decision
}

fn answer(ticket: &FleetTicket) -> FleetCall {
    FleetCall::Answer {
        ticket: ticket.clone(),
        answer: FleetAnswer::Reply {
            answers: vec!["Latest".into(), "Recovery".into()],
        },
    }
}

fn waiting(peer: &mut UnixStream) -> Value {
    let event = read_until(peer, |v| v["event"] == "request" || v["event"] == "failed");
    assert_eq!(event["state"], "waiting", "{event}");
    event
}

fn unrelated_thread(lever: &RunningLever, id: &str) {
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.execute(
        "INSERT INTO threads (id,harness_name,mode,title,cwd,harness_instance,created_at,updated_at)
         VALUES (?1,'Fixture','ask-first','Unrelated local thread','/tmp','fixture',1,1)",
        [id],
    )
    .unwrap();
}

#[test]
fn the_fleet_guide_shows_the_first_person_socket_exchange() {
    let directory = TempDir::new();
    let lever = start(&directory.0);
    let mut person = handshake(&lever.person);
    let mut examples = include_str!("../../../fleet.md")
        .split("```json\n")
        .skip(1)
        .map(|block| serde_json::from_str::<Value>(block.split_once("```").unwrap().0).unwrap());
    let first = examples.next().unwrap();
    assert_eq!(
        first,
        serde_json::to_value(ClientRequest::Fleet(Box::new(FleetRequest::List {}))).unwrap()
    );
    assert_eq!(call(&mut person, first), examples.next().unwrap());
}

#[test]
fn displayless_question_is_answered_once_at_its_verified_origin_after_reconnect() {
    let a = TempDir::new();
    let b = TempDir::new();
    let owner = start(&a.0);
    let mut reader = start(&b.0);
    let pair = pair_machines(&owner, &reader);
    assert_eq!(list(&owner), std::slice::from_ref(&pair));
    reader.kill_and_wait();
    let reader = start(&b.0);
    assert_eq!(list(&reader), [pair.reversed()]);

    let mut local = handshake(&owner.person);
    let (thread, turn) = send(&mut local, None, "Review questions");
    let asked = waiting(&mut local);
    assert_eq!(asked["kind"], "question");
    unrelated_thread(&reader, &thread);
    let mut here = handshake(&reader.person);
    let unrelated = resume(&mut here, &thread);
    assert_eq!(unrelated["thread"], thread);
    assert_eq!(unrelated["turns"], json!([]));

    let (mut control, destination) = route(&owner, &pair, &thread);
    assert_eq!(
        report(&reader, &destination, FleetCall::Verify {}),
        FleetReport::Verified {}
    );
    let decision = pending(&reader, &destination);
    let ticket = &decision.ticket;
    assert_eq!(ticket.thread, thread);
    assert_eq!(ticket.turn, turn);
    assert_eq!(asked["request"], ticket.request);
    assert_eq!(ticket.origin, pair.local.id);
    assert_eq!(ticket.destination, pair.peer.id);
    assert_eq!(decision.questions.len(), 2);
    assert_eq!(decision.questions[0].choices[1].label, "Latest");
    let wire = serde_json::to_string(&decision).unwrap();
    for private in ["One detail.", "Review questions", "/tmp", "fixture", "choice-2"] {
        assert!(!wire.contains(private));
    }
    drop(TcpStream::connect(destination.address).unwrap());
    assert_eq!(pending(&reader, &destination), decision);
    let mut stale = ticket.clone();
    stale.turn += 1;
    assert_eq!(report(&reader, &destination, answer(&stale)), FleetReport::Stale {});
    let partial = FleetCall::Answer {
        ticket: ticket.clone(),
        answer: FleetAnswer::Reply {
            answers: vec!["Latest".into()],
        },
    };
    assert_eq!(report(&reader, &destination, partial), FleetReport::Invalid {});
    let hidden_choice = FleetCall::Answer {
        ticket: ticket.clone(),
        answer: FleetAnswer::Reply {
            answers: vec!["choice-1".into(), "Recovery".into()],
        },
    };
    assert_eq!(report(&reader, &destination, hidden_choice), FleetReport::Invalid {});
    assert_eq!(pending(&reader, &destination), decision);
    assert_eq!(
        report(&reader, &destination, answer(ticket)),
        FleetReport::Answered { ticket: ticket.clone() }
    );
    assert_eq!(report(&reader, &destination, answer(ticket)), FleetReport::Stale {});
    let events = turn_events(&mut local, &thread, turn);
    assert_eq!(text_of(&events), "\n\nReviewed.");
    let saved = resume(&mut local, &thread);
    let requests = saved["turns"][0]["requests"].as_array().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["state"], "answered");
    assert_eq!(requests[0]["questions"][1]["answer"], "Recovery");
    assert_eq!(
        report(&reader, &destination, FleetCall::Pending {}),
        FleetReport::Idle {}
    );
    assert_eq!(resume(&mut here, &thread)["turns"], unrelated["turns"]);

    let (_, command_turn) = send(&mut local, Some(&thread), "run");
    let approval = waiting(&mut local);
    assert!(approval["act"].is_string());
    assert_eq!(
        report(&reader, &destination, FleetCall::Pending {}),
        FleetReport::LocalOnly {}
    );
    let mut forged = ticket.clone();
    forged.request = approval["request"].as_str().unwrap().into();
    forged.turn = command_turn;
    assert_eq!(report(&reader, &destination, answer(&forged)), FleetReport::Stale {});
    let decline = json!({"op":"answer","thread":thread,"request":approval["request"],"answer":"no"});
    assert_eq!(call(&mut local, decline)["reply"], "ok");
    assert_eq!(text_of(&turn_events(&mut local, &thread, command_turn)), "decline");

    let (_, last) = send(&mut local, Some(&thread), "Review questions");
    let outstanding = waiting(&mut local);
    let old = pending(&reader, &destination);
    assert_eq!(outstanding["request"], old.ticket.request);
    revoke(&owner, &pair);
    assert!(read(&mut control).is_err());
    rejected(&mut here, contact(&destination, answer(&old.ticket)));
    revoke(&reader, &pair.reversed());
    rejected(&mut here, contact(&destination, FleetCall::Verify {}));
    let again = pair_machines(&owner, &reader);
    assert_eq!(again.local, pair.local);
    assert_eq!(again.peer, pair.peer);
    assert_ne!(again.pairing, pair.pairing);
    let (_control, renewed) = route(&owner, &again, &thread);
    let current = pending(&reader, &renewed);
    assert_eq!(current.ticket.request, old.ticket.request);
    rejected(&mut here, contact(&renewed, answer(&old.ticket)));
    let skip = FleetCall::Answer {
        ticket: current.ticket.clone(),
        answer: FleetAnswer::Decline {},
    };
    assert_eq!(
        report(&reader, &renewed, skip),
        FleetReport::Answered { ticket: current.ticket }
    );
    assert_eq!(text_of(&turn_events(&mut local, &thread, last)), "\n\nSkipped.");
    assert_eq!(resume(&mut here, &thread)["turns"], unrelated["turns"]);
}

#[test]
fn pairing_needs_a_fresh_code_and_the_same_two_confirmations_on_the_original_connections() {
    let a = TempDir::new();
    let b = TempDir::new();
    let owner = start(&a.0);
    let reader = start(&b.0);
    let mut here = handshake(&owner.person);
    let mut there = handshake(&reader.person);
    let (closed, cancelled) = offer(&mut here);
    write(&mut there, join(closed, SecretValue::new("short")));
    assert!(read(&mut there).unwrap_err().contains("while the offer is open"));
    assert_eq!(request(&mut here, FleetRequest::Cancel {}), FleetReply::Cancelled {});
    rejected(&mut there, join(closed, cancelled));
    let (pair, old_code) = review(&mut here, &mut there);
    let mut wrong_connection = handshake(&owner.person);
    rejected(&mut wrong_connection, FleetRequest::Confirm { pair: pair.clone() });
    write(&mut there, FleetRequest::Confirm { pair: pair.reversed() });
    assert_eq!(request(&mut here, FleetRequest::Cancel {}), FleetReply::Cancelled {});
    assert!(read(&mut there).is_err());
    let (address, fresh) = offer(&mut here);
    assert_ne!(fresh, old_code);
    write(&mut here, FleetRequest::Wait {});
    rejected(&mut there, join(address, old_code));
    assert!(read(&mut here).is_err());
    rejected(&mut there, join(address, fresh));
    let (new, _) = review(&mut here, &mut there);
    assert_ne!(new.pairing, pair.pairing);
    write(&mut there, FleetRequest::Confirm { pair: new.reversed() });
    rejected(&mut here, FleetRequest::Confirm { pair });
    assert!(read(&mut there).is_err());
    assert!(list(&owner).is_empty());
    assert!(list(&reader).is_empty());
}

#[test]
fn a_different_machine_with_the_same_name_cannot_replace_a_selected_destination() {
    let a = TempDir::new();
    let b = TempDir::new();
    let c = TempDir::new();
    let owner = start(&a.0);
    let reader = start(&b.0);
    let other = start(&c.0);
    let first = pair_machines(&owner, &reader);
    let second = pair_machines(&other, &reader);
    assert_eq!(first.local.name, second.local.name);
    assert_ne!(first.local.id, second.local.id);
    let mut local = handshake(&other.person);
    let (thread, _) = send(&mut local, None, "Review questions");
    waiting(&mut local);
    let (_control, right) = route(&other, &second, &thread);
    let wrong = FleetDestination {
        pair: first.reversed(),
        address: right.address,
    };
    rejected(&mut handshake(&reader.person), contact(&wrong, FleetCall::Pending {}));
    assert_eq!(pending(&reader, &right).ticket.origin, second.local.id);
}

#[test]
fn verifying_an_empty_destination_gives_the_peer_no_thread_or_work() {
    let a = TempDir::new();
    let b = TempDir::new();
    let owner = start(&a.0);
    let reader = start(&b.0);
    let pair = pair_machines(&owner, &reader);
    let mut control = handshake(&owner.person);
    let action = FleetRequest::Listen {
        pair: pair.clone(),
        listen: loopback(),
    };
    let FleetReply::Listening { pair: local, address } = request(&mut control, action) else {
        panic!("expected an address for verification");
    };
    assert_eq!(local, pair);
    write(&mut control, FleetRequest::Wait {});
    let destination = FleetDestination {
        pair: pair.reversed(),
        address,
    };
    assert_eq!(
        report(&reader, &destination, FleetCall::Verify {}),
        FleetReport::Verified {}
    );
    assert_eq!(
        report(&reader, &destination, FleetCall::Pending {}),
        FleetReport::VerificationOnly {}
    );
    for lever in [&owner, &reader] {
        let db = rusqlite::Connection::open(lever.database()).unwrap();
        let count: i64 = db
            .query_row("SELECT count(*) FROM threads", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
    revoke(&owner, &pair);
    assert!(read(&mut control).is_err());
    rejected(
        &mut handshake(&reader.person),
        contact(&destination, FleetCall::Verify {}),
    );
}

#[test]
fn a_ticket_stays_on_its_own_route_until_closure_an_answer_or_stop() {
    let a = TempDir::new();
    let b = TempDir::new();
    let owner = start(&a.0);
    let reader = start(&b.0);
    let pair = pair_machines(&owner, &reader);
    let mut local = handshake(&owner.person);
    let (thread, turn) = send(&mut local, None, "Review questions");
    let asked = waiting(&mut local);
    let (control, first) = route(&owner, &pair, &thread);
    let earlier = pending(&reader, &first);
    let (_control, second) = route(&owner, &pair, &thread);
    let current = pending(&reader, &second);
    assert_ne!(earlier.ticket.route, current.ticket.route);
    assert_eq!(report(&reader, &second, answer(&earlier.ticket)), FleetReport::Stale {});
    assert_eq!(pending(&reader, &first).ticket, earlier.ticket);
    drop(control);
    wait_until("the first route closes with its terminal", || {
        let mut person = handshake(&reader.person);
        write(&mut person, contact(&first, FleetCall::Verify {}));
        read(&mut person).is_err()
    });
    assert_eq!(report(&reader, &second, answer(&earlier.ticket)), FleetReport::Stale {});
    let decline = json!({"op":"answer","thread":thread,"request":asked["request"],"answer":"no"});
    assert_eq!(call(&mut local, decline)["reply"], "ok");
    assert_eq!(text_of(&turn_events(&mut local, &thread, turn)), "\n\nSkipped.");
    assert_eq!(report(&reader, &second, answer(&current.ticket)), FleetReport::Stale {});

    let (_, turn) = send(&mut local, Some(&thread), "Review questions");
    waiting(&mut local);
    let latest = pending(&reader, &second);
    assert_eq!(latest.ticket.turn, turn);
    let stop = json!({"op":"stop","thread":thread,"turn":turn});
    assert_eq!(call(&mut local, stop)["reply"], "ok");
    assert_eq!(report(&reader, &second, answer(&latest.ticket)), FleetReport::Stale {});
}
