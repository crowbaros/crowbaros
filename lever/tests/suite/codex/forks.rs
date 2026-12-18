use super::*;

const FORK_ARCHIVE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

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

fn read_lines(dir: &Path, name: &str) -> Vec<String> {
    std::fs::read_to_string(dir.join(name))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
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
    assert!(read_lines(&dir.0, "archive-attempted").is_empty());
    assert!(read_lines(&dir.0, "archived").is_empty());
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
        assert!(read_lines(&dir.0, "archive-attempted").is_empty(), "{marker}");
        assert!(read_lines(&dir.0, "archived").is_empty(), "{marker}");
        std::fs::remove_file(&file).unwrap();
    }
}

#[test]
fn a_malformed_native_fork_never_gets_a_prompt_or_control_over_the_source() {
    let dir = TempDir::new();
    let (_lever, mut peer, source) = setup(&dir.0);
    peer.set_read_timeout(Some(std::time::Duration::from_secs(8))).unwrap();
    let (_, n) = send(&mut peer, Some(&source), "outside the boundary");
    assert_eq!(text_of(&turn_events(&mut peer, &source, n)), "answered");
    let mut expected_archived = Vec::new();
    for (marker, should_archive, needs_mode_choice) in [
        ("attached", true, false),
        ("alias", false, false),
        ("alias-upper", false, false),
        ("wrong-origin", false, false),
        ("missing-origin", false, false),
        ("null-origin", false, false),
        ("non-object-fork", false, false),
        ("overshoot", true, false),
        ("bad-fork-turn", true, false),
        ("has-goal", true, false),
        ("goal-error", true, false),
        ("unknown-origin", true, false),
        ("different-session", true, false),
        ("subagent-source", true, false),
        ("other-folder", true, false),
        ("writable", true, true),
        ("extra-root", true, true),
        ("other-reviewer", true, true),
    ] {
        let file = dir.0.join(marker);
        std::fs::write(&file, "").unwrap();
        let child = fork(&mut peer, &source, marker);
        let (_, n) = send(&mut peer, Some(&child), "never sent");
        let events = turn_events(&mut peer, &child, n);
        assert!(text_of(&events).is_empty(), "{marker} {events:?}");
        let saved = resume(&mut peer, &child);
        assert_eq!(saved["turns"][1]["state"], "failed", "{marker} {saved}");
        assert_eq!(history(&dir.0, &child).len(), 1, "{marker}");
        assert_eq!(history(&dir.0, &source).len(), 2, "{marker}");
        if should_archive {
            expected_archived.push(format!("native-{child}"));
        }
        assert_eq!(read_lines(&dir.0, "archived"), expected_archived, "{marker}");
        assert_eq!(read_lines(&dir.0, "archive-attempted"), expected_archived, "{marker}");
        std::fs::remove_file(&file).unwrap();
        if should_archive {
            let reply = if needs_mode_choice {
                call(
                    &mut peer,
                    json!({"op":"send","thread":child,"cwd":"/tmp","instance":"fixture",
                           "mode":"read-only","text":"fallback"}),
                )
            } else {
                call(
                    &mut peer,
                    json!({"op":"send","thread":child,"cwd":"/tmp","instance":"fixture","text":"fallback"}),
                )
            };
            assert_eq!(reply["reply"], "sent", "{marker} {reply}");
            let retry_turn = reply["turn"].as_u64().unwrap();
            assert_eq!(
                text_of(&turn_events(&mut peer, &child, retry_turn)),
                "answered",
                "{marker}"
            );
            let handoff: Vec<Value> = serde_json::from_str(
                &std::fs::read_to_string(dir.0.join(format!("native-{child}-handoff.json"))).unwrap(),
            )
            .unwrap();
            assert_eq!(handoff.len(), 1, "{marker}");
            let context = handoff[0]["items"][0]["content"][0]["text"].as_str().unwrap();
            assert!(
                context.contains("<thread-history>") && context.contains("first"),
                "{marker}"
            );
            assert_eq!(resume(&mut peer, &child)["fork"]["native"], false, "{marker}");
        }
    }
    assert!(!read_lines(&dir.0, "archived").contains(&format!("native-{source}")));
    for marker in ["missing-origin", "null-origin"] {
        std::fs::write(dir.0.join(marker), "").unwrap();
        std::fs::write(dir.0.join("sibling-id"), format!("external-unrelated-{marker}")).unwrap();
        let child = fork(&mut peer, &source, &format!("external-{marker}"));
        let (_, n) = send(&mut peer, Some(&child), "never sent");
        let events = turn_events(&mut peer, &child, n);
        assert!(text_of(&events).is_empty(), "{marker} {events:?}");
        assert_eq!(resume(&mut peer, &child)["turns"][1]["state"], "failed", "{marker}");
        assert_eq!(read_lines(&dir.0, "archived"), expected_archived, "{marker}");
        assert_eq!(read_lines(&dir.0, "archive-attempted"), expected_archived, "{marker}");
        std::fs::remove_file(dir.0.join(marker)).unwrap();
        std::fs::remove_file(dir.0.join("sibling-id")).unwrap();
    }
    let (_, n) = send(&mut peer, Some(&source), "still here");
    assert_eq!(text_of(&turn_events(&mut peer, &source, n)), "answered");
}

#[test]
fn failed_fork_archive_errors_exits_and_timeouts_keep_the_original_error_and_fall_back() {
    for failure in ["archive-error", "archive-exit", "archive-hang"] {
        let dir = TempDir::new();
        let (_lever, mut peer, source) = setup(&dir.0);
        peer.set_read_timeout(Some(std::time::Duration::from_secs(8))).unwrap();
        std::fs::write(dir.0.join("has-goal"), "").unwrap();
        std::fs::write(dir.0.join(failure), "").unwrap();
        let child = fork(&mut peer, &source, failure);
        let (_, n) = send(&mut peer, Some(&child), "never sent");
        let events = turn_events(&mut peer, &child, n);
        let last = events.last().unwrap();
        assert_eq!(last["event"], "failed", "{failure} {events:?}");
        assert!(
            last["message"].as_str().unwrap_or_default().contains("without a goal"),
            "{failure} {last}"
        );
        let attempted = read_lines(&dir.0, "archive-attempted");
        assert!(
            !attempted.is_empty() && attempted.iter().all(|id| id == &format!("native-{child}")),
            "{failure} {attempted:?}"
        );
        std::fs::remove_file(dir.0.join("has-goal")).unwrap();
        std::fs::remove_file(dir.0.join(failure)).unwrap();
        let (_, retry) = send(&mut peer, Some(&child), "fallback");
        assert_eq!(text_of(&turn_events(&mut peer, &child, retry)), "answered", "{failure}");
        crate::common::wait_until("failed fork orphan archived after recovery", || {
            read_lines(&dir.0, "archived") == vec![format!("native-{child}")]
        });
        let handoff: Vec<Value> =
            serde_json::from_str(&std::fs::read_to_string(dir.0.join(format!("native-{child}-handoff.json"))).unwrap())
                .unwrap();
        assert_eq!(handoff.len(), 1, "{failure}");
        assert!(
            handoff[0]["items"][0]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("<thread-history>"),
            "{failure}"
        );
    }
}

#[test]
fn an_owned_sibling_session_returned_by_thread_fork_is_rejected_and_never_archived() {
    let dir = TempDir::new();
    let (_lever, mut peer, source) = setup(&dir.0);
    let sibling = fork(&mut peer, &source, "sibling");
    let (_, n) = send(&mut peer, Some(&sibling), "sibling turn");
    assert_eq!(text_of(&turn_events(&mut peer, &sibling, n)), "answered");
    let sibling_sid = format!("native-{sibling}");

    for (key, returned_id) in [("exact", sibling_sid.clone()), ("upper", sibling_sid.to_uppercase())] {
        std::fs::write(dir.0.join("sibling-id"), &returned_id).unwrap();
        let child = fork(&mut peer, &source, key);
        let (_, n) = send(&mut peer, Some(&child), "never sent");
        let events = turn_events(&mut peer, &child, n);
        assert!(text_of(&events).is_empty(), "{key} {events:?}");
        assert_eq!(resume(&mut peer, &child)["turns"][1]["state"], "failed", "{key}");
        assert!(read_lines(&dir.0, "archive-attempted").is_empty(), "{key}");
        assert!(read_lines(&dir.0, "archived").is_empty(), "{key}");
        std::fs::remove_file(dir.0.join("sibling-id")).unwrap();
    }

    let (_, n) = send(&mut peer, Some(&sibling), "still alive");
    assert_eq!(text_of(&turn_events(&mut peer, &sibling, n)), "answered");
}

#[test]
fn concurrent_fork_cannot_archive_a_sibling_session_established_while_fork_is_in_flight() {
    for (case, uppercase) in [("exact", false), ("upper", true)] {
        let dir = TempDir::new();
        let (lever, mut peer_a, source) = setup(&dir.0);
        let mut peer_b = handshake(&lever.person);
        peer_a
            .set_read_timeout(Some(std::time::Duration::from_secs(8)))
            .unwrap();
        peer_b
            .set_read_timeout(Some(std::time::Duration::from_secs(8)))
            .unwrap();

        let fork_a = fork(&mut peer_a, &source, "fork-a");
        let fork_b = fork(&mut peer_b, &source, "fork-b");

        let hold_a = dir.0.join(format!("hold-fork-{fork_a}"));
        std::fs::write(&hold_a, "").unwrap();
        let (_, turn_a) = send(&mut peer_a, Some(&fork_a), "never sent");
        crate::common::wait_until("fork A held in thread/fork", || {
            dir.0.join(format!("fork-held-{fork_a}")).exists()
        });

        let (_, turn_b) = send(&mut peer_b, Some(&fork_b), "establish sibling");
        assert_eq!(
            text_of(&turn_events(&mut peer_b, &fork_b, turn_b)),
            "answered",
            "{case}"
        );
        let sibling_sid = format!("native-{fork_b}");
        let returned_id = if uppercase {
            sibling_sid.to_uppercase()
        } else {
            sibling_sid.clone()
        };

        std::fs::write(dir.0.join("sibling-id"), &returned_id).unwrap();
        std::fs::write(dir.0.join("bad-fork-turn"), "").unwrap();
        std::fs::remove_file(&hold_a).unwrap();

        let events_a = turn_events(&mut peer_a, &fork_a, turn_a);
        assert!(text_of(&events_a).is_empty(), "{case} {events_a:?}");
        assert_eq!(resume(&mut peer_a, &fork_a)["turns"][1]["state"], "failed", "{case}");
        assert!(read_lines(&dir.0, "archive-attempted").is_empty(), "{case}");
        assert!(read_lines(&dir.0, "archived").is_empty(), "{case}");

        std::fs::remove_file(dir.0.join("sibling-id")).unwrap();
        std::fs::remove_file(dir.0.join("bad-fork-turn")).unwrap();

        let (_, next_b) = send(&mut peer_b, Some(&fork_b), "still alive");
        assert_eq!(
            text_of(&turn_events(&mut peer_b, &fork_b, next_b)),
            "answered",
            "{case}"
        );
    }
}

#[test]
fn concurrent_fork_defers_archival_until_competing_fork_reply_resolves() {
    for (case, collide, uppercase) in [
        ("collision-exact", true, false),
        ("collision-upper", true, true),
        ("independent-orphan", false, false),
    ] {
        let dir = TempDir::new();
        std::fs::write(dir.0.join("record-fork-replies"), "").unwrap();
        let (lever, mut peer_a, source) = setup(&dir.0);
        let mut peer_b = handshake(&lever.person);
        peer_a
            .set_read_timeout(Some(std::time::Duration::from_secs(8)))
            .unwrap();
        peer_b
            .set_read_timeout(Some(std::time::Duration::from_secs(8)))
            .unwrap();

        let fork_a = fork(&mut peer_a, &source, "fork-a");
        let fork_b = fork(&mut peer_b, &source, "fork-b");

        let hold_b = dir.0.join(format!("hold-fork-{fork_b}"));
        std::fs::write(&hold_b, "").unwrap();
        let (_, turn_b) = send(&mut peer_b, Some(&fork_b), "sibling turn");
        crate::common::wait_until("fork B saved and held before reply", || {
            dir.0.join(format!("fork-held-{fork_b}")).exists() && dir.0.join(format!("native-{fork_b}.json")).exists()
        });

        let sibling_sid = format!("native-{fork_b}");
        if collide {
            let returned_id = if uppercase {
                sibling_sid.to_uppercase()
            } else {
                sibling_sid.clone()
            };
            std::fs::write(dir.0.join("sibling-id"), &returned_id).unwrap();
        }
        std::fs::write(dir.0.join("bad-fork-turn"), "").unwrap();

        let (_, turn_a) = send(&mut peer_a, Some(&fork_a), "never sent");
        crate::common::wait_until("fork A replied while B still unresolved", || {
            dir.0.join(format!("fork-replied-{fork_a}")).exists()
        });
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(read_lines(&dir.0, "archive-attempted").is_empty(), "{case}");
        assert!(read_lines(&dir.0, "archived").is_empty(), "{case}");

        if collide {
            std::fs::remove_file(dir.0.join("sibling-id")).unwrap();
        }
        std::fs::remove_file(dir.0.join("bad-fork-turn")).unwrap();
        std::fs::remove_file(&hold_b).unwrap();

        let events_b = turn_events(&mut peer_b, &fork_b, turn_b);
        assert_eq!(text_of(&events_b), "answered", "{case} {events_b:?}");

        let events_a = turn_events(&mut peer_a, &fork_a, turn_a);
        assert!(text_of(&events_a).is_empty(), "{case} {events_a:?}");
        assert_eq!(resume(&mut peer_a, &fork_a)["turns"][1]["state"], "failed", "{case}");

        if collide {
            assert!(read_lines(&dir.0, "archive-attempted").is_empty(), "{case}");
            assert!(read_lines(&dir.0, "archived").is_empty(), "{case}");
        } else {
            assert_eq!(
                read_lines(&dir.0, "archive-attempted"),
                vec![format!("native-{fork_a}")],
                "{case}"
            );
            assert_eq!(
                read_lines(&dir.0, "archived"),
                vec![format!("native-{fork_a}")],
                "{case}"
            );
        }

        let (_, next_b) = send(&mut peer_b, Some(&fork_b), "still alive");
        assert_eq!(
            text_of(&turn_events(&mut peer_b, &fork_b, next_b)),
            "answered",
            "{case}"
        );
    }
}

#[test]
fn concurrent_fork_defers_archival_until_competing_thread_start_reply_resolves() {
    for (case, uppercase) in [("exact", false), ("upper", true)] {
        let dir = TempDir::new();
        std::fs::write(dir.0.join("record-fork-replies"), "").unwrap();
        let (lever, mut peer_a, source) = setup(&dir.0);
        let mut peer_b = handshake(&lever.person);
        peer_a
            .set_read_timeout(Some(std::time::Duration::from_secs(8)))
            .unwrap();
        peer_b
            .set_read_timeout(Some(std::time::Duration::from_secs(8)))
            .unwrap();

        let hold_start = dir.0.join("hold-start");
        std::fs::write(&hold_start, "").unwrap();
        let (fresh_b, turn_b) = send(&mut peer_b, None, "fresh sibling");
        crate::common::wait_until("fresh thread B held in thread/start", || {
            dir.0.join(format!("start-held-{fresh_b}")).exists()
        });

        let sibling_sid = format!("native-{fresh_b}");
        let returned_id = if uppercase {
            sibling_sid.to_uppercase()
        } else {
            sibling_sid.clone()
        };
        std::fs::write(dir.0.join("sibling-id"), &returned_id).unwrap();
        std::fs::write(dir.0.join("bad-fork-turn"), "").unwrap();

        let fork_a = fork(&mut peer_a, &source, "fork-a");
        let (_, turn_a) = send(&mut peer_a, Some(&fork_a), "never sent");
        crate::common::wait_until("fork A replied while B thread/start still unresolved", || {
            dir.0.join(format!("fork-replied-{fork_a}")).exists()
        });
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(read_lines(&dir.0, "archive-attempted").is_empty(), "{case}");
        assert!(read_lines(&dir.0, "archived").is_empty(), "{case}");

        std::fs::remove_file(dir.0.join("sibling-id")).unwrap();
        std::fs::remove_file(dir.0.join("bad-fork-turn")).unwrap();
        std::fs::remove_file(&hold_start).unwrap();

        let events_b = turn_events(&mut peer_b, &fresh_b, turn_b);
        assert_eq!(text_of(&events_b), "answered", "{case} {events_b:?}");

        let events_a = turn_events(&mut peer_a, &fork_a, turn_a);
        assert!(text_of(&events_a).is_empty(), "{case} {events_a:?}");
        assert_eq!(resume(&mut peer_a, &fork_a)["turns"][1]["state"], "failed", "{case}");
        assert!(read_lines(&dir.0, "archive-attempted").is_empty(), "{case}");
        assert!(read_lines(&dir.0, "archived").is_empty(), "{case}");

        let (_, next_b) = send(&mut peer_b, Some(&fresh_b), "still alive");
        assert_eq!(
            text_of(&turn_events(&mut peer_b, &fresh_b, next_b)),
            "answered",
            "{case}"
        );
    }
}

#[test]
fn deferred_fork_discard_fails_promptly_without_exiting_and_archives_after_slow_peer_resolves() {
    for (case, collide, uppercase) in [
        ("independent-orphan", false, false),
        ("collision-exact", true, false),
        ("collision-upper", true, true),
    ] {
        let dir = TempDir::new();
        std::fs::write(dir.0.join("record-fork-replies"), "").unwrap();
        std::fs::write(dir.0.join("record-pids"), "").unwrap();
        let (lever, mut peer_a, source) = setup(&dir.0);
        let mut peer_b = handshake(&lever.person);
        peer_a
            .set_read_timeout(Some(std::time::Duration::from_secs(8)))
            .unwrap();
        peer_b
            .set_read_timeout(Some(std::time::Duration::from_secs(8)))
            .unwrap();

        let fork_a = fork(&mut peer_a, &source, "fork-a");
        let fork_b = fork(&mut peer_b, &source, "fork-b");

        let hold_b = dir.0.join(format!("hold-fork-{fork_b}"));
        std::fs::write(&hold_b, "").unwrap();
        let (_, turn_b) = send(&mut peer_b, Some(&fork_b), "slow sibling");
        crate::common::wait_until("fork B saved and held before reply", || {
            dir.0.join(format!("fork-held-{fork_b}")).exists() && dir.0.join(format!("native-{fork_b}.json")).exists()
        });

        let sibling_sid = format!("native-{fork_b}");
        if collide {
            let returned_id = if uppercase {
                sibling_sid.to_uppercase()
            } else {
                sibling_sid.clone()
            };
            std::fs::write(dir.0.join("sibling-id"), &returned_id).unwrap();
        }
        std::fs::write(dir.0.join("bad-fork-turn"), "").unwrap();

        let (_, turn_a) = send(&mut peer_a, Some(&fork_a), "never sent");
        crate::common::wait_until("fork A replied while B still unresolved", || {
            dir.0.join(format!("fork-replied-{fork_a}")).exists()
        });

        let events_a = turn_events(&mut peer_a, &fork_a, turn_a);
        assert!(text_of(&events_a).is_empty(), "{case} {events_a:?}");
        let last_a = events_a.last().unwrap();
        assert_eq!(last_a["event"], "failed", "{case} {events_a:?}");
        assert!(
            last_a["message"]
                .as_str()
                .unwrap_or_default()
                .contains("independent fork"),
            "{case} {last_a}"
        );
        let saved_a = resume(&mut peer_a, &fork_a);
        assert_eq!(saved_a["turns"][1]["state"], "failed", "{case} {saved_a}");
        assert!(
            !json!(events_a).to_string().contains("did not finish archiving")
                && !saved_a.to_string().contains("did not finish archiving"),
            "{case} {events_a:?} {saved_a}"
        );
        assert!(read_lines(&dir.0, "archive-attempted").is_empty(), "{case}");
        assert!(read_lines(&dir.0, "archived").is_empty(), "{case}");
        let pids_before = read_lines(&dir.0, &format!("pids-{fork_a}"));
        assert_eq!(pids_before.len(), 1, "{case} {pids_before:?}");

        if collide {
            std::fs::remove_file(dir.0.join("sibling-id")).unwrap();
        }
        std::fs::remove_file(dir.0.join("bad-fork-turn")).unwrap();
        std::fs::remove_file(&hold_b).unwrap();

        let events_b = turn_events(&mut peer_b, &fork_b, turn_b);
        assert_eq!(text_of(&events_b), "answered", "{case} {events_b:?}");

        if collide {
            let (_, retry_a) = send(&mut peer_a, Some(&fork_a), "fallback");
            assert_eq!(
                text_of(&turn_events(&mut peer_a, &fork_a, retry_a)),
                "answered",
                "{case}"
            );
            assert!(read_lines(&dir.0, "archive-attempted").is_empty(), "{case}");
            assert!(read_lines(&dir.0, "archived").is_empty(), "{case}");
        } else {
            crate::common::wait_until("deferred orphan archived after slow peer resolves", || {
                read_lines(&dir.0, "archived") == vec![format!("native-{fork_a}")]
            });
            assert_eq!(
                read_lines(&dir.0, "archive-attempted"),
                vec![format!("native-{fork_a}")],
                "{case}"
            );
            let (_, retry_a) = send(&mut peer_a, Some(&fork_a), "fallback");
            assert_eq!(
                text_of(&turn_events(&mut peer_a, &fork_a, retry_a)),
                "answered",
                "{case}"
            );
        }
        assert_eq!(
            read_lines(&dir.0, &format!("pids-{fork_a}")),
            pids_before,
            "{case} harness exited or restarted"
        );

        let (_, next_b) = send(&mut peer_b, Some(&fork_b), "still alive");
        assert_eq!(
            text_of(&turn_events(&mut peer_b, &fork_b, next_b)),
            "answered",
            "{case}"
        );
    }
}

#[test]
fn immediate_retry_before_slow_peer_resolves_preserves_deferred_orphan_archive() {
    for (case, collide, uppercase) in [
        ("independent-orphan", false, false),
        ("collision-exact", true, false),
        ("collision-upper", true, true),
    ] {
        let dir = TempDir::new();
        std::fs::write(dir.0.join("record-fork-replies"), "").unwrap();
        std::fs::write(dir.0.join("distinct-start-id"), "").unwrap();
        let (lever, mut peer_a, source) = setup(&dir.0);
        let mut peer_b = handshake(&lever.person);
        peer_a
            .set_read_timeout(Some(std::time::Duration::from_secs(8)))
            .unwrap();
        peer_b
            .set_read_timeout(Some(std::time::Duration::from_secs(8)))
            .unwrap();

        let fork_a = fork(&mut peer_a, &source, "fork-a");
        let fork_b = fork(&mut peer_b, &source, "fork-b");

        let hold_b = dir.0.join(format!("hold-fork-{fork_b}"));
        std::fs::write(&hold_b, "").unwrap();
        let (_, turn_b) = send(&mut peer_b, Some(&fork_b), "slow sibling");
        crate::common::wait_until("fork B saved and held before reply", || {
            dir.0.join(format!("fork-held-{fork_b}")).exists() && dir.0.join(format!("native-{fork_b}.json")).exists()
        });

        let sibling_sid = format!("native-{fork_b}");
        if collide {
            let returned_id = if uppercase {
                sibling_sid.to_uppercase()
            } else {
                sibling_sid.clone()
            };
            std::fs::write(dir.0.join("sibling-id"), &returned_id).unwrap();
        }
        std::fs::write(dir.0.join("bad-fork-turn"), "").unwrap();

        let (_, turn_a) = send(&mut peer_a, Some(&fork_a), "never sent");
        crate::common::wait_until("fork A replied while B still unresolved", || {
            dir.0.join(format!("fork-replied-{fork_a}")).exists()
        });

        let events_a = turn_events(&mut peer_a, &fork_a, turn_a);
        assert!(text_of(&events_a).is_empty(), "{case} {events_a:?}");
        assert_eq!(events_a.last().unwrap()["event"], "failed", "{case} {events_a:?}");
        assert!(read_lines(&dir.0, "archive-attempted").is_empty(), "{case}");
        assert!(read_lines(&dir.0, "archived").is_empty(), "{case}");

        if collide {
            std::fs::remove_file(dir.0.join("sibling-id")).unwrap();
        }
        std::fs::remove_file(dir.0.join("bad-fork-turn")).unwrap();

        let (_, retry_a) = send(&mut peer_a, Some(&fork_a), "fallback");
        assert_eq!(
            text_of(&turn_events(&mut peer_a, &fork_a, retry_a)),
            "answered",
            "{case}"
        );
        assert!(read_lines(&dir.0, "archive-attempted").is_empty(), "{case}");
        assert!(read_lines(&dir.0, "archived").is_empty(), "{case}");

        std::fs::remove_file(&hold_b).unwrap();
        let events_b = turn_events(&mut peer_b, &fork_b, turn_b);
        assert_eq!(text_of(&events_b), "answered", "{case} {events_b:?}");

        if collide {
            let (_, next_b) = send(&mut peer_b, Some(&fork_b), "still alive");
            assert_eq!(
                text_of(&turn_events(&mut peer_b, &fork_b, next_b)),
                "answered",
                "{case}"
            );
            assert!(read_lines(&dir.0, "archive-attempted").is_empty(), "{case}");
            assert!(read_lines(&dir.0, "archived").is_empty(), "{case}");
        } else {
            crate::common::wait_until("parked orphan archived after slow peer resolves", || {
                read_lines(&dir.0, "archived") == vec![format!("native-{fork_a}")]
            });
            assert_eq!(
                read_lines(&dir.0, "archive-attempted"),
                vec![format!("native-{fork_a}")],
                "{case}"
            );
            let (_, next_b) = send(&mut peer_b, Some(&fork_b), "still alive");
            assert_eq!(
                text_of(&turn_events(&mut peer_b, &fork_b, next_b)),
                "answered",
                "{case}"
            );
        }
    }
}

#[test]
fn delayed_approval_and_hanging_archive_share_one_discard_deadline() {
    let dir = TempDir::new();
    std::fs::write(dir.0.join("record-fork-replies"), "").unwrap();
    std::fs::write(dir.0.join("archive-hang"), "").unwrap();
    let (lever, mut peer_a, source) = setup(&dir.0);
    let mut peer_b = handshake(&lever.person);
    peer_a
        .set_read_timeout(Some(std::time::Duration::from_secs(8)))
        .unwrap();
    peer_b
        .set_read_timeout(Some(std::time::Duration::from_secs(8)))
        .unwrap();

    let fork_a = fork(&mut peer_a, &source, "fork-a");
    let fork_b = fork(&mut peer_b, &source, "fork-b");

    let hold_b = dir.0.join(format!("hold-fork-{fork_b}"));
    std::fs::write(&hold_b, "").unwrap();
    let (_, turn_b) = send(&mut peer_b, Some(&fork_b), "sibling turn");
    crate::common::wait_until("fork B held before reply", || {
        dir.0.join(format!("fork-held-{fork_b}")).exists()
    });

    std::fs::write(dir.0.join("bad-fork-turn"), "").unwrap();
    let (_, turn_a) = send(&mut peer_a, Some(&fork_a), "never sent");
    crate::common::wait_until("fork A replied while B still unresolved", || {
        dir.0.join(format!("fork-replied-{fork_a}")).exists()
    });
    let started = std::time::Instant::now();

    std::thread::sleep(std::time::Duration::from_millis(1100));
    std::fs::remove_file(dir.0.join("bad-fork-turn")).unwrap();
    std::fs::remove_file(&hold_b).unwrap();

    let events_a = turn_events(&mut peer_a, &fork_a, turn_a);
    let elapsed = started.elapsed();
    let last_a = events_a.last().unwrap();
    assert_eq!(last_a["event"], "failed", "{events_a:?}");
    assert!(
        last_a["message"]
            .as_str()
            .unwrap_or_default()
            .contains("independent fork"),
        "{last_a}"
    );
    assert!(
        elapsed < std::time::Duration::from_millis(3500),
        "discard deadline reset across approval and archiving: elapsed={elapsed:?}"
    );
    let attempted = read_lines(&dir.0, "archive-attempted");
    assert!(
        !attempted.is_empty() && attempted.iter().all(|id| id == &format!("native-{fork_a}")),
        "{attempted:?}"
    );
    assert!(read_lines(&dir.0, "archived").is_empty());

    let events_b = turn_events(&mut peer_b, &fork_b, turn_b);
    assert_eq!(text_of(&events_b), "answered", "{events_b:?}");
}

#[test]
fn malformed_fork_on_another_instance_sharing_codex_home_never_archives_first_instances_session() {
    let dir = TempDir::new();
    std::fs::write(dir.0.join("with-forks"), "").unwrap();
    let lever = start_with_instances(&dir.0, vec![codex_instance("second", "Second", &dir.0)]);
    let mut peer_a = handshake(&lever.person);
    let mut peer_b = handshake(&lever.person);
    peer_a
        .set_read_timeout(Some(std::time::Duration::from_secs(8)))
        .unwrap();
    peer_b
        .set_read_timeout(Some(std::time::Duration::from_secs(8)))
        .unwrap();

    let (owned_on_one, n) = send(&mut peer_a, None, "first on fixture");
    assert_eq!(text_of(&turn_events(&mut peer_a, &owned_on_one, n)), "answered");

    let sent_two = call(
        &mut peer_b,
        json!({"op":"send","cwd":"/tmp","instance":"second","text":"first on second"}),
    );
    assert_eq!(sent_two["reply"], "sent", "{sent_two}");
    let source_on_two = sent_two["thread"].as_str().unwrap().to_string();
    assert_eq!(
        text_of(&turn_events(
            &mut peer_b,
            &source_on_two,
            sent_two["turn"].as_u64().unwrap()
        )),
        "answered"
    );

    let owned_sid = format!("native-{owned_on_one}");
    for (case, returned_id) in [("exact", owned_sid.clone()), ("upper", owned_sid.to_uppercase())] {
        std::fs::write(dir.0.join("sibling-id"), &returned_id).unwrap();
        std::fs::write(dir.0.join("bad-fork-turn"), "").unwrap();
        let child = fork(&mut peer_b, &source_on_two, case);
        let reply = call(
            &mut peer_b,
            json!({"op":"send","thread":child,"cwd":"/tmp","instance":"second","text":"never sent"}),
        );
        assert_eq!(reply["reply"], "sent", "{case} {reply}");
        let events = turn_events(&mut peer_b, &child, reply["turn"].as_u64().unwrap());
        assert!(text_of(&events).is_empty(), "{case} {events:?}");
        assert_eq!(resume(&mut peer_b, &child)["turns"][1]["state"], "failed", "{case}");
        assert!(read_lines(&dir.0, "archive-attempted").is_empty(), "{case}");
        assert!(read_lines(&dir.0, "archived").is_empty(), "{case}");
        std::fs::remove_file(dir.0.join("sibling-id")).unwrap();
        std::fs::remove_file(dir.0.join("bad-fork-turn")).unwrap();
    }

    let child_live = fork(&mut peer_b, &source_on_two, "live-cross-instance");
    let hold_two = dir.0.join(format!("hold-fork-{child_live}"));
    std::fs::write(&hold_two, "").unwrap();
    let reply = call(
        &mut peer_b,
        json!({"op":"send","thread":child_live,"cwd":"/tmp","instance":"second","text":"never sent"}),
    );
    assert_eq!(reply["reply"], "sent", "{reply}");
    let live_turn = reply["turn"].as_u64().unwrap();
    crate::common::wait_until("second instance fork held", || {
        dir.0.join(format!("fork-held-{child_live}")).exists()
    });

    let (live_on_one, n) = send(&mut peer_a, None, "concurrent on fixture");
    assert_eq!(text_of(&turn_events(&mut peer_a, &live_on_one, n)), "answered");

    std::fs::write(dir.0.join("sibling-id"), format!("native-{live_on_one}")).unwrap();
    std::fs::write(dir.0.join("bad-fork-turn"), "").unwrap();
    std::fs::remove_file(&hold_two).unwrap();

    let events = turn_events(&mut peer_b, &child_live, live_turn);
    assert!(text_of(&events).is_empty(), "{events:?}");
    assert_eq!(resume(&mut peer_b, &child_live)["turns"][1]["state"], "failed");
    assert!(read_lines(&dir.0, "archive-attempted").is_empty());
    assert!(read_lines(&dir.0, "archived").is_empty());
    std::fs::remove_file(dir.0.join("sibling-id")).unwrap();
    std::fs::remove_file(dir.0.join("bad-fork-turn")).unwrap();

    for id in [&owned_on_one, &live_on_one] {
        let (_, n) = send(&mut peer_a, Some(id), "still alive");
        assert_eq!(text_of(&turn_events(&mut peer_a, id, n)), "answered");
    }
}

#[test]
fn closed_stdin_during_fork_archive_preserves_original_verification_error() {
    let dir = TempDir::new();
    let (_lever, mut peer, source) = setup(&dir.0);
    peer.set_read_timeout(Some(std::time::Duration::from_secs(8))).unwrap();
    std::fs::write(dir.0.join("has-goal"), "").unwrap();
    std::fs::write(dir.0.join("archive-close-stdin"), "").unwrap();
    let child = fork(&mut peer, &source, "close-stdin");
    let (_, n) = send(&mut peer, Some(&child), "never sent");
    let events = turn_events(&mut peer, &child, n);
    let last = events.last().unwrap();
    assert_eq!(last["event"], "failed", "{events:?}");
    assert!(
        events.iter().any(|event| event["text"]
            .as_str()
            .unwrap_or_default()
            .contains("ended before confirming")),
        "{events:?}"
    );
    assert!(
        last["message"].as_str().unwrap_or_default().contains("without a goal"),
        "{last}"
    );
    crate::common::wait_until("closed-stdin orphan archived by idle matching-store harness", || {
        read_lines(&dir.0, "archived") == vec![format!("native-{child}")]
    });
    assert_eq!(read_lines(&dir.0, "archive-attempted"), vec![format!("native-{child}")]);
    std::fs::remove_file(dir.0.join("has-goal")).unwrap();
    std::fs::remove_file(dir.0.join("archive-close-stdin")).unwrap();
    let (_, retry) = send(&mut peer, Some(&child), "fallback");
    assert_eq!(text_of(&turn_events(&mut peer, &child, retry)), "answered");
    assert_eq!(resume(&mut peer, &child)["fork"]["native"], false);
    let handoff: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(dir.0.join(format!("native-{child}-handoff.json"))).unwrap())
            .unwrap();
    assert_eq!(handoff.len(), 1);
    assert!(
        handoff[0]["items"][0]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("<thread-history>")
    );
}

#[test]
fn stop_for_access_with_archive_hang_still_fails_and_falls_back() {
    let dir = TempDir::new();
    let (_lever, mut peer, source) = setup(&dir.0);
    peer.set_read_timeout(Some(std::time::Duration::from_secs(8))).unwrap();
    std::fs::write(dir.0.join("writable"), "").unwrap();
    std::fs::write(dir.0.join("archive-hang"), "").unwrap();
    let child = fork(&mut peer, &source, "writable-hang");
    let (_, n) = send(&mut peer, Some(&child), "never sent");
    let events = turn_events(&mut peer, &child, n);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    let attempted = read_lines(&dir.0, "archive-attempted");
    assert!(
        !attempted.is_empty() && attempted.iter().all(|id| id == &format!("native-{child}")),
        "{attempted:?}"
    );
    assert!(read_lines(&dir.0, "archived").is_empty());
    std::fs::remove_file(dir.0.join("writable")).unwrap();
    std::fs::remove_file(dir.0.join("archive-hang")).unwrap();
    let reply = call(
        &mut peer,
        json!({"op":"send","thread":child,"cwd":"/tmp","instance":"fixture","mode":"read-only","text":"fallback"}),
    );
    assert_eq!(reply["reply"], "sent", "{reply}");
    let retry_turn = reply["turn"].as_u64().unwrap();
    assert_eq!(text_of(&turn_events(&mut peer, &child, retry_turn)), "answered");
    crate::common::wait_until("timed-out stop_for_access orphan archived after recovery", || {
        read_lines(&dir.0, "archived") == vec![format!("native-{child}")]
    });
}

#[test]
fn stopping_during_fork_archive_still_delivers_the_archive_once() {
    let dir = TempDir::new();
    let (_lever, mut peer, source) = setup(&dir.0);
    peer.set_read_timeout(Some(std::time::Duration::from_secs(8))).unwrap();
    std::fs::write(dir.0.join("has-goal"), "").unwrap();
    let hold = dir.0.join("hold-archive");
    std::fs::write(&hold, "").unwrap();
    let child = fork(&mut peer, &source, "stop-during-archive");
    let _ = send(&mut peer, Some(&child), "never sent");
    crate::common::wait_until("fork archive in flight", || dir.0.join("archiving").exists());
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":child}))["reply"], "ok");
    std::fs::remove_file(hold).unwrap();
    crate::common::wait_until("stopped child turn", || {
        resume(&mut peer, &child)["turns"][1]["state"] == "stopped"
    });
    crate::common::wait_until("fork archived", || {
        read_lines(&dir.0, "archived") == vec![format!("native-{child}")]
    });
    assert_eq!(read_lines(&dir.0, "archive-attempted"), vec![format!("native-{child}")]);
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

#[test]
fn reconfigured_codex_home_never_receives_parked_orphan_archive_from_previous_store() {
    let dir = TempDir::new();
    let home_1 = dir.0.join("home-1");
    let home_2 = dir.0.join("home-2");
    let home_other = dir.0.join("home-other");
    for home in [&home_1, &home_2, &home_other] {
        std::fs::create_dir_all(home).unwrap();
        std::fs::write(home.join("with-forks"), "").unwrap();
    }
    std::fs::write(home_1.join("record-fork-replies"), "").unwrap();

    let lever = start_in(&dir.0, &home_1, vec![codex_instance("second", "Second", &home_other)]);
    let mut peer_a = handshake(&lever.person);
    let mut peer_b = handshake(&lever.person);
    peer_a
        .set_read_timeout(Some(std::time::Duration::from_secs(8)))
        .unwrap();
    peer_b
        .set_read_timeout(Some(std::time::Duration::from_secs(8)))
        .unwrap();

    let (source, n) = send(&mut peer_a, None, "first");
    assert_eq!(text_of(&turn_events(&mut peer_a, &source, n)), "answered");
    let fork_a = fork(&mut peer_a, &source, "fork-a");

    let hold_start = home_other.join("hold-start");
    std::fs::write(&hold_start, "").unwrap();
    let other_sent = call(
        &mut peer_b,
        json!({"op":"send","cwd":"/tmp","instance":"second","text":"competing open"}),
    );
    assert_eq!(other_sent["reply"], "sent", "{other_sent}");
    let other_thread = other_sent["thread"].as_str().unwrap().to_string();
    let other_turn = other_sent["turn"].as_u64().unwrap();
    crate::common::wait_until("competing open held on second instance", || {
        home_other.join(format!("start-held-{other_thread}")).exists()
    });

    std::fs::write(home_1.join("attached"), "").unwrap();
    let (_, turn_a) = send(&mut peer_a, Some(&fork_a), "never sent");
    crate::common::wait_until("attached fork replied while competing open active", || {
        home_1.join(format!("fork-replied-{fork_a}")).exists()
    });
    let events_a = turn_events(&mut peer_a, &fork_a, turn_a);
    assert_eq!(events_a.last().unwrap()["event"], "failed", "{events_a:?}");
    assert!(read_lines(&home_1, "archive-attempted").is_empty());
    assert!(read_lines(&home_1, "archived").is_empty());

    let updated = call(
        &mut peer_a,
        json!({"op":"update-instance","instance":codex_instance("fixture", "Fixture", &home_2)}),
    );
    assert_eq!(updated["reply"], "instance", "{updated}");

    std::fs::remove_file(&hold_start).unwrap();
    assert_eq!(
        text_of(&turn_events(&mut peer_b, &other_thread, other_turn)),
        "answered"
    );

    let (fresh, fresh_turn) = send(&mut peer_a, None, "on replacement home");
    assert_eq!(text_of(&turn_events(&mut peer_a, &fresh, fresh_turn)), "answered");
    let (_, fresh_turn_2) = send(&mut peer_a, Some(&fresh), "still clean");
    assert_eq!(text_of(&turn_events(&mut peer_a, &fresh, fresh_turn_2)), "answered");

    assert!(read_lines(&home_2, "archive-attempted").is_empty());
    assert!(read_lines(&home_2, "archived").is_empty());
}

#[test]
fn parked_orphan_archive_never_dispatches_to_a_slot_with_an_active_turn() {
    let dir = TempDir::new();
    let home_main = dir.0.join("main");
    let home_other = dir.0.join("other");
    for home in [&home_main, &home_other] {
        std::fs::create_dir_all(home).unwrap();
        std::fs::write(home.join("with-forks"), "").unwrap();
    }
    std::fs::write(home_main.join("record-fork-replies"), "").unwrap();

    let lever = start_in(
        &dir.0,
        &home_main,
        vec![codex_instance("second", "Second", &home_other)],
    );
    let mut source_peer = handshake(&lever.person);
    let mut child_peer = handshake(&lever.person);
    let mut other_peer = handshake(&lever.person);
    for peer in [&mut source_peer, &mut child_peer, &mut other_peer] {
        peer.set_read_timeout(Some(std::time::Duration::from_secs(8))).unwrap();
    }

    let (source, n) = send(&mut source_peer, None, "first");
    assert_eq!(text_of(&turn_events(&mut source_peer, &source, n)), "answered");
    let child = fork(&mut child_peer, &source, "active-source-orphan");

    let (_, wait_turn) = send(&mut source_peer, Some(&source), "wait");
    let wait_event = read_until(&mut source_peer, |v| v["event"] == "text" || v["event"] == "failed");
    assert_eq!(wait_event["text"], "waiting", "{wait_event}");

    let hold_start = home_other.join("hold-start");
    std::fs::write(&hold_start, "").unwrap();
    let other_sent = call(
        &mut other_peer,
        json!({"op":"send","cwd":"/tmp","instance":"second","text":"competing"}),
    );
    assert_eq!(other_sent["reply"], "sent", "{other_sent}");
    let other_thread = other_sent["thread"].as_str().unwrap().to_string();
    let other_turn = other_sent["turn"].as_u64().unwrap();
    crate::common::wait_until("competing start held on second instance", || {
        home_other.join(format!("start-held-{other_thread}")).exists()
    });

    std::fs::write(home_main.join("writable"), "").unwrap();
    let (_, child_turn) = send(&mut child_peer, Some(&child), "never sent");
    let child_events = turn_events(&mut child_peer, &child, child_turn);
    assert_eq!(child_events.last().unwrap()["event"], "failed", "{child_events:?}");
    assert!(read_lines(&home_main, "archive-attempted").is_empty());
    assert!(read_lines(&home_main, "archived").is_empty());
    std::fs::remove_file(home_main.join("writable")).unwrap();

    std::fs::write(home_main.join("archive-exit"), "").unwrap();
    std::fs::remove_file(&hold_start).unwrap();
    assert_eq!(
        text_of(&turn_events(&mut other_peer, &other_thread, other_turn)),
        "answered"
    );

    assert_eq!(resume(&mut other_peer, &other_thread)["turns"][0]["state"], "done");
    assert_eq!(resume(&mut source_peer, &source)["turns"][1]["state"], "working");
    assert!(read_lines(&home_main, "archive-attempted").is_empty());

    let steer = call(&mut source_peer, json!({"op":"send","thread":source,"text":"go"}));
    assert_eq!(steer["reply"], "steered", "{steer}");
    let done = read_until(&mut source_peer, |v| {
        v["thread"] == source
            && v["turn"] == wait_turn
            && matches!(v["event"].as_str(), Some("done" | "failed" | "stopped"))
    });
    assert_eq!(done["event"], "done", "{done}");
    assert_eq!(resume(&mut source_peer, &source)["turns"][1]["state"], "done");

    crate::common::wait_until("parked orphan dispatched once source turn finished", || {
        read_lines(&home_main, "archive-attempted") == vec![format!("native-{child}")]
    });
}

#[test]
fn stalled_background_archive_does_not_block_fallback_retry() {
    let dir = TempDir::new();
    std::fs::write(dir.0.join("record-fork-replies"), "").unwrap();
    std::fs::write(dir.0.join("record-pids"), "").unwrap();
    let (lever, mut peer_a, source) = setup(&dir.0);
    let mut peer_b = handshake(&lever.person);
    peer_a
        .set_read_timeout(Some(std::time::Duration::from_secs(8)))
        .unwrap();
    peer_b
        .set_read_timeout(Some(std::time::Duration::from_secs(8)))
        .unwrap();

    let fork_a = fork(&mut peer_a, &source, "stalled-bg-archive");

    let hold_start = dir.0.join("hold-start");
    std::fs::write(&hold_start, "").unwrap();
    let (other, other_turn) = send(&mut peer_b, None, "competing");
    crate::common::wait_until("competing start held", || {
        dir.0.join(format!("start-held-{other}")).exists()
    });

    std::fs::write(dir.0.join("bad-fork-turn"), "").unwrap();
    let (_, turn_a) = send(&mut peer_a, Some(&fork_a), "never sent");
    crate::common::wait_until("fork A replied while competing start active", || {
        dir.0.join(format!("fork-replied-{fork_a}")).exists()
    });
    let events_a = turn_events(&mut peer_a, &fork_a, turn_a);
    assert_eq!(events_a.last().unwrap()["event"], "failed", "{events_a:?}");
    assert!(read_lines(&dir.0, "archive-attempted").is_empty());
    let pids_before = read_lines(&dir.0, &format!("pids-{fork_a}"));
    assert_eq!(pids_before.len(), 1, "{pids_before:?}");

    std::fs::remove_file(dir.0.join("bad-fork-turn")).unwrap();
    let hold_archive = dir.0.join("hold-archive");
    std::fs::write(&hold_archive, "").unwrap();
    std::fs::remove_file(&hold_start).unwrap();
    assert_eq!(text_of(&turn_events(&mut peer_b, &other, other_turn)), "answered");

    crate::common::wait_until("background archive blocked on hold-archive", || {
        dir.0.join("archiving").exists()
    });
    assert_eq!(
        read_lines(&dir.0, "archive-attempted"),
        vec![format!("native-{fork_a}")]
    );
    assert!(read_lines(&dir.0, "archived").is_empty());

    let retry_started = std::time::Instant::now();
    let (_, retry_turn) = send(&mut peer_a, Some(&fork_a), "fallback");
    let retry_events = turn_events(&mut peer_a, &fork_a, retry_turn);
    let elapsed = retry_started.elapsed();
    assert_eq!(text_of(&retry_events), "answered", "{retry_events:?}");
    assert!(
        elapsed < FORK_ARCHIVE_TIMEOUT * 3,
        "stalled background archive blocked fallback retry: elapsed={elapsed:?}"
    );
    assert!(hold_archive.exists());
    assert_eq!(read_lines(&dir.0, &format!("pids-{fork_a}")).len(), 2);
    assert_eq!(resume(&mut peer_a, &fork_a)["fork"]["native"], false);
    let handoff: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(dir.0.join(format!("native-{fork_a}-handoff.json"))).unwrap())
            .unwrap();
    assert_eq!(handoff.len(), 1);
    assert!(
        handoff[0]["items"][0]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("<thread-history>")
    );

    std::fs::remove_file(&hold_archive).unwrap();
    crate::common::wait_until("stalled background orphan archived after hold-archive released", || {
        read_lines(&dir.0, "archived") == vec![format!("native-{fork_a}")]
    });
}

#[test]
fn background_archive_rpc_errors_retry_on_recovery_and_stop_after_attempt_limit() {
    for persistent in [false, true] {
        let dir = TempDir::new();
        std::fs::write(dir.0.join("record-fork-replies"), "").unwrap();
        let (lever, mut peer_a, source) = setup(&dir.0);
        let mut peer_b = handshake(&lever.person);
        peer_a
            .set_read_timeout(Some(std::time::Duration::from_secs(8)))
            .unwrap();
        peer_b
            .set_read_timeout(Some(std::time::Duration::from_secs(8)))
            .unwrap();

        let fork_a = fork(&mut peer_a, &source, "bg-rpc-error");

        let hold_start = dir.0.join("hold-start");
        std::fs::write(&hold_start, "").unwrap();
        let (other, other_turn) = send(&mut peer_b, None, "competing");
        crate::common::wait_until("competing start held", || {
            dir.0.join(format!("start-held-{other}")).exists()
        });

        std::fs::write(dir.0.join("writable"), "").unwrap();
        let (_, turn_a) = send(&mut peer_a, Some(&fork_a), "never sent");
        crate::common::wait_until("fork A replied while competing start active", || {
            dir.0.join(format!("fork-replied-{fork_a}")).exists()
        });
        let events_a = turn_events(&mut peer_a, &fork_a, turn_a);
        assert_eq!(events_a.last().unwrap()["event"], "failed", "{events_a:?}");
        assert!(read_lines(&dir.0, "archive-attempted").is_empty());

        std::fs::remove_file(dir.0.join("writable")).unwrap();
        let archive_error = dir.0.join("archive-error");
        std::fs::write(&archive_error, "").unwrap();
        std::fs::remove_file(&hold_start).unwrap();
        assert_eq!(text_of(&turn_events(&mut peer_b, &other, other_turn)), "answered");

        crate::common::wait_until("background archive attempted and failed with RPC error", || {
            !read_lines(&dir.0, "archive-attempted").is_empty()
        });
        assert!(read_lines(&dir.0, "archived").is_empty());

        if persistent {
            crate::common::wait_until("background archive retries reach attempt cap", || {
                read_lines(&dir.0, "archive-attempted").len() == 4
            });
            std::thread::sleep(std::time::Duration::from_millis(250));
            assert_eq!(
                read_lines(&dir.0, "archive-attempted"),
                vec![format!("native-{fork_a}"); 4]
            );
            assert!(read_lines(&dir.0, "archived").is_empty());
        } else {
            std::fs::remove_file(&archive_error).unwrap();
            crate::common::wait_until("background archive succeeds on retry after error clears", || {
                read_lines(&dir.0, "archived") == vec![format!("native-{fork_a}")]
            });
        }

        let (_, next_source) = send(&mut peer_a, Some(&source), "still alive");
        assert_eq!(text_of(&turn_events(&mut peer_a, &source, next_source)), "answered");
    }
}
