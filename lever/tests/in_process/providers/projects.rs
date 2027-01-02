use super::*;
use rusqlite::Connection;
use std::os::unix::fs::symlink;
use std::path::Path;

impl Rig {
    fn with_image_providers() -> Self {
        let mut rig = Self::new(None, MemoryKeyring::unlocked());
        for request in [
            json!({"op":"add-provider","provider":local("desk","Desk")}),
            json!({"op":"add-provider","provider":openai("cloud","Cloud"),"api_key":SENTINEL}),
        ] {
            let (reply, _) = rig.ask(request);
            assert_eq!(reply["reply"], "capability-status", "{reply}");
        }
        assert_eq!(rig.status()["state"], "ambiguous");
        rig
    }

    fn set_limits(&mut self, expected: &Value, projects: &Value) -> Value {
        let (reply, broadcasts) =
            self.ask(json!({"op":"set-project-capabilities","expected":expected,"projects":projects}));
        assert_eq!(reply["reply"], "capability-status", "{reply}");
        let event = capability_event(&broadcasts).unwrap();
        if projects == &json!([]) {
            assert!(reply.get("project_capabilities").is_none());
        } else {
            assert_eq!(reply["project_capabilities"], *projects);
        }
        assert_eq!(event["project_capabilities"], reply["project_capabilities"]);
        self.assert_no_leak(&[event, &reply]);
        reply
    }

    fn preview(&mut self, scope: &Value, mut request: Value) -> Value {
        request["op"] = json!("project-capability-status");
        request["scope"] = scope.clone();
        let (reply, broadcasts) = self.ask(request);
        assert!(capability_event(&broadcasts).is_none());
        assert_eq!(reply["reply"], "project-capability-status", "{reply}");
        self.assert_no_leak(&[&reply]);
        reply
    }

    fn record_thread(&self, id: &str, cwd: &Path) {
        Connection::open(&self.db)
            .unwrap()
            .execute(
                "INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES (?1,'fake','Fake','ask-first','Project',?2,1,1)",
                [id, cwd.to_str().unwrap()],
            )
            .unwrap();
    }
}

#[test]
fn folder_and_thread_routes_follow_every_symlink_hop_and_intersect_enclosing_pins() {
    let mut rig = Rig::with_image_providers();
    let base = &rig._dir.0;
    let book = base.join("book");
    let draft = book.join("draft");
    let sibling = base.join("bookcase");
    let alias = base.join("alias");
    let out = book.join("other");
    let through = base.join("through");
    std::fs::create_dir_all(&draft).unwrap();
    std::fs::create_dir(&sibling).unwrap();
    symlink("book", &alias).unwrap();
    symlink("../bookcase", &out).unwrap();
    symlink("book/other", &through).unwrap();
    rig.record_thread("t-draft", &draft);
    rig.record_thread("t-through", &through);
    let pin = json!({"mode":"provider","provider":"desk","model":"ink"});
    let rules = json!([
        {"folder":draft,"image_generation":{"mode":"allow","providers":["cloud","desk"]}},
        {"folder":book,"image_generation":pin}
    ]);
    let saved = rig.set_limits(&json!([]), &rules);
    assert_eq!(saved["image_generation"]["state"], "ambiguous");
    assert_eq!(rig.file()["version"], SETTINGS_VERSION);
    assert_eq!(rig.file()["project_capabilities"], rules);
    for scope in [
        json!({"thread":"t-draft"}),
        json!({"thread":"t-through"}),
        json!({"folder":alias.join("draft")}),
        json!({"folder":draft}),
        json!({"folder":through}),
        json!({"folder":out}),
    ] {
        for request in [json!({}), json!({"provider":"desk"}), json!({"model":"ink"})] {
            let route = rig.preview(&scope, request);
            assert_eq!(route["effective"], pin);
            assert_eq!(route["resolved"]["provider"], "desk");
            assert_eq!(route["resolved"]["model"], "ink");
            assert!(route["inherited"].as_array().unwrap().contains(&rules[1]));
        }
        for request in [
            json!({"provider":"cloud"}),
            json!({"model":"watercolor"}),
            json!({"provider":"desk","model":"other"}),
            json!({"instance":ANTIGRAVITY_INSTANCE_ID}),
        ] {
            let route = rig.preview(&scope, request);
            assert_eq!(route["reason_code"], "project-restricted", "{route}");
            assert!(route.get("resolved").is_none());
        }
    }
    let outside = rig.preview(&json!({"folder":sibling}), json!({"provider":"cloud"}));
    assert_eq!(outside["resolved"]["provider"], "cloud");
    assert_eq!(outside["inherited"], json!([]));
    assert!(outside.get("effective").is_none());
    let mut off = rules.clone();
    off[1] = json!({"folder":alias,"image_generation":{"mode":"off"}});
    rig.set_limits(&rules, &off);
    for scope in [
        json!({"folder":draft}),
        json!({"thread":"t-draft"}),
        json!({"folder":alias.join("draft")}),
    ] {
        let route = rig.preview(&scope, json!({"provider":"cloud"}));
        assert_eq!(route["state"], "off");
        assert!(route.get("resolved").is_none());
    }
}

#[test]
fn a_project_default_replaces_a_global_pin_but_never_reopens_global_off() {
    let mut rig = Rig::with_image_providers();
    let folder = rig._dir.0.clone();
    rig.record_thread("t-book", &folder);
    let thread = json!({"thread":"t-book"});
    let limits = json!([{"folder":folder,"image_generation":{"mode":"provider","provider":"desk"}}]);
    rig.set_limits(&json!([]), &limits);
    for target in [
        json!({"mode":"provider","provider":"cloud","model":"ink"}),
        json!({"mode":"off"}),
    ] {
        let saved = rig
            .ask(json!({"op":"set-capabilities","capabilities":{"image_generation":target}}))
            .0;
        assert_eq!(saved["project_capabilities"], limits);
        for request in [
            json!({}),
            json!({"provider":"desk"}),
            json!({"model":"chalk"}),
            json!({"provider":"cloud"}),
        ] {
            let route = rig.preview(&thread, request.clone());
            if target["mode"] == "off" {
                assert_eq!(route["state"], "off");
                assert!(route.get("resolved").is_none());
            } else if request["provider"] == "cloud" {
                assert_eq!(route["reason_code"], "project-restricted");
                assert!(route.get("resolved").is_none());
            } else {
                assert_eq!(route["resolved"]["provider"], "desk");
                assert_eq!(
                    route["resolved"]["model"],
                    request["model"].as_str().unwrap_or("gpt-image-1")
                );
            }
        }
    }
}

#[test]
fn project_previews_check_pinned_and_requested_models_with_the_selected_provider() {
    let mut rig = Rig::with_image_providers();
    let folder = rig._dir.0.clone();
    let scope = json!({"folder":folder});
    let provider = json!({"id":"paint","name":"Paint","kind":"google-gemini"});
    let added = rig
        .ask(json!({"op":"add-provider","provider":provider,"api_key":SENTINEL}))
        .0;
    assert_eq!(added["reply"], "capability-status", "{added}");
    let model = "org/image";
    let local = rig.preview(&scope, json!({"provider":"desk","model":model}));
    assert_eq!(local["resolved"]["model"], model);
    let supported = rig.preview(
        &scope,
        json!({"provider":"paint","model":"models/gemini-2.5-flash-image"}),
    );
    assert_eq!(supported["state"], "ready", "{supported}");
    let requested = rig.preview(&scope, json!({"provider":"paint","model":model}));
    let pin = json!([{"folder":folder,"image_generation":{"mode":"provider","provider":"paint","model":model}}]);
    rig.set_limits(&json!([]), &pin);
    let pinned = rig.preview(&scope, json!({}));
    for preview in [requested, pinned] {
        assert_eq!(preview["state"], "unavailable", "{preview}");
        assert_eq!(preview["reason_code"], "not-capable");
        assert!(preview["reason"].as_str().unwrap().contains("Gemini Model"));
        assert!(preview.get("resolved").is_none());
    }
    let blocked = rig.preview(&scope, json!({"provider":"desk"}));
    assert_eq!(blocked["reason_code"], "project-restricted");
}

#[test]
fn a_missing_pinned_provider_never_reopens_automatic_or_explicit_routes() {
    let mut rig = Rig::with_image_providers();
    let folder = rig._dir.0.clone();
    let scope = json!({"folder":folder});
    let pin = json!([{"folder":folder,"image_generation":{"mode":"provider","provider":"desk"}}]);
    rig.set_limits(&json!([]), &pin);
    let removed = rig.ask(json!({"op":"remove-provider","id":"desk"})).0;
    assert_eq!(removed["project_capabilities"], pin);
    assert_eq!(removed["image_generation"]["resolved"]["provider"], "cloud");
    assert_eq!(rig.file()["version"], SETTINGS_VERSION);
    assert_eq!(rig.file()["project_capabilities"], pin);
    let loaded = SettingsManager::from_file(rig.settings.clone());
    assert!(loaded.error().is_none());
    assert_eq!(
        serde_json::to_value(&loaded.settings().project_capabilities).unwrap(),
        pin
    );
    let missing = rig.preview(&scope, json!({}));
    assert_eq!(missing["reason_code"], "missing-target");
    assert!(missing.get("resolved").is_none());
    let denied = rig.preview(&scope, json!({"provider":"cloud"}));
    assert_eq!(denied["reason_code"], "project-restricted");
    assert!(denied.get("resolved").is_none());
    rig.set_limits(&pin, &json!([]));
    assert_eq!(rig.file()["version"], SETTINGS_VERSION);
    assert_eq!(rig.preview(&scope, json!({}))["resolved"]["provider"], "cloud");
}

#[test]
fn an_allowlist_filters_automatic_and_keeps_disabled_harnesses_and_removed_providers() {
    let mut settings = LeverSettings::default();
    let instance = settings.instance_mut(ANTIGRAVITY_INSTANCE_ID).unwrap();
    instance.enabled = true;
    let mut instance = instance.clone();
    let mut rig = Rig::new(Some(settings), MemoryKeyring::unlocked());
    let folder = rig._dir.0.clone();
    let scope = json!({"folder":folder});
    let model = rig.preview(&scope, json!({"model":"ink"}));
    assert_eq!(model["reason_code"], "not-capable");
    assert!(model["reason"].as_str().unwrap().contains("verified"));
    let verified = rig.preview(
        &scope,
        json!({"instance":ANTIGRAVITY_INSTANCE_ID,"model":"gemini-4-neon"}),
    );
    assert_eq!(verified["resolved"]["model"], "gemini-4-neon");
    assert!(model.get("resolved").is_none());
    rig.ask(json!({"op":"add-provider","provider":local("desk","Desk")}));
    rig.ask(json!({"op":"add-provider","provider":local("other","Other")}));
    let allowed = json!([{"folder":folder,"image_generation":{"mode":"allow","providers":["desk"],"harnesses":[ANTIGRAVITY_INSTANCE_ID]}}]);
    rig.set_limits(&json!([]), &allowed);
    assert_eq!(rig.preview(&scope, json!({}))["state"], "ambiguous");
    assert_eq!(
        rig.preview(&scope, json!({"instance":ANTIGRAVITY_INSTANCE_ID}))["resolved"]["kind"],
        "harness"
    );
    assert_eq!(
        rig.preview(&scope, json!({"provider":"other"}))["reason_code"],
        "project-restricted"
    );
    instance.enabled = false;
    let changed = rig.ask(json!({"op":"update-instance","instance":instance})).0;
    assert_eq!(changed["reply"], "instance", "{changed}");
    rig.settle();
    assert_eq!(rig.file()["project_capabilities"], allowed);
    assert_eq!(rig.preview(&scope, json!({}))["resolved"]["provider"], "desk");
    assert_eq!(
        rig.preview(&scope, json!({"instance":ANTIGRAVITY_INSTANCE_ID}))["reason_code"],
        "target-off"
    );
    rig.ask(json!({"op":"remove-provider","id":"desk"}));
    assert_eq!(rig.file()["project_capabilities"], allowed);
    assert_eq!(rig.preview(&scope, json!({}))["reason_code"], "no-backend");
    let pinned = json!([{"folder":folder,"image_generation":{"mode":"harness","instance":ANTIGRAVITY_INSTANCE_ID}}]);
    rig.set_limits(&allowed, &pinned);
    assert_eq!(rig.preview(&scope, json!({}))["reason_code"], "target-off");
    assert_eq!(
        rig.preview(&scope, json!({"provider":"other"}))["reason_code"],
        "project-restricted"
    );
}

#[test]
fn an_unverifiable_folder_blocks_routing_but_its_limit_can_be_removed() {
    let mut rig = Rig::with_image_providers();
    let root = rig._dir.0.clone();
    let missing = root.join("lost");
    let rules = json!([{"folder":missing,"image_generation":{"mode":"off"}}]);
    let save = json!({"op":"set-project-capabilities","expected":[],"projects":rules});
    assert_eq!(rig.ask(save.clone()).0["code"], "project-error");
    std::fs::create_dir(&missing).unwrap();
    rig.set_limits(&json!([]), &rules);
    std::fs::remove_dir(&missing).unwrap();
    for folder in [&missing, &root] {
        let reply = rig
            .ask(json!({"op":"project-capability-status","scope":{"folder":folder},"provider":"cloud"}))
            .0;
        assert_eq!(reply["code"], "project-error", "{reply}");
    }
    assert_eq!(rig.ask(save).0["code"], "refused");
    assert_eq!(rig.file()["project_capabilities"], rules);
    rig.set_limits(&rules, &json!([]));
    assert!(rig.file().get("project_capabilities").is_none());
}

#[test]
fn a_pending_folder_check_cannot_authorize_a_different_thread_folder_or_overwrite_newer_settings() {
    let mut rig = Rig::with_image_providers();
    let root = rig._dir.0.clone();
    let draft = root.join("draft");
    std::fs::create_dir(&draft).unwrap();
    rig.record_thread("t-book", &root);
    let query = json!({"op":"project-capability-status","scope":{"thread":"t-book"},"provider":"cloud"});
    let pending = rig.svc.handle_request(1, true, false, &query, &mut rig.log);
    assert!(pending.reply.is_none());
    Connection::open(&rig.db)
        .unwrap()
        .execute("UPDATE threads SET cwd=?1 WHERE id='t-book'", [draft.to_str().unwrap()])
        .unwrap();
    assert_eq!(rig.finish(pending.broadcasts).0["code"], "project-error");
    let rules = json!([{"folder":draft,"image_generation":{"mode":"off"}}]);
    let change = json!({"op":"set-project-capabilities","expected":[],"projects":rules});
    for request in [query, change] {
        let pending = rig.svc.handle_request(1, true, false, &request, &mut rig.log);
        assert!(pending.reply.is_none());
        let mut next = rig.svc.settings_snapshot().clone();
        next.capabilities.image_generation = if next.capabilities.image_generation.is_auto() {
            crowbar_protocol::lever::CapabilityTarget::Off
        } else {
            crowbar_protocol::lever::CapabilityTarget::Auto
        };
        write_settings_file(&rig.settings, &next).unwrap();
        let refused = rig.finish(pending.broadcasts).0;
        assert_eq!(refused["code"], "refused", "{refused}");
        rig.svc.on_settings_changed(&mut rig.log);
        assert_eq!(rig.file(), serde_json::to_value(&next).unwrap());
    }
}

#[test]
fn a_policy_edit_during_a_check_invalidates_the_result_even_after_a_live_reload() {
    let mut rig = Rig::with_image_providers();
    let folder = rig._dir.0.clone();
    let scope = json!({"folder":folder});
    let query = json!({"op":"project-capability-status","scope":scope,"provider":"cloud"});
    let pending = rig.svc.handle_request(1, true, false, &query, &mut rig.log);
    assert!(pending.reply.is_none());
    let mut edited = rig.file();
    edited["project_capabilities"] = json!([{"folder":folder,"image_generation":{"mode":"off"}}]);
    std::fs::write(&rig.settings, serde_json::to_vec(&edited).unwrap()).unwrap();
    rig.svc.on_settings_changed(&mut rig.log);
    assert_eq!(rig.finish(pending.broadcasts).0["code"], "refused");
    assert_eq!(rig.preview(&scope, json!({"provider":"cloud"}))["state"], "off");
    edited["project_capabilities"][0]["image_generation"]["mode"] = json!("of");
    std::fs::write(&rig.settings, serde_json::to_vec(&edited).unwrap()).unwrap();
    rig.svc.on_settings_changed(&mut rig.log);
    let refused = rig.ask(query).0;
    assert_eq!(refused["code"], "refused", "{refused}");
    assert!(refused.get("resolved").is_none());
    let status = rig.ask(json!({"op":"capability-status"})).0;
    assert!(status["settings_error"].is_string());
    assert_eq!(status["project_capabilities"][0]["image_generation"]["mode"], "off");
}

#[test]
fn an_unsupported_settings_version_cannot_lift_a_project_restriction_on_reload() {
    let mut rig = Rig::with_image_providers();
    let folder = rig._dir.0.clone();
    let mut unrestricted = rig.file();
    unrestricted["version"] = json!(3);
    let limits = json!([{"folder":folder,"image_generation":{"mode":"off"}}]);
    rig.set_limits(&json!([]), &limits);

    let bytes = serde_json::to_vec(&unrestricted).unwrap();
    std::fs::write(&rig.settings, &bytes).unwrap();
    rig.svc.on_settings_changed(&mut rig.log);
    let status = rig.ask(json!({"op":"capability-status"})).0;
    assert!(status["settings_error"].is_string(), "{status}");
    assert_eq!(status["project_capabilities"], limits);
    let query = json!({"op":"project-capability-status","scope":{"folder":folder},"provider":"cloud"});
    let refused = rig.ask(query).0;
    assert_eq!(refused["code"], "refused", "{refused}");
    assert!(refused.get("resolved").is_none());
    assert_eq!(std::fs::read(&rig.settings).unwrap(), bytes);
}

#[test]
fn the_person_socket_rejects_malformed_scopes_targets_and_limits_before_saving() {
    let mut rig = Rig::with_image_providers();
    let saved = rig.file();
    let root = rig._dir.0.clone();
    for request in [
        json!({"op":"project-capability-status","scope":{"folder":"relative"}}),
        json!({"op":"project-capability-status","scope":{"thread":"t-book","folder":root}}),
        json!({"op":"project-capability-status","scope":{"folder":root},"provider":"cloud","instance":"one"}),
        json!({"op":"project-capability-status","scope":{"folder":root},"backend":"provider"}),
        json!({"op":"project-capability-status","scope":{"folder":root},"backend":"harness","instance":"one"}),
        json!({"op":"project-capability-status","scope":{"folder":root},"model":" bad"}),
        json!({"op":"project-capability-status","scope":{"folder":root},"provider":"bad id"}),
        json!({"op":"project-capability-status","scope":{"folder":root},"provder":"other"}),
        json!({"op":"set-project-capabilities","expected":[],"projects":[{"folder":root,"image_generation":{"mode":"allow","providers":[""]}}]}),
        json!({"op":"set-project-capabilities","projects":[]}),
    ] {
        let reply = rig.ask(request).0;
        assert_eq!(reply["code"], "invalid-request", "{reply}");
    }
    for rule in [
        json!({"mode":"allow","providers":["unknown"]}),
        json!({"mode":"provider","provider":"unknown"}),
        json!({"mode":"harness","instance":"unknown"}),
    ] {
        let reply = rig.ask(json!({"op":"set-project-capabilities","expected":[],"projects":[{"folder":root,"image_generation":rule}]})).0;
        assert_eq!(reply["code"], "no-instance", "{reply}");
    }
    assert_eq!(rig.file(), saved);
}
