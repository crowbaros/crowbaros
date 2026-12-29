use super::*;

fn surface(id: u64) -> (Peer, UnixStream, FakeDispatcher) {
    let (mut peer, client, dispatcher) = versioned_peer(id);
    peer.channel = Channel {
        peer: "surface",
        whose: "surface",
        is_person: false,
        ..test_channel()
    };
    client.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    (peer, client, dispatcher)
}

fn search(request: u64) -> Value {
    json!({"op":"search-history","text":"heron","request":request})
}

fn results(request: u64) -> ReplyFrame {
    wire::Reply::HistoryResults {
        request,
        page: Some(wire::HistoryPage::default()),
    }
    .into()
}

#[test]
fn a_search_reply_never_releases_an_unrelated_deferred_request() {
    for (search_first, is_person) in [(false, false), (false, true), (true, false), (true, true)] {
        let (mut peer, mut client, mut dispatcher) = surface(30);
        peer.channel.is_person = is_person;
        let (mut log, dir) = test_log("deferred-search");
        let requests = [search(1), search(2), json!({"op":"models"}), json!({"op":"status"})];
        let batch: Vec<_> = requests.iter().flat_map(frames::encode_frame).collect();
        client.write_all(&batch).unwrap();
        assert!(peer.on_readable(&mut dispatcher, &mut log).0);
        assert_eq!(dispatcher.seen, requests[..3]);
        peer.deliver_reply(&results(1), None);
        assert!(!peer.wants_write());
        if search_first {
            assert!(!peer.ready_for_search());
            peer.deliver_reply(&results(2), None);
            assert!(!peer.wants_write());
        }
        assert!(!peer.wants_read() && !peer.is_held());
        peer.dispatch(&mut dispatcher, &mut log);
        assert_eq!(dispatcher.seen, requests[..3]);
        let ordinary = wire::Reply::List { threads: vec![] }.into();
        peer.deliver_reply(&ordinary, Some("t-1".into()));
        assert!(peer.is_held() && peer.is_subscribed("t-1"));
        assert!(!peer.ready_for_search());
        peer.dispatch(&mut dispatcher, &mut log);
        assert_eq!(dispatcher.seen, requests);
        assert!(peer.ready_for_search());
        peer.deliver_reply(&results(1), None);
        assert!(peer.ready_for_search());
        peer.deliver_reply(&results(2), None);
        assert!(!peer.ready_for_search());
        assert!(peer.on_writable());
        let mut replies = (0..3)
            .map(|_| frames::read_frame::<Value>(&mut client, SURFACE_MAX_FRAME).unwrap())
            .collect::<Vec<_>>();
        let at = replies
            .iter()
            .position(|reply| reply["reply"] == "history-results")
            .unwrap();
        assert_eq!(replies.remove(at), json!(results(2)));
        assert_eq!(replies, [json!(ordinary), json!({"reply":"ok"})]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_completed_search_waits_for_room_behind_a_full_reply_buffer() {
    let (mut peer, mut client, mut dispatcher) = surface(31);
    let (mut log, dir) = test_log("search-backpressure");
    client.write_all(&frames::encode_frame(&search(1))).unwrap();
    assert!(peer.on_readable(&mut dispatcher, &mut log).0);
    let big = json!({"reply":"ok","pad":"x".repeat(WAITING_MARK)});
    let length = peer.queue(&big).unwrap();
    assert!(!peer.ready_for_search());
    assert_eq!(peer.write_buf.len(), length);
    assert!(!peer.wants_read() && !peer.is_held());
    let reader = std::thread::spawn(move || {
        let first = frames::read_frame::<Value>(&mut client, SURFACE_MAX_FRAME).unwrap();
        assert_eq!(first, big);
        let second = frames::read_frame::<Value>(&mut client, SURFACE_MAX_FRAME).unwrap();
        assert_eq!(second, json!(results(1)));
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    while peer.wants_write() || peer.is_held() {
        assert!(Instant::now() < deadline);
        if peer.is_held() {
            peer.dispatch(&mut dispatcher, &mut log);
            assert!(peer.ready_for_search());
            peer.deliver_reply(&results(1), None);
        }
        assert!(peer.on_writable());
        std::thread::yield_now();
    }
    assert!(peer.wants_read());
    reader.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
