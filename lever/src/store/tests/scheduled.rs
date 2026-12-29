use super::*;

const SHARED: &str = "claude:home:/shared";

fn owner(store: &Store, thread: &str, session: &str) {
    let turn = begin_thread(store, thread, "Check the draft");
    store
        .set_harness_session_id_for_peers(thread, session, &["claude-code"], Some(SHARED))
        .unwrap();
    store
        .set_effective_access(
            thread,
            Some(turn),
            ("read-only", None),
            "workspace-write",
            "/tmp",
            Some(session),
        )
        .unwrap();
    store.finish_turn(thread, turn, &TurnState::Done, None, 11).unwrap();
}

fn move_to(store: &Store, thread: &str, other: &str, key: &str, session: &str) -> Result<ThreadMoveRecord, String> {
    store.commit_thread_move(
        thread,
        &CommitThreadMove {
            new_instance: other,
            new_harness_name: "Claude Code",
            new_continuation_key: Some(key),
            new_session_id: session,
            retire_old_session: None,
            handoff: None,
            move_record: NewThreadMove {
                turn_number: 1,
                from_instance: "claude-code",
                from_harness_name: "Claude Code",
                from_kind: None,
                from_accent: None,
                from_model: None,
                to_instance: other,
                to_harness_name: "Claude Code",
                to_kind: None,
                to_accent: None,
                to_model: None,
                mode_changed_to: None,
                continued_session: true,
                failed: false,
                error: None,
            },
        },
        30,
    )
}

#[test]
fn retiring_a_schedule_composes_with_pending_history_and_forgets_only_its_access() {
    use HandoffKind::*;
    let store = store_in_temp("scheduled-handoff");
    owner(&store, "other", "other-session");
    for (n, kind) in [Fork, Side, Tasks, Harness, Project, ProjectAndHarness]
        .into_iter()
        .enumerate()
    {
        let thread = format!("thread-{n}");
        let session = format!("session-{n}");
        owner(&store, &thread, &session);
        store.mark_handoff_needed(&thread, kind, Some("Earlier")).unwrap();
        store.set_session_schedule(&thread, &session, true, 12).unwrap();
        assert!(store.access_config(&thread).unwrap().is_some());
        assert!(store.retired_sessions_for_thread(&thread).unwrap().is_empty());
        store.retire_scheduled_sessions(Some((&thread, &session))).unwrap();
        let meta = store.thread_meta(&thread).unwrap().unwrap();
        assert!(meta.needs_handoff && meta.harness_session_id.is_none());
        assert_eq!(meta.handoff_kind, Some(kind.combine(Harness)));
        assert_eq!(meta.handoff_from_harness.as_deref(), Some("Earlier"));
        assert!(store.access_config(&thread).unwrap().is_none());
        store.set_harness_session_id(&thread, "fresh").unwrap();
        assert!(store.access_config(&thread).unwrap().is_none());
        store.set_session_schedule(&thread, &session, false, 14).unwrap();
        assert!(store.check_session_resume("alias", Some(SHARED), &session).is_err());
        assert_eq!(
            store.retired_sessions_for_thread(&thread).unwrap(),
            [("claude-code".to_owned(), session.clone())]
        );
        store
            .mark_session_deleted_for_instance(&thread, "claude-code", &session, Some(SHARED), 15)
            .unwrap();
        assert!(store.retired_sessions_for_thread(&thread).unwrap().is_empty());
    }
    assert!(store.access_config("other").unwrap().is_some());
    let other = store.thread_meta("other").unwrap().unwrap();
    assert_eq!(other.harness_session_id.as_deref(), Some("other-session"));
    assert!(!other.needs_handoff);
}

#[test]
fn a_schedule_cannot_be_revived_or_rebound_through_a_shared_store() {
    let store = store_in_temp("scheduled-alias");
    owner(&store, "owner", "native");
    owner(&store, "sibling", "different");
    store.set_session_schedule("owner", "native", true, 15).unwrap();
    for retired in [false, true] {
        if retired {
            store.retire_scheduled_sessions(Some(("owner", "native"))).unwrap();
        }
        assert!(store.check_session_resume("alias", Some(SHARED), "native").is_err());
        assert!(store.check_session_resume("claude-code", None, "native").is_err());
        assert!(store.check_session_resume("alias", Some("other"), "native").is_ok());
        assert!(store.check_session_resume("alias", Some(SHARED), "other").is_ok());
        assert!(move_to(&store, "sibling", "alias", SHARED, "native").is_err());
        assert!(
            store
                .set_harness_session_id_for_peers("sibling", "native", &["alias"], Some(SHARED))
                .is_err()
        );
        assert_eq!(
            store
                .thread_meta("sibling")
                .unwrap()
                .unwrap()
                .harness_session_id
                .as_deref(),
            Some("different")
        );
        assert!(store.access_config("sibling").unwrap().is_some());
    }
    move_to(&store, "sibling", "unrelated", "other", "native").unwrap();
    assert!(store.check_session_resume("alias", Some(SHARED), "native").is_err());
    assert_eq!(
        store.retired_sessions_for_thread("owner").unwrap(),
        [("claude-code".into(), "native".into())]
    );
}

#[test]
fn cancellation_and_failure_to_acquire_a_marker_preserve_other_retirement_reasons() {
    let store = store_in_temp("scheduled-release");
    owner(&store, "thread", "active");
    assert!(store.set_session_schedule("thread", "wrong", true, 12).is_err());
    store.set_session_schedule("thread", "active", true, 13).unwrap();
    store.set_session_schedule("thread", "active", false, 14).unwrap();
    store.check_session_resume("alias", Some(SHARED), "active").unwrap();
    store
        .ignore_session_with_key("claude-code", "active", "subagent", None, Some(SHARED), 15)
        .unwrap();
    assert!(store.set_session_schedule("thread", "active", true, 16).is_err());
    store.set_session_schedule("thread", "active", false, 17).unwrap();
    store.retire_scheduled_sessions(None).unwrap();
    assert_eq!(
        store
            .conn
            .query_row(
                "SELECT reason FROM ignored_sessions WHERE harness_session_id='active'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
        "subagent"
    );
    assert!(store.access_config("thread").unwrap().is_some());
    assert!(!store.thread_meta("thread").unwrap().unwrap().needs_handoff);
}

#[test]
fn a_late_discovery_cannot_overwrite_a_schedule_or_hide_its_failed_retirement() {
    let store = store_in_temp("scheduled-late");
    owner(&store, "thread", "native");
    store.set_session_schedule("thread", "native", true, 12).unwrap();
    store
        .ignore_session_with_key("claude-code", "native", "probe", None, Some("other"), 13)
        .unwrap();
    assert!(store.check_session_resume("alias", Some(SHARED), "native").is_err());
    store
        .conn
        .execute("DELETE FROM ignored_sessions WHERE reason='scheduled'", [])
        .unwrap();
    assert!(store.retire_scheduled_sessions(Some(("thread", "native"))).is_err());
    assert!(store.access_config("thread").unwrap().is_some());
}
