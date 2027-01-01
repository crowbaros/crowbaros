// SPDX-License-Identifier: MIT
use super::*;
use crate::agent::AgentViewSnapshot;
use crate::agent::types::{
    Act, ActState, ControlBounds, ListSnapshot, Note, Queued, QueuedState, Request, RequestState, ShareRequest, Steer,
    SubagentState,
};
use serde::de::DeserializeOwned;
use serde_json::json;
use std::collections::BTreeMap;

fn wire<T: DeserializeOwned>(value: serde_json::Value) -> T {
    serde_json::from_value(value).unwrap()
}

fn text(value: &str) -> Option<String> {
    Some(value.to_string())
}

fn share() -> serde_json::Value {
    json!({
        "kind": "window",
        "target": "0x2",
        "title": "work",
        "app_id": "foot",
        "width": 800,
        "height": 600,
        "scale": 120,
        "mime": "image/png",
        "bytes": 4096,
        "truncated": true,
        "timestamp": 1700000000
    })
}

fn act(id: &str, state: ActState) -> Act {
    Act {
        generated_image: None,
        viewed_images: Vec::new(),
        id: id.into(),
        kind: "execute".into(),
        title: format!("run {id}"),
        state,
        detail: text("ls -la"),
        at: Some(7),
        seq: None,
        cut_bytes: None,
    }
}

fn bare_act() -> Act {
    Act {
        generated_image: None,
        viewed_images: Vec::new(),
        id: "a-bare".into(),
        kind: "other".into(),
        title: "Act".into(),
        state: ActState::Pending,
        detail: None,
        at: None,
        seq: None,
        cut_bytes: None,
    }
}

fn request(id: &str, state: RequestState) -> Request {
    Request {
        secret: None,
        choice: None,
        note: None,
        id: id.into(),
        act: text("a-1"),
        subagent: text("s-1"),
        kind: "question".into(),
        title: "Which one?".into(),
        detail: "Pick a colour.".into(),
        path: text("/tmp/project/file.rs"),
        answers: wire(json!([{ "answer": "once", "name": "Allow once" }, { "answer": "no", "name": "" }])),
        questions: wire(json!([{
            "id": "q-1",
            "header": "Colour",
            "prompt": "Which colour?",
            "multi_select": true,
            "options": [{ "id": "o-1", "label": "Red", "description": "Warm", "preview": "#f00" }]
        }])),
        state,
        answer: text("once"),
        sending: text("no"),
    }
}

fn bare_request() -> Request {
    Request {
        id: "r-bare".into(),
        act: None,
        subagent: None,
        kind: "other".into(),
        title: String::new(),
        detail: String::new(),
        path: None,
        answers: Vec::new(),
        secret: None,
        choice: None,
        note: None,
        questions: Vec::new(),
        state: RequestState::Waiting,
        answer: None,
        sending: None,
    }
}

fn share_request(id: &str, state: RequestState) -> ShareRequest {
    ShareRequest {
        id: id.into(),
        kind: "use_window".into(),
        target: text("0x2"),
        label: text("foot — work"),
        hears: None,
        desktop_sound: false,
        state,
        answer: text("thread"),
        sending: text("once"),
        error: text("The window closed."),
    }
}

fn bare_share_request() -> ShareRequest {
    ShareRequest {
        id: "sr-bare".into(),
        kind: "clipboard".into(),
        target: None,
        label: None,
        hears: None,
        desktop_sound: false,
        state: RequestState::Waiting,
        answer: None,
        sending: None,
        error: None,
    }
}

fn subagent(id: &str, state: SubagentState) -> Subagent {
    Subagent {
        parent: None,
        controls: None,
        id: id.into(),
        title: format!("Explore {id}"),
        state,
        started: Some(1_700_000_010),
        ended: Some(1_700_000_020),
        at: None,
        seq: None,
        videos: Vec::new(),
        messages: wire(json!([{ "role": "prompt", "text": "Look." }, { "role": "assistant", "text": "Found." }])),
        acts: vec![act("a-sub", ActState::Done), bare_act()],
    }
}

fn bare_subagent() -> Subagent {
    Subagent {
        parent: None,
        controls: None,
        id: "s-bare".into(),
        title: "Subagent".into(),
        state: SubagentState::Done,
        started: None,
        ended: None,
        at: None,
        seq: None,
        videos: Vec::new(),
        messages: Vec::new(),
        acts: Vec::new(),
    }
}

fn full_turn() -> Turn {
    Turn {
        tasks: Vec::new(),
        turn: 1,
        message: "Tidy the project.".into(),
        sender: None,
        shares: vec![
            wire(share()),
            wire(json!({ "kind": "clipboard", "mime": "empty", "bytes": 0, "timestamp": 0 })),
        ],
        images: Vec::new(),
        documents: Vec::new(),
        delegate: None,
        acts: vec![
            act("a-1", ActState::Pending),
            act("a-2", ActState::Working),
            act("a-3", ActState::Done),
            act("a-4", ActState::Failed),
            bare_act(),
        ],
        thoughts: Vec::new(),
        compactions: Vec::new(),
        notes: vec![Note {
            id: "n-1".into(),
            text: "A note.".into(),
            told: None,
            progress: false,
        }],
        requests: vec![
            request("r-1", RequestState::Waiting),
            request("r-2", RequestState::Answered),
            request("r-3", RequestState::Withdrawn),
            bare_request(),
        ],
        share_requests: vec![
            share_request("sr-1", RequestState::Waiting),
            share_request("sr-2", RequestState::Answered),
            share_request("sr-3", RequestState::Withdrawn),
            bare_share_request(),
        ],
        subagents: vec![
            subagent("s-1", SubagentState::Working),
            subagent("s-2", SubagentState::Done),
            subagent("s-3", SubagentState::Stopped),
            subagent("s-4", SubagentState::Interrupted),
            subagent("s-5", SubagentState::Failed("The subagent failed.".into())),
            bare_subagent(),
        ],
        mode: text("ask-first"),
        answer: "Done so far.".into(),
        state: TurnState::Failed("The Model could not answer right now.".into()),
        started: Some(1_700_000_000),
        ended: Some(1_700_000_030),
        from_harness: true,
        from_wait: true,
        from_task: false,
        assignment: false,
        changes: None,
        cut_message: None,
        cut_answer: None,
        failure: None,
        retry: None,
        videos: Vec::new(),
        steered: vec![
            Steer {
                text: "Also the tests.".into(),
                sender: None,
                at: 4,
                seq: None,
                created_at: None,
                shares: vec![wire(share())],
                images: Vec::new(),
                documents: Vec::new(),
            },
            Steer {
                text: "And the docs.".into(),
                sender: None,
                at: 0,
                seq: None,
                created_at: None,
                shares: Vec::new(),
                images: Vec::new(),
                documents: Vec::new(),
            },
        ],
        queued: vec![
            Queued {
                id: "q-1".into(),
                text: "Then the changelog.".into(),
                sender: None,
                state: QueuedState::Queued,
                images: Vec::new(),
                documents: Vec::new(),
                delegate: None,
            },
            Queued {
                id: "q-2".into(),
                text: "Dropped.".into(),
                sender: None,
                state: QueuedState::Dropped,
                images: Vec::new(),
                documents: Vec::new(),
                delegate: None,
            },
            Queued {
                id: "q-3".into(),
                text: "Sent.".into(),
                sender: None,
                state: QueuedState::Sent,
                images: Vec::new(),
                documents: Vec::new(),
                delegate: None,
            },
            Queued {
                id: "q-4".into(),
                text: "Removed.".into(),
                sender: None,
                state: QueuedState::Removed,
                images: Vec::new(),
                documents: Vec::new(),
                delegate: None,
            },
            Queued {
                id: "q-5".into(),
                text: "A later word.".into(),
                sender: None,
                state: QueuedState::from("held"),
                images: Vec::new(),
                documents: Vec::new(),
                delegate: None,
            },
        ],
    }
}

fn bare_turn(turn: u64, state: TurnState) -> Turn {
    Turn {
        tasks: Vec::new(),
        turn,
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
        state,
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
    }
}

fn full_state() -> AgentState {
    AgentState {
        list_view: true,
        loading: true,
        threads: wire(json!([{
            "archived": true,
            "thread": "t-1",
            "title": "Tidy",
            "cwd": "/tmp/project",
            "instance": "opencode",
            "harness_name": "OpenCode",
            "model": "m-1",
            "effort": "high",
            "started": 1,
            "updated": 2,
            "turns": 3,
            "state": "working",
            "working": true,
            "waiting": true,
            "subagents": 4,
            "mode": "ask-first",
            "unread": true,
            "titling": true
        }, { "thread": "t-2" }])),
        list_received: 1,
        configured: true,
        connected: true,
        lever_version: text("0.4.2"),
        harness_started: true,
        harnesses: vec!["OpenCode".into(), "Claude Code".into()],
        thread_instance: super::ThreadInstanceState {
            access_source: None,
            current_turn: None,
            needs_history: false,
            side: None,
            side_draft: None,
            suggestion: None,
            awaiting_history: false,
            parent: None,
            earlier_tasks: Vec::new(),
            reached_start: false,
            target: text("opencode"),
            session: text("opencode"),
            pending_move: None,
            moves: Vec::new(),
            switches: wire(json!({ "fast": true })),
        },
        thread_harness_name: text("OpenCode"),
        new_thread: super::NewThreadChoices {
            settings: wire(json!({ "instance": "opencode", "model": "m-1", "effort": "high", "mode": "ask-first" })),
            project: None,
            offline_instance: None,
            checked_hidden: None,
            switches: Default::default(),
        },
        server_last_pick: wire(json!({ "instance": "opencode", "model": "m-2", "effort": "low" })),
        enabled_instance_ids: vec!["opencode".into()],
        instances: super::InstanceCatalog {
            sign_in: Default::default(),
            items: wire(json!([{
                "id": "opencode",
                "kind": "opencode",
                "name": "OpenCode",
                "program": "/usr/local/bin/opencode",
                "builtin": true,
                "installed": true,
                "state": "signed-in"
            }])),
            known: true,
            delegate_targets: Default::default(),
        },
        instance_offers: BTreeMap::from([("opencode".to_string(), wire(json!({ "instance": "opencode" })))]),
        model_names: BTreeMap::from([("m-1".to_string(), "Model One".to_string())]),
        default_instance: text("opencode"),
        pending_instance: text("claude-code"),
        offer_instance: text("opencode"),
        settings_error: text("lever.json could not be read."),
        free_hosted_models: true,
        models_chosen: true,
        no_harness: true,
        sending: Outgoing {
            sent: 1,
            opening: Vec::new(),
            unanswered: vec![super::UnansweredSend {
                key: "not exposed".into(),
                scheduling: None,
                thread: None,
                message: "not exposed".into(),
            }],
            answered: None,
        },
        model: text("m-1"),
        missing_model: text("m-gone"),
        thread: text("t-1"),
        title: text("Tidy"),
        cwd: super::WorkingFolder {
            path: text("/tmp/project"),
            ..Default::default()
        },
        active_turn: Some(1),
        turns: vec![
            full_turn(),
            bare_turn(2, TurnState::Working),
            bare_turn(3, TurnState::Done),
            bare_turn(4, TurnState::Stopped),
            bare_turn(5, TurnState::Interrupted),
        ],
        error: text("Could not reach the Model right now."),
        mark: Mark::Waiting,
        mode: text("ask-first"),
        pending_mode: text("full-access"),
        default_mode: text("ask-first"),
        modes: wire(json!([{ "id": "ask-first", "name": "Ask first" }, { "id": "full-access" }])),
        modes_loading: true,
        modes_error: Some(CatalogError {
            message: "The modes could not be read.".into(),
            project: true,
        }),
        effort: text("high"),
        pending_model: text("m-2"),
        pending_effort: text("low"),
        last_model: text("m-0"),
        last_effort: text("medium"),
        models: wire(json!([{
            "id": "m-1",
            "name": "Model One",
            "provider": "p-1",
            "provider_name": "Provider One",
            "starred": true,
            "added": true
        }, { "id": "m-2" }])),
        default_model: text("m-1"),
        offer_known: true,
        offer_unsupported: true,
        steering: true,
        sign_in_launched: true,
        catalog_epoch: 9,
        efforts: BTreeMap::from([
            (
                (None, "m-1".to_string()),
                wire(json!([{ "id": "high", "name": "High" }, { "id": "low" }])),
            ),
            ((None, "m-2".to_string()), Vec::new()),
        ]),
        commands: wire(json!([{ "name": "review", "description": "Review the change.", "hint": "[path]" }])),
        thread_commands: Some(super::ThreadCommands {
            commands: wire(json!([{ "name": "compact" }])),
            fallback: false,
        }),
        working_threads: vec!["t-1".into()],
        waiting_threads: vec!["t-2".into()],
        waits: WaitList {
            refusal: Some(("w-1".into(), "not exposed".into())),
            items: wire(json!([{
                "wait": "w-1",
                "thread": "t-1",
                "on": "time",
                "what": "every morning",
                "note": "Check the backup log.",
                "repeat": true,
                "held": "stop",
                "next": 1700003600,
                "set": 1700000000,
                "turns": 2,
                "came": true
            }, { "wait": "w-2", "thread": "t-2", "on": "window_opened", "what": "a window of foot" }])),
        },
        ask_threads: vec!["t-3".into()],
        yolo_mode: super::YoloMode::Until(1_765_310_400),
        root_allowances: vec!["t-1".into()],
        active_allowances: vec![
            ShareAllowance {
                thread: "t-1".into(),
                kind: "use_window".into(),
                target: text("0x2"),
                turn_only: true,
            },
            ShareAllowance {
                thread: "t-2".into(),
                kind: "clipboard".into(),
                target: None,
                turn_only: false,
            },
        ],
        active_uses: vec![ActiveWindowUse {
            thread: "t-1".into(),
            window: "0x2".into(),
        }],
        active_streams: vec![ActiveCaptureStream {
            thread: "t-1".into(),
            kind: "display".into(),
            target: "DP-1".into(),
        }],
        hands_stopped: true,
        take_highlight: true,
        watching: true,
        thread_mark: Mark::Done,
        working_before_disconnect: text("t-1"),
    }
}

fn full_view() -> AgentViewSnapshot {
    let bounds = |id: &str| ControlBounds {
        id: id.into(),
        x: 12.5,
        y: 8.0,
        w: 24.25,
        h: 24.0,
    };
    AgentViewSnapshot {
        drawer_up: true,
        drawer_output: text("DP-1"),
        popped_out: true,
        mark_overlay: true,
        mark_overlay_output: text("DP-2"),
        mark_stop: Some(bounds("mark-stop")),
        mark_yolo: Some(bounds("mark-yolo")),
        list: Some(ListSnapshot {
            kind: "models".into(),
            items: vec!["m-1".into(), "m-2".into()],
            highlighted: text("m-1"),
            provider: text("p-1"),
            note: text("No Models yet."),
        }),
        draft: "A draft.".into(),
        controls: vec![bounds("send"), bounds("stop")],
        behind: None,
        projects: Vec::new(),
        inspected_project: None,
        state: full_state(),
    }
}

#[test]
fn a_helper_keeps_one_place_with_its_messages_and_requests_when_the_sender_is_identified() {
    for (from, to) in [(1, 2), (2, 1)] {
        let mut state = full_state();
        state.thread = Some("main".into());
        let mut old = full_turn();
        old.turn = from;
        state.turns = vec![old, bare_turn(to, TurnState::Done)];
        let mut row = bare_subagent();
        row.id = "s-1".into();
        row.state = SubagentState::Working;
        row.at = Some(3);
        let update = || crate::agent::AgentEvent::Subagent {
            thread: "main".into(),
            turn: to,
            subagent: row.clone(),
        };
        state.apply(update(), true);
        state.apply(update(), true);
        assert!(state.turns[0].subagents.iter().all(|s| s.id != "s-1"));
        assert_eq!(state.turns[0].requests.len(), 1);
        assert_eq!(state.turns[1].requests.len(), 3);
        let [helper] = &state.turns[1].subagents[..] else {
            panic!("expected a single helper")
        };
        assert_eq!(helper.id, "s-1");
        assert_eq!(helper.messages.len(), 2);
        assert_eq!(helper.acts.len(), 2);
        assert_eq!(helper.at, Some(3));
    }
}

#[test]
fn the_control_sockets_agent_snapshot_is_written_byte_for_byte_as_it_was() {
    let mut written = Vec::new();
    serde_json::to_writer(&mut written, &full_view()).unwrap();
    assert_eq!(String::from_utf8(written).unwrap(), FULL_VIEW);
}

#[test]
fn a_snapshot_with_nothing_in_it_is_written_byte_for_byte_as_it_was() {
    assert_eq!(
        serde_json::to_string(&AgentViewSnapshot::default()).unwrap(),
        EMPTY_VIEW
    );
}

const FULL_VIEW: &str = concat!(
    r##"{"drawer_up":true,"drawer_output":"DP-1","popped_out":true,"mark_overlay":true,"##,
    r##""mark_overlay_output":"DP-2","mark_stop":{"id":"mark-stop","x":12.5,"y":8.0,"##,
    r##""w":24.25,"h":24.0},"mark_yolo":{"id":"mark-yolo","x":12.5,"y":8.0,"w":24.25,"##,
    r##""h":24.0},"list":{"kind":"models","items":["m-1","m-2"],"highlighted":"m-1","##,
    r##""provider":"p-1","note":"No Models yet."},"draft":"A draft.","controls":[{"id":"send","##,
    r##""x":12.5,"y":8.0,"w":24.25,"h":24.0},{"id":"stop","x":12.5,"y":8.0,"w":24.25,"##,
    r##""h":24.0}],"state":{"list_view":true,"loading":true,"threads":[{"archived":true,"##,
    r##""thread":"t-1","title":"Tidy","cwd":"/tmp/project","instance":"opencode","##,
    r##""harness_name":"OpenCode","model":"m-1","effort":"high","started":1,"updated":2,"##,
    r##""turns":3,"state":"working","working":true,"waiting":true,"subagents":4,"##,
    r##""mode":"ask-first","unread":true,"titling":true},{"archived":false,"thread":"t-2","##,
    r##""title":"","cwd":"","started":0,"updated":0,"turns":0,"state":"idle","working":false,"##,
    r##""waiting":false,"subagents":0}],"configured":true,"connected":true,"lever_version":"0.4.2","##,
    r##""harness_started":true,"harnesses":["OpenCode","Claude Code"],"thread_instance":"opencode","##,
    r##""session_instance":"opencode","switches":{"fast":true},"thread_harness_name":"OpenCode","new_thread":{"instance":"opencode","model":"m-1","##,
    r##""effort":"high","mode":"ask-first"},"settings_error":"lever.json could not be read.","##,
    r##""free_hosted_models":true,"models_chosen":true,"no_harness":true,"sending":true,"##,
    r##""model":"m-1","missing_model":"m-gone","thread":"t-1","title":"Tidy","cwd":"/tmp/project","##,
    r##""active_turn":1,"turns":[{"turn":1,"message":"Tidy the project.","##,
    r##""shares":[{"kind":"window","target":"0x2","title":"work","app_id":"foot","##,
    r##""width":800,"height":600,"scale":120,"mime":"image/png","bytes":4096,"truncated":true,"##,
    r##""timestamp":1700000000},{"kind":"clipboard","mime":"empty","bytes":0,"timestamp":0}],"##,
    r##""acts":[{"id":"a-1","kind":"execute","title":"run a-1","state":"pending","##,
    r##""detail":"ls -la","at":7},{"id":"a-2","kind":"execute","title":"run a-2","##,
    r##""state":"working","detail":"ls -la","at":7},{"id":"a-3","kind":"execute","##,
    r##""title":"run a-3","state":"done","detail":"ls -la","at":7},{"id":"a-4","kind":"execute","##,
    r##""title":"run a-4","state":"failed","detail":"ls -la","at":7},{"id":"a-bare","##,
    r##""kind":"other","title":"Act","state":"pending"}],"notes":[{"id":"n-1","text":"A note."}],"##,
    r##""requests":[{"request":"r-1","act":"a-1","subagent":"s-1","kind":"question","##,
    r##""title":"Which one?","detail":"Pick a colour.","path":"/tmp/project/file.rs","##,
    r##""answers":[{"answer":"once","name":"Allow once"},{"answer":"no","name":""}],"##,
    r##""questions":[{"id":"q-1","header":"Colour","prompt":"Which colour?","multi_select":true,"##,
    r##""options":[{"id":"o-1","label":"Red","description":"Warm","preview":"#f00"}]}],"##,
    r##""state":"waiting","answer":"once","sending":"no"},{"request":"r-2","act":"a-1","##,
    r##""subagent":"s-1","kind":"question","title":"Which one?","detail":"Pick a colour.","##,
    r##""path":"/tmp/project/file.rs","answers":[{"answer":"once","name":"Allow once"},"##,
    r##"{"answer":"no","name":""}],"questions":[{"id":"q-1","header":"Colour","prompt":"Which colour?","##,
    r##""multi_select":true,"options":[{"id":"o-1","label":"Red","description":"Warm","##,
    r##""preview":"#f00"}]}],"state":"answered","answer":"once","sending":"no"},"##,
    r##"{"request":"r-3","act":"a-1","subagent":"s-1","kind":"question","title":"Which one?","##,
    r##""detail":"Pick a colour.","path":"/tmp/project/file.rs","answers":[{"answer":"once","##,
    r##""name":"Allow once"},{"answer":"no","name":""}],"questions":[{"id":"q-1","##,
    r##""header":"Colour","prompt":"Which colour?","multi_select":true,"options":[{"id":"o-1","##,
    r##""label":"Red","description":"Warm","preview":"#f00"}]}],"state":"withdrawn","##,
    r##""answer":"once","sending":"no"},{"request":"r-bare","kind":"other","title":"","##,
    r##""detail":"","answers":[],"state":"waiting"}],"share_requests":[{"request":"sr-1","##,
    r##""kind":"use_window","target":"0x2","label":"foot — work","state":"waiting","##,
    r##""answer":"thread","sending":"once","error":"The window closed."},{"request":"sr-2","##,
    r##""kind":"use_window","target":"0x2","label":"foot — work","state":"answered","##,
    r##""answer":"thread","sending":"once","error":"The window closed."},{"request":"sr-3","##,
    r##""kind":"use_window","target":"0x2","label":"foot — work","state":"withdrawn","##,
    r##""answer":"thread","sending":"once","error":"The window closed."},{"request":"sr-bare","##,
    r##""kind":"clipboard","state":"waiting"}],"subagents":[{"subagent":"s-1","title":"Explore s-1","##,
    r##""state":{"kind":"working"},"started":1700000010,"ended":1700000020,"messages":[{"role":"prompt","##,
    r##""text":"Look."},{"role":"assistant","text":"Found."}],"acts":[{"id":"a-sub","##,
    r##""kind":"execute","title":"run a-sub","state":"done","detail":"ls -la","at":7},"##,
    r##"{"id":"a-bare","kind":"other","title":"Act","state":"pending"}]},{"subagent":"s-2","##,
    r##""title":"Explore s-2","state":{"kind":"done"},"started":1700000010,"ended":1700000020,"##,
    r##""messages":[{"role":"prompt","text":"Look."},{"role":"assistant","text":"Found."}],"##,
    r##""acts":[{"id":"a-sub","kind":"execute","title":"run a-sub","state":"done","##,
    r##""detail":"ls -la","at":7},{"id":"a-bare","kind":"other","title":"Act","state":"pending"}]},"##,
    r##"{"subagent":"s-3","title":"Explore s-3","state":{"kind":"stopped"},"started":1700000010,"##,
    r##""ended":1700000020,"messages":[{"role":"prompt","text":"Look."},{"role":"assistant","##,
    r##""text":"Found."}],"acts":[{"id":"a-sub","kind":"execute","title":"run a-sub","##,
    r##""state":"done","detail":"ls -la","at":7},{"id":"a-bare","kind":"other","title":"Act","##,
    r##""state":"pending"}]},{"subagent":"s-4","title":"Explore s-4","state":{"kind":"interrupted"},"##,
    r##""started":1700000010,"ended":1700000020,"messages":[{"role":"prompt","text":"Look."},"##,
    r##"{"role":"assistant","text":"Found."}],"acts":[{"id":"a-sub","kind":"execute","##,
    r##""title":"run a-sub","state":"done","detail":"ls -la","at":7},{"id":"a-bare","##,
    r##""kind":"other","title":"Act","state":"pending"}]},{"subagent":"s-5","title":"Explore s-5","##,
    r##""state":{"kind":"failed","message":"The subagent failed."},"started":1700000010,"##,
    r##""ended":1700000020,"messages":[{"role":"prompt","text":"Look."},{"role":"assistant","##,
    r##""text":"Found."}],"acts":[{"id":"a-sub","kind":"execute","title":"run a-sub","##,
    r##""state":"done","detail":"ls -la","at":7},{"id":"a-bare","kind":"other","title":"Act","##,
    r##""state":"pending"}]},{"subagent":"s-bare","title":"Subagent","state":{"kind":"done"},"##,
    r##""messages":[],"acts":[]}],"mode":"ask-first","answer":"Done so far.","state":{"kind":"failed","##,
    r##""message":"The Model could not answer right now."},"started":1700000000,"##,
    r##""ended":1700000030,"from_harness":true,"from_wait":true,"steered":[{"text":"Also the tests.","##,
    r##""at":4,"shares":[{"kind":"window","target":"0x2","title":"work","##,
    r##""app_id":"foot","width":800,"height":600,"scale":120,"mime":"image/png","##,
    r##""bytes":4096,"truncated":true,"timestamp":1700000000}]},{"text":"And the docs.","##,
    r##""at":0}],"queued":[{"id":"q-1","text":"Then the changelog.","state":"queued"},"##,
    r##"{"id":"q-2","text":"Dropped.","state":"dropped"},{"id":"q-3","text":"Sent.","##,
    r##""state":"sent"},{"id":"q-4","text":"Removed.","state":"removed"},{"id":"q-5","##,
    r##""text":"A later word.","state":"held"}]},{"turn":2,"message":"","acts":[],"##,
    r##""notes":[],"requests":[],"subagents":[],"answer":"","state":{"kind":"working"}},"##,
    r##"{"turn":3,"message":"","acts":[],"notes":[],"requests":[],"subagents":[],"##,
    r##""answer":"","state":{"kind":"done"}},{"turn":4,"message":"","acts":[],"notes":[],"##,
    r##""requests":[],"subagents":[],"answer":"","state":{"kind":"stopped"}},{"turn":5,"##,
    r##""message":"","acts":[],"notes":[],"requests":[],"subagents":[],"answer":"","##,
    r##""state":{"kind":"interrupted"}}],"error":"Could not reach the Model right now.","##,
    r##""mark":"waiting","mode":"ask-first","pending_mode":"full-access","default_mode":"ask-first","##,
    r##""modes":[{"id":"ask-first","name":"Ask first"},{"id":"full-access","name":""}],"##,
    r##""modes_loading":true,"modes_error":"The modes could not be read.","effort":"high","##,
    r##""pending_model":"m-2","pending_effort":"low","last_model":"m-0","last_effort":"medium","##,
    r##""models":[{"id":"m-1","name":"Model One","provider":"p-1","provider_name":"Provider One","##,
    r##""starred":true,"added":true},{"id":"m-2","name":""}],"default_model":"m-1","##,
    r##""offer_known":true,"steering":true,"efforts":{"m-1":[{"id":"high","name":"High"},"##,
    r##"{"id":"low","name":""}],"m-2":[]},"commands":[{"name":"review","description":"Review the change.","##,
    r##""hint":"[path]"}],"thread_commands":[{"name":"compact","description":""}],"##,
    r##""working_threads":["t-1"],"waiting_threads":["t-2"],"waits":[{"wait":"w-1","##,
    r##""thread":"t-1","on":"time","what":"every morning","note":"Check the backup log.","repeat":true,"held":"stop","##,
    r##""next":1700003600,"set":1700000000,"turns":2,"came":true},{"wait":"w-2","##,
    r##""thread":"t-2","on":"window_opened","what":"a window of foot","repeat":false,"##,
    r##""set":0,"turns":0}],"ask_threads":["t-3"],"yolo_mode":{"until":1765310400},"##,
    r##""root_allowances":["t-1"],"##,
    r##""active_allowances":[{"thread":"t-1","kind":"use_window","target":"0x2","##,
    r##""turn_only":true},{"thread":"t-2","kind":"clipboard"}],"active_uses":[{"thread":"t-1","##,
    r##""window":"0x2"}],"active_streams":[{"thread":"t-1","kind":"display","target":"DP-1"}],"##,
    r##""hands_stopped":true}}"##,
);

const EMPTY_VIEW: &str = concat!(
    r##"{"drawer_up":false,"drawer_output":null,"popped_out":false,"mark_overlay":false,"##,
    r##""mark_overlay_output":null,"list":null,"draft":"","controls":[],"state":{"list_view":false,"##,
    r##""loading":false,"threads":[],"configured":false,"connected":false,"lever_version":null,"##,
    r##""harness_started":false,"harnesses":[],"new_thread":{},"free_hosted_models":false,"##,
    r##""models_chosen":false,"no_harness":false,"sending":false,"model":null,"missing_model":null,"##,
    r##""thread":null,"title":null,"turns":[],"error":null,"mark":"idle","mode":null,"##,
    r##""pending_mode":null,"default_mode":null,"modes":[],"modes_loading":false,"##,
    r##""modes_error":null,"effort":null,"pending_model":null,"pending_effort":null,"##,
    r##""last_model":null,"last_effort":null,"models":[],"default_model":null,"offer_known":false,"##,
    r##""steering":false,"efforts":{},"commands":[],"thread_commands":null,"working_threads":[],"##,
    r##""waiting_threads":[],"hands_stopped":false}}"##,
);
