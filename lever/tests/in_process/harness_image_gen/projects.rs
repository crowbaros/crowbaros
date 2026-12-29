use super::*;
use crowbar_lever::settings::ANTIGRAVITY_INSTANCE_ID as SHARED;

impl Rig {
    fn shared_id(default: CapabilityTarget) -> Self {
        let mut settings = default_antigravity_settings();
        settings
            .instances
            .push(instance("other-profile", HarnessKind::Antigravity, "Other Harness"));
        settings.providers.push(
            serde_json::from_value(json!({
                "id":SHARED,"name":"Shared Provider","kind":"openai-images","base_url":"http://127.0.0.1:1"
            }))
            .unwrap(),
        );
        settings.capabilities.image_generation = default;
        Self::new(settings, VersionProber::default())
    }

    fn limit_images(&mut self, rule: Value) {
        self.limit_folders(json!([{"folder":self.dir.0,"image_generation":rule}]));
    }

    fn limit_folders(&mut self, projects: Value) {
        let expected = &self.svc.settings_snapshot().project_capabilities;
        let op = json!({"op":"set-project-capabilities","expected":expected,"projects":projects});
        let reply = self.person(50, op).unwrap_or_else(|| self.wait_for_peer_reply(50));
        assert_eq!(reply["reply"], "capability-status", "{reply}");
        assert_eq!(reply["project_capabilities"], projects);
    }

    fn project_route(&mut self, thread: &str, mut args: Value) -> Value {
        args["op"] = json!("project-capability-status");
        args["scope"] = json!({"thread":thread});
        let reply = self.person(51, args).unwrap_or_else(|| self.wait_for_peer_reply(51));
        assert_eq!(reply["reply"], "project-capability-status", "{reply}");
        reply
    }

    fn project_tool(&mut self, auth: &str) -> Option<Value> {
        let tools = self
            .tool(52, json!({"op":"mcp-list-tools","auth":auth}))
            .unwrap_or_else(|| self.wait_for_peer_reply(52));
        assert_eq!(tools["reply"], "mcp-tools", "{tools}");
        tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "generate_image")
            .cloned()
    }

    fn project_image(&mut self, auth: &str, session: &str, mut args: Value) -> Value {
        args["prompt"] = json!("Draw");
        let op = json!({"op":"mcp-call","auth":auth,"session":session,"tool":"generate_image","arguments":args});
        let outcome = self.tool_outcome(53, op);
        if let Some(reply) = outcome.reply {
            return reply;
        }
        let deadline = Instant::now() + LIMIT;
        let mut broadcasts = outcome.broadcasts;
        loop {
            if let Some(card) = broadcasts.into_iter().find(|b| b.message["event"] == "request") {
                return card.message;
            }
            assert!(Instant::now() < deadline, "no card or bridge reply");
            let effects = self.svc.on_wake(&mut self.log);
            if let Some(reply) = effects.replies.into_iter().find(|r| r.peer_id == 53) {
                return reply.message;
            }
            broadcasts = effects.broadcasts;
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

#[test]
fn discovery_and_native_deferral_obey_the_project_default_and_an_explicit_kind() {
    let mut rig = Rig::shared_id(CapabilityTarget::Provider {
        provider: SHARED.into(),
        model: Some("chalk".into()),
    });
    rig.limit_images(json!({"mode":"allow","providers":[SHARED],"harnesses":[SHARED]}));
    let (thread, auth, session) = rig.start_thread(SHARED, "main");
    let spawns = rig.harness.spawns();
    assert!(
        rig.project_tool(&auth).unwrap()["description"]
            .as_str()
            .unwrap()
            .contains("Shared Provider (chalk)")
    );
    rig.limit_images(json!({"mode":"harness","instance":SHARED}));
    assert!(rig.project_tool(&auth).is_none());
    for request in [
        json!({}),
        json!({"backend":"harness","provider":SHARED,"model":"gemini-4-neon"}),
        json!({"model":"gemini-4-neon"}),
    ] {
        let route = rig.project_route(&thread, request.clone());
        assert_eq!(route["resolved"]["model"], "gemini-4-neon", "{route}");
        let reply = rig.project_image(&auth, &session, request);
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(
            reply["text"].as_str().unwrap().contains("native 'generate_image'"),
            "{reply}"
        );
    }
    for (request, reason) in [
        (json!({"provider":SHARED}), "backend"),
        (json!({"backend":"provider","provider":SHARED}), "project"),
        (json!({"backend":"harness","provider":"other-profile"}), "project"),
        (json!({"model":"chalk"}), "verified"),
    ] {
        let route = rig.project_route(&thread, request.clone());
        assert!(route.get("resolved").is_none(), "{route}");
        assert!(route["reason"].as_str().unwrap().contains(reason), "{route}");
        let reply = rig.project_image(&auth, &session, request);
        assert_eq!(reply["ok"], false, "{reply}");
        let text = reply["text"].as_str().unwrap();
        assert!(
            text.contains(reason) && !text.contains("native 'generate_image'"),
            "{text}"
        );
    }
    for rule in [json!({"mode":"off"}), json!({"mode":"allow"})] {
        rig.limit_images(rule);
        assert!(rig.project_tool(&auth).is_none());
        for args in [json!({}), json!({"provider":SHARED})] {
            assert_eq!(rig.project_route(&thread, args.clone())["state"], "off");
            let off = rig.project_image(&auth, &session, args);
            assert_eq!(off["ok"], false, "{off}");
            assert!(off["text"].as_str().unwrap().contains("off"), "{off}");
        }
    }
    assert_eq!(rig.harness.spawns(), spawns);
}

#[test]
fn a_model_override_does_not_make_an_unsupported_harness_an_image_generator() {
    let mut rig = Rig::shared_id(CapabilityTarget::Auto);
    rig.limit_images(json!({"mode":"allow","harnesses":[SHARED,"opencode"]}));
    let (thread, auth, session) = rig.start_thread("claude-code", "main");
    let spawns = rig.harness.spawns();
    for request in [
        json!({"backend":"harness","provider":"opencode","model":"ink"}),
        json!({"backend":"harness","provider":"opencode"}),
    ] {
        let route = rig.project_route(&thread, request.clone());
        assert_eq!(route["reason_code"], "not-capable", "{route}");
        assert!(route["reason"].as_str().unwrap().contains("cannot generate images"));
        let reply = rig.project_image(&auth, &session, request);
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(
            reply["text"].as_str().unwrap().contains("cannot generate images"),
            "{reply}"
        );
    }
    assert_eq!(rig.harness.spawns(), spawns);
}

#[test]
fn a_project_provider_steers_a_native_thread_and_cannot_be_overridden_or_switched_at_approval() {
    let mut rig = Rig::shared_id(CapabilityTarget::Harness {
        instance: SHARED.into(),
    });
    rig.limit_images(json!({"mode":"allow","providers":[SHARED],"harnesses":[SHARED]}));
    let (thread, auth, session) = rig.start_thread(SHARED, "main");
    let spawns = rig.harness.spawns();
    assert!(rig.project_tool(&auth).is_none());
    rig.limit_images(json!({"mode":"provider","provider":SHARED,"model":"ink"}));
    let tool = rig.project_tool(&auth).unwrap();
    assert!(
        tool["description"].as_str().unwrap().contains("Shared Provider (ink)"),
        "{tool}"
    );
    for request in [
        json!({"provider":SHARED}),
        json!({"backend":"harness","provider":SHARED}),
        json!({"model":"chalk"}),
    ] {
        let refused = rig.project_image(&auth, &session, request);
        assert_eq!(refused["ok"], false, "{refused}");
        assert!(!refused["text"].as_str().unwrap().contains("native 'generate_image'"));
    }
    let card = rig.project_image(&auth, &session, json!({"backend":"provider","provider":SHARED}));
    assert_eq!(card["event"], "request", "{card}");
    let detail = card["detail"].as_str().unwrap();
    assert!(detail.contains("Shared Provider (builtin-antigravity)") && detail.contains("ink"));
    rig.limit_images(json!({"mode":"harness","instance":SHARED}));
    let answered = rig
        .person(
            54,
            json!({"op":"answer","thread":thread,"request":card["request"],"answer":"once"}),
        )
        .unwrap();
    assert_eq!(answered["reply"], "ok", "{answered}");
    let result = rig.wait_for_peer_reply(53);
    assert_eq!(result["ok"], false, "{result}");
    assert!(result["text"].as_str().unwrap().contains("changed"));
    assert_eq!(rig.harness.spawns(), spawns);
}

#[test]
fn disabling_a_pinned_harness_keeps_the_limit_and_never_calls_the_provider_with_its_id() {
    let mut rig = Rig::shared_id(CapabilityTarget::Provider {
        provider: SHARED.into(),
        model: None,
    });
    let pin = json!({"mode":"harness","instance":SHARED});
    rig.limit_images(pin.clone());
    let (thread, auth, session) = rig.start_thread("opencode", "main");
    let spawns = rig.harness.spawns();
    assert!(rig.project_tool(&auth).is_some());
    let mut instance = rig.svc.settings_snapshot().instance(SHARED).unwrap().clone();
    instance.enabled = false;
    let changed = rig
        .person(54, json!({"op":"update-instance","instance":instance}))
        .unwrap_or_else(|| rig.wait_for_peer_reply(54));
    assert_eq!(changed["reply"], "instance", "{changed}");
    rig.settle_probes();
    let status = rig.project_route(&thread, json!({}));
    assert_eq!(status["effective"], pin, "{status}");
    assert_eq!(status["reason_code"], "target-off");
    assert!(status.get("resolved").is_none());
    assert!(rig.project_tool(&auth).is_none());
    for args in [json!({}), json!({"provider":SHARED,"backend":"provider"})] {
        let reply = rig.project_image(&auth, &session, args);
        assert_eq!(reply["ok"], false, "{reply}");
        let reason = reply["text"].as_str().unwrap();
        assert!(reason.contains("off") || reason.contains("project"), "{reply}");
    }
    assert_eq!(rig.harness.spawns(), spawns);
}

#[test]
fn an_allowed_explicit_self_target_defers_without_running_a_second_harness() {
    let mut rig = Rig::shared_id(CapabilityTarget::Provider {
        provider: SHARED.into(),
        model: Some("chalk".into()),
    });
    rig.limit_images(json!({"mode":"allow","providers":[SHARED],"harnesses":[SHARED]}));
    let (thread, auth, session) = rig.start_thread(SHARED, "main");
    let spawns = rig.harness.spawns();
    let route = rig.project_route(&thread, json!({"backend":"provider","provider":SHARED}));
    assert_eq!(route["resolved"]["model"], "chalk", "{route}");
    let deferred = rig.project_image(&auth, &session, json!({"backend":"harness","provider":SHARED}));
    assert_eq!(deferred["ok"], false, "{deferred}");
    assert!(
        deferred["text"].as_str().unwrap().contains("native 'generate_image'"),
        "{deferred}"
    );
    assert_eq!(rig.harness.spawns(), spawns);
}

#[test]
fn the_ephemeral_harness_rechecks_the_project_and_verified_model_before_sending_the_prompt() {
    for change in ["model", "catalog", "access", "limit", "folder", "turn", "stop", "none"] {
        let revoke = change != "none";
        let mut rig = Rig::shared_id(CapabilityTarget::Provider {
            provider: SHARED.into(),
            model: None,
        });
        let alias = rig.dir.0.join("limited");
        fs::create_dir(rig.dir.0.join("other")).unwrap();
        symlink("other", &alias).unwrap();
        rig.limit_folders(json!([
            {"folder":rig.dir.0,"image_generation":{"mode":"harness","instance":SHARED}},
            {"folder":alias,"image_generation":{"mode":"off"}}
        ]));
        let (thread, auth, session) = rig.start_thread("opencode", "main");
        let route = rig.project_route(&thread, json!({}));
        assert_eq!(route["resolved"]["instance"], SHARED);
        let output = rig.dir.0.join("drawing.png");
        let request = json!({"op":"mcp-call","auth":auth,"session":session,"tool":"generate_image",
            "arguments":{"prompt":"Draw","output_path":output,"model":"gemini-4-neon"}});
        let pending = rig.tool_outcome(72, request);
        assert!(pending.reply.is_none() && pending.broadcasts.is_empty());
        let (run_name, staging, output_dir, _) = rig.latest_image_run();
        let mut stopped = None;
        if revoke {
            rig.harness.push_event(HarnessEvent::Initialized);
            rig.read_replies();
            rig.harness.push_event(HarnessEvent::SessionReady {
                thread_id: run_name.clone(),
                session_id: "draw".into(),
                afresh: false,
                catalog: None,
                current_model: None,
            });
            rig.read_replies();
            if change == "limit" {
                rig.limit_images(json!({"mode":"off"}));
            } else if change == "folder" {
                fs::remove_file(&alias).unwrap();
                symlink(".", &alias).unwrap();
            }
            rig.harness.push_event(HarnessEvent::ModelSet {
                thread_id: run_name.clone(),
                turn: (change == "turn").then_some(1),
                model: if change == "model" {
                    "unverified"
                } else {
                    "gemini-4-neon"
                }
                .into(),
                catalog: (change != "catalog").then(|| ModelCatalog {
                    supported: true,
                    models: Vec::new(),
                    efforts: Default::default(),
                    switches: Default::default(),
                    default_model: Some("gemini-4-neon".into()),
                    modes: Vec::new(),
                    forbidden: Vec::new(),
                    access_source: None,
                    requires_mode: false,
                }),
            });
            rig.read_replies();
            if change == "access" {
                let db = rusqlite::Connection::open(rig.dir.0.join("lever.db")).unwrap();
                db.execute("UPDATE threads SET mode='plan' WHERE id=?1", [&thread])
                    .unwrap();
            } else if change == "stop" {
                let reply = rig.person(73, json!({"op":"stop","thread":thread})).unwrap();
                assert_eq!(reply["reply"], "ok", "{reply}");
                stopped = Some(rig.wait_for_peer_reply(72));
            }
            let deadline = Instant::now() + LIMIT;
            loop {
                let calls = rig.harness.calls();
                assert!(
                    !calls.iter().any(|call| {
                        matches!(call, RecordedCall::SendPrompt { thread_id, .. } if thread_id == &run_name)
                    }),
                    "{change}"
                );
                if calls.contains(&RecordedCall::DeleteSession {
                    thread_id: run_name.clone(),
                    session_id: "draw".into(),
                }) {
                    break;
                }
                assert!(Instant::now() < deadline, "{change}");
                assert!(rig.wake_replies().is_empty());
                std::thread::sleep(Duration::from_millis(2));
            }
        } else {
            rig.drive_image_run_to_prompt(&run_name, "draw");
            fs::write(output_dir.join("generated.png"), sample_png(8, 8)).unwrap();
            rig.generated(&run_name);
            rig.harness.push_event(HarnessEvent::PromptFinished {
                thread_id: run_name.clone(),
                turn: 1,
                outcome: TurnOutcome::Done,
            });
            assert!(rig.read_replies().is_empty());
        }
        rig.harness.push_event(HarnessEvent::SessionDeleted {
            thread_id: run_name,
            result: Ok(()),
        });
        let reply = if let Some(stopped) = stopped {
            assert!(rig.read_replies().iter().all(|(peer, _)| *peer != 72));
            assert!(rig.wake_replies().iter().all(|(peer, _)| *peer != 72));
            stopped
        } else {
            rig.wait_for_peer_reply(72)
        };
        assert_eq!(reply["ok"], !revoke, "{reply}");
        assert_eq!(output.exists(), !revoke);
        if revoke {
            let expected = match change {
                "model" | "catalog" | "turn" => "model",
                "stop" => "stopped",
                _ => "changed",
            };
            assert!(reply["text"].as_str().unwrap().contains(expected), "{reply}");
        } else {
            let result: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
            assert_eq!(result["provider"], SHARED);
            assert_eq!(result["model"], "gemini-4-neon");
        }
        Rig::wait_for_staging_removed(&staging);
    }
}
