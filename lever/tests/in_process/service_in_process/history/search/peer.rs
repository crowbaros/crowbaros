use super::*;
use crowbar_ipc::frames;
use crowbar_lever::channel::{Channel, Peer};
use std::io::Write;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;

struct Surface {
    peer: Peer,
    client: UnixStream,
}

impl Surface {
    fn connect(svc: &mut Service, log: &mut Log) -> Self {
        Self::connect_as(3, svc, log)
    }

    fn connect_as(id: u64, svc: &mut Service, log: &mut Log) -> Self {
        let (server, client) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        client.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let channel = Channel {
            peer: "surface",
            whose: "surface",
            uid: crowbar_ipc::current_euid(),
            is_person: false,
            is_tool: false,
        };
        let mut surface = Self {
            peer: Peer::new(id, server, channel),
            client,
        };
        let hello = json!({"version":frames::VERSION_1});
        surface.send(svc, log, [hello.clone()]);
        assert_eq!(surface.read(), hello);
        surface
    }

    fn send(&mut self, svc: &mut Service, log: &mut Log, requests: impl IntoIterator<Item = Value>) {
        assert!(self.peer.wants_read());
        let frames = requests
            .into_iter()
            .flat_map(|r| frames::encode_frame(&r))
            .collect::<Vec<_>>();
        assert!(frames.len() < 8192);
        self.client.write_all(&frames).unwrap();
        assert!(self.peer.on_readable(svc, log).0);
        while self.peer.is_held() {
            self.peer.dispatch(svc, log);
            assert!(self.peer.on_writable());
        }
    }

    fn read(&mut self) -> Value {
        frames::read_frame(&mut self.client, frames::DEFAULT_MAX_FRAME).unwrap()
    }

    fn finish(&mut self, svc: &mut Service, log: &mut Log) -> bool {
        assert!(self.peer.wants_read());
        self.client.shutdown(Shutdown::Write).unwrap();
        self.peer.on_readable(svc, log).0
    }

    fn dispatch_ready(&mut self, svc: &mut Service, log: &mut Log) {
        if self.peer.is_held() {
            self.peer.dispatch(svc, log);
        }
        assert!(self.peer.on_writable());
    }

    fn collect(&mut self, svc: &mut Service, log: &mut Log) {
        for reply in svc.frames_on_wake(log).replies {
            assert_eq!(reply.peer_id, self.peer.id());
            self.peer.deliver_reply(&reply.message, reply.subscribe);
        }
        for reply in svc.search_replies(std::slice::from_mut(&mut self.peer), log) {
            assert_eq!(reply.peer_id, self.peer.id());
            self.peer.deliver_reply(&reply.message, reply.subscribe);
        }
        self.dispatch_ready(svc, log);
    }

    fn hold_for_models(&mut self, svc: &mut Service, log: &mut Log) {
        self.send(svc, log, [json!({"op":"models"})]);
        assert!(!self.peer.wants_read());
        self.collect(svc, log);
        assert!(!self.peer.wants_write() && !self.peer.is_held());
        assert_ne!(svc.poll_timeout_ms(), 0);
    }

    fn release_models(&mut self, svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log) {
        let key = svc
            .harness_poll_fds()
            .into_iter()
            .find(|f| f.key.probe_instance_id().is_some())
            .unwrap()
            .key;
        handle.push_events([
            HarnessEvent::Initialized,
            HarnessEvent::ModelsProbed {
                cwd: common::home_dir(),
                result: Ok(one_model_catalog("reader")),
            },
        ]);
        let replies = svc.frames_on_harness_readable_for(&key, log).replies;
        assert_eq!(replies.len(), 1);
        for reply in replies {
            assert_eq!(reply.peer_id, self.peer.id());
            self.peer.deliver_reply(&reply.message, reply.subscribe);
        }
        self.dispatch_ready(svc, log);
        assert_eq!(self.read()["reply"], "models");
    }

    fn drain_search(&mut self, svc: &mut Service, log: &mut Log, idle: &[RawFd]) -> Value {
        for _ in 0..4 {
            self.collect(svc, log);
            if svc.wait_poll_fds() == idle {
                return self.read();
            }
            wait_for_scan(svc, idle);
        }
        panic!("the scan kept waking after its last page")
    }

    fn deliver_last_search(&mut self, svc: &mut Service, log: &mut Log) -> Value {
        assert!(svc.frames_on_wake(log).replies.is_empty());
        let replies = svc.search_replies(std::slice::from_mut(&mut self.peer), log);
        let [reply] = replies.as_slice() else {
            panic!("expected one search reply")
        };
        assert_eq!(reply.peer_id, self.peer.id());
        self.peer.deliver_reply(&reply.message, reply.subscribe.clone());
        if self.peer.is_held() {
            self.peer.dispatch(svc, log);
        }
        assert!(!self.peer.on_writable());
        assert!(self.peer.is_done());
        self.read()
    }
}

#[test]
fn cancelling_a_scan_on_the_same_peer_does_not_keep_half_closed_input_alive() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    fixture(&Connection::open(path).unwrap());
    let mut surface = Surface::connect(&mut svc, &mut log);
    let idle = svc.wait_poll_fds();
    surface.send(
        &mut svc,
        &mut log,
        [json!({"op":"search-history","request":1,"text":"page"})],
    );
    wait_for_scan(&svc, &idle);
    surface.send(
        &mut svc,
        &mut log,
        [
            json!({"op":"search-history","request":2,"text":""}),
            json!({"op":"status"}),
        ],
    );
    assert_eq!(
        surface.read(),
        json!({"reply":"history-results","request":2,"page":{"matches":[],"next":null}})
    );
    assert_eq!(surface.read()["reply"], "status");
    assert!(!surface.finish(&mut svc, &mut log));
    assert!(svc.frames_on_wake(&mut log).replies.is_empty());
    assert!(
        svc.search_replies(std::slice::from_mut(&mut surface.peer), &mut log)
            .is_empty()
    );
    assert_eq!(svc.wait_poll_fds(), idle);
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn a_refused_search_does_not_cancel_the_reply_a_half_closed_peer_is_owed() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    fixture(&Connection::open(path).unwrap());
    let mut surface = Surface::connect(&mut svc, &mut log);
    let idle = svc.wait_poll_fds();
    surface.send(
        &mut svc,
        &mut log,
        [
            json!({"op":"search-history","request":1,"text":"rests"}),
            json!({"op":"search-history","request":2,"text":"a".repeat(513)}),
        ],
    );
    assert!(surface.peer.wants_read());
    assert_eq!(surface.read()["reply"], "error");
    assert!(surface.finish(&mut svc, &mut log));
    wait_for_scan(&svc, &idle);
    let reply = surface.deliver_last_search(&mut svc, &mut log);
    assert_eq!(reply["request"], 1);
    assert_eq!(reply["page"]["matches"][0]["link"]["thread"], "t-book");
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn repeated_searches_share_one_worker_and_leave_requests_and_stop_available() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    fixture(&Connection::open(path).unwrap());
    let tid = svc
        .handle_request(1, true, false, &json!({"op":"send","text":"work"}), &mut log)
        .reply
        .unwrap()["thread"]
        .as_str()
        .unwrap()
        .to_owned();
    drive_init_and_session(&mut svc, &handle, &mut log, &tid, "test-session", "ask-first");
    handle.push_event(HarnessEvent::PermissionRequested {
        thread_id: tid.clone(),
        harness_subagent_id: None,
        subagent_title: None,
        handle: 42,
        harness_call_id: "call-perm".into(),
        kind: Some("command".into()),
        title: "Run tests".into(),
        detail: None,
        path: None,
        answers: vec![("once".into(), "Allow once".into())],
        questions: Vec::new(),
    });
    let events = svc.on_harness_readable(&mut log);
    let request = &events
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "request")
        .unwrap()
        .message["request"];
    let mut surface = Surface::connect(&mut svc, &mut log);
    let idle = svc.wait_poll_fds();
    surface.send(
        &mut svc,
        &mut log,
        [json!({"op":"search-history","request":0,"text":"Page"})],
    );
    wait_for_scan(&svc, &idle);
    let queries = (1..=40).map(|n| json!({"op":"search-history","request":n,"text":"heron"}));
    surface.send(
        &mut svc,
        &mut log,
        queries.chain([
            json!({"op":"status"}),
            json!({"op":"open-request","link":{"thread":tid,"turn":1,"request":request,"share":false}}),
            json!({"op":"answer","thread":tid,"request":request,"answer":"once"}),
            json!({"op":"stop-all"}),
        ]),
    );
    assert_eq!(svc.wait_poll_fds().len(), idle.len() + 1);
    assert!(surface.peer.is_subscribed(&tid));
    assert_eq!(surface.read()["reply"], "status");
    assert_eq!(surface.read()["reply"], "request-source");
    assert_eq!(surface.read()["reply"], "ok");
    assert_eq!(surface.read(), json!({"reply":"ok","stopped":[tid]}));
    let calls = handle.take_calls();
    assert!(
        calls
            .iter()
            .any(|c| matches!(c, RecordedCall::AnswerPermission { handle: 42, .. }))
    );
    assert!(calls.iter().any(|c| matches!(c, RecordedCall::CancelSession { .. })));
    assert!(surface.finish(&mut svc, &mut log));
    assert!(svc.frames_on_wake(&mut log).replies.is_empty());
    assert!(
        svc.search_replies(std::slice::from_mut(&mut surface.peer), &mut log)
            .is_empty()
    );
    wait_for_scan(&svc, &idle);
    let reply = surface.deliver_last_search(&mut svc, &mut log);
    assert_eq!(reply["reply"], "history-results");
    assert_eq!(reply["request"], 40);
    assert_eq!(reply["page"]["matches"].as_array().unwrap().len(), 4);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockedBy {
    Models,
    Buffer,
}

fn held_page(count: i64, older: bool, blocked_by: BlockedBy) {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let db = Connection::open(path).unwrap();
    fixture(&db);
    if older {
        db.execute("UPDATE turns SET answer='Otters' WHERE thread_id='t-side'", [])
            .unwrap();
    }
    db.execute(
        "WITH RECURSIVE n(i) AS (VALUES(2) UNION ALL SELECT i+1 FROM n WHERE i<=?1)
         INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,ended_at)
         SELECT 't-route',i,'Read','Otters','done',i,i FROM n;",
        [count],
    )
    .unwrap();
    let idle = svc.wait_poll_fds();
    let mut surface = Surface::connect(&mut svc, &mut log);
    surface.send(
        &mut svc,
        &mut log,
        [json!({"op":"search-history","request":1,"text":"otters"})],
    );
    wait_for_scan(&svc, &idle);
    if blocked_by == BlockedBy::Models {
        surface.hold_for_models(&mut svc, &mut log);
    } else {
        assert!(
            surface
                .peer
                .queue_event(&json!({"event":"text","text":"x".repeat(2*1024*1024)}), 1)
        );
        assert!(!surface.peer.wants_read());
        surface.collect(&mut svc, &mut log);
    }
    assert_eq!(svc.wait_poll_fds(), idle);
    assert!(!surface.peer.is_held());
    assert_ne!(svc.poll_timeout_ms(), 0);
    let archived = svc.handle_request(
        7,
        true,
        false,
        &json!({"op":"archive","thread":"t-route","archived":true}),
        &mut log,
    );
    assert_eq!(archived.reply.unwrap()["reply"], "archived");
    if blocked_by == BlockedBy::Models {
        surface.release_models(&mut svc, &handle, &mut log);
    } else {
        let mut client = surface.client.try_clone().unwrap();
        let reader =
            std::thread::spawn(move || frames::read_frame::<Value>(&mut client, frames::DEFAULT_MAX_FRAME).unwrap());
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while surface.peer.wants_write() {
            assert!(std::time::Instant::now() < deadline);
            assert!(surface.peer.on_writable());
            std::thread::yield_now();
        }
        assert_eq!(reader.join().unwrap()["seq"], 1);
        surface.dispatch_ready(&mut svc, &mut log);
    }
    let reply = surface.drain_search(&mut svc, &mut log, &idle);
    assert_eq!(reply["reply"], "history-results");
    assert_eq!(reply["request"], 1);
    let page = &reply["page"];
    let hits = page["matches"].as_array().unwrap();
    assert_eq!(hits.len(), usize::from(older));
    if older {
        assert_eq!(hits[0]["link"]["thread"], "t-side");
    }
    assert!(page["next"].is_null());
    assert!(surface.peer.wants_read());
    assert_eq!(handle.spawns(), usize::from(blocked_by == BlockedBy::Models));
}

#[test]
fn a_scan_held_behind_a_model_query_rechecks_access_on_release() {
    for (count, older) in [(1, true), (76, true), (76, false)] {
        held_page(count, older, BlockedBy::Models);
    }
}

#[test]
fn a_scan_held_behind_a_full_buffer_rechecks_access_on_release() {
    for older in [true, false] {
        held_page(76, older, BlockedBy::Buffer);
    }
}

#[test]
fn a_cancellation_or_replacement_buffered_after_models_supersedes_a_held_search() {
    for text in ["", "rests"] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
        fixture(&Connection::open(path).unwrap());
        let idle = svc.wait_poll_fds();
        let mut surface = Surface::connect(&mut svc, &mut log);
        surface.send(
            &mut svc,
            &mut log,
            [json!({"op":"search-history","request":1,"text":"Page"})],
        );
        wait_for_scan(&svc, &idle);
        surface.send(
            &mut svc,
            &mut log,
            [
                json!({"op":"models"}),
                json!({"op":"search-history","request":2,"text":text}),
            ],
        );
        surface.collect(&mut svc, &mut log);
        assert_eq!(svc.wait_poll_fds(), idle);
        surface.release_models(&mut svc, &handle, &mut log);
        let reply = surface.drain_search(&mut svc, &mut log, &idle);
        assert_eq!(reply["request"], 2);
        assert_eq!(
            reply["page"]["matches"].as_array().unwrap().len(),
            usize::from(!text.is_empty())
        );
        assert!(surface.peer.wants_read());
    }
}

#[test]
fn an_abandoned_peer_frees_a_paused_reader_even_when_every_search_slot_is_full() {
    let dir = TempDir::new();
    let (mut svc, _, mut log, path) = build_service(&dir, full_capabilities(), None);
    let db = Connection::open(path).unwrap();
    fixture(&db);
    let idle = svc.wait_poll_fds();
    let scan = |id| json!({"op":"search-history","request":id,"text":"Page"});
    let mut held = Vec::new();
    for id in 1..=4 {
        let mut surface = Surface::connect_as(id, &mut svc, &mut log);
        surface.send(&mut svc, &mut log, [scan(id)]);
        wait_for_scan(&svc, &idle);
        surface.hold_for_models(&mut svc, &mut log);
        assert_eq!(svc.wait_poll_fds(), idle);
        held.push(surface);
    }
    let mut other = Surface::connect_as(5, &mut svc, &mut log);
    other.send(&mut svc, &mut log, [scan(5)]);
    assert_eq!(svc.wait_poll_fds(), idle);
    let unavailable = other.read();
    assert_eq!(unavailable["request"], 5);
    assert!(unavailable["page"].is_null());
    let abandoned = held.pop().unwrap();
    drop(abandoned.client);
    let mut fds = [libc::pollfd {
        fd: abandoned.peer.fd(),
        events: 0,
        revents: 0,
    }];
    assert_eq!(crowbar_lever::sys::poll(&mut fds, 3000).unwrap(), 1);
    assert_ne!(fds[0].revents & libc::POLLHUP, 0);
    assert!(!abandoned.peer.wants_read());
    svc.on_peer_gone(abandoned.peer.id());
    drop(abandoned.peer);
    other.send(&mut svc, &mut log, [scan(6)]);
    wait_for_scan(&svc, &idle);
    let page = other.drain_search(&mut svc, &mut log, &idle);
    assert_eq!(page["request"], 6);
    assert_eq!(page["page"]["matches"].as_array().unwrap().len(), 32);
    for abandoned in held {
        svc.on_peer_gone(abandoned.peer.id());
    }
    assert_eq!(svc.wait_poll_fds(), idle);
    db.execute(
        "UPDATE turns SET answer='Revised' WHERE thread_id='t-book' AND turn_number=2",
        [],
    )
    .unwrap();
    let busy: i64 = db
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))
        .unwrap();
    assert_eq!(busy, 0);
}
