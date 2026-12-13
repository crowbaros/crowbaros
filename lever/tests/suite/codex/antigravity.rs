use super::*;

fn reviewer(dir: &TempDir, model: &str) -> Value {
    let script = crate::common::write_script(
        &dir.0,
        &json!({
            "agent_info":{"name":"Antigravity ACP Server","version":"1.5.28"},
            "modes":true,"mode_values":["default","accept-edits","auto","plan"],
            "models":[{"id":model,"name":"Example","efforts":["low","high"]}]
        }),
    );
    let mut instance = crate::harness_instances::antigravity_stub_instance(dir, &script);
    instance["args"] = json!(["acp", "--sandbox"]);
    instance["env"]["EXPECT_SANDBOX"] = json!("1");
    instance
}

fn session_starts(log: &Path) -> usize {
    crate::common::rpc_sent(log)
        .iter()
        .filter(|r| {
            matches!(
                r["method"].as_str(),
                Some("session/new" | "session/load" | "session/resume")
            )
        })
        .count()
}

#[test]
fn antigravity_plan_and_terminal_sandbox_cannot_qualify_a_reviewer_or_its_workers() {
    let dir = TempDir::new();
    let model = "gemini-4-neon";
    let (_lever, mut peer, parent) = review_parent_with_instances(&dir.0, vec![reviewer(&dir, model)]);
    let catalog = call(&mut peer, json!({"op":"models","instance":"work","cwd":"/tmp"}));
    assert!(
        catalog["modes"].as_array().unwrap().iter().any(|m| m["id"] == "plan"),
        "{catalog}"
    );
    call(&mut peer, json!({"op":"efforts","instance":"work","model":model}));
    let targets = call(
        &mut peer,
        json!({"op":"review-targets","thread":parent,"instance":"work"}),
    );
    assert_eq!(targets["parent_mode"], "unrestricted", "{targets}");
    let offered = &targets["targets"][0]["models"][0];
    assert_eq!(offered["id"], model, "{targets}");
    assert!(
        offered["efforts"].as_array().unwrap().contains(&json!("high")),
        "{targets}"
    );
    assert_eq!(targets["targets"][0]["status"], "unverified", "{targets}");
    let log = dir.0.join("stub.log");
    let before = session_starts(&log);
    assert!(before > 0);
    for (key, model, effort) in [
        ("matching", model, "high"),
        ("bad_model", "unknown", "high"),
        ("bad_effort", model, "unsupported"),
    ] {
        let request = json!({
            "op":"review","thread":parent,"turn":1,"key":key,"instance":"work",
            "model":model,"effort":effort,"brief":"Withheld brief"
        });
        let refused = call(&mut peer, request);
        assert_eq!(refused["code"], "refused", "{refused}");
        assert!(refused["message"].as_str().unwrap().contains("helpers"), "{refused}");
    }
    assert_eq!(
        call(&mut peer, json!({"op":"tasks","thread":parent}))["tasks"],
        json!([])
    );
    assert_eq!(session_starts(&log), before);
    assert!(crate::common::stub_prompts(&log).is_empty());
}

#[test]
fn antigravity_cannot_receive_a_review_followup_when_it_replaces_a_verified_instance() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = review_parent(&dir.0);
    let receipt = call(&mut peer, review(&parent, "first", "Private review"));
    let child = receipt["child"].as_str().unwrap();
    assert_eq!(review_ended(&mut peer, &receipt)["state"], "done");
    lever.kill_and_wait();
    let mut replacement = reviewer(&dir, "fixture");
    replacement["id"] = json!("fixture");
    let settings = dir.0.join("settings.json");
    std::fs::write(&settings, json!({"version":1,"instances":[replacement]}).to_string()).unwrap();
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), settings.display().to_string()],
        &[],
    );
    let mut peer = handshake(&lever.person);
    let catalog = call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    assert_eq!(catalog["models"][0]["id"], "fixture", "{catalog}");
    call(
        &mut peer,
        json!({"op":"efforts","instance":"fixture","model":"fixture"}),
    );
    let log = dir.0.join("stub.log");
    let before = session_starts(&log);
    assert!(before > 0);
    let reply = call(
        &mut peer,
        json!({"op":"send","thread":child,"text":"Withheld follow-up"}),
    );
    assert_eq!(reply["reply"], "sent", "{reply}");
    let events = turn_events(&mut peer, child, 2);
    let failure = events.last().unwrap();
    assert_eq!(failure["event"], "failed", "{events:?}");
    assert!(
        failure["message"]
            .as_str()
            .unwrap()
            .contains("cannot verify a read-only review"),
        "{events:?}"
    );
    assert_eq!(session_starts(&log), before);
    assert!(crate::common::stub_prompts(&log).is_empty());
}

#[test]
fn a_late_bridge_confirmation_expires_when_parent_settings_change_or_antigravity_takes_over() {
    for kind in ["codex", "antigravity"] {
        let dir = TempDir::new();
        let (lever, mut peer, parent) = review_parent(&dir.0);
        let mut person = handshake(&lever.person);
        let settings = json!({"op":"set-delegation","expected":{},"delegation":{"when":"ask-before-delegating"}});
        assert_eq!(call(&mut person, settings)["reply"], "ok");
        let turn = send_calls(
            &dir.0,
            &mut peer,
            &parent,
            json!([bridge_assignment("first", "Withheld brief")]),
        );
        let request = read_until(&mut peer, |v| v["event"] == "request");
        assert_eq!(request["title"], "delegate");
        assert_eq!(request["state"], "waiting");
        let mut replacement = if kind == "antigravity" {
            reviewer(&dir, "gemini-4-neon")
        } else {
            let mut codex = codex_instance("fixture", "Fixture", &dir.0);
            codex["env"] = json!({"EXAMPLE_SETTING":"changed"});
            codex
        };
        replacement["id"] = json!("fixture");
        let changed = call(&mut person, json!({"op":"update-instance","instance":replacement}));
        assert_eq!(changed["reply"], "instance");
        assert_eq!(changed["instance"]["kind"], kind);
        let answer = call(
            &mut person,
            json!({"op":"answer","thread":parent,"request":request["request"],"answer":"once"}),
        );
        assert_eq!(answer["reply"], "ok");
        let result = tool_results(&mut peer, &parent, turn);
        assert!(
            result["replies"][0]["error"]
                .as_str()
                .unwrap()
                .contains("live main session"),
            "{result}"
        );
        assert_eq!(
            call(&mut person, json!({"op":"tasks","thread":parent}))["tasks"],
            json!([])
        );
        assert!(!dir.0.join("review-opened").exists());
        assert_eq!(session_starts(&dir.0.join("stub.log")), 0);
    }
}
