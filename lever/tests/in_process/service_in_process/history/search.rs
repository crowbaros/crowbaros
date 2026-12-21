use super::*;
use crowbar_ipc::frames;
use crowbar_lever::channel::{Channel, Peer};
use std::io::Write;
use std::net::Shutdown;
use std::os::fd::RawFd;
use std::os::unix::net::UnixStream;

fn fixture(db: &Connection) {
    db.execute_batch(
        "INSERT INTO projects(id,name) VALUES('p-books','Books'),('p-routes','Routes');
         INSERT INTO threads(id,project_id,project_state,title,cwd,created_at,updated_at,needs_history,harness_instance,harness_session_id)
         VALUES('t-book','p-books','chosen','Manuscript','/books',1,1,1,'fake','import'),
               ('t-route','p-routes','matched','Route','/routes',2,2,0,NULL,NULL),
               ('t-side','p-books','chosen','On the side','/books',3,3,0,NULL,NULL),
               ('t-free',NULL,'chosen','Other','/',4,4,0,NULL,NULL);
         INSERT INTO thread_sides(child,parent,parent_turn,instance,model,effort,cwd,folder_id,access)
         VALUES ('t-side','t-book',1,'fake','sample','low','/books','id','ask-first');
         WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<160)
         INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,ended_at)
         SELECT 't-book',i,'Page '||i,CASE i WHEN 2 THEN 'İ · The BLUE heron rests by the water.' ELSE 'Page complete' END,'done',i,i FROM n;
         INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,ended_at)
         VALUES ('t-route',1,'Where is the blue heron?','By the water.','done',1,1),
                ('t-free',1,'No project','Find the heron.','done',1,1),
                ('t-side',1,'A question','Nothing else.','done',1,1);
         INSERT INTO steers(thread_id,turn_number,text,at,created_at)
         VALUES ('t-side',1,'Keep the first line',0,1),('t-side',1,'Use Blue heron',0,1);",
    ).unwrap();
}

fn search(svc: &mut Service, log: &mut Log, request: Value) -> Value {
    let outcome = svc.handle_request(3, false, false, &request, log);
    assert!(
        outcome.reply.is_none() && outcome.subscribe.is_none(),
        "{:?}",
        outcome.reply
    );
    let reply = project_reply(svc, log, 3);
    assert_eq!(reply["reply"], "history-results");
    assert_eq!(reply["request"], request["request"]);
    reply["page"].clone()
}

#[test]
fn generated_prompts_are_hidden_but_their_replies_are_searchable() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let db = Connection::open(path).unwrap();
    fixture(&db);
    for origin in ["wait", "harness", "task-result"] {
        let lookup = |text: &str| json!({"op":"search-history","request":1,"text":text});
        db.execute(
            "UPDATE turns SET origin=NULL, message='Call end_wait' WHERE thread_id='t-route'",
            [],
        )
        .unwrap();
        finish_scan(&mut svc, &mut log, &lookup("end_wait"));
        db.execute(
            "UPDATE turns SET origin=?1, answer='The clock rang.' WHERE thread_id='t-route'",
            [origin],
        )
        .unwrap();
        let stale = project_reply(&mut svc, &mut log, 3);
        assert_eq!(stale["page"]["matches"], json!([]), "{origin}");
        let hidden = search(&mut svc, &mut log, lookup("end_wait"));
        assert_eq!(hidden["matches"], json!([]), "{origin}");
        let visible = search(&mut svc, &mut log, lookup("clock rang"));
        assert_eq!(visible["matches"].as_array().unwrap().len(), 1);
        let mut link = visible["matches"][0]["link"].clone();
        assert_eq!(link["point"]["message"], "reply");
        link["point"]["message"] = json!("message");
        link["position"] = json!({"offset":5,"text":"end_wait"});
        let stale = svc.handle_request(
            3,
            false,
            false,
            &json!({"op":"open-history","request":2,"link":link}),
            &mut log,
        );
        assert!(stale.subscribe.is_none());
        assert_eq!(
            stale.reply.unwrap(),
            json!({"reply":"history-source","request":2,"source":null})
        );
    }
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn opening_an_older_cut_reply_reads_only_a_bounded_passage_at_the_original_utf8_offset() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let db = Connection::open(path).unwrap();
    fixture(&db);
    let before = "大İ🙂".repeat(36_001);
    let after = "🌲文".repeat(40_000);
    let answer = format!("{before}The Blue HERON rests.{after}");
    db.execute(
        "UPDATE turns SET answer=?1 WHERE thread_id='t-book' AND turn_number=2",
        [&answer],
    )
    .unwrap();
    let page = search(
        &mut svc,
        &mut log,
        json!({"op":"search-history","request":1,"text":"blue heron rests"}),
    );
    let link = &page["matches"][0]["link"];
    let at = before.len() + 4;
    assert_eq!(link["position"], json!({"offset":at,"text":"Blue HERON rests"}));
    let open = json!({"op":"open-history","request":2,"link":link});
    let reply = svc.handle_request(3, false, false, &open, &mut log).reply.unwrap();
    let part = &reply["passage"];
    let offset = part["offset"].as_u64().unwrap() as usize;
    let text = part["text"].as_str().unwrap();
    assert_eq!(part["bytes"], answer.len());
    assert!(text.len() <= 2048);
    assert_eq!(text, &answer[offset..offset + text.len()]);
    assert!(text.contains("The Blue HERON rests."));
    assert_eq!(text.find("Blue HERON rests"), Some(at - offset));
    let first = reply["source"]["turns"][0]["turn"].as_u64().unwrap();
    assert!(first > 2);
    let read = json!({"op":"read-turns","thread":"t-book","before":first});
    let earlier = svc.handle_request(3, false, false, &read, &mut log).reply.unwrap();
    let cut = earlier["turns"][1]["answer"].as_str().unwrap();
    assert!(!cut.contains("HERON"));
    assert!(cut.len() <= 64 * 1024 + '…'.len_utf8());
    db.execute(
        "UPDATE turns SET answer='replaced' WHERE thread_id='t-book' AND turn_number=2",
        [],
    )
    .unwrap();
    let stale = svc.handle_request(3, false, false, &open, &mut log);
    assert!(stale.subscribe.is_none());
    assert_eq!(
        stale.reply.unwrap(),
        json!({"reply":"history-source","request":2,"source":null})
    );
    assert_eq!(handle.spawns(), 0);
    assert!(handle.take_calls().is_empty());
}

#[test]
fn global_and_project_search_open_stored_messages_without_loading_a_session() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let db = Connection::open(path).unwrap();
    fixture(&db);
    let mut query = json!({"op":"search-history","request":1,"text":"HerON"});
    let global = search(&mut svc, &mut log, query.clone());
    assert_eq!(global["matches"].as_array().unwrap().len(), 4);
    query["project"] = json!("p-books");
    let page = search(&mut svc, &mut log, query);
    let hits = page["matches"].as_array().unwrap();
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0]["link"]["point"], json!({"turn":1,"message":{"steer":1}}));
    let link = &hits[1]["link"];
    assert_eq!(
        link,
        &json!({"thread":"t-book","project":"p-books","point":{"turn":2,"message":"reply"},
            "position":{"offset":"İ · The BLUE ".len(),"text":"heron"}})
    );
    assert!(hits[1]["excerpt"].as_str().unwrap().contains("BLUE heron rests"));
    let opened = svc.handle_request(
        3,
        false,
        false,
        &json!({"op":"open-history","request":2,"link":link}),
        &mut log,
    );
    assert_eq!(opened.subscribe.as_deref(), Some("t-book"));
    let reply = opened.reply.unwrap();
    assert_eq!(reply["reply"], "history-source");
    assert_eq!(reply["request"], 2);
    let source = &reply["source"];
    assert_eq!(source["more"], true);
    let first = source["turns"][0]["turn"].as_u64().unwrap();
    assert!(first > 2);
    let older = svc
        .handle_request(
            3,
            false,
            false,
            &json!({"op":"read-turns","thread":"t-book","before":first}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(older["turns"][1]["answer"], "İ · The BLUE heron rests by the water.");
    assert_eq!(handle.spawns(), 0);
    assert!(handle.take_calls().is_empty());
}

#[test]
fn the_search_limit_counts_utf8_bytes_for_every_script() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let db = Connection::open(path).unwrap();
    fixture(&db);
    for ch in ["a", "É", "界", "🙂"] {
        let text = ch.repeat(512 / ch.len()) + &"a".repeat(512 % ch.len());
        db.execute("UPDATE turns SET message=?1 WHERE thread_id='t-route'", [&text])
            .unwrap();
        let query = json!({"op":"search-history","request":1,"text":text});
        let page = search(&mut svc, &mut log, query);
        assert_eq!(page["matches"][0]["excerpt"], text);
        let oversized = json!({"op":"search-history","request":2,"text":format!("{text}a")});
        let invalid = svc.handle_request(3, false, false, &oversized, &mut log);
        assert_eq!(invalid.reply.unwrap()["reply"], "error");
    }
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn a_cursor_visits_each_matching_message_once_across_page_and_turn_boundaries() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let db = Connection::open(path).unwrap();
    fixture(&db);
    db.execute_batch(
        "UPDATE turns SET answer='Page' WHERE thread_id='t-book';
        INSERT INTO steers(thread_id,turn_number,text,at,created_at)
        SELECT thread_id,turn_number,'Page',0,1 FROM turns WHERE thread_id='t-book';",
    )
    .unwrap();
    let mut query = json!({"op":"search-history","request":0,"text":"page"});
    let mut found = Vec::new();
    loop {
        let page = search(&mut svc, &mut log, query.clone());
        let hits = page["matches"].as_array().unwrap();
        assert!(!hits.is_empty() && hits.len() <= 32);
        found.extend(hits.iter().map(|hit| hit["link"]["point"].clone()));
        assert!(found.len() <= 480);
        if page["next"].is_null() {
            break;
        }
        query["cursor"] = page["next"].clone();
    }
    let expected: Vec<_> = (1..=160)
        .rev()
        .flat_map(|turn| {
            [json!("message"), json!("reply"), json!({"steer":0})].map(|message| json!({"turn":turn,"message":message}))
        })
        .collect();
    assert_eq!(found, expected);
    assert_eq!(handle.spawns(), 0);
}

fn finish_scan(svc: &mut Service, log: &mut Log, query: &Value) {
    let before = svc.wait_poll_fds();
    assert!(svc.handle_request(3, false, false, query, log).reply.is_none());
    wait_for_scan(svc, &before);
}

fn wait_for_scan(svc: &Service, before: &[RawFd]) {
    let fd = svc.wait_poll_fds().into_iter().find(|fd| !before.contains(fd)).unwrap();
    let mut worker = [libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    }];
    assert_eq!(crowbar_lever::sys::poll(&mut worker, 3000).unwrap(), 1);
}

#[test]
fn stale_pages_never_leave_an_empty_page_with_only_a_cursor() {
    for (older, project) in [
        (false, None),
        (true, None),
        (false, Some("p-books")),
        (true, Some("p-books")),
    ] {
        for change in [
            "UPDATE threads SET project_id='p-routes' WHERE id='t-book'",
            "UPDATE threads SET archived=1 WHERE id='t-book'",
            "DELETE FROM threads WHERE id='t-book'",
        ] {
            let dir = TempDir::new();
            let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
            let db = Connection::open(path).unwrap();
            fixture(&db);
            if older {
                db.execute("UPDATE turns SET answer='Otters' WHERE thread_id='t-side'", [])
                    .unwrap();
            }
            db.execute_batch(
                "WITH RECURSIVE n(i) AS (VALUES(161) UNION ALL SELECT i+1 FROM n WHERE i<236)
                INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,ended_at)
                SELECT 't-book',i,'Read','Otters','done',i,i FROM n;",
            )
            .unwrap();
            let query = json!({"op":"search-history","request":42,"text":"otters","project":project});
            finish_scan(&mut svc, &mut log, &query);
            db.execute(change, []).unwrap();
            let reply = project_reply(&mut svc, &mut log, 3);
            assert_eq!(reply["request"], 42);
            let page = &reply["page"];
            assert!(page["next"].is_null(), "{page} after {change}");
            assert_eq!(page["matches"].as_array().unwrap().len(), usize::from(older));
            if older {
                assert_eq!(page["matches"][0]["link"]["thread"], "t-side");
            }
            assert_eq!(handle.spawns(), 0);
        }
    }
}

#[test]
fn the_reader_sees_committed_messages_while_a_writer_is_active() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let db = Connection::open(path).unwrap();
    fixture(&db);
    db.execute_batch("BEGIN IMMEDIATE; UPDATE turns SET answer='Revised' WHERE thread_id='t-book' AND turn_number=2;")
        .unwrap();
    let query = |text: &str| json!({"op":"search-history","request":1,"text":text});
    assert_eq!(
        search(&mut svc, &mut log, query("rests"))["matches"][0]["link"]["thread"],
        "t-book"
    );
    assert_eq!(search(&mut svc, &mut log, query("Revised"))["matches"], json!([]));
    db.execute_batch("COMMIT;").unwrap();
    assert_eq!(
        search(&mut svc, &mut log, query("Revised"))["matches"][0]["link"]["thread"],
        "t-book"
    );
    assert_eq!(handle.spawns(), 0);
}

#[test]
fn movement_archive_and_deletion_invalidate_a_completed_scan_and_its_links() {
    for change in [
        "UPDATE threads SET project_id='p-routes' WHERE id='t-book'",
        "UPDATE threads SET archived=1 WHERE id='t-book'",
        "DELETE FROM threads WHERE id='t-book'",
    ] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
        let db = Connection::open(path).unwrap();
        fixture(&db);
        let query = json!({"op":"search-history","request":1,"text":"rests"});
        let hit = search(&mut svc, &mut log, query.clone())["matches"][0].clone();
        finish_scan(&mut svc, &mut log, &query);
        db.execute(change, []).unwrap();
        let page = project_reply(&mut svc, &mut log, 3);
        assert_eq!(page["page"]["matches"], json!([]), "{change}");
        for point in [hit["link"]["point"].clone(), Value::Null] {
            let mut link = hit["link"].clone();
            link["point"] = point;
            if link["point"].is_null() {
                link.as_object_mut().unwrap().remove("position");
            }
            let outcome = svc.handle_request(
                3,
                false,
                false,
                &json!({"op":"open-history","request":2,"link":link}),
                &mut log,
            );
            assert!(outcome.subscribe.is_none());
            assert_eq!(
                outcome.reply.unwrap(),
                json!({"reply":"history-source","request":2,"source":null})
            );
        }
        assert_eq!(handle.spawns(), 0);
    }
}

#[test]
fn the_drawer_alone_can_search_and_follow_links() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    fixture(&Connection::open(path).unwrap());
    for request in [
        json!({"op":"search-history","request":1,"text":"heron"}),
        json!({"op":"open-history","request":2,"link":{"thread":"t-book","project":"p-books"}}),
    ] {
        for outcome in [
            svc.handle_thread_request(1, false, "t-book", &request, &mut log),
            svc.handle_request_from(2, false, false, None, &request, &mut log),
            svc.handle_request(3, true, false, &request, &mut log),
            svc.handle_request(4, false, true, &request, &mut log),
        ] {
            assert!(outcome.subscribe.is_none() && outcome.broadcasts.is_empty());
            let refusal = outcome.reply.unwrap();
            assert_eq!(refusal["reply"], "error");
            assert!(!refusal.to_string().contains("heron"));
        }
    }
    assert_eq!(handle.spawns(), 0);
}

struct Surface {
    peer: Peer,
    client: UnixStream,
}

impl Surface {
    fn connect(svc: &mut Service, log: &mut Log) -> Self {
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
            peer: Peer::new(3, server, channel),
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

    fn deliver_last_search(&mut self, svc: &mut Service, log: &mut Log) -> Value {
        let replies = svc.frames_on_wake(log).replies;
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
    wait_for_scan(&svc, &idle);
    let reply = surface.deliver_last_search(&mut svc, &mut log);
    assert_eq!(reply["reply"], "history-results");
    assert_eq!(reply["request"], 40);
    assert_eq!(reply["page"]["matches"].as_array().unwrap().len(), 4);
}
