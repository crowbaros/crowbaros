use super::*;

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
        &json!({"thread":"t-book","project":"p-books","point":{"turn":2,"message":"reply"}})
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
        let before = svc.wait_poll_fds();
        assert!(svc.handle_request(3, false, false, &query, &mut log).reply.is_none());
        let fd = svc.wait_poll_fds().into_iter().find(|fd| !before.contains(fd)).unwrap();
        let mut worker = [libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        }];
        assert_eq!(crowbar_lever::sys::poll(&mut worker, 3000).unwrap(), 1);
        db.execute(change, []).unwrap();
        let page = project_reply(&mut svc, &mut log, 3);
        assert_eq!(page["page"]["matches"], json!([]), "{change}");
        for point in [hit["link"]["point"].clone(), Value::Null] {
            let mut link = hit["link"].clone();
            link["point"] = point;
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
    let idle = svc.wait_poll_fds().len();
    for n in 1..=40 {
        let query = json!({"op":"search-history","request":n,"text":"heron"});
        assert!(svc.handle_request(3, false, false, &query, &mut log).reply.is_none());
        assert_eq!(svc.wait_poll_fds().len(), idle + 1);
    }
    let visit = json!({"op":"open-request","link":{"thread":tid,"turn":1,"request":request,"share":false}});
    assert_eq!(
        svc.handle_request(3, false, false, &visit, &mut log).subscribe.as_ref(),
        Some(&tid)
    );
    for action in [
        json!({"op":"answer","thread":tid,"request":request,"answer":"once"}),
        json!({"op":"stop","thread":tid}),
    ] {
        assert_eq!(
            svc.handle_request(3, false, false, &action, &mut log).reply.unwrap()["reply"],
            "ok"
        );
    }
    let calls = handle.take_calls();
    assert!(
        calls
            .iter()
            .any(|c| matches!(c, RecordedCall::AnswerPermission { handle: 42, .. }))
    );
    assert!(calls.iter().any(|c| matches!(c, RecordedCall::CancelSession { .. })));
    let reply = project_reply(&mut svc, &mut log, 3);
    assert_eq!(reply["request"], 40);
    assert_eq!(reply["page"]["matches"].as_array().unwrap().len(), 4);
}
