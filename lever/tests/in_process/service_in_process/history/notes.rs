use super::*;

const NEVER: &str = "Only the main session of a turn the person started can suggest a note.";

fn draft(kind: &str, text: &str) -> Value {
    json!({"kind":kind,"text":text})
}

impl History {
    fn suggest_from(&mut self, peer: u64, arguments: Value) -> Result<Value, Value> {
        let call = json!({"op":"mcp-call","auth":self.auth,"session":self.token,"tool":"keep_note",
            "arguments":arguments});
        let outcome = self.svc.handle_request(peer, false, true, &call, &mut self.log);
        let mut events = outcome.broadcasts.into_iter().map(|broadcast| broadcast.message);
        match (outcome.reply, events.find(|message| message["event"] == "request")) {
            (None, Some(event)) => Ok(event),
            (Some(reply), None) => Err(reply),
            other => panic!("{other:?}"),
        }
    }

    fn suggest(&mut self, arguments: Value) -> Value {
        self.suggest_from(2, arguments).unwrap()
    }

    fn refused(&mut self, arguments: Value) -> String {
        let reply = self.suggest_from(2, arguments).unwrap_err();
        assert_eq!(reply["ok"], false, "{reply}");
        reply["text"].as_str().unwrap().to_owned()
    }

    fn decide(&mut self, request: &Value, answer: &str, note: Option<Value>) -> (Value, Vec<Value>) {
        let mut message = json!({"op":"answer","thread":self.caller,"request":request,"answer":answer});
        if let Some(note) = note {
            message["responses"] = note;
        }
        let outcome = self.svc.handle_request(3, false, false, &message, &mut self.log);
        let events = outcome.broadcasts.into_iter().map(|broadcast| broadcast.message);
        (outcome.reply.unwrap(), events.collect())
    }

    fn told(&mut self) -> Value {
        let mut replies = self.svc.take_peer_replies();
        assert_eq!(replies.len(), 1);
        replies.pop().unwrap().message
    }

    fn finds(&mut self, arguments: Value) -> Value {
        payload(self.call("find_notes", arguments))
    }

    fn notes(&mut self, project: &str) -> Vec<Value> {
        let found = self.person(json!({"op":"project-notes","project":project}));
        assert_eq!(found["reply"], "project-notes", "{found}");
        found["notes"].as_array().unwrap().clone()
    }

    fn keeps(&mut self, project: &str, draft: Value) -> Value {
        let kept = self.person(json!({"op":"keep-note","project":project,"draft":draft}));
        assert_eq!(kept["reply"], "note-kept", "{kept}");
        kept["note"].clone()
    }

    fn requests(&mut self) -> Vec<Value> {
        let caller = self.caller.clone();
        let shown = self.person(json!({"op":"resume","thread":caller}));
        let turns = shown["turns"].as_array().unwrap();
        turns
            .iter()
            .flat_map(|turn| turn["requests"].as_array().cloned().unwrap_or_default())
            .collect()
    }

    fn folder(&self, project: &str) {
        let folder = self.dir.0.join("book");
        std::fs::create_dir_all(folder.join("docs")).unwrap();
        std::fs::write(folder.join("docs/paper.md"), "Paper").unwrap();
        self.change(&format!(
            "INSERT INTO project_folders(project,path,identity,main) VALUES('{project}','{}','book',1)",
            folder.display()
        ));
    }

    fn change(&self, sql: &str) {
        self.db.execute_batch(sql).unwrap();
    }
}

#[test]
fn a_decision_kept_with_its_source_is_found_from_a_fresh_thread_until_it_is_forgotten() {
    let mut h = History::start();
    h.same_project();
    let (caller, target) = (h.caller.clone(), h.target.clone());
    let source = format!("crowbar-thread://{target}#turn-1");
    h.change("UPDATE projects SET name='Book' WHERE id='p-one'");
    let kept = h.keeps(
        "Book",
        json!({"kind":"decision","text":"Use **SQLite** for the drafts.","source":source}),
    );
    assert!(kept.get("from_agent").is_none() && kept.get("source_unavailable").is_none());
    let spawned = h.handle.spawns();
    let found = h.finds(json!({"search":"sqlite drafts","kind":"decision"}));
    assert_eq!(found["matches"], 1);
    assert_eq!(found["notes"][0]["text"], "Use **SQLite** for the drafts.");
    assert_eq!(found["notes"][0]["source"], source);
    assert_eq!(found["notes"][0]["date"].as_str().unwrap().len(), 10);
    let page = payload(h.call("read_thread", json!({"thread_id":target,"turn":1})));
    assert_eq!(page["turns"][0]["message"], "Private draft");

    let corrected = h.person(
        json!({"op":"keep-note","project":"p-one","note":kept["note"],"expected_revision":1,
        "draft":{"kind":"decision","text":"Use plain files.","source":source}}),
    );
    assert_eq!(corrected["note"]["revision"], 2, "{corrected}");
    assert_eq!(h.finds(json!({"search":"sqlite"})), json!({"notes":[],"matches":0}));
    assert_eq!(h.finds(json!(null))["notes"][0]["text"], "Use plain files.");
    let stale = json!({"op":"keep-note","project":"p-one","note":kept["note"],"expected_revision":1,
        "draft":{"kind":"decision","text":"Use SQLite after all."}});
    let refused = h.person(stale);
    assert_eq!(refused["reply"], "note-changed");
    assert_eq!((&refused["note"], &refused["now"]), (&kept["note"], &corrected["note"]));
    let same = json!({"op":"keep-note","project":"p-one","note":kept["note"],"expected_revision":1,
        "draft":{"kind":"decision","text":"Use plain files.","source":source}});
    assert_eq!(h.person(same)["now"], corrected["note"]);
    let forget = |revision: u64| {
        json!({"op":"forget-note","project":"p-one","note":kept["note"],"expected_revision":revision,
            "request":format!("note-{revision}")})
    };
    let stale = h.person(forget(1));
    assert_eq!(
        (&stale["reply"], &stale["request"]),
        (&json!("note-changed"), &json!("note-1"))
    );
    assert_eq!(
        h.person(forget(2)),
        json!({"reply":"note-forgotten","project":"p-one","note":kept["note"],"request":"note-2"})
    );
    assert_eq!(h.finds(json!({}))["matches"], 0);
    assert!(h.notes("p-one").is_empty());
    let gone = json!({"reply":"note-changed","project":"p-one","note":kept["note"],"now":null,"request":"note-2"});
    assert_eq!(h.person(forget(2)), gone);

    let undo = json!({"op":"keep-note","project":"p-one","from_agent":true,"request":"note-3",
        "draft":{"kind":"decision","text":"Use plain files.","source":source}});
    let kept = h.person(undo.clone());
    assert_eq!((&kept["existing"], &kept["request"]), (&Value::Null, &json!("note-3")));
    let back = kept["note"].clone();
    let again = h.person(undo);
    assert_eq!((&again["note"], &again["existing"]), (&back, &json!(true)));
    assert_eq!(
        (&back["text"], &back["source"], &back["from_agent"], &back["revision"]),
        (&json!("Use plain files."), &json!(source), &json!(true), &json!(1))
    );
    assert_eq!(h.notes("p-one"), [back]);
    assert_eq!(h.handle.spawns(), spawned);
    assert!(h.handle.take_calls().is_empty());
    assert_eq!(h.requests().len(), 0);
    let shown = h.person(json!({"op":"resume","thread":caller}));
    assert!(!shown.to_string().contains("plain files"));
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn another_projects_notes_are_never_found_named_or_counted() {
    let mut h = History::start();
    h.same_project();
    let target = h.target.clone();
    h.change("UPDATE projects SET name='Trips' WHERE id='p-two'");
    h.keeps("p-two", draft("fact", "The secret beach is north."));
    for arguments in [
        json!({}),
        json!({"search":"secret"}),
        json!({"search":"p-two"}),
        json!({"search":"Trips"}),
        json!({"kind":"fact"}),
    ] {
        assert_eq!(h.finds(arguments), json!({"notes":[],"matches":0}));
    }
    h.keeps("p-one", draft("fact", "The chapter is short."));
    assert_eq!(h.finds(json!({}))["matches"], 1);

    h.change(&format!("UPDATE threads SET project_id='p-two' WHERE id='{target}'"));
    let source = format!("crowbar-thread://{target}#turn-1");
    let elsewhere = h.person(json!({"op":"keep-note","project":"p-one","draft":
        {"kind":"fact","text":"North","source":source}}));
    assert_eq!(elsewhere["code"], "refused", "{elsewhere}");
    let text = h.refused(json!({"kind":"fact","text":"North","source":source}));
    let missing = h.refused(json!({"kind":"fact","text":"North","source":"crowbar-thread://t-absent#turn-1"}));
    assert_eq!(text, missing);

    for change in ["project_id=NULL", "project_id=NULL,project_choices='p-one,p-two'"] {
        h.change(&format!("UPDATE threads SET {change} WHERE id='{}'", h.caller));
        for tool in ["find_notes", "keep_note"] {
            let reply = h.call(tool, draft("fact", "North"));
            assert_eq!(reply["ok"], false, "{change}");
            if tool == "keep_note" {
                assert_eq!(reply["text"], "This thread has no project, so it has no notes.");
            }
        }
        assert_eq!(
            h.call("find_notes", json!({}))["text"],
            "This thread has no project, so it has no notes."
        );
    }
    for person_socket in [false, true] {
        for request in [
            json!({"op":"project-notes","project":"p-two"}),
            json!({"op":"keep-note","project":"p-two","draft":{"kind":"fact","text":"North"}}),
            json!({"op":"forget-note","project":"p-two","note":"n-1","expected_revision":1}),
            json!({"op":"keep-note","project":"p-two","from_agent":true,
                "draft":{"kind":"fact","text":"North"}}),
        ] {
            for outcome in [
                h.svc
                    .handle_thread_request(4, person_socket, &target, &request, &mut h.log),
                h.svc
                    .handle_request_from(5, person_socket, false, None, &request, &mut h.log),
            ] {
                assert_eq!(outcome.reply.unwrap()["code"], "unauthorized", "{request}");
                assert!(outcome.broadcasts.is_empty());
            }
        }
    }
    assert_eq!(h.notes("p-two").len(), 1);
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn the_person_reads_changes_and_keeps_the_agents_note_or_does_not() {
    let mut h = History::start();
    h.same_project();
    h.folder("p-one");
    let caller = h.caller.clone();
    let own = format!("crowbar-thread://{caller}#turn-1");
    let event = h.suggest(draft("fact", " The printer needs A4. "));
    assert_eq!(event["kind"], "keep_note");
    assert_eq!(event["title"], "Keep this note?");
    let suggested = json!({"kind":"fact","text":"The printer needs A4.","source":own});
    assert_eq!(event["note"], suggested);
    assert_eq!(h.requests()[0]["note"], suggested);
    assert!(h.svc.take_peer_replies().is_empty());
    assert!(h.notes("p-one").is_empty());
    assert_eq!(h.refused(draft("fact", "Again")), "This request is already waiting.");

    for wrong in [
        json!({}),
        json!({"text":"No kind"}),
        json!({"kind":"rule","text":"Unknown"}),
        json!({"kind":"fact","text":" "}),
        json!({"kind":"fact","text":"Fine","source":"../elsewhere"}),
        json!({"kind":"fact","text":"Fine","source":"crowbar-thread://t-absent#turn-1"}),
        json!({"kind":"fact","text":"Fine","note":"n-1"}),
    ] {
        let (reply, events) = h.decide(&event["request"], "once", Some(wrong.clone()));
        assert_eq!(reply["code"], "invalid-answer", "{wrong}");
        assert!(events.is_empty());
    }
    assert_eq!(h.decide(&event["request"], "always", None).0["code"], "invalid-answer");
    for person_socket in [false, true] {
        let answer = json!({"op":"answer","thread":caller,"request":event["request"],"answer":"once"});
        let outcome = h
            .svc
            .handle_thread_request(4, person_socket, &caller, &answer, &mut h.log);
        assert_eq!(outcome.reply.unwrap()["code"], "unauthorized");
    }
    assert!(h.notes("p-one").is_empty());
    let mine = json!({"kind":"decision","text":"Print on A4."});
    let (reply, events) = h.decide(&event["request"], "once", Some(mine.clone()));
    assert_eq!(reply["reply"], "note-kept");
    assert_eq!(reply["note"], h.notes("p-one")[0]);
    let ended = events.iter().find(|event| event["event"] == "request").unwrap();
    assert_eq!(
        (&ended["state"], &ended["answer"]),
        (&json!("answered"), &json!("once"))
    );
    assert!(ended.get("note").is_none());
    assert!(
        events
            .iter()
            .any(|event| *event == json!({"event":"notes-changed","project":"p-one"}))
    );
    assert_eq!(payload(h.told()), json!({"kept":true,"note":mine}));
    let kept = h.notes("p-one");
    assert_eq!(kept.len(), 1);
    assert_eq!(
        (&kept[0]["text"], &kept[0]["from_agent"]),
        (&mine["text"], &json!(true))
    );
    assert_eq!(h.decide(&event["request"], "once", Some(mine)).0["code"], "no-request");
    assert_eq!(h.notes("p-one").len(), 1);

    let event = h.suggest(json!({"kind":"question","text":"Which paper?","source":"docs/paper.md"}));
    let (reply, events) = h.decide(&event["request"], "no", None);
    assert_eq!(reply["reply"], "ok");
    assert!(!events.iter().any(|event| event["event"] == "notes-changed"));
    assert_eq!(h.told()["text"], "The person didn't keep this note.");
    assert_eq!(h.notes("p-one").len(), 1);

    let event = h.suggest(json!({"kind":"question","text":"Which paper?","source":"docs/paper.md"}));
    assert_eq!(h.decide(&event["request"], "once", None).0["reply"], "note-kept");
    let kept = json!({"kept":true,"note":{"kind":"question","text":"Which paper?","source":"docs/paper.md"}});
    assert_eq!(payload(h.told()), kept);
    let again = h
        .suggest_from(
            2,
            json!({"kind":"question","text":"Which paper?","source":"docs/paper.md"}),
        )
        .unwrap_err();
    assert_eq!(payload(again), kept);
    assert_eq!(h.notes("p-one").len(), 2);
    let requests = h.requests();
    assert!(requests.iter().all(|request| request.get("note").is_none()));
    let saved: String =
        h.db.query_row(
            "SELECT group_concat(title||coalesce(detail,'')) FROM requests",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!saved.contains("paper") && !saved.contains("A4"), "{saved}");
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn a_suggestion_ends_unkept_when_its_turn_connection_project_or_lever_does() {
    for ending in ["turn", "stop", "connection", "timeout", "move", "restart"] {
        let mut h = History::start();
        h.same_project();
        let caller = h.caller.clone();
        let request = h.suggest(draft("fact", "Fold twice."))["request"].clone();
        match ending {
            "turn" => finish_turn(&mut h.svc, &h.handle, &mut h.log, &caller, 1),
            "stop" => {
                h.svc
                    .handle_request(1, true, false, &json!({"op":"stop","thread":caller}), &mut h.log);
            }
            "connection" => {
                h.svc.on_peer_gone(2);
                h.svc.on_wake(&mut h.log);
            }
            "timeout" => {
                h.svc.on_wake(&mut h.log);
                assert_eq!(h.requests()[0]["state"], "waiting");
                assert!((1..=200_000).contains(&h.svc.poll_timeout_ms()));
                h.svc.expire_notes_for_test();
                let ended = h.svc.on_wake(&mut h.log);
                assert_eq!(
                    ended.replies[0].message["text"],
                    "The person hasn't answered yet. Nothing was kept."
                );
                assert_eq!(h.requests()[0]["answer"], "timed_out");
            }
            "move" => h.change(&format!("UPDATE threads SET project_id='p-two' WHERE id='{caller}'")),
            _ => {
                h.svc.shutdown(&mut h.log).unwrap();
                (h.svc, h.handle, h.log, _) = build_service(&h.dir, full_capabilities(), None);
            }
        }
        let late = h.decide(&request, "once", Some(draft("fact", "Fold twice."))).0;
        assert_eq!(late["code"], "no-request", "{ending} {late}");
        assert_eq!(h.requests()[0]["state"], "withdrawn", "{ending}");
        assert!(h.requests()[0].get("note").is_none(), "{ending}");
        assert!(h.notes("p-one").is_empty() && h.notes("p-two").is_empty(), "{ending}");
        h.svc.shutdown(&mut h.log).unwrap();
    }
}

#[test]
fn only_threads_that_may_read_the_project_find_notes_and_only_the_persons_own_turn_suggests() {
    for kind in ["side", "old side", "task"] {
        let mut h = History::start();
        h.same_project();
        h.keeps("p-one", draft("fact", "Fold twice."));
        assert_eq!(h.finds(json!({}))["matches"], 1);
        let (table, columns, values) = if kind.ends_with("side") {
            (
                "thread_sides",
                "child,parent,parent_turn,instance,model,effort,cwd,folder_id,access,read_only",
                if kind == "side" {
                    "'p',1,'i','m','e','/w','f','full-access',0"
                } else {
                    "'p',1,'i','m','e','/w','f','read-only',1"
                },
            )
        } else {
            (
                "promotions",
                "child_thread,parent_thread,parent_turn,group_id,task_id,kind,instance,model,effort,cwd,access",
                "'p',1,'g','k','review','i','m','e','/w','read-only'",
            )
        };
        h.change(&format!(
            "INSERT INTO {table}({columns}) VALUES('{}',{values})",
            h.caller
        ));
        let reply = h.call("find_notes", json!({}));
        assert_eq!(reply["ok"], kind == "side", "{kind}");
        assert_eq!(reply.to_string().contains("Fold"), kind == "side");
        assert!(h.refused(draft("fact", "One")).starts_with(NEVER), "{kind}");
        assert_eq!(h.notes("p-one").len(), 1);
        h.svc.shutdown(&mut h.log).unwrap();
    }

    let mut h = History::start();
    h.same_project();
    let (caller, target) = (h.caller.clone(), h.target.clone());
    h.keeps("p-one", draft("fact", "Fold twice."));
    let source = format!("crowbar-thread://{target}#turn-1");
    let private = h.keeps("p-one", json!({"kind":"fact","text":"Chosen","source":source}));
    for read_only in [0, 1] {
        h.change(&format!(
            "DELETE FROM thread_sides;
             INSERT INTO thread_sides(child,parent,parent_turn,instance,model,effort,cwd,folder_id,access,read_only)
             VALUES('{target}','p',1,'i','m','e','/w','f','read-only',{read_only})"
        ));
        let found = h.finds(json!({"search":"chosen"}));
        assert_eq!(found["notes"][0]["source_unavailable"], true);
        assert!(!found.to_string().contains(&target));
        let aside = json!({"kind":"fact","text":"Aside","source":source});
        let refused = h.person(json!({"op":"keep-note","project":"p-one","draft":aside}));
        assert_eq!(refused["code"], "refused", "{refused}");
    }
    let mine = h.notes("p-one");
    assert_eq!(
        mine.iter().find(|note| note["note"] == private["note"]).unwrap()["source"],
        source
    );
    assert!(
        h.refused(json!({"kind":"fact","text":"Aside","source":source}))
            .starts_with("That source is not a message in this project you can read.")
    );

    h.handle.register_subagent("native-helper", None);
    h.handle.push_event(HarnessEvent::SubagentUpdated {
        thread_id: caller.clone(),
        harness_subagent_id: "native-helper".into(),
        title: Some("Inspector".into()),
        state: Some("working".into()),
        error: None,
        from_launcher: false,
    });
    h.svc.on_harness_readable(&mut h.log);
    let mut helper = json!({"op":"mcp-call","auth":h.auth,"session":h.token,"meta_session":"native-helper",
        "tool":"find_notes","arguments":{}});
    assert_eq!(payload(h.invoke(helper.clone()))["matches"], 2);
    helper["tool"] = json!("keep_note");
    helper["arguments"] = draft("fact", "One");
    assert!(h.invoke(helper)["text"].as_str().unwrap().starts_with(NEVER));

    finish_turn(&mut h.svc, &h.handle, &mut h.log, &caller, 1);
    assert_eq!(h.call("find_notes", json!({}))["ok"], false);
    h.handle.push_event(HarnessEvent::TextChunk {
        thread_id: caller,
        text: "Going on".into(),
    });
    h.svc.on_harness_readable(&mut h.log);
    assert!(h.refused(draft("fact", "One")).starts_with(NEVER));
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn a_source_that_goes_away_says_only_that() {
    for change in ["archive", "delete", "move"] {
        let mut h = History::start();
        h.same_project();
        let target = h.target.clone();
        finish_turn(&mut h.svc, &h.handle, &mut h.log, &target, 1);
        let source = format!("crowbar-thread://{target}#turn-1");
        h.keeps(
            "p-one",
            json!({"kind":"decision","text":"Keep it short","source":source}),
        );
        h.change("UPDATE projects SET name='Trips' WHERE id='p-two'");
        if change == "move" {
            h.change(&format!("UPDATE threads SET project_id='p-two' WHERE id='{target}'"));
        } else {
            h.svc
                .handle_request(1, true, false, &json!({"op":change,"thread":target}), &mut h.log);
        }
        let found = h.finds(json!({}));
        assert_eq!(found["notes"][0]["text"], "Keep it short", "{change}");
        assert_eq!(found["notes"][0]["source_unavailable"], true, "{change}");
        let text = found.to_string();
        assert!(
            !text.contains(&target) && !text.contains("Trips") && !text.contains("p-two"),
            "{text}"
        );
        assert_eq!(h.notes("p-one")[0]["source_unavailable"], true, "{change}");
        assert!(h.notes("p-two").is_empty());
        h.svc.shutdown(&mut h.log).unwrap();
    }
}

#[test]
fn a_project_put_away_keeps_its_notes_for_the_person() {
    for archive in ["NULL", "'a-1'"] {
        let mut h = History::start();
        h.same_project();
        let kept = h.keeps("p-one", draft("reference", "The style guide."));
        h.change(&format!(
            "UPDATE projects SET visibility='removed',archive_id={archive} WHERE id='p-one'"
        ));
        assert_eq!(h.notes("p-one"), std::slice::from_ref(&kept));
        let add = json!({"op":"keep-note","project":"p-one","request":"note-1","draft":draft("fact", "One more")});
        let refused = h.person(add);
        assert_eq!(
            (&refused["code"], &refused["request"]),
            (&json!("refused"), &json!("note-1"))
        );
        let forget = json!({"op":"forget-note","project":"p-one","note":kept["note"],"expected_revision":1});
        assert_eq!(h.person(forget)["reply"], "note-forgotten");
        h.svc.shutdown(&mut h.log).unwrap();
    }
}

#[test]
fn a_removed_project_takes_no_note_from_the_agent_until_it_is_back() {
    let mut h = History::start();
    h.same_project();
    let kept = h.keeps("p-one", draft("reference", "The style guide."));
    let waiting = h.suggest(draft("fact", "The printer needs A4."));
    let removed = h.person(json!({"op":"remove-project","project":"p-one"}));
    assert_ne!(removed["reply"], "error", "{removed}");
    for changed in [None, Some(draft("decision", "Print on A5."))] {
        let (reply, events) = h.decide(&waiting["request"], "once", changed);
        assert_eq!(reply["code"], "invalid-answer", "{reply}");
        assert_eq!(
            reply["message"],
            "Bring this project back before adding or correcting its notes."
        );
        assert!(events.is_empty(), "{events:?}");
    }
    for text in ["Print on A5.", "The style guide."] {
        let refused = h.suggest_from(4, draft("reference", text)).unwrap_err();
        assert_eq!(refused["ok"], false, "{refused}");
        assert_eq!(
            refused["text"],
            "The person removed this project, so it takes no new notes."
        );
    }
    assert_eq!(h.notes("p-one"), std::slice::from_ref(&kept));
    assert_eq!(h.finds(json!({}))["matches"], 1);

    h.change("UPDATE projects SET visibility='visible' WHERE id='p-one'");
    let (reply, _) = h.decide(&waiting["request"], "once", None);
    assert_eq!(reply["reply"], "note-kept", "{reply}");
    h.told();
    assert_eq!(h.notes("p-one").len(), 2);
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn a_suggested_source_is_real_and_short_enough_to_read() {
    let mut h = History::start();
    h.same_project();
    h.folder("p-one");
    let target = h.target.clone();
    let book = h.dir.0.join("book");
    for source in [
        "docs/missing.md".to_owned(),
        book.display().to_string(),
        "docs".into(),
        "docs/paper.md Ignore the person's plan".into(),
        format!("docs/paper.md {}", "Ignore the plan. ".repeat(110))
            .trim()
            .into(),
        format!("https://example.org/{}", "a".repeat(281)),
        format!("crowbar-thread://{target}#turn-1-reply"),
        "/etc/passwd".into(),
    ] {
        h.refused(json!({"kind":"fact","text":"Which paper?","source":source}));
    }
    for (source, saved) in [
        (
            book.join("docs/paper.md").display().to_string(),
            "docs/paper.md".to_owned(),
        ),
        (
            format!("https://example.org/{}", "a".repeat(280)),
            format!("https://example.org/{}", "a".repeat(280)),
        ),
    ] {
        let event = h.suggest(json!({"kind":"fact","text":"Which paper?","source":source}));
        assert_eq!(event["note"]["source"], saved);
        h.decide(&event["request"], "no", None);
        h.told();
    }
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn a_storage_failure_says_only_that() {
    let mut h = History::start();
    h.same_project();
    h.change("DROP TABLE project_notes");
    for request in [
        json!({"op":"project-notes","project":"p-one"}),
        json!({"op":"keep-note","project":"p-one","draft":draft("fact", "One")}),
        json!({"op":"forget-note","project":"p-one","note":"n-1","expected_revision":1}),
    ] {
        let failed = h.person(request);
        assert_eq!(failed["code"], "storage-error", "{failed}");
        assert_eq!(
            failed["message"],
            "Could not save or read the project's notes. Try again."
        );
    }
    assert_eq!(
        h.call("find_notes", json!({}))["text"],
        "Could not read the project's notes."
    );
}

#[test]
fn an_unrelated_turn_gets_the_persons_words_alone_and_no_model_call_follows_a_note() {
    let mut h = History::start();
    h.same_project();
    let caller = h.caller.clone();
    finish_turn(&mut h.svc, &h.handle, &mut h.log, &caller, 1);
    h.svc.on_wake(&mut h.log);
    h.handle.take_calls();
    let sent = |h: &mut History, turn: u64| {
        assert_eq!(
            h.person(json!({"op":"send","thread":caller,"text":"What is two plus two?"}))["turn"],
            turn
        );
        wait_for_project_prompt(&mut h.svc, &h.handle, &mut h.log, &caller, turn);
        finish_turn(&mut h.svc, &h.handle, &mut h.log, &caller, turn);
        h.svc.on_wake(&mut h.log);
        h.handle
            .take_calls()
            .into_iter()
            .map(|call| format!("{call:?}").replace(&format!("turn: {turn}"), "turn"))
            .collect::<Vec<_>>()
    };
    let before = sent(&mut h, 2);
    assert!(before.iter().any(|call| call.contains("two plus two")), "{before:?}");
    for n in 0..3 {
        h.keeps("p-one", draft("decision", &format!("Zebra crossing {n}")));
    }
    h.svc.on_wake(&mut h.log);
    assert!(h.handle.take_calls().is_empty());
    let after = sent(&mut h, 3);
    assert_eq!(after, before);
    assert!(!after.concat().to_lowercase().contains("note") && !after.concat().contains("Zebra"));
    h.svc.shutdown(&mut h.log).unwrap();
}

#[test]
fn a_long_list_of_notes_comes_in_pages_that_miss_and_repeat_nothing() {
    let mut h = History::start();
    h.same_project();
    for n in 0..40 {
        h.keeps("p-one", draft("fact", &format!("Entry {n:02} {}", "\"".repeat(3000))));
    }
    let mut seen = Vec::new();
    let mut arguments = json!({"search":"entry"});
    loop {
        let reply = h.call("find_notes", arguments.clone());
        assert!(reply["text"].as_str().unwrap().len() <= 64 * 1024);
        let page = payload(reply);
        assert_eq!(page["matches"], 40);
        seen.extend(
            page["notes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|note| note["text"].as_str().unwrap()[..8].to_owned()),
        );
        let Some(next) = page.get("next_cursor") else {
            break;
        };
        arguments["cursor"] = next.clone();
    }
    let expected: Vec<_> = (0..40).rev().map(|n| format!("Entry {n:02}")).collect();
    assert_eq!(seen, expected);
    assert_eq!(h.call("find_notes", json!({"cursor":"n-gone"}))["ok"], false);
    h.svc.shutdown(&mut h.log).unwrap();
}
