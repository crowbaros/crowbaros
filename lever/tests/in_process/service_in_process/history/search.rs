mod peer;

use super::*;
use std::os::fd::RawFd;

pub(super) fn fixture(db: &Connection) {
    db.execute_batch(
        "INSERT INTO projects(id,name) VALUES('p-books','Books'),('p-routes','Routes');
         INSERT INTO threads(id,harness_name,mode,project_id,project_state,title,cwd,created_at,updated_at,needs_history,harness_instance,harness_session_id)
         VALUES('t-book','Fake','ask-first','p-books','chosen','Manuscript','/books',1,1,1,'fake','import'),
               ('t-route','Fake','ask-first','p-routes','matched','Route','/routes',2,2,0,'fake',NULL),
               ('t-side','Fake','ask-first','p-books','chosen','On the side','/books',3,3,0,'fake',NULL),
               ('t-free','Fake','ask-first',NULL,'chosen','Other','/',4,4,0,'fake',NULL);
         INSERT INTO thread_sides(child,parent,parent_turn,instance,cwd)
         VALUES ('t-side','t-book',1,'fake','/books');
         WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<160)
         INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,ended_at)
         SELECT 't-book',i,'Page '||i,CASE i WHEN 2 THEN 'İ · The BLUE heron rests by the water.' ELSE 'Page complete' END,'done',i,i FROM n;
         INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,ended_at)
         VALUES ('t-route',1,'Where is the blue heron?','By the water.','done',1,1),
                ('t-free',1,'No project','Find the heron.','done',1,1),
                ('t-side',1,'A question','Nothing else.','done',1,1);
         INSERT INTO steers(thread_id,seq,turn_number,text,at,created_at)
         VALUES ('t-side',1,1,'Keep the first line',0,1),('t-side',1,1,'Use Blue heron',0,1);",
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
fn the_person_can_search_a_new_project_while_the_turn_that_made_it_finishes() {
    let mut h = History::start();
    let query = json!({"op":"search-history","request":1,"text":"Caller"});
    let old = search(&mut h.svc, &mut h.log, query)["matches"][0]["link"].clone();
    assert_eq!(old["thread"], h.caller);
    assert_eq!(h.make_project("New")["ok"], true);
    assert_eq!(h.call("list_threads", json!({}))["ok"], false);
    let list = h.person(json!({"op":"list"}));
    let project = &list["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["thread"] == h.caller)
        .unwrap()["project"];
    assert!(project.is_string());
    assert_ne!(project, &old["project"]);

    let scoped = json!({"op":"search-history","request":2,"text":"Caller","project":project});
    let page = search(&mut h.svc, &mut h.log, scoped);
    let mut current = old.clone();
    current["project"] = project.clone();
    assert_eq!(page["matches"][0]["link"], current);
    for link in [old, current, json!({"thread":h.caller,"project":project})] {
        let open = json!({"op":"open-history","request":3,"link":link});
        let outcome = h.svc.handle_request(3, false, false, &open, &mut h.log);
        let reply = outcome.reply.unwrap();
        if &link["project"] == project {
            assert_eq!(outcome.subscribe.as_deref(), Some(h.caller.as_str()));
            assert_eq!(reply["source"]["thread"], h.caller);
            assert_eq!(reply["passage"].is_object(), link["point"].is_object());
        } else {
            assert!(outcome.subscribe.is_none() && reply["source"].is_null() && reply["passage"].is_null());
        }
    }
    assert_eq!(h.call("list_threads", json!({}))["ok"], false);
    h.svc.shutdown(&mut h.log).unwrap();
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
fn search_opens_the_original_bytes_when_the_match_folds_differently_in_context() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let db = Connection::open(path).unwrap();
    fixture(&db);
    let answer = "İ🙂 · ΚΟΣΜΟΣ · Straße · ﬂower";
    db.execute("UPDATE turns SET answer=?1 WHERE thread_id='t-route'", [answer])
        .unwrap();
    for (needle, literal) in [
        ("ΟΣ", "ΟΣ"),
        ("ος", "ΟΣ"),
        ("οσ", "ΟΣ"),
        ("ΚΟΣΜΟΣ", "ΚΟΣΜΟΣ"),
        ("STRASSE", "Straße"),
        ("FLOWER", "ﬂower"),
    ] {
        let page = search(
            &mut svc,
            &mut log,
            json!({"op":"search-history","request":1,"text":needle}),
        );
        let hits = page["matches"].as_array().unwrap();
        assert_eq!(hits.len(), 1, "{needle}");
        assert_eq!(hits[0]["excerpt"], answer);
        let link = &hits[0]["link"];
        let at = answer.find(literal).unwrap();
        assert_eq!(link["position"], json!({"offset":at,"text":literal}));
        let open = json!({"op":"open-history","request":2,"link":link});
        let reply = svc.handle_request(3, false, false, &open, &mut log).reply.unwrap();
        assert_eq!(reply["passage"]["offset"], 0);
        assert_eq!(reply["passage"]["text"], answer);
    }
    db.execute("UPDATE turns SET answer='ΚΟΣΜΟ' WHERE thread_id='t-route'", [])
        .unwrap();
    let page = search(
        &mut svc,
        &mut log,
        json!({"op":"search-history","request":3,"text":"ΟΣ"}),
    );
    assert_eq!(page["matches"][0]["link"]["position"], json!({"offset":2,"text":"ΟΣ"}));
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
fn a_title_visit_identifies_unsaved_session_history_until_the_person_loads_it() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let cwd = dir.0.to_str().unwrap();
    let store = Store::open(&path, unix_now()).unwrap();
    store
        .create_discovered_thread("external", "Terminal", cwd, "fake", "Fake", "old", "plan", 1, 1)
        .unwrap();
    let open = json!({"op":"open-history","request":1,"link":{"thread":"external"}});
    for count in 0..2 {
        if count > 0 {
            assert!(store.update_discovered_thread("external", cwd, None, 2, true).unwrap());
        }
        let spawns = handle.spawns();
        for _ in 0..2 {
            let stored = svc.handle_request(3, false, false, &open, &mut log).reply.unwrap();
            let source = &stored["source"];
            assert_eq!(source["thread"], "external");
            assert_eq!(source["turns"].as_array().unwrap().len(), count);
            assert_eq!(source["needs_history"], true);
        }
        assert_eq!(handle.spawns(), spawns);
        assert!(handle.take_calls().is_empty());
        let resume = json!({"op":"resume","thread":"external"});
        let pending = svc.handle_request(3, false, false, &resume, &mut log);
        assert!(pending.reply.is_none(), "{:?}", pending.reply);
        if count == 0 {
            drive_harness_start(&mut svc, &mut log, "external");
            handle.push_event(HarnessEvent::Initialized);
            svc.on_harness_readable(&mut log);
        }
        assert!(handle.take_calls().contains(&RecordedCall::LoadSessionHistory {
            thread_id: "external".into(),
            session_id: "old".into(),
            cwd: cwd.into(),
        }));
        handle.push_event(HarnessEvent::HistoryLoaded {
            thread_id: "external".into(),
            history: SessionHistory {
                turns: (0..=count)
                    .map(|index| ImportedTurn {
                        reference: Some(format!("entry-{index}")),
                        message: format!("Page {index}"),
                        answer: format!("Notes {index}"),
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            },
            catalog: None,
        });
        let effects = svc.on_harness_readable(&mut log);
        let loaded = &effects.replies.iter().find(|r| r.peer_id == 3).unwrap().message;
        assert_eq!(loaded["reply"], "resumed");
        assert_eq!(loaded["turns"][count]["answer"], format!("Notes {count}"));
        assert!(loaded["needs_history"].is_null());
        let stored = svc.handle_request(3, false, false, &open, &mut log).reply.unwrap();
        assert!(stored["source"]["needs_history"].is_null());
        assert_eq!(stored["source"]["turns"], loaded["turns"]);
        handle.take_calls();
    }
    svc.shutdown(&mut log).unwrap();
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
        INSERT INTO steers(thread_id,seq,turn_number,text,at,created_at)
        SELECT thread_id,1,turn_number,'Page',0,1 FROM turns WHERE thread_id='t-book';",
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

pub(super) fn wait_for_scan(svc: &Service, before: &[RawFd]) {
    let fd = svc.wait_poll_fds().into_iter().find(|fd| !before.contains(fd)).unwrap();
    let mut worker = [libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    }];
    assert_eq!(
        crowbar_lever::sys::poll(&mut worker, LIMIT.as_millis() as i32).unwrap(),
        1
    );
}

#[test]
fn an_unreadable_recheck_returns_an_unavailable_page_and_a_fresh_search_can_retry() {
    for (table, column) in [("threads", "archived"), ("turns", "answer")] {
        for text in ["rests", "Page"] {
            let dir = TempDir::new();
            let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
            let db = Connection::open(path).unwrap();
            fixture(&db);
            let query = |request| json!({"op":"search-history","request":request,"text":text});
            let before = search(&mut svc, &mut log, query(1));
            assert!(!before["matches"].as_array().unwrap().is_empty());
            assert_eq!(before["next"].is_null(), text == "rests");
            finish_scan(&mut svc, &mut log, &query(2));
            db.execute_batch(&format!("ALTER TABLE {table} RENAME COLUMN {column} TO unavailable"))
                .unwrap();
            let reply = project_reply(&mut svc, &mut log, 3);
            db.execute_batch(&format!("ALTER TABLE {table} RENAME COLUMN unavailable TO {column}"))
                .unwrap();
            assert_eq!(
                reply,
                json!({"reply":"history-results","request":2,"page":null}),
                "{table}, {text}"
            );
            assert_eq!(search(&mut svc, &mut log, query(3)), before);
            assert_eq!(handle.spawns(), 0);
        }
    }
}

#[test]
fn failed_history_reads_log_one_storage_error_each_without_search_text_or_excerpts() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let db = Connection::open(path).unwrap();
    fixture(&db);
    let query = |request| json!({"op":"search-history","request":request,"text":"heron rests"});
    let link = search(&mut svc, &mut log, query(1))["matches"][0]["link"].clone();
    let errors = || {
        let lines = std::fs::read_to_string(dir.0.join("lever.log")).unwrap();
        assert!(!lines.contains("heron") && !lines.contains("t-book") && !lines.contains("water"));
        lines.matches(" error: storage: ").count()
    };
    assert_eq!(errors(), 0);
    finish_scan(&mut svc, &mut log, &query(2));
    db.execute_batch("ALTER TABLE turns RENAME COLUMN answer TO unavailable")
        .unwrap();
    assert!(project_reply(&mut svc, &mut log, 3)["page"].is_null());
    assert_eq!(errors(), 1);
    assert!(search(&mut svc, &mut log, query(3)).is_null());
    assert_eq!(errors(), 2);
    let open = json!({"op":"open-history","request":4,"link":link});
    let outcome = svc.handle_request(3, false, false, &open, &mut log);
    assert!(outcome.subscribe.is_none() && outcome.reply.unwrap()["source"].is_null());
    assert_eq!(errors(), 3);
    db.execute_batch("ALTER TABLE turns RENAME COLUMN unavailable TO answer; DELETE FROM turns")
        .unwrap();
    let outcome = svc.handle_request(3, false, false, &open, &mut log);
    assert!(outcome.subscribe.is_none() && outcome.reply.unwrap()["source"].is_null());
    assert_eq!(errors(), 3);
    assert_eq!(handle.spawns(), 0);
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
fn the_person_alone_can_search_and_the_drawer_alone_follows_links() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    fixture(&Connection::open(path).unwrap());
    let query = json!({"op":"search-history","request":1,"text":"heron"});
    let link = json!({"op":"open-history","request":2,"link":{"thread":"t-book","project":"p-books"}});
    let mut refused = vec![svc.handle_request(3, true, false, &link, &mut log)];
    for request in [&query, &link] {
        for is_person in [false, true] {
            refused.push(svc.handle_thread_request(1, is_person, "t-book", request, &mut log));
            refused.push(svc.handle_request_from(2, is_person, false, None, request, &mut log));
        }
        refused.push(svc.handle_request(4, false, true, request, &mut log));
    }
    for outcome in refused {
        assert!(outcome.subscribe.is_none() && outcome.broadcasts.is_empty());
        let refusal = outcome.reply.unwrap();
        assert_eq!(refusal["reply"], "error");
        assert!(!refusal.to_string().contains("heron"));
    }
    let drawer = search(&mut svc, &mut log, query.clone());
    assert_eq!(drawer["matches"].as_array().unwrap().len(), 4);
    assert!(svc.handle_request(3, true, false, &query, &mut log).reply.is_none());
    assert_eq!(project_reply(&mut svc, &mut log, 3)["page"], drawer);
    assert_eq!(handle.spawns(), 0);
}
