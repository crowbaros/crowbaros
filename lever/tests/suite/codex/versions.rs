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
fn a_newer_codex_works_and_reviews_and_an_older_one_says_what_it_needs() {
    for version in ["0.177.0", "0.250.3", "1.0.0"] {
        let dir = TempDir::new();
        std::fs::write(dir.0.join("version"), version).unwrap();
        let (lever, mut peer, parent) = review_parent(&dir.0);
        let mut watcher = handshake(&lever.person);
        resume(&mut watcher, &parent);
        let receipt = call(&mut peer, review(&parent, "newer", "Check the draft"));
        assert_eq!(receipt["reply"], "review-accepted", "{version} {receipt}");
        assert_eq!(review_ended(&mut watcher, &receipt)["state"], "done", "{version}");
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
    let record = resume(&mut peer, &id).to_string();
    for (named, times) in [("listing skills", 1), ("suggested replies", 1), ("account limits", 1)] {
        let sentence = format!("Lever cannot use {named} with this Codex version.");
        assert_eq!(record.matches(&sentence).count(), times, "{named} {record}");
    }
}

#[test]
fn background_compaction_says_when_codex_no_longer_offers_it() {
    for gone in [false, true] {
        let dir = TempDir::new();
        if gone {
            std::fs::write(dir.0.join("features-gone"), "async_compaction\n").unwrap();
        }
        let mut instance = codex_instance("other", "Other", &dir.0);
        instance["background_compaction"] = json!(true);
        let lever = start_with_instances(&dir.0, vec![instance]);
        let mut peer = handshake(&lever.person);
        call(&mut peer, json!({"op":"check-instances","id":"other"}));
        let sent = call(
            &mut peer,
            json!({"op":"send","cwd":"/tmp","instance":"other","text":"hello"}),
        );
        let id = sent["thread"].as_str().unwrap();
        assert_eq!(text_of(&turn_events(&mut peer, id, 1)), "answered");
        let record = resume(&mut peer, id).to_string();
        assert_eq!(
            record.contains("Lever cannot use background compaction"),
            gone,
            "{record}"
        );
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
        assert_eq!(resume(&mut peer, &child)["fork"]["native"], false, "{missing}");
        let archived = std::fs::read_to_string(dir.0.join("archived")).unwrap_or_default();
        assert_eq!(!archived.is_empty(), missing == "thread/goal/get", "{missing}");
    }
}

#[test]
fn a_reviewer_gets_no_brief_until_its_session_confirms_every_feature_is_off() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = review_parent(&dir.0);
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    for (index, (marker, value, named)) in [
        ("features-stuck-on", "multi_agent", "Feature: multi_agent."),
        ("features-stuck-on", "brand_new", "Feature: brand_new."),
        ("features-stuck-on", "renamed_agents", "Feature: renamed_agents."),
        ("features-gone", "hooks", "Feature: hooks."),
        (
            "unsupported",
            "experimentalFeature/list",
            "the checks a read-only session needs",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let path = dir.0.join(marker);
        std::fs::write(&path, value).unwrap();
        let receipt = call(&mut peer, review(&parent, &format!("try-{index}"), "Withheld brief"));
        assert_eq!(receipt["reply"], "review-accepted", "{value} {receipt}");
        assert_eq!(review_ended(&mut watcher, &receipt)["state"], "failed", "{value}");
        assert!(!dir.0.join("reviews").exists(), "{value}");
        let child = resume(&mut peer, receipt["child"].as_str().unwrap());
        assert!(child.to_string().contains(named), "{value} {child}");
        assert_eq!(answer(&mut peer, None, "go on").1, "answered", "{value}");
        std::fs::remove_file(path).unwrap();
    }
}
