use super::*;
use std::fs;
use std::os::unix::fs::symlink;

impl Caller {
    fn person(&mut self, op: Value) -> Value {
        self.svc
            .handle_request(13, true, false, &op, &mut self.log)
            .reply
            .unwrap_or_else(|| wait_for_peer_reply(&mut self.svc, &mut self.log, 13))
    }

    fn set_limits(&mut self, projects: Value) {
        let expected = &self.svc.settings_snapshot().project_capabilities;
        let reply = self.person(json!({"op":"set-project-capabilities","expected":expected,"projects":projects}));
        assert_eq!(reply["reply"], "capability-status", "{reply}");
        assert_eq!(reply["project_capabilities"], projects);
    }

    fn make_cloud_default(&mut self, url: &str) {
        let added = self.person(json!({"op":"add-provider","provider":{
            "id":"cloud","name":"Cloud","kind":"openai-images","base_url":url
        }}));
        assert_eq!(added["reply"], "capability-status", "{added}");
        let status = self.person(json!({"op":"set-capabilities","capabilities":{
            "image_generation":{"mode":"provider","provider":"cloud"}
        }}));
        assert_eq!(status["image_generation"]["resolved"]["provider"], "cloud", "{status}");
    }

    fn image_tool(&mut self) -> Option<Value> {
        let op = json!({"op":"mcp-list-tools","auth":self.call["auth"]});
        let result = self.svc.handle_request(14, false, true, &op, &mut self.log);
        let reply = result
            .reply
            .unwrap_or_else(|| wait_for_peer_reply(&mut self.svc, &mut self.log, 14));
        assert_eq!(reply["reply"], "mcp-tools", "{reply}");
        reply["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "generate_image")
            .cloned()
    }

    fn checked(&mut self, arguments: Value) -> RequestOutcome {
        let mut outcome = self.generate(arguments);
        let deadline = Instant::now() + Duration::from_secs(4);
        while outcome.reply.is_none() && !outcome.broadcasts.iter().any(|b| b.message["event"] == "request") {
            assert!(Instant::now() < deadline, "no card or bridge reply");
            let effects = self.svc.on_wake(&mut self.log);
            outcome.broadcasts.extend(effects.broadcasts);
            outcome.reply = effects
                .replies
                .into_iter()
                .find(|r| r.peer_id == PEER)
                .map(|r| r.message);
            std::thread::sleep(Duration::from_millis(2));
        }
        outcome
    }

    fn refused(&mut self, arguments: Value) -> String {
        let outcome = self.checked(arguments);
        assert!(!outcome.broadcasts.iter().any(|b| b.message["event"] == "request"));
        let reply = outcome.reply.unwrap();
        assert_eq!(reply["reply"], "mcp-result", "{reply}");
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(self.keyring.read_count(), 0);
        let text = reply["text"].as_str().unwrap();
        assert!(!text.contains(self.dir.0.to_str().unwrap()));
        text.to_owned()
    }
}

#[test]
fn the_agent_artwork_offer_respects_enclosing_rules_and_rechecks_the_turn_after_lookup() {
    let (local, endpoint) = unused_destination();
    let (cloud, other) = unused_destination();
    let mut caller = Caller::in_folder("ask-first", &endpoint, |root| {
        let nested = root.join("private/work");
        fs::create_dir_all(&nested).unwrap();
        symlink("private", root.join("alias")).unwrap();
        (
            nested,
            json!([{"folder":root.join("alias"),"image_generation":{"mode":"provider","provider":"local","model":"ink"}}]),
        )
    });
    caller.make_cloud_default(&other);
    let op = json!({"op":"thread-image-status","thread":caller.thread});
    let ask = |c: &mut Caller| c.svc.handle_thread_request(45, true, &c.thread, &op, &mut c.log).reply;
    let wait = |c: &mut Caller| wait_for_peer_reply(&mut c.svc, &mut c.log, 45);
    let offered = ask(&mut caller).unwrap_or_else(|| wait(&mut caller));
    assert_eq!(offered["target"]["provider"], "local", "{offered}");
    assert_eq!(offered["target"]["model"], "ink");
    assert_eq!(offered["endpoint"], endpoint);
    assert!(!offered.to_string().contains(&other));
    assert!(!offered.to_string().contains(caller.dir.0.to_str().unwrap()));
    caller.set_limits(json!([{"folder":caller.dir.0.join("alias"),"image_generation":{"mode":"off"}}]));
    let off = ask(&mut caller).unwrap_or_else(|| wait(&mut caller));
    assert_eq!(off, json!({"reply":"thread-image-status","state":"off"}));
    assert!(ask(&mut caller).is_none());
    caller.change_mode(true);
    let denied = wait(&mut caller);
    assert!(denied["target"].is_null());
    assert!(
        denied["state"] == "unavailable" || denied["code"] == "unauthorized",
        "{denied}"
    );
    assert_eq!(caller.keyring.read_count(), 0);
    assert!(local.accept().is_err() && cloud.accept().is_err());
}

#[test]
fn mcp_checks_enclosing_alias_before_approval_and_routes_the_verified_model_to_the_worker() {
    let (cloud, other) = unused_destination();
    let (url, gate, server) = slow_fixture_server(sample_png(16, 16));
    let mut caller = Caller::in_folder("ask-first", &url, |root| {
        let draft = root.join("book/draft");
        fs::create_dir_all(&draft).unwrap();
        symlink("book", root.join("alias")).unwrap();
        (
            draft,
            json!([{"folder":root.join("alias"),"image_generation":{"mode":"provider","provider":"local","model":"ink"}}]),
        )
    });
    caller.make_cloud_default(&other);
    caller.set_limits(json!([
        {"folder":caller.dir.0.join("alias"),"image_generation":{"mode":"provider","provider":"local","model":"ink"}},
        {"folder":caller.dir.0.join("book/draft"),"image_generation":{"mode":"allow","providers":["cloud","local"]}}
    ]));
    assert!(caller.image_tool().is_some());
    for request in [
        json!({"prompt":"draw","provider":"cloud"}),
        json!({"prompt":"draw","backend":"provider","provider":"cloud"}),
        json!({"prompt":"draw","model":"other"}),
        json!({"prompt":"draw","provider":"local","model":"other"}),
    ] {
        let reason = caller.refused(request);
        assert!(reason.contains("project"), "{reason}");
    }
    let route = caller.person(json!({"op":"project-capability-status","scope":{"thread":caller.thread}}));
    assert_eq!(route["resolved"]["provider"], "local", "{route}");
    assert_eq!(route["resolved"]["model"], "ink");
    let outcome = caller.checked(json!({"prompt":"draw"}));
    let (request, detail) = caller.approval(&outcome);
    assert!(detail.contains("Local pictures (local)") && detail.contains("ink"));
    assert!(!detail.contains("Cloud"));
    assert_eq!(caller.keyring.read_count(), 0);
    gate.0.lock().unwrap().1 = true;
    let reply = caller.answer(&request, "once");
    assert_eq!(reply["ok"], true, "{reply}");
    server.join().unwrap();
    assert_eq!(caller.record()["model"], "ink");
    assert_eq!(caller.record()["provider"], "local");
    assert_eq!(caller.keyring.read_count(), 1);
    assert!(cloud.accept().is_err());
    caller.check_private();
}

#[test]
fn off_applies_through_a_link_that_leaves_a_parent_even_for_full_access_and_explicit_overrides() {
    let (server, url) = unused_destination();
    for mode in ["ask-first", "full-access"] {
        let mut caller = Caller::in_folder(mode, &url, |root| {
            fs::create_dir(root.join("private")).unwrap();
            fs::create_dir(root.join("public")).unwrap();
            symlink("../public", root.join("private/out")).unwrap();
            symlink("private/out", root.join("through")).unwrap();
            (
                root.join("through"),
                json!([{"folder":root.join("private"),"image_generation":{"mode":"off"}}]),
            )
        });
        let route = caller.person(json!({"op":"project-capability-status","scope":{"thread":caller.thread}}));
        assert_eq!(route["state"], "off", "{route}");
        assert!(caller.image_tool().is_none());
        for request in [
            json!({"prompt":"draw"}),
            json!({"prompt":"draw","provider":"local","model":"ink"}),
        ] {
            assert!(caller.refused(request).contains("off"));
        }
        assert!(server.accept().is_err());
    }
}

#[test]
fn mcp_rechecks_folders_and_settings_after_approval_and_before_touching_the_provider() {
    let (server, url) = unused_destination();
    for change in ["missing", "retarget", "new-limit", "reload"] {
        let mut caller = Caller::in_folder("ask-first", &url, |root| {
            let limits = if change == "new-limit" {
                json!([])
            } else {
                json!([{"folder":root,"image_generation":{"mode":"allow","providers":["local"]}}])
            };
            (root.to_owned(), limits)
        });
        let alias = caller.dir.0.join("limited");
        fs::create_dir(caller.dir.0.join("elsewhere")).unwrap();
        symlink("elsewhere", &alias).unwrap();
        let limit = json!([{"folder":alias,"image_generation":{"mode":"off"}}]);
        if change != "new-limit" {
            caller.set_limits(limit.clone());
        }
        let outcome = caller.checked(json!({"prompt":"draw","provider":"local"}));
        let (request, _) = caller.approval(&outcome);
        match change {
            "new-limit" => caller.set_limits(json!([{"folder":caller.dir.0,"image_generation":{"mode":"off"}}])),
            "reload" => {
                let mut settings = caller.svc.settings_snapshot().clone();
                settings.project_capabilities[0].folder = caller.dir.0.to_str().unwrap().to_owned();
                write_settings_file(&caller.dir.0.join("lever.json"), &settings).unwrap();
                caller.svc.on_settings_changed(&mut caller.log);
            }
            _ => {
                fs::remove_file(&alias).unwrap();
                if change == "retarget" {
                    symlink(".", &alias).unwrap();
                }
            }
        }
        let denied = caller.answer(&request, "once");
        assert_eq!(denied["ok"], false, "{change} {denied}");
        assert!(
            denied["text"].as_str().unwrap().contains("changed"),
            "{change} {denied}"
        );
        assert!(
            !denied["text"]
                .as_str()
                .unwrap()
                .contains(caller.dir.0.to_str().unwrap())
        );
        assert!(caller.image_tool().is_none());
        assert_eq!(caller.keyring.read_count(), 0);
        assert!(server.accept().is_err());
    }
}

#[test]
fn a_folder_limit_that_moves_during_a_keyring_read_blocks_the_provider_before_network_io() {
    let (server, url) = unused_destination();
    let mut caller = Caller::in_folder("full-access", &url, |root| {
        fs::create_dir(root.join("other")).unwrap();
        let alias = root.join("limited");
        symlink("other", &alias).unwrap();
        (
            root.to_owned(),
            json!([{"folder":alias,"image_generation":{"mode":"off"}}]),
        )
    });
    let gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
    *caller.keyring.paused_reads.lock().unwrap() = Some(gate.clone());
    let started = caller.generate(json!({"prompt":"draw","provider":"local"}));
    assert!(started.reply.is_none() && started.broadcasts.is_empty());
    let deadline = Instant::now() + Duration::from_secs(4);
    while caller.keyring.read_count() == 0 {
        assert!(Instant::now() < deadline);
        assert!(caller.svc.on_wake(&mut caller.log).replies.is_empty());
        std::thread::sleep(Duration::from_millis(2));
    }
    let alias = caller.dir.0.join("limited");
    fs::remove_file(&alias).unwrap();
    symlink(".", &alias).unwrap();
    gate.0.lock().unwrap().1 = true;
    gate.1.notify_all();
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        assert!(server.accept().is_err(), "request reached a disallowed Provider");
        let replies = caller.svc.on_wake(&mut caller.log).replies;
        if let Some(reply) = replies.iter().find(|r| r.peer_id == PEER) {
            assert_eq!(reply.message["ok"], false, "{:?}", reply.message);
            assert!(reply.message["text"].as_str().unwrap().contains("changed"));
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(caller.record()["status"], "failed");
}

#[test]
fn stop_disconnect_or_access_change_cancels_folder_checks_before_and_after_approval() {
    let (server, url) = unused_destination();
    for stop in ["stop", "stop-all", "disconnect", "mode", "access"] {
        for approved in [false, true] {
            let mut caller = Caller::in_folder("ask-first", &url, |root| {
                (
                    root.to_owned(),
                    json!([{"folder":root,"image_generation":{"mode":"allow","providers":["local"]}}]),
                )
            });
            if approved {
                let outcome = caller.checked(json!({"prompt":"draw"}));
                let (id, _) = caller.approval(&outcome);
                let op = json!({"op":"answer","thread":caller.thread,"request":id,"answer":"once"});
                let answered = caller.svc.handle_request(2, true, false, &op, &mut caller.log);
                assert_eq!(answered.reply.unwrap()["reply"], "ok");
            } else {
                let outcome = caller.generate(json!({"prompt":"draw"}));
                assert!(outcome.reply.is_none() && outcome.broadcasts.is_empty());
            }
            if stop == "disconnect" {
                caller.svc.on_peer_gone(PEER);
            } else if matches!(stop, "mode" | "access") {
                caller.change_mode(stop == "access");
            } else {
                let mut op = json!({"op":stop});
                if stop == "stop" {
                    op["thread"] = json!(caller.thread);
                }
                caller.svc.handle_request(2, true, false, &op, &mut caller.log);
                let cancelled = caller
                    .svc
                    .take_peer_replies()
                    .into_iter()
                    .find(|r| r.peer_id == PEER)
                    .unwrap();
                assert_eq!(cancelled.message["ok"], false);
            }
            let effects = caller.svc.on_wake(&mut caller.log);
            assert!(!effects.broadcasts.iter().any(|b| b.message["event"] == "request"));
            assert!(!effects.replies.iter().any(|r| r.peer_id == PEER));
            assert_eq!(caller.keyring.read_count(), 0);
            assert!(server.accept().is_err());
        }
    }
}

#[test]
fn an_ordinary_thread_remembers_its_folder_identity_and_refuses_a_retargeted_working_link() {
    let (server, url) = unused_destination();
    let mut caller = Caller::in_folder("full-access", &url, |root| {
        fs::create_dir(root.join("book")).unwrap();
        fs::create_dir(root.join("other")).unwrap();
        symlink("book", root.join("work")).unwrap();
        (
            root.join("work"),
            json!([{"folder":root.join("book"),"image_generation":{"mode":"off"}}]),
        )
    });
    let request = json!({"op":"project-capability-status","scope":{"thread":caller.thread}});
    let route = caller.person(request.clone());
    assert_eq!(route["state"], "off", "{route}");
    fs::remove_file(caller.dir.0.join("work")).unwrap();
    symlink("other", caller.dir.0.join("work")).unwrap();
    let stale = caller.person(request);
    assert_eq!(stale["code"], "project-error", "{stale}");
    assert!(caller.image_tool().is_none());
    caller.refused(json!({"prompt":"draw","provider":"local"}));
    assert!(server.accept().is_err());
}

#[test]
fn removing_a_project_pin_target_never_exposes_or_calls_the_ready_global_provider() {
    let (cloud, other) = unused_destination();
    let (local, url) = unused_destination();
    let mut caller = Caller::in_folder("ask-first", &url, |root| {
        (
            root.to_owned(),
            json!([{"folder":root,"image_generation":{"mode":"provider","provider":"local"}}]),
        )
    });
    caller.make_cloud_default(&other);
    let removed = caller.person(json!({"op":"remove-provider","id":"local"}));
    assert_eq!(
        removed["image_generation"]["resolved"]["provider"], "cloud",
        "{removed}"
    );
    assert_eq!(
        removed["project_capabilities"][0]["image_generation"]["provider"],
        "local"
    );
    assert!(caller.image_tool().is_none());
    let missing = caller.refused(json!({"prompt":"draw"}));
    assert!(missing.contains("not configured"), "{missing}");
    let denied = caller.refused(json!({"prompt":"draw","provider":"cloud","backend":"provider"}));
    assert!(denied.contains("project"), "{denied}");
    assert!(cloud.accept().is_err() && local.accept().is_err());
}

#[test]
fn a_thread_cannot_shed_an_enclosing_limit_by_changing_its_recorded_spelling_of_the_same_folder() {
    let (server, url) = unused_destination();
    let mut caller = Caller::in_folder("ask-first", &url, |root| {
        fs::create_dir(root.join("private")).unwrap();
        fs::create_dir(root.join("public")).unwrap();
        symlink("../public", root.join("private/out")).unwrap();
        (
            root.join("private/out"),
            json!([{"folder":root.join("private"),"image_generation":{"mode":"off"}}]),
        )
    });
    let request = json!({"op":"project-capability-status","scope":{"thread":caller.thread}});
    let original = caller.person(request.clone());
    assert_eq!(original["state"], "off", "{original}");
    let alternate = caller.dir.0.join("public");
    caller
        .db
        .execute(
            "UPDATE threads SET cwd=?1 WHERE id=?2",
            [alternate.to_str().unwrap(), &caller.thread],
        )
        .unwrap();
    let stale = caller.person(request);
    assert_eq!(stale["code"], "project-error", "{stale}");
    assert!(caller.image_tool().is_none());
    caller.refused(json!({"prompt":"draw","provider":"local"}));
    assert!(server.accept().is_err());
}

#[test]
fn an_edit_during_the_bridge_folder_check_is_refused_with_or_without_live_reload() {
    let (server, url) = unused_destination();
    for reload in [false, true] {
        let mut caller = Caller::in_folder("ask-first", &url, |root| {
            (
                root.to_owned(),
                json!([{"folder":root,"image_generation":{"mode":"allow","providers":["local"]}}]),
            )
        });
        let pending = caller.generate(json!({"prompt":"draw"}));
        assert!(pending.reply.is_none() && pending.broadcasts.is_empty());
        let mut next = caller.svc.settings_snapshot().clone();
        next.project_capabilities[0].image_generation = crowbar_protocol::lever::ProjectCapabilityRule::Off {};
        write_settings_file(&caller.dir.0.join("lever.json"), &next).unwrap();
        if reload {
            caller.svc.on_settings_changed(&mut caller.log);
        }
        let refused = wait_for_peer_reply(&mut caller.svc, &mut caller.log, PEER);
        assert_eq!(refused["ok"], false, "{refused}");
        assert!(
            !refused["text"]
                .as_str()
                .unwrap()
                .contains(caller.dir.0.to_str().unwrap())
        );
        assert_eq!(caller.keyring.read_count(), 0);
        assert!(server.accept().is_err());
    }
}

#[test]
fn the_first_limit_takes_effect_on_a_live_thread_and_an_unchecked_session_can_recover_next_turn() {
    let (server, url) = unused_destination();
    let mut caller = Caller::new("ask-first", &url);
    let query = json!({"op":"project-capability-status","scope":{"thread":caller.thread}});
    let global = caller.person(query.clone());
    assert_eq!(global["resolved"]["provider"], "local", "{global}");
    assert!(global.get("effective").is_none());
    assert!(caller.image_tool().is_some());
    caller.set_limits(
        json!([{"folder":caller.dir.0,"image_generation":{"mode":"provider","provider":"local","model":"ink"}}]),
    );
    let unknown = caller.person(query.clone());
    assert_eq!(unknown["code"], "project-error", "{unknown}");
    assert!(caller.image_tool().is_none());
    caller.refused(json!({"prompt":"draw"}));
    caller.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: caller.thread.clone(),
        turn: 1,
        outcome: crowbar_lever::harness::TurnOutcome::Done,
    });
    caller.svc.on_harness_readable(&mut caller.log);
    let next = caller.person(json!({"op":"send","thread":caller.thread,"text":"Draw again"}));
    assert_eq!(next["turn"], 2, "{next}");
    sessions::drive_init_and_session(
        &mut caller.svc,
        &caller.harness,
        &mut caller.log,
        &caller.thread,
        "next",
        "ask-first",
    );
    let (auth, token) = sessions::mcp_credentials(&caller.harness, &caller.thread);
    caller.call["auth"] = json!(auth);
    caller.call["session"] = json!(token);
    caller.call["meta_session"] = json!("next");
    let checked = caller.person(query);
    assert_eq!(checked["resolved"]["model"], "ink", "{checked}");
    assert!(caller.image_tool().is_some());
    let outcome = caller.checked(json!({"prompt":"draw"}));
    assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
    let (id, detail) = caller.approval(&outcome);
    assert!(detail.contains("Model    ink"), "{detail}");
    assert_eq!(caller.answer(&id, "no")["ok"], false);
    assert_eq!(caller.keyring.read_count(), 0);
    assert!(server.accept().is_err());
}
