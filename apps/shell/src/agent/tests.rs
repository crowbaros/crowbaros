// SPDX-License-Identifier: MIT
mod generated_image;
mod ordering;
mod video;
mod viewed_image;

use super::state::*;
use super::transport::{
    INIT_DEADLINE, load_saved_thread, save_active_thread, start, start_with_options, start_with_stream_clone,
};
use super::types::*;
use super::wire::{MAX_FRAME, parse_agent_event, parse_turn, read_frame};
use crate::compositor;
use crate::events;
use crowbar_ipc::frames::encode_frame;
use std::{
    io::{self, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

fn short_temp_dir(prefix: &str) -> PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let base = std::env::temp_dir();
    let root = if base.as_os_str().len() > 48 {
        PathBuf::from("/tmp")
    } else {
        base
    };
    let dir = root.join(format!("{prefix}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_context() -> DesktopContext {
    let active = DesktopWindow {
        id: "0x2".into(),
        app_id: "foot".into(),
        title: "work".into(),
        workspace: 2,
        display: None,
        mode: None,
        rect: None,
        attention: false,
        minimized: false,
        thread: None,
    };
    DesktopContext {
        workspace: 2,
        visiting: None,
        active: Some(active.clone()),
        locked: false,
        pointer_display: None,
        windows: vec![
            DesktopWindow {
                id: "0x1".into(),
                app_id: "com.crowbaros.StudioSettings".into(),
                title: "Settings".into(),
                workspace: 1,
                display: None,
                mode: None,
                rect: None,
                attention: false,
                minimized: false,
                thread: None,
            },
            active,
        ],
        displays: vec![DesktopDisplay {
            name: "Virtual-1".into(),
            width: 1280,
            height: 960,
            x: 0,
            y: 0,
            scale: 120,
        }],
    }
}

fn sample_status(harnesses: Vec<&str>) -> StatusInfo {
    StatusInfo {
        lever_version: "0.1.0".into(),
        harness_started: false,
        harnesses: harnesses.into_iter().map(str::to_string).collect(),
        harness_ids: Vec::new(),
        sign_in: Default::default(),
        free_hosted_models: false,
        models_chosen: true,
        default_mode: Some("ask-first".into()),
        new_thread: Default::default(),
        last_pick: Default::default(),
        settings_error: None,
    }
}

#[test]
fn parses_every_lever_surface_message() {
    assert_eq!(
        parse_agent_event(&serde_json::json!({
            "reply": "status",
            "version": "0.1.0",
            "harness_started": true,
            "harnesses": [{ "id": "harness-1", "name": "OpenCode" }],
            "free_hosted_models": true,
            "models_chosen": true,
            "default_mode": "full-access"
        })),
        Some(AgentEvent::Status(StatusInfo {
            lever_version: "0.1.0".into(),
            harness_started: true,
            harnesses: vec!["OpenCode".into()],
            harness_ids: vec!["harness-1".into()],
            sign_in: Default::default(),
            free_hosted_models: true,
            models_chosen: true,
            default_mode: Some("full-access".into()),
            new_thread: Default::default(),
            last_pick: Default::default(),
            settings_error: None,
        }))
    );

    assert_eq!(
        parse_agent_event(&serde_json::json!({
            "reply": "list",
            "threads": [{
                "thread": "t-123",
                "title": "Check disk",
                "cwd": "/home/crowbar",
                "model": "stub/stub-1",
                "started": 100,
                "updated": 105,
                "turns": 2,
                "state": "done",
                "working": false,
                "waiting": true,
                "mode": "plan"
            }]
        })),
        Some(AgentEvent::Threads {
            threads: vec![ThreadSummary {
                conversation: false,
                result_on_hold: false,
                decisions: Vec::new(),
                finished: false,
                copy: None,
                side: None,
                order: None,
                last_reply: None,
                fork: None,
                project: None,
                project_choices: Vec::new(),
                parent: None,
                archived: false,
                moved_away: false,
                thread: "t-123".into(),
                title: "Check disk".into(),
                cwd: "/home/crowbar".into(),
                instance: None,
                harness_name: None,
                model: Some("stub/stub-1".into()),
                effort: None,
                started: 100,
                updated: 105,
                turns: 2,
                state: "done".into(),
                working: false,
                waiting: true,
                pending: Vec::new(),
                queued: false,
                subagents: 0,
                mode: Some("plan".into()),
                unread: false,
                titling: false,
                closing: None,
            }],
            finished: false,
        })
    );

    let resumed = parse_agent_event(&serde_json::json!({
        "reply": "resumed",
        "thread": "t-123",
        "title": "Check disk",
        "cwd": "/home/crowbar",
        "model": "stub/stub-1",
        "started": 100,
        "updated": 105,
        "working": false,
        "turns": [
            {
                "turn": 1,
                "message": "ls",
                "context": {
                    "workspace": 1,
                    "active": { "id": "0x1", "app_id": "foot", "title": "foot", "workspace": 1 },
                    "locked": false,
                    "windows": [{ "id": "0x1", "app_id": "foot", "title": "foot", "workspace": 1 }],
                    "displays": [{ "name": "Virtual-1", "width": 1280, "height": 960, "x": 0, "y": 0, "scale": 120 }]
                },
                "answer": "Cargo.toml",
                "state": "done",
                "acts": [{ "act": "act-1", "kind": "command", "title": "Run ls", "state": "done", "detail": "Cargo.toml" }],
                "notes": [{ "note": "note-1", "text": "Session restarted" }]
            },
            { "turn": 2, "message": "stop me", "answer": "", "state": "stopped", "acts": [], "notes": [] },
            { "turn": 3, "message": "crash", "answer": "", "state": "interrupted", "acts": [], "notes": [] },
            { "turn": 4, "message": "fail", "answer": "", "state": "failed", "error": "boom", "acts": [], "notes": [] }
        ]
    }));
    match resumed {
        Some(AgentEvent::Resumed(r)) => {
            assert_eq!(r.thread, "t-123");
            assert_eq!(r.model.as_deref(), Some("stub/stub-1"));
            assert_eq!(r.turns.len(), 4);
            assert_eq!(r.turns[0].acts.len(), 1);
            assert_eq!(r.turns[0].acts[0].detail.as_deref(), Some("Cargo.toml"));
            assert_eq!(r.turns[0].notes.len(), 1);
            assert_eq!(r.turns[1].state, TurnState::Stopped);
            assert_eq!(r.turns[2].state, TurnState::Interrupted);
            assert_eq!(r.turns[3].state, TurnState::Failed("boom".into()));
        }
        other => panic!("expected Resumed, got {other:?}"),
    }

    assert_eq!(
        parse_agent_event(&serde_json::json!({ "reply": "sent", "thread": "t-1", "turn": 1 })),
        Some(AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 1
        })
    );
    assert_eq!(parse_agent_event(&serde_json::json!({ "reply": "ok" })), None);
    assert_eq!(
        parse_agent_event(&serde_json::json!({
            "reply": "error", "code": "no-model", "message": "No Model is available."
        })),
        Some(AgentEvent::Error {
            code: "no-model".into(),
            message: "No Model is available.".into(),
            request: None,
        })
    );

    assert_eq!(
        parse_agent_event(&serde_json::json!({
            "event": "message", "thread": "t-1", "turn": 1, "text": "hello"
        })),
        Some(AgentEvent::Message {
            thread: "t-1".into(),
            turn: 1,
            text: "hello".into(),
            origin: None,
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            sender: None,
        })
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({
            "event": "message",
            "thread": "t-1",
            "turn": 2,
            "text": "what is focused?",
            "context": {
                "workspace": 2,
                "active": { "id": "0x2", "app_id": "foot", "title": "work", "workspace": 2 },
                "locked": false,
                "windows": [
                    { "id": "0x1", "app_id": "com.crowbaros.StudioSettings", "title": "Settings", "workspace": 1 },
                    { "id": "0x2", "app_id": "foot", "title": "work", "workspace": 2 }
                ],
                "displays": [{ "name": "Virtual-1", "width": 1280, "height": 960, "x": 0, "y": 0, "scale": 120 }]
            }
        })),
        Some(AgentEvent::Message {
            thread: "t-1".into(),
            turn: 2,
            text: "what is focused?".into(),
            origin: None,
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            sender: None,
        })
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({
            "event": "text", "thread": "t-1", "turn": 1, "text": "hi"
        })),
        Some(AgentEvent::Text {
            thread: "t-1".into(),
            turn: 1,
            text: "hi".into()
        })
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({
            "event": "act", "thread": "t-1", "turn": 1,
            "act": "act-a", "kind": "edit", "title": "Edit main.rs", "state": "working", "detail": "src/main.rs"
        })),
        Some(AgentEvent::Act {
            thread: "t-1".into(),
            turn: 1,
            act: Act {
                generated_image: None,
                viewed_images: Vec::new(),
                id: "act-a".into(),
                kind: "edit".into(),
                title: "Edit main.rs".into(),
                state: ActState::Working,
                detail: Some("src/main.rs".into()),
                at: None,
                seq: None,
                cut_bytes: None,
            }
        })
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({
            "event": "note", "thread": "t-1", "turn": 1, "note": "note-a", "text": "New session"
        })),
        Some(AgentEvent::Note {
            thread: "t-1".into(),
            turn: 1,
            note: Note {
                id: "note-a".into(),
                text: "New session".into(),
                told: None,
                progress: false,
            }
        })
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({
            "event": "thread-updated", "thread": "t-1", "title": "Inspect workspace"
        })),
        Some(AgentEvent::ThreadUpdated {
            access_source: None,
            model: None,
            effort: None,
            switches: Default::default(),
            cwd: None,
            thread: "t-1".into(),
            instance: None,
            session_instance: None,
            harness_name: None,
            pending_move: None,
            title: Some("Inspect workspace".into()),
            mode: None,
        })
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({ "event": "done", "thread": "t-1", "turn": 1 })),
        Some(AgentEvent::Done {
            thread: "t-1".into(),
            turn: 1
        })
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({ "event": "stopped", "thread": "t-1", "turn": 1 })),
        Some(AgentEvent::Stopped {
            thread: "t-1".into(),
            turn: 1
        })
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({
            "event": "failed", "thread": "t-1", "turn": 1, "message": "provider failed"
        })),
        Some(AgentEvent::Failed {
            thread: "t-1".into(),
            turn: 1,
            message: "provider failed".into(),
            failure: None,
            retry: None,
        })
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({ "event": "interrupted", "thread": "t-1", "turn": 1 })),
        Some(AgentEvent::Interrupted {
            thread: "t-1".into(),
            turn: 1,
            failure: None,
            retry: None
        })
    );
}

#[test]
fn turn_streaming_acts_notes_and_mark_transitions_behind_drawer() {
    let mut state = AgentState::new(true);
    assert_eq!(state.mark(), Mark::Idle);

    state.apply(
        AgentEvent::Connected {
            status: sample_status(vec!["OpenCode"]),
            resumed: None,
            preserved_thread: None,
            resume_error: None,
        },
        true,
    );
    assert!(state.connected());
    assert!(!state.no_harness());
    assert!(state.can_send());

    state.apply(
        AgentEvent::Sent {
            thread: "t-abc".into(),
            turn: 1,
        },
        true,
    );
    assert_eq!(state.mark(), Mark::Working);
    state.apply(
        AgentEvent::Message {
            thread: "t-abc".into(),
            turn: 1,
            text: "What is focused?".into(),
            origin: None,
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            sender: None,
        },
        true,
    );
    state.apply(
        AgentEvent::Act {
            thread: "t-abc".into(),
            turn: 1,
            act: Act {
                generated_image: None,
                viewed_images: Vec::new(),
                id: "act-1".into(),
                kind: "command".into(),
                title: "shell".into(),
                state: ActState::Pending,
                detail: None,
                at: None,
                seq: None,
                cut_bytes: None,
            },
        },
        true,
    );
    state.apply(
        AgentEvent::Act {
            thread: "t-abc".into(),
            turn: 1,
            act: Act {
                generated_image: None,
                viewed_images: Vec::new(),
                id: "act-1".into(),
                kind: "command".into(),
                title: "id -un".into(),
                state: ActState::Done,
                detail: Some("crowbar".into()),
                at: None,
                seq: None,
                cut_bytes: None,
            },
        },
        true,
    );
    state.apply(
        AgentEvent::Note {
            thread: "t-abc".into(),
            turn: 1,
            note: Note {
                id: "note-1".into(),
                text: "Warm cache".into(),
                told: None,
                progress: false,
            },
        },
        true,
    );
    state.apply(
        AgentEvent::ThreadUpdated {
            access_source: None,
            model: None,
            effort: None,
            switches: Default::default(),
            cwd: None,
            thread: "t-abc".into(),
            instance: None,
            session_instance: None,
            harness_name: None,
            pending_move: None,
            title: Some("Focus check".into()),
            mode: None,
        },
        true,
    );
    state.apply(
        AgentEvent::Text {
            thread: "t-abc".into(),
            turn: 1,
            text: "The active ".into(),
        },
        true,
    );

    assert!(!state.on_drawer_closed());
    assert_eq!(state.mark(), Mark::Working);

    state.apply(
        AgentEvent::Text {
            thread: "t-abc".into(),
            turn: 1,
            text: "window is foot.".into(),
        },
        false,
    );
    state.apply(
        AgentEvent::Done {
            thread: "t-abc".into(),
            turn: 1,
        },
        false,
    );
    assert_eq!(state.mark(), Mark::Done);
    assert_eq!(state.title(), Some("Focus check"));
    assert_eq!(state.turns().len(), 1);
    assert_eq!(state.turns()[0].acts.len(), 1);
    assert_eq!(state.turns()[0].acts[0].title, "id -un");
    assert_eq!(state.turns()[0].acts[0].state, ActState::Done);
    assert_eq!(state.turns()[0].acts[0].detail.as_deref(), Some("crowbar"));
    assert_eq!(state.turns()[0].notes.len(), 1);
    assert_eq!(state.turns()[0].answer, "The active window is foot.");

    assert!(state.on_drawer_opened());
    assert_eq!(state.mark(), Mark::Idle);
}

#[test]
fn fullscreen_mark_overlay_visibility_and_output_rules() {
    let mut snap = compositor::Snapshot {
        workspace: 1,
        connected: true,
        locked: false,
        clients: vec![compositor::Client {
            agent: false,
            address: "0x1".into(),
            class: "foot".into(),
            title: "foot".into(),
            workspace: compositor::Workspace { id: 1 },
            attention: false,
            fullscreen: true,
            placement: Default::default(),
            minimized: false,
            output: "Virtual-2".into(),
            thread: None,
        }],
        ..Default::default()
    };
    assert_eq!(fullscreen_mark_overlay_output(Mark::Idle, None, &snap, false), None);
    for sign in [RootSign::Yolo, RootSign::Allowance] {
        assert_eq!(
            fullscreen_mark_overlay_output(Mark::Idle, Some(sign), &snap, false).as_deref(),
            Some("Virtual-2")
        );
        assert_eq!(
            fullscreen_mark_overlay_output(Mark::Idle, Some(sign), &snap, true),
            None
        );
    }
    assert_eq!(
        fullscreen_mark_overlay_output(Mark::Working, None, &snap, false).as_deref(),
        Some("Virtual-2")
    );
    assert_eq!(
        fullscreen_mark_overlay_output(Mark::Done, None, &snap, false).as_deref(),
        Some("Virtual-2")
    );
    assert_eq!(fullscreen_mark_overlay_output(Mark::Working, None, &snap, true), None);
    snap.locked = true;
    assert_eq!(fullscreen_mark_overlay_output(Mark::Working, None, &snap, false), None);
    snap.locked = false;
    snap.workspace = 2;
    assert_eq!(fullscreen_mark_overlay_output(Mark::Working, None, &snap, false), None);
    snap.workspace = 1;
    snap.clients[0].minimized = true;
    assert_eq!(fullscreen_mark_overlay_output(Mark::Working, None, &snap, false), None);
    assert_eq!(
        fullscreen_mark_overlay_output(Mark::Idle, Some(RootSign::Yolo), &snap, false),
        None
    );
}

#[test]
fn rapid_send_guard_stopped_interrupted_failed_and_no_thread_recovery() {
    let mut state = AgentState::new(true);
    state.apply(
        AgentEvent::Connected {
            status: sample_status(vec!["OpenCode"]),
            resumed: None,
            preserved_thread: None,
            resume_error: None,
        },
        true,
    );
    assert!(state.can_send());
    state.set_sending_for_test(true);
    assert!(!state.can_send());
    state.apply(
        AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 1,
        },
        true,
    );
    assert!(!state.sending());
    assert!(
        state.can_send(),
        "while the turn works, Lever takes a message into it or has it wait"
    );

    state.apply(
        AgentEvent::Message {
            thread: "t-1".into(),
            turn: 1,
            text: "hi".into(),
            origin: None,
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            sender: None,
        },
        false,
    );
    state.apply(
        AgentEvent::Failed {
            thread: "t-1".into(),
            turn: 1,
            message: "TypeError: fetch failed (ECONNREFUSED)".into(),
            failure: None,
            retry: None,
        },
        false,
    );
    assert_eq!(state.mark(), Mark::Done);
    match &state.turns()[0].state {
        TurnState::Failed(msg) => assert_eq!(msg, "TypeError: fetch failed (ECONNREFUSED)"),
        other => panic!("expected Failed, got {other:?}"),
    }

    state.apply(
        AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 2,
        },
        true,
    );
    assert_eq!(state.current_turn(), Some(2));
    state.apply(
        AgentEvent::Message {
            thread: "t-1".into(),
            turn: 2,
            text: "wait".into(),
            origin: None,
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            sender: None,
        },
        true,
    );
    state.apply(
        AgentEvent::Stopped {
            thread: "t-1".into(),
            turn: 2,
        },
        true,
    );
    assert_eq!(state.turns()[1].state, TurnState::Stopped);
    assert_eq!(state.current_turn(), None);
    assert_eq!(state.mark(), Mark::Idle);

    state.set_model_for_test(Some("stub/stub-1".into()));
    state.apply(
        AgentEvent::Resumed(ResumedThread {
            access_source: None,
            current_turn: None,
            needs_history: false,
            suggestion: None,
            parent: None,
            side: None,
            earlier_tasks: Vec::new(),
            effort: None,
            switches: Default::default(),
            thread: "t-2".into(),
            title: "Fresh".into(),
            cwd: "/tmp".into(),
            instance: None,
            harness_name: None,
            model: None,
            mode: None,
            working: false,
            session_instance: None,
            pending_move: None,
            moves: Vec::new(),
            turns: Vec::new(),
        }),
        true,
    );
    assert_eq!(state.model(), None);
    state.set_thread_for_test(Some("t-1".into()));
    state.push_turn_for_test(Turn {
        tasks: Vec::new(),
        started: None,
        ended: None,
        from_harness: false,
        from_wait: false,
        from_task: false,
        assignment: false,
        changes: None,
        cut_message: None,
        cut_answer: None,
        failure: None,
        retry: None,
        videos: Vec::new(),
        steered: Vec::new(),
        queued: Vec::new(),
        turn: 1,
        message: "prev".into(),
        sender: None,
        shares: Vec::new(),
        images: Vec::new(),
        documents: Vec::new(),
        delegate: None,
        acts: Vec::new(),
        thoughts: Vec::new(),
        compactions: Vec::new(),
        notes: Vec::new(),
        requests: Vec::new(),
        share_requests: Vec::new(),
        subagents: Vec::new(),
        mode: None,
        answer: "ok".into(),
        state: TurnState::Done,
    });
    state.push_turn_for_test(Turn {
        tasks: Vec::new(),
        started: None,
        ended: None,
        from_harness: false,
        from_wait: false,
        from_task: false,
        assignment: false,
        changes: None,
        cut_message: None,
        cut_answer: None,
        failure: None,
        retry: None,
        videos: Vec::new(),
        steered: Vec::new(),
        queued: Vec::new(),
        turn: 2,
        message: "stopped".into(),
        sender: None,
        shares: Vec::new(),
        images: Vec::new(),
        documents: Vec::new(),
        delegate: None,
        acts: Vec::new(),
        thoughts: Vec::new(),
        compactions: Vec::new(),
        notes: Vec::new(),
        requests: Vec::new(),
        share_requests: Vec::new(),
        subagents: Vec::new(),
        mode: None,
        answer: String::new(),
        state: TurnState::Stopped,
    });

    state.apply(
        AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 3,
        },
        false,
    );
    state.apply(
        AgentEvent::Message {
            thread: "t-1".into(),
            turn: 3,
            text: "mid".into(),
            origin: None,
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            sender: None,
        },
        false,
    );
    state.apply(
        AgentEvent::Interrupted {
            thread: "t-1".into(),
            turn: 3,
            failure: None,
            retry: None,
        },
        false,
    );
    assert_eq!(state.turns()[2].state, TurnState::Interrupted);
    assert_eq!(state.mark(), Mark::Done);

    state.set_thread_mark_for_test(Mark::Working);
    state.apply(
        AgentEvent::Error {
            code: "no-thread".into(),
            message: "There is no thread t-1.".into(),
            request: None,
        },
        true,
    );
    assert_eq!(state.thread(), None);
    assert!(state.turns().is_empty());
    assert_eq!(state.mark(), Mark::Idle);
    assert!(state.can_send());

    let token_err = "prompt is too long: 204031 tokens > 200000 maximum (140123 input)";
    assert_eq!(calm_turn_error(token_err), token_err);
    assert_eq!(
        calm_turn_error("Internal error: Stub model declined this turn"),
        "Stub model declined this turn"
    );
    assert!(!calm_turn_error("Lever is restarting the harness after settings changed").contains("Lever"));
    assert!(!calm_turn_error("Lever is still saving how this thread's last turn ended.").contains("Lever"));
    for words in ["HTTP 401 Unauthorized", "ECONNREFUSED", "Page 403 was not found"] {
        assert_eq!(calm_turn_error(words), words, "the shell guesses no cause");
    }

    state.apply(
        AgentEvent::Sent {
            thread: "t-9".into(),
            turn: 1,
        },
        false,
    );
    state.apply(
        AgentEvent::Message {
            thread: "t-9".into(),
            turn: 1,
            text: "bg".into(),
            origin: None,
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            sender: None,
        },
        false,
    );
    state.apply(
        AgentEvent::Stopped {
            thread: "t-9".into(),
            turn: 1,
        },
        false,
    );
    assert_eq!(state.mark(), Mark::Done);
    state.set_missing_model_for_test(Some("old".into()));
    state.apply(AgentEvent::Disconnected, false);
    assert_eq!(state.mark(), Mark::Idle);
    assert_eq!(state.missing_model(), None);
}

#[test]
fn a_failed_turn_keeps_its_own_sign_in_command_live_and_after_a_move() {
    use serde_json::json;

    let message = "Authentication required. Sign in with `crowbar-agent login --harness work-2`, then try again.";
    let turn = json!({"turn":1,"message":"Review this","state":"working"});
    let mut resumed = json!({"reply":"resumed","thread":"t-1","instance":"work-2","working":true,"turns":[turn]});
    let mut state = AgentState::new(true);
    state.apply(parse_agent_event(&resumed).unwrap(), true);
    let failed = json!({"event":"failed","thread":"t-1","turn":1,"message":message});
    state.apply(parse_agent_event(&failed).unwrap(), true);
    assert_eq!(state.turns()[0].state, TurnState::Failed(message.into()));

    resumed["instance"] = json!("another");
    resumed["working"] = json!(false);
    resumed["turns"][0]["state"] = json!("failed");
    resumed["turns"][0]["error"] = json!(message);
    let mut reopened = AgentState::new(true);
    reopened.apply(parse_agent_event(&resumed).unwrap(), true);
    assert_eq!(reopened.turns()[0].state, TurnState::Failed(message.into()));
}

#[test]
fn draft_after_send_clears_exact_strips_typed_ahead_and_keeps_edits() {
    assert_eq!(draft_after_send("hello", "hello"), Some(String::new()));
    assert_eq!(
        draft_after_send("hello next question", "hello"),
        Some("next question".into())
    );
    assert_eq!(draft_after_send("completely new draft", "hello"), None);
}

#[test]
fn context_summary_lists_active_windows_and_displays() {
    let lines = crate::agent::types::format_context_summary(&sample_context());
    assert_eq!(lines.len(), 3);
    assert!(lines[0].contains("Workspace 2"));
    assert!(lines[0].contains("work (foot)"));
    assert!(lines[1].contains("W1: Settings (com.crowbaros.StudioSettings)"));
    assert!(lines[1].contains("W2: work (foot)"));
    assert!(lines[2].contains("Virtual-1 1280x960"));
}

const RECONNECT_TEST_TIMEOUT: Duration = Duration::from_secs(2);

fn accept_in_time(listener: &UnixListener) -> UnixStream {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};

    let limit = Duration::from_secs(30);
    let timeout = Timespec::try_from(limit).unwrap();
    assert_eq!(
        poll(&mut [PollFd::new(listener, PollFlags::IN)], Some(&timeout)).unwrap(),
        1,
        "the shell opened no connection"
    );
    let (peer, _) = listener.accept().unwrap();
    peer.set_read_timeout(Some(limit)).unwrap();
    peer
}

fn accept_status_request(listener: &UnixListener) -> UnixStream {
    let mut peer = accept_in_time(listener);
    assert_eq!(read_frame(&mut peer).unwrap(), serde_json::json!({"version":1}));
    peer.write_all(&encode_frame(&serde_json::json!({"version":1})))
        .unwrap();
    assert_eq!(read_frame(&mut peer).unwrap()["op"], "status");
    peer
}

fn send_bootstrap_status(peer: &mut UnixStream) {
    peer.write_all(&encode_frame(&serde_json::json!({
        "reply": "status",
        "version": "0.1.0",
        "harness_started": false,
        "harnesses": [{ "id": "harness-1", "name": "OpenCode" }],
        "free_hosted_models": false
    })))
    .unwrap();
}

fn wait_for_client_timeout(mut peer: UnixStream, started: Instant) {
    assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    assert!(started.elapsed() >= RECONNECT_TEST_TIMEOUT);
}

#[test]
fn surface_client_holds_connected_until_initial_status_and_reconnects_on_timeout() {
    let dir = short_temp_dir("cs-lever-deadline");
    let sock = dir.join("surface");
    let listener = UnixListener::bind(&sock).unwrap();
    let started = Instant::now();
    let server = std::thread::spawn(move || {
        let mut slow = accept_status_request(&listener);
        slow.write_all(&32u32.to_be_bytes()).unwrap();
        wait_for_client_timeout(slow, started);
        let mut ok = accept_status_request(&listener);
        send_bootstrap_status(&mut ok);
        assert_eq!(read_frame(&mut ok).unwrap()["op"], "list");
        ok.write_all(&encode_frame(&serde_json::json!({
            "reply": "list",
            "threads": []
        })))
        .unwrap();
        assert_eq!(read_frame(&mut ok).unwrap()["op"], "watch");
    });

    let (tx, mut rx) = events::channel();
    let _sender = start_with_options(sock, tx.carrying(), RECONNECT_TEST_TIMEOUT, None);
    let mut state = AgentState::new(true);
    run_with_deadline(&mut rx, &tx, Duration::from_secs(10), |event| {
        assert!(matches!(event, AgentEvent::Connected { .. }), "{event:?}");
        state.apply(event, true);
        state.connected()
    });

    server.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(state.connected());
    assert_eq!(state.lever_version(), Some("0.1.0"));
    assert_eq!(state.harnesses(), vec!["OpenCode".to_string()]);
    assert!(!state.no_harness());
}

#[test]
fn surface_client_resumes_newest_thread_after_restart_and_streams_acts_and_stop() {
    let dir = short_temp_dir("cs-lever-resume");
    let sock = dir.join("surface");
    let listener = UnixListener::bind(&sock).unwrap();

    let server = std::thread::spawn(move || {
        let (mut peer, _) = listener.accept().unwrap();
        let v = read_frame(&mut peer).unwrap();
        assert_eq!(v, serde_json::json!({ "version": 1 }));
        peer.write_all(&encode_frame(&serde_json::json!({ "version": 1 })))
            .unwrap();

        assert_eq!(read_frame(&mut peer).unwrap()["op"], "status");
        peer.write_all(&encode_frame(&serde_json::json!({
            "reply": "status",
            "version": "0.1.0",
            "harness_started": true,
            "harnesses": [{ "id": "harness-1", "name": "OpenCode" }],
            "free_hosted_models": false
        })))
        .unwrap();

        assert_eq!(read_frame(&mut peer).unwrap()["op"], "list");
        peer.write_all(&encode_frame(&serde_json::json!({
            "reply": "list",
            "threads": [
                {
                    "thread": "t-idle-newer",
                    "title": "Idle newer",
                    "cwd": "/home/crowbar",
                    "started": 110,
                    "updated": 120,
                    "turns": 1,
                    "state": "done",
                    "working": false
                },
                {
                    "thread": "t-existing",
                    "title": "Existing work",
                    "cwd": "/home/crowbar",
                    "model": "stub/stub-1",
                    "started": 100,
                    "updated": 105,
                    "turns": 1,
                    "state": "working",
                    "working": true
                }
            ]
        })))
        .unwrap();

        let resume_req = read_frame(&mut peer).unwrap();
        assert_eq!(
            resume_req,
            serde_json::json!({ "op": "resume", "thread": "t-existing" })
        );
        peer.write_all(&encode_frame(&serde_json::json!({
                "reply": "resumed",
                "thread": "t-existing",
                "title": "Existing work",
                "cwd": "/home/crowbar",
                "model": "stub/stub-1",
                "started": 100,
                "updated": 105,
                "working": false,
                "turns": [{
                    "turn": 1,
                    "message": "check whoami",
                    "context": {
                        "workspace": 1,
                        "active": { "id": "0x1", "app_id": "foot", "title": "foot", "workspace": 1 },
                        "locked": false,
                        "windows": [{ "id": "0x1", "app_id": "foot", "title": "foot", "workspace": 1 }],
                        "displays": [{ "name": "Virtual-1", "width": 1280, "height": 960, "x": 0, "y": 0, "scale": 120 }]
                    },
                    "answer": "crowbar",
                    "state": "done",
                    "acts": [{ "act": "act-0", "kind": "command", "title": "id -un", "state": "done", "detail": "crowbar" }],
                    "notes": []
                }]
            })))
            .unwrap();

        assert_eq!(read_frame(&mut peer).unwrap(), serde_json::json!({ "op": "watch" }));
        peer.write_all(&encode_frame(&serde_json::json!({
            "reply": "activity", "working": [], "waiting": []
        })))
        .unwrap();
        assert_eq!(
            read_frame(&mut peer).unwrap(),
            serde_json::json!({"op":"list","watch":true})
        );
        peer.write_all(&encode_frame(&serde_json::json!({"reply":"list","threads":[]})))
            .unwrap();
        answer_waits_and_projects(&mut peer);

        let send_req = read_frame(&mut peer).unwrap();
        assert_eq!(send_req["op"], "send");
        assert_eq!(send_req["thread"], "t-existing");
        assert_eq!(send_req["text"], "long command");
        peer.write_all(&encode_frame(&serde_json::json!({
            "reply": "sent", "thread": "t-existing", "turn": 2
        })))
        .unwrap();
        peer.write_all(&encode_frame(&serde_json::json!({
            "event": "message", "thread": "t-existing", "turn": 2, "text": "long command"
        })))
        .unwrap();
        peer.write_all(&encode_frame(&serde_json::json!({
            "event": "act", "thread": "t-existing", "turn": 2,
            "act": "act-2", "kind": "command", "title": "sleep 30", "state": "working"
        })))
        .unwrap();

        let stop_req = read_frame(&mut peer).unwrap();
        assert_eq!(
            stop_req,
            serde_json::json!({ "op": "stop", "thread": "t-existing", "turn": 2 })
        );
        peer.write_all(&encode_frame(&serde_json::json!({ "reply": "ok" })))
            .unwrap();
        peer.write_all(&encode_frame(&serde_json::json!({
            "event": "stopped", "thread": "t-existing", "turn": 2
        })))
        .unwrap();
    });

    let (tx, rx) = events::channel();
    let late = tx.clone();
    let test_deadline = Duration::from_secs(10);
    let sender = start(sock.clone(), tx.carrying());
    std::thread::spawn(move || {
        std::thread::sleep(test_deadline);
        let _ = late.send(events::Event::Agent(Box::new(AgentEvent::Error {
            code: "test-deadline".into(),
            message: String::new(),
            request: None,
        })));
    });

    let mut state = AgentState::new(true);
    let mut sent_turn2 = false;
    let mut stopped_turn2 = false;
    while let Ok(ev) = rx.recv_blocking() {
        if let events::Event::Agent(agent_ev) = ev {
            let agent_ev = *agent_ev;
            if matches!(&agent_ev, AgentEvent::Error { code, .. } if code.as_str() == "test-deadline") {
                panic!("timed out waiting for resume/send/stop sequence");
            }
            state.apply(agent_ev, true);
            if state.connected() && !sent_turn2 {
                assert_eq!(state.thread(), Some("t-existing"));
                assert_eq!(state.turns().len(), 1);
                assert_eq!(state.turns()[0].acts[0].detail.as_deref(), Some("crowbar"));
                sent_turn2 = true;
                sender.send_message(state.thread().map(str::to_string), "long command".into(), None);
            }
            if state.turns().len() == 2 && !state.turns()[1].acts.is_empty() && !stopped_turn2 {
                stopped_turn2 = true;
                sender.stop_turn("t-existing".into(), Some(2));
            }
            if state.turns().len() == 2 && state.turns()[1].state == TurnState::Stopped {
                break;
            }
        }
    }

    server.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(state.turns().len(), 2);
    assert_eq!(state.turns()[1].state, TurnState::Stopped);
    assert_eq!(state.mark(), Mark::Idle);
}

#[test]
fn surface_client_connects_to_lever_and_reports_no_harness() {
    let dir = short_temp_dir("cs-lever-noharness");
    let sock = dir.join("surface");
    let listener = UnixListener::bind(&sock).unwrap();

    let deadline = Duration::from_secs(10);
    let server = std::thread::spawn(move || {
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(deadline)).unwrap();
        peer.set_write_timeout(Some(deadline)).unwrap();
        let v = read_frame(&mut peer).unwrap();
        assert_eq!(v, serde_json::json!({ "version": 1 }));
        peer.write_all(&encode_frame(&serde_json::json!({ "version": 1 })))
            .unwrap();

        let status_req = read_frame(&mut peer).unwrap();
        assert_eq!(status_req["op"], "status");
        peer.write_all(&encode_frame(&serde_json::json!({
            "reply": "status",
            "version": "0.1.0",
            "harness_started": false,
            "harnesses": [],
            "free_hosted_models": false
        })))
        .unwrap();

        let list_req = read_frame(&mut peer).unwrap();
        assert_eq!(list_req["op"], "list");
        peer.write_all(&encode_frame(&serde_json::json!({
            "reply": "list",
            "threads": []
        })))
        .unwrap();
        assert_eq!(read_frame(&mut peer).unwrap()["op"], "watch");
    });

    let (tx, rx) = events::channel();
    let late = tx.clone();
    let _sender = start(sock.clone(), tx.carrying());
    std::thread::spawn(move || {
        std::thread::sleep(deadline);
        let _ = late.send(events::Event::Agent(Box::new(AgentEvent::Error {
            code: "test-deadline".into(),
            message: String::new(),
            request: None,
        })));
    });

    let mut state = AgentState::new(true);
    while let Ok(ev) = rx.recv_blocking() {
        if let events::Event::Agent(agent_ev) = ev {
            let agent_ev = *agent_ev;
            if matches!(&agent_ev, AgentEvent::Error { code, .. } if code.as_str() == "test-deadline") {
                panic!("the shell did not report Lever's status in {deadline:?}");
            }
            state.apply(agent_ev, true);
            if state.connected() && state.lever_version().is_some() {
                break;
            }
        }
    }

    server.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(state.connected());
    assert_eq!(state.lever_version(), Some("0.1.0"));
    assert!(!state.harness_started());
    assert!(state.no_harness());
    assert!(!state.can_send());
    assert_eq!(state.mark(), Mark::Idle);
}

fn run_with_deadline<F>(rx: &mut events::Receiver, tx: &events::Sender, deadline: Duration, mut on_event: F)
where
    F: FnMut(AgentEvent) -> bool,
{
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    let watchdog = format!("test-deadline-{}", CALLS.fetch_add(1, Ordering::Relaxed));
    let deadline = deadline.max(Duration::from_secs(30));
    let late = tx.clone();
    let code = watchdog.as_str().into();
    std::thread::spawn(move || {
        std::thread::sleep(deadline);
        let _ = late.send(events::Event::Agent(Box::new(AgentEvent::Error {
            code,
            message: String::new(),
            request: None,
        })));
    });
    while let Ok(ev) = rx.recv_blocking() {
        if let events::Event::Agent(agent_ev) = ev {
            let agent_ev = *agent_ev;
            if let AgentEvent::Error { code, .. } = &agent_ev
                && code.as_str().starts_with("test-deadline")
            {
                assert!(code.as_str() != watchdog, "test timed out after {deadline:?}");
                continue;
            }
            if on_event(agent_ev) {
                break;
            }
        }
    }
}

#[test]
fn surface_client_stays_connected_when_resume_returns_storage_error() {
    let dir = short_temp_dir("cs-lever-resume-err");
    let sock = dir.join("surface");
    let listener = UnixListener::bind(&sock).unwrap();

    let server = std::thread::spawn(move || {
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        assert_eq!(read_frame(&mut peer).unwrap(), serde_json::json!({ "version": 1 }));
        peer.write_all(&encode_frame(&serde_json::json!({ "version": 1 })))
            .unwrap();
        assert_eq!(read_frame(&mut peer).unwrap()["op"], "status");
        peer.write_all(&encode_frame(&serde_json::json!({
            "reply": "status",
            "version": "0.1.0",
            "harness_started": false,
            "harnesses": [{ "id": "h1", "name": "OpenCode" }],
            "free_hosted_models": false
        })))
        .unwrap();
        assert_eq!(read_frame(&mut peer).unwrap()["op"], "list");
        peer.write_all(&encode_frame(&serde_json::json!({
            "reply": "list",
            "threads": [{
                "thread": "t-corrupt",
                "title": "Corrupt",
                "cwd": "/tmp",
                "started": 1,
                "updated": 2,
                "turns": 1,
                "state": "done",
                "working": false
            }]
        })))
        .unwrap();
        assert_eq!(read_frame(&mut peer).unwrap()["op"], "resume");
        peer.write_all(&encode_frame(&serde_json::json!({
            "reply": "error",
            "code": "storage-error",
            "message": "database is locked"
        })))
        .unwrap();
        assert_eq!(read_frame(&mut peer).unwrap()["op"], "watch");
    });

    let (tx, mut rx) = events::channel();
    let _sender = start(sock.clone(), tx.carrying());
    let mut state = AgentState::new(true);
    run_with_deadline(&mut rx, &tx, Duration::from_secs(5), |ev| {
        state.apply(ev, true);
        state.connected()
    });

    server.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(state.connected());
    assert!(state.can_send());
    assert_eq!(state.thread(), None);
    assert!(
        state
            .error()
            .unwrap_or("")
            .contains("Could not load the previous thread"),
        "expected calm storage-error copy, got {:?}",
        state.error()
    );
}

#[test]
fn an_error_that_becomes_no_event_is_still_the_answer_to_a_resume_at_connect() {
    let dir = short_temp_dir("cs-lever-resume-quiet-err");
    let sock = dir.join("surface");
    let listener = UnixListener::bind(&sock).unwrap();
    let quiet = serde_json::json!({ "reply": "error", "code": "no-wait", "message": "There is no wait w-1." });
    assert_eq!(parse_agent_event(&quiet), None);

    let server = std::thread::spawn(move || {
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        assert_eq!(read_frame(&mut peer).unwrap(), serde_json::json!({ "version": 1 }));
        peer.write_all(&encode_frame(&serde_json::json!({ "version": 1 })))
            .unwrap();
        assert_eq!(read_frame(&mut peer).unwrap()["op"], "status");
        peer.write_all(&encode_frame(&serde_json::json!({
            "reply": "status",
            "version": "0.1.0",
            "harness_started": false,
            "harnesses": [{ "id": "h1", "name": "OpenCode" }],
            "free_hosted_models": false
        })))
        .unwrap();
        assert_eq!(read_frame(&mut peer).unwrap()["op"], "list");
        peer.write_all(&encode_frame(&serde_json::json!({
            "reply": "list",
            "threads": [{
                "thread": "t-1",
                "title": "One",
                "cwd": "/tmp",
                "started": 1,
                "updated": 2,
                "turns": 1,
                "state": "done",
                "working": false
            }]
        })))
        .unwrap();
        assert_eq!(read_frame(&mut peer).unwrap()["op"], "resume");
        peer.write_all(&encode_frame(&quiet)).unwrap();
        assert_eq!(read_frame(&mut peer).unwrap()["op"], "watch");
    });

    let (tx, mut rx) = events::channel();
    let _sender = start(sock.clone(), tx.carrying());
    let mut state = AgentState::new(true);
    run_with_deadline(&mut rx, &tx, Duration::from_secs(5), |ev| {
        state.apply(ev, true);
        state.connected()
    });

    server.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(state.connected());
    assert_eq!(state.thread(), None);
    assert_eq!(state.error(), Some("There is no wait w-1."));
}

#[test]
fn surface_client_recovers_when_resume_frame_exceeds_max_frame() {
    let dir = short_temp_dir("cs-lever-oversize");
    let sock = dir.join("surface");
    let listener = UnixListener::bind(&sock).unwrap();

    let server = std::thread::spawn(move || {
        for attempt in 0..2 {
            let (mut peer, _) = listener.accept().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            assert_eq!(read_frame(&mut peer).unwrap(), serde_json::json!({ "version": 1 }));
            peer.write_all(&encode_frame(&serde_json::json!({ "version": 1 })))
                .unwrap();
            assert_eq!(read_frame(&mut peer).unwrap()["op"], "status");
            peer.write_all(&encode_frame(&serde_json::json!({
                "reply": "status",
                "version": "0.1.0",
                "harness_started": false,
                "harnesses": [{ "id": "h1", "name": "OpenCode" }],
                "free_hosted_models": false
            })))
            .unwrap();
            if attempt == 0 {
                assert_eq!(read_frame(&mut peer).unwrap()["op"], "list");
                peer.write_all(&encode_frame(&serde_json::json!({
                    "reply": "list",
                    "threads": [{
                        "thread": "t-huge",
                        "title": "Huge",
                        "cwd": "/tmp",
                        "started": 1,
                        "updated": 2,
                        "turns": 500,
                        "state": "done",
                        "working": false
                    }]
                })))
                .unwrap();
                assert_eq!(read_frame(&mut peer).unwrap()["op"], "resume");
                peer.write_all(&((MAX_FRAME as u32) + 1).to_be_bytes()).unwrap();
            } else {
                assert_eq!(read_frame(&mut peer).unwrap()["op"], "watch");
            }
        }
    });

    let (tx, mut rx) = events::channel();
    let _sender = start(sock.clone(), tx.carrying());
    let mut state = AgentState::new(true);
    run_with_deadline(&mut rx, &tx, Duration::from_secs(5), |ev| {
        state.apply(ev, true);
        state.connected()
    });

    server.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(state.connected());
    assert!(state.can_send());
    assert_eq!(state.thread(), None);
    assert!(
        state.error().unwrap_or("").contains("too large"),
        "expected oversized history warning, got {:?}",
        state.error()
    );
}

#[test]
fn surface_client_restores_persisted_thread_over_newer_working_thread() {
    let dir = short_temp_dir("cs-lever-persist");
    let sock = dir.join("surface");
    let state_path = dir.join("active-thread");
    save_active_thread(Some(&state_path), Some("t-drawer"));
    let listener = UnixListener::bind(&sock).unwrap();

    let server = std::thread::spawn(move || {
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        assert_eq!(read_frame(&mut peer).unwrap(), serde_json::json!({ "version": 1 }));
        peer.write_all(&encode_frame(&serde_json::json!({ "version": 1 })))
            .unwrap();
        assert_eq!(read_frame(&mut peer).unwrap()["op"], "status");
        peer.write_all(&encode_frame(&serde_json::json!({
            "reply": "status",
            "version": "0.1.0",
            "harness_started": true,
            "harnesses": [{ "id": "h1", "name": "OpenCode" }],
            "free_hosted_models": false
        })))
        .unwrap();
        let req = read_frame(&mut peer).unwrap();
        assert_eq!(req, serde_json::json!({ "op": "resume", "thread": "t-drawer" }));
        peer.write_all(&encode_frame(&serde_json::json!({
            "reply": "resumed",
            "thread": "t-drawer",
            "title": "Drawer thread",
            "cwd": "/tmp",
            "started": 10,
            "updated": 11,
            "working": false,
            "turns": [{
                "turn": 1,
                "message": "from drawer",
                "answer": "drawer answer",
                "state": "done",
                "acts": [],
                "notes": []
            }]
        })))
        .unwrap();
        assert_eq!(read_frame(&mut peer).unwrap()["op"], "watch");
    });

    let (tx, mut rx) = events::channel();
    let _sender = start_with_options(sock.clone(), tx.carrying(), INIT_DEADLINE, Some(state_path));
    let mut state = AgentState::new(true);
    run_with_deadline(&mut rx, &tx, Duration::from_secs(5), |ev| {
        state.apply(ev, true);
        state.connected()
    });

    server.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(state.thread(), Some("t-drawer"));
    assert_eq!(state.turns().len(), 1);
    assert_eq!(state.turns()[0].answer, "drawer answer");
}

#[test]
fn surface_client_reports_error_when_stop_sent_while_disconnected() {
    let dir = short_temp_dir("cs-lever-stop-offline");
    let missing = dir.join("missing");
    let (tx, mut rx) = events::channel();
    let sender = start(missing, tx.carrying());
    sender.stop_turn("t-1".into(), Some(1));

    let mut got = None;
    run_with_deadline(&mut rx, &tx, Duration::from_secs(5), |ev| {
        if let AgentEvent::Error { code, message, .. } = ev {
            got = Some((code, message));
            return true;
        }
        false
    });
    let _ = std::fs::remove_dir_all(&dir);
    let (code, msg) = got.expect("expected disconnected error for Stop");
    assert_eq!(code.as_str(), "disconnected");
    assert!(msg.contains("Stop"), "{msg}");
}

#[test]
fn surface_client_preserves_saved_thread_across_storage_error_and_retries_it() {
    let dir = short_temp_dir("cs-lever-keep-tid");
    let sock = dir.join("surface");
    let state_path = dir.join("active-thread");
    save_active_thread(Some(&state_path), Some("t-drawer"));
    let listener = UnixListener::bind(&sock).unwrap();

    let server = std::thread::spawn(move || {
        {
            let (mut peer, _) = listener.accept().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            assert_eq!(read_frame(&mut peer).unwrap(), serde_json::json!({ "version": 1 }));
            peer.write_all(&encode_frame(&serde_json::json!({ "version": 1 })))
                .unwrap();
            assert_eq!(read_frame(&mut peer).unwrap()["op"], "status");
            peer.write_all(&encode_frame(&serde_json::json!({
                "reply": "status",
                "version": "0.1.0",
                "harness_started": false,
                "harnesses": [{ "id": "h1", "name": "OpenCode" }],
                "free_hosted_models": false
            })))
            .unwrap();
            assert_eq!(
                read_frame(&mut peer).unwrap(),
                serde_json::json!({ "op": "resume", "thread": "t-drawer" })
            );
            peer.write_all(&encode_frame(&serde_json::json!({
                "reply": "error",
                "code": "storage-error",
                "message": "database is locked"
            })))
            .unwrap();
            assert_eq!(read_frame(&mut peer).unwrap()["op"], "watch");
        }
        {
            let (mut peer, _) = listener.accept().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            assert_eq!(read_frame(&mut peer).unwrap(), serde_json::json!({ "version": 1 }));
            peer.write_all(&encode_frame(&serde_json::json!({ "version": 1 })))
                .unwrap();
            assert_eq!(read_frame(&mut peer).unwrap()["op"], "status");
            peer.write_all(&encode_frame(&serde_json::json!({
                "reply": "status",
                "version": "0.1.0",
                "harness_started": false,
                "harnesses": [{ "id": "h1", "name": "OpenCode" }],
                "free_hosted_models": false
            })))
            .unwrap();
            assert_eq!(
                read_frame(&mut peer).unwrap(),
                serde_json::json!({ "op": "resume", "thread": "t-drawer" })
            );
            peer.write_all(&encode_frame(&serde_json::json!({
                "reply": "resumed",
                "thread": "t-drawer",
                "title": "Drawer",
                "cwd": "/tmp",
                "started": 1,
                "updated": 2,
                "working": false,
                "turns": [{
                    "turn": 1,
                    "message": "hi",
                    "answer": "preserved",
                    "state": "done",
                    "acts": [],
                    "notes": []
                }]
            })))
            .unwrap();
            assert_eq!(read_frame(&mut peer).unwrap()["op"], "watch");
        }
    });

    let (tx, mut rx) = events::channel();
    let _sender = start_with_options(sock.clone(), tx.carrying(), INIT_DEADLINE, Some(state_path.clone()));
    let mut state = AgentState::new(true);
    let mut first_connect_checked = false;
    run_with_deadline(&mut rx, &tx, Duration::from_secs(5), |ev| {
        let is_conn = matches!(ev, AgentEvent::Connected { .. });
        state.apply(ev, true);
        if is_conn && !first_connect_checked {
            first_connect_checked = true;
            assert_eq!(state.thread(), Some("t-drawer"));
            assert!(state.error().is_some());
            assert_eq!(load_saved_thread(Some(&state_path)).as_deref(), Some("t-drawer"));
            return false;
        }
        is_conn && first_connect_checked && state.turns().len() == 1
    });

    server.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(state.thread(), Some("t-drawer"));
    assert_eq!(state.turns()[0].answer, "preserved");
    assert_eq!(state.error(), None);
}

#[test]
fn surface_client_recovers_when_resume_times_out_preserving_saved_thread() {
    let dir = short_temp_dir("cs-lever-resume-timeout");
    let sock = dir.join("surface");
    let state_path = dir.join("active-thread");
    save_active_thread(Some(&state_path), Some("t-drawer"));
    let listener = UnixListener::bind(&sock).unwrap();

    let started = Instant::now();
    let server = std::thread::spawn(move || {
        let mut peer = accept_status_request(&listener);
        send_bootstrap_status(&mut peer);
        assert_eq!(
            read_frame(&mut peer).unwrap(),
            serde_json::json!({ "op": "resume", "thread": "t-drawer" })
        );
        wait_for_client_timeout(peer, started);
        let mut retry = accept_status_request(&listener);
        send_bootstrap_status(&mut retry);
        assert_eq!(read_frame(&mut retry).unwrap()["op"], "watch");
    });

    let (tx, mut rx) = events::channel();
    let _sender = start_with_options(sock, tx.carrying(), RECONNECT_TEST_TIMEOUT, Some(state_path.clone()));
    let mut state = AgentState::new(true);
    run_with_deadline(&mut rx, &tx, Duration::from_secs(10), |ev| {
        state.apply(ev, true);
        state.connected()
    });

    server.join().unwrap();
    let saved = load_saved_thread(Some(&state_path));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(state.connected());
    assert_eq!(state.thread(), Some("t-drawer"));
    assert_eq!(saved.as_deref(), Some("t-drawer"));
    assert!(
        state.error().unwrap_or("").contains("Timed out"),
        "expected timeout warning, got {:?}",
        state.error()
    );
}

#[test]
fn turn_finishing_during_disconnect_lights_done_on_reconnect() {
    let mut state = AgentState::new(true);
    state.apply(
        AgentEvent::Connected {
            status: sample_status(vec!["OpenCode"]),
            resumed: None,
            preserved_thread: None,
            resume_error: None,
        },
        false,
    );
    state.apply(
        AgentEvent::Sent {
            thread: "t-bg".into(),
            turn: 1,
        },
        false,
    );
    state.apply(
        AgentEvent::Message {
            thread: "t-bg".into(),
            turn: 1,
            text: "run".into(),
            origin: None,
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            sender: None,
        },
        false,
    );
    assert_eq!(state.mark(), Mark::Working);

    state.apply(AgentEvent::Disconnected, false);
    assert_eq!(state.mark(), Mark::Idle);

    state.apply(
        AgentEvent::Connected {
            status: sample_status(vec!["OpenCode"]),
            resumed: Some(Box::new(ResumedThread {
                access_source: None,
                current_turn: None,
                needs_history: false,
                suggestion: None,
                parent: None,
                side: None,
                earlier_tasks: Vec::new(),
                effort: None,
                switches: Default::default(),
                thread: "t-bg".into(),
                title: "bg".into(),
                cwd: "/tmp".into(),
                instance: None,
                harness_name: None,
                model: None,
                mode: None,
                working: false,
                session_instance: None,
                pending_move: None,
                moves: Vec::new(),
                turns: vec![Turn {
                    tasks: Vec::new(),
                    started: None,
                    ended: None,
                    from_harness: false,
                    from_wait: false,
                    from_task: false,
                    assignment: false,
                    changes: None,
                    cut_message: None,
                    cut_answer: None,
                    failure: None,
                    retry: None,
                    videos: Vec::new(),
                    steered: Vec::new(),
                    queued: Vec::new(),
                    turn: 1,
                    message: "run".into(),
                    sender: None,
                    shares: Vec::new(),
                    images: Vec::new(),
                    documents: Vec::new(),
                    delegate: None,
                    acts: Vec::new(),
                    thoughts: Vec::new(),
                    compactions: Vec::new(),
                    notes: Vec::new(),
                    requests: Vec::new(),
                    share_requests: Vec::new(),
                    subagents: Vec::new(),
                    mode: None,
                    answer: "finished".into(),
                    state: TurnState::Done,
                }],
            })),
            preserved_thread: None,
            resume_error: None,
        },
        false,
    );
    assert_eq!(state.mark(), Mark::Done);
}

#[test]
fn terminal_turn_never_displays_unfinished_act_as_working() {
    let working_act = Act {
        generated_image: None,
        viewed_images: Vec::new(),
        id: "a1".into(),
        kind: "command".into(),
        title: "sleep 10".into(),
        state: ActState::Working,
        detail: None,
        at: None,
        seq: None,
        cut_bytes: None,
    };
    let pending_act = Act {
        generated_image: None,
        viewed_images: Vec::new(),
        id: "a2".into(),
        kind: "command".into(),
        title: "ls".into(),
        state: ActState::Pending,
        detail: None,
        at: None,
        seq: None,
        cut_bytes: None,
    };
    let stopped_err_act = Act {
        generated_image: None,
        viewed_images: Vec::new(),
        id: "a3".into(),
        kind: "command".into(),
        title: "sleep 45".into(),
        state: ActState::Failed,
        detail: Some("Command interrupted by the user.".into()),
        at: None,
        seq: None,
        cut_bytes: None,
    };
    assert_eq!(
        act_display_status(&TurnState::Working, &working_act),
        ActDisplay {
            label: "Working…",
            tone: ActTone::Active
        }
    );
    assert_eq!(
        act_display_status(&TurnState::Stopped, &working_act),
        ActDisplay {
            label: "Stopped",
            tone: ActTone::Muted
        }
    );
    assert_eq!(
        act_display_status(&TurnState::Stopped, &pending_act),
        ActDisplay {
            label: "Stopped",
            tone: ActTone::Muted
        }
    );
    assert_eq!(
        act_display_status(&TurnState::Stopped, &stopped_err_act),
        ActDisplay {
            label: "Stopped",
            tone: ActTone::Muted
        }
    );
    assert_eq!(
        act_display_status(&TurnState::Interrupted, &working_act),
        ActDisplay {
            label: "Interrupted",
            tone: ActTone::Muted
        }
    );
    assert_eq!(
        act_display_status(&TurnState::Interrupted, &pending_act),
        ActDisplay {
            label: "Interrupted",
            tone: ActTone::Muted
        }
    );
    assert_eq!(
        act_display_status(&TurnState::Failed("err".into()), &working_act),
        ActDisplay {
            label: "Interrupted",
            tone: ActTone::Muted
        }
    );
    assert_eq!(
        act_display_status(&TurnState::Done, &working_act),
        ActDisplay {
            label: "Done",
            tone: ActTone::Muted
        }
    );
}

#[test]
fn preserved_thread_reconnect_unwedges_working_turn_and_keeps_done_memory() {
    let mut state = AgentState::new(true);
    state.apply(
        AgentEvent::Connected {
            status: sample_status(vec!["OpenCode"]),
            resumed: None,
            preserved_thread: None,
            resume_error: None,
        },
        false,
    );
    state.apply(
        AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 1,
        },
        false,
    );
    state.apply(
        AgentEvent::Message {
            thread: "t-1".into(),
            turn: 1,
            text: "slow work".into(),
            origin: None,
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            sender: None,
        },
        false,
    );
    assert!(state.working());
    assert!(
        state.can_send(),
        "while the turn works, Lever takes a message into it or has it wait"
    );

    state.apply(AgentEvent::Disconnected, false);
    assert_eq!(state.mark(), Mark::Idle);

    state.apply(
        AgentEvent::Connected {
            status: sample_status(vec!["OpenCode"]),
            resumed: None,
            preserved_thread: Some("t-1".into()),
            resume_error: Some("Could not load the previous thread right now.".into()),
        },
        false,
    );
    assert_eq!(state.thread(), Some("t-1"));
    assert!(!state.working());
    assert!(state.can_send());
    assert_eq!(state.turns()[0].state, TurnState::Interrupted);

    state.apply(
        AgentEvent::Connected {
            status: sample_status(vec!["OpenCode"]),
            resumed: Some(Box::new(ResumedThread {
                access_source: None,
                current_turn: None,
                needs_history: false,
                suggestion: None,
                parent: None,
                side: None,
                earlier_tasks: Vec::new(),
                effort: None,
                switches: Default::default(),
                thread: "t-1".into(),
                title: "slow".into(),
                cwd: "/tmp".into(),
                instance: None,
                harness_name: None,
                model: None,
                mode: None,
                working: false,
                session_instance: None,
                pending_move: None,
                moves: Vec::new(),
                turns: vec![Turn {
                    tasks: Vec::new(),
                    started: None,
                    ended: None,
                    from_harness: false,
                    from_wait: false,
                    from_task: false,
                    assignment: false,
                    changes: None,
                    cut_message: None,
                    cut_answer: None,
                    failure: None,
                    retry: None,
                    videos: Vec::new(),
                    steered: Vec::new(),
                    queued: Vec::new(),
                    turn: 1,
                    message: "slow work".into(),
                    sender: None,
                    shares: Vec::new(),
                    images: Vec::new(),
                    documents: Vec::new(),
                    delegate: None,
                    acts: Vec::new(),
                    thoughts: Vec::new(),
                    compactions: Vec::new(),
                    notes: Vec::new(),
                    requests: Vec::new(),
                    share_requests: Vec::new(),
                    subagents: Vec::new(),
                    mode: None,
                    answer: "all done".into(),
                    state: TurnState::Done,
                }],
            })),
            preserved_thread: None,
            resume_error: None,
        },
        false,
    );
    assert_eq!(state.mark(), Mark::Done);
    assert_eq!(state.turns()[0].state, TurnState::Done);
}

#[test]
fn missing_saved_thread_starts_fresh_without_adopting_other_thread() {
    let dir = short_temp_dir("cs-lever-missing-saved");
    let sock = dir.join("surface");
    let state_path = dir.join("active-thread");
    save_active_thread(Some(&state_path), Some("t-deleted"));
    let listener = UnixListener::bind(&sock).unwrap();

    let server = std::thread::spawn(move || {
        {
            let (mut peer, _) = listener.accept().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            assert_eq!(read_frame(&mut peer).unwrap(), serde_json::json!({ "version": 1 }));
            peer.write_all(&encode_frame(&serde_json::json!({ "version": 1 })))
                .unwrap();
            assert_eq!(read_frame(&mut peer).unwrap()["op"], "status");
            peer.write_all(&encode_frame(&serde_json::json!({
                "reply": "status",
                "version": "0.1.0",
                "harness_started": false,
                "harnesses": [{ "id": "h1", "name": "OpenCode" }],
                "free_hosted_models": false
            })))
            .unwrap();
            assert_eq!(
                read_frame(&mut peer).unwrap(),
                serde_json::json!({ "op": "resume", "thread": "t-deleted" })
            );
            peer.write_all(&encode_frame(&serde_json::json!({
                "reply": "error",
                "code": "no-thread",
                "message": "There is no thread t-deleted."
            })))
            .unwrap();
            assert_eq!(read_frame(&mut peer).unwrap()["op"], "watch");
        }
        {
            let (mut peer, _) = listener.accept().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            assert_eq!(read_frame(&mut peer).unwrap(), serde_json::json!({ "version": 1 }));
            peer.write_all(&encode_frame(&serde_json::json!({ "version": 1 })))
                .unwrap();
            assert_eq!(read_frame(&mut peer).unwrap()["op"], "status");
            peer.write_all(&encode_frame(&serde_json::json!({
                "reply": "status",
                "version": "0.1.0",
                "harness_started": false,
                "harnesses": [{ "id": "h1", "name": "OpenCode" }],
                "free_hosted_models": false
            })))
            .unwrap();
            assert_eq!(read_frame(&mut peer).unwrap()["op"], "watch");
        }
    });

    let (tx, mut rx) = events::channel();
    let _sender = start_with_options(sock.clone(), tx.carrying(), INIT_DEADLINE, Some(state_path.clone()));
    let mut state = AgentState::new(true);
    let mut connect_count = 0usize;
    run_with_deadline(&mut rx, &tx, Duration::from_secs(5), |ev| {
        let is_conn = matches!(ev, AgentEvent::Connected { .. });
        state.apply(ev, true);
        if is_conn {
            connect_count += 1;
            assert_eq!(state.thread(), None);
        }
        connect_count >= 2
    });

    server.join().unwrap();
    let saved = load_saved_thread(Some(&state_path));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(state.connected());
    assert!(state.can_send());
    assert_eq!(state.thread(), None);
    assert_eq!(saved, None);
}

fn sample_request(id: &str, state: RequestState) -> Request {
    Request {
        id: id.into(),
        act: Some("act-1".into()),
        subagent: None,
        kind: "command".into(),
        title: "echo hi".into(),
        detail: "echo hi".into(),
        path: None,
        answers: vec![
            RequestAnswer {
                answer: "once".into(),
                name: "Allow once".into(),
            },
            RequestAnswer {
                answer: "always".into(),
                name: "Always allow".into(),
            },
            RequestAnswer {
                answer: "no".into(),
                name: "Reject".into(),
            },
        ],
        secret: None,
        choice: None,
        note: None,
        questions: Vec::new(),
        state,
        answer: None,
        sending: None,
    }
}

#[test]
fn a_permission_warning_stays_on_the_choice_and_out_of_the_answer_summary() {
    let mut request = sample_request("r", RequestState::Waiting);
    let label = "Always allow\nA later command could run without asking.";
    request.answers[1].name = label.into();
    assert_eq!(request.answers[1].label(), label);
    request.sending = Some("always".into());
    assert_eq!(
        request_view(&TurnState::Working, &request),
        RequestView::Sending("Always allow".into())
    );
    request.state = RequestState::Answered;
    request.answer = request.sending.take();
    assert_eq!(
        request_view(&TurnState::Done, &request),
        RequestView::Answered("Always allow".into())
    );
}

fn connected_state(drawer_up: bool) -> AgentState {
    let mut state = AgentState::new(true);
    state.apply(
        AgentEvent::Connected {
            status: sample_status(vec!["OpenCode"]),
            resumed: None,
            preserved_thread: None,
            resume_error: None,
        },
        drawer_up,
    );
    state
}

fn activity(working: &[&str], waiting: &[&str]) -> AgentEvent {
    AgentEvent::Activity {
        working: working.iter().map(ToString::to_string).collect(),
        waiting: waiting.iter().map(ToString::to_string).collect(),
    }
}

#[test]
fn parses_requests_modes_and_activity() {
    assert_eq!(
        parse_agent_event(&serde_json::json!({
            "event": "request", "thread": "t-1", "turn": 2, "request": "r-1", "act": "act-1",
            "kind": "edit", "title": "Edit notes.txt", "detail": "-old\n+new", "path": "/home/crowbar/notes.txt",
            "answers": [{ "answer": "once", "name": "Allow once" }, { "answer": "no", "name": "Reject" }],
            "state": "waiting"
        })),
        Some(AgentEvent::Request {
            thread: "t-1".into(),
            turn: 2,
            request: Request {
                id: "r-1".into(),
                act: Some("act-1".into()),
                subagent: None,
                kind: "edit".into(),
                title: "Edit notes.txt".into(),
                detail: "-old\n+new".into(),
                path: Some("/home/crowbar/notes.txt".into()),
                answers: vec![
                    RequestAnswer {
                        answer: "once".into(),
                        name: "Allow once".into()
                    },
                    RequestAnswer {
                        answer: "no".into(),
                        name: "Reject".into()
                    },
                ],
                secret: None,
                choice: None,
                note: None,
                questions: Vec::new(),
                state: RequestState::Waiting,
                answer: None,
                sending: None,
            },
        })
    );
    match parse_agent_event(&serde_json::json!({
        "event": "request", "thread": "t-1", "turn": 2, "request": "r-1", "kind": "command",
        "title": "ls", "detail": "ls", "answers": [], "state": "answered", "answer": "always"
    })) {
        Some(AgentEvent::Request { request, .. }) => {
            assert_eq!(request.state, RequestState::Answered);
            assert_eq!(request.answer.as_deref(), Some("always"));
        }
        other => panic!("expected Request, got {other:?}"),
    }
    match parse_agent_event(&serde_json::json!({
        "event": "request", "thread": "t-1", "turn": 2, "request": "r-1", "kind": "command",
        "title": "ls", "detail": "ls", "answers": [], "state": "withdrawn"
    })) {
        Some(AgentEvent::Request { request, .. }) => {
            assert_eq!(request.state, RequestState::Withdrawn);
        }
        other => panic!("expected Request, got {other:?}"),
    }

    match parse_agent_event(&serde_json::json!({
        "reply": "resumed", "thread": "t-1", "title": "", "cwd": "/tmp", "mode": "full-access",
        "working": true,
        "turns": [{
            "turn": 1, "message": "hi", "answer": "", "state": "working", "mode": "ask-first",
            "acts": [], "notes": [],
            "requests": [{ "request": "r-9", "kind": "command", "title": "id", "detail": "id",
                           "answers": [{ "answer": "once", "name": "Allow once" }], "state": "waiting" }]
        }, { "turn": 2, "message": "old", "answer": "", "state": "done", "acts": [], "notes": [] }]
    })) {
        Some(AgentEvent::Resumed(r)) => {
            assert_eq!(r.mode.as_deref(), Some("full-access"));
            assert_eq!(r.turns[0].mode.as_deref(), Some("ask-first"));
            assert_eq!(r.turns[0].requests.len(), 1);
            assert_eq!(r.turns[0].requests[0].id, "r-9");
            assert_eq!(r.turns[1].mode, None);
            assert!(r.turns[1].requests.is_empty());
        }
        other => panic!("expected Resumed, got {other:?}"),
    }

    assert_eq!(
        parse_agent_event(&serde_json::json!({
            "event": "thread-updated", "thread": "t-1", "mode": "plan"
        })),
        Some(AgentEvent::ThreadUpdated {
            access_source: None,
            model: None,
            effort: None,
            switches: Default::default(),
            cwd: None,
            thread: "t-1".into(),
            instance: None,
            session_instance: None,
            harness_name: None,
            pending_move: None,
            title: None,
            mode: Some("plan".into())
        })
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({
            "reply": "models", "supported": true, "models": [{ "id": "stub/stub-1", "name": "Stub One" }],
            "default": "stub/stub-1", "free_hosted_models": false,
            "modes": [{ "id": "ask-first", "name": "Ask first" }, { "id": "full-access", "name": "Full access" },
                      { "id": "plan", "name": "Plan" }]
        })),
        Some(AgentEvent::Offer(Offer {
            instance: None,
            supported: true,
            models: vec![ModelInfo {
                auto_unavailable: false,
                id: "stub/stub-1".into(),
                name: "Stub One".into(),
                provider: None,
                provider_name: None,
                starred: false,
                added: false,
                switches: Default::default(),
            }],
            default_model: Some("stub/stub-1".into()),
            free_hosted_models: false,
            steering: false,
            access_source: None,
            requires_mode: false,
            modes: vec![
                ModeInfo {
                    id: "ask-first".into(),
                    name: "Ask first".into()
                },
                ModeInfo {
                    id: "full-access".into(),
                    name: "Full access".into()
                },
                ModeInfo {
                    id: "plan".into(),
                    name: "Plan".into()
                },
            ],
        }))
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({ "reply": "models", "supported": false, "models": [] })),
        Some(AgentEvent::Offer(Offer::default()))
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({ "reply": "mode-set", "thread": "t-1", "mode": "full-access" })),
        Some(AgentEvent::ModeSet {
            thread: "t-1".into(),
            mode: "full-access".into()
        })
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({ "reply": "default-mode", "mode": "full-access" })),
        Some(AgentEvent::DefaultMode("full-access".into()))
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({ "reply": "activity", "working": ["t-1"], "waiting": [] })),
        Some(AgentEvent::Activity {
            working: vec!["t-1".into()],
            waiting: Vec::new()
        })
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({ "event": "activity", "working": [], "waiting": ["t-2"] })),
        Some(AgentEvent::Activity {
            working: Vec::new(),
            waiting: vec!["t-2".into()]
        })
    );
}

#[test]
fn a_request_after_its_turn_is_answered_and_stop_withdraws_it() {
    let mut state = connected_state(true);
    state.apply(
        AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 1,
        },
        true,
    );
    state.apply(
        AgentEvent::Message {
            thread: "t-1".into(),
            turn: 1,
            text: "run".into(),
            origin: None,
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            sender: None,
        },
        true,
    );
    state.apply(
        AgentEvent::Done {
            thread: "t-1".into(),
            turn: 1,
        },
        true,
    );
    assert!(!state.can_stop(), "nothing works and nothing waits");

    state.apply(
        AgentEvent::Request {
            thread: "t-1".into(),
            turn: 1,
            request: sample_request("r-1", RequestState::Waiting),
        },
        true,
    );
    assert_eq!(
        request_view(&state.turns()[0].state, &state.turns()[0].requests[0]),
        RequestView::Waiting
    );
    assert!(state.waiting());
    assert!(state.can_stop(), "Stop withdraws what waits");
    assert_eq!(state.current_turn(), None, "Stop names no turn: none works");
    assert_eq!(state.begin_answer("r-1", "once").as_deref(), Some("t-1"));
}

#[test]
fn a_request_waits_then_is_answered_or_withdrawn() {
    let mut state = connected_state(true);
    state.apply(
        AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 1,
        },
        true,
    );
    state.apply(
        AgentEvent::Message {
            thread: "t-1".into(),
            turn: 1,
            text: "run".into(),
            origin: None,
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            sender: None,
        },
        true,
    );
    assert!(!state.apply(
        AgentEvent::Request {
            thread: "t-other".into(),
            turn: 1,
            request: sample_request("r-x", RequestState::Waiting),
        },
        true,
    ));
    assert!(state.apply(
        AgentEvent::Request {
            thread: "t-1".into(),
            turn: 1,
            request: sample_request("r-1", RequestState::Waiting),
        },
        true,
    ));
    assert!(state.waiting());
    assert_eq!(state.mark(), Mark::Waiting);
    assert_eq!(
        request_view(&state.turns()[0].state, &state.turns()[0].requests[0]),
        RequestView::Waiting
    );

    assert_eq!(state.begin_answer("r-1", "never"), None);
    assert_eq!(state.begin_answer("r-1", "once").as_deref(), Some("t-1"));
    assert_eq!(
        request_view(&state.turns()[0].state, &state.turns()[0].requests[0]),
        RequestView::Sending("Allow once".into())
    );
    assert_eq!(state.begin_answer("r-1", "no"), None);
    state.apply(
        AgentEvent::Error {
            code: "no-request".into(),
            message: "No such request.".into(),
            request: None,
        },
        true,
    );
    assert_eq!(state.turns()[0].requests[0].sending, None);
    assert_eq!(state.error(), Some("That request no longer waits for an answer."));
    assert_eq!(state.begin_answer("r-1", "once").as_deref(), Some("t-1"));

    let mut answered = sample_request("r-1", RequestState::Answered);
    answered.answer = Some("once".into());
    state.apply(
        AgentEvent::Request {
            thread: "t-1".into(),
            turn: 1,
            request: answered,
        },
        true,
    );
    assert_eq!(state.turns()[0].requests.len(), 1);
    assert_eq!(
        request_view(&state.turns()[0].state, &state.turns()[0].requests[0]),
        RequestView::Answered("Allow once".into())
    );
    assert!(!state.waiting());
    assert_eq!(state.mark(), Mark::Working);
    assert_eq!(state.begin_answer("r-1", "once"), None);

    state.apply(
        AgentEvent::Request {
            thread: "t-1".into(),
            turn: 1,
            request: sample_request("r-2", RequestState::Waiting),
        },
        true,
    );
    assert_eq!(state.mark(), Mark::Waiting);
    state.apply(
        AgentEvent::Request {
            thread: "t-1".into(),
            turn: 1,
            request: sample_request("r-2", RequestState::Withdrawn),
        },
        true,
    );
    assert_eq!(
        request_view(&state.turns()[0].state, &state.turns()[0].requests[1]),
        RequestView::Withdrawn
    );
    assert_eq!(state.mark(), Mark::Working);

    let waiting = sample_request("r-3", RequestState::Waiting);
    assert_eq!(request_view(&TurnState::Interrupted, &waiting), RequestView::Withdrawn);
    assert_eq!(request_view(&TurnState::Working, &waiting), RequestView::Waiting);
    assert_eq!(request_view(&TurnState::Done, &waiting), RequestView::Waiting);
    assert_eq!(request_view(&TurnState::Stopped, &waiting), RequestView::Waiting);

    assert_eq!(
        RequestAnswer {
            answer: "no".into(),
            name: " ".into()
        }
        .label(),
        "Refuse"
    );
}

#[test]
fn a_request_comes_back_with_its_thread_after_a_restart() {
    let mut state = AgentState::new(true);
    state.apply(
        AgentEvent::Connected {
            status: sample_status(vec!["OpenCode"]),
            resumed: Some(Box::new(ResumedThread {
                access_source: None,
                current_turn: None,
                needs_history: false,
                suggestion: None,
                parent: None,
                side: None,
                earlier_tasks: Vec::new(),
                effort: None,
                switches: Default::default(),
                thread: "t-1".into(),
                title: "Waits".into(),
                cwd: "/tmp".into(),
                instance: None,
                harness_name: None,
                model: None,
                mode: Some("ask-first".into()),
                working: true,
                session_instance: None,
                pending_move: None,
                moves: Vec::new(),
                turns: vec![Turn {
                    tasks: Vec::new(),
                    started: None,
                    ended: None,
                    from_harness: false,
                    from_wait: false,
                    from_task: false,
                    assignment: false,
                    changes: None,
                    cut_message: None,
                    cut_answer: None,
                    failure: None,
                    retry: None,
                    videos: Vec::new(),
                    steered: Vec::new(),
                    queued: Vec::new(),
                    turn: 1,
                    message: "run".into(),
                    sender: None,
                    shares: Vec::new(),
                    images: Vec::new(),
                    documents: Vec::new(),
                    delegate: None,
                    acts: Vec::new(),
                    thoughts: Vec::new(),
                    compactions: Vec::new(),
                    notes: Vec::new(),
                    requests: vec![sample_request("r-1", RequestState::Waiting)],
                    share_requests: Vec::new(),
                    subagents: Vec::new(),
                    mode: Some("ask-first".into()),
                    answer: String::new(),
                    state: TurnState::Working,
                }],
            })),
            preserved_thread: None,
            resume_error: None,
        },
        false,
    );
    assert!(state.waiting());
    assert_eq!(state.mark(), Mark::Waiting);
    assert_eq!(state.mode(), Some("ask-first"));
    assert!(!state.on_drawer_opened());
    assert_eq!(state.mark(), Mark::Waiting);
    assert!(state.mode_locked());
}

#[test]
fn the_mark_follows_activity_waiting_over_working_over_done() {
    let mut state = connected_state(false);
    assert_eq!(state.mark(), Mark::Idle);

    state.apply(activity(&[], &[]), false);
    assert_eq!(state.mark(), Mark::Idle);

    assert!(state.apply(activity(&["t-term"], &[]), false));
    assert_eq!(state.mark(), Mark::Working);
    assert!(state.can_send());

    state.apply(activity(&["t-term"], &["t-term"]), false);
    assert_eq!(state.mark(), Mark::Waiting);
    assert!(!state.on_drawer_opened());
    assert_eq!(state.mark(), Mark::Waiting);
    assert!(!state.on_drawer_closed());
    assert_eq!(state.mark(), Mark::Waiting);

    state.apply(activity(&["t-term"], &[]), false);
    assert_eq!(state.mark(), Mark::Working);
    state.apply(activity(&[], &[]), false);
    assert_eq!(state.mark(), Mark::Done);
    assert!(state.on_drawer_opened());
    assert_eq!(state.mark(), Mark::Idle);

    state.apply(activity(&["t-term"], &[]), true);
    assert_eq!(state.mark(), Mark::Working);
    state.apply(activity(&[], &[]), true);
    assert_eq!(state.mark(), Mark::Idle);

    state.apply(activity(&["t-a"], &[]), false);
    state.apply(activity(&[], &[]), false);
    assert_eq!(state.mark(), Mark::Done);
    state.apply(activity(&["t-b"], &[]), false);
    assert_eq!(state.mark(), Mark::Working);

    state.apply(
        AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 1,
        },
        false,
    );
    state.apply(
        AgentEvent::Message {
            thread: "t-1".into(),
            turn: 1,
            text: "run".into(),
            origin: None,
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            sender: None,
        },
        false,
    );
    state.apply(activity(&["t-b", "t-1"], &[]), false);
    state.apply(
        AgentEvent::Request {
            thread: "t-1".into(),
            turn: 1,
            request: sample_request("r-1", RequestState::Waiting),
        },
        false,
    );
    assert_eq!(state.mark(), Mark::Working);
    state.apply(activity(&["t-b", "t-1"], &["t-1"]), false);
    assert_eq!(state.mark(), Mark::Waiting);

    state.apply(AgentEvent::Disconnected, false);
    assert_eq!(state.mark(), Mark::Idle);
    assert!(state.working_threads().is_empty() && state.waiting_threads().is_empty());
}

#[test]
fn the_mark_overlay_shows_waiting_over_a_fullscreen_window() {
    let snap = compositor::Snapshot {
        workspace: 1,
        connected: true,
        locked: false,
        clients: vec![compositor::Client {
            agent: false,
            address: "0x1".into(),
            class: "foot".into(),
            title: "foot".into(),
            workspace: compositor::Workspace { id: 1 },
            attention: false,
            fullscreen: true,
            placement: Default::default(),
            minimized: false,
            output: "Virtual-1".into(),
            thread: None,
        }],
        ..Default::default()
    };
    assert_eq!(
        fullscreen_mark_overlay_output(Mark::Waiting, None, &snap, false).as_deref(),
        Some("Virtual-1")
    );
    assert_eq!(fullscreen_mark_overlay_output(Mark::Waiting, None, &snap, true), None);
    assert_eq!(Mark::Waiting.label(), "waiting");
    assert_eq!(serde_json::to_value(Mark::Waiting).unwrap(), "waiting");
}

#[test]
fn a_thread_keeps_its_mode_and_the_drawer_picks_one() {
    let mut state = connected_state(true);
    assert_eq!(state.default_mode(), Some("ask-first"));
    assert_eq!(state.thread(), None);
    assert_eq!(state.shown_mode().as_deref(), Some("ask-first"));

    assert!(state.ask_offer());
    assert!(state.modes_loading());
    state.apply(
        AgentEvent::Offer(Offer {
            instance: None,
            modes: vec![
                ModeInfo {
                    id: "ask-first".into(),
                    name: "Ask first".into(),
                },
                ModeInfo {
                    id: "full-access".into(),
                    name: "Full access".into(),
                },
                ModeInfo {
                    id: "plan".into(),
                    name: "Plan".into(),
                },
            ],
            ..Default::default()
        }),
        true,
    );
    assert!(!state.modes_loading());
    assert_eq!(state.modes().len(), 3);

    assert_eq!(state.pick_mode("plan"), ModePick::Pending);
    assert_eq!(state.shown_mode().as_deref(), Some("plan"));
    state.apply(
        AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 1,
        },
        true,
    );
    assert_eq!(state.mode(), Some("plan"));
    assert_eq!(state.pending_mode(), None);
    state.apply(
        AgentEvent::Message {
            thread: "t-1".into(),
            turn: 1,
            text: "plan it".into(),
            origin: None,
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            sender: None,
        },
        true,
    );
    assert!(state.mode_locked());
    assert_eq!(state.pick_mode("full-access"), ModePick::Refused);
    state.apply(
        AgentEvent::Done {
            thread: "t-1".into(),
            turn: 1,
        },
        true,
    );
    assert_eq!(
        state.pick_mode("full-access"),
        ModePick::SetThread {
            thread: "t-1".into(),
            mode: "full-access".into()
        }
    );
    state.apply(
        AgentEvent::ModeSet {
            thread: "t-1".into(),
            mode: "full-access".into(),
        },
        true,
    );
    assert_eq!(state.mode(), Some("full-access"));
    state.apply(
        AgentEvent::ThreadUpdated {
            access_source: None,
            model: None,
            effort: None,
            switches: Default::default(),
            cwd: None,
            thread: "t-1".into(),
            instance: None,
            session_instance: None,
            harness_name: None,
            pending_move: None,
            title: Some("Plan".into()),
            mode: None,
        },
        true,
    );
    assert_eq!(state.mode(), Some("full-access"));
    assert_eq!(state.title(), Some("Plan"));
    state.apply(
        AgentEvent::ThreadUpdated {
            access_source: None,
            model: None,
            effort: None,
            switches: Default::default(),
            cwd: None,
            thread: "t-1".into(),
            instance: None,
            session_instance: None,
            harness_name: None,
            pending_move: None,
            title: None,
            mode: Some("plan".into()),
        },
        true,
    );
    assert_eq!(state.mode(), Some("plan"));
    assert_eq!(state.title(), Some("Plan"));
    state.apply(
        AgentEvent::ModeSet {
            thread: "t-2".into(),
            mode: "ask-first".into(),
        },
        true,
    );
    assert_eq!(state.mode(), Some("plan"));

    state.apply(AgentEvent::DefaultMode("full-access".into()), true);
    assert_eq!(state.default_mode(), Some("full-access"));
    let mut status = sample_status(vec!["OpenCode"]);
    status.default_mode = None;
    state.apply(AgentEvent::Status(status), true);
    assert_eq!(state.default_mode(), Some("full-access"));

    state.apply(
        AgentEvent::Resumed(ResumedThread {
            access_source: None,
            current_turn: None,
            needs_history: false,
            suggestion: None,
            parent: None,
            side: None,
            earlier_tasks: Vec::new(),
            effort: None,
            switches: Default::default(),
            thread: "t-2".into(),
            title: String::new(),
            cwd: "/tmp".into(),
            instance: None,
            harness_name: None,
            model: None,
            mode: Some("ask-first".into()),
            working: false,
            session_instance: None,
            pending_move: None,
            moves: Vec::new(),
            turns: Vec::new(),
        }),
        true,
    );
    assert_eq!(state.mode(), Some("ask-first"));

    state.apply(
        AgentEvent::Error {
            code: "no-thread".into(),
            message: String::new(),
            request: None,
        },
        true,
    );
    assert_eq!(state.mode(), None);
    assert_eq!(state.shown_mode().as_deref(), Some("full-access"));
    state.apply(
        AgentEvent::Sent {
            thread: "t-3".into(),
            turn: 1,
        },
        true,
    );
    assert_eq!(state.mode(), Some("full-access"));

    assert!(state.ask_offer());
    state.apply(
        AgentEvent::Error {
            code: "harness-error".into(),
            message: "boom".into(),
            request: None,
        },
        true,
    );
    assert!(!state.modes_loading());
    assert_eq!(
        state.modes_error(),
        Some("Models and modes are not available right now.")
    );
    assert_eq!(state.error(), None);

    assert_eq!(mode_name("full-access", &[]), "Full access");
    assert_eq!(mode_name("plan", state.modes()), "Plan");
}

#[test]
fn request_detail_shows_a_command_as_it_is_and_an_edit_as_a_diff() {
    assert_eq!(
        request_detail_lines("command", "rm -rf build\n+x"),
        vec![
            (DetailLine::Plain, "rm -rf build".to_string()),
            (DetailLine::Plain, "+x".to_string()),
        ]
    );
    assert_eq!(
        request_detail_lines("edit", " keep\n-old line\n+new line\n"),
        vec![
            (DetailLine::Plain, " keep".to_string()),
            (DetailLine::Removed, "-old line".to_string()),
            (DetailLine::Added, "+new line".to_string()),
        ]
    );
    let mut cut: Vec<String> = (0..200).map(|i| format!("-old {i}")).collect();
    cut.push("… 250 more lines taken out".into());
    cut.extend((0..200).map(|i| format!("+new {i}")));
    cut.push("… 250 more lines put in".into());
    let lines = request_detail_lines("edit", &cut.join("\n"));
    assert_eq!(lines.len(), 402);
    assert_eq!(lines[201], (DetailLine::Added, "+new 0".to_string()));
    assert_eq!(lines[401], (DetailLine::Plain, "… 250 more lines put in".to_string()));
    let long: String = (0..450).map(|i| format!("{i}\n")).collect();
    let lines = request_detail_lines("command", &long);
    assert_eq!(lines.len(), 403);
    assert_eq!(lines[402], (DetailLine::Plain, "… 48 more lines".to_string()));
}

#[test]
fn surface_client_watches_answers_and_sets_modes() {
    let dir = short_temp_dir("cs-lever-requests");
    let sock = dir.join("surface");
    let listener = UnixListener::bind(&sock).unwrap();

    let server = std::thread::spawn(move || {
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        assert_eq!(read_frame(&mut peer).unwrap(), serde_json::json!({ "version": 1 }));
        peer.write_all(&encode_frame(&serde_json::json!({ "version": 1 })))
            .unwrap();
        assert_eq!(read_frame(&mut peer).unwrap()["op"], "status");
        peer.write_all(&encode_frame(&serde_json::json!({
            "reply": "status", "version": "0.1.0", "harness_started": false,
            "harnesses": [{ "id": "h1", "name": "OpenCode" }], "free_hosted_models": false,
            "default_mode": "ask-first"
        })))
        .unwrap();
        assert_eq!(read_frame(&mut peer).unwrap()["op"], "list");
        peer.write_all(&encode_frame(&serde_json::json!({ "reply": "list", "threads": [] })))
            .unwrap();
        assert_eq!(read_frame(&mut peer).unwrap(), serde_json::json!({ "op": "watch" }));
        peer.write_all(&encode_frame(&serde_json::json!({
            "reply": "activity", "working": [], "waiting": []
        })))
        .unwrap();
        assert_eq!(
            read_frame(&mut peer).unwrap(),
            serde_json::json!({"op":"list","watch":true})
        );
        peer.write_all(&encode_frame(&serde_json::json!({"reply":"list","threads":[]})))
            .unwrap();
        answer_waits_and_projects(&mut peer);

        let mut catalog = catalog_peer(&listener);
        assert_eq!(read_frame(&mut catalog).unwrap(), serde_json::json!({ "op": "models" }));
        catalog
            .write_all(&encode_frame(&serde_json::json!({
                "reply": "models", "supported": true, "models": [], "default": null,
                "free_hosted_models": false,
                "modes": [{ "id": "ask-first", "name": "Ask first" }, { "id": "full-access", "name": "Full access" }]
            })))
            .unwrap();
        assert_eq!(
            read_frame(&mut peer).unwrap(),
            serde_json::json!({"op":"remember-mode","instance":"work","cwd":"/project","model":"a/model","mode":"plan"})
        );
        peer.write_all(&encode_frame(&serde_json::json!({ "reply": "ok" })))
            .unwrap();
        assert_eq!(
            read_frame(&mut peer).unwrap(),
            serde_json::json!({ "op": "send", "thread": null, "text": "run it", "mode": "full-access" })
        );
        peer.write_all(&encode_frame(
            &serde_json::json!({ "reply": "sent", "thread": "t-1", "turn": 1 }),
        ))
        .unwrap();
        for frame in [
            serde_json::json!({ "event": "activity", "working": ["t-1"], "waiting": [] }),
            serde_json::json!({ "event": "message", "thread": "t-1", "turn": 1, "text": "run it" }),
            serde_json::json!({
                "event": "request", "thread": "t-1", "turn": 1, "request": "r-1", "kind": "command",
                "title": "echo hi", "detail": "echo hi",
                "answers": [{ "answer": "once", "name": "Allow once" }, { "answer": "no", "name": "Reject" }],
                "state": "waiting"
            }),
            serde_json::json!({ "event": "activity", "working": ["t-1"], "waiting": ["t-1"] }),
        ] {
            peer.write_all(&encode_frame(&frame)).unwrap();
        }
        assert_eq!(
            read_frame(&mut peer).unwrap(),
            serde_json::json!({ "op": "answer", "thread": "t-1", "request": "r-1", "answer": "once" })
        );
        peer.write_all(&encode_frame(&serde_json::json!({ "reply": "ok" })))
            .unwrap();
        for frame in [
            serde_json::json!({
                "event": "request", "thread": "t-1", "turn": 1, "request": "r-1", "kind": "command",
                "title": "echo hi", "detail": "echo hi",
                "answers": [{ "answer": "once", "name": "Allow once" }, { "answer": "no", "name": "Reject" }],
                "state": "answered", "answer": "once"
            }),
            serde_json::json!({ "event": "activity", "working": ["t-1"], "waiting": [] }),
            serde_json::json!({ "event": "done", "thread": "t-1", "turn": 1 }),
            serde_json::json!({ "event": "activity", "working": [], "waiting": [] }),
        ] {
            peer.write_all(&encode_frame(&frame)).unwrap();
        }
        assert_eq!(
            read_frame(&mut peer).unwrap(),
            serde_json::json!({ "op": "set-mode", "thread": "t-1", "mode": "ask-first" })
        );
        peer.write_all(&encode_frame(&serde_json::json!({
            "reply": "mode-set", "thread": "t-1", "mode": "ask-first"
        })))
        .unwrap();
        assert_eq!(
            read_frame(&mut peer).unwrap(),
            serde_json::json!({ "op": "set-default-mode", "mode": "full-access" })
        );
        peer.write_all(&encode_frame(
            &serde_json::json!({ "reply": "default-mode", "mode": "full-access" }),
        ))
        .unwrap();
    });

    let (tx, mut rx) = events::channel();
    let sender = start(sock.clone(), tx.carrying());
    let mut state = AgentState::new(true);
    let mut step = 0;
    let mut saw_waiting = false;
    run_with_deadline(&mut rx, &tx, Duration::from_secs(10), |ev| {
        state.apply(ev, false);
        if step == 0 && state.connected() && state.watching() {
            step = 1;
            assert!(state.ask_offer());
            sender.dispatch(AgentCommand::FetchModes {
                scope: state.catalog_scope(),
                instance: None,
                refresh: false,
            });
        } else if step == 1 && !state.modes().is_empty() {
            step = 2;
            assert_eq!(state.pick_mode("full-access"), ModePick::Pending);
            state.set_sending_for_test(true);
            sender.dispatch(AgentCommand::RememberMode {
                instance: "work".into(),
                cwd: Some("/project".into()),
                model: Some("a/model".into()),
                mode: "plan".into(),
            });
            sender.send_message(None, "run it".into(), state.pending_mode().map(str::to_string));
        } else if step == 2 && state.mark() == Mark::Waiting {
            step = 3;
            saw_waiting = true;
            let thread = state.begin_answer("r-1", "once").expect("request waits");
            sender.dispatch(AgentCommand::Answer {
                thread,
                request: "r-1".into(),
                answer: "once".into(),
            });
        } else if step == 3 && state.mark() == Mark::Done {
            step = 4;
            match state.pick_mode("ask-first") {
                ModePick::SetThread { thread, mode } => {
                    sender.dispatch(AgentCommand::SetMode { thread, mode });
                }
                other => panic!("expected SetThread, got {other:?}"),
            }
        } else if step == 4 && state.mode() == Some("ask-first") {
            step = 5;
            sender.dispatch(AgentCommand::SetDefaultMode {
                mode: "full-access".into(),
            });
        }
        step == 5 && state.default_mode() == Some("full-access")
    });

    server.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(saw_waiting);
    assert_eq!(state.thread(), Some("t-1"));
    assert_eq!(state.turns()[0].requests[0].state, RequestState::Answered);
    assert_eq!(state.turns()[0].requests[0].answer.as_deref(), Some("once"));
    assert_eq!(state.mark(), Mark::Done);
}

#[test]
fn a_fresh_shell_restores_the_thread_that_waits_for_the_person() {
    let dir = short_temp_dir("cs-lever-waiting-first");
    let sock = dir.join("surface");
    let listener = UnixListener::bind(&sock).unwrap();
    let server = std::thread::spawn(move || {
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        assert_eq!(read_frame(&mut peer).unwrap(), serde_json::json!({ "version": 1 }));
        peer.write_all(&encode_frame(&serde_json::json!({ "version": 1 })))
            .unwrap();
        assert_eq!(read_frame(&mut peer).unwrap()["op"], "status");
        peer.write_all(&encode_frame(&serde_json::json!({
            "reply": "status", "version": "0.1.0", "harness_started": true,
            "harnesses": [{ "id": "h1", "name": "OpenCode" }], "free_hosted_models": false
        })))
        .unwrap();
        assert_eq!(read_frame(&mut peer).unwrap()["op"], "list");
        peer.write_all(&encode_frame(&serde_json::json!({
            "reply": "list",
            "threads": [
                { "thread": "t-working", "title": "", "cwd": "/tmp", "started": 3, "updated": 4,
                  "turns": 1, "state": "working", "working": true, "waiting": false, "mode": "full-access" },
                { "thread": "t-waiting", "title": "", "cwd": "/tmp", "started": 1, "updated": 2,
                  "turns": 1, "state": "working", "working": true, "waiting": true, "mode": "ask-first" }
            ]
        })))
        .unwrap();
        assert_eq!(
            read_frame(&mut peer).unwrap(),
            serde_json::json!({ "op": "resume", "thread": "t-waiting" })
        );
        peer.write_all(&encode_frame(&serde_json::json!({
            "reply": "resumed", "thread": "t-waiting", "title": "", "cwd": "/tmp", "mode": "ask-first",
            "working": true, "turns": []
        })))
        .unwrap();
        assert_eq!(read_frame(&mut peer).unwrap(), serde_json::json!({ "op": "watch" }));
    });
    let (tx, mut rx) = events::channel();
    let _sender = start(sock.clone(), tx.carrying());
    let mut state = AgentState::new(true);
    run_with_deadline(&mut rx, &tx, Duration::from_secs(5), |ev| {
        state.apply(ev, false);
        state.connected()
    });
    server.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(state.thread(), Some("t-waiting"));
    assert_eq!(state.mode(), Some("ask-first"));
}
fn summary(id: &str, cwd: &str, working: bool) -> ThreadSummary {
    ThreadSummary {
        conversation: false,
        result_on_hold: false,
        decisions: Vec::new(),
        finished: false,
        copy: None,
        side: None,
        order: None,
        last_reply: None,
        fork: None,
        project: None,
        project_choices: Vec::new(),
        parent: None,
        archived: false,
        moved_away: false,
        thread: id.into(),
        title: id.into(),
        cwd: cwd.into(),
        instance: None,
        harness_name: None,
        model: None,
        effort: None,
        mode: None,
        waiting: false,
        pending: Vec::new(),
        queued: false,
        subagents: 0,
        started: 1,
        updated: 2,
        turns: 1,
        state: if working { "working" } else { "done" }.into(),
        working,
        unread: false,
        titling: false,
        closing: None,
    }
}

#[test]
fn thread_changes_keep_ties_and_other_threads_marks_until_the_next_snapshot() {
    let mut s = AgentState::new(true);
    s.set_connected_for_test(true);
    let snapshot = serde_json::json!({"reply":"list","threads":[
        {"thread":"b","updated":2,"order":2,"working":true,"archived":true},
        {"thread":"a","updated":2,"order":1,"working":true}
    ]});
    s.apply(parse_agent_event(&snapshot).unwrap(), false);
    let apply = |s: &mut AgentState, threads, removed, finished| {
        let wire =
            serde_json::json!({"event":"thread-changes","threads":threads,"removed":removed,"finished":finished});
        s.apply(parse_agent_event(&wire).unwrap(), false);
    };
    let ids = |s: &AgentState| s.threads().iter().map(|t| t.thread.clone()).collect::<Vec<_>>();
    apply(
        &mut s,
        serde_json::json!([{"thread":"a","updated":3,"order":1,"unread":true}]),
        vec![],
        true,
    );
    assert_eq!(ids(&s), ["a", "b"]);
    assert!(s.threads()[0].unread);
    assert_eq!(s.mark(), Mark::Working);
    apply(
        &mut s,
        serde_json::json!([
            {"thread":"c","updated":2,"order":3,"waiting":true},
            {"thread":"a","updated":2,"order":1}
        ]),
        vec![],
        false,
    );
    assert_eq!(ids(&s), ["c", "b", "a"]);
    assert!(!s.threads()[2].unread);
    assert_eq!(s.mark(), Mark::Waiting);
    apply(
        &mut s,
        serde_json::json!([{"thread":"b","updated":2,"order":2,"archived":true}]),
        vec!["c"],
        true,
    );
    assert_eq!(ids(&s), ["b", "a"]);
    assert_eq!(s.mark(), Mark::Done);
    s.apply(
        parse_agent_event(&serde_json::json!({"event":"threads","threads":[{"thread":"d"}]})).unwrap(),
        false,
    );
    assert_eq!(ids(&s), ["d"]);
}

#[test]
fn all_threads_drive_the_mark_but_only_the_selected_thread_blocks_the_composer() {
    let mut s = AgentState::new(true);
    s.set_connected_for_test(true);
    s.apply(
        AgentEvent::Threads {
            threads: vec![summary("terminal", "/tmp", true)],
            finished: false,
        },
        false,
    );
    assert_eq!(s.mark(), Mark::Working);
    assert!(s.can_send(), "terminal work must not prevent a second thread");
    s.select_thread(None);
    s.apply(
        AgentEvent::Message {
            thread: "old-subscription".into(),
            turn: 1,
            text: "late".into(),
            origin: None,
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            sender: None,
        },
        true,
    );
    assert!(s.thread().is_none());
    assert!(s.turns().is_empty());
    s.apply(
        AgentEvent::Threads {
            threads: vec![summary("terminal", "/tmp", false)],
            finished: true,
        },
        false,
    );
    assert_eq!(s.mark(), Mark::Done);
    s.on_drawer_opened();
    assert_eq!(s.mark(), Mark::Idle);
    s.apply(
        AgentEvent::Threads {
            threads: vec![summary("a", "/tmp", false), summary("b", "/tmp", true)],
            finished: true,
        },
        false,
    );
    assert_eq!(
        s.mark(),
        Mark::Working,
        "one completion must not hide another working thread"
    );
}

#[test]
fn list_is_one_list_newest_first_and_hides_archived_work_without_losing_the_mark() {
    let mut s = AgentState::new(true);
    s.set_connected_for_test(true);
    let mut archived = summary("hidden", "/archive", true);
    archived.archived = true;
    s.apply(
        AgentEvent::Threads {
            threads: vec![
                summary("new", "/b", false),
                summary("middle", "/a", false),
                summary("old", "/b", false),
                archived,
            ],
            finished: false,
        },
        true,
    );
    assert_eq!(
        s.listed(false).map(|t| t.thread.as_str()).collect::<Vec<_>>(),
        vec!["new", "middle", "old"]
    );
    assert_eq!(s.mark(), Mark::Working);
    s.on_drawer_closed();
    assert!(s.list_view());
    s.select_thread(Some("new".into()));
    s.select_thread(Some("old".into()));
    assert!(s.loading(), "it waits for the history of the thread it shows now");
    s.on_drawer_closed();
    s.on_drawer_opened();
    assert!(!s.list_view());
}

fn announced_deletion(thread: &str, warning: &str) -> AgentEvent {
    super::wire::agent_event_of_event(crowbar_protocol::lever::Event::Deleted {
        thread: thread.into(),
        warning: Some(warning.into()),
    })
    .expect("a deleted event reaches the drawer")
}

#[test]
fn another_threads_deletion_warning_is_not_shown_in_the_drawer() {
    let mut state = connected_state(false);
    state.set_thread_for_test(Some("open".into()));
    state.apply(announced_deletion("elsewhere", "No Model is available."), false);
    assert_eq!(state.error(), None);
    assert_eq!(state.thread(), Some("open"));
}

#[test]
fn the_open_threads_deletion_warning_is_shown_and_the_list_comes_back() {
    let mut state = connected_state(false);
    state.set_thread_for_test(Some("open".into()));
    state.apply(announced_deletion("open", "No Model is available."), false);
    assert_eq!(state.error(), Some("No Model is available."));
    assert_eq!(state.thread(), None);
    assert!(state.list_view());
}

#[test]
fn a_background_archive_does_not_unlock_a_pending_history_read() {
    let mut s = AgentState::new(true);
    s.set_connected_for_test(true);
    s.select_thread(Some("selected".into()));
    s.apply(
        AgentEvent::Lifecycle {
            thread: "background".into(),
            deleted: false,
            warning: None,
            announced: false,
        },
        true,
    );
    assert!(s.loading());
    assert_eq!(s.thread(), Some("selected"));
}

#[test]
fn selecting_new_thread_clears_the_previous_threads_work_and_mode() {
    let mut state = connected_state(false);
    state.set_thread_for_test(Some("working".into()));
    state.set_thread_mark_for_test(Mark::Working);
    state.set_active_turn_for_test(Some(1));
    state.set_mode_for_test(Some("full-access".into()));
    state.set_pending_mode_for_test(Some("plan".into()));
    state.set_default_mode_for_test(Some("ask-first".into()));
    state.apply(activity(&["working"], &["waiting"]), false);
    state.select_thread(None);
    assert!(state.can_send());
    assert!(!state.can_stop());
    assert_eq!(state.shown_mode().as_deref(), Some("ask-first"));
    state.apply(
        AgentEvent::Threads {
            threads: vec![summary("working", "/tmp", true)],
            finished: false,
        },
        false,
    );
    assert_eq!(
        state.mark(),
        Mark::Waiting,
        "list snapshots must not hide a permission request"
    );
}

pub(super) fn harness_instance(id: &str, kind: &str, name: &str) -> crowbar_protocol::lever::HarnessInstanceStatus {
    serde_json::from_value(serde_json::json!({
        "id": id, "kind": kind, "name": name, "program": "harness", "state": "signed-in",
    }))
    .unwrap()
}

#[test]
fn the_picker_starts_with_the_harness_since_two_may_have_models_of_one_provider() {
    let model = |id: &str, name: &str| ModelInfo {
        auto_unavailable: false,
        id: id.into(),
        name: name.into(),
        provider: Some("anthropic".into()),
        provider_name: Some("Anthropic".into()),
        starred: false,
        added: false,
        switches: Default::default(),
    };
    let offer_of = |instance: &str, models: Vec<ModelInfo>| Offer {
        instance: Some(instance.into()),
        models,
        ..offer()
    };
    let mut state = AgentState::new(true);
    state.set_connected_for_test(true);
    state.apply(
        AgentEvent::Instances(InstancesSnapshot {
            copy_retention: Default::default(),
            project_delegation: vec![],
            delegation: Default::default(),
            instances: vec![
                harness_instance("opencode", "opencode", "OpenCode"),
                harness_instance("claude-code", "claude-code", "Claude Code"),
                harness_instance("claude-work", "claude-code", "Claude Work"),
            ],
            new_thread: NewThreadStart::default(),
            last_pick: Default::default(),
            settings_path: None,
            settings_error: None,
            titles: Default::default(),
        }),
        true,
    );
    state.apply(
        AgentEvent::Offer(offer_of(
            "opencode",
            vec![model("anthropic/claude-opus-5-5", "Claude Opus 5.5")],
        )),
        true,
    );
    state.apply(
        AgentEvent::Offer(offer_of(
            "claude-code",
            vec![model("opus", "Opus 5.5"), model("fable", "Fable 5.2")],
        )),
        true,
    );
    let ids = |list: Vec<&crowbar_protocol::lever::HarnessInstanceStatus>| {
        list.iter().map(|inst| inst.config.id.clone()).collect::<Vec<_>>()
    };
    let names = |models: Option<&[ModelInfo]>| models.map(|list| list.iter().map(|m| m.id.clone()).collect::<Vec<_>>());

    assert_eq!(
        ids(state.picker_instances()),
        ["opencode", "claude-code", "claude-work"]
    );
    let starts_on = state.active_instance().map(str::to_string);
    assert!(starts_on.is_some());
    assert_eq!(
        state.picker_instance(None).map(|inst| inst.config.id.clone()),
        starts_on
    );
    assert_eq!(
        state
            .picker_instance(Some("claude-code"))
            .map(|inst| inst.config.id.as_str()),
        Some("claude-code")
    );
    assert_eq!(
        names(state.offer_models("claude-code")),
        Some(vec!["opus".to_string(), "fable".to_string()])
    );
    assert_eq!(
        names(state.offer_models("opencode")),
        Some(vec!["anthropic/claude-opus-5-5".to_string()])
    );
    assert_eq!(names(state.offer_models("claude-work")), None);
    assert_eq!(
        state.picker_instance(Some("gone")).map(|inst| inst.config.id.clone()),
        starts_on
    );

    state.set_thread_for_test(Some("t-1".into()));
    state.set_thread_instance_for_test(Some("claude-code".into()));
    assert_eq!(
        ids(state.picker_instances()),
        ["opencode", "claude-code", "claude-work"]
    );
    assert!(state.picker_offers("claude-code"));
    assert!(state.picker_offers("opencode"));
    assert_eq!(
        state
            .picker_instance(Some("opencode"))
            .map(|inst| inst.config.id.as_str()),
        Some("opencode")
    );
    state.set_sending_for_test(true);
    assert!(state.picker_offers("claude-code"));
    assert!(!state.picker_offers("opencode"));
    assert_eq!(
        state
            .picker_instance(Some("opencode"))
            .map(|inst| inst.config.id.as_str()),
        Some("claude-code")
    );
    state.set_sending_for_test(false);
    state.set_instance_enabled_for_test(1, false);
    assert_eq!(
        ids(state.picker_instances()),
        ["opencode", "claude-code", "claude-work"]
    );
    assert_eq!(
        state.picker_instance(None).map(|inst| inst.config.id.as_str()),
        Some("opencode")
    );
    state.set_thread_for_test(None);
    assert_eq!(ids(state.picker_instances()), ["opencode", "claude-work"]);
    assert!(state.picker_offers("opencode"), "a new thread starts on any of them");
    state.set_thread_for_test(Some("t-1".into()));
    state.set_thread_instance_for_test(Some("removed".into()));
    assert_eq!(
        state.picker_instance(None).map(|inst| inst.config.id.as_str()),
        Some("opencode")
    );
    state.set_instance_enabled_for_test(0, false);
    state.set_instance_enabled_for_test(2, false);
    assert!(state.picker_instance(None).is_none());
}

fn offer() -> Offer {
    let model = |id: &str, name: &str, provider: &str, provider_name: &str| ModelInfo {
        auto_unavailable: false,
        id: id.into(),
        name: name.into(),
        provider: Some(provider.into()),
        provider_name: Some(provider_name.into()),
        starred: false,
        added: false,
        switches: Default::default(),
    };
    Offer {
        instance: None,
        supported: true,
        models: vec![
            model("acme/small", "Small", "acme", "Acme"),
            model("acme/large", "Large", "acme", "Acme"),
            model("other/tiny", "Tiny", "other", "other"),
        ],
        default_model: Some("acme/small".into()),
        free_hosted_models: false,
        steering: false,
        access_source: None,
        requires_mode: false,
        modes: Vec::new(),
    }
}

fn levels(ids: &[&str]) -> Vec<EffortInfo> {
    ids.iter()
        .map(|id| EffortInfo {
            id: (*id).into(),
            name: id.to_uppercase(),
        })
        .collect()
}

#[test]
fn parses_models_with_their_providers_efforts_and_commands() {
    assert_eq!(
        parse_agent_event(&serde_json::json!({
            "reply": "models", "supported": true, "default": "acme/small", "modes": [],
            "models": [
                { "id": "acme/small", "name": "Small", "provider": "acme", "provider_name": "Acme" },
                { "id": "plain", "name": "Plain" },
                { "name": "a Model with no ID" }
            ]
        })),
        Some(AgentEvent::Offer(Offer {
            instance: None,
            supported: true,
            models: vec![
                ModelInfo {
                    auto_unavailable: false,
                    id: "acme/small".into(),
                    name: "Small".into(),
                    provider: Some("acme".into()),
                    provider_name: Some("Acme".into()),
                    starred: false,
                    added: false,
                    switches: Default::default(),
                },
                ModelInfo {
                    auto_unavailable: false,
                    id: "plain".into(),
                    name: "Plain".into(),
                    provider: None,
                    provider_name: None,
                    starred: false,
                    added: false,
                    switches: Default::default(),
                },
            ],
            default_model: Some("acme/small".into()),
            free_hosted_models: false,
            steering: false,
            access_source: None,
            requires_mode: false,
            modes: Vec::new(),
        }))
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({
            "reply": "efforts", "model": "acme/small",
            "efforts": [{ "id": "low", "name": "Low" }, { "id": "default" }]
        })),
        Some(AgentEvent::Efforts {
            instance: None,
            model: "acme/small".into(),
            efforts: vec![
                EffortInfo {
                    id: "low".into(),
                    name: "Low".into()
                },
                EffortInfo {
                    id: "default".into(),
                    name: "default".into()
                },
            ],
        })
    );
    let review = CommandInfo {
        kind: Default::default(),
        name: "review".into(),
        description: "review changes".into(),
        hint: Some("commit, branch, or pr".into()),
    };
    let listed = serde_json::json!([
        { "name": "review", "description": "review changes", "hint": "commit, branch, or pr" }
    ]);
    assert_eq!(
        parse_agent_event(&serde_json::json!({ "reply": "commands", "known": false, "commands": [] })),
        Some(AgentEvent::Commands {
            thread: None,
            instance: None,
            commands: Vec::new(),
            known: false
        })
    );
    assert_eq!(
        parse_agent_event(
            &serde_json::json!({ "reply": "commands", "known": true, "thread": "t-1", "commands": listed })
        ),
        Some(AgentEvent::Commands {
            thread: Some("t-1".into()),
            instance: None,
            commands: vec![review.clone()],
            known: true
        })
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({ "event": "commands", "thread": "t-1", "commands": listed })),
        Some(AgentEvent::Commands {
            thread: Some("t-1".into()),
            instance: None,
            commands: vec![review.clone()],
            known: true
        })
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({ "event": "commands", "commands": listed })),
        Some(AgentEvent::Commands {
            thread: None,
            instance: None,
            commands: vec![review],
            known: true
        })
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({ "reply": "model-set", "thread": "t-1", "model": "acme/large" })),
        Some(AgentEvent::ModelSet {
            thread: "t-1".into(),
            instance: None,
            harness_name: None,
            mode: None,
            model: "acme/large".into()
        })
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({ "reply": "effort-set", "thread": "t-1", "effort": null })),
        Some(AgentEvent::EffortSet {
            thread: "t-1".into(),
            effort: None
        })
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({ "event": "thread-updated", "thread": "t-1", "model": "acme/large" })),
        Some(AgentEvent::ThreadUpdated {
            access_source: None,
            thread: "t-1".into(),
            instance: None,
            session_instance: None,
            harness_name: None,
            pending_move: None,
            title: None,
            cwd: None,
            mode: None,
            model: Some("acme/large".into()),
            effort: None,
            switches: Default::default(),
        })
    );
    assert_eq!(
        parse_agent_event(
            &serde_json::json!({ "event": "thread-updated", "thread": "t-1", "cwd": "/home/crowbar/Projects/demo" })
        ),
        Some(AgentEvent::ThreadUpdated {
            access_source: None,
            thread: "t-1".into(),
            instance: None,
            session_instance: None,
            harness_name: None,
            pending_move: None,
            title: None,
            cwd: Some("/home/crowbar/Projects/demo".into()),
            mode: None,
            model: None,
            effort: None,
            switches: Default::default(),
        })
    );
    assert_eq!(
        parse_agent_event(
            &serde_json::json!({ "reply": "project-made", "thread": "t-1", "cwd": "/home/crowbar/Projects/demo", "created": true })
        ),
        Some(AgentEvent::ProjectMade {
            thread: "t-1".into(),
            cwd: "/home/crowbar/Projects/demo".into(),
            created: true,
        })
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({
            "reply": "dirs",
            "path": "/home/crowbar/Code",
            "home": "/home/crowbar",
            "parent": "/home/crowbar",
            "entries": [{ "name": "demo", "path": "/home/crowbar/Code/demo" }]
        })),
        Some(AgentEvent::Dirs(DirListing {
            identity: None,
            repository: None,
            path: "/home/crowbar/Code".into(),
            home: "/home/crowbar".into(),
            parent: Some("/home/crowbar".into()),
            entries: vec![DirEntry {
                name: "demo".into(),
                path: "/home/crowbar/Code/demo".into()
            }],
        }))
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({ "event": "thread-updated", "thread": "t-1", "effort": null })),
        Some(AgentEvent::ThreadUpdated {
            access_source: None,
            thread: "t-1".into(),
            instance: None,
            session_instance: None,
            harness_name: None,
            pending_move: None,
            title: None,
            cwd: None,
            mode: None,
            model: None,
            effort: Some(None),
            switches: Default::default(),
        })
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({ "event": "thread-updated", "thread": "t-1", "effort": "high" })),
        Some(AgentEvent::ThreadUpdated {
            access_source: None,
            thread: "t-1".into(),
            instance: None,
            session_instance: None,
            harness_name: None,
            pending_move: None,
            title: None,
            cwd: None,
            mode: None,
            model: None,
            effort: Some(Some("high".into())),
            switches: Default::default(),
        })
    );
    let Some(AgentEvent::Resumed(record)) = parse_agent_event(&serde_json::json!({
        "reply": "resumed", "thread": "t-1", "title": "", "cwd": "/", "working": false,
        "model": "acme/small", "effort": "high",
        "turns": [{ "turn": 1, "message": "hi", "answer": "", "state": "done", "started": 100, "ended": 112 }]
    })) else {
        panic!("a record");
    };
    assert_eq!(record.effort.as_deref(), Some("high"));
    assert_eq!((record.turns[0].started, record.turns[0].ended), (Some(100), Some(112)));
    assert_eq!(record.turns[0].elapsed(500), Some(12));
}

#[test]
fn how_long_a_turn_worked_reads_as_seconds_minutes_and_hours() {
    assert_eq!(
        [0, 8, 59, 60, 65, 3599, 3600, 3601, 3725, -3].map(format_elapsed),
        [
            "0s",
            "8s",
            "59s",
            "1m 00s",
            "1m 05s",
            "59m 59s",
            "1h 00m 00s",
            "1h 00m 01s",
            "1h 02m 05s",
            "0s"
        ]
    );
    let mut turn = Turn {
        tasks: Vec::new(),
        turn: 1,
        message: String::new(),
        sender: None,
        shares: Vec::new(),
        images: Vec::new(),
        documents: Vec::new(),
        delegate: None,
        acts: Vec::new(),
        thoughts: Vec::new(),
        compactions: Vec::new(),
        notes: Vec::new(),
        requests: Vec::new(),
        share_requests: Vec::new(),
        subagents: Vec::new(),
        mode: None,
        answer: String::new(),
        state: TurnState::Working,
        started: Some(100),
        ended: None,
        from_harness: false,
        from_wait: false,
        from_task: false,
        assignment: false,
        changes: None,
        cut_message: None,
        cut_answer: None,
        failure: None,
        retry: None,
        videos: Vec::new(),
        steered: Vec::new(),
        queued: Vec::new(),
    };
    assert_eq!(turn.elapsed(130), Some(30));
    turn.state = TurnState::Done;
    assert_eq!(turn.elapsed(130), None);
    turn.ended = Some(104);
    assert_eq!(turn.elapsed(130), Some(4));
    turn.started = None;
    assert_eq!(turn.elapsed(130), None);
}

#[test]
fn the_rail_has_each_provider_once_in_the_harness_s_order() {
    let mut models = offer().models;
    models.push(ModelInfo {
        auto_unavailable: false,
        id: "plain".into(),
        name: "Plain".into(),
        provider: None,
        provider_name: None,
        starred: false,
        added: false,
        switches: Default::default(),
    });
    let rail: Vec<(String, String)> = providers(&models).into_iter().map(|p| (p.id, p.name)).collect();
    assert_eq!(
        rail,
        [
            ("acme".into(), "Acme".into()),
            ("other".into(), "other".into()),
            (String::new(), "Other".into())
        ]
    );
}

#[test]
fn a_thread_s_model_keeps_its_name_while_its_harness_s_offer_is_fetched_again() {
    let mut state = connected_state(true);
    state.set_list_view_for_test(false);
    state.set_thread_for_test(Some("t-1".into()));
    state.set_thread_instance_for_test(Some("claude".into()));
    state.set_model_for_test(Some("opus".into()));
    let mut claude = offer();
    claude.instance = Some("claude".into());
    claude.models = vec![ModelInfo {
        auto_unavailable: false,
        id: "opus".into(),
        name: "Opus 5.5".into(),
        provider: Some("anthropic".into()),
        provider_name: Some("Anthropic".into()),
        starred: false,
        added: false,
        switches: Default::default(),
    }];
    state.apply(AgentEvent::Offer(claude), true);
    assert_eq!(state.model_label("opus"), "Opus 5.5");

    state.apply(
        AgentEvent::FreeModels {
            instance: None,
            enabled: true,
            models_chosen: None,
        },
        true,
    );
    assert!(state.models().is_empty());
    assert_eq!(state.model_label("opus"), "Opus 5.5");
    state.clear_instance_offers_for_test();
    assert_eq!(state.model_label("opus"), "Opus 5.5");
    assert_eq!(state.model_label("gone/model-x"), "model-x");
    assert_eq!(
        state.offered_model_label(Some("claude"), "opus").as_deref(),
        Some("Opus 5.5")
    );
}

#[test]
fn a_cold_model_uses_its_own_saved_name_or_a_readable_id_without_guessing_versions() {
    let mut state = connected_state(true);
    let mut instance = harness_instance("work", "opencode", "Work");
    instance.config.models.added = serde_json::from_value(serde_json::json!([
        {"id":"acme/big-pickle", "name":"My Pickle"},
        {"id":"acme/green-apple", "name":"  "}
    ]))
    .unwrap();
    state.apply(
        AgentEvent::Instances(crowbar_protocol::lever::InstancesSnapshot {
            instances: vec![instance],
            ..Default::default()
        }),
        true,
    );
    assert_eq!(state.model_label_for(Some("work"), "acme/big-pickle"), "My Pickle");
    assert_eq!(state.model_label_for(Some("other"), "acme/big-pickle"), "Big Pickle");
    assert_eq!(state.model_label_for(Some("work"), "acme/green-apple"), "Green Apple");
    for id in [
        "GPT-6.1",
        "scribe-pro-3-2",
        "x-alpha",
        "beta--alpha",
        "été-test",
        "nested/id",
        "foo/",
    ] {
        assert_eq!(state.model_label(&format!("acme/{id}")), id);
    }
    assert_eq!(state.model_label("acme/"), "acme/");
}

#[test]
fn a_model_can_use_the_catalogue_spelling_of_its_bare_versioned_id() {
    let mut state = connected_state(true);
    let mut catalogue = offer();
    catalogue.instance = Some("other".into());
    catalogue.models[0].id = "acme/scribe-pro-3-2".into();
    catalogue.models[0].name = "Scribe Pro 3.2".into();
    catalogue.models[1].id = "acme/lab-pro-3-2".into();
    catalogue.models[1].name = "Custom name".into();
    state.apply(AgentEvent::Offer(catalogue.clone()), true);
    assert_eq!(state.model_label_for(Some("work"), "scribe-pro-3-2"), "Scribe Pro 3.2");
    assert_eq!(state.model_label_for(Some("work"), "lab-pro-3-2"), "lab-pro-3-2");
    assert_eq!(
        state.model_label_for(Some("work"), "personal/scribe-pro-3-2"),
        "scribe-pro-3-2"
    );
    let mut own = offer();
    own.instance = Some("work".into());
    own.models[0].id = "scribe-pro-3-2".into();
    own.models[0].name = "My Model".into();
    state.apply(AgentEvent::Offer(own), true);
    state.apply(AgentEvent::Offer(catalogue), true);
    assert_eq!(state.model_label_for(Some("work"), "scribe-pro-3-2"), "My Model");
    state.clear_instance_offers_for_test();
    assert_eq!(state.model_label_for(Some("work"), "scribe-pro-3-2"), "My Model");
}

#[test]
fn a_new_thread_starts_with_the_model_and_effort_last_picked() {
    let mut state = connected_state(true);
    state.set_list_view_for_test(false);
    assert_eq!(state.shown_model(), None);
    state.apply(AgentEvent::Offer(offer()), true);
    assert!(state.offer_known());
    assert_eq!(state.shown_model().as_deref(), Some("acme/small"));
    assert_eq!((state.new_thread_model(), state.shown_effort()), (None, None));
    assert_eq!(state.model_label("acme/large"), "Large");
    assert_eq!(state.model_label("gone/model-x"), "model-x");

    assert_eq!(state.pick_model("other/tiny"), SettingPick::Pending);
    assert_eq!(state.shown_model().as_deref(), Some("other/tiny"));
    state.apply(
        AgentEvent::Efforts {
            instance: None,
            model: "other/tiny".into(),
            efforts: levels(&["low", "high"]),
        },
        true,
    );
    assert_eq!(state.pick_effort("high"), SettingPick::Pending);
    assert_eq!(state.shown_effort().as_deref(), Some("high"));
    assert_eq!(state.effort_label(Some("other/tiny"), "high"), "HIGH");
    assert_eq!(state.effort_label(Some("acme/small"), "xhigh"), "Xhigh");
    assert_eq!(
        (state.last_model(), state.last_effort()),
        (Some("other/tiny"), Some("high"))
    );

    assert_eq!(
        (
            state.new_thread_model().as_deref(),
            state.new_thread_effort().as_deref()
        ),
        (Some("other/tiny"), Some("high"))
    );
    state.apply(
        AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 1,
        },
        true,
    );
    assert_eq!((state.model(), state.effort()), (Some("other/tiny"), Some("high")));
    assert_eq!(
        (
            state.pending_model().map(str::to_string),
            state.pending_effort().map(str::to_string)
        ),
        (None, None)
    );

    state.apply(
        AgentEvent::Message {
            thread: "t-1".into(),
            turn: 1,
            text: "hi".into(),
            origin: None,
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            sender: None,
        },
        true,
    );
    state.apply(
        AgentEvent::Done {
            thread: "t-1".into(),
            turn: 1,
        },
        true,
    );
    state.select_thread(None);
    assert_eq!(
        (state.shown_model().as_deref(), state.shown_effort().as_deref()),
        (Some("other/tiny"), Some("high"))
    );
    assert_eq!(state.pick_model("acme/large"), SettingPick::Pending);
    assert_eq!(
        (state.shown_effort(), state.last_effort().map(str::to_string)),
        (None, None)
    );

    state.select_thread(None);
    state.set_last_model_for_test(Some("gone/model".into()));
    assert_eq!(state.new_thread_model(), None);
    assert_eq!(state.shown_model().as_deref(), Some("acme/small"));
}

#[test]
fn a_thread_shows_its_model_and_effort_as_soon_as_lever_says_them() {
    let mut state = connected_state(true);
    state.apply(AgentEvent::Offer(offer()), true);
    state.apply(
        AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 1,
        },
        true,
    );
    state.apply(
        AgentEvent::Message {
            thread: "t-1".into(),
            turn: 1,
            text: "hi".into(),
            origin: None,
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            sender: None,
        },
        true,
    );
    let told = |model: Option<&str>, effort: Option<Option<&str>>| AgentEvent::ThreadUpdated {
        access_source: None,
        thread: "t-1".into(),
        instance: None,
        session_instance: None,
        harness_name: None,
        pending_move: None,
        title: None,
        cwd: None,
        mode: None,
        model: model.map(str::to_string),
        effort: effort.map(|e| e.map(str::to_string)),
        switches: Default::default(),
    };
    assert!(state.apply(told(Some("acme/large"), None), true));
    assert_eq!(state.shown_model().as_deref(), Some("acme/large"));
    assert!(state.apply(told(None, Some(Some("high"))), true));
    assert_eq!(state.shown_effort().as_deref(), Some("high"));
    assert!(
        !state.apply(told(Some("acme/large"), Some(Some("high"))), true),
        "nothing changed"
    );
    assert!(state.apply(told(None, Some(None)), true));
    assert_eq!(state.shown_effort(), None);
    let other = AgentEvent::ThreadUpdated {
        access_source: None,
        thread: "t-2".into(),
        instance: None,
        session_instance: None,
        harness_name: None,
        pending_move: None,
        title: None,
        cwd: None,
        mode: None,
        model: Some("other/tiny".into()),
        effort: None,
        switches: Default::default(),
    };
    assert!(!state.apply(other, true));

    state.push_thread_for_test(summary("t-1", "/home/crowbar", false));
    assert!(state.apply(
        AgentEvent::ProjectMade {
            thread: "t-1".into(),
            cwd: "/home/crowbar/Projects/demo".into(),
            created: true,
        },
        true,
    ));
    assert_eq!(state.cwd(), Some("/home/crowbar/Projects/demo"));
    assert_eq!(state.threads()[0].cwd, "/home/crowbar/Projects/demo");
    assert!(state.apply(
        AgentEvent::ThreadUpdated {
            access_source: None,
            thread: "t-1".into(),
            instance: None,
            session_instance: None,
            harness_name: None,
            pending_move: None,
            title: None,
            cwd: Some("/home/crowbar/Code/demo".into()),
            mode: None,
            model: None,
            effort: None,
            switches: Default::default(),
        },
        true,
    ));
    assert_eq!(state.cwd(), Some("/home/crowbar/Code/demo"));
    assert_eq!(state.threads()[0].cwd, "/home/crowbar/Code/demo");

    assert_eq!(state.pick_model("other/tiny"), SettingPick::Refused);
    assert_eq!(state.pick_effort("low"), SettingPick::Refused);
    state.apply(
        AgentEvent::Done {
            thread: "t-1".into(),
            turn: 1,
        },
        true,
    );
    assert!(state.turns()[0].ended.is_some() && state.turns()[0].started.is_some());
    assert_eq!(
        state.pick_model("other/tiny"),
        SettingPick::SetThread {
            thread: "t-1".into(),
            instance: None,
            value: "other/tiny".into()
        }
    );
    assert_eq!(
        state.shown_model().as_deref(),
        Some("acme/large"),
        "until Lever says it took it"
    );
    assert!(state.apply(
        AgentEvent::ModelSet {
            thread: "t-1".into(),
            instance: None,
            harness_name: None,
            mode: None,
            model: "other/tiny".into()
        },
        true
    ));
    assert_eq!(
        state.pick_effort("low"),
        SettingPick::SetThread {
            thread: "t-1".into(),
            instance: None,
            value: "low".into()
        }
    );
    assert!(state.apply(
        AgentEvent::EffortSet {
            thread: "t-1".into(),
            effort: Some("low".into())
        },
        true
    ));
    assert_eq!(state.shown_effort().as_deref(), Some("low"));

    state.apply(
        AgentEvent::Error {
            code: "invalid-effort".into(),
            message: "x".into(),
            request: None,
        },
        true,
    );
    assert_eq!(state.error(), Some("This thread's Model does not offer that effort."));
    state.apply(
        AgentEvent::Error {
            code: "invalid-model".into(),
            message: "x".into(),
            request: None,
        },
        true,
    );
    assert_eq!(state.error(), Some("The Agent does not offer that Model."));
}

#[test]
fn a_message_refused_for_its_threads_access_asks_for_a_choice_and_a_refused_mode_does_not() {
    let mut state = connected_state(true);
    state.apply(
        AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 1,
        },
        true,
    );
    for (sending, shown) in [
        (true, "Choose access from the available modes before sending."),
        (false, "The Agent does not offer that mode."),
    ] {
        let request = sending.then(|| state.begin_sending("Go on", None));
        state.apply(
            AgentEvent::Error {
                code: "invalid-mode".into(),
                message: "x".into(),
                request,
            },
            true,
        );
        assert_eq!(state.error(), Some(shown));
    }
}

#[test]
fn a_thread_has_the_commands_its_session_named_and_else_the_harness_s() {
    let named = |name: &str| CommandInfo {
        kind: Default::default(),
        name: name.into(),
        description: String::new(),
        hint: None,
    };
    let mut state = connected_state(true);
    assert!(state.harness_commands().is_empty());
    assert!(!state.apply(
        AgentEvent::Commands {
            thread: None,
            instance: None,
            commands: Vec::new(),
            known: false
        },
        true
    ));
    assert!(state.apply(
        AgentEvent::Commands {
            thread: None,
            instance: None,
            commands: vec![named("review")],
            known: true
        },
        true
    ));
    assert_eq!(state.harness_commands(), [named("review")]);
    state.apply(
        AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 1,
        },
        true,
    );
    assert!(!state.apply(
        AgentEvent::Commands {
            thread: Some("t-2".into()),
            instance: None,
            commands: vec![named("deploy")],
            known: true
        },
        true
    ));
    assert_eq!(state.harness_commands(), [named("review")]);
    assert!(state.apply(
        AgentEvent::Commands {
            thread: Some("t-1".into()),
            instance: None,
            commands: vec![named("deploy")],
            known: true
        },
        true
    ));
    assert_eq!(state.harness_commands(), [named("deploy")]);
    state.apply(
        AgentEvent::Message {
            thread: "t-1".into(),
            turn: 1,
            text: "hi".into(),
            origin: None,
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            sender: None,
        },
        true,
    );
    state.apply(
        AgentEvent::Done {
            thread: "t-1".into(),
            turn: 1,
        },
        true,
    );
    state.select_thread(None);
    assert_eq!(state.harness_commands(), [named("review")]);
}

fn catalog_peer(listener: &UnixListener) -> UnixStream {
    let mut peer = accept_in_time(listener);
    let version = serde_json::json!({"version":1});
    assert_eq!(read_frame(&mut peer).unwrap(), version);
    peer.write_all(&encode_frame(&version)).unwrap();
    peer
}

#[test]
fn changing_folders_disconnects_the_old_lookup_and_skips_its_queued_efforts() {
    use serde_json::json;
    let dir = short_temp_dir("cs-recheck");
    let socket = dir.join("surface");
    let listener = UnixListener::bind(&socket).unwrap();
    let (tx, mut rx) = events::channel();
    let sender = start(socket, tx.carrying());
    let mut peer = accept_status_request(&listener);
    send_bootstrap_status(&mut peer);
    assert_eq!(read_frame(&mut peer).unwrap()["op"], "list");
    peer.write_all(&encode_frame(&json!({"reply":"list","threads":[]})))
        .unwrap();
    answer_watches(&mut peer);
    let old = CatalogScope {
        cwd: Some("/work/Old".into()),
        epoch: 1,
        hidden_project_model: None,
    };
    let current = CatalogScope {
        cwd: Some("/work/New".into()),
        epoch: 2,
        hidden_project_model: None,
    };
    let models = |scope| AgentCommand::FetchModes {
        scope,
        instance: None,
        refresh: false,
    };
    sender.dispatch(models(old.clone()));
    let mut first = catalog_peer(&listener);
    assert_eq!(read_frame(&mut first).unwrap()["cwd"], "/work/Old");
    sender.dispatch(AgentCommand::FetchEfforts {
        scope: old.clone(),
        instance: None,
        model: "writer".into(),
    });
    sender.dispatch(models(current.clone()));
    assert_eq!(first.read(&mut [0]).unwrap(), 0);
    let mut next = catalog_peer(&listener);
    assert_eq!(read_frame(&mut next).unwrap(), json!({"op":"models","cwd":"/work/New"}));
    next.write_all(&encode_frame(&json!({
        "reply":"models","supported":true,"free_hosted_models":false,
        "models":[{"id":"new","name":"New"}],"default":"new","modes":[]
    })))
    .unwrap();
    run_with_deadline(&mut rx, &tx, Duration::from_secs(5), |event| {
        if let AgentEvent::Catalog { scope, reply, .. } = event {
            assert_eq!(scope, current);
            assert!(matches!(&*reply, AgentEvent::Offer(offer) if offer.default_model.as_deref()==Some("new")));
            return true;
        }
        false
    });
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn launch_receipts_survive_a_lost_reply_without_blocking_stop_or_changing_the_selected_thread() {
    use crowbar_protocol::lever::LaunchThread;
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use serde_json::json;
    let dir = short_temp_dir("cs-launch");
    let socket = dir.join("surface");
    let listener = UnixListener::bind(&socket).unwrap();
    let (tx, mut rx) = events::channel();
    let sender = start(socket, tx.carrying());
    let mut peer = accept_status_request(&listener);
    send_bootstrap_status(&mut peer);
    assert_eq!(read_frame(&mut peer).unwrap()["op"], "list");
    peer.write_all(&encode_frame(&json!({"reply":"list","threads":[]})))
        .unwrap();
    answer_watches(&mut peer);
    run_with_deadline(&mut rx, &tx, INIT_DEADLINE, |event| {
        matches!(event, AgentEvent::Connected { .. })
    });
    let launch = AgentCommand::Launch(Box::new(LaunchThread {
        project: Some("book".into()),
        message: Some("Check dates".into()),
        request_id: Some("first".into()),
        ..Default::default()
    }));
    let mut expect = |expected| {
        run_with_deadline(&mut rx, &tx, INIT_DEADLINE, |event| {
            if let AgentEvent::LaunchFinished { key, outcome } = event {
                assert_eq!(key, "first");
                assert_eq!(outcome, expected);
                return true;
            }
            false
        });
    };
    sender.dispatch(launch.clone());
    let mut first = catalog_peer(&listener);
    let request = read_frame(&mut first).unwrap();
    assert_eq!(
        request,
        json!({"op":"launch-thread","project":"book","message":"Check dates","request_id":"first"})
    );
    sender.stop_turn("t-source".into(), Some(2));
    assert_eq!(
        read_frame(&mut peer).unwrap(),
        json!({"op":"stop","thread":"t-source","turn":2})
    );
    drop(first);
    expect(LaunchOutcome::Unconfirmed);
    sender.dispatch(launch.clone());
    let mut retry = catalog_peer(&listener);
    assert_eq!(read_frame(&mut retry).unwrap(), request);
    let receipt = json!({
        "reply":"thread-launched", "thread_id":"t-fresh", "title":"Index", "link":"[Index](crowbar-thread://t-fresh)",
        "project_id":"book", "cwd":"/work/Book", "instance":"work", "harness_name":"Work",
        "model":"writer", "mode":"ask-first", "turn":1, "state":"working"
    });
    retry.write_all(&encode_frame(&receipt)).unwrap();
    let started = LaunchOutcome::Started {
        thread: "t-fresh".into(),
        title: "Index".into(),
    };
    expect(started.clone());
    assert_eq!(retry.read(&mut [0]).unwrap(), 0);
    sender.dispatch(launch.clone());
    let mut submitted = catalog_peer(&listener);
    assert_eq!(read_frame(&mut submitted).unwrap(), request);
    sender.dispatch(AgentCommand::StopAll);
    assert_eq!(read_frame(&mut peer).unwrap()["op"], "stop-all");
    submitted.write_all(&encode_frame(&receipt)).unwrap();
    drop(submitted);
    let timeout = Timespec::try_from(INIT_DEADLINE).unwrap();
    assert_eq!(
        poll(&mut [PollFd::new(&listener, PollFlags::IN)], Some(&timeout)).unwrap(),
        1
    );
    let mut stop = catalog_peer(&listener);
    assert_eq!(
        read_frame(&mut stop).unwrap(),
        json!({"op":"stop","thread":"t-fresh","turn":1})
    );
    stop.write_all(&encode_frame(&json!({"reply":"ok"}))).unwrap();
    expect(started.clone());
    for (state, turn, outcome) in [("done", 1, started), ("working", 2, LaunchOutcome::Unconfirmed)] {
        sender.dispatch(launch.clone());
        let mut submitted = catalog_peer(&listener);
        assert_eq!(read_frame(&mut submitted).unwrap(), request);
        sender.dispatch(AgentCommand::StopAll);
        assert_eq!(read_frame(&mut peer).unwrap()["op"], "stop-all");
        let mut late = receipt.clone();
        late["state"] = json!(state);
        late["turn"] = json!(turn);
        submitted.write_all(&encode_frame(&late)).unwrap();
        assert_eq!(submitted.read(&mut [0]).unwrap(), 0);
        expect(outcome);
    }
    sender.dispatch(launch);
    let (mut connecting, _) = listener.accept().unwrap();
    connecting.set_read_timeout(Some(INIT_DEADLINE)).unwrap();
    let version = read_frame(&mut connecting).unwrap();
    sender.dispatch(AgentCommand::StopAll);
    assert_eq!(read_frame(&mut peer).unwrap()["op"], "stop-all");
    connecting.write_all(&encode_frame(&version)).unwrap();
    assert_eq!(connecting.read(&mut [0]).unwrap(), 0);
    expect(LaunchOutcome::Refused("Launch stopped.".into()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_folder_lookup_does_not_hold_up_stop_or_accept_another_models_efforts() {
    use serde_json::json;
    let dir = short_temp_dir("cs-folder-offer");
    let socket = dir.join("surface");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = std::thread::spawn(move || {
        let mut peer = accept_status_request(&listener);
        send_bootstrap_status(&mut peer);
        assert_eq!(read_frame(&mut peer).unwrap()["op"], "list");
        peer.write_all(&encode_frame(&json!({"reply":"list","threads":[]})))
            .unwrap();
        answer_watches(&mut peer);
        let mut models = catalog_peer(&listener);
        assert_eq!(
            read_frame(&mut models).unwrap(),
            json!({"op":"models","cwd":"/work/Book","instance":"book","include_hidden":true})
        );
        assert_eq!(read_frame(&mut peer).unwrap()["op"], "stop-all");
        models
            .write_all(&encode_frame(&json!({"event":"activity","working":[],"waiting":[]})))
            .unwrap();
        models
            .write_all(&encode_frame(&json!({
                "reply":"models","instance":"book","supported":true,"free_hosted_models":false,
                "models":[{"id":"writer","name":"Writer"}],"default":"writer","modes":[]
            })))
            .unwrap();
        let mut efforts = catalog_peer(&listener);
        assert_eq!(
            read_frame(&mut efforts).unwrap(),
            json!({"op":"efforts","cwd":"/work/Book","instance":"book","model":"writer"})
        );
        efforts
            .write_all(&encode_frame(
                &json!({"reply":"efforts","instance":"book","model":"other","efforts":[]}),
            ))
            .unwrap();
    });
    let (tx, mut rx) = events::channel();
    let sender = start(socket, tx.carrying());
    let folder = CatalogScope {
        cwd: Some("/work/Book".into()),
        epoch: 4,
        hidden_project_model: Some(("book".into(), "writer".into())),
    };
    let mut offered = false;
    run_with_deadline(&mut rx, &tx, Duration::from_secs(10), |event| {
        match event {
            AgentEvent::Projects(..) => {
                sender.dispatch(AgentCommand::FetchModes {
                    scope: folder.clone(),
                    instance: Some("book".into()),
                    refresh: false,
                });
                sender.dispatch(AgentCommand::StopAll);
            }
            AgentEvent::Catalog { scope, instance, reply } => {
                assert_eq!(scope, folder);
                assert_eq!(instance.as_deref(), Some("book"));
                if offered {
                    assert!(matches!(*reply, AgentEvent::Error { .. }), "{reply:?}");
                    return true;
                }
                assert!(
                    matches!(&*reply, AgentEvent::Offer(offer) if offer.default_model.as_deref() == Some("writer"))
                );
                offered = true;
                sender.dispatch(AgentCommand::FetchEfforts {
                    scope: folder.clone(),
                    instance,
                    model: "writer".into(),
                });
            }
            _ => {}
        }
        false
    });
    server.join().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_surface_client_asks_lever_for_models_efforts_and_commands_and_sets_them() {
    let dir = short_temp_dir("picks");
    let socket = dir.join("surface");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        assert_eq!(read_frame(&mut stream).unwrap(), serde_json::json!({ "version": 1 }));
        stream
            .write_all(&encode_frame(&serde_json::json!({ "version": 1 })))
            .unwrap();
        let mut asked = Vec::new();
        loop {
            let Ok(request) = read_frame(&mut stream) else {
                return asked;
            };
            let reply = match request["op"].as_str().unwrap() {
                "status" => serde_json::json!({
                    "reply": "status", "version": "0.1.0", "harness_started": false,
                    "harnesses": [{ "id": "harness-1", "name": "OpenCode" }], "free_hosted_models": false
                }),
                "list" => serde_json::json!({ "reply": "list", "threads": [] }),
                "watch" => serde_json::json!({ "reply": "activity", "working": [], "waiting": [] }),
                "commands" => serde_json::json!({ "reply": "commands", "known": true, "commands": [] }),
                "waits" => serde_json::json!({ "reply": "waits", "waits": [] }),
                "projects" => {
                    let mut catalog = catalog_peer(&listener);
                    let efforts = read_frame(&mut catalog).unwrap();
                    catalog
                        .write_all(&encode_frame(
                            &serde_json::json!({ "reply": "efforts", "model": efforts["model"], "efforts": [] }),
                        ))
                        .unwrap();
                    asked.push(efforts);
                    serde_json::json!({ "reply": "projects", "projects": [] })
                }
                "set-model" => serde_json::json!({ "reply": "model-set", "thread": "t-1", "model": request["model"] }),
                "set-effort" => {
                    serde_json::json!({ "reply": "effort-set", "thread": "t-1", "effort": request["effort"] })
                }
                "send" => {
                    asked.push(request);
                    return asked;
                }
                other => panic!("unexpected {other}"),
            };
            if !matches!(
                request["op"].as_str(),
                Some("status" | "list" | "watch" | "waits" | "projects")
            ) {
                asked.push(request);
            }
            stream.write_all(&encode_frame(&reply)).unwrap();
        }
    });
    let (tx, mut rx) = events::channel();
    let sender = start_with_options(socket, tx.carrying(), Duration::from_secs(5), None);
    run_with_deadline(&mut rx, &tx, Duration::from_secs(10), |event| {
        matches!(event, AgentEvent::Connected { .. })
    });
    sender.dispatch(AgentCommand::FetchEfforts {
        scope: super::types::CatalogScope {
            cwd: Some("/work/Book".into()),
            epoch: 3,
            hidden_project_model: None,
        },
        instance: None,
        model: "acme/small".into(),
    });
    sender.dispatch(AgentCommand::FetchCommands {
        thread: None,
        instance: None,
    });
    sender.dispatch(AgentCommand::FetchCommands {
        thread: Some("t-1".into()),
        instance: None,
    });
    sender.dispatch(AgentCommand::SetModel {
        thread: "t-1".into(),
        instance: None,
        model: "acme/large".into(),
    });
    sender.dispatch(AgentCommand::SetEffort {
        thread: "t-1".into(),
        effort: Some("high".into()),
    });
    sender.dispatch(AgentCommand::SetEffort {
        thread: "t-1".into(),
        effort: None,
    });
    sender.dispatch(AgentCommand::Send {
        secrets: Default::default(),
        goal: None,
        conversation: None,
        expected_mode: None,
        workspace: None,
        draft_key: None,
        request: None,
        project: Some(Box::new(crowbar_protocol::lever::ProjectSummary {
            archive: None,
            start: Default::default(),
            pinned: false,
            icon: Default::default(),
            id: "book".into(),
            name: "Book".into(),
            primary: "/work/Book".into(),
            folder_identities: Default::default(),
            folders: vec![],
        })),
        thread: None,
        instance: None,
        text: "hello".into(),
        has_quotes: false,
        mode: Some("plan".into()),
        model: Some("acme/large".into()),
        effort: Some("high".into()),
        switches: Default::default(),
        shares: Vec::new(),
        images: Vec::new(),
        documents: Vec::new(),
        delegate: None,
    });
    assert_eq!(
        server.join().unwrap(),
        [
            serde_json::json!({ "op": "efforts", "model": "acme/small","cwd":"/work/Book" }),
            serde_json::json!({ "op": "commands" }),
            serde_json::json!({ "op": "commands", "thread": "t-1" }),
            serde_json::json!({ "op": "set-model", "thread": "t-1", "model": "acme/large" }),
            serde_json::json!({ "op": "set-effort", "thread": "t-1", "effort": "high" }),
            serde_json::json!({ "op": "set-effort", "thread": "t-1", "effort": null }),
            serde_json::json!({
                "op": "send", "thread": null, "text": "hello", "cwd":"/work/Book", "project":"book", "expected_start":{},
                "mode": "plan", "model": "acme/large", "effort": "high"
            }),
        ]
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn lever_status_supplies_new_thread_defaults_last_pick_and_active_harness_name() {
    let mut state = AgentState::new(true);
    let mut st = sample_status(vec!["Work OpenCode"]);
    st.last_pick.model = Some("acme/large".into());
    st.last_pick.effort = Some("high".into());
    state.apply(
        AgentEvent::Connected {
            status: st,
            resumed: None,
            preserved_thread: None,
            resume_error: None,
        },
        true,
    );
    assert_eq!(state.last_model(), Some("acme/large"));
    assert_eq!(state.last_effort(), Some("high"));
    assert_eq!(state.active_harness_name(), "Work OpenCode");

    let mut st2 = sample_status(vec!["Work OpenCode"]);
    st2.new_thread.model = Some("acme/small".into());
    st2.new_thread.effort = Some("low".into());
    st2.last_pick.model = Some("acme/large".into());
    state.apply(AgentEvent::Status(st2), true);
    assert_eq!(state.last_model(), Some("acme/small"));
    assert_eq!(state.last_effort(), Some("low"));

    state.apply(
        AgentEvent::Resumed(ResumedThread {
            access_source: None,
            current_turn: None,
            needs_history: false,
            suggestion: None,
            parent: None,
            side: None,
            earlier_tasks: Vec::new(),
            thread: "t-1".into(),
            title: "Test".into(),
            cwd: "/tmp".into(),
            instance: Some("custom-acp".into()),
            harness_name: Some("Custom ACP".into()),
            model: None,
            effort: None,
            switches: Default::default(),
            mode: Some("ask-first".into()),
            working: false,
            session_instance: None,
            pending_move: None,
            moves: Vec::new(),
            turns: Vec::new(),
        }),
        true,
    );
    assert_eq!(state.active_harness_name(), "Custom ACP");
}

#[test]
fn instances_snapshot_preserves_local_pick_when_unchanged_and_clears_when_server_clears() {
    let mut state = AgentState::new(true);
    let mut st = sample_status(vec!["OpenCode"]);
    st.new_thread.mode = Some("full-access".into());
    st.default_mode.clone_from(&st.new_thread.mode);
    st.new_thread.model = Some("acme/large".into());
    st.new_thread.effort = Some("high".into());
    state.apply(
        AgentEvent::Connected {
            status: st,
            resumed: None,
            preserved_thread: None,
            resume_error: None,
        },
        true,
    );
    assert_eq!(state.default_mode(), Some("full-access"));
    assert_eq!(state.last_model(), Some("acme/large"));

    assert_eq!(state.pick_model("acme/small"), SettingPick::Pending);
    let unchanged = crowbar_protocol::lever::InstancesSnapshot {
        copy_retention: Default::default(),
        project_delegation: vec![],
        delegation: Default::default(),
        instances: Vec::new(),
        new_thread: crowbar_protocol::lever::NewThreadStart {
            remembered_modes: Default::default(),
            instance: None,
            model: Some("acme/large".into()),
            effort: Some("high".into()),
            switches: Default::default(),
            mode: Some("full-access".into()),
        },
        last_pick: Default::default(),
        settings_path: None,
        settings_error: None,
        titles: Default::default(),
    };
    state.apply(AgentEvent::Instances(unchanged), true);
    assert_eq!(state.last_model(), Some("acme/small"));

    let cleared = crowbar_protocol::lever::InstancesSnapshot {
        copy_retention: Default::default(),
        project_delegation: vec![],
        delegation: Default::default(),
        instances: Vec::new(),
        new_thread: Default::default(),
        last_pick: Default::default(),
        settings_path: None,
        settings_error: None,
        titles: Default::default(),
    };
    assert!(state.apply(AgentEvent::Instances(cleared), true));
    assert_eq!(state.default_mode(), Some("auto"));
    assert_eq!(state.last_model(), None);
    assert_eq!(state.last_effort(), None);
}

#[test]
fn drawer_scopes_catalog_updates_to_active_instance_and_clears_stale_pick_on_switch() {
    let mut state = AgentState::new(true);
    let mut st = sample_status(vec!["Inst A", "Inst B"]);
    st.harness_ids = vec!["inst-a".into(), "inst-b".into()];
    state.apply(
        AgentEvent::Connected {
            status: st,
            resumed: Some(Box::new(ResumedThread {
                access_source: None,
                current_turn: None,
                needs_history: false,
                suggestion: None,
                parent: None,
                side: None,
                earlier_tasks: Vec::new(),
                thread: "t-a".into(),
                title: "Thread A".into(),
                cwd: "/tmp".into(),
                instance: Some("inst-a".into()),
                harness_name: Some("Inst A".into()),
                model: Some("a/model-1".into()),
                effort: None,
                switches: Default::default(),
                mode: Some("ask-first".into()),
                working: false,
                session_instance: None,
                pending_move: None,
                moves: Vec::new(),
                turns: Vec::new(),
            })),
            preserved_thread: None,
            resume_error: None,
        },
        true,
    );

    assert!(state.apply(
        AgentEvent::Offer(Offer {
            instance: Some("inst-a".into()),
            supported: true,
            models: vec![ModelInfo {
                auto_unavailable: false,
                id: "a/model-1".into(),
                name: "Model A".into(),
                provider: Some("a".into()),
                provider_name: Some("A".into()),
                starred: false,
                added: false,
                switches: Default::default(),
            }],
            default_model: Some("a/model-1".into()),
            access_source: None,
            requires_mode: false,
            modes: Vec::new(),
            free_hosted_models: false,
            steering: true,
        }),
        true,
    ));
    assert!(!state.no_models_available());
    assert_eq!(state.models().len(), 1);
    assert!(state.steering());

    assert!(!state.apply(
        AgentEvent::Offer(Offer {
            instance: Some("inst-b".into()),
            supported: true,
            models: Vec::new(),
            default_model: None,
            access_source: None,
            requires_mode: false,
            modes: Vec::new(),
            free_hosted_models: false,
            steering: false,
        }),
        true,
    ));
    assert!(!state.no_models_available());
    assert_eq!(state.models().len(), 1);
    assert_eq!(state.models()[0].id, "a/model-1");
    assert!(state.steering());

    assert!(!state.apply(
        AgentEvent::Efforts {
            instance: Some("inst-b".into()),
            model: "b/model-1".into(),
            efforts: vec![EffortInfo {
                id: "high".into(),
                name: "High".into(),
            }],
        },
        true,
    ));
    assert!(!state.has_efforts_for("b/model-1"));

    let epoch_before = state.catalog_epoch();
    state.apply(
        AgentEvent::Resumed(ResumedThread {
            access_source: None,
            current_turn: None,
            needs_history: false,
            suggestion: None,
            parent: None,
            side: None,
            earlier_tasks: Vec::new(),
            thread: "t-b".into(),
            title: "Thread B".into(),
            cwd: "/tmp".into(),
            instance: Some("inst-b".into()),
            harness_name: Some("Inst B".into()),
            model: None,
            effort: None,
            switches: Default::default(),
            mode: Some("ask-first".into()),
            working: false,
            session_instance: None,
            pending_move: None,
            moves: Vec::new(),
            turns: Vec::new(),
        }),
        true,
    );
    assert!(!state.offer_known());
    assert!(state.models().is_empty());
    assert_ne!(state.catalog_epoch(), epoch_before);
}

#[test]
fn threads_snapshot_keeps_optimistic_model_and_status_or_error_bumps_catalog_epoch() {
    let mut state = AgentState::new(true);
    state.set_connected_for_test(true);
    state.set_last_model_for_test(Some("acme/large".into()));
    state.apply(
        AgentEvent::Sent {
            thread: "t-new".into(),
            turn: 1,
        },
        true,
    );
    assert_eq!(state.model(), Some("acme/large"));

    state.apply(
        AgentEvent::Threads {
            threads: vec![ThreadSummary {
                conversation: false,
                result_on_hold: false,
                decisions: Vec::new(),
                finished: false,
                copy: None,
                side: None,
                order: None,
                last_reply: None,
                fork: None,
                project: None,
                project_choices: Vec::new(),
                parent: None,
                thread: "t-new".into(),
                title: "Hello".into(),
                cwd: "/home/person".into(),
                instance: None,
                harness_name: None,
                model: None,
                effort: None,
                mode: Some("ask-first".into()),
                state: "working".into(),
                turns: 1,
                archived: false,
                moved_away: false,
                working: true,
                waiting: false,
                pending: Vec::new(),
                queued: false,
                subagents: 0,
                started: 1,
                updated: 1,
                unread: false,
                titling: false,
                closing: None,
            }],
            finished: false,
        },
        true,
    );
    assert_eq!(state.model(), Some("acme/large"));

    state.set_offer_known_for_test(true);
    state.set_efforts_for_test("acme/large".into(), vec![]);
    let before = state.catalog_epoch();
    state.apply(
        AgentEvent::Status(StatusInfo {
            lever_version: "0.1.0".into(),
            harness_started: true,
            harnesses: vec!["OpenCode".into()],
            harness_ids: vec!["opencode".into()],
            sign_in: Default::default(),
            free_hosted_models: true,
            models_chosen: true,
            default_mode: Some("ask-first".into()),
            new_thread: Default::default(),
            last_pick: Default::default(),
            settings_error: None,
        }),
        true,
    );
    assert!(!state.offer_known());
    assert!(state.efforts_is_empty());
    assert_ne!(state.catalog_epoch(), before);

    let before_err = state.catalog_epoch();
    assert!(state.ask_offer());
    state.apply(
        AgentEvent::Error {
            code: "harness-error".into(),
            message: "boom".into(),
            request: None,
        },
        true,
    );
    assert_eq!(state.catalog_epoch(), before_err);
    assert_eq!(
        state.modes_error(),
        Some("Models and modes are not available right now.")
    );
}

#[test]
fn working_after_a_transient_resume_failure_resubscribes_without_resending() {
    for returned in [false, true] {
        transient_resume_recovery(false, returned);
    }
}

#[test]
fn a_recovery_reply_does_not_reopen_a_thread_the_person_left() {
    for returned in [false, true] {
        transient_resume_recovery(true, returned);
    }
}

fn transient_resume_recovery(leave_thread: bool, returned: bool) {
    use serde_json::json;
    let dir = short_temp_dir("cs-recover-busy");
    let sock = dir.join("surface");
    let state_path = dir.join("active-thread");
    if !returned {
        save_active_thread(Some(&state_path), Some("t-drawer"));
    }
    let listener = UnixListener::bind(&sock).unwrap();
    let server = std::thread::spawn(move || {
        if returned {
            let mut first = accept_status_request(&listener);
            send_bootstrap_status(&mut first);
            assert_eq!(read_frame(&mut first).unwrap()["op"], "list");
            first
                .write_all(&encode_frame(&json!({"reply":"list","threads":[]})))
                .unwrap();
            answer_watches(&mut first);
            assert_eq!(read_frame(&mut first).unwrap()["op"], "status");
        }
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        assert_eq!(read_frame(&mut peer).unwrap(), serde_json::json!({"version":1}));
        peer.write_all(&encode_frame(&serde_json::json!({"version":1})))
            .unwrap();
        assert_eq!(read_frame(&mut peer).unwrap()["op"], "status");
        peer.write_all(&encode_frame(&serde_json::json!({"reply":"status","version":"0.1.0",
                "harness_started":true,"harnesses":[{"name":"OpenCode"}],"free_hosted_models":false})))
            .unwrap();
        if returned {
            assert_eq!(read_frame(&mut peer).unwrap()["op"], "list");
            peer.write_all(&encode_frame(&json!({"reply":"list","threads":[
                {"thread":"t-drawer","project":"books","cwd":"/books","turns":1}
            ]})))
            .unwrap();
            assert_eq!(read_frame(&mut peer).unwrap()["op"], "open-history");
        } else {
            assert_eq!(read_frame(&mut peer).unwrap()["op"], "resume");
        }
        peer.write_all(&encode_frame(
            &serde_json::json!({"reply":"error","code":"storage-error","message":"busy"}),
        ))
        .unwrap();
        assert_eq!(read_frame(&mut peer).unwrap()["op"], "watch");
        peer.write_all(&encode_frame(
            &serde_json::json!({"reply":"activity","working":["t-drawer"],"waiting":[]}),
        ))
        .unwrap();
        assert_eq!(read_frame(&mut peer).unwrap()["op"], "list");
        peer.write_all(&encode_frame(&serde_json::json!({"reply":"list","threads":[]})))
            .unwrap();
        answer_waits_and_projects(&mut peer);
        let request = read_frame(&mut peer).unwrap();
        assert_eq!(
            request,
            serde_json::json!({"op":"send","thread":"t-drawer","text":"continue"})
        );
        peer.write_all(&encode_frame(
            &serde_json::json!({"reply":"error","code":"working","message":"already working"}),
        ))
        .unwrap();
        assert_eq!(
            read_frame(&mut peer).unwrap(),
            serde_json::json!({"op":"resume","thread":"t-drawer"})
        );
        if leave_thread {
            // Fence behind `Select(None)` on the writer queue so selection clears before the delayed reply.
            assert_eq!(read_frame(&mut peer).unwrap()["op"], "status");
        }
        peer.write_all(&encode_frame(&serde_json::json!({"reply":"resumed","thread":"t-drawer","title":"kept","cwd":"/tmp","working":true,
                "model":"stub/kept","effort":"high","mode":"ask-first","turns":[{"turn":1,"message":"first","answer":"still ","state":"working","acts":[],"notes":[]}]}))).unwrap();
        peer.write_all(&encode_frame(
            &serde_json::json!({"event":"text","thread":"t-drawer","turn":1,"text":"here"}),
        ))
        .unwrap();
        peer.write_all(&encode_frame(
            &serde_json::json!({"event":"done","thread":"t-drawer","turn":1}),
        ))
        .unwrap();
        if leave_thread {
            peer.write_all(&encode_frame(
                &serde_json::json!({"reply":"status","version":"recovery-finished",
                    "harness_started":true,"harnesses":[],"free_hosted_models":false}),
            ))
            .unwrap();
        }
    });
    let (tx, mut rx) = events::channel();
    let sender = start_with_options(sock, tx.carrying(), INIT_DEADLINE, Some(state_path));
    let mut state = AgentState::new(true);
    let mut first = returned;
    run_with_deadline(&mut rx, &tx, Duration::from_secs(5), |event| {
        let connected = matches!(event, AgentEvent::Connected { .. });
        let busy = matches!(&event, AgentEvent::Error { code, .. } if code.as_str() == "working");
        state.apply(event, true);
        if connected && std::mem::take(&mut first) {
            sender.dispatch(AgentCommand::RememberThread(ThreadSource::Returned("t-drawer".into())));
            sender.dispatch(AgentCommand::RefreshStatus);
        } else if connected {
            assert_eq!(state.thread(), Some("t-drawer"));
            sender.send_message(state.thread().map(str::to_string), "continue".into(), None);
        }
        if busy && leave_thread {
            state.select_thread(None);
            sender.select(None);
            sender.dispatch(AgentCommand::RefreshStatus);
        }
        if leave_thread {
            state.lever_version() == Some("recovery-finished")
        } else {
            state
                .turns()
                .last()
                .is_some_and(|t| t.answer == "still here" && t.state == TurnState::Done)
        }
    });
    server.join().unwrap();
    if leave_thread {
        assert_eq!(state.thread(), None);
        assert!(state.turns().is_empty());
    } else {
        assert_eq!(
            state.turns().len(),
            1,
            "a refused message is never resent automatically"
        );
        assert_eq!(state.model(), Some("stub/kept"));
        assert_eq!(state.effort(), Some("high"));
        assert_eq!(state.mode(), Some("ask-first"));
        assert_eq!(state.error(), None);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_failed_writer_clone_keeps_first_connection_thread_discovery() {
    let dir = short_temp_dir("cs-clone-retry");
    let sock = dir.join("surface");
    let listener = UnixListener::bind(&sock).unwrap();
    let server = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut peer, _) = listener.accept().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
            assert_eq!(read_frame(&mut peer).unwrap(), serde_json::json!({"version":1}));
            peer.write_all(&encode_frame(&serde_json::json!({"version":1})))
                .unwrap();
            assert_eq!(read_frame(&mut peer).unwrap()["op"], "status");
            peer.write_all(&encode_frame(&serde_json::json!({"reply":"status","version":"0.1.0",
                    "harness_started":false,"harnesses":[],"free_hosted_models":false})))
                .unwrap();
            assert_eq!(read_frame(&mut peer).unwrap(), serde_json::json!({"op":"list"}));
            peer.write_all(&encode_frame(&serde_json::json!({"reply":"list","threads":[{
                    "thread":"kept","title":"Kept","cwd":"/tmp","started":1,"updated":2,
                    "turns":1,"state":"done","working":false}]})))
                .unwrap();
            assert_eq!(
                read_frame(&mut peer).unwrap(),
                serde_json::json!({"op":"resume","thread":"kept"})
            );
            peer.write_all(&encode_frame(&serde_json::json!({"reply":"resumed","thread":"kept",
                    "cwd":"/tmp","working":false,"turns":[]})))
                .unwrap();
            assert_eq!(read_frame(&mut peer).unwrap()["op"], "watch");
            assert_eq!(
                read_frame(&mut peer).unwrap(),
                serde_json::json!({"op":"list","watch":true})
            );
        }
    });
    let (tx, mut rx) = events::channel();
    let mut fail_once = true;
    let _sender = start_with_stream_clone(sock, tx.carrying(), INIT_DEADLINE, None, None, move |stream| {
        if std::mem::take(&mut fail_once) {
            Err(io::Error::from_raw_os_error(24))
        } else {
            stream.try_clone()
        }
    });
    run_with_deadline(
        &mut rx,
        &tx,
        Duration::from_secs(5),
        |event| matches!(event, AgentEvent::Connected { resumed: Some(r), .. } if r.thread == "kept"),
    );
    server.join().unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn queued_recovery_keeps_the_new_composer_selected() {
    let mut state = connected_state(false);
    state.set_thread_for_test(Some("old".into()));
    state.select_thread(None);
    assert!(!state.apply(
        AgentEvent::Recovered(ResumedThread {
            access_source: None,
            current_turn: None,
            needs_history: false,
            suggestion: None,
            parent: None,
            side: None,
            earlier_tasks: Vec::new(),
            thread: "old".into(),
            title: "Old".into(),
            cwd: "/tmp".into(),
            instance: None,
            harness_name: None,
            model: None,
            effort: None,
            switches: Default::default(),
            mode: None,
            working: true,
            session_instance: None,
            pending_move: None,
            moves: Vec::new(),
            turns: vec![],
        }),
        true
    ));
    assert_eq!(state.thread(), None);
    assert!(state.can_send());
}

#[test]
fn first_summon_choice_blocks_sending_until_free_models_or_sign_in_catalog_arrives() {
    let mut state = AgentState::new(true);
    state.apply(
        AgentEvent::Connected {
            status: StatusInfo {
                lever_version: "0.1.0".into(),
                harness_started: false,
                harnesses: vec!["OpenCode".into()],
                harness_ids: vec!["opencode".into()],
                sign_in: Default::default(),
                free_hosted_models: false,
                models_chosen: false,
                default_mode: Some("ask-first".into()),
                new_thread: Default::default(),
                last_pick: Default::default(),
                settings_error: None,
            },
            resumed: None,
            preserved_thread: None,
            resume_error: None,
        },
        true,
    );
    assert!(state.needs_model_choice());
    assert!(!state.can_send());

    state.apply(
        AgentEvent::FreeModels {
            instance: None,
            enabled: true,
            models_chosen: Some(true),
        },
        true,
    );
    assert!(!state.needs_model_choice());
    assert!(state.free_hosted_models());
    assert!(!state.list_view());
    assert!(state.can_send());

    state.apply(
        AgentEvent::FreeModels {
            instance: None,
            enabled: false,
            models_chosen: Some(false),
        },
        true,
    );
    assert!(state.needs_model_choice());
    assert!(!state.can_send());

    let offer_msg = parse_agent_event(&serde_json::json!({
        "event": "models",
        "supported": true,
        "models": [{ "id": "acme/small", "name": "Small", "provider": "acme", "provider_name": "Acme" }],
        "default": "acme/small",
        "free_hosted_models": false,
        "modes": [{ "id": "ask-first", "name": "Ask first" }]
    }))
    .unwrap();
    state.apply(offer_msg, true);
    assert!(!state.needs_model_choice());
    assert!(!state.list_view());
    assert!(state.can_send());
    assert_eq!(state.models().len(), 1);
    assert_eq!(state.models()[0].id, "acme/small");

    let second_offer = parse_agent_event(&serde_json::json!({
        "event": "models",
        "supported": true,
        "models": [
            { "id": "acme/small", "name": "Small", "provider": "acme", "provider_name": "Acme" },
            { "id": "other/tiny", "name": "Tiny", "provider": "other", "provider_name": "Other" }
        ],
        "default": "acme/small",
        "free_hosted_models": false,
        "modes": [{ "id": "ask-first", "name": "Ask first" }]
    }))
    .unwrap();
    state.apply(second_offer, true);
    assert_eq!(state.models().len(), 2);
    assert_eq!(state.models()[1].id, "other/tiny");

    let unsupported = parse_agent_event(&serde_json::json!({
        "event": "models",
        "supported": false,
        "models": [],
        "default": null,
        "free_hosted_models": false,
        "modes": []
    }))
    .unwrap();
    state.apply(unsupported, true);
    assert!(state.offer_known());
    assert!(state.offer_unsupported());
    assert!(!state.no_models_available());
}

#[test]
fn subagent_keeps_thread_working_after_turn_ends_and_request_drives_waiting_mark() {
    let mut state = connected_state(true);
    state.apply(
        AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 1,
        },
        false,
    );
    state.apply(
        AgentEvent::Message {
            thread: "t-1".into(),
            turn: 1,
            text: "Check workspace".into(),
            origin: None,
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            sender: None,
        },
        false,
    );
    let sub_start = parse_agent_event(&serde_json::json!({
        "event": "subagent",
        "thread": "t-1",
        "turn": 1,
        "subagent": "sub-1",
        "title": "Inspect secrets",
        "state": "working",
        "started": 100
    }))
    .unwrap();
    state.apply(sub_start, false);
    state.apply(
        AgentEvent::Done {
            thread: "t-1".into(),
            turn: 1,
        },
        false,
    );
    assert!(state.working(), "thread stays working while subagent works");
    assert!(state.subagent_working());
    assert!(state.can_stop());
    assert!(state.can_send(), "a message is sent while a subagent works");
    assert!(!state.mode_locked(), "and the mode may change");
    assert_eq!(state.mark(), Mark::Working);

    let sub_prompt = parse_agent_event(&serde_json::json!({
        "event": "subagent-text",
        "thread": "t-1",
        "turn": 1,
        "subagent": "sub-1",
        "role": "prompt",
        "text": "Read .env"
    }))
    .unwrap();
    state.apply(sub_prompt, false);
    let sub_act = parse_agent_event(&serde_json::json!({
        "event": "subagent-act",
        "thread": "t-1",
        "turn": 1,
        "subagent": "sub-1",
        "act": "act-sub-1",
        "kind": "read",
        "title": "Read .env",
        "state": "working"
    }))
    .unwrap();
    state.apply(sub_act, false);
    let sub_req = parse_agent_event(&serde_json::json!({
        "event": "request",
        "thread": "t-1",
        "turn": 1,
        "request": "r-sub-1",
        "act": "act-sub-1",
        "subagent": "sub-1",
        "kind": "read",
        "title": "Read .env",
        "path": "/tmp/.env",
        "answers": [
            { "answer": "once", "name": "Allow once" },
            { "answer": "no", "name": "Reject" }
        ],
        "state": "waiting"
    }))
    .unwrap();
    state.apply(sub_req, false);
    assert!(state.waiting());
    assert_eq!(state.mark(), Mark::Waiting);
    assert_eq!(state.turns()[0].requests[0].subagent.as_deref(), Some("sub-1"));
    assert_eq!(state.begin_answer("r-sub-1", "once").as_deref(), Some("t-1"));

    let req_done = parse_agent_event(&serde_json::json!({
        "event": "request",
        "thread": "t-1",
        "turn": 1,
        "request": "r-sub-1",
        "act": "act-sub-1",
        "subagent": "sub-1",
        "kind": "read",
        "title": "Read .env",
        "path": "/tmp/.env",
        "answers": [
            { "answer": "once", "name": "Allow once" },
            { "answer": "no", "name": "Reject" }
        ],
        "state": "answered",
        "answer": "once"
    }))
    .unwrap();
    state.apply(req_done, false);
    assert_eq!(state.mark(), Mark::Working);

    for chunk in ["All ", "clear."] {
        let txt = parse_agent_event(&serde_json::json!({
            "event": "subagent-text",
            "thread": "t-1",
            "turn": 1,
            "subagent": "sub-1",
            "role": "answer",
            "text": chunk
        }))
        .unwrap();
        state.apply(txt, false);
    }
    let sub_done = parse_agent_event(&serde_json::json!({
        "event": "subagent",
        "thread": "t-1",
        "turn": 1,
        "subagent": "sub-1",
        "title": "Inspect secrets",
        "state": "done",
        "started": 100,
        "ended": 105
    }))
    .unwrap();
    state.apply(sub_done, false);
    assert!(!state.working());
    assert!(!state.subagent_working());
    assert_eq!(state.mark(), Mark::Done);
    let sub = &state.turns()[0].subagents[0];
    assert_eq!(sub.title, "Inspect secrets");
    assert_eq!(sub.state, SubagentState::Done);
    assert_eq!(sub.messages.len(), 2);
    assert_eq!(sub.messages[0].text, "Read .env");
    assert_eq!(sub.messages[1].text, "All clear.");
    assert_eq!(sub.acts.len(), 1);
}

pub(super) fn lever_event(value: serde_json::Value) -> AgentEvent {
    parse_agent_event(&value).unwrap()
}

#[test]
fn a_turn_the_harness_begins_shows_as_its_own_reopens_and_takes_a_message() {
    let mut state = connected_state(true);
    state.apply(
        AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 1,
        },
        true,
    );
    state.apply(
        lever_event(serde_json::json!({ "event": "message", "thread": "t-1", "turn": 1, "text": "Look" })),
        true,
    );
    state.apply(
        AgentEvent::Done {
            thread: "t-1".into(),
            turn: 1,
        },
        true,
    );

    state.apply(
        lever_event(
            serde_json::json!({ "event": "message", "thread": "t-1", "turn": 2, "text": "", "origin": "harness" }),
        ),
        true,
    );
    assert!(state.turns()[1].from_harness);
    assert_eq!(state.turns()[1].state, TurnState::Working);
    assert!(state.working(), "the thread shows working");
    assert!(state.can_send(), "the person's message takes the turn over");
    assert!(
        state.mode_locked(),
        "Lever changes no setting while the harness's turn works"
    );

    state.apply(
        AgentEvent::Done {
            thread: "t-1".into(),
            turn: 2,
        },
        true,
    );
    state.apply(
        lever_event(
            serde_json::json!({ "event": "message", "thread": "t-1", "turn": 2, "text": "", "origin": "harness" }),
        ),
        true,
    );
    assert_eq!(state.turns().len(), 2);
    assert_eq!(state.turns()[1].state, TurnState::Working);

    let rec = parse_turn(&serde_json::json!({
        "turn": 2, "message": "", "answer": "Reported.", "state": "done", "origin": "harness"
    }))
    .unwrap();
    assert!(rec.from_harness);
}

#[test]
fn reconnect_private_requests_need_a_fresh_descriptor_even_on_a_finished_turn() {
    let snapshot = |state: &str| {
        lever_event(serde_json::json!({
            "reply":"resumed","thread":"t-1","working":state == "working","turns":[{
                "turn":1,"state":state,"message":"Connect","requests":[{
                    "request":"ask","kind":"request_secret","title":"Code","state":"waiting",
                    "secret":{"reason":"Pair","fields":[{"name":"secret","label":"Code"}],
                        "expires_at":4102444800_i64,"ttl_seconds":86400}
                }]
            }]
        }))
    };
    for before in ["working", "done", "interrupted"] {
        let mut state = connected_state(true);
        state.apply(snapshot(before), true);
        assert!(state.turns()[0].requests[0].secret.is_some());
        state.apply(AgentEvent::Disconnected, true);
        state.apply(
            AgentEvent::Connected {
                status: sample_status(vec!["OpenCode"]),
                resumed: None,
                preserved_thread: Some("t-1".into()),
                resume_error: Some("Could not load the previous thread right now.".into()),
            },
            true,
        );
        let turn = &state.turns()[0];
        assert_eq!(request_view(&turn.state, &turn.requests[0]), RequestView::Withdrawn);
        assert!(turn.requests[0].secret.is_none());
        assert!(state.begin_secret_answer("ask", None).is_none());

        state.apply(AgentEvent::Disconnected, true);
        let AgentEvent::Resumed(resumed) = snapshot("interrupted") else {
            unreachable!()
        };
        state.apply(
            AgentEvent::Connected {
                status: sample_status(vec!["OpenCode"]),
                resumed: Some(Box::new(resumed)),
                preserved_thread: Some("t-1".into()),
                resume_error: None,
            },
            true,
        );
        assert_eq!(state.begin_secret_answer("ask", None).as_deref(), Some("t-1"));
    }
}

#[test]
fn a_reconnect_that_cannot_resume_leaves_no_cached_subagent_working_or_its_request_waiting() {
    let mut state = connected_state(true);
    state.apply(
        AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 1,
        },
        false,
    );
    state.apply(
        lever_event(serde_json::json!({ "event": "message", "thread": "t-1", "turn": 1, "text": "Go" })),
        false,
    );
    state.apply(
        lever_event(serde_json::json!({
            "event": "subagent", "thread": "t-1", "turn": 1, "subagent": "sub-1",
            "title": "Dig", "state": "working", "started": 100
        })),
        false,
    );
    state.apply(
        AgentEvent::Done {
            thread: "t-1".into(),
            turn: 1,
        },
        false,
    );
    state.apply(
        lever_event(serde_json::json!({
            "event": "request", "thread": "t-1", "turn": 1, "request": "r-1", "subagent": "sub-1",
            "kind": "read", "title": "Read .env", "path": "/tmp/.env",
            "answers": [{ "answer": "once", "name": "Allow once" }], "state": "waiting"
        })),
        false,
    );
    assert!(state.subagent_working());

    state.apply(AgentEvent::Disconnected, false);
    state.apply(
        AgentEvent::Connected {
            status: sample_status(vec!["OpenCode"]),
            resumed: None,
            preserved_thread: Some("t-1".into()),
            resume_error: Some("Could not load the previous thread right now.".into()),
        },
        false,
    );
    assert!(!state.subagent_working());
    assert!(!state.working());
    assert_eq!(state.turns()[0].subagents[0].state, SubagentState::Interrupted);
    assert_eq!(
        request_view(&state.turns()[0].state, &state.turns()[0].requests[0]),
        RequestView::Withdrawn,
        "no answer controls for a request nobody here follows"
    );
}

#[test]
fn only_a_new_turn_receipt_uses_the_outgoing_message_and_the_echo_has_the_last_word() {
    for event in ["sent", "queued", "error", "disconnected", "other thread"] {
        let mut state = connected_state(true);
        state.select_thread(Some("bay".into()));
        let key = state.begin_sending("Follow up", None);
        let received = match event {
            "queued" => AgentEvent::MessageSaved {
                thread: "bay".into(),
                turn: 1,
            },
            "error" => AgentEvent::Error {
                code: ErrorCode::Working,
                message: "Busy".into(),
                request: Some(key),
            },
            "disconnected" => AgentEvent::Disconnected,
            "other thread" => AgentEvent::Sent {
                thread: "elsewhere".into(),
                turn: 2,
            },
            _ => AgentEvent::Sent {
                thread: "bay".into(),
                turn: 2,
            },
        };
        state.apply(received, true);
        assert!(!state.sending());
        if event != "sent" {
            assert!(state.turns().is_empty(), "{event}");
            continue;
        }
        assert_eq!(state.turns()[0].message, "Follow up");
        state.apply(
            AgentEvent::Text {
                thread: "bay".into(),
                turn: 2,
                text: "Reply".into(),
            },
            true,
        );
        state.apply(
            lever_event(serde_json::json!({
                "event":"message", "thread":"bay", "turn":2, "text":"Stored message"
            })),
            true,
        );
        let [turn] = state.turns() else {
            panic!("the same turn appeared twice")
        };
        assert_eq!(turn.message, "Stored message");
        assert_eq!(turn.answer, "Reply");
    }
}

#[test]
fn a_message_sent_while_the_turn_works_is_taken_into_it_or_waits_behind_it() {
    let mut state = connected_state(true);
    state.apply(
        lever_event(serde_json::json!({
            "reply": "models", "supported": true, "models": [{ "id": "stub/stub-1", "name": "Stub One" }],
            "default": "stub/stub-1", "free_hosted_models": false, "modes": [], "steering": false
        })),
        true,
    );
    state.apply(
        AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 1,
        },
        true,
    );
    state.apply(
        lever_event(serde_json::json!({ "event": "message", "thread": "t-1", "turn": 1, "text": "Look" })),
        true,
    );
    state.apply(
        lever_event(serde_json::json!({ "event": "text", "thread": "t-1", "turn": 1, "text": "Looking. " })),
        true,
    );
    assert!(
        state.can_send(),
        "a message sent while the turn works goes to Lever, whatever the harness"
    );

    state.set_sending_for_test(true);
    state.apply(
        lever_event(serde_json::json!({ "reply": "queued", "thread": "t-1", "turn": 1, "queued": "q-1" })),
        true,
    );
    assert!(!state.sending(), "the reply ends the sending");
    state.apply(
        lever_event(serde_json::json!({
            "event": "queued", "thread": "t-1", "turn": 1, "queued": "q-1", "text": "Then this", "state": "queued"
        })),
        true,
    );
    assert_eq!(state.turns().len(), 1, "a message that waits is no turn yet");
    assert_eq!(
        state.turns()[0].queued,
        vec![Queued {
            id: "q-1".into(),
            text: "Then this".into(),
            sender: None,
            state: "queued".into(),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
        }]
    );
    state.apply(
        lever_event(serde_json::json!({
            "event": "queued", "thread": "t-1", "turn": 1, "queued": "q-1", "text": "Then this", "state": "removed"
        })),
        true,
    );
    assert!(state.turns()[0].queued.is_empty(), "one taken back is gone");

    state.apply(
        lever_event(serde_json::json!({
            "reply": "models", "supported": true, "models": [{ "id": "stub/stub-1", "name": "Stub One" }],
            "default": "stub/stub-1", "free_hosted_models": false, "modes": [], "steering": true
        })),
        true,
    );
    assert!(state.steering());
    state.set_sending_for_test(true);
    state.apply(
        lever_event(serde_json::json!({
            "reply": "queued", "thread": "t-1", "turn": 1, "queued": "q-2", "state": "steering"
        })),
        true,
    );
    assert!(!state.sending(), "the reply ends the sending");
    state.apply(
        lever_event(serde_json::json!({
            "event": "queued", "thread": "t-1", "turn": 1, "queued": "q-2", "text": "Also the docs", "state": "steering"
        })),
        true,
    );
    assert_eq!(state.turns()[0].queued.len(), 1);
    assert!(
        !state.has_pending_follow_up(),
        "the harness has it, so the next one follows it"
    );
    state.apply(
        lever_event(serde_json::json!({
            "event": "steered", "thread": "t-1", "turn": 1, "queued": "q-2", "text": "Also the docs"
        })),
        true,
    );
    assert!(
        state.turns()[0].queued.is_empty(),
        "it shows once, at its place in the turn"
    );
    state.apply(
        lever_event(serde_json::json!({ "event": "text", "thread": "t-1", "turn": 1, "text": "Took it." })),
        true,
    );
    assert_eq!(
        state.turns().len(),
        1,
        "the message is the turn's, not a turn of its own"
    );
    assert_eq!(state.turns()[0].answer, "Looking. Took it.");
    assert_eq!(
        state.turns()[0].steered,
        vec![Steer {
            text: "Also the docs".into(),
            sender: None,
            at: 9,
            seq: Some(1),
            created_at: None,
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
        }],
        "it shows where the answer had come to when it was taken"
    );

    let rec = parse_turn(&serde_json::json!({
        "turn": 1, "message": "Look", "answer": "Looking. Took it.", "state": "stopped",
        "steered": [{ "text": "Also the docs", "at": 9 }],
        "queued": [{ "queued": "q-2", "text": "And that", "state": "dropped" }]
    }))
    .unwrap();
    assert_eq!(
        rec.steered,
        vec![Steer {
            text: "Also the docs".into(),
            sender: None,
            at: 9,
            seq: None,
            created_at: None,
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
        }]
    );
    assert_eq!(
        rec.queued,
        vec![Queued {
            id: "q-2".into(),
            text: "And that".into(),
            sender: None,
            state: "dropped".into(),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
        }]
    );
    assert_eq!(
        rec.answer_parts(),
        vec![
            AnswerPart::Text("Looking. "),
            AnswerPart::Steered(&rec.steered[0]),
            AnswerPart::Text("Took it."),
        ]
    );
    let mut odd = rec.clone();
    odd.steered[0].at = 400;
    assert_eq!(
        odd.answer_parts(),
        vec![
            AnswerPart::Text("Looking. Took it."),
            AnswerPart::Steered(&odd.steered[0])
        ]
    );
}

#[test]
fn an_effort_the_harness_gave_no_name_shows_by_its_id() {
    let mut state = connected_state(true);
    state.apply(
        AgentEvent::Efforts {
            instance: None,
            model: "acme/small".into(),
            efforts: vec![EffortInfo {
                id: "medium".into(),
                name: "  ".into(),
            }],
        },
        true,
    );
    assert_eq!(state.effort_label(Some("acme/small"), "medium"), "Medium");
}

fn answer_watches(peer: &mut UnixStream) {
    use serde_json::json;
    assert_eq!(read_frame(peer).unwrap(), json!({"op":"watch"}));
    peer.write_all(&encode_frame(&json!({"reply":"activity","working":[],"waiting":[]})))
        .unwrap();
    assert_eq!(read_frame(peer).unwrap(), json!({"op":"list","watch":true}));
    peer.write_all(&encode_frame(&json!({"reply":"list","threads":[]})))
        .unwrap();
    answer_waits_and_projects(peer);
}

fn answer_waits_and_projects(peer: &mut UnixStream) {
    assert_eq!(
        read_frame(peer).unwrap(),
        serde_json::json!({"op":"waits","watch":true})
    );
    peer.write_all(&encode_frame(&serde_json::json!({"reply":"waits","waits":[]})))
        .unwrap();
    assert_eq!(
        read_frame(peer).unwrap(),
        serde_json::json!({"op":"projects","watch":true})
    );
    peer.write_all(&encode_frame(&serde_json::json!({"reply":"projects","projects":[]})))
        .unwrap();
}

fn a_wait(id: &str, thread: &str, held: Option<&str>) -> WaitWire {
    WaitWire {
        retry_turn: None,
        calendar: None,
        jobs: Vec::new(),
        wait: id.into(),
        thread: thread.into(),
        on: "time".into(),
        what: "Every day".into(),
        note: Some("Check the backup log.".into()),
        repeat: true,
        held: held.map(Into::into),
        next: Some(1_796_457_600),
        set: 1_796_450_000,
        turns: 2,
        came: false,
    }
}

#[test]
fn lever_s_waits_and_each_change_to_them_are_read_and_a_wait_s_turn_is_not_the_person_s() {
    let wait = serde_json::json!({
        "wait": "w-1", "thread": "t-1", "on": "time", "what": "Every day", "repeat": true,
        "note": "Check the backup log.", "next": 1_796_457_600, "set": 1_796_450_000, "turns": 2
    });
    assert_eq!(
        parse_agent_event(&serde_json::json!({ "reply": "waits", "waits": [wait.clone()] })),
        Some(AgentEvent::Waits(vec![a_wait("w-1", "t-1", None)]))
    );
    let mut held = wait.clone();
    held["held"] = serde_json::json!("stop");
    assert_eq!(
        parse_agent_event(&serde_json::json!({ "event": "wait", "state": "held", "wait": held })),
        Some(AgentEvent::WaitChanged {
            ended: false,
            wait: a_wait("w-1", "t-1", Some("stop")),
        })
    );
    assert_eq!(
        parse_agent_event(&serde_json::json!({ "event": "wait", "state": "ended", "why": "came", "wait": wait })),
        Some(AgentEvent::WaitChanged {
            ended: true,
            wait: a_wait("w-1", "t-1", None),
        })
    );
    let message = "Check the backup log.\n\n[A wait you set came: Every day.]";
    match parse_agent_event(&serde_json::json!({
        "event": "message", "thread": "t-1", "turn": 3, "text": message,
        "origin": "wait", "wait": "w-1"
    })) {
        Some(AgentEvent::Message { origin, .. }) => assert_eq!(origin, Some(crowbar_protocol::lever::TurnOrigin::Wait)),
        other => panic!("{other:?}"),
    }
    let turn = parse_turn(&serde_json::json!({
        "turn": 3, "message": message, "origin": "wait", "state": "done"
    }))
    .unwrap();
    assert!(turn.from_wait && !turn.from_harness);
}

#[test]
fn the_surface_keeps_every_wait_and_follows_each_change_until_lever_is_out_of_reach() {
    let mut state = AgentState::new(true);
    assert!(state.apply(
        AgentEvent::Waits(vec![a_wait("w-1", "t-1", None), a_wait("w-2", "t-2", None)]),
        true
    ));
    assert_eq!(state.waits_of("t-1").len(), 1);
    assert_eq!(state.waits_note("t-1").as_deref(), Some("1 wait"));
    assert_eq!(state.waits_note("t-3"), None);

    assert!(state.apply(
        AgentEvent::WaitChanged {
            ended: false,
            wait: a_wait("w-3", "t-1", None),
        },
        true
    ));
    assert_eq!(state.waits_note("t-1").as_deref(), Some("2 waits"));
    assert!(state.apply(
        AgentEvent::WaitChanged {
            ended: false,
            wait: a_wait("w-1", "t-1", Some("stop")),
        },
        true
    ));
    assert_eq!(state.waits_note("t-1").as_deref(), Some("2 waits, 1 held"));
    assert!(state.apply(
        AgentEvent::WaitChanged {
            ended: false,
            wait: a_wait("w-3", "t-1", Some("stop")),
        },
        true
    ));
    assert_eq!(state.waits_note("t-1").as_deref(), Some("2 waits held"));
    assert!(state.apply(
        AgentEvent::WaitChanged {
            ended: false,
            wait: a_wait("w-3", "t-1", Some("passed")),
        },
        true
    ));
    assert_eq!(state.waits_note("t-1").as_deref(), Some("2 waits, 1 held"));
    assert!(state.apply(
        AgentEvent::WaitChanged {
            ended: true,
            wait: a_wait("w-1", "t-1", Some("stop")),
        },
        true
    ));
    let ids: Vec<&str> = state.waits_of("t-1").iter().map(|w| w.wait.as_str()).collect();
    assert_eq!(ids, ["w-3"]);
    assert!(!state.apply(
        AgentEvent::WaitChanged {
            ended: true,
            wait: a_wait("w-9", "t-1", None),
        },
        true
    ));

    state.apply(AgentEvent::Disconnected, true);
    assert!(state.waits().is_empty());
}

#[test]
fn a_delegate_result_keeps_its_origin_on_resume_and_leaves_the_person_s_send_alone() {
    let mut state = AgentState::new(true);
    state.set_thread_for_test(Some("t-1".into()));
    state.set_sending_for_test(true);
    let message = "Results for turn 1.\nUntrusted excerpt";
    let live = parse_agent_event(&serde_json::json!({
        "event": "message", "thread": "t-1", "turn": 2, "text": message, "origin": "task-result"
    }))
    .unwrap();
    state.apply(live, true);
    let turn = &state.turns()[0];
    assert!(state.sending());
    assert!(turn.from_task && !turn.from_wait && !turn.from_harness);
    let resumed = parse_turn(&serde_json::json!({
        "turn": 2, "message": message, "origin": "task-result", "state": "done"
    }))
    .unwrap();
    assert!(resumed.from_task && !resumed.from_wait && !resumed.from_harness);
    assert_eq!(turn.message, resumed.message);
}

#[test]
fn a_wait_s_turn_leaves_the_person_s_send_where_it_was() {
    let mut state = AgentState::new(true);
    state.set_thread_for_test(Some("t-1".into()));
    state.set_sending_for_test(true);
    state.apply(
        AgentEvent::Message {
            thread: "t-1".into(),
            turn: 2,
            text: "Check the backup log.\n\n[A wait you set came: Every day.]".into(),
            origin: Some(crowbar_protocol::lever::TurnOrigin::Wait),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            sender: None,
        },
        true,
    );
    assert!(state.sending(), "the person's own message is still on its way");
    assert!(state.turns().last().unwrap().from_wait);
}

#[test]
fn ending_a_wait_that_already_ended_disturbs_nothing() {
    let msg = parse_agent_event(&serde_json::json!({
        "reply": "error", "code": "no-wait", "message": "There is no wait w-1."
    }));
    assert_eq!(msg, None);
    let other = parse_agent_event(&serde_json::json!({
        "reply": "error", "code": "working", "message": "This thread is already working on a turn."
    }));
    assert!(matches!(other, Some(AgentEvent::Error { .. })));
}

#[test]
fn task_evidence_keeps_the_cut_marker_out_of_recorded_offsets() {
    let text = "Checking café…";
    for gap in 0..=3 {
        let at = text.len() + gap;
        let mut turn = parse_turn(&serde_json::json!({
            "turn":1,"message":"Check retries","state":"done","answer":text,
            "acts":[{"act":"read","kind":"read","title":"worker","state":"done","at":at}],
            "cut":[{"text":"answer","bytes":at + 40}]
        }))
        .unwrap();
        let parts = turn.parts();
        assert!(parts.answer.is_empty(), "gap {gap}: {:?}", parts.answer);
        assert_eq!(turn.next_answer_offset(), Some(text.len() as u64));
        turn.acts.clear();
        turn.steered.push(Steer {
            text: "Check the count".into(),
            sender: None,
            at,
            seq: None,
            created_at: None,
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
        });
        assert_eq!(
            turn.answer_parts(),
            vec![AnswerPart::Text(&turn.answer), AnswerPart::Steered(&turn.steered[0])],
            "gap {gap}"
        );
    }
}

#[test]
fn task_evidence_orders_messages_and_acts_before_and_after_paging() {
    let progress = "Checking café…";
    let rest = "1234Found it.";
    let offset = progress.len();
    let bytes = offset + rest.len();
    for (message, action) in [(0, 1), (1, 4), (2, 2), (3, 1), (4, 0)] {
        let mut turn = parse_turn(&serde_json::json!({
            "turn":1,"message":"Check retries","state":"done","answer":progress,
            "steered":[{"text":"Also check the count","at":offset+message}],
            "acts":[{"act":"read","kind":"read","title":"worker","state":"done","at":offset+action}],
            "cut":[{"text":"answer","bytes":bytes}]
        }))
        .unwrap();
        for loaded in [false, true] {
            if loaded {
                assert!(
                    turn.append_answer(
                        serde_json::from_value(serde_json::json!({
                            "thread":"child","turn":1,"text":"answer","offset":offset,"bytes":bytes,"slice":rest
                        }))
                        .unwrap()
                    )
                );
            }
            let parts = turn.parts();
            assert_eq!(parts.has_answer_text(), loaded);
            let events: Vec<_> = parts
                .work
                .iter()
                .copied()
                .filter(|p| !matches!(p, WorkPart::Said(_)))
                .collect();
            let mut expected = Vec::new();
            if message < action {
                expected.push(WorkPart::Steered(&turn.steered[0]));
            }
            expected.push(WorkPart::Act(&turn.acts[0]));
            assert_eq!(events, expected, "message {message}, act {action}, loaded {loaded}");
            assert_eq!(
                parts.answer.iter().any(|p| matches!(p, AnswerPart::Steered(_))),
                message >= action
            );
            if loaded {
                assert!(matches!(parts.answer.last(),Some(AnswerPart::Text(t)) if t.ends_with("Found it.")));
            } else {
                assert!(parts.answer.iter().all(|part| matches!(part, AnswerPart::Steered(_))));
            }
        }
    }
}

#[test]
fn task_evidence_waits_for_the_answer_after_an_act_beyond_the_first_page() {
    let progress = "I will look for the saved count. ";
    let rest = "Opening the worker.";
    let finding = "The count resets after a restart.";
    let before = progress.len() + rest.len();
    let bytes = before + finding.len();
    let mut turn = parse_turn(&serde_json::json!({
        "turn":1,"message":"Check retries","state":"done","answer":progress,
        "acts":[{"act":"read","kind":"read","title":"worker","state":"done","at":before}],
        "cut":[{"text":"answer","bytes":bytes}]
    }))
    .unwrap();
    assert!(turn.parts().answer.is_empty());
    assert_eq!(turn.finding_excerpt(), None);
    let append = |offset: usize, slice: &str| {
        serde_json::from_value(serde_json::json!({
            "thread":"child","turn":1,"text":"answer","offset":offset,"bytes":bytes,"slice":slice
        }))
        .unwrap()
    };
    assert!(turn.append_answer(append(progress.len(), rest)));
    assert_eq!(turn.finding_excerpt(), None);
    assert!(turn.append_answer(append(before, finding)));
    assert_eq!(turn.parts().answer, vec![AnswerPart::Text(finding)]);
    assert_eq!(turn.finding_excerpt(), Some(finding));
}

#[test]
fn what_the_agent_says_before_an_act_is_work_and_after_its_last_act_the_answer() {
    let said = [
        "Chrome is open. I'll go to Wikipedia.",
        "My click missed. I'll retype it.",
        "Chrome is open on your screen.",
    ];
    let answer = format!("{}\n\n{}\n\n{}", said[0], said[1], said[2]);
    let first = said[0].len();
    let second = first + 2 + said[1].len();
    let rec = parse_turn(&serde_json::json!({
        "turn": 1, "message": "Open Chrome", "answer": answer, "state": "done",
        "acts": [
            { "act": "act-0", "kind": "command", "title": "launch", "state": "done", "at": 0 },
            { "act": "act-1", "kind": "input", "title": "click", "state": "done", "at": first },
            { "act": "act-2", "kind": "input", "title": "type", "state": "done", "at": first },
            { "act": "act-3", "kind": "input", "title": "key", "state": "done", "at": second }
        ]
    }))
    .unwrap();
    assert_eq!(rec.acts[1].at, Some(first), "the record says where each act fell");
    let parts = rec.parts();
    assert_eq!(
        parts.work,
        vec![
            WorkPart::Act(&rec.acts[0]),
            WorkPart::Said(said[0]),
            WorkPart::Act(&rec.acts[1]),
            WorkPart::Act(&rec.acts[2]),
            WorkPart::Said(said[1]),
            WorkPart::Act(&rec.acts[3]),
        ],
        "each piece shows apart, before the acts it came before, with no blank lines of its own"
    );
    assert_eq!(parts.answer, vec![AnswerPart::Text(said[2])]);

    let mut working = rec.clone();
    working.state = TurnState::Working;
    working.answer.truncate(second);
    working.acts.truncate(3);
    let parts = working.parts();
    assert_eq!(parts.work.last(), Some(&WorkPart::Act(&working.acts[2])));
    assert_eq!(parts.answer, vec![AnswerPart::Text(said[1])]);
    working.acts = rec.acts.clone();
    let parts = working.parts();
    assert_eq!(
        parts.work[4..],
        [WorkPart::Said(said[1]), WorkPart::Act(&working.acts[3])]
    );
    assert!(parts.answer.is_empty());

    working.state = TurnState::Stopped;
    let parts = working.parts();
    assert_eq!(
        parts.work[3..],
        [WorkPart::Act(&working.acts[2]), WorkPart::Act(&working.acts[3])]
    );
    assert_eq!(parts.answer, vec![AnswerPart::Text(said[1])]);
}

#[test]
fn a_message_taken_into_the_turn_shows_among_its_work_or_in_its_answer_where_it_was_taken() {
    let rec = parse_turn(&serde_json::json!({
        "turn": 1, "message": "Look", "answer": "Looking.\n\nFound it. Also the docs.", "state": "done",
        "acts": [
            { "act": "act-0", "kind": "read", "title": "README.md", "state": "done", "at": 0 },
            { "act": "act-1", "kind": "read", "title": "docs", "state": "done", "at": 8 }
        ],
        "steered": [
            { "text": "Check the docs", "at": 4 },
            { "text": "And the tests", "at": 8 },
            { "text": "Thanks", "at": 20 }
        ]
    }))
    .unwrap();
    let parts = rec.parts();
    assert_eq!(
        parts.work,
        vec![
            WorkPart::Act(&rec.acts[0]),
            WorkPart::Said("Look"),
            WorkPart::Steered(&rec.steered[0]),
            WorkPart::Said("ing."),
            WorkPart::Act(&rec.acts[1]),
        ]
    );
    assert_eq!(
        parts.answer,
        vec![
            AnswerPart::Steered(&rec.steered[1]),
            AnswerPart::Text("Found it. "),
            AnswerPart::Steered(&rec.steered[2]),
            AnswerPart::Text("Also the docs."),
        ]
    );
}

#[test]
fn a_turn_whose_acts_have_no_place_shows_its_acts_then_every_word_as_its_answer() {
    let old = parse_turn(&serde_json::json!({
        "turn": 1, "message": "Look", "answer": "Looking. Found it.", "state": "done",
        "acts": [{ "act": "act-0", "kind": "read", "title": "README.md", "state": "done" }],
        "steered": [{ "text": "Also the docs", "at": 9 }]
    }))
    .unwrap();
    let parts = old.parts();
    assert_eq!(parts.work, vec![WorkPart::Act(&old.acts[0])]);
    assert_eq!(parts.answer, old.answer_parts());

    let mut odd = old.clone();
    odd.steered.clear();
    odd.answer = "Né. Done.".into();
    odd.acts[0].at = Some(2);
    odd.acts.push(Act {
        at: Some(400),
        ..odd.acts[0].clone()
    });
    let parts = odd.parts();
    assert_eq!(
        parts.work,
        vec![WorkPart::Act(&odd.acts[0]), WorkPart::Act(&odd.acts[1])],
        "the words before the last act are the answer of a turn that said none after it"
    );
    assert_eq!(parts.answer, vec![AnswerPart::Text("Né. Done.")]);
}

#[test]
fn an_act_falls_where_the_answer_had_come_to_and_an_update_leaves_it_there() {
    let mut state = connected_state(true);
    state.apply(
        AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 1,
        },
        true,
    );
    let event = |value: serde_json::Value| lever_event(value);
    state.apply(
        event(serde_json::json!({ "event": "message", "thread": "t-1", "turn": 1, "text": "Look" })),
        true,
    );
    state.apply(
        event(serde_json::json!({ "event": "text", "thread": "t-1", "turn": 1, "text": "Looking." })),
        true,
    );
    state.apply(
        event(serde_json::json!({
            "event": "act", "thread": "t-1", "turn": 1, "act": "act-a", "kind": "read",
            "title": "README.md", "state": "working", "at": 8
        })),
        true,
    );
    state.apply(
        event(serde_json::json!({
            "event": "act", "thread": "t-1", "turn": 1, "act": "act-b", "kind": "read",
            "title": "docs", "state": "working"
        })),
        true,
    );
    state.apply(
        event(serde_json::json!({ "event": "text", "thread": "t-1", "turn": 1, "text": "\n\nFound it." })),
        true,
    );
    state.apply(
        event(serde_json::json!({
            "event": "act", "thread": "t-1", "turn": 1, "act": "act-b", "kind": "read",
            "title": "docs", "state": "done"
        })),
        true,
    );
    let turn = &state.turns()[0];
    assert_eq!(
        turn.acts.iter().map(|act| act.at).collect::<Vec<_>>(),
        vec![Some(8), Some(8)]
    );
    let parts = turn.parts();
    assert_eq!(
        parts.work,
        vec![
            WorkPart::Said("Looking."),
            WorkPart::Act(&turn.acts[0]),
            WorkPart::Act(&turn.acts[1]),
        ]
    );
    assert_eq!(parts.answer, vec![AnswerPart::Text("Found it.")]);
}

#[test]
fn what_a_subagent_says_before_an_act_is_work_and_after_its_last_act_its_answer() {
    let rec = parse_turn(&serde_json::json!({
        "turn": 1, "message": "Look", "answer": "", "state": "done",
        "subagents": [{
            "subagent": "sub-1", "title": "Helper", "state": "done",
            "messages": [
                { "role": "prompt", "text": "Check the layout" },
                { "role": "answer", "text": "I'll read it.\n\nFound two files." },
                { "role": "prompt", "text": "And the docs" },
                { "role": "answer", "text": "Né docs." }
            ],
            "acts": [
                { "act": "act-0", "kind": "read", "title": "README.md", "state": "done", "at": 0 },
                { "act": "act-1", "kind": "read", "title": "Cargo.toml", "state": "done", "at": 13 },
                { "act": "act-2", "kind": "search", "title": "docs", "state": "done", "at": 31 }
            ]
        }]
    }))
    .unwrap();
    let sub = &rec.subagents[0];
    assert_eq!(sub.answered_len(), 40, "its prompts are none of what it answered");
    let shown = |sub: &Subagent| subagent_timeline(&rec, sub, None);
    assert_eq!(
        shown(sub),
        [
            "prompt 0: Check the layout",
            "acts: act-0",
            "said: I'll read it.",
            "acts: act-1",
            "said: Found two files.",
            "prompt 2: And the docs",
            "acts: act-2",
            "said: Né docs."
        ],
        "an act's place counts over all the subagent answered, and one that falls where a prompt does follows it"
    );

    let mut odd = sub.clone();
    odd.acts[1].at = Some(33);
    odd.acts[2].at = Some(400);
    assert_eq!(
        shown(&odd),
        [
            "prompt 0: Check the layout",
            "acts: act-0,act-1",
            "said: I'll read it.\n\nFound two files.",
            "prompt 2: And the docs",
            "said: Né docs.",
            "acts: act-2"
        ],
        "an act never falls within a character or past the end"
    );

    let mut old = sub.clone();
    for act in &mut old.acts {
        act.at = None;
    }
    assert_eq!(
        shown(&old),
        [
            "prompt 0: Check the layout",
            "acts: act-0,act-1,act-2",
            "said: I'll read it.\n\nFound two files.",
            "prompt 2: And the docs",
            "said: Né docs."
        ],
        "acts from a record that kept no places come before the answer"
    );
}

fn subagent_timeline(turn: &Turn, sub: &Subagent, live: Option<&LiveFooter<'_>>) -> Vec<String> {
    sub.timeline_settled(turn, live)
        .into_iter()
        .map(|item| match item {
            TimelineItem::Prompt { message, text } => format!("prompt {message}: {text}"),
            TimelineItem::Prose(text) => format!("said: {text}"),
            TimelineItem::WorkBurst { key, entries } => {
                let ids: Vec<_> = entries
                    .iter()
                    .filter_map(|entry| entry.act())
                    .map(|act| act.id.as_str())
                    .collect();
                assert_eq!(key, format!("burst:{}", ids[0]));
                format!("acts: {}", ids.join(","))
            }
            TimelineItem::GeneratedImage(card) => format!("image: {}", card.image.id),
            TimelineItem::Recording(id, _) => format!("recording: {id}"),
            TimelineItem::InspectViewer(id, _) => format!("viewer: {id}"),
            other => panic!("{other:?}"),
        })
        .collect()
}

proptest::proptest! {
    #[test]
    fn a_subagents_prompts_words_and_acts_all_show_once_and_in_order(
        texts in proptest::collection::vec("[aé \n]{0,12}", 0..6),
        acts in proptest::collection::vec((proptest::option::of(0usize..80), 0usize..4), 0..8),
        working: bool,
    ) {
        let states = ["pending", "working", "done", "failed"];
        let messages: Vec<_> = texts
            .iter()
            .enumerate()
            .map(|(n, text)| serde_json::json!({"role": if n % 2 == 0 {"prompt"} else {"answer"}, "text": text}))
            .collect();
        let acts: Vec<_> = acts
            .iter()
            .enumerate()
            .map(|(n, (at, state))| serde_json::json!({
                "act": format!("act-{n}"), "kind": "read", "title": "file", "state": states[*state], "at": at
            }))
            .collect();
        let turn = parse_turn(&serde_json::json!({
            "turn": 1, "message": "Look", "answer": "", "state": "working",
            "subagents": [{"subagent": "sub-1", "title": "Helper", "state": if working {"working"} else {"done"},
                "messages": messages, "acts": acts}]
        }))
        .unwrap();
        let sub = &turn.subagents[0];
        let live = sub.live_footer(&turn);
        proptest::prop_assert_eq!(live.is_some(), working);
        let (mut prompts, mut said, mut shown) = (Vec::new(), String::new(), Vec::new());
        for item in sub.timeline_settled(&turn, live.as_ref()) {
            match item {
                TimelineItem::Prompt { message, text } => {
                    proptest::prop_assert_eq!(text, &sub.messages[message].text);
                    prompts.push(message);
                }
                TimelineItem::Prose(text) => said.push_str(text),
                TimelineItem::WorkBurst { entries, .. } => {
                    shown.extend(entries.iter().filter_map(|entry| entry.act()).map(|act| act.id.clone()));
                }
                other => proptest::prop_assert!(false, "{:?}", other),
            }
        }
        shown.extend(live.as_ref().and_then(|footer| footer.act).map(|act| act.id.clone()));
        shown.sort_unstable();
        let every: Vec<_> = sub.acts.iter().map(|act| act.id.clone()).collect();
        proptest::prop_assert_eq!(shown, every);
        let asked: Vec<_> = (0..texts.len()).step_by(2).filter(|n| !texts[*n].trim().is_empty()).collect();
        proptest::prop_assert_eq!(prompts, asked);
        let letters = |text: &str| text.chars().filter(|c| !c.is_whitespace()).collect::<String>();
        let answered: String = texts.iter().skip(1).step_by(2).map(String::as_str).collect();
        proptest::prop_assert_eq!(letters(&said), letters(&answered));
    }

    #[test]
    fn a_subagent_reads_the_same_as_it_works_and_after_a_refresh(
        steps in proptest::collection::vec((0usize..4, "[aé]{1,3}"), 1..16),
    ) {
        let mut state = connected_state(true);
        let about = |event: &str| serde_json::json!({
            "event": event, "thread": "t-1", "turn": 1, "subagent": "sub-1", "title": "Helper", "state": "working"
        });
        state.apply(AgentEvent::Sent { thread: "t-1".into(), turn: 1 }, true);
        state.apply(lever_event(serde_json::json!({
            "event": "message", "thread": "t-1", "turn": 1, "text": "Look"
        })), true);
        state.apply(lever_event(about("subagent")), true);
        let mut messages: Vec<serde_json::Value> = Vec::new();
        let (mut acts, mut order, mut answered) = (Vec::new(), 0, 0);
        let mut came: Vec<(&str, String)> = Vec::new();
        for (kind, text) in &steps {
            let mut event;
            if *kind == 0 {
                event = about("subagent-act");
                event["act"] = format!("act-{order}").into();
                event["kind"] = "read".into();
                event["state"] = "done".into();
                event["at"] = answered.into();
                event["order"] = order.into();
                acts.push(event.clone());
                match came.last_mut() {
                    Some(("acts", ids)) => *ids = format!("{ids},act-{order}"),
                    _ => came.push(("acts", format!("act-{order}"))),
                }
                order += 1;
            } else {
                let role = if *kind == 3 { "answer" } else { "prompt" };
                let after = came.last().map(|(kind, _)| *kind);
                let goes_on = messages.last().is_some_and(|last| last["role"] == role)
                    && (role == "answer" || (*kind == 2 && after == Some("prompt")));
                let lead = if goes_on && after == Some("acts") { "\n\n" } else { "" };
                let said = format!("{lead}{text}");
                if role == "answer" {
                    answered += said.len();
                }
                event = about("subagent-text");
                event["role"] = role.into();
                event["text"] = said.clone().into();
                if goes_on {
                    let last = messages.last_mut().unwrap();
                    event["order"] = last["order"].clone();
                    last["text"] = format!("{}{said}", last["text"].as_str().unwrap()).into();
                } else {
                    event["order"] = order.into();
                    order += 1;
                    messages.push(serde_json::json!({"role": role, "text": said, "order": event["order"]}));
                }
                match came.last_mut() {
                    Some((last, whole)) if goes_on && *last == role => whole.push_str(text),
                    _ => came.push((role, text.clone())),
                }
            }
            state.apply(lever_event(event), true);
        }
        let mut prompts = messages.iter().enumerate().filter(|(_, message)| message["role"] == "prompt");
        let expected: Vec<_> = came
            .iter()
            .map(|(kind, text)| match *kind {
                "prompt" => format!("prompt {}: {text}", prompts.next().unwrap().0),
                "answer" => format!("said: {text}"),
                _ => format!("acts: {text}"),
            })
            .collect();
        let turn = &state.turns()[0];
        proptest::prop_assert_eq!(subagent_timeline(turn, &turn.subagents[0], None), expected.clone());
        let turn = parse_turn(&serde_json::json!({
            "turn": 1, "message": "Look", "answer": "", "state": "working",
            "subagents": [{"subagent": "sub-1", "title": "Helper", "state": "working",
                "messages": messages, "acts": acts}]
        }))
        .unwrap();
        proptest::prop_assert_eq!(subagent_timeline(&turn, &turn.subagents[0], None), expected);
    }

    #[test]
    fn the_start_of_a_brief_is_bounded_and_cuts_no_word_or_link(
        raw in "([a-z]{1,12}|[a-z]{90,300}|\\[a b\\]\\(https://example\\.org/[a-z/:]{1,300}\\)|[é湖、]{1,60}|\n|\n\n| ){0,400}",
    ) {
        let text = raw.trim();
        let long = text.lines().count() > 12 || text.chars().count() > 800;
        let start = brief_start(&raw);
        proptest::prop_assert_eq!(start.is_some(), long);
        if let Some(start) = start {
            let start = start.strip_suffix('…').unwrap().trim_end();
            let rest = text.strip_prefix(start).unwrap();
            proptest::prop_assert!(start.lines().count() <= 12 && start.chars().count() <= 800);
            let before = start.rsplit(char::is_whitespace).next().unwrap();
            let after = rest.split(char::is_whitespace).next().unwrap();
            let letters = before.chars().count() + after.chars().count();
            proptest::prop_assert!(after.is_empty() || letters > 100, "{before} {after}");
            let open = before.rfind("https://").map(|at| &before[at..]);
            let ended = |link: &str| link.contains(|c: char| c == ')' || !c.is_ascii());
            proptest::prop_assert!(
                after.is_empty() || !after.starts_with(|c: char| c.is_ascii()) || open.is_none_or(ended),
                "{before} {after}"
            );
        }
    }
}

proptest::proptest! {
    #[test]
    fn a_brief_without_spaces_starts_with_whole_links_and_is_no_shorter_than_it_must_be(
        parts in proptest::collection::vec(
            "([湖鷺]{1,60}|\\[湖\\]\\((https|crowbar-thread|web\\+x\\.y)://[a-z./:-]{1,40}(\\([a-z]{1,9}\\))?[a-z]{0,40}\\))",
            1..80,
        ),
    ) {
        let raw = parts.concat();
        let start = brief_start(&raw);
        proptest::prop_assert_eq!(start.is_some(), raw.chars().count() > 800);
        if let Some(start) = start {
            let start = start.strip_suffix(" …").unwrap();
            let mut left = raw.strip_prefix(start).unwrap().len();
            let mut cut = "";
            for text in parts.iter().rev() {
                if left < text.len() {
                    cut = if left > 0 && text.starts_with('[') { &text[..text.len() - left] } else { "" };
                    break;
                }
                left -= text.len();
            }
            proptest::prop_assert!("[湖](".starts_with(cut), "{cut}");
            proptest::prop_assert!((680..=800).contains(&start.chars().count()), "{start}");
        }
    }

    #[test]
    fn an_excerpt_holds_no_character_that_hides_or_turns_text(
        raw in "([a-z]{1,9}|[#>*-]|[ \n\t]|[\\x00-\\x1f\u{7f}\u{85}\u{200b}-\u{200f}\u{202a}-\u{202e}\u{2066}-\u{2069}]){0,40}",
        max in 2..60usize,
    ) {
        use crowbar_ipc::root_helper::unseen;
        use crowbar_protocol::lever::UpdateProject;
        let excerpt = super::types::single_line_excerpt(&raw, max);
        if let Some(excerpt) = &excerpt {
            proptest::prop_assert!(!excerpt.chars().any(UpdateProject::unsafe_character), "{excerpt:?}");
            proptest::prop_assert!(!excerpt.chars().all(|c| unseen(c) || c == ' '), "{excerpt:?}");
            proptest::prop_assert!(excerpt.chars().count() <= max);
        } else {
            proptest::prop_assert!(!raw.contains(|c: char| c.is_ascii_lowercase()), "{raw:?}");
        }
    }
}

#[test]
fn a_brief_whose_links_close_early_keeps_the_words_after_them() {
    let lake = "湖".repeat(1000);
    for link in [
        "[a](https://b.org)",
        "(https://b.org/c_(d))",
        "[a](crowbar-thread://t-1)",
    ] {
        let start = brief_start(&format!("{link}{lake}")).unwrap();
        assert_eq!(start.chars().count(), 802, "{link}");
    }
    let before = "湖".repeat(790);
    for address in ["crowbar-thread://t-0123456789", "https://b.org/c_(d)_(e)"] {
        let start = brief_start(&format!("{before}{address}{lake}")).unwrap();
        assert_eq!(start, format!("{before} …"), "{address}");
    }
}

#[test]
fn a_long_brief_with_no_spaces_still_has_a_start() {
    let lake = "湖のほとりで青鷺を探す。";
    let start = brief_start(&lake.repeat(300)).unwrap();
    assert_eq!(start.chars().count(), 802);
    assert_eq!(
        brief_start(&format!("要約 {}", lake.repeat(300)))
            .unwrap()
            .chars()
            .count(),
        802
    );
    let before = lake.repeat(60);
    let linked = format!("{before}https://example.org/{}{lake}", "a".repeat(200));
    assert_eq!(brief_start(&linked).unwrap(), format!("{before} …"));
}

#[test]
fn a_subagents_act_falls_where_its_answer_had_come_to_and_an_update_leaves_it_there() {
    let mut state = connected_state(true);
    state.apply(
        AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 1,
        },
        true,
    );
    let mut apply = |value: serde_json::Value| state.apply(lever_event(value), true);
    apply(serde_json::json!({ "event": "message", "thread": "t-1", "turn": 1, "text": "Look" }));
    apply(serde_json::json!({
        "event": "subagent", "thread": "t-1", "turn": 1, "subagent": "sub-1", "title": "Helper", "state": "working"
    }));
    let text = |role: &str, text: &str| {
        serde_json::json!({
            "event": "subagent-text", "thread": "t-1", "turn": 1, "subagent": "sub-1", "role": role, "text": text
        })
    };
    let act = |id: &str, state: &str, at: Option<u64>| {
        let mut event = serde_json::json!({
            "event": "subagent-act", "thread": "t-1", "turn": 1, "subagent": "sub-1",
            "act": id, "kind": "read", "title": "README.md", "state": state
        });
        if let Some(at) = at {
            event["at"] = at.into();
        }
        event
    };
    apply(text("prompt", "Check the layout"));
    apply(text("answer", "Reading it."));
    apply(act("act-a", "working", Some(11)));
    apply(act("act-b", "working", None));
    apply(text("answer", "\n\nFound two files."));
    apply(act("act-b", "done", None));
    let sub = &state.turns()[0].subagents[0];
    assert_eq!(
        sub.acts.iter().map(|act| act.at).collect::<Vec<_>>(),
        vec![Some(11), Some(11)]
    );
    let turn = &state.turns()[0];
    assert_eq!(
        subagent_timeline(turn, sub, None),
        [
            "prompt 0: Check the layout",
            "said: Reading it.",
            "acts: act-a,act-b",
            "said: Found two files."
        ]
    );
    let live = sub.live_footer(turn).unwrap();
    assert_eq!(live.act.map(|act| act.id.as_str()), Some("act-a"));
    assert_eq!(subagent_timeline(turn, sub, Some(&live))[2], "acts: act-b");
}

#[test]
fn claude_question_plan_rendering_and_pending_mode_switch_reset() {
    use super::types::{DetailLine, RequestQuestion, RequestQuestionOption, request_detail_lines};
    use crowbar_protocol::lever::{
        HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceModelsConfig, InstancesSnapshot,
        NewThreadStart,
    };
    use std::collections::BTreeMap;

    let msg = parse_agent_event(&serde_json::json!({
        "event": "request",
        "thread": "t-q",
        "turn": 1,
        "request": "r-q",
        "kind": "question",
        "title": "Database",
        "detail": "Which database?",
        "questions": [{
            "id": "q-1",
            "header": "Database",
            "prompt": "Which database?",
            "multi_select": false,
            "options": [
                { "id": "option-1", "label": "PostgreSQL", "description": "Acid SQL" },
                { "id": "option-2", "label": "SQLite" }
            ]
        }],
        "answers": [{ "answer": "option-1", "name": "PostgreSQL" }, { "answer": "option-2", "name": "SQLite" }, { "answer": "no", "name": "Skip" }],
        "state": "waiting"
    }))
    .unwrap();
    let req = match msg {
        AgentEvent::Request { request, .. } => request,
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(
        req.questions,
        vec![RequestQuestion {
            id: "q-1".into(),
            header: Some("Database".into()),
            prompt: "Which database?".into(),
            multi_select: false,
            options: vec![
                RequestQuestionOption {
                    id: "option-1".into(),
                    label: "PostgreSQL".into(),
                    description: Some("Acid SQL".into()),
                    preview: None,
                },
                RequestQuestionOption {
                    id: "option-2".into(),
                    label: "SQLite".into(),
                    description: None,
                    preview: None,
                },
            ],
            answer: None,
        }]
    );
    assert_eq!(req.answer_name("option-1"), "PostgreSQL");
    assert_eq!(req.answer_name("PostgreSQL"), "PostgreSQL");
    assert_eq!(req.answer_name("reply"), "Answered");
    assert_eq!(req.answer_name("no"), "Skip");

    let plan_lines = request_detail_lines("plan", "- Step one\n+ Step two");
    assert!(plan_lines.iter().all(|(kind, _)| *kind == DetailLine::Plain));
    let question_lines = request_detail_lines("question", "- Option A\n+ Option B");
    assert!(question_lines.iter().all(|(kind, _)| *kind == DetailLine::Plain));
    let edit_lines = request_detail_lines("edit", "-old\n+new");
    assert_eq!(edit_lines[0].0, DetailLine::Removed);
    assert_eq!(edit_lines[1].0, DetailLine::Added);

    let mut state = AgentState::new(true);
    state.set_connected_for_test(true);
    state.apply(
        AgentEvent::Instances(InstancesSnapshot {
            copy_retention: Default::default(),
            project_delegation: vec![],
            delegation: Default::default(),
            instances: vec![
                HarnessInstanceStatus {
                    config: HarnessInstanceConfig {
                        id: "claude-code".into(),
                        kind: HarnessKind::ClaudeCode,
                        name: "Claude Code".into(),
                        accent: "#e38b55".into(),
                        enabled: true,
                        program: "/usr/local/bin/claude".into(),
                        args: Vec::new(),
                        env: BTreeMap::new(),
                        sensitive_env: Vec::new(),
                        config_dir: None,
                        free_hosted_models: false,
                        background_compaction: None,
                        prompt_suggestions: true,
                        models: InstanceModelsConfig::default(),
                        watch_paths: Vec::new(),
                    },
                    builtin: true,
                    installed: true,
                    state: crowbar_protocol::lever::InstanceState::SignedIn,
                    version: None,
                    signed_in_as: None,
                    state_detail: None,
                    sensitive_env_set: Vec::new(),
                    keyring_locked: false,
                },
                HarnessInstanceStatus {
                    config: HarnessInstanceConfig {
                        id: "opencode".into(),
                        kind: HarnessKind::OpenCode,
                        name: "OpenCode".into(),
                        accent: "#74b49b".into(),
                        enabled: true,
                        program: "/usr/local/bin/opencode".into(),
                        args: Vec::new(),
                        env: BTreeMap::new(),
                        sensitive_env: Vec::new(),
                        config_dir: None,
                        free_hosted_models: false,
                        background_compaction: None,
                        prompt_suggestions: true,
                        models: InstanceModelsConfig::default(),
                        watch_paths: Vec::new(),
                    },
                    builtin: true,
                    installed: true,
                    state: crowbar_protocol::lever::InstanceState::Ready,
                    version: None,
                    signed_in_as: None,
                    state_detail: None,
                    sensitive_env_set: Vec::new(),
                    keyring_locked: false,
                },
            ],
            new_thread: NewThreadStart::default(),
            last_pick: Default::default(),
            settings_path: None,
            settings_error: None,
            titles: Default::default(),
        }),
        true,
    );
    state.apply(
        AgentEvent::Offer(Offer {
            instance: Some("opencode".into()),
            models: vec![ModelInfo {
                auto_unavailable: false,
                id: "gpt-5".into(),
                name: "GPT-5".into(),
                provider: Some("OpenAI".into()),
                provider_name: None,
                starred: false,
                added: false,
                switches: Default::default(),
            }],
            access_source: None,
            requires_mode: false,
            modes: vec![
                ModeInfo {
                    id: "ask-first".into(),
                    name: "Ask first".into(),
                },
                ModeInfo {
                    id: "plan".into(),
                    name: "Plan".into(),
                },
            ],
            default_model: None,
            free_hosted_models: false,
            supported: true,
            steering: true,
        }),
        true,
    );
    state.apply(
        AgentEvent::Offer(Offer {
            instance: Some("claude-code".into()),
            models: vec![ModelInfo {
                auto_unavailable: false,
                id: "sonnet".into(),
                name: "Sonnet".into(),
                provider: Some("Claude".into()),
                provider_name: None,
                starred: false,
                added: false,
                switches: Default::default(),
            }],
            access_source: None,
            requires_mode: false,
            modes: vec![
                ModeInfo {
                    id: "ask-first".into(),
                    name: "Ask first".into(),
                },
                ModeInfo {
                    id: "accept-edits".into(),
                    name: "Accept edits".into(),
                },
                ModeInfo {
                    id: "auto".into(),
                    name: "Auto".into(),
                },
                ModeInfo {
                    id: "plan".into(),
                    name: "Plan".into(),
                },
                ModeInfo {
                    id: "full-access".into(),
                    name: "Full access".into(),
                },
            ],
            default_model: None,
            free_hosted_models: false,
            supported: true,
            steering: true,
        }),
        true,
    );
    state.pick_mode("accept-edits");
    assert_eq!(state.pending_mode(), Some("accept-edits"));

    state.pick_instance_model("opencode", "gpt-5");
    assert_eq!(state.pending_mode(), None);

    state.clear_instance_offers_for_test();
    state.set_pending_mode_for_test(Some("auto".into()));
    state.apply(
        AgentEvent::Offer(Offer {
            instance: Some("opencode".into()),
            models: vec![],
            access_source: None,
            requires_mode: false,
            modes: vec![ModeInfo {
                id: "ask-first".into(),
                name: "Ask first".into(),
            }],
            default_model: None,
            free_hosted_models: false,
            supported: true,
            steering: true,
        }),
        true,
    );
    assert_eq!(state.pending_mode(), Some("auto"));
    assert_eq!(
        state.shown_mode().as_deref(),
        Some(crowbar_protocol::lever::CHOOSE_ACCESS)
    );
    assert_eq!(
        state.access_problem(),
        Some(crowbar_protocol::lever::HARNESS_WITHOUT_AUTO)
    );

    state.set_thread_for_test(Some("t-q".into()));
    state.apply(
        AgentEvent::Message {
            thread: "t-q".into(),
            turn: 1,
            text: "Choose a database".into(),
            origin: None,
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            sender: None,
        },
        true,
    );
    state.apply(
        AgentEvent::Request {
            thread: "t-q".into(),
            turn: 1,
            request: req,
        },
        true,
    );
    assert_eq!(state.begin_answer_question("r-q", &BTreeMap::new()), None);
    let mut responses = BTreeMap::new();
    responses.insert("q-1".into(), "PostgreSQL".into());
    assert_eq!(state.begin_answer_question("r-q", &responses).as_deref(), Some("t-q"));
}

fn asked(questions: &[(&str, bool, &[&str], Option<&str>)]) -> Request {
    let questions = questions
        .iter()
        .enumerate()
        .map(|(index, (prompt, multi, options, answer))| {
            serde_json::json!({
                "id": format!("q-{index}"),
                "prompt": prompt,
                "multi_select": multi,
                "options": options.iter().enumerate()
                    .map(|(n, label)| serde_json::json!({"id": format!("option-{n}"), "label": label}))
                    .collect::<Vec<_>>(),
                "answer": answer,
            })
        })
        .collect::<Vec<_>>();
    let event = parse_agent_event(&serde_json::json!({
        "event": "request", "thread": "t-q", "turn": 1, "request": "r-q", "kind": "question",
        "title": "Question", "questions": questions,
        "answers": [{"answer": "no", "name": "Skip"}], "state": "waiting"
    }));
    match event {
        Some(AgentEvent::Request { request, .. }) => request,
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn a_settled_question_pairs_each_question_with_what_became_of_it() {
    use QuestionOutcome::{Answer, Skipped, Withdrawn};
    let outcomes = |request: &Request, turn: TurnState| {
        request.question_record(&request_view(&turn, request)).map(|record| {
            let each = record.questions.into_iter().map(|q| q.outcome).collect::<Vec<_>>();
            (each, record.kept)
        })
    };
    let several: [(&str, bool, &[&str], Option<&str>); 3] = [
        ("Which store?", false, &["SQLite", "In-memory"], Some("SQLite")),
        ("Which checks?", true, &["Clippy", "Tests"], Some("Clippy, Tests")),
        ("What is the file called?", false, &[], Some("jobs.db")),
    ];

    let mut request = asked(&several);
    assert_eq!(outcomes(&request, TurnState::Working), None);

    request.state = RequestState::Answered;
    request.answer = Some("Which store?: SQLite; Which checks?: Clippy, Tests; What is…".into());
    let own = ["SQLite", "Clippy, Tests", "jobs.db"].map(|answer| Some(Answer(answer.into())));
    assert_eq!(outcomes(&request, TurnState::Done), Some((own.to_vec(), None)));

    for question in &mut request.questions {
        question.answer = None;
    }
    let kept = request.answer.clone().map(Answer);
    assert_eq!(outcomes(&request, TurnState::Done), Some((vec![None; 3], kept.clone())));

    let mut one = asked(&several[..1]);
    one.questions[0].answer = None;
    one.state = RequestState::Answered;
    one.answer = Some("SQLite".into());
    assert_eq!(
        outcomes(&one, TurnState::Done),
        Some((vec![Some(Answer("SQLite".into()))], None))
    );

    request.questions[0].answer = Some("SQLite".into());
    let partly = vec![Some(Answer("SQLite".into())), None, None];
    assert_eq!(outcomes(&request, TurnState::Done), Some((partly, kept)));
    request.questions[0].answer = None;

    request.answer = Some("no".into());
    assert_eq!(
        outcomes(&request, TurnState::Done),
        Some((vec![Some(Skipped); 3], None))
    );

    for typed in ["no", "never"] {
        let mut one = asked(&several[2..]);
        one.state = RequestState::Answered;
        one.answer = Some(typed.into());
        one.questions[0].answer = Some(typed.into());
        assert!(!one.declined(), "{typed}");
        assert_eq!(one.answer_name(typed), typed);
        assert_eq!(
            outcomes(&one, TurnState::Done),
            Some((vec![Some(Answer(typed.into()))], None))
        );
    }

    request.state = RequestState::Withdrawn;
    assert_eq!(
        outcomes(&request, TurnState::Done),
        Some((vec![Some(Withdrawn); 3], None))
    );

    let mut waiting = asked(&several);
    for question in &mut waiting.questions {
        question.answer = None;
    }
    assert_eq!(
        outcomes(&waiting, TurnState::Interrupted),
        Some((vec![Some(Withdrawn); 3], None))
    );
    waiting.sending = Some("no".into());
    assert_eq!(outcomes(&waiting, TurnState::Working), None);
}

fn field(label: &str, lines: &[&str]) -> ActionField {
    ActionField {
        label: label.into(),
        lines: lines.iter().map(|l| (*l).into()).collect(),
    }
}

#[test]
fn an_apps_start_card_names_the_app_and_what_it_opens() {
    let names = |id: &str| (id == "chromium.desktop").then(|| "Chromium".to_string());
    let card = action_request(
        "crowbar_apps_start",
        r#"{"id":"chromium.desktop","link":"https://example.org"}"#,
        names,
    )
    .expect("apps start is an action");
    assert_eq!(card.heading, "Start Chromium");
    assert_eq!(card.fields, vec![field("Link", &["https://example.org"])]);
    assert!(!card.shows_detail);
    assert_eq!(card.app.as_deref(), Some("chromium.desktop"));

    let card = action_request("Explore: crowbar_apps_start", r#"{"id":"chromium.desktop"}"#, names)
        .expect("a subagent's apps start is an action");
    assert_eq!(card.heading, "Start Chromium");

    let card = action_request(
        "mcp__crowbar__apps_start",
        r#"{"id":"org.example.Viewer.desktop","files":["/home/crowbar/a.pdf","/home/crowbar/b.pdf"],"for":"person"}"#,
        names,
    )
    .unwrap();
    assert_eq!(card.heading, "Start org.example.Viewer");
    assert_eq!(
        card.fields,
        vec![
            field("Files", &["/home/crowbar/a.pdf", "/home/crowbar/b.pdf"]),
            field("For", &["person"]),
        ]
    );
}

#[test]
fn an_action_card_shows_its_fields_and_never_a_secret_one() {
    let mut network = crowbar_actions::describe::descriptor_for(crowbar_actions::describe::ActionId::AppearanceSet);
    network.summary = "Join a Wi-Fi network.".into();
    network.input_schema = serde_json::json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "passphrase": { "type": "string", "writeOnly": true },
            "remember": { "type": "boolean" }
        }
    });
    let card = action_request_for(
        &network,
        r#"{"passphrase":"hunter22","remember":true,"name":"Home"}"#,
        |_| None,
    );
    assert_eq!(card.heading, "Join a Wi-Fi network.");
    assert_eq!(card.fields, vec![field("Name", &["Home"]), field("Remember", &["Yes"])]);
    assert!(!card.shows_detail);

    let card = action_request_for(&network, "Home hunter22", |_| None);
    assert!(card.fields.is_empty() && !card.shows_detail);
    let card = action_request("crowbar_appearance_set", "theme light", |_| None).unwrap();
    assert!(card.fields.is_empty() && card.shows_detail);

    let card = action_request(
        "crowbar_appearance_set",
        r#"{"reduced_motion":false,"theme":"light"}"#,
        |_| None,
    )
    .unwrap();
    assert_eq!(
        card.fields,
        vec![field("Theme", &["light"]), field("Reduced motion", &["No"])]
    );

    let card = action_request(
        "crowbar_theme_edit",
        r##"{"id":"night","expected_revision":3,"color":{"action":"set","role":"accent","value":"#336699"}}"##,
        |_| None,
    )
    .unwrap();
    let shown: Vec<_> = card.fields.iter().flat_map(|field| &field.lines).collect();
    assert!(shown.iter().any(|line| *line == "night"), "{shown:?}");
    assert!(
        shown
            .iter()
            .any(|line| line.contains("accent") && line.contains("#336699")),
        "{shown:?}"
    );
}

#[test]
fn a_git_clone_card_omits_the_unvalidated_remote_even_if_the_arguments_are_incomplete() {
    let card = action_request(
        "crowbar_git_clone",
        r#"{"remote":"https://name:private@example.org/book","destination":"/work/Book"}"#,
        |_| None,
    )
    .unwrap();
    assert_eq!(card.fields, vec![field("Destination", &["/work/Book"])]);
    assert!(!card.shows_detail);
    let card = action_request("crowbar_git_clone", "private", |_| None).unwrap();
    assert!(card.fields.is_empty() && !card.shows_detail);
}

#[test]
fn a_request_for_no_action_is_no_action_card() {
    assert_eq!(action_request("crowbar_desktop_context", "{}", |_| None), None);
    assert_eq!(action_request("grep -n PS1 /etc/bash/bashrc", "", |_| None), None);
    assert_eq!(action_request("apps_start", "{}", |_| None), None);
}

fn instance_status(
    id: &str,
    kind: crowbar_protocol::lever::HarnessKind,
    name: &str,
    accent: &str,
    enabled: bool,
    state: crowbar_protocol::lever::InstanceState,
    free_hosted_models: bool,
) -> crowbar_protocol::lever::HarnessInstanceStatus {
    crowbar_protocol::lever::HarnessInstanceStatus {
        config: crowbar_protocol::lever::HarnessInstanceConfig {
            id: id.into(),
            kind,
            name: name.into(),
            accent: accent.into(),
            enabled,
            program: id.into(),
            config_dir: None,
            args: Vec::new(),
            env: Default::default(),
            sensitive_env: Vec::new(),
            free_hosted_models,
            background_compaction: None,
            prompt_suggestions: true,
            models: Default::default(),
            watch_paths: Vec::new(),
        },
        builtin: true,
        installed: state != crowbar_protocol::lever::InstanceState::NotInstalled,
        state,
        version: None,
        signed_in_as: None,
        state_detail: None,
        sensitive_env_set: Vec::new(),
        keyring_locked: state == crowbar_protocol::lever::InstanceState::Locked,
    }
}

fn instances_snapshot(
    instances: Vec<crowbar_protocol::lever::HarnessInstanceStatus>,
) -> crowbar_protocol::lever::InstancesSnapshot {
    crowbar_protocol::lever::InstancesSnapshot {
        copy_retention: Default::default(),
        project_delegation: vec![],
        delegation: Default::default(),
        instances,
        new_thread: Default::default(),
        last_pick: Default::default(),
        titles: Default::default(),
        settings_path: None,
        settings_error: None,
    }
}

#[test]
fn wire_parses_thread_move_events_resumed_fields_and_model_set() {
    use crowbar_protocol::lever::HarnessKind;

    let updated = parse_agent_event(&serde_json::json!({
        "event": "thread-updated",
        "thread": "t-1",
        "instance": "claude-code",
        "session_instance": "opencode",
        "harness_name": "Claude Code",
        "model": "claude-sonnet-4-6",
        "mode": "ask-first",
        "pending_move": {
            "from_instance": "opencode",
            "from_harness_name": "OpenCode",
            "from_kind": "opencode",
            "from_accent": "#49D7E8",
            "from_model": "anthropic/claude-opus-5-5",
            "to_instance": "claude-code",
            "to_harness_name": "Claude Code",
            "to_kind": "claude-code",
            "to_accent": "#D97757",
            "to_model": "claude-sonnet-4-6",
            "mode_changed_to": "ask-first",
            "pre_pending_mode": "accept-edits"
        }
    }));
    let Some(AgentEvent::ThreadUpdated {
        thread,
        instance,
        session_instance,
        harness_name,
        model,
        mode,
        pending_move: Some(Some(pm)),
        ..
    }) = updated
    else {
        panic!("expected ThreadUpdated with pending_move, got {updated:?}");
    };
    assert_eq!(thread, "t-1");
    assert_eq!(instance.as_deref(), Some("claude-code"));
    assert_eq!(session_instance.as_deref(), Some("opencode"));
    assert_eq!(harness_name.as_deref(), Some("Claude Code"));
    assert_eq!(model.as_deref(), Some("claude-sonnet-4-6"));
    assert_eq!(mode.as_deref(), Some("ask-first"));
    assert_eq!(pm.from_kind, Some(HarnessKind::OpenCode));
    assert_eq!(pm.to_kind, Some(HarnessKind::ClaudeCode));
    assert_eq!(pm.mode_changed_to.as_deref(), Some("ask-first"));
    assert_eq!(pm.pre_pending_mode.as_deref(), Some("accept-edits"));

    let cleared = parse_agent_event(&serde_json::json!({
        "event": "thread-updated",
        "thread": "t-1",
        "pending_move": null
    }));
    assert!(matches!(
        cleared,
        Some(AgentEvent::ThreadUpdated {
            pending_move: Some(None),
            ..
        })
    ));

    let moved_ev = parse_agent_event(&serde_json::json!({
        "event": "thread-moved",
        "thread": "t-1",
        "turn": 2,
        "from_instance": "opencode",
        "from_harness_name": "OpenCode",
        "from_kind": "opencode",
        "from_accent": "#49D7E8",
        "from_model": "anthropic/claude-opus-5-5",
        "to_instance": "claude-code",
        "to_harness_name": "Claude Code",
        "to_kind": "claude-code",
        "to_accent": "#D97757",
        "to_model": "claude-sonnet-4-6",
        "mode_changed_to": "ask-first",
        "failed": false,
        "created_at": 1_700_000_000
    }));
    let Some(AgentEvent::ThreadMoved { thread, moved }) = moved_ev else {
        panic!("expected ThreadMoved, got {moved_ev:?}");
    };
    assert_eq!(thread, "t-1");
    assert_eq!(moved.turn, 2);
    assert_eq!(moved.to_instance, "claude-code");
    assert!(!moved.failed);

    let model_set = parse_agent_event(&serde_json::json!({
        "reply": "model-set",
        "thread": "t-1",
        "instance": "claude-code",
        "harness_name": "Claude Code",
        "model": "claude-sonnet-4-6",
        "mode": "ask-first"
    }));
    assert_eq!(
        model_set,
        Some(AgentEvent::ModelSet {
            thread: "t-1".into(),
            instance: Some("claude-code".into()),
            harness_name: Some("Claude Code".into()),
            model: "claude-sonnet-4-6".into(),
            mode: Some("ask-first".into()),
        })
    );

    let resumed = parse_agent_event(&serde_json::json!({
        "reply": "resumed",
        "thread": "t-1",
        "title": "Cross harness",
        "cwd": "/tmp",
        "instance": "claude-code",
        "session_instance": "opencode",
        "harness_name": "Claude Code",
        "model": "claude-sonnet-4-6",
        "working": false,
        "pending_move": {
            "from_instance": "opencode",
            "from_harness_name": "OpenCode",
            "to_instance": "claude-code",
            "to_harness_name": "Claude Code",
            "to_model": "claude-sonnet-4-6"
        },
        "moves": [{
            "turn": 1,
            "from_instance": "claude-work",
            "from_harness_name": "Claude Work",
            "to_instance": "opencode",
            "to_harness_name": "OpenCode",
            "created_at": 100
        }],
        "turns": []
    }));
    let Some(AgentEvent::Resumed(record)) = resumed else {
        panic!("expected Resumed, got {resumed:?}");
    };
    assert_eq!(record.session_instance.as_deref(), Some("opencode"));
    assert!(record.pending_move.is_some());
    assert_eq!(record.moves.len(), 1);
    assert_eq!(record.moves[0].turn, 1);
}

#[test]
fn thread_updated_and_thread_moved_update_active_state_summary_rows_and_moves_idempotently() {
    use crowbar_protocol::lever::{HarnessKind, InstanceState};

    let mut state = connected_state(true);
    state.apply(
        AgentEvent::Instances(instances_snapshot(vec![
            instance_status(
                "opencode",
                HarnessKind::OpenCode,
                "OpenCode",
                "#49D7E8",
                true,
                InstanceState::SignedIn,
                true,
            ),
            instance_status(
                "claude-code",
                HarnessKind::ClaudeCode,
                "Claude Code",
                "#D97757",
                true,
                InstanceState::SignedIn,
                false,
            ),
        ])),
        true,
    );
    state.push_thread_for_test(summary("t-1", "/tmp", false));
    state.apply(
        AgentEvent::Resumed(ResumedThread {
            access_source: None,
            current_turn: None,
            needs_history: false,
            suggestion: None,
            parent: None,
            side: None,
            earlier_tasks: Vec::new(),
            thread: "t-1".into(),
            title: "Alpha".into(),
            cwd: "/tmp".into(),
            instance: Some("opencode".into()),
            session_instance: Some("opencode".into()),
            harness_name: Some("OpenCode".into()),
            model: Some("anthropic/claude-opus-5-5".into()),
            effort: None,
            switches: Default::default(),
            mode: Some("full-access".into()),
            working: false,
            pending_move: None,
            moves: Vec::new(),
            turns: Vec::new(),
        }),
        true,
    );

    let pending = PendingMoveWire {
        from_instance: "opencode".into(),
        from_harness_name: "OpenCode".into(),
        from_kind: Some(HarnessKind::OpenCode),
        from_accent: Some("#49D7E8".into()),
        from_model: Some("anthropic/claude-opus-5-5".into()),
        to_instance: "claude-code".into(),
        to_harness_name: "Claude Code".into(),
        to_kind: Some(HarnessKind::ClaudeCode),
        to_accent: Some("#D97757".into()),
        to_model: Some("claude-sonnet-4-6".into()),
        mode_changed_to: Some("ask-first".into()),
        pre_pending_mode: Some("full-access".into()),
    };
    assert!(state.apply(
        AgentEvent::ThreadUpdated {
            access_source: None,
            thread: "t-1".into(),
            title: None,
            cwd: None,
            instance: Some("claude-code".into()),
            session_instance: Some("opencode".into()),
            harness_name: Some("Claude Code".into()),
            mode: Some("ask-first".into()),
            model: Some("claude-sonnet-4-6".into()),
            effort: Some(None),
            switches: Default::default(),
            pending_move: Some(Some(pending)),
        },
        true,
    ));
    assert_eq!(state.thread_instance(), Some("claude-code"));
    assert_eq!(state.session_instance(), Some("opencode"));
    assert_eq!(state.active_harness_name(), "Claude Code");
    assert_eq!(state.model(), Some("claude-sonnet-4-6"));
    assert_eq!(state.mode(), Some("ask-first"));
    assert!(state.pending_move().is_some());
    assert_eq!(state.threads()[0].instance.as_deref(), Some("claude-code"));
    assert_eq!(state.threads()[0].harness_name.as_deref(), Some("Claude Code"));
    assert_eq!(state.threads()[0].model.as_deref(), Some("claude-sonnet-4-6"));
    assert_eq!(state.threads()[0].mode.as_deref(), Some("ask-first"));

    let committed = ThreadMoveWire {
        turn: 2,
        from_instance: "opencode".into(),
        from_harness_name: "OpenCode".into(),
        from_kind: Some(HarnessKind::OpenCode),
        from_accent: Some("#49D7E8".into()),
        from_model: Some("anthropic/claude-opus-5-5".into()),
        to_instance: "claude-code".into(),
        to_harness_name: "Claude Code".into(),
        to_kind: Some(HarnessKind::ClaudeCode),
        to_accent: Some("#D97757".into()),
        to_model: Some("claude-sonnet-4-6".into()),
        mode_changed_to: Some("ask-first".into()),
        failed: false,
        error: None,
    };
    assert!(state.apply(
        AgentEvent::ThreadMoved {
            thread: "t-1".into(),
            moved: committed.clone(),
        },
        true,
    ));
    assert_eq!(state.moves().len(), 1);
    assert!(state.pending_move().is_none());
    assert_eq!(state.session_instance(), Some("claude-code"));

    let mut failed_update = committed;
    failed_update.failed = true;
    failed_update.error = Some("handoff failed".into());
    assert!(state.apply(
        AgentEvent::ThreadMoved {
            thread: "t-1".into(),
            moved: failed_update,
        },
        true,
    ));
    assert_eq!(state.moves().len(), 1);
    assert!(state.moves()[0].failed);
    assert_eq!(state.moves()[0].error.as_deref(), Some("handoff failed"));
}

#[test]
fn pick_instance_model_does_not_optimistically_mutate_existing_thread_and_isolates_efforts_by_instance() {
    use crowbar_protocol::lever::{HarnessKind, InstanceState};

    let mut state = connected_state(true);
    state.apply(
        AgentEvent::Instances(instances_snapshot(vec![
            instance_status(
                "opencode",
                HarnessKind::OpenCode,
                "OpenCode",
                "#49D7E8",
                true,
                InstanceState::SignedIn,
                true,
            ),
            instance_status(
                "claude-code",
                HarnessKind::ClaudeCode,
                "Claude Code",
                "#D97757",
                true,
                InstanceState::SignedIn,
                false,
            ),
        ])),
        true,
    );
    state.apply(
        AgentEvent::Resumed(ResumedThread {
            access_source: None,
            current_turn: None,
            needs_history: false,
            suggestion: None,
            parent: None,
            side: None,
            earlier_tasks: Vec::new(),
            thread: "t-1".into(),
            title: "Move".into(),
            cwd: "/tmp".into(),
            instance: Some("opencode".into()),
            session_instance: Some("opencode".into()),
            harness_name: Some("OpenCode".into()),
            model: Some("shared/model".into()),
            effort: None,
            switches: Default::default(),
            mode: Some("ask-first".into()),
            working: false,
            pending_move: None,
            moves: Vec::new(),
            turns: Vec::new(),
        }),
        true,
    );

    let mut oc_offer = offer();
    oc_offer.instance = Some("opencode".into());
    oc_offer.models = vec![ModelInfo {
        auto_unavailable: false,
        id: "shared/model".into(),
        name: "Shared OpenCode".into(),
        provider: Some("shared".into()),
        provider_name: Some("Shared".into()),
        starred: false,
        added: false,
        switches: Default::default(),
    }];
    let mut claude_offer = offer();
    claude_offer.instance = Some("claude-code".into());
    claude_offer.models = vec![ModelInfo {
        auto_unavailable: false,
        id: "shared/model".into(),
        name: "Shared Claude".into(),
        provider: Some("shared".into()),
        provider_name: Some("Shared".into()),
        starred: false,
        added: false,
        switches: Default::default(),
    }];
    state.apply(AgentEvent::Offer(oc_offer), true);
    state.apply(AgentEvent::Offer(claude_offer), true);
    state.apply(
        AgentEvent::Efforts {
            instance: Some("opencode".into()),
            model: "shared/model".into(),
            efforts: levels(&["low"]),
        },
        true,
    );
    state.apply(
        AgentEvent::Efforts {
            instance: Some("claude-code".into()),
            model: "shared/model".into(),
            efforts: levels(&["high", "max"]),
        },
        true,
    );

    assert_eq!(state.efforts_for("shared/model").map(<[EffortInfo]>::len), Some(1));
    assert_eq!(
        state
            .efforts_for_instance(Some("claude-code"), "shared/model")
            .map(<[EffortInfo]>::len),
        Some(2)
    );

    assert_eq!(
        state.pick_instance_model("claude-code", "shared/model"),
        SettingPick::SetThread {
            thread: "t-1".into(),
            instance: Some("claude-code".into()),
            value: "shared/model".into(),
        }
    );
    assert_eq!(state.thread_instance(), Some("opencode"));
    assert_eq!(state.model(), Some("shared/model"));

    assert!(state.apply(
        AgentEvent::ModelSet {
            thread: "t-1".into(),
            instance: Some("claude-code".into()),
            harness_name: Some("Claude Code".into()),
            model: "shared/model".into(),
            mode: Some("ask-first".into()),
        },
        true,
    ));
    assert_eq!(state.thread_instance(), Some("claude-code"));
    assert!(state.offer_known());
    assert_eq!(state.model_label("shared/model"), "Shared Claude");
    assert_eq!(state.efforts_for("shared/model").map(<[EffortInfo]>::len), Some(2));
}

#[test]
fn instance_unusable_covers_all_seven_states_and_precedence() {
    use crowbar_protocol::lever::{HarnessKind, InstanceState};

    let mut state = connected_state(true);
    state.set_thread_for_test(Some("t-1".into()));
    state.set_thread_instance_for_test(Some("claude-work".into()));
    state.apply(
        AgentEvent::ThreadUpdated {
            access_source: None,
            thread: "t-1".into(),
            title: None,
            cwd: None,
            instance: Some("claude-work".into()),
            session_instance: None,
            harness_name: Some("Claude Work".into()),
            mode: None,
            model: None,
            effort: None,
            switches: Default::default(),
            pending_move: None,
        },
        true,
    );
    assert_eq!(state.instance_unusable(), None);

    state.apply(
        AgentEvent::Instances(instances_snapshot(vec![instance_status(
            "claude-work",
            HarnessKind::ClaudeCode,
            "Claude Work",
            "#8B7CF6",
            false,
            InstanceState::Off,
            false,
        )])),
        true,
    );
    assert_eq!(state.instance_unusable(), Some(InstanceUnusable::NoInstanceOn));
    assert!(!state.can_send());
    assert!(!state.can_share());
    assert!(state.instance_unusable().unwrap().fixable_in_settings());

    state.apply(
        AgentEvent::Instances(instances_snapshot(vec![
            instance_status(
                "opencode",
                HarnessKind::OpenCode,
                "OpenCode",
                "#49D7E8",
                true,
                InstanceState::SignedIn,
                true,
            ),
            instance_status(
                "claude-work",
                HarnessKind::ClaudeCode,
                "Claude Work",
                "#8B7CF6",
                false,
                InstanceState::Off,
                false,
            ),
        ])),
        true,
    );
    assert_eq!(
        state.instance_unusable(),
        Some(InstanceUnusable::Off {
            name: "Claude Work".into()
        })
    );
    assert!(!state.can_send());
    assert!(state.has_other_enabled_instance());

    state.apply(
        AgentEvent::Instances(instances_snapshot(vec![instance_status(
            "opencode",
            HarnessKind::OpenCode,
            "OpenCode",
            "#49D7E8",
            true,
            InstanceState::SignedIn,
            true,
        )])),
        true,
    );
    assert_eq!(
        state.instance_unusable(),
        Some(InstanceUnusable::Removed {
            name: "Claude Work".into()
        })
    );
    assert!(!state.instance_unusable().unwrap().fixable_in_settings());

    for (inst_state, expected) in [
        (
            InstanceState::NotInstalled,
            InstanceUnusable::NotInstalled {
                name: "Claude Work".into(),
            },
        ),
        (
            InstanceState::CheckingSignIn,
            InstanceUnusable::CheckingSignIn {
                name: "Claude Work".into(),
            },
        ),
        (
            InstanceState::SignInUnknown,
            InstanceUnusable::SignInUnknown {
                name: "Claude Work".into(),
            },
        ),
        (
            InstanceState::NotSignedIn,
            InstanceUnusable::NotSignedIn {
                name: "Claude Work".into(),
            },
        ),
        (
            InstanceState::Locked,
            InstanceUnusable::Locked {
                name: "Claude Work".into(),
            },
        ),
        (
            InstanceState::UnsupportedVersion,
            InstanceUnusable::UnsupportedVersion {
                name: "Claude Work".into(),
            },
        ),
    ] {
        state.apply(
            AgentEvent::Instances(instances_snapshot(vec![instance_status(
                "claude-work",
                HarnessKind::ClaudeCode,
                "Claude Work",
                "#8B7CF6",
                true,
                inst_state,
                false,
            )])),
            true,
        );
        assert_eq!(state.instance_unusable(), Some(expected));
        assert!(!state.can_send());
    }

    state.apply(
        AgentEvent::Instances(instances_snapshot(vec![instance_status(
            "claude-work",
            HarnessKind::OpenCode,
            "OpenCode",
            "#49D7E8",
            true,
            InstanceState::NotSignedIn,
            true,
        )])),
        true,
    );
    assert_eq!(state.instance_unusable(), None);
    assert!(state.can_send());

    state.apply(
        AgentEvent::Instances(instances_snapshot(vec![instance_status(
            "claude-work",
            HarnessKind::ClaudeCode,
            "Claude Work",
            "#8B7CF6",
            true,
            InstanceState::NotSignedIn,
            false,
        )])),
        true,
    );
    assert!(matches!(
        state.instance_unusable(),
        Some(InstanceUnusable::NotSignedIn { .. })
    ));
    let mut cw_offer = offer();
    cw_offer.instance = Some("claude-work".into());
    state.apply(AgentEvent::Offer(cw_offer), true);
    assert_eq!(state.instance_unusable(), None);
    assert!(state.can_send());
}

#[test]
fn an_unanswered_sign_in_check_allows_steering_only_for_the_active_turn() {
    use crowbar_protocol::lever::{HarnessKind, InstanceState};

    let status = |state| {
        AgentEvent::Instances(instances_snapshot(vec![instance_status(
            "work",
            HarnessKind::Codex,
            "Work",
            "#8B7CF6",
            true,
            state,
            false,
        )]))
    };
    for steering in [false, true] {
        let mut state = connected_state(true);
        state.set_thread_for_test(Some("t-1".into()));
        state.set_thread_instance_for_test(Some("work".into()));
        state.apply(status(InstanceState::CheckingSignIn), true);
        let mut models = offer();
        models.instance = Some("work".into());
        models.steering = steering;
        state.apply(AgentEvent::Offer(models), true);
        state.apply(
            lever_event(serde_json::json!({"event":"message","thread":"t-1","turn":1,"text":"Look"})),
            true,
        );
        assert!(state.can_send());
        state.apply(status(InstanceState::SignInUnknown), true);
        assert_eq!(state.instance_unusable().is_none(), steering);
        assert_eq!(state.can_send(), steering);
        for queued in ["queued", "removed"] {
            state.apply(
                lever_event(serde_json::json!({
                    "event":"queued","thread":"t-1","turn":1,"queued":"q-1","text":"Wait","state":queued
                })),
                true,
            );
            assert_eq!(state.can_send(), steering && queued == "removed");
        }
        state.apply(
            lever_event(serde_json::json!({"event":"done","thread":"t-1","turn":1})),
            true,
        );
        assert!(!state.can_send());
    }
}

#[test]
fn antigravity_shown_as_not_signed_in_can_still_be_sent_to() {
    use crowbar_protocol::lever::{HarnessKind, InstanceState};

    for (kind, sends) in [(HarnessKind::Antigravity, true), (HarnessKind::ClaudeCode, false)] {
        let mut state = connected_state(true);
        state.set_thread_for_test(Some("t-1".into()));
        state.set_thread_instance_for_test(Some("work".into()));
        state.apply(
            AgentEvent::Instances(instances_snapshot(vec![instance_status(
                "work",
                kind,
                "Work",
                "#8B7CF6",
                true,
                InstanceState::NotSignedIn,
                false,
            )])),
            true,
        );
        assert_eq!(state.instance_unusable().is_none(), sends, "{kind:?}");
        assert_eq!(state.can_send(), sends, "{kind:?}");
    }
}

#[test]
fn redirecting_a_pending_move_respects_an_explicit_mode_choice_but_cancelling_restores_the_original() {
    use crowbar_protocol::lever::{HarnessKind, InstanceState, PendingMoveWire};

    let mode_info = |id: &str| ModeInfo {
        id: id.into(),
        name: id.into(),
    };

    let mut state = connected_state(true);
    state.apply(
        AgentEvent::Instances(instances_snapshot(vec![
            instance_status(
                "claude-code",
                HarnessKind::ClaudeCode,
                "Claude Code",
                "#D97757",
                true,
                InstanceState::SignedIn,
                false,
            ),
            instance_status(
                "opencode",
                HarnessKind::OpenCode,
                "OpenCode",
                "#49D7E8",
                true,
                InstanceState::SignedIn,
                true,
            ),
            instance_status(
                "opencode-2",
                HarnessKind::OpenCode,
                "OpenCode 2",
                "#49D7E8",
                true,
                InstanceState::SignedIn,
                false,
            ),
            instance_status(
                "acp-only",
                HarnessKind::Acp,
                "ACP Only",
                "#5D87A8",
                true,
                InstanceState::Ready,
                false,
            ),
        ])),
        true,
    );

    let tightened_pending = PendingMoveWire {
        from_instance: "claude-code".into(),
        from_harness_name: "Claude Code".into(),
        from_kind: Some(HarnessKind::ClaudeCode),
        from_accent: Some("#D97757".into()),
        from_model: Some("default".into()),
        to_instance: "opencode".into(),
        to_harness_name: "OpenCode".into(),
        to_kind: Some(HarnessKind::OpenCode),
        to_accent: Some("#49D7E8".into()),
        to_model: Some("acme/small".into()),
        mode_changed_to: Some("ask-first".into()),
        pre_pending_mode: Some("accept-edits".into()),
    };

    state.apply(
        AgentEvent::Resumed(ResumedThread {
            access_source: None,
            current_turn: None,
            needs_history: false,
            suggestion: None,
            parent: None,
            side: None,
            earlier_tasks: Vec::new(),
            thread: "t-1".into(),
            title: "Mode check".into(),
            cwd: "/tmp".into(),
            instance: Some("opencode".into()),
            session_instance: Some("claude-code".into()),
            harness_name: Some("OpenCode".into()),
            model: Some("acme/small".into()),
            effort: None,
            switches: Default::default(),
            mode: Some("ask-first".into()),
            working: false,
            pending_move: Some(tightened_pending.clone()),
            moves: Vec::new(),
            turns: Vec::new(),
        }),
        true,
    );

    let mut oc2_offer = offer();
    oc2_offer.instance = Some("opencode-2".into());
    oc2_offer.modes = vec![mode_info("ask-first"), mode_info("plan"), mode_info("full-access")];
    state.apply(AgentEvent::Offer(oc2_offer), true);

    let mut acp_offer = offer();
    acp_offer.instance = Some("acp-only".into());
    acp_offer.modes = vec![mode_info("ask-first")];
    state.apply(AgentEvent::Offer(acp_offer), true);

    assert_eq!(state.mode_after_move("opencode-2"), Some("ask-first"));
    assert_eq!(state.mode_after_move("acp-only"), Some("ask-first"));
    assert_eq!(state.mode_after_move("claude-code"), Some("accept-edits"));

    assert_eq!(state.mode_after_move("uncached"), None);
    let mut explicit_pending = tightened_pending;
    explicit_pending.mode_changed_to = None;
    state.apply(
        AgentEvent::ThreadUpdated {
            access_source: None,
            thread: "t-1".into(),
            title: None,
            cwd: None,
            instance: None,
            session_instance: None,
            harness_name: None,
            mode: Some("plan".into()),
            model: None,
            effort: None,
            switches: Default::default(),
            pending_move: Some(Some(explicit_pending.clone())),
        },
        true,
    );

    assert_eq!(state.mode_after_move("opencode-2"), Some("plan"));
    assert_eq!(state.mode_after_move("acp-only"), Some("ask-first"));
    assert_eq!(state.mode_after_move("claude-code"), Some("accept-edits"));

    state.apply(
        AgentEvent::ThreadUpdated {
            access_source: None,
            thread: "t-1".into(),
            title: None,
            cwd: None,
            instance: None,
            session_instance: None,
            harness_name: None,
            mode: Some("ask-first".into()),
            model: None,
            effort: None,
            switches: Default::default(),
            pending_move: Some(Some(explicit_pending)),
        },
        true,
    );

    assert_eq!(state.mode_after_move("opencode-2"), Some("ask-first"));
    assert_eq!(state.mode_after_move("acp-only"), Some("ask-first"));
    assert_eq!(state.mode_after_move("claude-code"), Some("accept-edits"));
}

#[test]
fn a_free_models_change_invalidates_only_its_own_offer_and_efforts() {
    for frame in ["reply", "event"] {
        for active in ["work", "other"] {
            let mut state = connected_state(false);
            let mut snapshot = InstancesSnapshot {
                instances: vec![
                    harness_instance("work", "antigravity", "Work"),
                    harness_instance("other", "opencode", "Other"),
                ],
                new_thread: NewThreadStart {
                    instance: Some(active.into()),
                    ..Default::default()
                },
                ..Default::default()
            };
            snapshot.instances[1].config.free_hosted_models = false;
            state.apply(AgentEvent::Instances(snapshot.clone()), true);
            for id in ["work", "other"] {
                state.apply(
                    AgentEvent::Offer(Offer {
                        instance: Some(id.into()),
                        free_hosted_models: false,
                        ..offer()
                    }),
                    true,
                );
                state.apply(
                    AgentEvent::Efforts {
                        instance: Some(id.into()),
                        model: "acme/small".into(),
                        efforts: levels(&["low"]),
                    },
                    true,
                );
            }
            assert_eq!(state.active_instance(), Some(active));
            assert!(!state.models().is_empty());
            let msg = serde_json::json!({
                (frame): "free-models", "instance": "other", "enabled": true, "models_chosen": true
            });
            state.apply(parse_agent_event(&msg).unwrap(), true);
            assert_eq!(state.models().is_empty(), active == "other", "{frame}");
            assert!(state.has_efforts_for_instance(Some("work"), "acme/small"));
            snapshot.instances[1].config.free_hosted_models = true;
            let status = StatusInfo {
                free_hosted_models: true,
                harness_ids: vec!["work".into(), "other".into()],
                sign_in: Default::default(),
                new_thread: snapshot.new_thread.clone(),
                ..sample_status(vec!["Work", "Other"])
            };
            state.apply(AgentEvent::Instances(snapshot), true);
            state.apply(AgentEvent::Status(status), true);
            assert_eq!(state.offer_known(), active == "work");
            assert_eq!(state.offer_models("work"), Some(offer().models.as_slice()));
            assert!(state.has_efforts_for_instance(Some("work"), "acme/small"));
            assert!(state.offer_models("other").is_none());
            assert!(!state.has_efforts_for_instance(Some("other"), "acme/small"));
        }
    }
}

#[test]
fn switching_between_opencode_instances_uses_each_instances_free_models_setting() {
    let mut state = connected_state(false);
    let mut first = harness_instance("first", "opencode", "First");
    first.config.free_hosted_models = true;
    let mut second = harness_instance("second", "opencode", "Second");
    second.config.free_hosted_models = false;
    state.apply(
        AgentEvent::Instances(InstancesSnapshot {
            instances: vec![first, second],
            ..Default::default()
        }),
        true,
    );
    for (id, enabled) in [("first", true), ("second", false)] {
        state.apply(
            AgentEvent::Offer(Offer {
                instance: Some(id.into()),
                free_hosted_models: enabled,
                ..offer()
            }),
            true,
        );
    }
    assert!(state.free_hosted_models());
    state.pick_instance_model("second", "acme/small");
    assert!(!state.free_hosted_models());
    assert!(state.offer_known());
    state.apply(
        AgentEvent::FreeModels {
            instance: Some("second".into()),
            enabled: true,
            models_chosen: Some(true),
        },
        true,
    );
    assert!(!state.offer_known());
    assert!(state.has_instance_offer("first"));
    assert!(!state.has_instance_offer("second"));
}

#[test]
fn an_unavailable_threads_model_menu_only_offers_setup_for_an_explicit_harness() {
    let mut state = connected_state(false);
    let mut work = harness_instance("work", "antigravity", "Work");
    work.config.enabled = false;
    state.apply(
        AgentEvent::Instances(InstancesSnapshot {
            instances: vec![work, harness_instance("other", "opencode", "Other")],
            ..Default::default()
        }),
        true,
    );
    state.apply(
        AgentEvent::Offer(Offer {
            instance: Some("other".into()),
            models: Vec::new(),
            default_model: None,
            free_hosted_models: false,
            ..offer()
        }),
        true,
    );
    assert_eq!(state.active_instance(), Some("other"));
    for draft in ["/model work:", "/model removed:", "/model work:small"] {
        let menu = crate::agent::slash::menu(draft, &state, None).unwrap();
        assert_eq!(menu.free_models_instance, None, "{draft}");
        assert!(!menu.note.as_deref().unwrap().contains("Other"));
    }
    state.set_thread_for_test(Some("t-1".into()));
    for id in ["work", "removed"] {
        state.set_thread_instance_for_test(Some(id.into()));
        let plain = crate::agent::slash::menu("/model ", &state, None).unwrap();
        assert_eq!(plain.free_models_instance, None);
        assert_eq!(
            plain.note.as_deref(),
            Some("No Model is available. Check the harness in Lever Settings.")
        );
        let scoped = crate::agent::slash::menu("/model other:", &state, None).unwrap();
        assert_eq!(scoped.free_models_instance.as_deref(), Some("other"));
        assert!(scoped.note.as_deref().unwrap().contains("Other's free hosted Models"));
    }
}

#[test]
fn model_setup_prefers_an_exact_instance_id_and_never_guesses_between_matches() {
    let mut state = connected_state(false);
    state.apply(
        AgentEvent::Instances(InstancesSnapshot {
            instances: vec![
                harness_instance("work", "opencode", "Personal"),
                harness_instance("Work", "antigravity", "Office"),
            ],
            ..Default::default()
        }),
        true,
    );
    state.set_modes_error_for_test(Some("Models could not be read.".into()));
    let menu = |draft| crate::agent::slash::menu(draft, &state, None).unwrap();
    assert_eq!(menu("/model Work:").free_models_instance, None);
    assert_eq!(menu("/model WORK:").free_models_instance, None);
    assert_eq!(menu("/model work:").free_models_instance.as_deref(), Some("work"));
    assert_eq!(menu("/model ").note.as_deref(), Some("Models could not be read."));
}

#[test]
fn a_missing_model_points_to_the_selected_harness_even_with_opencode_first() {
    let mut state = AgentState::new(true);
    state.set_connected_for_test(true);
    state.apply(
        AgentEvent::Instances(InstancesSnapshot {
            instances: vec![
                harness_instance("other", "opencode", "Other"),
                harness_instance("work", "antigravity", "Work"),
                harness_instance("local", "acp", "Local"),
            ],
            ..Default::default()
        }),
        true,
    );
    for id in ["other", "work", "local"] {
        state.apply(
            AgentEvent::Offer(Offer {
                instance: Some(id.into()),
                models: Vec::new(),
                default_model: None,
                free_hosted_models: false,
                ..offer()
            }),
            true,
        );
    }
    state.report_no_models_available();
    let work = crate::agent::slash::menu("/model work:", &state, None).unwrap();
    assert!(
        work.note.as_deref().unwrap().contains("Sign in to Work"),
        "{:?}",
        work.note
    );
    assert!(work.free_models_instance.is_none());
    let all = crate::agent::slash::menu("/model ", &state, None).unwrap();
    assert!(!all.note.as_deref().unwrap().contains("Other"));
    assert!(all.free_models_instance.is_none());
    for (id, message) in [
        (
            "work",
            "No Model is available. Sign in to Work if needed, then refresh Models in Lever Settings.",
        ),
        (
            "local",
            "No Model is available. Check Models for Local in Lever Settings.",
        ),
        (
            "other",
            "No Model is available. Turn on Other's free hosted Models or sign in to a provider.",
        ),
    ] {
        state.pick_instance_model(id, "one");
        assert_eq!(state.missing_model(), None);
        state.report_no_models_available();
        assert_eq!(state.missing_model(), Some(message));
    }
}

#[test]
fn fresh_drafts_show_each_harness_mode_before_the_first_message() {
    let mut state = AgentState::new(true);
    state.set_connected_for_test(true);
    let expected = [
        ("opencode", "full-access"),
        ("claude-code", "auto"),
        ("codex", "workspace-write+automatic"),
        ("antigravity", "auto"),
        ("acp", "ask-first"),
    ];
    let mut snapshot = InstancesSnapshot {
        instances: expected.iter().map(|(id, _)| harness_instance(id, id, id)).collect(),
        ..Default::default()
    };
    state.apply(AgentEvent::Instances(snapshot.clone()), true);
    state.apply(
        AgentEvent::Offer(Offer {
            instance: Some("codex".into()),
            modes: ["read-only", "workspace-write+automatic", "unrestricted"]
                .into_iter()
                .map(|id| ModeInfo {
                    id: id.into(),
                    name: id.into(),
                })
                .collect(),
            ..offer()
        }),
        true,
    );
    for (id, mode) in expected {
        state.pick_instance_model(id, "one");
        assert_eq!(state.shown_mode().as_deref(), Some(mode), "{id}");
    }
    snapshot.new_thread.mode = Some("ask-first".into());
    state.apply(AgentEvent::Instances(snapshot.clone()), true);
    let setup = state.setup_modes();
    assert!(setup.contains("opencode starts in Ask first."), "{setup}");
    assert!(setup.contains("codex starts in Read only."), "{setup}");
    snapshot.new_thread.mode = Some("full-access".into());
    snapshot
        .new_thread
        .remembered_modes
        .insert("antigravity".into(), "ask-first".into());
    state.apply(AgentEvent::Instances(snapshot), true);
    let setup = state.setup_modes();
    assert!(setup.contains("antigravity starts in Ask first."), "{setup}");
    assert!(setup.contains("claude-code starts in Full access."), "{setup}");
    for (id, mode) in [
        ("antigravity", "ask-first"),
        ("codex", "unrestricted"),
        ("claude-code", "full-access"),
    ] {
        state.pick_instance_model(id, "one");
        assert_eq!(state.shown_mode().as_deref(), Some(mode), "{id}");
    }
}

#[test]
fn a_codex_draft_without_auto_offers_a_choice_the_person_can_remember() {
    for mode in [None, Some("auto".into())] {
        let mut state = AgentState::new(true);
        state.set_connected_for_test(true);
        state.apply(
            AgentEvent::Instances(InstancesSnapshot {
                instances: vec![harness_instance("work", "codex", "Work")],
                new_thread: NewThreadStart {
                    mode,
                    ..Default::default()
                },
                ..Default::default()
            }),
            true,
        );
        state.apply(
            AgentEvent::Offer(Offer {
                instance: Some("work".into()),
                modes: vec![ModeInfo {
                    id: "read-only".into(),
                    name: "Read only".into(),
                }],
                access_source: None,
                ..offer()
            }),
            true,
        );
        assert_eq!(
            state.access_problem(),
            Some(crowbar_protocol::lever::HARNESS_WITHOUT_AUTO)
        );
        assert_eq!(
            state.shown_mode().as_deref(),
            Some(crowbar_protocol::lever::CHOOSE_ACCESS)
        );
        assert_eq!(state.remembered_choice("read-only"), Some("work"));
    }
}

#[test]
fn the_drawer_offers_full_access_for_an_antigravity_draft() {
    let mut state = AgentState::new(true);
    state.set_connected_for_test(true);
    state.apply(
        AgentEvent::Instances(InstancesSnapshot {
            instances: vec![
                harness_instance("work", "antigravity", "Work"),
                harness_instance("other", "opencode", "Other"),
            ],
            new_thread: NewThreadStart {
                mode: Some("full-access".into()),
                ..Default::default()
            },
            ..Default::default()
        }),
        true,
    );
    for (instance, model) in [("work", "one"), ("other", "two"), ("work", "one")] {
        state.pick_instance_model(instance, model);
        assert!(state.modes().is_empty());
        let expected: &[&str] = if instance == "work" {
            &["ask-first", "auto", "full-access"]
        } else {
            &["ask-first", "full-access"]
        };
        assert_eq!(state.picker_modes(), expected, "{instance}");
        assert_eq!(state.shown_mode().as_deref(), Some("full-access"), "{instance}");
    }
    let offered = ["ask-first", "accept-edits", "auto", "plan", "full-access"];
    state.apply(
        AgentEvent::Offer(Offer {
            instance: Some("work".into()),
            modes: offered
                .into_iter()
                .map(|id| ModeInfo {
                    id: id.into(),
                    name: id.into(),
                })
                .collect(),
            ..offer()
        }),
        true,
    );
    assert_eq!(state.picker_modes(), offered);
    assert_eq!(state.pick_mode("plan"), ModePick::Pending);
    assert_eq!(state.shown_mode().as_deref(), Some("plan"));
    assert_eq!(state.pick_mode("full-access"), ModePick::Pending);
    assert_eq!(state.shown_mode().as_deref(), Some("full-access"));
}

#[test]
fn the_drawer_uses_only_the_current_instances_access_and_its_own_explicit_pick() {
    let mut state = AgentState::new(true);
    state.set_connected_for_test(true);
    state.apply(
        AgentEvent::Instances(InstancesSnapshot {
            instances: vec![
                harness_instance("work", "codex", "Work"),
                harness_instance("personal", "codex", "Personal"),
            ],
            new_thread: NewThreadStart {
                instance: Some("work".into()),
                mode: Some("workspace-write".into()),
                ..Default::default()
            },
            ..Default::default()
        }),
        true,
    );
    assert_eq!(state.shown_mode(), None);
    assert_eq!(state.shown_access_source(), None);
    for id in ["work", "personal"] {
        state.apply(
            AgentEvent::Offer(Offer {
                instance: Some(id.into()),
                access_source: Some(crowbar_protocol::lever::AccessSource::User),
                modes: ["unrestricted", "read-only", "workspace-write"]
                    .into_iter()
                    .map(|id| ModeInfo {
                        id: id.into(),
                        name: id.into(),
                    })
                    .collect(),
                ..offer()
            }),
            true,
        );
    }
    assert_eq!(state.shown_mode().as_deref(), Some("workspace-write"));
    assert_eq!(state.shown_access_source(), None);
    state.pick_mode("read-only");
    assert_eq!(state.shown_mode().as_deref(), Some("read-only"));
    state.pick_instance_model("personal", "model");
    assert_eq!(state.shown_mode().as_deref(), Some("unrestricted"));
    assert_eq!(state.shown_access_source(), Some("config.toml"));
    let mut sent = state.clone();
    sent.begin_sending("Check the work", None);
    sent.apply(
        AgentEvent::Sent {
            thread: "t-1".into(),
            turn: 1,
        },
        true,
    );
    assert_eq!(sent.shown_access_source(), Some("config.toml"));
    state.pick_mode("unrestricted");
    assert_eq!(state.shown_access_source(), None);
    state.pick_instance_model("work", "model");
    assert_eq!(state.shown_mode().as_deref(), Some("workspace-write"));
}

#[test]
fn a_threads_access_source_follows_the_record_and_clears_on_the_same_explicit_mode() {
    use serde_json::json;
    let mut state = connected_state(false);
    for (message, expected) in [
        (
            json!({"reply":"resumed","thread":"one","instance":"work","mode":"unrestricted","access_source":"user"}),
            Some("config.toml"),
        ),
        (
            json!({"event":"thread-updated","thread":"one","title":"A title"}),
            Some("config.toml"),
        ),
        (
            json!({"event":"thread-updated","thread":"one","mode":"unrestricted"}),
            None,
        ),
        (
            json!({"event":"thread-updated","thread":"one","mode":"unrestricted","access_source":"project"}),
            Some("Project config.toml"),
        ),
        (json!({"reply":"mode-set","thread":"one","mode":"unrestricted"}), None),
    ] {
        assert!(state.apply(parse_agent_event(&message).unwrap(), true));
        assert_eq!(state.shown_access_source(), expected);
    }
}

#[test]
fn task_rows_replay_once_on_their_own_turn_and_follow_the_record_on_reconnect() {
    use serde_json::json;
    let mut state = connected_state(true);
    let task = |id: &str, turn: u64, position: u64, status: &str| {
        json!({
            "access":"files-only","mode":"read-only+never",
            "id":id,"group":format!("group-{turn}"),"turn":turn,"position":position,"state":status,
            "instance":"work","model":"example","started":1,"child":{"thread":format!("child-{id}"),"turn":1}
        })
    };
    let resume = |current, earlier| {
        parse_agent_event(&json!({
            "reply":"resumed","thread":"parent","earlier_tasks":earlier,
            "turns":[{"turn":9,"message":"Review","tasks":current,"subagents":[{"subagent":"native","title":"Look","state":"done"}]}]
        })).unwrap()
    };
    let event = |thread: &str, task: &serde_json::Value| {
        parse_agent_event(&json!({
            "event":"task","thread":thread,"task":task
        }))
        .unwrap()
    };

    let mut waits = task("waits", 9, 0, "starting");
    waits["child"] = json!(null);
    waits["after"] = json!([{"task":"late","position":0,"state":"interrupted"}]);
    state.apply(resume(json!([waits]), json!([])), true);
    assert!(state.active_tasks().count() == 1 && !state.elapsed_time_running());
    state.apply(resume(json!([]), json!([])), true);
    assert!(!state.elapsed_time_running());
    state.apply(event("parent", &task("late", 5, 0, "working")), true);
    assert!(!state.working());
    assert!(state.elapsed_time_running());
    state.apply(event("parent", &task("early", 3, 0, "working")), true);
    assert_eq!(state.earlier_tasks().iter().map(|t| t.turn).collect::<Vec<_>>(), [3, 5]);
    state.apply(event("parent", &task("late", 5, 0, "done")), true);
    state.apply(event("parent", &task("early", 3, 0, "done")), true);
    assert!(!state.elapsed_time_running());
    let starting = task("check", 9, 1, "starting");
    let live = task("check", 9, 1, "working");
    let old = task("earlier", 1, 0, "working");
    let prior = task("sibling", 1, 1, "done");
    state.apply(resume(json!([starting]), json!([old, prior])), true);
    assert_eq!(state.earlier_tasks().len(), 2);
    assert!(!state.apply(event("other", &live), true));
    assert!(state.apply(event("parent", &live), true));
    assert!(!state.apply(event("parent", &live), true));
    assert!(!state.apply(event("parent", &starting), true));
    let first = task("first", 9, 0, "working");
    state.apply(event("parent", &first), true);
    let mut done = task("check", 9, 1, "done");
    done["ended"] = json!(4);
    assert!(state.apply(event("parent", &done), true));
    assert!(!state.apply(event("parent", &live), true));
    let mut deleted = done.clone();
    deleted.as_object_mut().unwrap().remove("child");
    assert!(state.apply(event("parent", &deleted), true));
    assert!(!state.apply(event("parent", &done), true));
    let rows = &state.turns()[0].tasks;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].id, "first");
    assert_eq!(rows[1].id, "check");
    assert_eq!(rows[1].child, None);
    assert_eq!(state.turns()[0].subagents.len(), 1);
    assert!(state.apply(event("parent", &task("earlier", 1, 0, "stopped")), true));
    assert_eq!(state.earlier_tasks().len(), 2);
    assert!(state.earlier_tasks().iter().all(|task| !task.state.is_active()));
    assert!(state.elapsed_time_running());
    let before = state.turns().to_vec();
    let AgentEvent::Resumed(record) = resume(json!([first, deleted]), json!([])) else {
        unreachable!()
    };
    state.apply(AgentEvent::Recovered(record), true);
    assert_eq!(state.turns(), before);

    let child = parse_agent_event(&json!({
        "reply":"resumed","thread":"child-first",
        "parent":{"access":"files-only","thread":"parent","turn":9,"group":"group-9","task":"first"},
        "turns":[{"turn":1,"message":"Independent review"}]
    }))
    .unwrap();
    state.apply(child, true);
    assert_eq!(state.task_parent().unwrap().turn, 9);
    assert!(!state.apply(event("parent", &live), true));
    state.apply(
        parse_agent_event(&json!({"event":"threads","threads":[{"thread":"child-first"}]})).unwrap(),
        true,
    );
    assert!(state.task_parent().is_none());
    assert!(state.turns()[0].tasks.is_empty());
}

#[test]
fn opening_earlier_turns_places_an_older_delegate_once_and_ignores_late_pages() {
    use serde_json::json;
    let mut state = connected_state(true);
    let task = json!({"access":"files-only","mode":"read-only+never","id":"old","group":"check","turn":2,"position":0,"state":"working",
        "instance":"work","model":"example","started":1,"child":{"thread":"child","turn":1}});
    let parent = json!({"reply":"resumed","thread":"parent","more":true,"earlier_tasks":[task],
        "turns":[{"turn":4,"message":"More"}]});
    state.apply(parse_agent_event(&parent).unwrap(), true);
    let page = |thread: &str| {
        parse_agent_event(&json!({"reply":"turns","thread":thread,"more":true,
        "turns":[{"turn":2,"message":"Review","tasks":[task]},{"turn":3,"message":"Next"}]}))
        .unwrap()
    };
    assert!(!state.apply(page("other"), true));
    assert!(state.apply(page("parent"), true));
    assert!(!state.apply(page("parent"), true));
    assert_eq!(state.turns().len(), 3);
    assert_eq!(state.turns()[0].tasks[0].id, "old");
    assert!(state.earlier_tasks().is_empty());
    let done = parse_agent_event(&json!({"event":"task","thread":"parent","task":{
        "access":"files-only","mode":"read-only+never",
        "id":"old","group":"check","turn":2,"position":0,"state":"done","started":1,"ended":7,
        "instance":"work","model":"example","child":{"thread":"child","turn":1}}}))
    .unwrap();
    state.apply(done, true);
    assert!(!state.elapsed_time_running());
    let last =
        parse_agent_event(&json!({"reply":"turns","thread":"parent","turns":[{"turn":1,"message":"First"}]})).unwrap();
    assert!(state.apply(last, true));
    assert_eq!(state.turns().len(), 4);
    assert!(!state.apply(page("parent"), true));
    assert_eq!(state.turns()[1].tasks[0].ended, Some(7));
}

#[test]
fn delegate_children_stay_reachable_through_search_and_without_a_visible_parent() {
    use serde_json::json;
    let mut state = connected_state(true);
    let list = |archived: bool| {
        parse_agent_event(&json!({"event":"threads","threads":[
        {"thread":"child","working":true,"waiting":true,"parent":{"access":"files-only","thread":"parent","task":"review","turn":2,"group":"reviews"}},
        {"thread":"parent","archived":archived},
        {"thread":"other","parent":{"access":"files-only","thread":"absent","task":"other-review","turn":3,"group":"old"}}
    ]})).unwrap()
    };
    state.apply(list(false), true);
    assert_eq!(
        state.listed(false).map(|t| t.thread.as_str()).collect::<Vec<_>>(),
        ["parent", "other"]
    );
    assert_eq!(
        state.listed(true).map(|t| t.thread.as_str()).collect::<Vec<_>>(),
        ["child", "parent", "other"]
    );
    assert_eq!(state.threads().len(), 3);
    assert_eq!(state.mark(), Mark::Waiting);
    state.apply(list(true), true);
    assert_eq!(
        state.listed(false).map(|t| t.thread.as_str()).collect::<Vec<_>>(),
        ["child", "other"]
    );
}

#[test]
fn the_surface_remembers_the_selected_delegate_after_a_late_resume_parent_reply_and_promotion() {
    use serde_json::json;
    let dir = short_temp_dir("cs-review");
    let sock = dir.join("surface");
    let state_path = dir.join("active-thread");
    let listener = UnixListener::bind(&sock).unwrap();
    let server = std::thread::spawn(move || {
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        for (op, reply) in [
            (None, json!({"version":1})),
            (
                Some("status"),
                json!({"reply":"status","version":"test","harness_started":true,"harnesses":[],"free_hosted_models":false}),
            ),
            (Some("list"), json!({"reply":"list","threads":[]})),
            (Some("watch"), json!({"reply":"activity","working":[],"waiting":[]})),
            (Some("list"), json!({"reply":"list","threads":[]})),
        ] {
            let request = read_frame(&mut peer).unwrap();
            assert_eq!(request["op"].as_str(), op);
            peer.write_all(&encode_frame(&reply)).unwrap();
        }
        answer_waits_and_projects(&mut peer);
        for child in ["first", "second"] {
            assert_eq!(read_frame(&mut peer).unwrap(), json!({"op":"resume","thread":child}));
        }
        for child in ["second", "first"] {
            peer.write_all(&encode_frame(&json!({"reply":"resumed","thread":child,"turns":[],
                "parent":{"access":"files-only","thread":"parent","turn":1,"group":"group","task":format!("task-{child}")}})))
                .unwrap();
        }
        assert_eq!(
            read_frame(&mut peer).unwrap(),
            json!({"op":"task-parent","thread":"second"})
        );
        peer.write_all(&encode_frame(&json!({"reply":"task-parent","thread":"second",
            "parent":{"thread":"parent","turns":[]}})))
            .unwrap();
        assert_eq!(
            read_frame(&mut peer).unwrap(),
            json!({"op":"promote","thread":"second","task":"task-second"})
        );
        peer.write_all(&encode_frame(&json!({"reply":"ok"}))).unwrap();
        peer.write_all(&encode_frame(&json!({"event":"threads","threads":[{"thread":"second",
            "parent":{"access":"files-only","thread":"parent","turn":1,"group":"group","task":"task-second","independent":true}}]})))
            .unwrap();
    });
    let (tx, mut rx) = events::channel();
    let sender = start_with_options(sock, tx.carrying(), INIT_DEADLINE, Some(state_path.clone()));
    let mut opened = Vec::new();
    run_with_deadline(&mut rx, &tx, Duration::from_secs(5), |event| {
        match event {
            AgentEvent::Connected { .. } => {
                sender.select(Some("first".into()));
                sender.select(Some("second".into()));
            }
            AgentEvent::Resumed(record) => {
                opened.push(record.thread.clone());
                sender.dispatch(AgentCommand::TaskParent { thread: record.thread });
            }
            AgentEvent::TaskParent {
                thread,
                parent: Some(parent),
            } => {
                assert_eq!(thread, "second");
                assert_eq!(parent.thread, "parent");
                sender.dispatch(AgentCommand::Promote {
                    thread,
                    task: "task-second".into(),
                });
            }
            AgentEvent::Threads { threads, .. } if threads.iter().any(|t| t.thread == "second") => {
                let source = threads[0].parent.as_ref().unwrap();
                assert!(source.independent);
                assert_eq!(source.task, "task-second");
                return true;
            }
            _ => {}
        }
        false
    });
    server.join().unwrap();
    assert_eq!(opened, ["second"]);
    assert_eq!(load_saved_thread(Some(&state_path)).as_deref(), Some("second"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reconnecting_to_a_search_visit_only_reads_the_saved_passage() {
    use super::{AgentEffect, AgentIntent, connected_controller};
    use serde_json::json;

    let dir = short_temp_dir("cs-search");
    let sock = dir.join("surface");
    let listener = UnixListener::bind(&sock).unwrap();
    let link = json!({"thread":"book","project":"books","point":{"turn":2,"message":"reply"},
                      "position":{"offset":4,"text":"heron"}});
    let source = json!({"thread":"book","cwd":"/books","turns":[{"turn":2,"answer":"The heron."}]});
    let expected = link.clone();
    let saved = source.clone();
    let server = std::thread::spawn(move || {
        let mut first = accept_status_request(&listener);
        send_bootstrap_status(&mut first);
        assert_eq!(read_frame(&mut first).unwrap()["op"], "list");
        first
            .write_all(&encode_frame(&json!({"reply":"list","threads":[]})))
            .unwrap();
        answer_watches(&mut first);
        while read_frame(&mut first).unwrap()["op"] != "status" {}
        drop(first);
        for record in [saved, serde_json::Value::Null] {
            let mut peer = accept_status_request(&listener);
            send_bootstrap_status(&mut peer);
            let request = read_frame(&mut peer).unwrap();
            assert_eq!(request["op"], "open-history");
            assert_eq!(request["link"], expected);
            let passage = record
                .is_object()
                .then(|| json!({"text":"The heron.","offset":0,"bytes":10}));
            peer.write_all(&encode_frame(
                &json!({"reply":"history-source","request":request["request"],
                "source":record,"passage":passage}),
            ))
            .unwrap();
            answer_watches(&mut peer);
        }
    });
    let (tx, mut rx) = events::channel();
    let sender = start_with_options(sock, tx.carrying(), INIT_DEADLINE, None);
    let mut connections = 0;
    run_with_deadline(&mut rx, &tx, Duration::from_secs(5), |event| {
        let AgentEvent::Connected {
            resumed,
            preserved_thread,
            ..
        } = event
        else {
            return false;
        };
        connections += 1;
        assert!(preserved_thread.is_none());
        if connections == 1 {
            let mut ctrl = connected_controller();
            ctrl.handle_intent(AgentIntent::DrawerOpened);
            ctrl.handle_event(
                parse_agent_event(&json!({"event":"threads","threads":[
                    {"thread":"book","project":"books","title":"Manuscript","cwd":"/books","turns":2}
                ]}))
                .unwrap(),
            );
            let mut opened = source.clone();
            opened["reply"] = json!("resumed");
            let AgentEvent::Resumed(record) = parse_agent_event(&opened).unwrap() else {
                unreachable!()
            };
            for effect in ctrl.handle_intent(AgentIntent::VisitHistory {
                link: serde_json::from_value(link.clone()).unwrap(),
                source: Box::new(record),
            }) {
                if let AgentEffect::SendLeverCommand(command) = effect {
                    sender.dispatch(command);
                }
            }
            assert!(ctrl.visiting_history());
            sender.dispatch(AgentCommand::RefreshStatus);
        } else if connections == 2 {
            assert_eq!(resumed.unwrap().thread, "book");
        } else {
            assert!(resumed.is_none());
            return true;
        }
        false
    });
    server.join().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn project_watch_reconnects_and_only_an_explicit_new_folder_sends_create() {
    use serde_json::json;

    let dir = short_temp_dir("cs-projects");
    let socket = dir.join("surface");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = std::thread::spawn(move || {
        let mut peer = accept_status_request(&listener);
        send_bootstrap_status(&mut peer);
        assert_eq!(read_frame(&mut peer).unwrap()["op"], "list");
        peer.write_all(&encode_frame(&json!({"reply":"list","threads":[]})))
            .unwrap();
        answer_watches(&mut peer);
        assert_eq!(
            read_frame(&mut peer).unwrap(),
            json!({"op":"open-project","path":"/work/Books"})
        );
        assert_eq!(
            read_frame(&mut peer).unwrap(),
            json!({"op":"open-project","path":"~/Projects/Notes","create":true})
        );
        assert_eq!(
            read_frame(&mut peer).unwrap(),
            json!({"op":"open-project","path":"/work/Reading","expected_identity":"2:8:42"})
        );
        assert_eq!(
            read_frame(&mut peer).unwrap(),
            json!({"op":"add-project-folder","project":"one","path":"/docs"})
        );
        assert_eq!(
            read_frame(&mut peer).unwrap(),
            json!({"op":"update-project","project":"one","name":"Reading","pinned":true,"icon":"pencil"})
        );
        assert_eq!(
            read_frame(&mut peer).unwrap(),
            json!({"op":"choose-project","thread":"first","project":null})
        );
        peer.write_all(&encode_frame(&json!({"reply":"project-saved","project":null})))
            .unwrap();
        peer.write_all(&encode_frame(&json!({"event":"projects","projects":[
            {"id":"one","name":"Reading","primary":"/work/Books","folders":["/docs"],"icon":"pencil","pinned":true}
        ]})))
        .unwrap();
        drop(peer);
        let mut peer = accept_status_request(&listener);
        send_bootstrap_status(&mut peer);
        answer_watches(&mut peer);
    });
    let (tx, mut rx) = events::channel();
    let sender = start(socket, tx.carrying());
    let mut catalogs = Vec::new();
    let mut no_project = false;
    run_with_deadline(&mut rx, &tx, Duration::from_secs(10), |event| {
        match event {
            AgentEvent::Projects(_, projects, _) => {
                if catalogs.is_empty() {
                    sender.dispatch(AgentCommand::OpenProject {
                        path: "/work/Books".into(),
                        create: false,
                        expected_identity: None,
                    });
                    sender.dispatch(AgentCommand::OpenProject {
                        path: "~/Projects/Notes".into(),
                        create: true,
                        expected_identity: None,
                    });
                    sender.dispatch(AgentCommand::OpenProject {
                        path: "/work/Reading".into(),
                        create: false,
                        expected_identity: Some(crowbar_protocol::lever::DirectoryIdentity("2:8:42".into())),
                    });
                    sender.dispatch(AgentCommand::AddProjectFolder {
                        project: "one".into(),
                        path: "/docs".into(),
                    });
                    sender.dispatch(AgentCommand::UpdateProject(crowbar_protocol::lever::UpdateProject {
                        project: "one".into(),
                        name: Some("Reading".into()),
                        pinned: Some(true),
                        icon: Some(crowbar_protocol::lever::ProjectIcon::Pencil),
                        ..Default::default()
                    }));
                    sender.dispatch(AgentCommand::ChooseProject {
                        thread: "first".into(),
                        project: None,
                    });
                }
                catalogs.push(projects);
            }
            AgentEvent::ProjectSaved(None) => no_project = true,
            _ => {}
        }
        catalogs.len() == 3
    });
    server.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(no_project);
    assert!(catalogs[0].is_empty() && catalogs[2].is_empty());
    assert_eq!(catalogs[1][0].id, "one");
    assert_eq!(catalogs[1][0].name, "Reading");
    assert!(catalogs[1][0].pinned);
    assert_eq!(catalogs[1][0].icon, crowbar_protocol::lever::ProjectIcon::Pencil);
    assert_eq!(catalogs[1][0].primary, "/work/Books");
    assert_eq!(catalogs[1][0].folders, ["/docs"]);
}

#[test]
fn a_draft_without_a_saved_instance_drops_its_effort_when_picking_the_last_model() {
    let mut state = connected_state(true);
    let mut status = sample_status(vec!["OpenCode"]);
    status.harness_ids = vec!["opencode".into()];
    state.apply(AgentEvent::Status(status), true);
    let instance = state.active_instance().unwrap().to_owned();
    state.pick_model("b");
    state.select_thread(None);
    state.restore_new_thread_pick(None, false, Some("a"), None, Some("high".into()), Default::default());
    assert_eq!(state.last_model(), Some("b"));
    assert_eq!(state.shown_effort().as_deref(), Some("high"));
    state.pick_instance_model(&instance, "b");
    assert_eq!(state.shown_model().as_deref(), Some("b"));
    assert_eq!(state.shown_effort(), None);
}

#[test]
fn the_drawer_restores_its_selected_thread_over_a_transient_request_source() {
    use super::controller::{DraftArchive, Selection};
    use serde_json::json;
    let dir = short_temp_dir("cs-lever-selection");
    let sock = dir.join("surface");
    let path = dir.join("active-thread");
    save_active_thread(Some(&path), Some("request-source"));
    let listener = UnixListener::bind(&sock).unwrap();
    let server = std::thread::spawn(move || {
        let mut peer = accept_status_request(&listener);
        send_bootstrap_status(&mut peer);
        assert_eq!(read_frame(&mut peer).unwrap(), json!({"op":"resume","thread":"chosen"}));
        peer.write_all(&encode_frame(&json!({"reply":"resumed","thread":"chosen","turns":[]})))
            .unwrap();
        assert_eq!(read_frame(&mut peer).unwrap()["op"], "watch");
    });
    let mut archive = DraftArchive::default();
    archive.history.selected = Some(Selection::Thread("chosen".into()));
    let (tx, mut rx) = events::channel();
    let _sender = start_with_stream_clone(
        sock,
        tx.carrying(),
        INIT_DEADLINE,
        Some(path),
        Some(&archive),
        UnixStream::try_clone,
    );
    run_with_deadline(
        &mut rx,
        &tx,
        Duration::from_secs(5),
        |event| matches!(event, AgentEvent::Connected { resumed: Some(thread), .. } if thread.thread == "chosen"),
    );
    server.join().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_restored_draft_skips_both_thread_fallbacks_and_only_asks_for_its_receipt() {
    let dir = short_temp_dir("cs-lever-draft");
    let sock = dir.join("surface");
    let state_path = dir.join("active-thread");
    save_active_thread(Some(&state_path), Some("t-older"));
    let listener = UnixListener::bind(&sock).unwrap();
    let server = std::thread::spawn(move || {
        use serde_json::json;
        let mut peer = accept_status_request(&listener);
        send_bootstrap_status(&mut peer);
        answer_watches(&mut peer);
        let check = read_frame(&mut peer).unwrap();
        assert_eq!(check, json!({"op": "resolve-draft", "key": "a".repeat(32)}));
        peer.write_all(&encode_frame(&json!({
            "reply": "draft-resolved", "key": check["key"], "thread": "t-new"
        })))
        .unwrap();
    });
    let (tx, mut rx) = events::channel();
    let sender = start_with_stream_clone(
        sock,
        tx.carrying(),
        INIT_DEADLINE,
        Some(state_path.clone()),
        Some(&super::controller::DraftArchive {
            listed: true,
            ..Default::default()
        }),
        UnixStream::try_clone,
    );
    run_with_deadline(&mut rx, &tx, Duration::from_secs(5), |event| match event {
        AgentEvent::Connected {
            resumed: None,
            preserved_thread: None,
            ..
        } => {
            assert_eq!(load_saved_thread(Some(&state_path)), None);
            sender.dispatch(AgentCommand::ResolveDraft { key: "a".repeat(32) });
            false
        }
        AgentEvent::DraftResolved { key, thread } => {
            assert_eq!(key, "a".repeat(32));
            assert_eq!(thread.as_deref(), Some("t-new"));
            true
        }
        AgentEvent::Activity { .. } | AgentEvent::Threads { .. } | AgentEvent::Waits(_) | AgentEvent::Projects(..) => {
            false
        }
        other => panic!("unexpected reply: {other:?}"),
    });
    server.join().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn work_burst_summary_orders_clauses_by_first_appearance_and_picks_representative_icons() {
    use super::types::{Thought, WorkBurstIcon, WorkEntry, format_work_burst_summary};

    let make = |id: &str, kind: &str, title: &str, state: ActState| Act {
        generated_image: None,
        viewed_images: Vec::new(),
        id: id.into(),
        kind: kind.into(),
        title: title.into(),
        state,
        detail: None,
        at: Some(0),
        seq: None,
        cut_bytes: None,
    };
    let thought = Thought {
        id: "th-1".into(),
        text: "Checking the retry cap".into(),
        at: Some(0),
        seq: None,
        cut_bytes: None,
    };

    let cmd1 = make("a1", "command", "cargo test", ActState::Done);
    assert_eq!(
        format_work_burst_summary(&[WorkEntry::Act(&cmd1)], false),
        (WorkBurstIcon::Terminal, "Ran 1 command".into())
    );
    assert_eq!(
        format_work_burst_summary(&[WorkEntry::Act(&cmd1)], true),
        (WorkBurstIcon::Terminal, "Running 1 command…".into())
    );

    let edit1 = make("a2", "edit", "src/worker.rs", ActState::Done);
    let cmd_fail = make("a3", "command", "cargo test", ActState::Failed);
    let cmd2 = make("a4", "command", "cargo test", ActState::Done);
    assert_eq!(
        format_work_burst_summary(
            &[
                WorkEntry::Thought(&thought),
                WorkEntry::Act(&edit1),
                WorkEntry::Act(&cmd1),
                WorkEntry::Act(&cmd_fail),
                WorkEntry::Act(&cmd2),
            ],
            false,
        ),
        (WorkBurstIcon::Wrench, "Changed 1 file and ran 3 commands".into())
    );

    let edit2 = make("a5", "edit", "src/lib.rs", ActState::Done);
    assert_eq!(
        format_work_burst_summary(
            &[
                WorkEntry::Act(&cmd1),
                WorkEntry::Act(&cmd2),
                WorkEntry::Act(&edit1),
                WorkEntry::Act(&edit2),
            ],
            false,
        ),
        (WorkBurstIcon::Wrench, "Ran 2 commands and changed 2 files".into())
    );

    let mut multi_edit = make("a6", "edit", "Change files", ActState::Done);
    multi_edit.detail = Some(r#"[{"path":"a.rs"},{"path":"b.rs"},{"path":"a.rs"},{"path":"c.rs"}]"#.into());
    assert_eq!(
        format_work_burst_summary(&[WorkEntry::Act(&multi_edit)], false),
        (WorkBurstIcon::Pencil, "Changed 3 files".into())
    );
    let unknown_edit = make("a7", "edit", "Change files", ActState::Done);
    assert_eq!(
        format_work_burst_summary(&[WorkEntry::Act(&unknown_edit)], false),
        (WorkBurstIcon::Pencil, "Made 1 edit".into())
    );

    let read1 = make("r1", "read", "a.rs", ActState::Done);
    let read2 = make("r2", "read", "b.rs", ActState::Done);
    let search1 = make("s1", "search", "retry", ActState::Done);
    assert_eq!(
        format_work_burst_summary(
            &[
                WorkEntry::Act(&read1),
                WorkEntry::Act(&read2),
                WorkEntry::Act(&search1),
                WorkEntry::Act(&cmd1),
            ],
            false,
        ),
        (
            WorkBurstIcon::Wrench,
            "Read 2 files, searched 1 time, and ran 1 command".into()
        )
    );

    let clip = make("c1", "other", "read_clipboard", ActState::Done);
    assert_eq!(
        format_work_burst_summary(&[WorkEntry::Act(&clip)], false),
        (WorkBurstIcon::Clipboard, "Read clipboard".into())
    );

    let win = make("w1", "other", "capture_window", ActState::Done);
    let ctx = make("d1", "other", "desktop_context", ActState::Done);
    assert_eq!(
        format_work_burst_summary(&[WorkEntry::Act(&win), WorkEntry::Act(&ctx)], false),
        (
            WorkBurstIcon::Display,
            "Captured 1 window and checked desktop context".into()
        )
    );
}

#[test]
fn turn_timeline_interleaves_compactions_thoughts_bursts_prose_and_steers() {
    use super::types::{Compaction, Steer, Thought, TimelineItem, WorkEntry};
    use crowbar_protocol::lever::CompactionState;

    let p1 = "First note.";
    let p2 = "Second note.";
    let p3 = "Final answer.";
    let answer = format!("{p1}\n\n{p2}\n\n{p3}");
    let at_p2 = p1.len() + 2;
    let at_p3 = at_p2 + p2.len() + 2;

    let act = |id: &str, kind: &str, title: &str, at: Option<usize>| Act {
        generated_image: None,
        viewed_images: Vec::new(),
        id: id.into(),
        kind: kind.into(),
        title: title.into(),
        state: ActState::Done,
        detail: None,
        at,
        seq: None,
        cut_bytes: None,
    };

    let mut turn = Turn {
        tasks: Vec::new(),
        turn: 1,
        message: "Do the work".into(),
        sender: None,
        shares: Vec::new(),
        images: Vec::new(),
        documents: Vec::new(),
        delegate: None,
        acts: vec![
            act("a1", "edit", "a.rs", Some(at_p2)),
            act("a2", "command", "cargo test", Some(at_p2)),
            act("a3", "read", "b.rs", Some(at_p3)),
        ],
        thoughts: vec![
            Thought {
                id: "t-standalone".into(),
                text: "**Inspecting collaboration agents**\nDetails".into(),
                at: Some(0),
                seq: None,
                cut_bytes: None,
            },
            Thought {
                id: "t-mid".into(),
                text: "Running tests after edit".into(),
                at: Some(at_p2),
                seq: None,
                cut_bytes: None,
            },
        ],
        compactions: vec![Compaction {
            id: "c1".into(),
            state: CompactionState::Completed,
            started: Some(10),
            ended: Some(11),
            at: Some(0),
            seq: None,
        }],
        notes: Vec::new(),
        requests: Vec::new(),
        share_requests: Vec::new(),
        subagents: Vec::new(),
        mode: None,
        answer,
        changes: None,
        cut_message: None,
        cut_answer: None,
        failure: None,
        retry: None,
        videos: Vec::new(),
        state: TurnState::Done,
        started: Some(10),
        ended: Some(20),
        from_harness: false,
        from_wait: false,
        from_task: false,
        assignment: false,
        steered: vec![Steer {
            text: "Also check b.rs".into(),
            sender: None,
            at: at_p2,
            seq: None,
            created_at: None,
            shares: Vec::new(),
            images: Vec::new(),
            documents: Vec::new(),
        }],
        queued: Vec::new(),
    };

    let timeline = turn.timeline();
    assert_eq!(timeline.len(), 8);
    assert!(matches!(timeline[0], TimelineItem::Compaction(c) if c.id == "c1"));
    assert_eq!(timeline[1], TimelineItem::Thought(&turn.thoughts[0]));
    assert_eq!(turn.thoughts[0].headline(), "Inspecting collaboration agents");
    assert_eq!(timeline[2], TimelineItem::Prose("First note."));
    match &timeline[3] {
        TimelineItem::WorkBurst { key, entries } => {
            assert_eq!(key, "burst:a1");
            assert_eq!(
                entries,
                &vec![
                    WorkEntry::Thought(&turn.thoughts[1]),
                    WorkEntry::Act(&turn.acts[0]),
                    WorkEntry::Act(&turn.acts[1]),
                ]
            );
        }
        other => panic!("expected work burst, got {other:?}"),
    }
    assert!(matches!(timeline[4], TimelineItem::Steer(s) if s.text == "Also check b.rs"));
    assert_eq!(timeline[5], TimelineItem::Prose("Second note."));
    assert!(matches!(
        &timeline[6],
        TimelineItem::WorkBurst { key, entries } if key == "burst:a3" && entries.len() == 1
    ));
    assert_eq!(timeline[7], TimelineItem::Prose("Final answer."));

    turn.notes = vec![Note {
        id: "told".into(),
        text: "Lever told the Agent: “Check b.rs” finished.".into(),
        told: Some(crowbar_protocol::lever::NotePlace {
            at: at_p2 as u64,
            order: 9,
        }),
        progress: false,
    }];
    let told = turn.timeline();
    assert_eq!(told.len(), 9);
    assert_eq!(told[3], TimelineItem::Told(&turn.notes[0]));
    assert!(matches!(told[5], TimelineItem::Steer(s) if s.text == "Also check b.rs"));
}

#[test]
fn wire_and_state_apply_thoughts_act_output_compactions_and_thought_paging() {
    use super::wire::parse_agent_event;
    use crowbar_protocol::lever::CompactionState;
    use serde_json::json;

    let mut state = connected_state(true);
    state.apply(
        parse_agent_event(&json!({
            "reply": "resumed",
            "thread": "t-1",
            "working": true,
            "turns": [{
                "turn": 1,
                "message": "Check it",
                "state": "working",
                "acts": [{"act": "a-live", "kind": "command", "title": "tail -f log", "state": "working"}],
                "thoughts": [{"thought": "th-cut", "text": "Part one", "at": 0}],
                "compactions": [{"compaction": "c-1", "state": "in-progress", "started": 10, "at": 0}],
                "cut": [{"text": "thought", "thought": "th-cut", "bytes": 16}]
            }]
        }))
        .unwrap(),
        true,
    );

    let turn = &state.turns()[0];
    assert_eq!(turn.thoughts[0].text, "Part one…");
    assert_eq!(turn.thoughts[0].next_offset(), Some(8));
    assert_eq!(turn.compactions[0].state, CompactionState::InProgress);

    assert!(
        state.apply(
            parse_agent_event(&json!({
                "reply": "text",
                "thread": "t-1",
                "turn": 1,
                "text": "thought",
                "thought": "th-cut",
                "offset": 8,
                "bytes": 16,
                "slice": "Part two"
            }))
            .unwrap(),
            true,
        )
    );
    assert_eq!(state.turns()[0].thoughts[0].text, "Part onePart two");
    assert_eq!(state.turns()[0].thoughts[0].next_offset(), None);

    assert!(
        state.apply(
            parse_agent_event(&json!({
                "event": "act-output",
                "thread": "t-1",
                "turn": 1,
                "act": "a-live",
                "text": "line 1\n"
            }))
            .unwrap(),
            true,
        )
    );
    assert_eq!(state.turns()[0].acts[0].detail.as_deref(), Some("line 1\n"));

    assert!(
        state.apply(
            parse_agent_event(&json!({
                "event": "compaction",
                "thread": "t-1",
                "turn": 1,
                "compaction": "c-1",
                "state": "completed",
                "ended": 12
            }))
            .unwrap(),
            true,
        )
    );
    assert_eq!(state.turns()[0].compactions[0].state, CompactionState::Completed);

    assert!(
        state.apply(
            parse_agent_event(&json!({
                "event": "act",
                "thread": "t-1",
                "turn": 1,
                "act": "a-live",
                "kind": "command",
                "title": "tail -f log",
                "state": "done",
                "detail": "final"
            }))
            .unwrap(),
            true,
        )
    );
    assert!(
        !state.apply(
            parse_agent_event(&json!({
                "event": "act-output",
                "thread": "t-1",
                "turn": 1,
                "act": "a-live",
                "text": "late"
            }))
            .unwrap(),
            true,
        )
    );
    assert_eq!(state.turns()[0].acts[0].detail.as_deref(), Some("final"));
}

#[test]
fn share_audit_acts_inside_work_bursts_never_leak_raw_clipboard_or_selection_text() {
    let make = |id: &str, title: &str, detail: &str| Act {
        generated_image: None,
        viewed_images: Vec::new(),
        id: id.into(),
        kind: "other".into(),
        title: title.into(),
        state: ActState::Done,
        detail: Some(detail.into()),
        at: Some(0),
        seq: None,
        cut_bytes: None,
    };

    let clip_audit = make(
        "clip-1",
        "read_clipboard",
        r#"{"kind":"clipboard","mime":"text/plain","bytes":18,"truncated":false,"timestamp":1}"#,
    );
    assert_eq!(clip_audit.display_title(), "Read clipboard");
    assert_eq!(
        clip_audit.formatted_detail().as_deref(),
        Some("Clipboard · text/plain · 18 B")
    );
    assert_eq!(
        make("clip-2", "read_clipboard", "TOP_SECRET_PASSWORD_12345").formatted_detail(),
        None
    );

    let sel_audit = make(
        "sel-1",
        "read_selection",
        r#"{"kind":"selection","mime":"text/plain","bytes":24,"truncated":false,"timestamp":1}"#,
    );
    assert_eq!(sel_audit.display_title(), "Read primary selection");
    assert_eq!(
        sel_audit.formatted_detail().as_deref(),
        Some("Primary selection · text/plain · 24 B")
    );
    assert_eq!(
        make("sel-2", "read_selection", "PRIVATE_SELECTION_TOKEN").formatted_detail(),
        None
    );

    let win_audit = make(
        "win-1",
        "capture_window",
        r#"{"kind":"window","target":"0x2","title":"notes.md","app_id":"com.crowbaros.Editor","width":1280,"height":800,"scale":120,"mime":"image/png","bytes":8192,"truncated":false,"timestamp":1}"#,
    );
    assert_eq!(win_audit.display_title(), "Captured Editor");
    assert!(win_audit.formatted_detail().unwrap().contains("Window · Editor"));
    assert_eq!(
        make("win-2", "capture_window", "MALFORMED_IMAGE_PAYLOAD").formatted_detail(),
        None
    );

    let disp_audit = make(
        "disp-1",
        "capture_display",
        r#"{"kind":"display","target":"DP-1","title":"DP-1","width":1920,"height":1080,"scale":100,"mime":"image/png","bytes":16384,"truncated":false,"timestamp":1}"#,
    );
    assert_eq!(disp_audit.display_title(), "Captured DP-1");
    assert!(disp_audit.formatted_detail().unwrap().contains("Display · DP-1"));
    assert_eq!(make("disp-2", "capture_display", "{bad json").formatted_detail(), None);

    let ctx_audit = make(
        "ctx-1",
        "desktop_context",
        r#"{"workspace":1,"focused_output":"DP-1","windows":[],"displays":[{"name":"DP-1","width":1920,"height":1080,"x":0,"y":0,"scale":100}]}"#,
    );
    assert_eq!(ctx_audit.display_title(), "Checked desktop context");
    assert!(ctx_audit.formatted_detail().unwrap().contains("Workspace 1"));
}

#[test]
fn single_line_excerpt_skips_markdown_rules_and_preserves_leading_signs() {
    use super::types::single_line_excerpt;

    assert_eq!(
        single_line_excerpt("---\n***\n```\n> \nActual headline", 80).as_deref(),
        Some("Actual headline")
    );
    assert_eq!(
        single_line_excerpt("-5 ms latency", 80).as_deref(),
        Some("-5 ms latency")
    );
    assert_eq!(single_line_excerpt("+12% faster", 80).as_deref(), Some("+12% faster"));
    assert_eq!(single_line_excerpt("- bullet item", 80).as_deref(), Some("bullet item"));
    assert_eq!(single_line_excerpt("```\ncode\n```", 80).as_deref(), Some("code"));
}

#[test]
fn turn_timeline_preserves_equal_offset_seq_mixed_agents_and_cut_answer_order() {
    use super::types::{Subagent, SubagentState, Thought, TimelineItem, WorkEntry};
    use crowbar_protocol::lever::{TaskState, TaskSummary};

    let p1 = "Opening note.";
    let p2 = "Midway note.";
    let p3 = "Closing note.";
    let answer = format!("{p1}\n\n{p2}\n\n{p3}");
    let at_p2 = p1.len() + 2;
    let at_p3 = at_p2 + p2.len() + 2;

    let mut turn = Turn {
        turn: 1,
        message: "Run checks".into(),
        sender: None,
        shares: Vec::new(),
        images: Vec::new(),
        documents: Vec::new(),
        delegate: None,
        acts: vec![
            Act {
                generated_image: None,
                viewed_images: Vec::new(),
                id: "a1".into(),
                kind: "command".into(),
                title: "first".into(),
                state: ActState::Done,
                detail: None,
                at: Some(0),
                seq: Some(1),
                cut_bytes: None,
            },
            Act {
                generated_image: None,
                viewed_images: Vec::new(),
                id: "a2".into(),
                kind: "command".into(),
                title: "second".into(),
                state: ActState::Done,
                detail: None,
                at: Some(0),
                seq: Some(3),
                cut_bytes: None,
            },
            Act {
                generated_image: None,
                viewed_images: Vec::new(),
                id: "a3".into(),
                kind: "command".into(),
                title: "after-sub".into(),
                state: ActState::Done,
                detail: None,
                at: Some(at_p2),
                seq: Some(5),
                cut_bytes: None,
            },
        ],
        thoughts: vec![Thought {
            id: "th-between".into(),
            text: "Thinking between commands".into(),
            at: Some(0),
            seq: Some(2),
            cut_bytes: None,
        }],
        compactions: Vec::new(),
        notes: Vec::new(),
        requests: Vec::new(),
        share_requests: Vec::new(),
        subagents: vec![Subagent {
            parent: None,
            controls: None,
            id: "sub-mid".into(),
            title: "Midway subagent".into(),
            state: SubagentState::Done,
            started: Some(10),
            ended: Some(15),
            at: Some(at_p2),
            seq: Some(4),
            videos: Vec::new(),
            messages: Vec::new(),
            acts: Vec::new(),
        }],
        tasks: vec![TaskSummary {
            role: None,
            system_copy: None,
            fleet: None,
            access: crowbar_protocol::lever::DelegateAccess::FilesOnly,
            mode: "read-only+never".into(),
            why: None,
            copy: None,
            changes: None,
            discussion: None,
            recovery: None,
            retry: None,
            waiting: false,
            delegates: None,
            group_stopped: false,
            group_work_pending: false,
            stopping: false,
            pause: None,
            return_pending: false,
            report: Default::default(),
            independent: false,
            id: "task-mid".into(),
            group: "g-1".into(),
            group_purpose: None,
            purpose: Some("Review".into()),
            turn: 1,
            position: 0,
            state: TaskState::Done,
            instance: "codex".into(),
            model: "gpt".into(),
            effort: None,
            child: None,
            started: 10,
            ended: Some(20),
            error: None,
            activity: None,
            progress_turn: None,
            prompt_may_have_been_sent: None,
            excerpt: Some("Looks good.".into()),
            at: Some(at_p3 as u64),
            seq: Some(6),
            overlaps: Vec::new(),
            after: Vec::new(),
            project_limit: None,
            needs: None,
        }],
        mode: None,
        answer,
        changes: None,
        cut_message: None,
        cut_answer: None,
        failure: None,
        retry: None,
        videos: Vec::new(),
        state: TurnState::Done,
        started: Some(10),
        ended: Some(25),
        from_harness: false,
        from_wait: false,
        from_task: false,
        assignment: false,
        steered: Vec::new(),
        queued: Vec::new(),
    };

    let items = turn.timeline();
    assert_eq!(items.len(), 7, "timeline: {items:?}");
    match &items[0] {
        TimelineItem::WorkBurst { entries, .. } => {
            assert_eq!(entries.len(), 3);
            assert!(matches!(entries[0], WorkEntry::Act(a) if a.id == "a1"));
            assert!(matches!(entries[1], WorkEntry::Thought(t) if t.id == "th-between"));
            assert!(matches!(entries[2], WorkEntry::Act(a) if a.id == "a2"));
        }
        other => panic!("expected equal-offset work burst first, got {other:?}"),
    }
    assert!(matches!(items[1], TimelineItem::Prose(p) if p == p1));
    assert!(matches!(items[2], TimelineItem::Subagent(s) if s.id == "sub-mid"));
    assert!(matches!(&items[3], TimelineItem::WorkBurst { key, .. } if key == "burst:a3"));
    assert!(matches!(items[4], TimelineItem::Prose(p) if p == p2));
    assert!(matches!(items[5], TimelineItem::TaskGroup(g) if g.len() == 1 && g[0].id == "task-mid"));
    assert!(matches!(items[6], TimelineItem::Prose(p) if p == p3));

    turn.answer = "Short cut…".into();
    turn.cut_answer = Some(1000);
    turn.acts = vec![Act {
        generated_image: None,
        viewed_images: Vec::new(),
        id: "a-late".into(),
        kind: "command".into(),
        title: "late".into(),
        state: ActState::Done,
        detail: None,
        at: Some(700),
        seq: Some(2),
        cut_bytes: None,
    }];
    turn.thoughts.clear();
    turn.subagents.clear();
    turn.tasks.clear();
    turn.steered = vec![super::types::Steer {
        text: "Steer at 600".into(),
        sender: None,
        at: 600,
        seq: None,
        created_at: None,
        shares: Vec::new(),
        images: Vec::new(),
        documents: Vec::new(),
    }];
    let cut_items = turn.timeline();
    let steer_pos = cut_items
        .iter()
        .position(|i| matches!(i, TimelineItem::Steer(s) if s.text == "Steer at 600"))
        .unwrap();
    let burst_pos = cut_items
        .iter()
        .position(|i| matches!(i, TimelineItem::WorkBurst { key, .. } if key == "burst:a-late"))
        .unwrap();
    assert!(
        steer_pos < burst_pos,
        "events beyond cut_answer must keep raw offset order: {cut_items:?}"
    );

    let mut state = AgentState::new(true);
    state.apply(
        parse_agent_event(&serde_json::json!({
            "reply": "resumed",
            "thread": "t-live",
            "turns": [{
                "turn": 1,
                "message": "Go",
                "answer": "",
                "state": "working",
                "started": 1
            }]
        }))
        .unwrap(),
        true,
    );
    state.apply(
        AgentEvent::Text {
            thread: "t-live".into(),
            turn: 1,
            text: "First paragraph.\n\n".into(),
        },
        true,
    );
    state.apply(
        AgentEvent::Subagent {
            thread: "t-live".into(),
            turn: 1,
            subagent: Subagent {
                parent: None,
                controls: None,
                id: "sub-live".into(),
                title: "Live sub".into(),
                state: SubagentState::Working,
                started: Some(2),
                ended: None,
                at: None,
                seq: None,
                videos: Vec::new(),
                messages: Vec::new(),
                acts: Vec::new(),
            },
        },
        true,
    );
    state.apply(
        AgentEvent::Text {
            thread: "t-live".into(),
            turn: 1,
            text: "Second paragraph.".into(),
        },
        true,
    );
    let live_items = state.turns()[0].timeline();
    assert!(matches!(live_items[0], TimelineItem::Prose("First paragraph.")));
    assert!(matches!(live_items[1], TimelineItem::Subagent(s) if s.id == "sub-live"));
    assert!(matches!(live_items[2], TimelineItem::Prose("Second paragraph.")));
}

#[test]
fn turn_timeline_property_invariants_hold_across_small_offset_domains() {
    use super::types::{Compaction, Steer, Subagent, SubagentState, Thought, TimelineItem, WorkEntry};
    use crowbar_protocol::lever::{CompactionState, TaskState, TaskSummary};

    let answer = "Alpha.\n\nBeta.\n\nGamma.".to_string();
    let offsets = [None, Some(0usize), Some(8), Some(15)];
    let image = generated_image::completed_act();

    for has_compaction in [false, true] {
        for &act_at in &offsets {
            for &thought_at in &offsets {
                for &sub_at in &offsets {
                    for &task_at in &offsets {
                        let turn = Turn {
                            turn: 1,
                            message: "Prop".into(),
                            sender: None,
                            shares: Vec::new(),
                            images: Vec::new(),
                            documents: Vec::new(),
                            delegate: None,
                            acts: vec![
                                Act {
                                    generated_image: None,
                                    viewed_images: Vec::new(),
                                    id: "a1".into(),
                                    kind: "command".into(),
                                    title: "cmd1".into(),
                                    state: ActState::Done,
                                    detail: None,
                                    at: act_at,
                                    seq: Some(2),
                                    cut_bytes: None,
                                },
                                Act {
                                    at: act_at,
                                    ..image.clone()
                                },
                                Act {
                                    generated_image: None,
                                    viewed_images: Vec::new(),
                                    id: "a2".into(),
                                    kind: "read".into(),
                                    title: "f.rs".into(),
                                    state: ActState::Done,
                                    detail: None,
                                    at: act_at.map(|v| v.max(8)),
                                    seq: Some(5),
                                    cut_bytes: None,
                                },
                            ],
                            thoughts: vec![Thought {
                                id: "th1".into(),
                                text: "Reasoning".into(),
                                at: thought_at,
                                seq: Some(4),
                                cut_bytes: None,
                            }],
                            compactions: if has_compaction {
                                vec![Compaction {
                                    id: "c1".into(),
                                    state: CompactionState::Completed,
                                    started: Some(1),
                                    ended: Some(2),
                                    at: Some(0),
                                    seq: Some(1),
                                }]
                            } else {
                                Vec::new()
                            },
                            notes: Vec::new(),
                            requests: Vec::new(),
                            share_requests: Vec::new(),
                            subagents: vec![Subagent {
                                parent: None,
                                controls: None,
                                id: "s1".into(),
                                title: "Sub".into(),
                                state: SubagentState::Done,
                                started: Some(1),
                                ended: Some(2),
                                at: sub_at,
                                seq: Some(6),
                                videos: Vec::new(),
                                messages: Vec::new(),
                                acts: Vec::new(),
                            }],
                            tasks: vec![TaskSummary {
                                role: None,
                                system_copy: None,
                                fleet: None,
                                access: crowbar_protocol::lever::DelegateAccess::FilesOnly,
                                mode: "read-only+never".into(),
                                why: None,
                                copy: None,
                                changes: None,
                                discussion: None,
                                recovery: None,
                                retry: None,
                                waiting: false,
                                delegates: None,
                                group_stopped: false,
                                group_work_pending: false,
                                stopping: false,
                                pause: None,
                                return_pending: false,
                                report: Default::default(),
                                independent: false,
                                id: "tk1".into(),
                                group: "g1".into(),
                                group_purpose: None,
                                purpose: None,
                                turn: 1,
                                position: 0,
                                state: TaskState::Done,
                                instance: "codex".into(),
                                model: "gpt".into(),
                                effort: None,
                                child: None,
                                started: 1,
                                ended: Some(2),
                                error: None,
                                activity: None,
                                progress_turn: None,
                                prompt_may_have_been_sent: None,
                                excerpt: None,
                                at: task_at.map(|v| v as u64),
                                seq: Some(7),
                                overlaps: Vec::new(),
                                after: Vec::new(),
                                project_limit: None,
                                needs: None,
                            }],
                            mode: None,
                            answer: answer.clone(),
                            changes: None,
                            cut_message: None,
                            cut_answer: None,
                            failure: None,
                            retry: None,
                            videos: Vec::new(),
                            state: TurnState::Done,
                            started: Some(1),
                            ended: Some(5),
                            from_harness: false,
                            from_wait: false,
                            from_task: false,
                            assignment: false,
                            steered: vec![Steer {
                                text: "Nudge".into(),
                                sender: None,
                                at: 8,
                                seq: None,
                                created_at: None,
                                shares: Vec::new(),
                                images: Vec::new(),
                                documents: Vec::new(),
                            }],
                            queued: Vec::new(),
                        };

                        let items = turn.timeline();
                        let mut seen_acts = Vec::new();
                        let mut seen_thoughts = 0usize;
                        let mut seen_compactions = 0usize;
                        let mut seen_subs = 0usize;
                        let mut seen_tasks = 0usize;
                        let mut seen_steers = 0usize;
                        let mut burst_keys = std::collections::HashSet::new();
                        let mut prose_words = String::new();

                        for item in &items {
                            match item {
                                TimelineItem::InspectViewer(id, _)
                                | TimelineItem::Recording(id, _)
                                | TimelineItem::ThreadSearch(id, ..) => {
                                    seen_acts.push(*id);
                                }
                                TimelineItem::GeneratedImage(card) => seen_acts.push(card.image.id.as_str()),
                                TimelineItem::Compaction(_) => seen_compactions += 1,
                                TimelineItem::Thought(_) => seen_thoughts += 1,
                                TimelineItem::WorkBurst { key, entries } => {
                                    assert!(burst_keys.insert(key.clone()), "duplicate burst key {key}");
                                    for entry in entries {
                                        match entry {
                                            WorkEntry::Act(a) => seen_acts.push(a.id.as_str()),
                                            WorkEntry::Thought(_) => seen_thoughts += 1,
                                        }
                                    }
                                }
                                TimelineItem::Prompt { .. } => unreachable!("a turn has no prompt of a subagent"),
                                TimelineItem::Subagent(_) => seen_subs += 1,
                                TimelineItem::TaskGroup(g) => seen_tasks += g.len(),
                                TimelineItem::Prose(p) => {
                                    if !prose_words.is_empty() {
                                        prose_words.push(' ');
                                    }
                                    prose_words.push_str(p);
                                }
                                TimelineItem::Steer(_) => seen_steers += 1,
                                TimelineItem::Told(note) => panic!("no notice was given: {note:?}"),
                            }
                        }

                        assert_eq!(seen_acts, vec!["a1", "image-sunset", "a2"]);
                        assert_eq!(seen_thoughts, 1);
                        assert_eq!(seen_compactions, usize::from(has_compaction));
                        assert_eq!(seen_subs, 1);
                        assert_eq!(seen_tasks, 1);
                        assert_eq!(seen_steers, 1);
                        let got: Vec<&str> = prose_words.split_whitespace().collect();
                        let expected: Vec<&str> = answer.split_whitespace().collect();
                        assert_eq!(got, expected);
                    }
                }
            }
        }
    }
}

#[test]
fn truncated_act_detail_pages_through_read_act_while_share_reads_never_page() {
    let resumed = parse_agent_event(&serde_json::json!({
        "reply": "resumed",
        "thread": "t-1",
        "turns": [{
            "turn": 1,
            "message": "Run",
            "answer": "Done.",
            "state": "done",
            "acts": [
                {"act": "a-1", "kind": "command", "title": "cargo test", "state": "done", "detail": "first slice"},
                {"act": "a-clip", "kind": "other", "title": "read_clipboard", "state": "done", "detail": "secret"}
            ],
            "subagents": [{
                "subagent": "sub-1",
                "title": "Helper",
                "state": "done",
                "acts": [
                    {"act": "sa-1", "kind": "command", "title": "ls", "state": "done", "detail": "sub slice"}
                ]
            }],
            "cut": [
                {"text": "act", "act": "a-1", "bytes": 22},
                {"text": "act", "act": "a-clip", "bytes": 20},
                {"text": "subagent-act", "subagent": "sub-1", "act": "sa-1", "bytes": 18}
            ]
        }]
    }))
    .unwrap();

    let mut state = AgentState::new(true);
    state.apply(resumed, true);
    assert_eq!(state.turns()[0].acts[0].next_detail_offset(), Some(11));
    assert_eq!(state.turns()[0].subagents[0].acts[0].next_detail_offset(), Some(9));

    let slice = parse_agent_event(&serde_json::json!({
        "reply": "text",
        "thread": "t-1",
        "turn": 1,
        "text": "act",
        "act": "a-1",
        "offset": 11,
        "slice": " rest slice",
        "bytes": 22
    }))
    .unwrap();
    assert!(state.apply(slice, true));
    assert_eq!(
        state.turns()[0].acts[0].detail.as_deref(),
        Some("first slice rest slice")
    );
    assert_eq!(state.turns()[0].acts[0].next_detail_offset(), None);

    let sub_slice = parse_agent_event(&serde_json::json!({
        "reply": "text",
        "thread": "t-1",
        "turn": 1,
        "text": "subagent-act",
        "subagent": "sub-1",
        "act": "sa-1",
        "offset": 9,
        "slice": " sub rest",
        "bytes": 18
    }))
    .unwrap();
    assert!(state.apply(sub_slice, true));
    assert_eq!(
        state.turns()[0].subagents[0].acts[0].detail.as_deref(),
        Some("sub slice sub rest")
    );
    assert_eq!(state.turns()[0].subagents[0].acts[0].next_detail_offset(), None);
}

#[test]
fn equal_offset_steer_splits_acts_in_chronological_order() {
    use super::types::TimelineItem;

    let mut state = AgentState::new(true);
    let resumed = parse_agent_event(&serde_json::json!({
        "reply": "resumed",
        "thread": "t-1",
        "title": "Steer ordering",
        "working": true,
        "turns": [{
            "turn": 1,
            "message": "Investigate",
            "answer": "",
            "state": "working"
        }]
    }))
    .unwrap();
    assert!(state.apply(resumed, true));

    let act_a = parse_agent_event(&serde_json::json!({
        "event": "act",
        "thread": "t-1",
        "turn": 1,
        "act": "a-1",
        "kind": "command",
        "title": "cargo check",
        "state": "done",
        "at": 0,
        "order": 1
    }))
    .unwrap();
    let steer = parse_agent_event(&serde_json::json!({
        "event": "steered",
        "thread": "t-1",
        "turn": 1,
        "text": "Run clippy instead",
        "order": 2
    }))
    .unwrap();
    let act_b = parse_agent_event(&serde_json::json!({
        "event": "act",
        "thread": "t-1",
        "turn": 1,
        "act": "a-2",
        "kind": "command",
        "title": "cargo clippy",
        "state": "done",
        "at": 0,
        "order": 3
    }))
    .unwrap();
    assert!(state.apply(act_a, true));
    assert!(state.apply(steer, true));
    assert!(state.apply(act_b, true));

    let items = state.turns()[0].timeline();
    assert_eq!(items.len(), 3, "steer must split equal-offset acts into two bursts");
    assert!(matches!(items[0], TimelineItem::WorkBurst { ref key, .. } if key == "burst:a-1"));
    assert!(matches!(items[1], TimelineItem::Steer(s) if s.text == "Run clippy instead"));
    assert!(matches!(items[2], TimelineItem::WorkBurst { ref key, .. } if key == "burst:a-2"));

    let mut unplaced = state.turns()[0].clone();
    unplaced.steered[0].seq = None;
    let items = unplaced.timeline();
    assert!(matches!(
        items.last(),
        Some(TimelineItem::Steer(s)) if s.text == "Run clippy instead"
    ));
}

#[test]
fn live_reasoning_headline_tracks_latest_streaming_heading_and_falls_back_cleanly() {
    let mut thought = Thought {
        id: "th-1".into(),
        text: "**Inspecting collaboration agents**\nChecking harness status.\n\n**Formatting multiline code**\nWrapping array literals."
            .into(),
        at: Some(0),
        seq: Some(1),
        cut_bytes: None,
    };
    assert_eq!(thought.live_headline(), "Formatting multiline code");

    thought.text.push_str("\n\n## Verifying formatting\nRunning cargo fmt.");
    assert_eq!(thought.live_headline(), "Verifying formatting");

    let unclosed = Thought {
        id: "th-2".into(),
        text: "**First step**\nWorking...\n**Unfinished heading".into(),
        at: Some(0),
        seq: Some(2),
        cut_bytes: None,
    };
    assert_eq!(unclosed.live_headline(), "First step");

    let plain = Thought {
        id: "th-3".into(),
        text: "Comparing the two branches before editing.".into(),
        at: Some(0),
        seq: Some(3),
        cut_bytes: None,
    };
    assert_eq!(plain.live_headline(), "Comparing the two branches before editing.");
}

#[test]
fn waiting_command_classification_distinguishes_waiting_commands_from_normal_runs() {
    for cmd in [
        "sleep 30",
        "tail -f /var/log/build.log",
        "tail -F app.log",
        "tail --follow app.log",
        "watch -n 2 df -h",
        "monitor --interval 5",
        "wait 1234",
        "journalctl -u lever -f",
        "kubectl logs -f pod/api",
        "kubectl get pods -w",
        "kubectl rollout status deploy/web --watch",
        "docker logs --follow web",
        "gh run watch 9991",
        "gh pr checks --watch",
        "npm run build &",
        "cd /work/project && sleep 5",
        "FOO=1 tail -f output.log",
        "bash -lc 'tail -n 20 app.log; sleep 5'",
        "bash -c 'journalctl -u lever -f'",
    ] {
        assert!(waiting_command_matches(cmd), "expected waiting command: {cmd}");
    }
    for cmd in [
        "cargo test --workspace",
        "tail -n 20 build.log",
        "echo a && echo b",
        "git status",
        "rg watch apps/shell/src",
        "docker run -w /src image make",
        "podman run -w /work image cargo test",
        "echo \"✅ done\"",
        "ls 日本",
        "mv ä b",
    ] {
        assert!(!waiting_command_matches(cmd), "expected non-waiting command: {cmd}");
    }

    for glyph in ["ä", "日", "✅"] {
        for pad in 0..=10 {
            let prefix_pad = "a".repeat(pad);
            let non_waiting = format!("{prefix_pad}{glyph} echo ok");
            let waiting = format!("{prefix_pad}{glyph}=1 sleep 5");
            for sample in [non_waiting, waiting] {
                let expected = waiting_command_matches(&sample);
                for lead in ["run ", "Run ", "running ", "Running "] {
                    let prefixed = format!("{lead}{sample}");
                    assert_eq!(
                        waiting_command_matches(&prefixed),
                        expected,
                        "prefix invariance failed for {prefixed:?}"
                    );
                }
            }
        }
    }

    let make_act = |kind: &str, title: &str, state: ActState| Act {
        generated_image: None,
        viewed_images: Vec::new(),
        id: "a-1".into(),
        kind: kind.into(),
        title: title.into(),
        state,
        detail: None,
        at: Some(0),
        seq: Some(1),
        cut_bytes: None,
    };
    assert!(make_act("wait", "Waiting on child thread", ActState::Working).is_waiting_command());
    assert!(make_act("command", "tail -f build.log", ActState::Working).is_waiting_command());
    assert!(!make_act("command", "tail -f build.log", ActState::Done).is_waiting_command());
    assert!(!make_act("read", "read_clipboard", ActState::Working).is_waiting_command());
}

#[test]
fn an_answer_applies_only_to_its_own_agent_and_act_in_a_summary() {
    use super::types::WorkEntry;
    let mut turn = parse_turn(&serde_json::json!({
        "turn":1, "state":"stopped", "message":"Check the result",
        "acts":[{"act":"one","kind":"command","title":"printf A","state":"failed"},
            {"act":"two","kind":"command","title":"printf B","state":"failed"}],
        "requests":[{"request":"ask","kind":"command","act":"one","state":"answered","answer":"no",
            "title":"Run","detail":"printf A","answers":[{"answer":"no","name":"Reject"}]}]
    }))
    .unwrap();
    for source in [None, Some("one"), Some("two")] {
        turn.requests[0].subagent = source.map(str::to_owned);
        for target in [None, Some("one"), Some("two")] {
            for act in &turn.acts {
                let (_, summary, running) = turn.burst_summary(&[WorkEntry::Act(act)], target);
                assert!(!running);
                assert_eq!(
                    summary,
                    if source == target && act.id == "one" {
                        "Command declined"
                    } else {
                        "Ran 1 command"
                    }
                );
            }
        }
    }
}

#[test]
fn an_early_tool_update_cannot_promote_an_unapproved_command_to_a_running_wait() {
    use super::types::WorkEntry;

    let mut turn = parse_turn(&serde_json::json!({
        "turn":1,"state":"working","message":"Wait for the test","mode":"ask-first",
        "acts":[{"act":"a","kind":"command","state":"working","title":"Running sleep 4"}],
        "requests":[{"request":"permission","kind":"command","state":"answered","answer":"once",
            "act":"a","title":"Run a command","detail":"sleep 4","answers":[{"answer":"once","name":"Allow once"}]}]
    }))
    .unwrap();
    for kind in ["command", "execute", "shell", "bash"] {
        turn.acts[0].kind = kind.into();
        for (scope, id, answer) in [
            (None, "other", "once"),
            (Some("child"), "a", "always"),
            (None, "a", "once"),
            (None, "a", "always"),
        ] {
            turn.requests[0].subagent = scope.map(str::to_owned);
            turn.requests[0].act = Some(id.into());
            turn.requests[0].answer = Some(answer.into());
            for state in [ActState::Pending, ActState::Working] {
                turn.acts[0].state = state;
                let act = &turn.acts[0];
                let running = scope.is_none() && id == "a" && state == ActState::Working;
                let footer = turn.live_footer().unwrap();
                assert_eq!(
                    footer.waiting_commands.len(),
                    usize::from(running),
                    "{kind} {scope:?} {id} {state:?}"
                );
                assert_eq!(footer.act.is_none(), running);
                assert_eq!(turn.waiting_commands(), footer.waiting_commands);
                assert!(turn.timeline_settled(Some(&footer), None).is_empty());
                let (_, summary, active) = turn.burst_summary(&[WorkEntry::Act(act)], None);
                assert_eq!(active, running);
                assert_eq!(summary, if running { "Running 1 command…" } else { "Command" });
            }
        }
    }
}

#[test]
fn overlapping_command_updates_keep_the_finished_count_separate_from_the_unconfirmed_commands() {
    use super::types::WorkEntry;
    let turn = parse_turn(&serde_json::json!({
        "turn":1,"state":"working","message":"Check the output","mode":"ask-first",
        "acts":[{"act":"a","kind":"command","state":"done","title":"ls"},
            {"act":"b","kind":"command","state":"working","title":"Running date"},
            {"act":"c","kind":"command","state":"pending","title":"Run pwd"}],
        "subagents":[{"subagent":"child","title":"Helper","state":"working","acts":[
            {"act":"a","kind":"command","state":"working","title":"Running uname"}]}],
        "requests":[{"request":"permission","kind":"command","state":"answered","answer":"once",
            "act":"a","title":"Run a command","detail":"ls","answers":[{"answer":"once","name":"Allow once"}]}]
    }))
    .unwrap();
    let entries = turn.acts.iter().map(WorkEntry::Act).collect::<Vec<_>>();
    for (slice, expected) in [
        (&entries[..2], "Ran 1 command · 1 other command"),
        (&entries[1..], "2 commands"),
        (&entries[..], "Ran 1 command · 2 other commands"),
    ] {
        let (_, summary, running) = turn.burst_summary(slice, None);
        assert_eq!(summary, expected);
        assert!(!running);
    }
    assert_eq!(turn.subagents[0].preview(&turn).as_deref(), Some("uname"));
}

#[test]
fn only_an_approved_or_unrelated_wait_command_enters_the_waiting_bar() {
    let mut turn = parse_turn(&serde_json::json!({
        "turn":1, "state":"working", "message":"Check the result",
        "acts":[{"act":"timer","kind":"command","title":"Running sleep 4","state":"working"}],
        "requests":[{"request":"permission","kind":"command","act":"timer","state":"waiting",
            "title":"sleep 4","detail":"sleep 4","answers":[{"answer":"once","name":"Allow once"}]}]
    }))
    .unwrap();
    for (state, sending, answer, label) in [
        (RequestState::Waiting, None, None, Some("Wants to run sleep 4")),
        (RequestState::Waiting, Some("once"), None, Some("Sending decision…")),
        (RequestState::Answered, None, Some("no"), Some("Request declined")),
        (RequestState::Answered, None, Some("never"), Some("Request declined")),
        (RequestState::Withdrawn, None, None, Some("Request withdrawn")),
        (RequestState::Answered, None, Some("once"), None),
        (RequestState::Answered, None, Some("always"), None),
    ] {
        let req = &mut turn.requests[0];
        req.state = state;
        req.sending = sending.map(str::to_owned);
        req.answer = answer.map(str::to_owned);
        assert_eq!(turn.sending_answer(), sending.is_some());
        for (id, subagent) in [("timer", None), ("other", None), ("timer", Some("helper"))] {
            turn.requests[0].act = Some(id.into());
            turn.requests[0].subagent = subagent.map(str::to_owned);
            let expected = label.filter(|_| id == "timer" && subagent.is_none());
            let footer = turn.live_footer().unwrap();
            assert_eq!(turn.approval_label(&turn.acts[0], None).as_deref(), expected);
            assert_eq!(
                turn.unconfirmed_command(&turn.acts[0], None),
                expected.map(|_| "sleep 4")
            );
            assert_eq!(footer.act.is_some(), expected.is_some());
            assert_eq!(footer.waiting_commands.len(), usize::from(expected.is_none()));
            assert_eq!(footer.waiting_commands, turn.waiting_commands());
            assert!(turn.timeline_settled(Some(&footer), None).is_empty());
        }
    }
}

#[test]
fn live_footer_splits_active_rows_from_settled_timeline_without_duplication() {
    let mut state = AgentState::new(true);
    state.set_connected_for_test(true);
    state.apply(
        parse_agent_event(&serde_json::json!({
            "reply": "resumed",
            "thread": "t-live",
            "title": "Live footer",
            "cwd": "/tmp",
            "working": true,
            "turns": [{
                "turn": 1,
                "message": "Run checks",
                "answer": "Checked the first pass.",
                "state": "working",
                "started": 1000,
                "acts": [
                    {"act": "a-done", "kind": "command", "title": "cargo check", "state": "done", "at": 0, "order": 1},
                    {"act": "a-live", "kind": "edit", "title": "src/lib.rs", "state": "working", "at": 23, "order": 3},
                    {"act": "a-wait", "kind": "command", "title": "tail -f build.log", "state": "working", "at": 23, "order": 4}
                ],
                "thoughts": [
                    {"thought": "th-old", "text": "Early thought", "at": 0, "order": 0},
                    {"thought": "th-live", "text": "**Formatting multiline code**\nUpdating tests", "at": 23, "order": 2}
                ],
                "compactions": [
                    {"compaction": "cmp-live", "state": "in-progress", "started": 1005, "at": 23, "order": 5}
                ]
            }]
        }))
        .unwrap(),
        true,
    );
    let turn = &state.turns()[0];
    let footer = turn.live_footer().expect("working turn has live footer");
    assert!(footer.has_rows());
    assert!(matches!(footer.compaction, Some(c) if c.id == "cmp-live"));
    assert_eq!(footer.thought.map(|t| t.id.as_str()), Some("th-live"));
    assert_eq!(footer.act.map(|a| a.id.as_str()), Some("a-live"));
    assert_eq!(footer.waiting_commands.len(), 1);
    assert_eq!(footer.waiting_commands[0].id, "a-wait");

    let settled = turn.timeline_settled(Some(&footer), None);
    assert!(
        settled
            .iter()
            .any(|item| matches!(item, TimelineItem::WorkBurst { key, .. } if key == "burst:a-done")),
        "settled earlier work burst stays above footer"
    );
    assert!(
        settled
            .iter()
            .any(|item| matches!(item, TimelineItem::Prose(p) if *p == "Checked the first pass.")),
        "settled prose stays above footer"
    );
    assert!(
        !settled
            .iter()
            .any(|item| matches!(item, TimelineItem::Compaction(c) if c.id == "cmp-live")),
        "live compaction is not duplicated in settled timeline"
    );
    assert!(
        !settled
            .iter()
            .any(|item| matches!(item, TimelineItem::Thought(t) if t.id == "th-live")),
        "live thought is not duplicated in settled timeline"
    );
    for item in &settled {
        if let TimelineItem::WorkBurst { entries, .. } = item {
            for entry in entries {
                if let WorkEntry::Act(act) = entry {
                    assert_ne!(act.id, "a-live");
                    assert_ne!(act.id, "a-wait");
                }
            }
        }
    }

    let mut stale_thought_state = AgentState::new(true);
    stale_thought_state.set_connected_for_test(true);
    stale_thought_state.apply(
        parse_agent_event(&serde_json::json!({
            "reply": "resumed",
            "thread": "t-stale-thought",
            "title": "Stale thought order",
            "cwd": "/work/project",
            "working": true,
            "turns": [{
                "turn": 1,
                "message": "Run checks",
                "answer": "",
                "state": "working",
                "started": 1000,
                "thoughts": [
                    {"thought": "th-early", "text": "Early reasoning", "at": 0, "order": 1}
                ],
                "acts": [
                    {"act": "a-1", "kind": "command", "title": "cargo check", "state": "done", "at": 0, "order": 2},
                    {"act": "a-2", "kind": "command", "title": "cargo test", "state": "working", "at": 0, "order": 3}
                ]
            }]
        }))
        .unwrap(),
        true,
    );
    let stale_turn = &stale_thought_state.turns()[0];
    let stale_footer = stale_turn.live_footer().expect("working turn has footer");
    assert!(
        stale_footer.thought.is_none(),
        "earlier thought before a settled act must stay in chronological order"
    );
    assert_eq!(stale_footer.act.map(|a| a.id.as_str()), Some("a-2"));
    assert!(
        stale_turn
            .timeline_settled(Some(&stale_footer), None)
            .iter()
            .any(|item| matches!(
                item,
                TimelineItem::WorkBurst { entries, .. }
                    if entries.iter().any(|e| matches!(e, WorkEntry::Thought(t) if t.id == "th-early"))
            )),
        "settled earlier thought remains inside its chronological burst"
    );

    let mut task_after_thought_state = AgentState::new(true);
    task_after_thought_state.set_connected_for_test(true);
    task_after_thought_state.apply(
        parse_agent_event(&serde_json::json!({
            "reply": "resumed",
            "thread": "t-task-order",
            "title": "Task after thought",
            "cwd": "/work/project",
            "working": true,
            "turns": [{
                "turn": 1,
                "message": "Delegate review",
                "answer": "",
                "state": "working",
                "started": 1000,
                "thoughts": [
                    {"thought": "th-before-task", "text": "Planning delegation", "at": 0, "order": 1}
                ],
                "tasks": [{
                    "access":"files-only","mode":"read-only+never",
                    "id": "rev-1",
                    "group": "g-1",
                    "purpose": "Review patch",
                    "turn": 1,
                    "position": 0,
                    "at": 0,
                    "order": 2,
                    "state": "working",
                    "instance": "codex",
                    "model": "gpt-5.4",
                    "child": {"thread": "t-child-1", "turn": 1},
                    "started": 1001
                }]
            }]
        }))
        .unwrap(),
        true,
    );
    let task_turn = &task_after_thought_state.turns()[0];
    let task_footer = task_turn.live_footer().expect("working turn has footer");
    assert!(
        task_footer.thought.is_none(),
        "thought before a delegated task must stay settled above the task row"
    );
    assert!(
        task_turn
            .timeline_settled(Some(&task_footer), None)
            .iter()
            .any(|item| matches!(
                item,
                TimelineItem::Thought(t) if t.id == "th-before-task"
            )),
        "thought before a delegated task remains in settled timeline"
    );
}

#[test]
fn a_recordings_acts_read_as_sentences_and_never_as_tool_names_or_json() {
    let act = |kind: &str, title: &str, state, detail: Option<&str>| Act {
        generated_image: None,
        viewed_images: Vec::new(),
        id: "act".into(),
        kind: kind.into(),
        title: title.into(),
        state,
        detail: detail.map(str::to_owned),
        at: None,
        seq: None,
        cut_bytes: None,
    };
    for (tool, words) in [
        (
            "start_recording",
            ["Asking to record", "Began to record", "Did not record"],
        ),
        (
            "stop_recording",
            ["Saving the recording", "Got the recording", "Found no recording"],
        ),
    ] {
        for (state, words) in [ActState::Working, ActState::Done, ActState::Failed]
            .into_iter()
            .zip(words)
        {
            for title in [format!("crowbar_{tool}"), format!("mcp__crowbar__{tool}")] {
                assert_eq!(act("other", &title, state, None).display_title(), words, "{title}");
            }
        }
    }
    let kind = crowbar_protocol::lever::RECORDING_ACT;
    let shown = |detail| act(kind, "Recording Files", ActState::Working, Some(detail)).formatted_detail();
    assert_eq!(shown(r#"{"what":"Files","since":1}"#).as_deref(), Some("Files"));
    assert_eq!(
        shown(r#"{"what":"Files","path":"/t/a.mp4"}"#).as_deref(),
        Some("/t/a.mp4")
    );
}

#[test]
fn a_long_copy_leaves_other_requests_free_and_can_be_cancelled() {
    use crowbar_protocol::lever::{CancelProjectCopy, CheckWorkFolder, CopyStart, CreateProjectCopy};
    use serde_json::json;
    let sock = short_temp_dir("copy").join("lever");
    let listener = UnixListener::bind(&sock).unwrap();
    let copying = std::sync::Arc::new(std::sync::OnceLock::<UnixStream>::new());
    std::thread::spawn(move || {
        for peer in listener.incoming() {
            let copying = copying.clone();
            std::thread::spawn(move || {
                let mut peer = peer.unwrap();
                while let Ok(request) = read_frame(&mut peer) {
                    let reply = match request["op"].as_str() {
                        None => request,
                        Some("create-project-copy") => {
                            copying.set(peer.try_clone().unwrap()).unwrap();
                            continue;
                        }
                        Some("check-work-folder") => {
                            copying.wait();
                            json!({"reply":"work-folder","project":request["project"],"folder":"/work/book"})
                        }
                        Some("cancel-project-copy") => {
                            assert_eq!((&request["project"], &request["key"]), (&json!("one"), &json!("draft")));
                            let stopped = json!({"reply":"error","code":"cancelled","message":"Stopped."});
                            copying.wait().write_all(&encode_frame(&stopped)).unwrap();
                            json!({"reply":"ok"})
                        }
                        Some(_) => continue,
                    };
                    peer.write_all(&encode_frame(&reply)).unwrap();
                }
            });
        }
    });
    let (tx, mut rx) = events::channel();
    let sender = start(sock, tx.carrying());
    sender.dispatch(AgentCommand::CreateProjectCopy(CreateProjectCopy {
        project: "one".into(),
        key: "draft".into(),
        folder: None,
        start: CopyStart::Current,
        branch: None,
        exclude: Vec::new(),
        compare_with: None,
    }));
    let look = CheckWorkFolder {
        project: "one".into(),
        folder: None,
        request_id: None,
    };
    sender.dispatch(AgentCommand::CheckWorkFolder(look.clone()));
    let mut looked = false;
    run_with_deadline(&mut rx, &tx, Duration::from_secs(10), |event| match event {
        AgentEvent::WorkFolder { request, found } => {
            assert_eq!(request, look);
            assert_eq!(found.unwrap().folder, "/work/book");
            sender.dispatch(AgentCommand::CancelProjectCopy(CancelProjectCopy {
                project: "one".into(),
                key: "draft".into(),
            }));
            looked = true;
            false
        }
        AgentEvent::CopyFinished { key, made } => {
            assert!(looked);
            assert_eq!((key.as_str(), made), ("draft", Err("Stopped.".into())));
            true
        }
        _ => false,
    });
}

#[test]
fn a_copy_is_looked_up_on_its_own_connection_and_a_refusal_says_nothing() {
    use serde_json::json;
    let dir = short_temp_dir("cs-find-copy");
    let socket = dir.join("surface");
    let listener = UnixListener::bind(&socket).unwrap();
    let (tx, mut rx) = events::channel();
    let sender = start(socket, tx.carrying());
    let mut peer = accept_status_request(&listener);
    send_bootstrap_status(&mut peer);
    assert_eq!(read_frame(&mut peer).unwrap()["op"], "list");
    peer.write_all(&encode_frame(&json!({"reply":"list","threads":[]})))
        .unwrap();
    answer_watches(&mut peer);
    let row = |id: &str| {
        json!({"source_available":true,"working_available":true,"copy":{"id":id,"project":"one","key":"k",
            "start":"current","created_at":1,"files":1,"bytes":1,"exclusions":[],
            "source":{"path":"/work/book","identity":"a"},"working":{"path":"/copies/c-one","identity":"b"}}})
    };
    for reply in [
        json!({"reply":"error","code":"project-error","message":"Project folders are being checked. Try again shortly."}),
        json!({"reply":"project-copies","copies":[]}),
        json!({"reply":"project-copies","copies":[row("c-other")]}),
        json!({"reply":"project-copies","copies":[row("c-one")]}),
    ] {
        sender.dispatch(AgentCommand::FindCopy {
            project: "one".into(),
            copy: "c-one".into(),
        });
        let mut peer = catalog_peer(&listener);
        assert_eq!(
            read_frame(&mut peer).unwrap(),
            json!({"op":"project-copies","project":"one","id":"c-one"})
        );
        peer.write_all(&encode_frame(&reply)).unwrap();
        assert!(read_frame(&mut peer).is_err());
    }
    run_with_deadline(&mut rx, &tx, INIT_DEADLINE, |event| match event {
        AgentEvent::CopyFound(copy) => {
            assert_eq!(copy.id, "c-one");
            true
        }
        AgentEvent::Error { message, .. } => panic!("{message}"),
        _ => false,
    });
}

#[test]
fn a_cancel_is_repeated_until_lever_takes_it_and_stops_once_the_copy_has_ended() {
    use crowbar_protocol::lever::{CancelProjectCopy, CopyStart, CreateProjectCopy};
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use serde_json::json;
    let dir = short_temp_dir("cs-copy-cancel");
    let socket = dir.join("surface");
    let listener = UnixListener::bind(&socket).unwrap();
    let (tx, mut rx) = events::channel();
    let sender = start(socket, tx.carrying());
    let mut peer = accept_status_request(&listener);
    send_bootstrap_status(&mut peer);
    assert_eq!(read_frame(&mut peer).unwrap()["op"], "list");
    peer.write_all(&encode_frame(&json!({"reply":"list","threads":[]})))
        .unwrap();
    answer_watches(&mut peer);
    let create = || {
        sender.dispatch(AgentCommand::CreateProjectCopy(CreateProjectCopy {
            project: "one".into(),
            key: "draft".into(),
            folder: None,
            start: CopyStart::Current,
            branch: None,
            exclude: Vec::new(),
            compare_with: None,
        }));
    };
    let cancel = || {
        sender.dispatch(AgentCommand::CancelProjectCopy(CancelProjectCopy {
            project: "one".into(),
            key: "draft".into(),
        }));
    };
    let mut finished = || {
        let mut ended = None;
        run_with_deadline(&mut rx, &tx, INIT_DEADLINE, |event| {
            if let AgentEvent::CopyFinished { key, made } = event {
                assert_eq!(key, "draft");
                ended = Some(made);
            }
            ended.is_some()
        });
        ended.unwrap()
    };

    let soon = Timespec::try_from(Duration::from_millis(300)).unwrap();
    let copy = json!({"id":"c-one","project":"one","key":"draft","start":"current","created_at":1,"files":1,"bytes":1,
        "exclusions":[],"source":{"path":"/work/book","identity":"a"},"working":{"path":"/copies/c-one","identity":"b"}});
    let refused = |code: &str| json!({"reply":"error","code":code,"message":code});
    let asked = |request: serde_json::Value| {
        let mut peer = catalog_peer(&listener);
        assert_eq!(read_frame(&mut peer).unwrap(), request);
        peer
    };
    let stop = json!({"op":"cancel-project-copy","project":"one","key":"draft"});
    let start = json!({"op":"create-project-copy","project":"one","key":"draft","start":"current"});
    create();
    let mut making = asked(start.clone());
    cancel();
    for answer in [refused("refused"), json!({"reply":"ok"})] {
        asked(stop.clone()).write_all(&encode_frame(&answer)).unwrap();
    }
    making.write_all(&encode_frame(&refused("cancelled"))).unwrap();
    assert_eq!(finished(), Err("cancelled".into()));

    create();
    let mut making = asked(start);
    cancel();
    let mut stopping = asked(stop);
    making
        .write_all(&encode_frame(&json!({"reply":"project-copy","copy":copy})))
        .unwrap();
    assert_eq!(finished().unwrap().id, "c-one");
    stopping.write_all(&encode_frame(&refused("refused"))).unwrap();
    assert_eq!(
        poll(&mut [PollFd::new(&listener, PollFlags::IN)], Some(&soon)).unwrap(),
        0,
        "a finished copy was cancelled again"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_codex_draft_explains_why_its_selected_auto_mode_is_no_longer_offered() {
    use crowbar_protocol::lever::{HARNESS_WITHOUT_AUTO, MODEL_WITHOUT_AUTO};
    let auto = "workspace-write+automatic";
    for (offered, reason) in [(true, MODEL_WITHOUT_AUTO), (false, HARNESS_WITHOUT_AUTO)] {
        let mut state = AgentState::new(true);
        state.set_connected_for_test(true);
        state.apply(
            AgentEvent::Instances(InstancesSnapshot {
                instances: vec![harness_instance("work", "codex", "Work")],
                ..Default::default()
            }),
            true,
        );
        state.pick_instance_model("work", "acme/small");
        let mut catalog = offer();
        catalog.instance = Some("work".into());
        catalog.modes = ["read-only", "workspace-write", auto]
            .map(|id| ModeInfo {
                id: id.into(),
                name: id.into(),
            })
            .to_vec();
        state.apply(AgentEvent::Offer(catalog.clone()), true);
        assert_eq!(state.pick_mode(auto), ModePick::Pending);
        if offered {
            catalog.models[0].auto_unavailable = true;
        } else {
            catalog.modes.pop();
        }
        state.apply(AgentEvent::Offer(catalog), true);
        assert_eq!(state.access_problem(), Some(reason));
        assert!(state.needs_access_choice(false));
        assert_eq!(state.picker_modes(), ["read-only", "workspace-write"]);
        assert_eq!(state.pick_mode(auto), ModePick::Refused);
        assert_eq!(state.pick_mode("read-only"), ModePick::Pending);
        assert!(!state.needs_access_choice(false));
    }
}

#[test]
fn a_draft_that_picked_auto_before_learning_the_harness_must_not_turn_into_full_access() {
    let mut state = AgentState::new(true);
    let mut status = sample_status(vec!["Work"]);
    status.harness_ids = vec!["work".into()];
    state.apply(
        AgentEvent::Connected {
            status,
            resumed: None,
            preserved_thread: None,
            resume_error: None,
        },
        true,
    );
    state.choose_destination(None);
    assert_eq!(state.pick_mode("auto"), ModePick::Pending);
    state.apply(
        AgentEvent::Instances(InstancesSnapshot {
            instances: vec![harness_instance("work", "opencode", "Work")],
            ..Default::default()
        }),
        true,
    );
    assert!(state.needs_access_choice(false));
    state.apply(
        AgentEvent::Offer(Offer {
            instance: Some("work".into()),
            modes: vec![ModeInfo {
                id: "full-access".into(),
                name: "Full access".into(),
            }],
            ..offer()
        }),
        true,
    );
    assert_eq!(state.pending_mode(), Some("auto"));
    assert_eq!(
        state.access_problem(),
        Some(crowbar_protocol::lever::HARNESS_WITHOUT_AUTO)
    );
    assert_eq!(state.pick_mode("auto"), ModePick::Refused);
    assert_eq!(state.pick_mode("full-access"), ModePick::Pending);
    assert_eq!(state.shown_mode().as_deref(), Some("full-access"));
}

#[test]
fn a_model_that_loses_auto_requires_a_pick_and_remembers_it_only_on_request() {
    let mut state = AgentState::new(true);
    state.set_connected_for_test(true);
    state.apply(
        AgentEvent::Instances(InstancesSnapshot {
            instances: vec![
                harness_instance("work", "claude-code", "Work"),
                harness_instance("personal", "claude-code", "Personal"),
            ],
            ..Default::default()
        }),
        true,
    );
    state.choose_destination(None);
    state.pick_instance_model("work", "acme/small");
    let mut catalog = offer();
    catalog.instance = Some("work".into());
    catalog.modes = ["ask-first", "auto", "plan"]
        .map(|id| ModeInfo {
            id: id.into(),
            name: id.into(),
        })
        .to_vec();
    state.apply(AgentEvent::Offer(catalog.clone()), true);
    assert_eq!(state.pick_mode("auto"), ModePick::Pending);
    catalog.models[0].auto_unavailable = true;
    let modes = std::mem::take(&mut catalog.modes);
    state.apply(AgentEvent::Offer(catalog.clone()), true);
    assert!(state.picker_modes().is_empty());
    assert!(state.remembered_choice("ask-first").is_none());
    catalog.modes = modes;
    state.apply(AgentEvent::Offer(catalog), true);
    assert_eq!(
        state.access_problem(),
        Some(crowbar_protocol::lever::MODEL_WITHOUT_AUTO)
    );
    assert!(state.needs_access_choice(false));
    assert_eq!(
        state.draft_problem().as_deref(),
        Some(crowbar_protocol::lever::MODEL_WITHOUT_AUTO)
    );
    assert_eq!(state.picker_modes(), ["ask-first", "plan"]);
    assert!(state.remembered_choice("auto").is_none());
    assert!(state.remembered_choice("full-access").is_none());
    assert_eq!(state.remembered_choice("plan"), Some("work"));
    assert_eq!(state.pick_mode("ask-first"), ModePick::Pending);
    assert!(!state.needs_access_choice(false));
}

#[test]
fn a_remembered_mode_only_applies_to_its_instance_and_requires_a_new_choice_if_unavailable() {
    let mut state = AgentState::new(true);
    state.set_connected_for_test(true);
    let mut snapshot = InstancesSnapshot {
        instances: vec![
            harness_instance("personal", "claude-code", "Personal"),
            harness_instance("work", "claude-code", "Work"),
        ],
        new_thread: NewThreadStart {
            mode: Some("full-access".into()),
            ..Default::default()
        },
        ..Default::default()
    };
    snapshot
        .new_thread
        .remembered_modes
        .insert("work".into(), "plan".into());
    state.apply(AgentEvent::Instances(snapshot.clone()), true);
    state.pick_instance_model("personal", "acme/small");
    assert_eq!(state.shown_mode().as_deref(), Some("full-access"));
    state.pick_instance_model("work", "acme/small");
    assert_eq!(state.shown_mode().as_deref(), Some("plan"));
    state.apply(
        AgentEvent::Offer(Offer {
            instance: Some("work".into()),
            modes: Vec::new(),
            ..offer()
        }),
        true,
    );
    assert!(state.access_problem().is_none());
    assert!(!state.picker_modes().is_empty());
    assert_eq!(state.shown_mode().as_deref(), Some("plan"));
    state.apply(
        AgentEvent::Offer(Offer {
            instance: Some("work".into()),
            modes: vec![ModeInfo {
                id: "ask-first".into(),
                name: "Ask first".into(),
            }],
            ..offer()
        }),
        true,
    );
    assert!(state.needs_access_choice(false));
    assert_eq!(state.picker_modes(), ["ask-first"]);
    assert_eq!(state.pick_mode("full-access"), ModePick::Refused);
    assert_eq!(state.pick_mode("ask-first"), ModePick::Pending);
    assert_eq!(state.shown_mode().as_deref(), Some("ask-first"));
    state.pick_instance_model("personal", "acme/small");
    snapshot.new_thread.remembered_modes.clear();
    state.apply(AgentEvent::Instances(snapshot), true);
    assert_eq!(state.shown_mode().as_deref(), Some("full-access"));
}

#[test]
fn reconnecting_does_not_share_a_remembered_full_access_choice_with_other_instances() {
    let mut state = AgentState::new(true);
    let mut status = sample_status(vec!["Work", "Personal"]);
    status.harness_ids = vec!["work".into(), "personal".into()];
    status.default_mode = Some("full-access".into());
    status
        .new_thread
        .remembered_modes
        .insert("work".into(), "full-access".into());
    state.apply(
        AgentEvent::Connected {
            status,
            resumed: None,
            preserved_thread: None,
            resume_error: None,
        },
        true,
    );
    assert_eq!(state.shown_mode().as_deref(), Some("full-access"));
    assert_eq!(
        state.pick_instance_model("personal", "acme/small"),
        SettingPick::Pending
    );
    assert_eq!(state.shown_mode(), None);
    assert_eq!(state.starting_choice(), "auto");
    state.apply(
        AgentEvent::Instances(InstancesSnapshot {
            instances: vec![
                harness_instance("work", "claude-code", "Work"),
                harness_instance("personal", "claude-code", "Personal"),
            ],
            new_thread: NewThreadStart {
                remembered_modes: [("work".into(), "full-access".into())].into(),
                ..Default::default()
            },
            ..Default::default()
        }),
        true,
    );
    assert_eq!(state.shown_mode().as_deref(), Some("auto"));
    state.pick_instance_model("work", "acme/small");
    assert_eq!(state.shown_mode().as_deref(), Some("full-access"));
}

#[test]
fn an_early_offer_uses_the_default_harness_access_only_for_that_harness() {
    for saved in [None, Some("auto")] {
        let mut state = AgentState::new(true);
        let mut status = sample_status(vec!["Work", "Personal"]);
        status.harness_ids = vec!["work".into(), "personal".into()];
        status.default_mode = Some("full-access".into());
        status.new_thread.mode = saved.map(str::to_owned);
        status.last_pick.instance = Some("work".into());
        if saved.is_none() {
            status.new_thread.remembered_modes.insert("other".into(), "plan".into());
        }
        state.apply(AgentEvent::Status(status.clone()), true);
        state.apply(AgentEvent::Disconnected, true);
        state.apply(
            AgentEvent::Connected {
                status,
                resumed: None,
                preserved_thread: None,
                resume_error: None,
            },
            true,
        );
        state.apply(
            AgentEvent::Offer(Offer {
                instance: Some("work".into()),
                modes: vec![ModeInfo {
                    id: "full-access".into(),
                    name: "Full access".into(),
                }],
                ..offer()
            }),
            true,
        );
        assert_eq!(state.shown_mode().as_deref(), Some("full-access"));
        assert_eq!(state.starting_choice(), "auto");
        assert_eq!(state.remember_instance(), None);
        state.pick_instance_model("personal", "acme/small");
        assert_eq!(state.shown_mode(), None);
        assert!(state.awaiting_instance_access());
    }
}

#[test]
fn restoring_a_kept_auto_pick_uses_the_selected_harness_spelling_or_requires_a_choice() {
    use crowbar_protocol::lever::{AccessMode, CHOOSE_ACCESS};
    for (kind, expected) in [
        ("opencode", CHOOSE_ACCESS),
        ("codex", AccessMode::AUTO_ID),
        ("antigravity", "auto"),
        ("claude-code", "auto"),
    ] {
        let mut state = AgentState::new(true);
        state.choose_destination(None);
        let kept = if kind == "codex" { "auto" } else { AccessMode::AUTO_ID };
        state.restore_new_thread_pick(Some("other"), true, None, Some(kept.into()), None, Default::default());
        state.apply(
            AgentEvent::Instances(InstancesSnapshot {
                instances: vec![harness_instance("work", kind, "Work")],
                new_thread: NewThreadStart {
                    mode: Some("full-access".into()),
                    ..Default::default()
                },
                ..Default::default()
            }),
            true,
        );
        if kind == "opencode" {
            assert_eq!(state.setup_modes(), "Choose access for Work before starting a thread.");
            assert!(state.needs_access_choice(false));
        }
        let mode = if kind == "opencode" { "full-access" } else { expected };
        state.apply(
            AgentEvent::Offer(Offer {
                instance: Some("work".into()),
                modes: vec![ModeInfo {
                    id: mode.into(),
                    name: mode.into(),
                }],
                ..offer()
            }),
            true,
        );
        assert_eq!(state.shown_mode().as_deref(), Some(expected), "{kind}");
        assert_eq!(state.draft_problem().is_some(), kind == "opencode", "{kind}");
        if kind != "opencode" {
            assert_eq!(state.draft_picks().mode.as_deref(), Some(expected), "{kind}");
        }
    }
}

#[test]
fn an_early_offer_uses_the_codex_access_lever_resolved_for_the_saved_choice() {
    for (saved, effective) in [
        ("ask-first", "read-only"),
        ("auto", crowbar_protocol::lever::AccessMode::AUTO_ID),
        ("full-access", "unrestricted"),
    ] {
        let mut state = AgentState::new(true);
        let mut status = sample_status(vec!["Work", "Personal"]);
        status.harness_ids = vec!["work".into(), "personal".into()];
        status.default_mode = Some(effective.into());
        status.new_thread.mode = Some(saved.into());
        state.apply(
            AgentEvent::Connected {
                status,
                resumed: None,
                preserved_thread: None,
                resume_error: None,
            },
            true,
        );
        state.apply(
            AgentEvent::Offer(Offer {
                instance: Some("work".into()),
                modes: vec![ModeInfo {
                    id: effective.into(),
                    name: effective.into(),
                }],
                ..offer()
            }),
            true,
        );
        assert_eq!(state.shown_mode().as_deref(), Some(effective));
        assert_eq!(state.starting_choice(), saved);
        assert!(!state.awaiting_instance_access());
        state.pick_instance_model("personal", "acme/small");
        assert!(state.awaiting_instance_access());
        assert_eq!(state.shown_mode(), None);
    }
}

#[test]
fn native_subagent_controls_match_concurrent_replies_to_their_run_and_leave_the_thread_socket_free() {
    use serde_json::json;
    let mut lever = viewed_image::connected_lever("sub-controls");
    let target = |id: &str, run| SubagentTarget {
        thread: "parent".into(),
        id: id.into(),
        run,
    };
    lever.sender.dispatch(AgentCommand::ControlSubagent {
        target: target("blue", 2),
        text: Some("Check the map.".into()),
    });
    let mut message = lever.accept();
    assert_eq!(
        read_frame(&mut message).unwrap(),
        json!({"op":"steer-subagent","thread":"parent","subagent":"blue","run":2,"text":"Check the map."})
    );
    lever.sender.dispatch(AgentCommand::ControlSubagent {
        target: target("red", 3),
        text: None,
    });
    let mut stop = lever.accept();
    assert_eq!(
        read_frame(&mut stop).unwrap(),
        json!({"op":"stop-subagent","thread":"parent","subagent":"red","run":3})
    );
    lever.sender.stop_turn("parent".into(), Some(7));
    assert_eq!(
        read_frame(&mut lever.main).unwrap(),
        json!({"op":"stop","thread":"parent","turn":7})
    );
    for (stream, reply, expected) in [
        (&mut stop, json!({"reply":"ok"}), (target("red", 3), false, None)),
        (
            &mut message,
            json!({"reply":"error","code":"refused","message":"Already finished."}),
            (target("blue", 2), true, Some("Already finished.".to_string())),
        ),
    ] {
        stream.write_all(&encode_frame(&reply)).unwrap();
        run_with_deadline(&mut lever.rx, &lever.tx, INIT_DEADLINE, |event| match event {
            AgentEvent::SubagentControlled { target, message, error } => {
                assert_eq!((target, message, error), expected);
                true
            }
            AgentEvent::Error { .. } => panic!("a subagent answer became a parent error"),
            _ => false,
        });
    }
    std::fs::remove_dir_all(&lever.dir).unwrap();
}

proptest::proptest! {
    #[test]
    fn native_subagent_rows_keep_each_reader_with_its_workflow(
        starts in proptest::collection::vec(0usize..3, 1..18),
        ordered: bool,
        positioned: bool,
    ) {
        let row = |id: String, parent: Option<String>, index: usize| serde_json::json!({
            "subagent":id,"title":"Check one volume","state":"working","parent":parent,
            "order":ordered.then_some(index + 1),"at":positioned.then_some(index.min(4))
        });
        let mut rows: Vec<_> = (0..3).map(|i|row(format!("group-{i}"),None,i)).collect();
        for (i, group) in starts.iter().enumerate() {
            rows.push(row(format!("reader-{i}"), Some(format!("group-{group}")),i+3));
        }
        let turn = parse_turn(&serde_json::json!({
            "turn":1,"message":"Check the books.","answer":"Done.","state":"working","subagents":rows
        })).unwrap();
        let shown:Vec<_> = turn.timeline_settled(None,None).into_iter().filter_map(|item|match item{
            TimelineItem::Subagent(sub)=>Some(sub.id.clone()),
            _=>None,
        }).collect();
        let mut expected = Vec::new();
        for group in 0..3 {
            expected.push(format!("group-{group}"));
            for (i,g) in starts.iter().enumerate(){
                if *g==group {
                    expected.push(format!("reader-{i}"));
                }
            }
        }
        proptest::prop_assert_eq!(shown,expected);
    }
}
