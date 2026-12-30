use super::super::shares::PendingInputOp;
use super::coordinator::WaitCoordinator;
use super::spec::{
    DEFAULT_EVENT_WAIT_MS, EventMatcher, EventWaitSpec, MAX_EVENT_WAIT_MS, ParsedWait, format_window_event_json,
    parse_wait_args,
};
use crate::fulcrum::DesktopWindow;
use crate::sys::{ProcEvent, ProcessExitStatus};
use crate::wayland::WindowEvent;
use serde_json::json;
use std::time::Duration;

#[test]
fn parse_wait_args_preserves_legacy_window_drawn_shorthand() {
    assert_eq!(
        parse_wait_args(&json!({ "id": "0x2a" })).unwrap(),
        ParsedWait::WindowDrawn(PendingInputOp::Wait {
            id: "0x2a".to_string(),
            wait_ms: None,
            capture: false,
        })
    );
    assert_eq!(
        parse_wait_args(&json!({ "id": "0x5", "wait_ms": 500, "capture": true })).unwrap(),
        ParsedWait::WindowDrawn(PendingInputOp::Wait {
            id: "0x5".to_string(),
            wait_ms: Some(500),
            capture: true,
        })
    );
    assert_eq!(
        parse_wait_args(&json!({ "on": "window_drawn", "id": "0x5", "timeout_ms": 750, "capture": true })).unwrap(),
        ParsedWait::WindowDrawn(PendingInputOp::Wait {
            id: "0x5".to_string(),
            wait_ms: Some(750),
            capture: true,
        })
    );
    assert!(
        parse_wait_args(&json!({ "id": "HDMI-A-1" }))
            .unwrap_err()
            .contains("not a window ID")
    );
    assert!(parse_wait_args(&json!({ "id": "0x5", "wait_ms": 5001 })).is_err());
}

#[test]
fn parse_wait_args_validates_event_variants_and_caps() {
    let open = parse_wait_args(&json!({
        "on": "window_opened",
        "app_id": "foot",
        "title": "build",
        "timeout_ms": 120_000
    }))
    .unwrap();
    assert_eq!(
        open,
        ParsedWait::Event(EventWaitSpec {
            matcher: EventMatcher::WindowOpened {
                id: None,
                app_id: Some("foot".to_string()),
                title: Some("build".to_string()),
            },
            timeout: Duration::from_millis(120_000),
        })
    );

    let closed = parse_wait_args(&json!({ "on": "window_closed", "id": "0x7" })).unwrap();
    assert_eq!(
        closed,
        ParsedWait::Event(EventWaitSpec {
            matcher: EventMatcher::WindowClosed {
                id: Some("0x7".to_string()),
                app_id: None,
                title: None,
            },
            timeout: Duration::from_millis(DEFAULT_EVENT_WAIT_MS),
        })
    );

    let proc_wait = parse_wait_args(&json!({
        "on": "process_exited",
        "pid": 4321,
        "command": "cargo",
        "wait_ms": 60_000
    }))
    .unwrap();
    assert_eq!(
        proc_wait,
        ParsedWait::Event(EventWaitSpec {
            matcher: EventMatcher::ProcessExited {
                pid: Some(4321),
                command: Some("cargo".to_string()),
            },
            timeout: Duration::from_millis(60_000),
        })
    );

    assert!(parse_wait_args(&json!({ "on": "window_opened", "timeout_ms": MAX_EVENT_WAIT_MS + 1 })).is_err());
    assert!(parse_wait_args(&json!({ "on": "window_opened", "timeout_ms": 100, "wait_ms": 100 })).is_err());
    assert!(parse_wait_args(&json!({ "on": "window_opened", "capture": true })).is_err());
    assert!(parse_wait_args(&json!({ "on": "process_exited", "capture": true })).is_err());
    assert!(parse_wait_args(&json!({ "on": "window_opened", "pid": 42 })).is_err());
    assert!(parse_wait_args(&json!({ "on": "process_exited", "app_id": "foot" })).is_err());
    assert!(parse_wait_args(&json!({})).is_err());
}

#[test]
fn window_event_payload_carries_only_desktop_context_metadata() {
    let win = DesktopWindow {
        id: "0x3".to_string(),
        app_id: "foot".to_string(),
        title: "terminal".to_string(),
        workspace: 2,
        display: Some("DP-1".to_string()),
        mode: Some("floating".to_string()),
        rect: None,
        attention: false,
        minimized: false,
        thread: None,
    };
    let payload = format_window_event_json(&WindowEvent::Opened(win.lean()));
    assert_eq!(payload["matched"], true);
    assert_eq!(payload["event"], "window_opened");
    assert_eq!(
        payload["window"],
        json!({
            "id": "0x3",
            "app_id": "foot",
            "title": "terminal",
            "workspace": 2
        })
    );
}

#[test]
fn a_notification_wakes_only_notification_waits_that_have_not_seen_it() {
    let mut coord = WaitCoordinator::default();
    let seen = coord.current_seq();
    coord.notified("Editor".into(), 1);
    let notifications = EventMatcher::NotificationArrived { app: None };
    assert!(coord.has_unseen_events("t-1", &notifications, seen));
    assert!(!coord.has_unseen_events("t-1", &notifications, coord.current_seq()));
    assert!(coord.has_unseen_events("t-2", &notifications, seen));
    assert!(!coord.has_unseen_events("t-1", &EventMatcher::ServiceStarted { service: None }, seen));
    assert!(!coord.has_unseen_events("t-1", &EventMatcher::FileChanged { path: None }, seen));
}

#[test]
fn out_of_order_matches_consume_only_matched_event_without_discarding_earlier_events() {
    let mut coord = WaitCoordinator::default();
    coord.on_turn_started("t-1", true);

    let win_a = DesktopWindow {
        id: "0x1".to_string(),
        app_id: "alpha".to_string(),
        title: "first".to_string(),
        workspace: 1,
        display: None,
        mode: None,
        rect: None,
        attention: false,
        minimized: false,
        thread: None,
    };
    let win_b = DesktopWindow {
        id: "0x2".to_string(),
        app_id: "beta".to_string(),
        title: "second".to_string(),
        workspace: 1,
        display: None,
        mode: None,
        rect: None,
        attention: false,
        minimized: false,
        thread: None,
    };
    coord.record_thread_window_events("t-1", vec![WindowEvent::Opened(win_a), WindowEvent::Opened(win_b)]);

    let match_beta = EventMatcher::WindowOpened {
        id: None,
        app_id: Some("beta".to_string()),
        title: None,
    };
    let match_alpha = EventMatcher::WindowOpened {
        id: None,
        app_id: Some("alpha".to_string()),
        title: None,
    };

    let got_b = coord
        .find_buffered_window_match("t-1", &match_beta)
        .expect("beta matches");
    assert!(matches!(got_b, WindowEvent::Opened(w) if w.id == "0x2"));

    let got_a = coord
        .find_buffered_window_match("t-1", &match_alpha)
        .expect("earlier alpha must remain unconsumed");
    assert!(matches!(got_a, WindowEvent::Opened(w) if w.id == "0x1"));

    assert!(coord.find_buffered_window_match("t-1", &match_alpha).is_none());
    assert!(coord.find_buffered_window_match("t-1", &match_beta).is_none());
    assert!(coord.has_unseen_events("t-1", &match_beta, 0));
    assert!(!coord.has_unseen_events("t-2", &match_beta, 0));
    assert!(!coord.has_unseen_events("t-1", &match_beta, coord.current_seq()));

    coord.record_process_exit(
        "t-1",
        101,
        Some(1000),
        Some("alpha".to_string()),
        ProcessExitStatus {
            exit_code: Some(0),
            signal: None,
        },
    );
    coord.record_process_exit(
        "t-1",
        102,
        Some(1005),
        Some("beta".to_string()),
        ProcessExitStatus {
            exit_code: Some(1),
            signal: None,
        },
    );
    let proc_beta = EventMatcher::ProcessExited {
        pid: None,
        command: Some("beta".to_string()),
    };
    let proc_alpha = EventMatcher::ProcessExited {
        pid: None,
        command: Some("alpha".to_string()),
    };
    assert_eq!(coord.find_buffered_process_match("t-1", &proc_beta).unwrap().pid, 102);
    assert_eq!(coord.find_buffered_process_match("t-1", &proc_alpha).unwrap().pid, 101);
    assert!(coord.find_buffered_process_match("t-1", &proc_alpha).is_none());

    coord.record_process_exit(
        "t-1",
        101,
        Some(1000),
        Some("alpha".to_string()),
        ProcessExitStatus {
            exit_code: Some(0),
            signal: None,
        },
    );
    let match_pid_101 = EventMatcher::ProcessExited {
        pid: Some(101),
        command: None,
    };
    assert!(
        coord.find_buffered_process_match("t-1", &match_pid_101).is_none(),
        "already-delivered zombie exit must not be returned a second time"
    );

    coord.record_process_exit(
        "t-1",
        101,
        Some(2000),
        Some("alpha".to_string()),
        ProcessExitStatus {
            exit_code: Some(7),
            signal: None,
        },
    );
    let recycled = coord
        .find_buffered_process_match("t-1", &match_pid_101)
        .expect("recycled PID with different start_time must deliver");
    assert_eq!(recycled.status.exit_code, Some(7));

    for extra_pid in 1000..1070u32 {
        coord.record_process_exit(
            "t-1",
            extra_pid,
            Some(3000 + u64::from(extra_pid)),
            Some("noise".to_string()),
            ProcessExitStatus {
                exit_code: Some(0),
                signal: None,
            },
        );
    }
    coord.record_process_exit(
        "t-1",
        101,
        Some(2000),
        Some("alpha".to_string()),
        ProcessExitStatus {
            exit_code: Some(7),
            signal: None,
        },
    );
    assert!(
        coord.find_buffered_process_match("t-1", &match_pid_101).is_none(),
        "delivered zombie must remain suppressed even after buffer eviction"
    );

    let match_pid_202 = EventMatcher::ProcessExited {
        pid: Some(202),
        command: None,
    };
    coord.record_process_exit(
        "t-1",
        202,
        None,
        Some("old".to_string()),
        ProcessExitStatus {
            exit_code: None,
            signal: None,
        },
    );
    assert_eq!(
        coord.find_buffered_process_match("t-1", &match_pid_202).unwrap().pid,
        202
    );
    coord.record_process_exit(
        "t-1",
        202,
        Some(9999),
        Some("reused".to_string()),
        ProcessExitStatus {
            exit_code: Some(11),
            signal: None,
        },
    );
    let reused = coord
        .find_buffered_process_match("t-1", &match_pid_202)
        .expect("unknown-to-known PID reuse must not be suppressed by consumed None entry");
    assert_eq!(reused.status.exit_code, Some(11));
    assert_eq!(reused.command.as_deref(), Some("reused"));

    assert!(
        coord
            .record_esrch_exit(
                "t-1",
                202,
                Some(9999),
                Some("reused".to_string()),
                false,
                &match_pid_202
            )
            .unwrap()
            .is_none(),
        "ESRCH carrying an already-delivered (pid, start_time) must not deliver twice"
    );
    let err = coord
        .record_esrch_exit("t-1", 202, None, None, false, &match_pid_202)
        .unwrap_err();
    assert!(
        err.contains("verify its identity"),
        "ESRCH with no captured start_time must report an unverified exit: {err}"
    );

    assert!(coord.is_window_baseline_primed("t-1"));
    coord.on_thread_watcher_lost("t-1");
    assert!(!coord.is_window_baseline_primed("t-1"));
}

/// Process IDs above the kernel's largest, so `/proc` holds none of them.
const NO_SUCH_PID: u32 = 5_000_000;

#[test]
fn one_cleanup_pass_keeps_cleanup_exits_after_a_full_turn_of_consumed_events() {
    let mut waits = WaitCoordinator::default();
    let status = ProcessExitStatus {
        exit_code: Some(17),
        signal: None,
    };
    let matcher = |pid| EventMatcher::ProcessExited {
        pid: Some(pid),
        command: None,
    };
    let limit = u32::try_from(super::spec::MAX_BUFFERED_EVENTS).unwrap();
    for pid in 1..=limit {
        waits.record_process_exit("t", pid, Some(1), None, status);
        assert!(waits.find_buffered_process_match("t", &matcher(pid)).is_some());
    }
    for pid in [limit + 1, limit + 2] {
        waits.buffer_process_exit("t", pid, Some(2), None, status, true);
    }
    for pid in [limit + 1, limit + 2] {
        assert_eq!(
            waits.find_buffered_process_match("t", &matcher(pid)).unwrap().status,
            status
        );
    }
    assert_eq!(waits.process_events["t"].len(), super::spec::MAX_BUFFERED_EVENTS);
}

#[test]
fn one_cleanup_pass_retains_cleanup_exits_alongside_unread_events() {
    let mut waits = WaitCoordinator::default();
    let status = ProcessExitStatus {
        exit_code: Some(17),
        signal: None,
    };
    let limit = u32::try_from(super::spec::MAX_BUFFERED_EVENTS).unwrap();
    for pid in 1..=limit {
        waits.record_process_exit("t", pid, Some(1), None, status);
    }
    for pid in [limit + 1, limit + 2] {
        waits.buffer_process_exit("t", pid, Some(2), None, status, true);
    }
    for pid in (1..=limit + 2).rev() {
        let matcher = EventMatcher::ProcessExited {
            pid: Some(pid),
            command: None,
        };
        let exit = waits.find_buffered_process_match("t", &matcher).unwrap();
        assert_eq!(exit.status, status);
        assert_eq!(exit.pid_only, pid > limit);
    }
}

#[test]
fn one_cleanup_pass_limits_cleanup_exits_after_a_second_observation() {
    let mut waits = WaitCoordinator::default();
    let status = ProcessExitStatus {
        exit_code: Some(17),
        signal: None,
    };
    let limit = u32::try_from(super::spec::MAX_BUFFERED_EVENTS).unwrap();
    for pid in 1..=limit {
        waits.buffer_process_exit("t", pid, Some(1), None, status, true);
    }
    for pid in limit + 1..=limit * 2 {
        waits.record_process_exit("t", pid, Some(1), None, status);
    }
    for pid in limit + 1..=limit * 2 {
        waits.buffer_process_exit("t", pid, Some(1), None, status, true);
    }
    let exits = &waits.process_events["t"];
    assert_eq!(exits.len(), super::spec::MAX_BUFFERED_EVENTS);
    assert!(exits.iter().all(|event| event.pid_only && event.pid > limit));
}

#[test]
fn one_cleanup_pass_keeps_ordinary_exits_when_a_large_group_ends() {
    let mut waits = WaitCoordinator::default();
    let status = ProcessExitStatus {
        exit_code: Some(17),
        signal: None,
    };
    waits.record_process_exit("t", 1, Some(1), None, status);
    for pid in 2..=130 {
        waits.buffer_process_exit("t", pid, Some(2), None, status, true);
    }
    let matcher = EventMatcher::ProcessExited {
        pid: Some(1),
        command: None,
    };
    assert_eq!(waits.find_buffered_process_match("t", &matcher).unwrap().status, status);
    assert_eq!(
        waits.process_events["t"].iter().filter(|exit| exit.pid_only).count(),
        super::spec::MAX_BUFFERED_EVENTS
    );
    assert_eq!(waits.process_events["t"].len(), super::spec::MAX_BUFFERED_EVENTS + 1);
}

#[test]
fn one_cleanup_pass_follows_a_stopped_commands_fork_by_pid_only() {
    let mut waits = WaitCoordinator::default();
    let parent = NO_SUCH_PID;
    let child = parent + 1;
    waits.follow_processes("t", None, &[parent], &[parent].into());
    waits.apply_proc_event(ProcEvent::Fork { parent, child });
    waits.apply_proc_event(ProcEvent::Exit {
        pid: child,
        status: ProcessExitStatus {
            exit_code: Some(17),
            signal: None,
        },
    });
    let matcher = |pid| EventMatcher::ProcessExited { pid, command: None };
    assert!(waits.find_buffered_process_match("t", &matcher(None)).is_none());
    let exit = waits.find_buffered_process_match("t", &matcher(Some(child))).unwrap();
    assert_eq!(exit.status.exit_code, Some(17));
}

#[test]
fn kernel_process_events_record_exits_of_a_threads_processes_and_of_no_others() {
    let mut coord = WaitCoordinator::default();
    let (harness, parent, child, grandchild, of_harness, other) = (
        NO_SUCH_PID,
        NO_SUCH_PID + 1,
        NO_SUCH_PID + 2,
        NO_SUCH_PID + 3,
        NO_SUCH_PID + 4,
        NO_SUCH_PID + 5,
    );
    coord.follow_processes("t-1", Some(harness), &[parent], &std::collections::HashSet::new());
    let exit = |pid: u32, code: i32| ProcEvent::Exit {
        pid,
        status: ProcessExitStatus {
            exit_code: Some(code),
            signal: None,
        },
    };
    coord.apply_proc_event(ProcEvent::Fork { parent, child });
    coord.apply_proc_event(ProcEvent::Fork {
        parent: child,
        child: grandchild,
    });
    coord.apply_proc_event(ProcEvent::Fork {
        parent: harness,
        child: of_harness,
    });
    coord.apply_proc_event(ProcEvent::Fork {
        parent: NO_SUCH_PID + 100,
        child: other,
    });
    for event in [
        exit(grandchild, 7),
        exit(other, 1),
        exit(harness, 2),
        exit(of_harness, 4),
        exit(child, 5),
    ] {
        coord.apply_proc_event(event);
    }

    let recorded: Vec<(u32, Option<i32>)> = coord.process_events["t-1"]
        .iter()
        .map(|ev| (ev.pid, ev.status.exit_code))
        .collect();
    assert_eq!(
        recorded,
        vec![(grandchild, Some(7)), (of_harness, Some(4)), (child, Some(5))]
    );
    let any = EventMatcher::ProcessExited {
        pid: None,
        command: None,
    };
    assert_eq!(
        coord.find_buffered_process_match("t-1", &any).map(|ev| ev.pid),
        Some(grandchild)
    );
    coord.stop_following_processes_that_are_over();
    coord.apply_proc_event(exit(grandchild, 9));
    assert_eq!(coord.process_events["t-1"].len(), 3);
    coord.apply_proc_event(ProcEvent::Fork {
        parent: NO_SUCH_PID + 100,
        child: parent,
    });
    coord.apply_proc_event(exit(parent, 9));
    assert_eq!(coord.process_events["t-1"].len(), 3);

    let (late_parent, late_child) = (NO_SUCH_PID + 7, NO_SUCH_PID + 8);
    coord.follow_processes("t-1", Some(harness), &[late_parent], &std::collections::HashSet::new());
    coord.process_is_over("t-1", late_parent);
    coord.apply_proc_event(exit(late_parent, 0));
    coord.apply_proc_event(ProcEvent::Fork {
        parent: late_parent,
        child: late_child,
    });
    coord.apply_proc_event(exit(late_child, 6));
    assert_eq!(
        coord.process_events["t-1"]
            .back()
            .map(|ev| (ev.pid, ev.status.exit_code)),
        Some((late_child, Some(6)))
    );
    coord.stop_following_processes_that_are_over();
    assert!(!coord.followed["t-1"].contains_key(&late_parent));

    coord.stop_following_idle_threads();
    assert!(coord.followed.is_empty());
}
