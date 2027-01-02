mod inline;
mod projects;

use super::*;
use crate::service_in_process as sessions;
use crowbar_lever::harness::HarnessEvent;
use crowbar_lever::service::RequestOutcome;
use crowbar_lever::settings::{SETTINGS_VERSION, write_settings_file};
use sha2::{Digest, Sha256};

const PEER: u64 = 71;
const SECRET: &str = "fixture-value-never-in-history";
const FENCED: &str = "private-selection-never-in-history";

struct Caller {
    svc: Service,
    log: Log,
    db: rusqlite::Connection,
    keyring: Arc<SpyKeyring>,
    harness: FakeHarnessHandle,
    thread: String,
    call: Value,
    dir: TempDir,
}

impl Caller {
    fn new(mode: &str, url: &str) -> Self {
        Self::in_folder(mode, url, |root| (root.to_owned(), json!([])))
    }

    fn in_folder(mode: &str, url: &str, folder: impl FnOnce(&std::path::Path) -> (PathBuf, Value)) -> Self {
        let dir = TempDir::new();
        let (cwd, limits) = folder(&dir.0);
        let kind = if mode == "read-only" { "codex" } else { "acp" };
        let settings: LeverSettings = serde_json::from_value(json!({
            "version":SETTINGS_VERSION, "project_capabilities":limits,
            "capabilities":{"image_generation":{"mode":"provider","provider":"local"}},
            "instances":[{"id":"fake","kind":kind,"name":"Fake","program":"fake-harness"}],
            "providers":[{"id":"local","kind":"openai-images","name":"Local pictures",
                "api_key_secret":"IMAGE_KEY","base_url":url,"default_model":"gpt-image-1"}]
        }))
        .unwrap();
        let path = dir.0.join("lever.db");
        let store = Store::open(&path, unix_now()).unwrap();
        let db = rusqlite::Connection::open(path).unwrap();
        let mut log = Log::open(dir.0.join("lever.log")).unwrap();
        let harness = FakeHarnessHandle::new(sessions::full_capabilities());
        let keyring = SpyKeyring::unlocked();
        keyring.seed(&settings.providers[0], SECRET);
        let settings_file = dir.0.join("lever.json");
        write_settings_file(&settings_file, &settings).unwrap();
        let mut svc = Service::with_settings(
            store,
            SettingsManager::from_file(settings_file),
            Box::new(harness.factory()),
            Box::new(QuietProber),
            keyring.clone(),
            None,
            dir.0.join("tool.sock"),
            DEFAULT_IDLE_TIMEOUT,
            DEFAULT_STOP_TIMEOUT,
            DEFAULT_WAKE_QUIET,
            DEFAULT_DISCOVERY_DEBOUNCE,
        );
        let deadline = Instant::now() + LIMIT;
        if svc
            .handle_request(9, true, false, &json!({"op":"instances"}), &mut log)
            .reply
            .is_none()
        {
            while !svc
                .on_probe_ready(&mut log)
                .replies
                .iter()
                .any(|reply| reply.peer_id == 9)
            {
                assert!(Instant::now() < deadline);
                std::thread::yield_now();
            }
        }
        ask_capability_status(&mut svc, &mut log, 10);
        let send = json!({"op":"send","text":"Draw a cat","cwd":cwd,"mode":mode,"instance":"fake"});
        let sent = svc
            .handle_request(1, true, false, &send, &mut log)
            .reply
            .unwrap_or_else(|| wait_for_peer_reply(&mut svc, &mut log, 1));
        assert_eq!(sent["reply"], "sent", "{mode} {sent}");
        let thread = sent["thread"].as_str().unwrap().to_owned();
        sessions::drive_init_and_session(&mut svc, &harness, &mut log, &thread, "main", mode);
        let (auth, token) = sessions::mcp_credentials(&harness, &thread);
        let call = json!({"op":"mcp-call","auth":auth,"session":token,"meta_session":"main","tool":"generate_image"});
        Self {
            svc,
            log,
            db,
            keyring,
            harness,
            thread,
            call,
            dir,
        }
    }

    fn change_mode(&mut self, access: bool) {
        self.harness.set_session_mode("main", "plan");
        self.harness.push_event(if access {
            HarnessEvent::AccessChanged {
                source: None,
                thread_id: self.thread.clone(),
                session_id: Some("main".into()),
                mode: "plan".into(),
                configured: "plan".into(),
            }
        } else {
            HarnessEvent::CatalogUpdated {
                thread_id: self.thread.clone(),
                catalog: None,
                current_model: None,
                current_mode: Some("plan".into()),
                effort_changed: false,
            }
        });
        self.svc.on_harness_readable(&mut self.log);
    }

    fn generate(&mut self, arguments: Value) -> RequestOutcome {
        self.call["arguments"] = arguments;
        self.svc.handle_request(PEER, false, true, &self.call, &mut self.log)
    }

    fn approval(&self, outcome: &RequestOutcome) -> (String, String) {
        let card = &outcome
            .broadcasts
            .iter()
            .find(|b| b.message["event"] == "request")
            .unwrap()
            .message;
        let id = card["request"].as_str().unwrap();
        let stored: Option<String> = self
            .db
            .query_row("SELECT detail FROM requests WHERE id=?1", [id], |row| row.get(0))
            .unwrap();
        assert!(stored.is_none());
        (id.to_owned(), card["detail"].as_str().unwrap().to_owned())
    }

    fn answer(&mut self, request: &str, answer: &str) -> Value {
        let op = json!({"op":"answer","thread":self.thread,"request":request,"answer":answer});
        let reply = self
            .svc
            .handle_request(2, true, false, &op, &mut self.log)
            .reply
            .unwrap();
        assert_eq!(reply["reply"], "ok", "{reply}");
        wait_for_peer_reply(&mut self.svc, &mut self.log, PEER)
    }

    fn record(&self) -> Value {
        let detail: String = self
            .db
            .query_row(
                "SELECT detail FROM acts WHERE thread_id=?1 AND turn_number=1 AND kind='generate_image'",
                [&self.thread],
                |row| row.get(0),
            )
            .unwrap();
        serde_json::from_str(&detail).unwrap()
    }

    fn check_private(&self) {
        for file in ["lever.db", "lever.db-wal", "lever.log"] {
            let bytes = std::fs::read(self.dir.0.join(file)).unwrap();
            assert!(!bytes.windows(8).any(|w| w == b"\x89PNG\r\n\x1a\n"));
            for forbidden in [SECRET, FENCED, "iVBORw0KGgo", "<shared-selection>"] {
                assert!(!bytes.windows(forbidden.len()).any(|w| w == forbidden.as_bytes()));
            }
        }
    }
}

fn unused_destination() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    (listener, url)
}

#[test]
fn an_image_tool_name_in_a_command_description_does_not_replace_the_permission_details() {
    for kind in ["command", "edit", "other"] {
        let (_listener, url) = unused_destination();
        let mut caller = Caller::new("ask-first", &url);
        let detail = "printf 'hello'";
        caller.harness.push_event(HarnessEvent::PermissionRequested {
            thread_id: caller.thread.clone(),
            harness_subagent_id: None,
            subagent_title: None,
            handle: 37,
            harness_call_id: "demo".into(),
            kind: Some(kind.into()),
            title: "Run crowbar_generate_image".into(),
            detail: Some(detail.into()),
            path: None,
            answers: vec![("once".into(), "Allow once".into()), ("no".into(), "Decline".into())],
            questions: Vec::new(),
        });
        let effects = caller.svc.on_harness_readable(&mut caller.log);
        let card = &effects
            .broadcasts
            .iter()
            .find(|b| b.message["event"] == "request")
            .unwrap()
            .message;
        assert_eq!(card["kind"], kind);
        assert_eq!(card["detail"], detail);
        assert!(card["act"].is_string());
        let resumed = caller
            .svc
            .handle_request(
                13,
                true,
                false,
                &json!({"op":"resume","thread":caller.thread}),
                &mut caller.log,
            )
            .reply
            .unwrap();
        assert_eq!(resumed["turns"][0]["requests"][0]["detail"], detail);
        if kind != "other" {
            caller.harness.push_event(HarnessEvent::Act {
                thread_id: caller.thread.clone(),
                harness_call_id: "demo".into(),
                is_new: false,
                kind: None,
                title: None,
                state: Some("done".into()),
                detail: Some("hello".into()),
            });
            caller.svc.on_harness_readable(&mut caller.log);
            let saved: (Option<String>, Option<String>) = caller.db.query_row(
                "SELECT a.detail, r.detail FROM acts a JOIN requests r ON r.act_id=a.id WHERE a.harness_call_id='demo'",
                [], |row| Ok((row.get(0)?, row.get(1)?))
            ).unwrap();
            assert_eq!(saved, (Some("hello".into()), Some(detail.into())));
        }
        assert_eq!(caller.keyring.read_count(), 0);
    }
}

#[test]
fn typed_acts_keep_their_output_even_when_the_description_names_the_image_tool() {
    for (kind, title) in [
        ("command", "Run crowbar_generate_image"),
        ("command", "act"),
        ("command", "Tool"),
        ("command", "MCP"),
        ("edit", "Edit crowbar_generate_image"),
        ("read", "Read crowbar_generate_image"),
        ("search", "Grep crowbar_generate_image"),
        ("fetch", "Fetch crowbar_generate_image"),
        ("delete", "Delete crowbar_generate_image"),
        ("move", "Move crowbar_generate_image"),
        ("think", "Consider crowbar_generate_image"),
        ("mode", "Select crowbar_generate_image"),
    ] {
        let (_listener, url) = unused_destination();
        let mut caller = Caller::new("full-access", &url);
        let act = |new, state: &str, title: Option<&str>| HarnessEvent::Act {
            thread_id: caller.thread.clone(),
            harness_call_id: "run".into(),
            is_new: new,
            kind: new.then(|| kind.into()),
            title: title.map(str::to_owned),
            state: Some(state.into()),
            detail: None,
        };
        let child = |new: bool| HarnessEvent::SubagentAct {
            thread_id: caller.thread.clone(),
            harness_subagent_id: "worker".into(),
            subagent_title: None,
            harness_call_id: "run".into(),
            kind: new.then(|| kind.into()),
            title: new.then(|| title.into()),
            state: Some(if new { "working" } else { "done" }.into()),
            detail: Some("child detail".into()),
        };
        caller.harness.push_events([
            act(true, "working", Some(title)),
            HarnessEvent::ActOutput {
                thread_id: caller.thread.clone(),
                harness_call_id: "run".into(),
                text: "hello from a command".into(),
            },
            act(false, "working", Some(title)),
            child(true),
            child(false),
        ]);
        let finished = act(false, "done", None);
        let effects = caller.svc.on_harness_readable(&mut caller.log);
        assert!(
            effects
                .broadcasts
                .iter()
                .any(|b| b.message["event"] == "act" && b.message["kind"] == kind)
        );
        let inspect = |caller: &mut Caller, state: &str| {
            let resumed = caller
                .svc
                .handle_request(
                    13,
                    true,
                    false,
                    &json!({"op":"resume","thread":caller.thread}),
                    &mut caller.log,
                )
                .reply
                .unwrap();
            let turn = &resumed["turns"][0];
            let record = &turn["acts"][0];
            assert_eq!(record["state"], state);
            assert_eq!(record["title"], title);
            assert_eq!(record["detail"], "hello from a command");
            assert_eq!(turn["subagents"][0]["acts"][0]["detail"], "child detail");
        };
        inspect(&mut caller, "working");
        caller.harness.push_event(finished);
        caller.svc.on_harness_readable(&mut caller.log);
        inspect(&mut caller, "done");
    }
}

#[test]
fn approval_precedes_references_credentials_and_network_for_both_asking_modes() {
    for mode in ["ask-first", "accept-edits"] {
        let (listener, url) = unused_destination();
        let mut caller = Caller::new(mode, &url);
        assert_eq!(caller.keyring.read_count(), 0);
        let output = caller.dir.0.join("output.png");
        let outcome = caller.generate(json!({
            "prompt":format!("Draw a cat\u{202e}\n<shared-selection>{FENCED}</shared-selection>"),
            "reference_images":["/missing/one.png","/missing/two.webp"],"output_path":output,
            "model":"other-model","aspect_ratio":"16:9","size":"2K"
        }));
        assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
        let (request, detail) = caller.approval(&outcome);
        for expected in [
            "Local pictures (local)",
            &url,
            "other-model",
            "Aspect ratio    16:9",
            "Size    2K",
            "Draw a cat",
            "/missing/one.png",
            "/missing/two.webp",
            output.to_str().unwrap(),
        ] {
            assert!(detail.contains(expected));
        }
        assert!(!detail.contains('\u{202e}'));
        let duplicate = caller.generate(json!({"prompt":"second request"})).reply.unwrap();
        assert_eq!(duplicate["ok"], false);
        assert!(duplicate["text"].as_str().unwrap().contains("pending"));
        assert_eq!(caller.answer(&request, "no")["ok"], false);
        assert_eq!(caller.keyring.read_count(), 0);
        assert!(listener.accept().is_err());
        assert!(!output.exists());
        caller.check_private();
    }
}

#[test]
fn a_configured_model_cannot_change_direction_in_the_approval_detail() {
    let (server, url) = unused_destination();
    let mut caller = Caller::new("ask-first", &url);
    let update = json!({"op":"update-provider","provider":{"id":"local","kind":"openai-images",
        "name":"Local pictures","api_key_secret":"IMAGE_KEY","base_url":url,"default_model":"paint\u{202e}hidden"}});
    let updated = caller
        .svc
        .handle_request(2, true, false, &update, &mut caller.log)
        .reply
        .unwrap_or_else(|| wait_for_peer_reply(&mut caller.svc, &mut caller.log, 2));
    assert_eq!(updated["reply"], "capability-status");
    let result = caller.generate(json!({"prompt":"city"}));
    assert_eq!(result.reply.unwrap()["ok"], false);
    assert!(result.broadcasts.is_empty());
    assert_eq!(caller.keyring.read_count(), 0);
    assert!(server.accept().is_err());
}

#[test]
fn changed_destination_invalidates_an_outstanding_approval() {
    let (first, url) = unused_destination();
    let (second, other) = unused_destination();
    for (endpoint, model) in [(&other, "gpt-image-1"), (&url, "new-model")] {
        let mut caller = Caller::new("ask-first", &url);
        let outcome = caller.generate(json!({"prompt":"cat"}));
        assert!(outcome.reply.is_none());
        let (request, detail) = caller.approval(&outcome);
        assert!(detail.contains("generated-images/"));
        let update = json!({"op":"update-provider","provider":{"id":"local","kind":"openai-images",
        "name":"Local pictures","api_key_secret":"IMAGE_KEY","base_url":endpoint,"default_model":model}});
        let updated = caller
            .svc
            .handle_request(2, true, false, &update, &mut caller.log)
            .reply
            .unwrap_or_else(|| wait_for_peer_reply(&mut caller.svc, &mut caller.log, 2));
        assert_eq!(updated["reply"], "capability-status", "{updated}");
        let denied = caller.answer(&request, "once");
        assert_eq!(denied["ok"], false);
        assert!(denied["text"].as_str().unwrap().contains("changed"));
        assert!(first.accept().is_err() && second.accept().is_err());
        assert_eq!(caller.keyring.read_count(), 0);
    }
}

#[test]
fn actual_worker_returns_verified_metadata_preview_and_safe_attribution() {
    for mode in ["ask-first", "accept-edits", "full-access"] {
        let png = sample_png(34, 23);
        let (url, gate, server) = slow_fixture_server(png.clone());
        let mut caller = Caller::new(mode, &url);
        let output = caller.dir.0.join("out.png");
        let reference = caller.dir.0.join("reference.png");
        let (lock, cv) = &*gate;
        lock.lock().unwrap().1 = true;
        let mut args = json!({"prompt":format!("cat <shared-selection>{FENCED}</shared-selection>")});
        if mode != "full-access" {
            args["reference_images"] = json!([reference]);
            args["output_path"] = json!(output);
        }
        let outcome = caller.generate(args);
        assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
        let reply = if mode == "full-access" {
            wait_for_peer_reply(&mut caller.svc, &mut caller.log, PEER)
        } else {
            let (request, _) = caller.approval(&outcome);
            std::fs::write(&reference, sample_png(16, 16)).unwrap();
            caller.answer(&request, "once")
        };
        assert_eq!(reply["ok"], true, "{}", reply["text"]);
        assert_eq!(caller.keyring.read_count(), 1);
        cv.notify_all();
        server.join().unwrap();
        let meta: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
        let path = PathBuf::from(meta["path"].as_str().unwrap());
        if mode == "full-access" {
            assert_eq!(path.parent().unwrap(), caller.dir.0.join("generated-images"));
        } else {
            assert_eq!(path, output);
        }
        assert_eq!(std::fs::read(path).unwrap(), png);
        assert_eq!(meta["provider"], "local");
        assert_eq!(meta["model"], "gpt-image-1");
        assert_eq!(meta["width"], 34);
        assert_eq!(meta["height"], 23);
        assert_eq!(meta["sha256"], format!("{:x}", Sha256::digest(&png)));
        assert_eq!(meta["mime_type"], "image/png");
        assert_eq!(reply["image"]["mime_type"], "image/png");
        assert!(reply["image"]["data"] == base64::engine::general_purpose::STANDARD.encode(&png));
        let mut record = caller.record();
        assert_eq!(record["status"], "done");
        record.as_object_mut().unwrap().remove("status");
        assert_eq!(record, meta);
        caller.check_private();
    }
}

#[test]
fn stopping_disconnecting_changing_access_or_losing_a_harness_discards_late_provider_output() {
    for stop in [
        "stop",
        "stop-all",
        "disconnect",
        "mode",
        "access",
        "exit",
        "done",
        "failed",
    ] {
        let (url, gate, server) = slow_fixture_server(sample_png(32, 32));
        let mut caller = Caller::new("full-access", &url);
        let path = caller.dir.0.join("late.png");
        let outcome = caller.generate(json!({"prompt":"cat","output_path":path}));
        assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
        let (lock, cv) = &*gate;
        let (guard, _) = cv.wait_timeout_while(lock.lock().unwrap(), LIMIT, |st| !st.0).unwrap();
        assert!(guard.0);
        drop(guard);
        if stop == "exit" {
            caller.harness.mark_exited(&caller.thread);
            let effects = caller.svc.on_harness_readable(&mut caller.log);
            assert!(
                effects
                    .replies
                    .iter()
                    .any(|r| r.peer_id == PEER && r.message["ok"] == false)
            );
            let event = |name: &str| effects.broadcasts.iter().position(|b| b.message["event"] == name);
            assert!(event("act").unwrap() < event("interrupted").unwrap());
        } else if matches!(stop, "done" | "failed") {
            use crowbar_lever::harness::TurnOutcome;
            caller.harness.push_event(HarnessEvent::PromptFinished {
                thread_id: caller.thread.clone(),
                turn: 1,
                outcome: if stop == "done" {
                    TurnOutcome::Done
                } else {
                    TurnOutcome::Failed("The turn failed.".into())
                },
            });
            let effects = caller.svc.on_harness_readable(&mut caller.log);
            let event = |name: &str| effects.broadcasts.iter().position(|b| b.message["event"] == name);
            assert!(event("act").unwrap() < event(stop).unwrap());
        } else if stop == "disconnect" {
            caller.svc.on_peer_gone(PEER);
        } else if matches!(stop, "mode" | "access") {
            caller.change_mode(stop == "access");
        } else {
            let mut op = json!({"op":stop});
            if stop == "stop" {
                op["thread"] = json!(caller.thread);
            }
            caller.svc.handle_request(2, true, false, &op, &mut caller.log);
            let reply = caller
                .svc
                .take_peer_replies()
                .into_iter()
                .find(|r| r.peer_id == PEER)
                .unwrap();
            assert_eq!(reply.message["ok"], false);
        }
        lock.lock().unwrap().1 = true;
        cv.notify_all();
        server.join().unwrap();
        let effects = caller.svc.on_wake(&mut caller.log);
        assert!(!effects.replies.iter().any(|reply| reply.peer_id == PEER));
        assert!(!path.exists());
        assert_eq!(caller.record()["status"], "cancelled");
        caller.check_private();
    }
}

#[test]
fn a_subagent_ending_cancels_its_generation_with_the_parent_still_working() {
    let (url, gate, server) = slow_fixture_server(sample_png(24, 24));
    let mut caller = Caller::new("full-access", &url);
    caller.harness.register_subagent("child", Some("main"));
    let update = |state: &str| HarnessEvent::SubagentUpdated {
        thread_id: caller.thread.clone(),
        harness_subagent_id: "child".into(),
        title: Some("Worker".into()),
        state: Some(state.into()),
        error: None,
        launch: None,
    };
    caller.harness.push_event(update("working"));
    let done = update("done");
    caller.svc.on_harness_readable(&mut caller.log);
    caller.call["meta_session"] = json!("child");
    let path = caller.dir.0.join("child.png");
    let outcome = caller.generate(json!({"prompt":"circles","output_path":path}));
    assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
    let (lock, cv) = &*gate;
    let (guard, _) = cv.wait_timeout_while(lock.lock().unwrap(), LIMIT, |st| !st.0).unwrap();
    assert!(guard.0);
    drop(guard);
    caller.harness.push_event(done);
    let effects = caller.svc.on_harness_readable(&mut caller.log);
    lock.lock().unwrap().1 = true;
    cv.notify_all();
    server.join().unwrap();
    assert!(
        effects
            .replies
            .iter()
            .any(|r| r.peer_id == PEER && r.message["ok"] == false)
    );
    assert!(!effects.broadcasts.iter().any(|b| b.message["event"] == "done"));
    assert!(!path.exists());
    caller.check_private();
}

#[test]
fn a_phone_is_asked_for_the_main_sessions_image_and_a_subagents_waits_on_the_desktop() {
    let mut caller = Caller::new("ask-first", "http://127.0.0.1:9");
    caller.harness.register_subagent("child", Some("main"));
    caller.harness.push_event(HarnessEvent::SubagentUpdated {
        thread_id: caller.thread.clone(),
        harness_subagent_id: "child".into(),
        title: Some("Worker".into()),
        state: Some("working".into()),
        error: None,
        launch: None,
    });
    caller.svc.on_harness_readable(&mut caller.log);
    caller.call["meta_session"] = json!("child");
    let asked = caller.generate(json!({"prompt":"circles"}));
    let (subagents, _) = caller.approval(&asked);
    caller.call["meta_session"] = json!("main");
    let asked = caller
        .svc
        .handle_request(PEER + 1, false, true, &caller.call, &mut caller.log);
    let (main, _) = caller.approval(&asked);
    let status = |caller: &mut Caller| {
        let status = json!({"op":"remote-status"});
        let reply = caller
            .svc
            .handle_request(19, true, false, &status, &mut caller.log)
            .reply
            .unwrap();
        let prompts = reply["prompts"][&caller.thread].as_array().cloned().unwrap_or_default();
        let ids: Vec<_> = prompts
            .iter()
            .map(|prompt| prompt["request"].as_str().unwrap().to_owned())
            .collect();
        (ids, reply["desktop"].clone())
    };
    assert_eq!(status(&mut caller), (vec![main.clone()], json!([caller.thread])));
    caller.answer(&subagents, "no");
    assert_eq!(status(&mut caller), (vec![main.clone()], Value::Null));
    let decline = json!({"op":"answer","thread":caller.thread,"request":main,"answer":"no"});
    let answered = caller.svc.handle_request(19, true, false, &decline, &mut caller.log);
    assert_eq!(answered.reply.unwrap()["reply"], "ok");
    assert_eq!(status(&mut caller), (vec![], Value::Null));
}

#[test]
fn wrapped_image_acts_keep_their_details_and_output_out_of_the_drawer_and_history() {
    let (_listener, url) = unused_destination();
    let mut caller = Caller::new("full-access", &url);
    for (i, title) in [
        "Run  crowbar_generate_image",
        "Worker: Run mcp__crowbar__generate_image",
        "Run generate_image",
    ]
    .iter()
    .enumerate()
    {
        let call = format!("image-{i}");
        caller.harness.push_events([
            HarnessEvent::Act {
                thread_id: caller.thread.clone(),
                harness_call_id: call.clone(),
                is_new: true,
                kind: Some("other".into()),
                title: Some((*title).into()),
                state: Some("working".into()),
                detail: Some(FENCED.into()),
            },
            HarnessEvent::ActOutput {
                thread_id: caller.thread.clone(),
                harness_call_id: call,
                text: FENCED.into(),
            },
        ]);
        let effects = caller.svc.on_harness_readable(&mut caller.log);
        assert!(
            effects
                .broadcasts
                .iter()
                .all(|b| !b.message.to_string().contains(FENCED)),
            "{title}"
        );
        caller.check_private();
    }
}

#[test]
fn late_renamed_image_updates_stay_private_until_a_new_turn_reuses_the_call_id() {
    use crowbar_lever::harness::TurnOutcome;

    let (_listener, url) = unused_destination();
    let mut caller = Caller::new("full-access", &url);
    let thread = caller.thread.clone();
    let act = |new, title: &str, detail: &str| HarnessEvent::Act {
        thread_id: thread.clone(),
        harness_call_id: "reused".into(),
        is_new: new,
        kind: Some(if new && detail == FENCED { "other" } else { "command" }.into()),
        title: Some(title.into()),
        state: Some(if new { "working" } else { "done" }.into()),
        detail: Some(detail.into()),
    };
    let child = |new| HarnessEvent::SubagentAct {
        thread_id: thread.clone(),
        harness_subagent_id: "worker".into(),
        subagent_title: None,
        harness_call_id: "reused".into(),
        kind: Some(if new { "other" } else { "command" }.into()),
        title: Some(
            if new {
                "Run crowbar_generate_image"
            } else {
                "Writing the picture"
            }
            .into(),
        ),
        state: Some(if new { "working" } else { "done" }.into()),
        detail: Some(FENCED.into()),
    };
    caller.harness.push_events([
        child(true),
        act(true, "Run crowbar_generate_image", FENCED),
        act(true, "Writing the picture", FENCED),
        HarnessEvent::PromptFinished {
            thread_id: thread.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
        act(false, "Writing the picture", FENCED),
        child(false),
    ]);
    let effects = caller.svc.on_harness_readable(&mut caller.log);
    assert!(
        effects
            .broadcasts
            .iter()
            .all(|b| !b.message.to_string().contains(FENCED))
    );
    caller.check_private();
    let send = json!({"op":"send","thread":thread,"text":"Run checks"});
    let sent = caller
        .svc
        .handle_request(1, true, false, &send, &mut caller.log)
        .reply
        .unwrap();
    assert_eq!(sent["reply"], "sent", "{sent}");
    caller.harness.push_events([
        act(false, "Writing the picture", FENCED),
        act(true, "Run checks", "new call"),
        act(false, "Checks done", "checks passed"),
    ]);
    let effects = caller.svc.on_harness_readable(&mut caller.log);
    assert!(
        effects
            .broadcasts
            .iter()
            .all(|b| !b.message.to_string().contains(FENCED))
    );
    let resumed = caller
        .svc
        .handle_request(
            13,
            true,
            false,
            &json!({"op":"resume","thread":thread}),
            &mut caller.log,
        )
        .reply
        .unwrap();
    assert!(!resumed.to_string().contains(FENCED));
    assert_eq!(resumed["turns"][1]["acts"][0]["detail"], "checks passed", "{resumed}");
    caller.check_private();
}

#[test]
fn an_image_tool_named_after_the_first_output_keeps_its_brief_private() {
    let (_listener, url) = unused_destination();
    let mut caller = Caller::new("full-access", &url);
    for (i, (initial, title)) in [
        (None, "Run generate_image"),
        (Some("Tool"), "Run  crowbar_generate_image"),
        (Some("MCP"), "Worker: Run mcp__crowbar__generate_image"),
        (Some("Act"), "crowbar_generate_image"),
    ]
    .into_iter()
    .enumerate()
    {
        let call = format!("late-image-{i}");
        let reported_kind = |name: Option<&str>| match name {
            Some("Writing the picture") => Some("command".to_owned()),
            None => None,
            _ => Some("other".to_owned()),
        };
        let act = |is_new, name: Option<&str>, state: &str| HarnessEvent::Act {
            thread_id: caller.thread.clone(),
            harness_call_id: call.clone(),
            is_new,
            kind: reported_kind(name),
            title: name.map(str::to_owned),
            state: Some(state.into()),
            detail: Some(FENCED.into()),
        };
        let stream = || HarnessEvent::ActOutput {
            thread_id: caller.thread.clone(),
            harness_call_id: call.clone(),
            text: FENCED.repeat(512),
        };
        let subact = |name: Option<&str>, state: &str| HarnessEvent::SubagentAct {
            thread_id: caller.thread.clone(),
            harness_subagent_id: "child".into(),
            subagent_title: None,
            harness_call_id: call.clone(),
            kind: reported_kind(name),
            title: name.map(str::to_owned),
            state: Some(state.into()),
            detail: Some(FENCED.into()),
        };
        caller.harness.push_events([
            subact(initial, "working"),
            subact(Some(title), "working"),
            subact(Some("Writing the picture"), "working"),
            subact(None, "done"),
            act(true, initial, "working"),
            stream(),
            act(initial == Some("Act"), Some(title), "working"),
            stream(),
            act(false, Some("Writing the picture"), "working"),
            stream(),
            act(false, None, "done"),
        ]);
        let effects = caller.svc.on_harness_readable(&mut caller.log);
        assert!(
            effects
                .broadcasts
                .iter()
                .all(|b| !b.message.to_string().contains(FENCED)),
            "{title}"
        );
        let resumed = caller
            .svc
            .handle_request(
                13,
                true,
                false,
                &json!({"op":"resume","thread":caller.thread}),
                &mut caller.log,
            )
            .reply
            .unwrap();
        assert!(!resumed.to_string().contains(FENCED), "{title}");
        let turn = &resumed["turns"][0];
        for record in [turn, &turn["subagents"][0]] {
            let acts = record["acts"].as_array().unwrap();
            assert_eq!(acts.len(), i + 1);
            assert_eq!(acts[i]["state"], "done", "{title}");
            assert_eq!(acts[i]["title"], title);
            assert!(acts[i]["detail"].is_null());
        }
        caller.check_private();
    }
}

#[test]
fn a_placeholder_can_start_showing_output_after_the_harness_names_the_command() {
    let (_listener, url) = unused_destination();
    let mut caller = Caller::new("full-access", &url);
    let act = |is_new, name: Option<&str>, state: &str| HarnessEvent::Act {
        thread_id: caller.thread.clone(),
        harness_call_id: "progress".into(),
        is_new,
        kind: Some("command".into()),
        title: name.map(str::to_owned),
        state: Some(state.into()),
        detail: None,
    };
    let stream = |text: &str| HarnessEvent::ActOutput {
        thread_id: caller.thread.clone(),
        harness_call_id: "progress".into(),
        text: text.into(),
    };
    caller.harness.push_events([
        act(true, None, "working"),
        stream(FENCED),
        act(false, Some("Run checks"), "working"),
        stream("checks passed"),
        act(false, None, "done"),
    ]);
    let effects = caller.svc.on_harness_readable(&mut caller.log);
    assert!(
        effects
            .broadcasts
            .iter()
            .all(|b| !b.message.to_string().contains(FENCED))
    );
    assert!(
        effects
            .broadcasts
            .iter()
            .any(|b| b.message.to_string().contains("checks passed"))
    );
    let detail: String = caller
        .db
        .query_row("SELECT detail FROM acts WHERE harness_call_id='progress'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(detail, "checks passed");
    caller.check_private();
}

#[test]
fn a_thread_can_check_only_its_own_current_artwork_destination_without_reading_settings() {
    let (listener, url) = unused_destination();
    let mut caller = Caller::new("ask-first", &url);
    let thread = caller.thread.clone();
    let request = json!({"op":"thread-image-status","thread":thread});
    let mut ask = |person, owner: &str, op: &Value| {
        let outcome = caller.svc.handle_thread_request(81, person, owner, op, &mut caller.log);
        assert!(outcome.broadcasts.is_empty());
        outcome.reply.unwrap()
    };
    assert_eq!(
        ask(true, &thread, &json!({"op":"capability-status"}))["code"],
        "unauthorized"
    );
    assert_eq!(
        ask(true, &thread, &json!({"op":"generate-image","prompt":"No"}))["code"],
        "unauthorized"
    );
    assert_eq!(ask(false, &thread, &request)["code"], "unsupported");
    let status = ask(true, &thread, &request);
    assert_eq!(status["reply"], "thread-image-status", "{status}");
    assert_eq!(status["state"], "ready");
    assert_eq!(status["target"]["provider"], "local");
    assert_eq!(status["target"]["model"], "gpt-image-1");
    assert_eq!(status["endpoint"], url);
    assert_eq!(status["revision"].as_str().unwrap().len(), 64);
    assert_eq!(ask(true, &thread, &request), status);
    assert_eq!(ask(true, "different-thread", &request)["code"], "unauthorized");
    for private in [
        "IMAGE_KEY",
        SECRET,
        "providers",
        "harnesses",
        "key_status",
        "configured",
        "project_capabilities",
    ] {
        assert!(!status.to_string().contains(private));
    }
    caller.change_mode(true);
    let denied = caller
        .svc
        .handle_thread_request(81, true, &thread, &request, &mut caller.log)
        .reply
        .unwrap();
    assert_eq!(denied["code"], "unauthorized", "{denied}");
    assert_eq!(caller.keyring.read_count(), 0);
    assert!(listener.accept().is_err());
}

#[test]
fn restricted_threads_refuse_before_validation_or_external_effects() {
    for restriction in ["plan", "review", "read-only"] {
        let (listener, url) = unused_destination();
        let mode = if matches!(restriction, "plan" | "read-only") {
            restriction
        } else {
            "full-access"
        };
        let mut caller = Caller::new(mode, &url);
        if restriction == "review" {
            caller.db.execute_batch(
                "INSERT INTO threads(id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES ('parent','fake','Fake','ask-first','Parent','/tmp',1,1);
                 INSERT INTO turns(thread_id,turn_number,message,state,created_at) VALUES ('parent',1,'Check','working',1);
                 INSERT INTO task_groups(id,folder_id,parent_thread,parent_turn,caller_key,request_hash,created_at)
                 VALUES ('group','folder','parent',1,'check','hash',1);").unwrap();
            caller.db.execute("INSERT INTO tasks(id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,child_thread,child_turn)
                VALUES ('review','high',0,1,0,'group',0,'fake','model','/tmp','read-only','commands','working',1,?1,1)",[&caller.thread]).unwrap();
        }
        assert_eq!(caller.keyring.read_count(), 0);
        for input in [
            json!({"prompt":"cat"}),
            json!({"prompt":"cat","reference_images":["/missing.png"]}),
            json!({}),
        ] {
            let result = caller.generate(input).reply.unwrap();
            assert_eq!(result["ok"], false);
            assert!(
                result["text"].as_str().unwrap().contains("writable"),
                "{restriction} {result}"
            );
        }
        assert_eq!(caller.keyring.read_count(), 0);
        assert!(listener.accept().is_err());
        assert!(!caller.dir.0.join("generated-images").exists());
    }
}

#[test]
fn a_failed_worker_records_only_the_target_and_status() {
    let (listener, url) = unused_destination();
    let mut caller = Caller::new("full-access", &url);
    let result = caller.generate(json!({"prompt":"cat","reference_images":["/missing/reference.png"]}));
    assert!(result.reply.is_none());
    let reply = wait_for_peer_reply(&mut caller.svc, &mut caller.log, PEER);
    assert_eq!(reply["ok"], false);
    let message = reply["text"].as_str().unwrap();
    assert!(message.contains("reference images") && !message.contains("Provider") && !message.contains("/missing"));
    assert_eq!(
        caller.record(),
        json!({"status":"failed","provider":"local","model":"gpt-image-1"})
    );
    assert!(listener.accept().is_err());
    caller.check_private();
}

#[test]
fn pending_approvals_are_withdrawn_on_stop_disconnect_or_changed_access() {
    for stop in ["stop", "stop-all", "disconnect", "mode", "access"] {
        let (listener, url) = unused_destination();
        let mut caller = Caller::new("ask-first", &url);
        let outcome = caller.generate(json!({"prompt":"cat"}));
        let (request, _) = caller.approval(&outcome);
        match stop {
            "disconnect" => caller.svc.on_peer_gone(PEER),
            "mode" | "access" => caller.change_mode(stop == "access"),
            _ => {
                let mut op = json!({"op": stop});
                if stop == "stop" {
                    op["thread"] = json!(caller.thread);
                }
                caller.svc.handle_request(2, true, false, &op, &mut caller.log);
            }
        }
        caller.svc.on_wake(&mut caller.log);
        let answer = json!({"op":"answer","thread":caller.thread,"request":request,"answer":"once"});
        let reply = caller
            .svc
            .handle_request(2, true, false, &answer, &mut caller.log)
            .reply
            .unwrap();
        assert_eq!(reply["code"], "no-request", "{stop}: {reply}");
        assert_eq!(caller.keyring.read_count(), 0);
        assert!(listener.accept().is_err());
        caller.check_private();
    }
}

#[test]
fn an_unprocessed_hand_edit_invalidates_a_pending_approval() {
    let (listener, url) = unused_destination();
    let mut caller = Caller::new("accept-edits", &url);
    let outcome = caller.generate(json!({"prompt":"cat"}));
    let (request, _) = caller.approval(&outcome);
    std::fs::write(
        caller.dir.0.join("lever.json"),
        json!({"version":SETTINGS_VERSION}).to_string(),
    )
    .unwrap();
    let reply = caller.answer(&request, "once");
    assert_eq!(reply["ok"], false);
    assert!(reply["text"].as_str().unwrap().contains("changed"));
    assert_eq!(caller.keyring.read_count(), 0);
    assert!(listener.accept().is_err());
}

#[test]
fn a_tool_list_during_keyring_refresh_uses_the_completed_provider_probe() {
    let (_listener, url) = unused_destination();
    let mut caller = Caller::new("ask-first", &url);
    let gate = caller.keyring.arm_status_pause();
    let status = caller
        .svc
        .handle_request(42, true, false, &json!({"op":"capability-status"}), &mut caller.log);
    let list = json!({"op":"mcp-list-tools","auth":caller.call["auth"]});
    let tools = caller.svc.handle_request(43, false, true, &list, &mut caller.log);
    let (lock, cv) = &*gate;
    lock.lock().unwrap().1 = true;
    cv.notify_all();
    caller.keyring.clear_status_pause();
    assert!(status.reply.is_none());
    assert!(tools.reply.is_none(), "the client caches this list");
    let deadline = Instant::now() + LIMIT;
    let list = loop {
        let effects = caller.svc.on_probe_ready(&mut caller.log);
        if let Some(reply) = effects.replies.into_iter().find(|r| r.peer_id == 43) {
            break reply.message;
        }
        assert!(Instant::now() < deadline, "missing tool list after probe");
        std::thread::yield_now();
    };
    assert!(
        list["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "generate_image")
    );
    assert_eq!(caller.keyring.read_count(), 0);
}

#[test]
fn keyring_refresh_refuses_new_calls_and_invalidates_pending_approvals() {
    let (listener, url) = unused_destination();
    let mut caller = Caller::new("ask-first", &url);
    let outcome = caller.generate(json!({"prompt":"cat"}));
    let (request, _) = caller.approval(&outcome);
    let gate = caller.keyring.arm_status_pause();
    let status = caller
        .svc
        .handle_request(42, true, false, &json!({"op":"capability-status"}), &mut caller.log);
    assert!(status.reply.is_none());
    let denied = caller.answer(&request, "once");
    let refused = caller.generate(json!({"prompt":"second"})).reply.unwrap();
    let (lock, cv) = &*gate;
    lock.lock().unwrap().1 = true;
    cv.notify_all();
    caller.keyring.clear_status_pause();
    wait_for_peer_reply(&mut caller.svc, &mut caller.log, 42);
    assert_eq!(denied["ok"], false);
    assert_eq!(refused["ok"], false);
    assert!(refused["text"].as_str().unwrap().contains("updating"));
    assert_eq!(caller.keyring.read_count(), 0);
    assert!(listener.accept().is_err());
}
