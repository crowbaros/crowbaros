use super::*;

const READS: &str = "read-only+never";
const WRITES: &str = "unrestricted";

fn parent_of_codex(mode: &str) -> Pair {
    let mut pair = Pair::build(mode, None, |store, harness, fulcrum, dir, log| {
        let mut service = Service::new(
            store,
            Some(HarnessConfig {
                kind: HarnessKind::OpenCode,
                ..fake_config()
            }),
            Box::new(harness.factory()),
            None,
            Some(fulcrum.sock.clone()),
            dir.0.join("tool.sock"),
            DEFAULT_IDLE_TIMEOUT,
            DEFAULT_STOP_TIMEOUT,
            DEFAULT_WAKE_QUIET,
            DEFAULT_DISCOVERY_DEBOUNCE,
        );
        add_codex(&mut service, log, "codex");
        service
    });
    offer_models(&mut pair, "codex");
    pair.harness.take_calls();
    pair
}

fn add_codex(service: &mut Service, log: &mut Log, id: &str) {
    let add = json!({"op":"add-instance","instance":{"id":id,"name":id,"kind":"codex","program":"/bin/true"}});
    let added = service.handle_request(10, true, false, &add, log).reply.unwrap();
    assert_eq!(added["reply"], "instance", "{added}");
    catalog::settle_instances(service, log);
}

fn assignment(brief: &str) -> Value {
    json!({"instance":"codex","model":MODEL,"effort":"high","brief":brief})
}

fn delegate(pair: &mut Pair, key: &str, assignments: &[Value]) -> Value {
    let call = tool(pair, "main", "delegate", json!({"key":key,"assignments":assignments}));
    let reply = pair.response(&call);
    assert_eq!(reply["ok"], true, "{reply}");
    serde_json::from_str(reply["text"].as_str().unwrap()).unwrap()
}

fn mixed(pair: &mut Pair) -> [String; 2] {
    let mut reader = assignment("Read the pages.");
    reader["access"] = json!("commands");
    let receipt = delegate(pair, "mixed", &[assignment("Fix the pages."), reader]);
    [0, 1].map(|index| receipt["tasks"][index]["child"].as_str().unwrap().to_owned())
}

fn open(working: &mut Working, thread: &str, session: &str, mode: &str) {
    open_on(working, thread, session, mode, MODEL);
}

pub(super) fn open_on(working: &mut Working, thread: &str, session: &str, mode: &str, model: &str) {
    open_offering(working, thread, session, mode, model, one_model_catalog(model));
}

pub(super) fn open_offering(
    working: &mut Working,
    thread: &str,
    session: &str,
    mode: &str,
    model: &str,
    catalog: ModelCatalog,
) {
    let pair = &mut working.pair;
    offer_high(pair, session);
    drive_harness_start(&mut pair.service, &mut pair.log, thread);
    pair.harness.set_session_mode(session, mode);
    pair.harness.buffer_events(thread, [HarnessEvent::Initialized]);
    pair.service.on_harness_readable(&mut pair.log);
    pair.selected(HarnessEvent::SessionReady {
        thread_id: thread.into(),
        session_id: session.into(),
        afresh: false,
        catalog: Some(catalog),
        current_model: Some(model.into()),
    });
    if mode == "auto" {
        pair.selected(HarnessEvent::ModeSet {
            thread_id: thread.into(),
            turn: Some(1),
        });
    }
}

fn prompted(working: &Working, thread: &str) -> bool {
    let calls = working.pair.harness.calls();
    calls
        .iter()
        .any(|call| matches!(call, RecordedCall::SendPrompt { thread_id, .. } if thread_id == thread))
}

#[test]
fn each_member_of_a_group_gets_its_own_access_and_the_check_that_goes_with_it() {
    let mut pair = parent_of_codex("full-access");
    let [writer, reader] = mixed(&mut pair);
    let mut working = Working {
        parent: pair.caller.clone(),
        pair,
        child: writer.clone(),
    };
    for (thread, mode, limit) in [(&writer, WRITES, "parent"), (&reader, READS, "commands")] {
        assert_eq!(working.text("SELECT mode FROM threads WHERE id=?1", thread), mode);
        assert_eq!(
            working.text(
                "SELECT limited_to||' '||access FROM tasks WHERE child_thread=?1",
                thread
            ),
            format!("{limit} {mode}")
        );
        open(&mut working, thread, limit, mode);
        let prompt = working.prompt_in(thread, 1).unwrap();
        assert!(prompt.contains("<delegated-task>"), "{prompt}");
        assert_eq!(
            prompt.contains("You have the parent’s access"),
            limit == "parent",
            "{prompt}"
        );
        let checked = "SELECT CASE WHEN started_from IS NULL THEN '' ELSE 'checked' END FROM turns WHERE thread_id=?1";
        assert_eq!(working.text(checked, thread), "checked", "{limit}");
    }
}

#[test]
fn a_change_just_before_the_brief_stops_every_member_it_reaches() {
    for (change, writer_gets, reader_gets) in [
        ("less access", false, true),
        ("unknown access", false, false),
        ("another folder", false, false),
        ("project limits", false, false),
    ] {
        let mut pair = parent_of_codex("full-access");
        let original_limits = if change == "project limits" {
            let rules = json!([{"folder":pair.project,"allowed":["fake","codex"]}]);
            let set = json!({"op":"set-project-delegation","expected":[],"projects":rules});
            let reply = pair
                .service
                .handle_request(PERSON, true, false, &set, &mut pair.log)
                .reply
                .unwrap_or_else(|| project_reply(&mut pair.service, &mut pair.log, PERSON));
            assert_eq!(reply["reply"], "ok", "{reply}");
            Some(rules)
        } else {
            None
        };
        let [writer, reader] = mixed(&mut pair);
        let mut working = Working {
            parent: pair.caller.clone(),
            pair,
            child: writer.clone(),
        };
        open(&mut working, &writer, "writer", WRITES);
        open(&mut working, &reader, "reader", READS);
        let parent = working.parent.clone();
        let columns = |working: &Working, set: &str| {
            let change = format!("UPDATE threads SET {set} WHERE id=?1");
            working.pair.db.execute(&change, [&parent]).unwrap();
        };
        match change {
            "less access" => {
                working.pair.harness.set_session_mode("main", "ask-first");
                columns(&working, "mode='ask-first'");
            }
            "unknown access" => columns(&working, "mode='configured'"),
            "another folder" => columns(&working, "cwd='/var'"),
            _ => {
                let expected = original_limits.expect("project limits initialized");
                let limits = json!({"op":"set-project-delegation","expected":expected,
                    "projects":[{"folder":working.pair.project,"allowed":["fake"]}]});
                let reply = working
                    .pair
                    .service
                    .handle_request(PERSON, true, false, &limits, &mut working.pair.log)
                    .reply
                    .expect("existing project limit update is synchronous");
                assert_eq!(reply["reply"], "ok", "{reply}");
            }
        }
        for (thread, gets) in [(&reader, reader_gets), (&writer, writer_gets)] {
            let sent = working.prompt_in(thread, 1).is_some();
            assert_eq!(sent, gets, "{change} {thread}");
            assert_eq!(prompted(&working, thread), gets, "{change}");
        }
    }
}

#[test]
fn every_member_that_can_write_is_told_which_files_it_may_share() {
    let mut pair = parent_of_codex("full-access");
    let named = |name: &str| {
        let mut one = assignment("Fix the pages.");
        one["purpose"] = json!(name);
        one["files"] = json!(["pages.md"]);
        one["workspace"] = json!({"type":"root"});
        one
    };
    let receipt = delegate(&mut pair, "shared", &[named("One"), named("Two"), named("Three")]);
    let names = ["One", "Two", "Three"];
    for (index, member) in receipt["tasks"].as_array().unwrap().iter().enumerate() {
        let shared = member["overlaps"].to_string();
        for (other, name) in names.iter().enumerate() {
            assert_eq!(shared.contains(name), other != index, "{name} {member}");
        }
        assert!(shared.contains("pages.md"), "{member}");
    }
}

#[test]
fn a_parent_that_must_ask_can_have_another_harness_read_and_hear_what_it_found() {
    let mut pair = parent_of_codex("ask-first");
    let mut request = json!({"op":"delegate","thread":pair.caller,"turn":1,"key":"read","assignments":[assignment("Read the pages.")]});
    request["assignments"][0]["access"] = json!("commands");
    let by_person = |pair: &mut Pair, request: &Value| {
        pair.service
            .handle_request(PERSON, true, false, request, &mut pair.log)
            .reply
            .unwrap_or_else(|| project_reply(&mut pair.service, &mut pair.log, PERSON))
    };
    let mut needs_all = request.clone();
    needs_all["key"] = json!("write");
    needs_all["assignments"][0]["access"] = json!("parent");
    let refusal = by_person(&mut pair, &needs_all);
    assert_eq!(refusal["code"], "refused", "{refusal}");
    assert!(
        refusal["message"]
            .as_str()
            .unwrap()
            .contains("needs the parent’s access"),
        "{refusal}"
    );
    let receipt = by_person(&mut pair, &request);
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let child = receipt["tasks"][0]["child"].as_str().unwrap().to_owned();
    let mut working = Working {
        parent: pair.caller.clone(),
        pair,
        child: child.clone(),
    };
    open(&mut working, &child, "reader", READS);
    assert!(working.prompt_in(&child, 1).is_some());
    working.pair.harness.push_event(HarnessEvent::TextChunk {
        thread_id: child.clone(),
        text: "Twelve pages".into(),
    });
    working.end(&child, 1);
    let parent = working.parent.clone();
    working.end(&parent, 1);
    let results = working.prompt_in(&parent, 2).unwrap();
    assert!(results.contains("Twelve pages"), "{results}");
}

#[test]
fn a_member_refused_at_any_point_of_the_check_leaves_the_others_to_start() {
    for checks in 0..3 {
        let mut pair = parent_of_codex("full-access");
        add_codex(&mut pair.service, &mut pair.log, "second");
        let beside = thread_on(&mut pair, "second");
        offer(&mut pair, &beside, MODEL);
        let members = ["codex", "second"].map(|instance| {
            let mut one = assignment("Read the pages.");
            one["instance"] = json!(instance);
            one["access"] = json!("commands");
            one
        });
        let call = tool(&pair, "main", "delegate", json!({"key":"read","assignments":members}));
        let idle = pair.service.wait_poll_fds().len();
        let mut reply = pair.begin(&call);
        for _ in 0..checks {
            assert!(reply.is_none(), "{checks} {reply:?}");
            reply = after_one_check(&mut pair, idle);
        }
        offer(&mut pair, &beside, "newer");
        assert_eq!(reply.is_some(), checks == 2, "{checks} {reply:?}");
        let reply = reply.unwrap_or_else(|| pair.next());
        assert_eq!(reply["ok"], true, "{checks} {reply}");
        let receipt: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
        assert!(receipt["tasks"][0]["child"].is_string(), "{checks} {receipt}");
        assert_eq!(
            receipt["tasks"][1]["child"].is_string(),
            checks == 2,
            "{checks} {receipt}"
        );
    }
}

fn thread_on(pair: &mut Pair, instance: &str) -> String {
    let send = json!({"op":"send","text":"Look","cwd":pair.project,"mode":READS,"instance":instance});
    let reply = person(pair, &send);
    assert_eq!(reply["reply"], "sent", "{reply}");
    let thread = reply["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(
        &mut pair.service,
        &pair.harness,
        &mut pair.log,
        &thread,
        "beside",
        READS,
    );
    wait_for_project_prompt(&mut pair.service, &pair.harness, &mut pair.log, &thread, 1);
    thread
}

fn offer(pair: &mut Pair, thread: &str, model: &str) {
    let mut catalog = one_model_catalog(model);
    let high = EffortOption {
        id: "high".into(),
        name: "High".into(),
    };
    catalog.efforts.insert(model.into(), vec![high]);
    pair.selected(HarnessEvent::CatalogUpdated {
        thread_id: thread.to_owned(),
        catalog: Some(catalog),
        current_model: None,
        current_mode: None,
        effort_changed: false,
    });
}

fn after_one_check(pair: &mut Pair, idle: usize) -> Option<Value> {
    let mut waiting: Vec<_> = pair.service.wait_poll_fds()[idle..]
        .iter()
        .map(|&fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        })
        .collect();
    assert!(crowbar_lever::sys::poll(&mut waiting, 3000).unwrap() > 0);
    let effects = pair.service.on_wake(&mut pair.log);
    effects
        .replies
        .into_iter()
        .find(|reply| reply.peer_id == TOOL)
        .map(|reply| reply.message)
}

#[test]
fn a_continued_child_that_can_no_longer_take_work_leaves_the_others_to_start() {
    for checks in 0..2 {
        let (mut working, child) = idle_reader();
        let mut again = assignment("Count the pages.");
        again["continue_child"] = json!(child);
        let mut fresh = assignment("Read the notes.");
        fresh["access"] = json!("commands");
        let pair = &mut working.pair;
        let call = tool(
            pair,
            "main",
            "delegate",
            json!({"key":"pair","assignments":[again, fresh]}),
        );
        let idle = pair.service.wait_poll_fds().len();
        assert!(pair.begin(&call).is_none());
        if checks == 1 {
            assert!(after_one_check(pair, idle).is_none());
        }
        let away = "UPDATE threads SET cwd='/var' WHERE id=?1";
        pair.db.execute(away, [&child]).unwrap();
        let reply = pair.next();
        assert_eq!(reply["ok"], true, "{checks} {reply}");
        let receipt: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
        let refusal = receipt["tasks"][0]["refusal"].as_str().unwrap_or_default();
        assert!(refusal.starts_with("Choose an idle child"), "{checks} {receipt}");
        assert!(receipt["tasks"][1]["child"].is_string(), "{checks} {receipt}");
    }
}

#[test]
fn a_continued_child_keeps_its_own_access_and_way_of_talking() {
    let (mut working, child) = idle_reader();
    let again = |fields: Value| {
        let mut again = assignment("Count the pages.");
        again["continue_child"] = json!(child);
        for (field, value) in fields.as_object().unwrap() {
            again[field] = value.clone();
        }
        again
    };
    for (key, assignment, messages, reason) in [
        (
            "more",
            again(json!({"access":"parent"})),
            false,
            "This child can only read.",
        ),
        (
            "other",
            again(json!({"access":"files-only"})),
            false,
            "This child can only read.",
        ),
        (
            "talk",
            again(json!({})),
            true,
            "This child can’t change how it exchanges messages.",
        ),
    ] {
        let mut arguments = json!({"key":key,"assignments":[assignment]});
        if messages {
            arguments["messages"] = json!(true);
        }
        let call = tool(&working.pair, "main", "delegate", arguments);
        refused(&working.pair.response(&call), reason);
    }
    let call = tool(
        &working.pair,
        "main",
        "delegate",
        json!({"key":"same","assignments":[again(json!({"access":"commands"}))]}),
    );
    assert_eq!(accepted(&working.pair.response(&call)), child);
}

fn idle_reader() -> (Working, String) {
    let mut pair = parent_of_codex("full-access");
    let mut reader = assignment("Read the pages.");
    reader["access"] = json!("commands");
    let call = tool(&pair, "main", "delegate", json!({"key":"read","assignments":[reader]}));
    let child = accepted(&pair.response(&call));
    let mut working = Working {
        parent: pair.caller.clone(),
        pair,
        child: child.clone(),
    };
    open(&mut working, &child, "reader", READS);
    assert!(working.prompt_in(&child, 1).is_some());
    working.end(&child, 1);
    let account = format!("codex:{}", "a".repeat(64));
    let bind = "UPDATE threads SET session_continuation_key=?2 WHERE id=?1";
    working.pair.db.execute(bind, [&child, &account]).unwrap();
    (working, child)
}

#[test]
fn a_continued_child_is_judged_by_what_its_session_can_do() {
    let choice = json!({"instance":"codex","name":"Codex","model":MODEL,"effort":"high","access":"files-only"});
    for (parent_mode, chosen, says) in [
        ("ask-first", None, "Access: Read-only commands"),
        (
            "full-access",
            Some(&choice),
            "This is more than you chose for it: Files only",
        ),
    ] {
        let (mut working, child) = idle_reader();
        let parent = working.parent.clone();
        if let Some(choice) = chosen {
            let choose = "UPDATE turns SET delegate=?2 WHERE thread_id=?1";
            let choice = choice.to_string();
            working.pair.db.execute(choose, [&parent, &choice]).unwrap();
        }
        working.reports(&parent, "main", parent_mode);
        let mut again = assignment("Count the pages.");
        again["continue_child"] = json!(child);
        let arguments = json!({"key":"again","assignments":[again]});
        let call = tool(&working.pair, "main", "delegate", arguments);
        let card = asked(&mut working.pair, &call);
        let detail = card["detail"].as_str().unwrap();
        assert!(detail.contains(says), "{parent_mode}: {detail}");
        assert_eq!(working.pair.answer(&card, "once")["reply"], "ok");
        assert_eq!(accepted(&working.pair.next()), child);
        let kept = "SELECT group_concat(DISTINCT limited_to) FROM tasks WHERE child_thread=?1";
        assert_eq!(working.text(kept, &child), "commands");
    }
}

#[test]
fn a_child_that_only_reads_stays_that_way_when_it_is_given_work() {
    let (mut working, child) = idle_reader();
    let give = |pair: &Pair, key: &str, files: Value| {
        let mut again = assignment("Count the pages.");
        again["continue_child"] = json!(child);
        again["files"] = files;
        tool(pair, "main", "delegate", json!({"key":key,"assignments":[again]}))
    };
    let call = give(&working.pair, "files", json!(["pages.md"]));
    refused(&working.pair.response(&call), "could only read");
    let call = give(&working.pair, "again", json!([]));
    assert_eq!(accepted(&working.pair.response(&call)), child);
    open(&mut working, &child, "reader", READS);
    let prompt = working.prompt_in(&child, 2).unwrap();
    assert!(prompt.starts_with("Count the pages."), "{prompt}");
    assert!(prompt.contains("can’t write, not even temporary files"), "{prompt}");
    let given = "SELECT group_concat(limited_to||' '||access) FROM tasks WHERE child_thread=?1";
    assert_eq!(
        working.text(given, &child),
        format!("commands {READS},commands {READS}")
    );
    assert_eq!(working.mode(), READS);
}
