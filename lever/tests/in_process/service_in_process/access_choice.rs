use super::*;

fn request(svc: &mut Service, log: &mut Log, request: serde_json::Value) -> serde_json::Value {
    svc.handle_request(1, true, false, &request, log).reply.unwrap()
}

fn offer() -> ModelCatalog {
    let mut catalog = one_model_catalog("acme/a");
    catalog.modes = ["ask-first", "auto", "plan"].map(String::from).to_vec();
    catalog
}

fn waiting(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log) -> (String, String) {
    let sent = request(svc, log, json!({"op":"send","text":"keep this message","mode":"auto"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap().to_owned();
    handle.set_session_mode("s1", "ask-first");
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(log);
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: thread.clone(),
        session_id: "s1".into(),
        afresh: false,
        catalog: Some(offer()),
        current_model: Some("acme/a".into()),
    });
    svc.on_harness_readable(log);
    handle.push_event(HarnessEvent::ModeSetFailed {
        thread_id: thread.clone(),
        turn: Some(1),
        message: "Auto is disabled by settings.".into(),
    });
    let effects = svc.on_harness_readable(log);
    let choice = effects
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "request")
        .unwrap();
    assert_eq!(choice.message["kind"], "choose-access");
    assert!(
        choice.message["detail"]
            .as_str()
            .unwrap()
            .contains("disabled by settings")
    );
    assert!(
        !handle
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
    );
    (thread, choice.message["request"].as_str().unwrap().to_owned())
}

#[test]
fn choosing_after_restart_keeps_the_original_turn_and_never_repeats_the_prompt() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let (thread, id) = waiting(&mut svc, &handle, &mut log);
    svc.shutdown(&mut log).unwrap();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    assert_eq!(
        request(&mut svc, &mut log, json!({"op":"watch"}))["waiting"],
        json!([thread])
    );
    let answer = |mode| json!({"op":"answer","thread":thread,"request":id,"answer":mode});
    for mode in ["auto", "full-access", "remember-full-access"] {
        assert_eq!(request(&mut svc, &mut log, answer(mode))["code"], "invalid-answer");
    }
    let reply = request(&mut svc, &mut log, answer("ask-first"));
    assert_eq!(reply["reply"], "ok", "{reply}");
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "s1", "ask-first");
    assert!(
        handle
            .calls()
            .iter()
            .any(|call| matches!(call,RecordedCall::SetSessionModel{turn:Some(1),model,..} if model=="acme/a"))
    );
    handle.push_event(HarnessEvent::ModelSet {
        thread_id: thread.clone(),
        turn: Some(1),
        model: "acme/a".into(),
        catalog: Some(offer()),
    });
    svc.on_harness_readable(&mut log);
    assert_ne!(request(&mut svc, &mut log, answer("plan"))["reply"], "ok");
    let prompts: Vec<_> = handle
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            RecordedCall::SendPrompt { text, turn, .. } => Some((turn, text)),
            _ => None,
        })
        .collect();
    assert_eq!(prompts, [(1, "keep this message".to_owned())]);
    assert!(svc.settings_snapshot().new_thread.remembered_modes.is_empty());
}

#[test]
fn remembering_is_explicit_and_clearing_restores_the_instance_default() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let (thread, id) = waiting(&mut svc, &handle, &mut log);
    let reply = request(
        &mut svc,
        &mut log,
        json!({"op":"answer","thread":thread,"request":id,"answer":"remember-plan"}),
    );
    assert_eq!(reply["reply"], "ok", "{reply}");
    assert_eq!(svc.settings_snapshot().new_thread.remembered_modes["fake"], "plan");
    let next = request(&mut svc, &mut log, json!({"op":"send","text":"another message"}));
    assert_eq!(next["reply"], "sent", "{next}");
    let get = json!({"op":"resume","thread":next["thread"]});
    assert_eq!(request(&mut svc, &mut log, get)["mode"], "plan");
    let cleared = request(&mut svc, &mut log, json!({"op":"set-new-thread","new_thread":{}}));
    assert_eq!(cleared["reply"], "new-thread", "{cleared}");
    assert!(svc.settings_snapshot().new_thread.remembered_modes.is_empty());
}

#[test]
fn a_reminder_rechecks_auto_even_when_it_was_already_on_and_marks_the_thread_waiting() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let thread = set_wait_between_turns(
        &mut svc,
        &handle,
        &mut log,
        &dir.0,
        json!({"on":"notification_arrived"}),
    );
    let change = json!({"op":"set-mode","thread":thread,"mode":"auto"});
    let pending = svc.handle_request(1, true, false, &change, &mut log);
    assert!(pending.reply.is_none(), "{:?}", pending.reply);
    handle.push_event(HarnessEvent::ModeSet {
        thread_id: thread.clone(),
        turn: None,
    });
    svc.on_harness_readable(&mut log);
    handle.take_calls();
    notify(&mut svc, &mut log, "Editor");
    svc.on_wake(&mut log);
    assert!(
        handle
            .calls()
            .iter()
            .any(|c| matches!(c,RecordedCall::SetSessionMode{turn:Some(2),mode,..} if mode=="auto"))
    );
    handle.push_event(HarnessEvent::ModeSetFailed {
        thread_id: thread.clone(),
        turn: Some(2),
        message: "Auto unavailable in fast mode.".into(),
    });
    let effects = svc.on_harness_readable(&mut log);
    assert!(
        effects
            .broadcasts
            .iter()
            .any(|event| event.message["kind"] == "choose-access"
                && event.message["detail"].as_str().unwrap().contains("fast mode"))
    );
    assert_eq!(
        request(&mut svc, &mut log, json!({"op":"watch"}))["waiting"],
        json!([thread])
    );
    assert!(
        !handle
            .calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt { .. }))
    );
}

#[test]
fn stop_withdraws_the_choice_and_restart_never_sends_the_message() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let (thread, id) = waiting(&mut svc, &handle, &mut log);
    let stopped = request(&mut svc, &mut log, json!({"op":"stop","thread":thread}));
    assert_eq!(stopped["reply"], "ok", "{stopped}");
    svc.shutdown(&mut log).unwrap();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let stale = request(
        &mut svc,
        &mut log,
        json!({"op":"answer","thread":thread,"request":id,"answer":"remember-plan"}),
    );
    assert_eq!(stale["code"], "no-request", "{stale}");
    assert!(svc.settings_snapshot().new_thread.remembered_modes.is_empty());
    assert!(handle.calls().is_empty());
}

#[test]
fn only_the_drawer_can_remember_one_offered_mode_before_sending() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _) = build_service(&dir, full_capabilities(), None);
    let settings = json!({"op":"set-new-thread","new_thread":{"instance":"fake","model":"acme/a"}});
    let surface =
        |svc: &mut Service, log: &mut Log, frame: &serde_json::Value| svc.handle_request(2, false, false, frame, log);
    assert_eq!(
        surface(&mut svc, &mut log, &settings).reply.unwrap()["code"],
        "unsupported"
    );
    assert_eq!(request(&mut svc, &mut log, settings)["reply"], "new-thread");
    let mut expected = svc.settings_snapshot().new_thread.clone();
    let choice = |mode: &str| json!({"op":"remember-mode","instance":"fake","model":"acme/a","mode":mode});
    let plan = choice("plan");
    assert_eq!(
        surface(&mut svc, &mut log, &plan).reply.unwrap()["code"],
        "invalid-mode"
    );
    assert!(
        surface(&mut svc, &mut log, &json!({"op":"models","instance":"fake"}))
            .reply
            .is_none()
    );
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    let mut catalog = offer();
    catalog.models[0].auto_unavailable = true;
    catalog.forbidden.push("ask-first".into());
    handle.push_event(HarnessEvent::ModelsProbed {
        cwd: common::home_dir(),
        result: Ok(catalog),
    });
    svc.on_harness_readable(&mut log);
    let agent = svc.handle_thread_request(3, false, "t-agent", &plan, &mut log);
    assert_eq!(agent.reply.unwrap()["code"], "invalid-mode");
    let mut other = plan.clone();
    other["model"] = json!("acme/other");
    for frame in [choice("auto"), choice("ask-first"), choice("full-access"), other] {
        let denied = surface(&mut svc, &mut log, &frame).reply.unwrap();
        assert_eq!(denied["code"], "invalid-mode", "{frame} {denied}");
    }
    assert_eq!(svc.settings_snapshot().new_thread, expected);
    let saved = surface(&mut svc, &mut log, &plan);
    let reply = saved.reply.unwrap();
    assert_eq!(reply["reply"], "ok", "{reply}");
    assert!(saved.broadcasts.iter().any(|b| b.message["event"] == "instances"
        && b.message["new_thread"]["remembered_modes"]["fake"] == "plan"));
    expected.remembered_modes.insert("fake".into(), "plan".into());
    assert_eq!(svc.settings_snapshot().new_thread, expected);
}
