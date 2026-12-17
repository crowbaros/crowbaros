use super::*;

fn setup(dir: &Path) -> (RunningLever, UnixStream, String) {
    std::fs::write(dir.join("with-forks"), "").unwrap();
    let lever = start(dir);
    let mut peer = handshake(&lever.person);
    let (source, n) = send(&mut peer, None, "first");
    assert_eq!(text_of(&turn_events(&mut peer, &source, n)), "answered");
    (lever, peer, source)
}

fn fork(peer: &mut UnixStream, source: &str, key: &str) -> String {
    let reply = call(
        peer,
        json!({"op":"fork-thread","thread":source,"key":key,
        "point":{"turn":1,"message":"reply"}}),
    );
    assert_eq!(reply["reply"], "forked", "{reply}");
    reply["thread"].as_str().unwrap().into()
}

fn history(dir: &Path, thread: &str) -> Vec<Value> {
    serde_json::from_str(&std::fs::read_to_string(dir.join(format!("native-{thread}.json"))).unwrap()).unwrap()
}

#[test]
fn native_fork_proves_the_pinned_prefix_and_resumes_without_a_second_handoff() {
    let dir = TempDir::new();
    let (lever, mut peer, source) = setup(&dir.0);
    let child = fork(&mut peer, &source, "original");
    assert!(!dir.0.join(format!("native-{child}.json")).exists());
    let (_, n) = send(&mut peer, Some(&source), "late correction");
    assert_eq!(text_of(&turn_events(&mut peer, &source, n)), "answered");
    let (_, n) = send(&mut peer, Some(&child), "independent");
    assert_eq!(text_of(&turn_events(&mut peer, &child, n)), "answered");
    let saved = resume(&mut peer, &child);
    assert_eq!(saved["fork"]["native"], true, "{saved}");
    assert_eq!(saved["fork"]["thread"], source);
    let original = history(&dir.0, &source);
    let forked = history(&dir.0, &child);
    assert_eq!(forked.len(), 2);
    assert_eq!(forked[0], original[0]);
    assert_eq!(
        forked[1]["items"][0]["content"],
        json!([{"type":"text","text":"independent"}])
    );
    assert!(!json!(forked).to_string().contains("late correction"));
    drop(peer);
    drop(lever);
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    assert_eq!(fork(&mut peer, &source, "original"), child);
    for id in [&child, &source] {
        let (_, n) = send(&mut peer, Some(id), "continue");
        assert_eq!(text_of(&turn_events(&mut peer, id, n)), "answered");
        let saved = history(&dir.0, id);
        assert_eq!(saved.len(), 3);
        assert_eq!(
            saved[2]["items"][0]["content"],
            json!([{"type":"text","text":"continue"}])
        );
    }
}

#[test]
fn unsupported_or_unproven_prefix_uses_a_separate_session_and_bounded_handoff() {
    let dir = TempDir::new();
    let (_lever, mut peer, source) = setup(&dir.0);
    for marker in [
        "foreign-text",
        "foreign-turn",
        "foreign-folder",
        "foreign-source",
        "unsupported-fork",
    ] {
        let file = dir.0.join(marker);
        std::fs::write(&file, "").unwrap();
        let child = fork(&mut peer, &source, marker);
        let (_, n) = send(&mut peer, Some(&child), "go");
        assert_eq!(text_of(&turn_events(&mut peer, &child, n)), "answered");
        let saved = history(&dir.0, &child);
        assert_eq!(saved.len(), 1);
        let context = saved[0]["items"][0]["content"][0]["text"].as_str().unwrap();
        assert!(context.contains("<thread-history>") && context.contains("first"));
        assert!(!context.contains("unverified"));
        assert_eq!(resume(&mut peer, &child)["fork"]["native"], false);
        std::fs::remove_file(&file).unwrap();
    }
}

#[test]
fn a_malformed_native_fork_never_gets_a_prompt_or_control_over_the_source() {
    let dir = TempDir::new();
    let (_lever, mut peer, source) = setup(&dir.0);
    let (_, n) = send(&mut peer, Some(&source), "outside the boundary");
    assert_eq!(text_of(&turn_events(&mut peer, &source, n)), "answered");
    for marker in ["attached", "alias", "overshoot", "has-goal", "unknown-origin"] {
        let file = dir.0.join(marker);
        std::fs::write(&file, "").unwrap();
        let child = fork(&mut peer, &source, marker);
        let (_, n) = send(&mut peer, Some(&child), "never sent");
        let events = turn_events(&mut peer, &child, n);
        assert!(text_of(&events).is_empty(), "{events:?}");
        let saved = resume(&mut peer, &child);
        assert_eq!(saved["turns"][1]["state"], "failed", "{saved}");
        assert_eq!(history(&dir.0, &child).len(), 1);
        assert_eq!(history(&dir.0, &source).len(), 2);
        std::fs::remove_file(&file).unwrap();
    }
    let (_, n) = send(&mut peer, Some(&source), "still here");
    assert_eq!(text_of(&turn_events(&mut peer, &source, n)), "answered");
}

#[test]
fn a_native_fork_taken_during_a_live_turn_stays_pinned_and_ignores_a_later_stop_on_the_source() {
    let dir = TempDir::new();
    let (lever, mut source_peer, source) = setup(&dir.0);
    let mut child_peer = handshake(&lever.person);
    let waiting = |peer: &mut UnixStream, thread: &str| {
        send(peer, Some(thread), "wait");
        let event = read_until(peer, |v| v["event"] == "text" || v["event"] == "failed");
        assert_eq!(event["text"], "waiting", "{event}");
    };
    let finish = |peer: &mut UnixStream, thread: &str| {
        let response = call(peer, json!({"op":"send","thread":thread,"text":"go"}));
        assert_eq!(response["reply"], "steered", "{response}");
        assert_eq!(read_until(peer, |v| v["event"] == "done")["thread"], thread);
    };
    waiting(&mut source_peer, &source);
    let request = json!({"op":"fork-thread","thread":source,"key":"live"});
    let receipt = call(&mut child_peer, request.clone());
    assert_eq!(
        receipt["origin"]["point"],
        json!({"turn":1,"message":"reply"}),
        "{receipt}"
    );
    let child = receipt["thread"].as_str().unwrap();
    finish(&mut source_peer, &source);
    assert_eq!(call(&mut child_peer, request), receipt);
    waiting(&mut child_peer, child);
    assert_eq!(resume(&mut child_peer, child)["fork"]["native"], true);
    assert_eq!(history(&dir.0, child), history(&dir.0, &source)[..1]);
    waiting(&mut source_peer, &source);
    call(&mut source_peer, json!({"op":"stop","thread":source}));
    assert_eq!(
        read_until(&mut source_peer, |v| v["event"] == "stopped")["thread"],
        source
    );
    finish(&mut child_peer, child);
    let saved = resume(&mut child_peer, child);
    assert_eq!(saved["turns"].as_array().unwrap().len(), 2);
    assert_eq!(saved["turns"][1]["state"], "done");
    assert_eq!(resume(&mut source_peer, &source)["turns"][2]["state"], "stopped");
}
