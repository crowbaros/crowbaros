mod delivery;

use super::*;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::Duration;

fn packet(stream: &mut TcpStream) -> Vec<u8> {
    let mut size = [0; 2];
    stream.read_exact(&mut size).unwrap();
    let mut data = vec![0; usize::from(u16::from_be_bytes(size)) + 2];
    data[..2].copy_from_slice(&size);
    stream.read_exact(&mut data[2..]).unwrap();
    data
}

struct Relay {
    peer: UnixStream,
    source: TcpStream,
    destination: TcpStream,
}

impl Relay {
    fn start(owner: &RunningLever, mut review: Box<ReviewThreadMove>) -> Self {
        let listener = TcpListener::bind(loopback()).unwrap();
        let endpoint = review.destination.address;
        review.destination.address = listener.local_addr().unwrap();
        let mut peer = handshake(&owner.person);
        ClientRequest::PairedThreads(Box::new(Request::Move { review }))
            .write_to(&mut peer)
            .unwrap();
        let limit = Timespec::try_from(Duration::from_secs(15)).unwrap();
        loop {
            let mut fds = [PollFd::new(&listener, PollFlags::IN), PollFd::new(&peer, PollFlags::IN)];
            assert_ne!(poll(&mut fds, Some(&limit)).unwrap(), 0, "No contact or reply");
            if fds[0].revents().contains(PollFlags::IN) {
                break;
            }
            let response = crate::common::read_frame(&mut peer).unwrap();
            assert!(response.get("reply").is_none(), "Move ended before contact: {response}");
        }
        let (mut source, _) = listener.accept().unwrap();
        let mut destination = TcpStream::connect(endpoint).unwrap();
        for socket in [&source, &destination] {
            socket.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
        }
        destination.write_all(&packet(&mut source)).unwrap();
        source.write_all(&packet(&mut destination)).unwrap();
        destination.write_all(&packet(&mut source)).unwrap();
        Self {
            peer,
            source,
            destination,
        }
    }

    fn ready(&mut self) {
        self.source.write_all(&packet(&mut self.destination)).unwrap();
    }

    fn disconnect(mut self) {
        drop(self.source);
        drop(self.destination);
        let message = read_until(&mut self.peer, |value| value.get("reply").is_some());
        assert_eq!(message["reply"], "error", "{message}");
    }
}

#[test]
fn changed_history_before_release_stays_at_home() {
    let a = TempDir::new();
    let b = TempDir::new();
    let owner = start(&a.0);
    let receiver = start(&b.0);
    let pair = pair_machines(&owner, &receiver);
    let (_sharing, to) = share(&receiver, &pair.reversed(), true);
    let id = completed(&owner, "Choose the heading");
    let review = proposed(&owner, &to, &id);
    let mut relay = Relay::start(&owner, review);
    let mut person = handshake(&owner.person);
    let (_, turn) = send(&mut person, Some(&id), "Keep the heading");
    turn_events(&mut person, &id, turn);
    relay.ready();
    assert_eq!(relay.source.read(&mut [0; 2]).unwrap(), 0);
    relay.disconnect();
    assert!(list_threads(&receiver, None, None).0.threads.is_empty());
    let (page, departures) = list_threads(&owner, None, None);
    assert!(!page.threads[0].archived);
    assert!(departures.is_empty());
}

#[test]
fn a_cut_after_retirement_and_a_missing_receipt_recover_the_same_single_owner_after_restart() {
    let a = TempDir::new();
    let b = TempDir::new();
    let mut owner = start(&a.0);
    let mut receiver = start(&b.0);
    let pair = pair_machines(&owner, &receiver);
    let (_sharing, to) = share(&receiver, &pair.reversed(), true);
    let id = completed(&owner, "Choose the heading");
    let original = proposed(&owner, &to, &id);
    let mut relay = Relay::start(&owner, original.clone());
    relay.ready();
    drop(packet(&mut relay.source));
    relay.disconnect();
    let (page, departures) = list_threads(&owner, None, None);
    assert!(page.threads[0].archived);
    assert_eq!(departures[0].received, None);
    assert!(list_threads(&receiver, None, None).0.threads.is_empty());
    let mut local = handshake(&owner.person);
    for action in [
        json!({"op":"delete","thread":id}),
        json!({"op":"archive","thread":id,"archived":false}),
    ] {
        assert_eq!(call(&mut local, action)["reply"], "error");
    }
    let mut altered = original.clone();
    altered.transfer.thread = "t-other".into();
    assert!(ask(&owner, Request::Move { review: altered }).is_err());
    owner.kill_and_wait();
    let mut owner = start(&a.0);
    let Answer::Review { review, retry: true } = ask(&owner, review_at(&to, &id)).unwrap() else {
        panic!("missing pending move")
    };
    assert_eq!(review, original);
    let mut relay = Relay::start(&owner, review);
    relay.ready();
    relay.destination.write_all(&packet(&mut relay.source)).unwrap();
    relay.destination.write_all(&packet(&mut relay.source)).unwrap();
    drop(packet(&mut relay.destination));
    relay.disconnect();
    let (imported, _) = list_threads(&receiver, None, None);
    assert_eq!(imported.threads.len(), 1);
    assert_eq!(list_threads(&owner, None, None).1[0].received, None);
    owner.kill_and_wait();
    receiver.kill_and_wait();
    let owner = start(&a.0);
    let receiver = start(&b.0);
    let (_sharing, to) = share(&receiver, &pair.reversed(), true);
    let Answer::Review { review, retry: true } = ask(&owner, review_at(&to, &id)).unwrap() else {
        panic!("missing retry")
    };
    assert_eq!(review.transfer, original.transfer);
    let target = move_to(&owner, &review);
    assert_eq!(target, imported.threads[0].thread);
    assert_eq!(list_threads(&owner, None, None).1[0].received.as_ref(), Some(&target));
    assert_eq!(list_threads(&receiver, None, None).0, imported);
    let mut person = handshake(&receiver.person);
    let deleted = call(&mut person, json!({"op":"delete","thread":target}));
    assert_ne!(deleted["reply"], "error", "{deleted}");
    assert_eq!(move_to(&owner, &review), target);
    assert!(list_threads(&receiver, None, None).0.threads.is_empty());
}

#[test]
fn revoking_the_pair_before_release_cancels_the_move_without_retiring_the_source() {
    let a = TempDir::new();
    let b = TempDir::new();
    let owner = start(&a.0);
    let receiver = start(&b.0);
    let pair = pair_machines(&owner, &receiver);
    let (_sharing, to) = share(&receiver, &pair.reversed(), true);
    let id = completed(&owner, "Choose the heading");
    let review = proposed(&owner, &to, &id);
    let mut relay = Relay::start(&owner, review.clone());
    drop(packet(&mut relay.destination));
    revoke(&owner, &pair);
    relay.disconnect();
    assert!(ask(&owner, Request::Move { review }).is_err());
    assert!(list_threads(&receiver, None, None).0.threads.is_empty());
    let (page, departures) = list_threads(&owner, None, None);
    assert_eq!(page.threads[0].thread, id);
    assert!(!page.threads[0].archived);
    assert!(departures.is_empty());
}

#[test]
fn two_reviewed_destinations_cannot_both_receive_one_conversation_even_when_the_first_move_is_interrupted() {
    let a = TempDir::new();
    let b = TempDir::new();
    let c = TempDir::new();
    let owner = start(&a.0);
    let intended = start(&b.0);
    let other = start(&c.0);
    let first = pair_machines(&owner, &intended);
    let second = pair_machines(&owner, &other);
    assert_eq!(first.peer.name, second.peer.name);
    assert_ne!(first.peer.id, second.peer.id);
    let (_one, to) = share(&intended, &first.reversed(), true);
    let (_two, elsewhere) = share(&other, &second.reversed(), true);
    let id = completed(&owner, "Choose the heading");
    let selected = proposed(&owner, &to, &id);
    let competing = proposed(&owner, &elsewhere, &id);
    assert_ne!(selected.source_revision, competing.source_revision);
    assert_eq!(selected.transfer.revision, competing.transfer.revision);
    let mut later = Relay::start(&owner, competing.clone());
    let mut earlier = Relay::start(&owner, selected.clone());
    earlier.ready();
    drop(packet(&mut earlier.source));
    earlier.disconnect();
    later.ready();
    assert_eq!(later.source.read(&mut [0; 2]).unwrap(), 0);
    later.disconnect();
    assert!(ask(&owner, review_at(&elsewhere, &id)).is_err());
    assert!(ask(&owner, Request::Move { review: competing }).is_err());
    let (page, pending) = list_threads(&owner, None, None);
    assert!(page.threads[0].archived);
    assert_eq!(pending[0].review.transfer, selected.transfer);
    assert!(pending[0].received.is_none());
    assert!(list_threads(&intended, None, None).0.threads.is_empty());
    assert!(list_threads(&other, None, None).0.threads.is_empty());
    let arrived = move_to(&owner, &selected);
    let (active, _) = list_threads(&intended, None, None);
    assert_eq!(active.threads.len(), 1);
    assert_eq!(active.threads[0].thread, arrived);
    assert!(list_threads(&other, None, None).0.threads.is_empty());
    assert_eq!(list_threads(&owner, None, None).1[0].received.as_ref(), Some(&arrived));
    let db = rusqlite::Connection::open(owner.database()).unwrap();
    let retained: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM meta WHERE key='thread_delivery:'||?1)",
            [&id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!retained);
}

#[test]
fn changing_the_selected_pair_invalidates_an_otherwise_unchanged_review() {
    let a = TempDir::new();
    let b = TempDir::new();
    let c = TempDir::new();
    let owner = start(&a.0);
    let intended = start(&b.0);
    let other = start(&c.0);
    let first = pair_machines(&owner, &intended);
    let second = pair_machines(&owner, &other);
    let (_one, to) = share(&intended, &first.reversed(), true);
    let (_two, elsewhere) = share(&other, &second.reversed(), true);
    let id = completed(&owner, "Choose the heading");
    let mut review = proposed(&owner, &to, &id);
    review.destination = elsewhere;
    review.transfer.destination = second.peer.id;
    review.transfer.pairing = second.pairing;
    let result = ask(&owner, Request::Move { review });
    let (local, departures) = list_threads(&owner, None, None);
    assert_eq!(
        (
            result.is_err(),
            local.threads[0].archived,
            departures.len(),
            list_threads(&other, None, None).0.threads.len()
        ),
        (true, false, 0, 0)
    );
    assert!(list_threads(&intended, None, None).0.threads.is_empty());
}

#[test]
fn identical_conversations_cannot_borrow_each_others_move_review() {
    let a = TempDir::new();
    let b = TempDir::new();
    let owner = start(&a.0);
    let receiver = start(&b.0);
    let pair = pair_machines(&owner, &receiver);
    let (_sharing, to) = share(&receiver, &pair.reversed(), true);
    let db = rusqlite::Connection::open(owner.database()).unwrap();
    for id in ["t-chapter", "t-notes"] {
        unrelated_thread(&owner, id);
        db.execute(
            "INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,from_person)
             VALUES(?1,1,'Pick the heading','Book','done',1,1)",
            [id],
        )
        .unwrap();
    }
    let mut selected = proposed(&owner, &to, "t-chapter");
    let other = proposed(&owner, &to, "t-notes");
    assert_eq!(selected.transfer.revision, other.transfer.revision);
    selected.transfer.thread = other.transfer.thread.clone();
    assert_eq!(selected.transfer, other.transfer);
    assert_ne!(selected.source_revision, other.source_revision);
    assert!(ask(&owner, Request::Move { review: selected }).is_err());
    let (local, pending) = list_threads(&owner, None, None);
    assert!(local.threads.iter().all(|row| !row.archived));
    assert!(pending.is_empty());
    assert!(list_threads(&receiver, None, None).0.threads.is_empty());
    let received = move_to(&owner, &other);
    assert_eq!(list_threads(&receiver, None, None).0.threads[0].thread, received);
}
