use super::*;

fn answer(peer: &mut UnixStream, thread: Option<&str>, text: &str) -> (String, String) {
    let (id, turn) = send(peer, thread, text);
    let events = turn_events(peer, &id, turn);
    let answer = text_of(&events);
    let ended = events.last().unwrap();
    let text = if answer.is_empty() { ended.to_string() } else { answer };
    (id, text)
}

#[test]
fn readiness_rechecks_the_selected_harness_after_a_missed_first_account_reply() {
    let dir = TempDir::new();
    let marker = dir.0.join("fail-account");
    std::fs::write(&marker, "").unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let initial = call(&mut peer, json!({"op":"instances"}));
    assert_ne!(real_client::instance_state(&initial, "fixture"), "signed-in");
    std::fs::remove_file(marker).unwrap();
    let models = real_client::instance_ready(&mut peer, &dir.0, "fixture", "signed-in");
    assert_eq!(models["models"][0]["id"], "fixture");
}

#[test]
fn a_newer_codex_works_and_takes_a_limited_task_and_an_older_one_says_what_it_needs() {
    for version in ["0.177.0", "0.250.3", "1.0.0"] {
        let dir = TempDir::new();
        std::fs::write(dir.0.join("version"), version).unwrap();
        let (lever, mut peer, parent) = delegate_parent(&dir.0);
        let mut watcher = handshake(&lever.person);
        resume(&mut watcher, &parent);
        let receipt = call(&mut peer, limited_task(&parent, "newer", "Check the draft"));
        assert_eq!(receipt["reply"], "delegated", "{version} {receipt}");
        assert_eq!(task_ended(&mut watcher, &receipt)["state"], "done", "{version}");
    }
    let dir = TempDir::new();
    std::fs::write(dir.0.join("version"), "0.176.9").unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    call(&mut peer, json!({"op":"check-instances","id":"fixture"}));
    let refused = call(
        &mut peer,
        json!({"op":"send","cwd":"/tmp","instance":"fixture","text":"hello"}),
    );
    assert_eq!(refused["reply"], "error", "{refused}");
    assert!(refused.to_string().contains("0.177.0 or newer"), "{refused}");
}

#[test]
fn a_missing_ability_is_named_and_leaves_the_thread_working() {
    let dir = TempDir::new();
    std::fs::write(
        dir.0.join("unsupported"),
        "skills/list\ncollaborationMode/list\naccount/rateLimits/read\nthread/settings/update\nthread/compact/start\nthread/sample\n",
    )
    .unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let (id, first) = answer(&mut peer, None, "hello");
    assert_eq!(first, "answered");
    for (command, named) in [
        ("/plan on", "planning"),
        ("/limits", "account limits"),
        ("/fast on", "Fast"),
        ("/fast on", "Fast"),
        ("/compact", "compacting on request"),
        ("/compact", "compacting on request"),
    ] {
        let (_, told) = answer(&mut peer, Some(&id), command);
        assert!(
            told.contains(&format!("Lever cannot use {named} with this Codex version.")),
            "{command} {told}"
        );
        assert_eq!(answer(&mut peer, Some(&id), "go on").1, "answered", "{command}");
    }
    crate::common::wait_within(std::time::Duration::from_secs(10), "the note about suggestions", || {
        resume(&mut peer, &id).to_string().contains("suggested replies")
    });
    drop(peer);
    drop(lever);
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    assert_eq!(answer(&mut peer, Some(&id), "after a restart").1, "answered");
    assert_eq!(answer(&mut peer, Some(&id), "and again").1, "answered");
    let record = resume(&mut peer, &id).to_string();
    for (named, times) in [("listing skills", 1), ("suggested replies", 1), ("account limits", 1)] {
        let sentence = format!("Lever cannot use {named} with this Codex version.");
        assert_eq!(record.matches(&sentence).count(), times, "{named} {record}");
    }
}

#[test]
fn background_compaction_says_when_codex_no_longer_offers_it() {
    for (marker, value, wanted, told) in [
        ("features-gone", "", true, false),
        ("features-gone", "async_compaction", true, true),
        ("features-gone", "async_compaction", false, false),
        ("features-held-off", "async_compaction", true, false),
        ("unsupported", "experimentalFeature/list", true, true),
        ("broken", "experimentalFeature/list", true, false),
    ] {
        let dir = TempDir::new();
        std::fs::write(dir.0.join(marker), value).unwrap();
        let mut instance = codex_instance("other", "Other", &dir.0);
        instance["background_compaction"] = json!(wanted);
        let lever = start_with_instances(&dir.0, vec![instance]);
        let mut peer = handshake(&lever.person);
        call(&mut peer, json!({"op":"check-instances","id":"other"}));
        let mut thread = None;
        for turn in 1..=2 {
            let sent = call(
                &mut peer,
                json!({"op":"send","thread":thread,"cwd":"/tmp","instance":"other","text":"hello"}),
            );
            let id = sent["thread"].as_str().unwrap().to_owned();
            assert_eq!(text_of(&turn_events(&mut peer, &id, turn)), "answered");
            thread = Some(id);
        }
        let record = resume(&mut peer, thread.as_deref().unwrap()).to_string();
        let said = record.contains("Lever cannot use background compaction");
        assert_eq!(said, told, "{marker} {value} {wanted} {record}");
    }
}

#[test]
fn a_codex_without_native_forks_continues_with_the_history() {
    for missing in ["thread/fork", "thread/goal/get", "thread/turns/list"] {
        let dir = TempDir::new();
        std::fs::write(dir.0.join("with-forks"), "").unwrap();
        std::fs::write(dir.0.join("unsupported"), missing).unwrap();
        let lever = start(&dir.0);
        let mut peer = handshake(&lever.person);
        let (source, _) = answer(&mut peer, None, "first");
        let reply = call(
            &mut peer,
            json!({"op":"fork-thread","thread":source,"key":"one","point":{"turn":1,"message":"reply"}}),
        );
        let child = reply["thread"].as_str().unwrap().to_owned();
        assert_eq!(answer(&mut peer, Some(&child), "go").1, "answered", "{missing}");
        let record = resume(&mut peer, &child);
        assert_eq!(record["fork"]["native"], false, "{missing}");
        assert!(record.to_string().contains("Lever cannot use native forks"), "{record}");
        let archived = std::fs::read_to_string(dir.0.join("archived")).unwrap_or_default();
        assert_eq!(!archived.is_empty(), missing == "thread/goal/get", "{missing}");
    }
}

#[test]
fn a_delegate_gets_no_brief_until_its_session_confirms_every_feature_is_off() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let version = "cannot check a read-only session with this Codex version";
    let on = "everything a read-only session must not use is off";
    for (index, (marker, value, named, told)) in [
        ("features-stuck-on", "multi_agent", "Feature: multi_agent.", on),
        ("features-stuck-on", "brand_new", "Feature: brand_new.", on),
        ("features-stuck-on", "renamed_agents", "Feature: renamed_agents.", on),
        ("features-gone", "hooks", "Feature: hooks.", version),
        ("unsupported", "experimentalFeature/list", version, version),
        (
            "features-unknown",
            "hooks",
            "Codex stopped before",
            "Codex stopped before",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let path = dir.0.join(marker);
        std::fs::write(&path, value).unwrap();
        let receipt = call(
            &mut peer,
            limited_task(&parent, &format!("try-{index}"), "Withheld brief"),
        );
        assert_eq!(receipt["reply"], "delegated", "{value} {receipt}");
        let ended = task_ended(&mut watcher, &receipt);
        assert_eq!(ended["state"], "failed", "{value}");
        assert!(ended.to_string().contains(told), "{value} {ended}");
        assert!(!dir.0.join("reviews").exists(), "{value}");
        let child = resume(&mut peer, receipt["tasks"][0]["child"].as_str().unwrap());
        assert!(child.to_string().contains(named), "{value} {child}");
        assert_eq!(answer(&mut peer, None, "go on").1, "answered", "{value}");
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn a_codex_that_cannot_steer_is_asked_once_and_then_messages_wait() {
    let dir = TempDir::new();
    std::fs::write(dir.0.join("unsupported"), "turn/steer").unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let (id, _) = send(&mut peer, None, "wait");
    read_until(&mut peer, |event| event["event"] == "text");
    steer_ends(&mut peer, &id, "first", "queued");
    let sent = call(&mut peer, json!({"op":"send","thread":id,"text":"second"}));
    assert_eq!(sent["reply"], "queued", "{sent}");
    assert_eq!(sent["state"], "queued", "{sent}");
    let asked = std::fs::read_to_string(dir.0.join("refused-methods")).unwrap();
    assert_eq!(asked.matches("turn/steer").count(), 1, "{asked}");
    assert!(resume(&mut peer, &id).to_string().contains("Lever cannot use steering"));
}

fn offers(peer: &mut UnixStream, thread: &str, name: &str) -> bool {
    call(peer, json!({"op":"commands","thread":thread}))["commands"]
        .as_array()
        .unwrap()
        .iter()
        .any(|command| command["name"] == name)
}

#[test]
fn a_command_codex_refuses_for_its_version_leaves_the_list() {
    let dir = TempDir::new();
    std::fs::write(
        dir.0.join("unsupported"),
        "thread/settings/update\nthread/compact/start\n",
    )
    .unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let (id, _) = answer(&mut peer, None, "hello");
    for (command, name) in [("/plan on", "plan"), ("/fast on", "fast"), ("/compact", "compact")] {
        assert!(offers(&mut peer, &id, name), "{name}");
        assert!(
            answer(&mut peer, Some(&id), command).1.contains("Lever cannot use"),
            "{command}"
        );
        assert!(!offers(&mut peer, &id, name), "{name}");
    }
}

#[test]
fn an_ordinary_thread_never_blames_a_missing_request_on_read_only_checks() {
    let dir = TempDir::new();
    std::fs::write(dir.0.join("unsupported"), "configRequirements/read").unwrap();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    let told = answer(&mut peer, None, "hello").1;
    assert!(told.contains("a request this thread needs"), "{told}");
}

#[test]
fn a_side_answers_though_a_helper_starts_while_its_unused_fork_is_put_away() {
    for helper in [false, true] {
        let dir = TempDir::new();
        let (_lever, mut peer, parent) = side::setup(&dir.0);
        std::fs::write(dir.0.join("unsupported"), "thread/goal/get").unwrap();
        if helper {
            std::fs::write(dir.0.join("helper-during-archive"), "").unwrap();
        }
        let asked = side::ask(&mut peer, &parent, 1, "What is left?");
        let events = turn_events(&mut peer, &asked, 1);
        assert_eq!(events.last().unwrap()["event"], "done", "{helper} {events:?}");
    }
}
