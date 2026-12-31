// SPDX-License-Identifier: MIT

use super::desktop::person_socket_path_from;
use super::harness::expand_tilde_from;
use super::*;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

#[test]
fn the_copy_review_counts_commands_and_other_tools() {
    assert_eq!(integration_effects(0), None);
    assert_eq!(
        integration_effects(1).as_deref(),
        Some("The source threads also used 1 command or tool. Effects outside these files stay.")
    );
    for count in [2, u32::MAX] {
        assert_eq!(
            integration_effects(count),
            Some(format!(
                "The source threads also used {count} commands or other tools. Effects outside these files stay."
            ))
        );
    }
}

#[test]
fn usage_limit_moves_require_a_signed_in_destination_and_preserve_access() {
    let mut status: HarnessInstanceStatus = serde_json::from_value(json!({
        "id":"target","kind":"claude-code","name":"Target","program":"example","enabled":true,"state":"signed-in"
    }))
    .unwrap();
    for state in [
        InstanceState::Off,
        InstanceState::NotInstalled,
        InstanceState::NotSignedIn,
        InstanceState::Ready,
        InstanceState::Locked,
        InstanceState::UnsupportedVersion,
        InstanceState::SignedIn,
    ] {
        for mask in 0..8 {
            status.state = state;
            status.config.enabled = mask & 1 != 0;
            status.installed = mask & 2 != 0;
            status.keyring_locked = mask & 4 == 0;
            for kind in HarnessKind::ALL {
                status.config.kind = kind;
                for mode in [
                    "ask-first",
                    "plan",
                    "auto",
                    "accept-edits",
                    "full-access",
                    "read-only",
                    "read-only+never",
                    "workspace-write",
                    "workspace-write+automatic",
                    "unrestricted",
                    "unknown",
                ] {
                    let target = status.retry_mode(mode);
                    if let Some(access) = target {
                        assert_eq!((state, mask), (InstanceState::SignedIn, 7));
                        assert!(is_known_mode(access) && kind.permits_mode(access));
                        assert_eq!(kind.configured_access(), AccessMode::parse(access).is_some());
                        assert!(
                            same_access(access, mode) || is_auto_mode(access) && is_auto_mode(mode),
                            "{kind:?} {mode} {access}"
                        );
                    }
                    if is_auto_mode(mode) {
                        let ready = state == InstanceState::SignedIn && mask == 7 && kind != HarnessKind::OpenCode;
                        assert_eq!(target.is_some(), ready, "{kind:?} {state:?} {mode}");
                    }
                }
            }
        }
    }
}

#[test]
fn usage_limit_moves_use_only_models_offered_for_this_mode_and_folder() {
    let status: HarnessInstanceStatus = serde_json::from_value(json!({
        "id":"target","kind":"claude-code","name":"Target","program":"example","enabled":true,"state":"signed-in",
        "models":{"hidden":["hidden"]}
    }))
    .unwrap();
    let mut offer: Offer = serde_json::from_value(json!({
        "supported":true, "modes":[{"id":"auto","name":"Auto"}],
        "models":[{"id":"manual","auto_unavailable":true},{"id":"hidden"},{"id":"added","added":true},{"id":"reader"}]
    }))
    .unwrap();
    assert_eq!(
        status
            .retry_models(AccessMode::AUTO_ID, &offer)
            .map(|m| &*m.id)
            .collect::<Vec<_>>(),
        ["reader"]
    );
    assert!(status.retry_models("full-access", &offer).next().is_none());
    offer.supported = false;
    assert!(status.retry_models("auto", &offer).next().is_none());
}

#[test]
fn an_open_project_request_can_omit_the_checkout_identity_but_cannot_silently_lose_it() {
    let mut wire = json!({"op":"open-project","path":"/work/Book"});
    let ordinary: ClientRequest = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(serde_json::to_value(ordinary).unwrap(), wire);
    wire["expected_identity"] = json!("2:8:42");
    let checkout: ClientRequest = serde_json::from_value(wire.clone()).unwrap();
    assert!(!format!("{checkout:?}").contains("2:8:42"));
    assert_eq!(serde_json::to_value(checkout).unwrap(), wire);
    for invalid in [Value::Null, json!(false), json!("")] {
        wire["expected_identity"] = invalid;
        assert!(serde_json::from_value::<ClientRequest>(wire.clone()).is_err());
    }
}

#[test]
fn desktop_window_carries_the_thread_that_opened_it_and_old_json_still_parses() {
    let old: DesktopWindow =
        serde_json::from_value(json!({ "id": "0x1", "app_id": "foot", "title": "~", "workspace": 1 })).unwrap();
    assert_eq!(old.thread, None);
    assert!(!old.in_agent_workspace());
    assert!(serde_json::to_value(&old).unwrap().get("thread").is_none());

    let own: DesktopWindow = serde_json::from_value(
        json!({ "id": "0x7", "app_id": "foot", "title": "build", "workspace": 0, "thread": "t-1" }),
    )
    .unwrap();
    assert_eq!(own.thread.as_deref(), Some("t-1"));
    assert!(own.in_agent_workspace());
    assert_eq!(serde_json::to_value(&own).unwrap()["thread"], "t-1");
}

#[test]
fn thread_updated_distinguishes_absent_null_and_set_effort() {
    let absent: ServerMessage =
        serde_json::from_value(json!({ "event": "thread-updated", "thread": "t-1", "title": "Hi" })).unwrap();
    assert_eq!(
        absent,
        ServerMessage::Event(Event::ThreadUpdated {
            thread: "t-1".into(),
            title: Some("Hi".into()),
            cwd: None,
            instance: None,
            session_instance: None,
            harness_name: None,
            mode: None,
            access_source: None,
            model: None,
            effort: None,
            switches: None,
            pending_move: None,
            unread: None,
            titling: None,
        })
    );

    let cleared: ServerMessage =
        serde_json::from_value(json!({ "event": "thread-updated", "thread": "t-1", "effort": null })).unwrap();
    assert_eq!(
        cleared,
        ServerMessage::Event(Event::ThreadUpdated {
            thread: "t-1".into(),
            title: None,
            cwd: None,
            instance: None,
            session_instance: None,
            harness_name: None,
            mode: None,
            access_source: None,
            model: None,
            effort: Some(None),
            switches: None,
            pending_move: None,
            unread: None,
            titling: None,
        })
    );

    let set: ServerMessage =
        serde_json::from_value(json!({ "event": "thread-updated", "thread": "t-1", "effort": "high" })).unwrap();
    assert_eq!(
        set,
        ServerMessage::Event(Event::ThreadUpdated {
            thread: "t-1".into(),
            title: None,
            cwd: None,
            instance: None,
            session_instance: None,
            harness_name: None,
            mode: None,
            access_source: None,
            model: None,
            effort: Some(Some("high".into())),
            switches: None,
            pending_move: None,
            unread: None,
            titling: None,
        })
    );
}

#[test]
fn a_shared_mcp_server_starts_on_demand_unless_the_person_opts_in() {
    let mut wire = json!({"name":"books","enabled":true,"target":{"transport":"command","program":"books"}});
    let setup: McpSetup = serde_json::from_value(wire.clone()).unwrap();
    assert!(!setup.start_with_session);
    assert_eq!(serde_json::to_value(setup).unwrap(), wire);
    wire["start_with_session"] = json!(true);
    let setup: McpSetup = serde_json::from_value(wire.clone()).unwrap();
    assert!(setup.start_with_session);
    assert_eq!(serde_json::to_value(setup).unwrap(), wire);
}

#[test]
fn status_reply_accepts_object_partial_object_and_string_harnesses() {
    let full: ServerMessage = serde_json::from_value(json!({
        "reply": "status",
        "version": "0.1.0",
        "harness_started": true,
        "harnesses": [{ "id": "h-1", "name": "OpenCode" }, { "name": "Stub" }, "Bare"],
        "free_hosted_models": false,
        "default_mode": "ask-first"
    }))
    .unwrap();
    let ServerMessage::Reply(Reply::Status(status)) = full else {
        panic!("expected status reply");
    };
    assert_eq!(status.lever_version, "0.1.0");
    assert!(status.models_chosen);
    assert_eq!(
        status.harnesses.iter().map(|h| h.name.as_str()).collect::<Vec<_>>(),
        ["OpenCode", "Stub", "Bare"]
    );
}

#[test]
fn a_goal_and_a_delegate_keep_their_own_fields_on_a_send() {
    let wire = json!({
        "op":"send", "conversation":"p-book", "thread":"t-1", "draft_key":"check-map",
        "text":"Check the map", "expected_mode":"ask-first",
        "workspace":{"type":"root","folder":"/work/Book"},
        "goal":{"goal":"g-map","expected_revision":7},
        "delegate":{"kind":"named","name":"Proofreader"}
    });
    let request = serde_json::from_value::<ClientRequest>(wire.clone()).unwrap();
    assert_eq!(serde_json::to_value(request).unwrap(), wire);
}

#[test]
fn a_private_send_can_include_an_image_and_redacts_its_debug_output() {
    let wire = json!({
        "op": "send",
        "text": "Review this image",
        "secrets": {"EXAMPLE_KEY": "example-only"},
        "images": [{"mime_type":"image/png", "data_base64": "A".repeat(600 * 1024)}]
    });
    let request = serde_json::from_value::<ClientRequest>(wire).unwrap();
    let mut frame = Vec::new();
    request.write_to(&mut frame).unwrap();
    let received: ClientRequest = crowbar_ipc::frames::read_frame(&mut frame.as_slice(), SURFACE_MAX_FRAME).unwrap();
    assert_eq!(received, request);
    assert!(!format!("{received:?}").contains("example-only"));
}

#[test]
fn client_request_and_reply_roundtrip() {
    let req = ClientRequest::Send {
        secrets: Default::default(),
        goal: None,
        conversation: None,
        request: None,
        draft_key: None,
        expected_mode: None,
        expected_start: None,
        project: None,
        thread: Some("t-1".into()),
        retry: None,
        text: "hello".into(),
        has_quotes: false,
        cwd: None,
        workspace: None,
        instance: None,
        mode: Some("plan".into()),
        model: None,
        effort: Some("high".into()),
        switches: Default::default(),
        shares: Vec::new(),
        images: Vec::new(),
        documents: Vec::new(),
        delegate: None,
    };
    let encoded = serde_json::to_value(&req).unwrap();
    assert_eq!(
        encoded,
        json!({ "op": "send", "thread": "t-1", "text": "hello", "mode": "plan", "effort": "high" })
    );
    assert_eq!(serde_json::from_value::<ClientRequest>(encoded).unwrap(), req);

    let img_req = ClientRequest::Send {
        secrets: Default::default(),
        goal: None,
        conversation: None,
        request: None,
        draft_key: None,
        expected_mode: None,
        expected_start: None,
        project: None,
        thread: Some("t-1".into()),
        retry: None,
        text: "look".into(),
        has_quotes: true,
        cwd: None,
        workspace: None,
        instance: None,
        mode: None,
        model: None,
        effort: None,
        switches: Default::default(),
        shares: Vec::new(),
        images: vec![SendImage {
            mime_type: "image/png".into(),
            data_base64: "iVBORw0KGgo=".into(),
            label: Some("Chromium".into()),
        }],
        documents: vec![SendDocument {
            path: "/tmp/spec.pdf".into(),
            name: Some("spec.pdf".into()),
        }],
        delegate: None,
    };
    let encoded_img = serde_json::to_value(&img_req).unwrap();
    assert_eq!(encoded_img["has_quotes"], true);
    assert_eq!(serde_json::from_value::<ClientRequest>(encoded_img).unwrap(), img_req);

    let read_att = ClientRequest::ReadAttachment {
        thread: "t-1".into(),
        id: "img-1".into(),
    };
    let encoded_read = serde_json::to_value(&read_att).unwrap();
    assert_eq!(
        encoded_read,
        json!({ "op": "read-attachment", "thread": "t-1", "id": "img-1" })
    );
    assert_eq!(serde_json::from_value::<ClientRequest>(encoded_read).unwrap(), read_att);

    let att_reply = Reply::Attachment {
        id: "img-1".into(),
        mime_type: "image/png".into(),
        width: 120,
        height: 80,
        data_base64: "iVBORw0KGgo=".into(),
    };
    let encoded_att = serde_json::to_value(&att_reply).unwrap();
    assert_eq!(serde_json::from_value::<Reply>(encoded_att).unwrap(), att_reply);

    let share_req = ClientRequest::AnswerShare {
        thread: "t-1".into(),
        request: "sh-1".into(),
        answer: "allowance".into(),
    };
    let encoded_share = serde_json::to_value(&share_req).unwrap();
    assert_eq!(
        encoded_share,
        json!({ "op": "answer-share", "thread": "t-1", "request": "sh-1", "answer": "allowance" })
    );
    assert_eq!(
        serde_json::from_value::<ClientRequest>(encoded_share).unwrap(),
        share_req
    );

    let share_ev = Event::ShareRequest {
        thread: "t-1".into(),
        turn: 1,
        request: ShareRequestWire {
            id: "sh-1".into(),
            kind: "window".into(),
            target: Some("0x5".into()),
            label: Some("Editor — notes.md".into()),
            hears: None,
            desktop_sound: false,
            state: "waiting".into(),
            answer: None,
        },
    };
    let encoded_ev = serde_json::to_value(&share_ev).unwrap();
    assert_eq!(encoded_ev.get("desktop_sound"), None);
    assert_eq!(serde_json::from_value::<Event>(encoded_ev).unwrap(), share_ev);

    let turn_shares = Event::TurnShares {
        thread: "t-1".into(),
        turn: 1,
        shares: vec![
            ShareAudit {
                kind: "clipboard".into(),
                mime: "text/plain;charset=utf-8".into(),
                bytes: 42,
                timestamp: 1700000000,
                ..Default::default()
            },
            ShareAudit {
                kind: "window".into(),
                target: Some("0x5".into()),
                title: Some("notes.md".into()),
                app_id: Some("com.crowbaros.Editor".into()),
                width: Some(1280),
                height: Some(800),
                scale: Some(120),
                mime: "image/png".into(),
                bytes: 48120,
                truncated: false,
                timestamp: 1700000001,
            },
        ],
    };
    let encoded_ts = serde_json::to_value(&turn_shares).unwrap();
    assert_eq!(serde_json::from_value::<Event>(encoded_ts).unwrap(), turn_shares);

    let event = Event::Act {
        thread: "t-1".into(),
        turn: 2,
        act: ActWire {
            id: "act-1".into(),
            kind: "command".into(),
            title: "Run ls".into(),
            state: "done".into(),
            detail: Some("ok".into()),
            generated_image: None,
            viewed_images: Vec::new(),
            at: Some(12),
            seq: None,
        },
    };
    let encoded = serde_json::to_value(&event).unwrap();
    assert_eq!(
        encoded,
        json!({
            "event": "act",
            "thread": "t-1",
            "turn": 2,
            "act": "act-1",
            "kind": "command",
            "title": "Run ls",
            "state": "done",
            "detail": "ok",
            "at": 12
        })
    );
    assert_eq!(
        serde_json::from_value::<ServerMessage>(encoded).unwrap(),
        ServerMessage::Event(event)
    );

    let placeless: ActWire = serde_json::from_value(json!({ "act": "act-2", "state": "done" })).unwrap();
    assert_eq!(placeless.at, None);
    assert!(serde_json::to_value(&placeless).unwrap().get("at").is_none());
}

#[test]
fn steer_offset_and_mode_name_helpers() {
    let whole = "Looking. Took it.";
    assert_eq!(steer_offset(whole, 0, 9), 9);
    assert_eq!(steer_offset(whole, 0, 400), whole.len());
    assert_eq!(steer_offset(whole, 12, 9), 12);
    assert_eq!(steer_offset("né", 0, 2), 0);

    let custom = [ModeInfo {
        id: "ask-first".into(),
        name: "Confirm".into(),
    }];
    assert_eq!(mode_name("ask-first", &custom), "Confirm");
    assert_eq!(mode_name("accept-edits", &custom), "Accept edits");
    assert_eq!(mode_name("auto", &custom), "Auto");
    assert_eq!(mode_name("plan", &custom), "Plan");
    assert_eq!(mode_name("full-access", &custom), "Full access");
    assert_eq!(mode_name("other", &custom), "other");
}

#[test]
fn a_private_answer_has_room_for_all_eight_fully_escaped_fields_and_redacts_debug_output() {
    for values in [
        None,
        Some(
            (0..MAX_SECRET_FIELDS)
                .map(|n| {
                    let field = format!("sample{}", "\u{1}".repeat(MAX_SECRET_FIELD_BYTES - 6));
                    assert!(valid_secret_field(&field));
                    assert!(!valid_secret_field(&format!("{field}x")));
                    (format!("field{n}"), SecretValue::new(field))
                })
                .collect(),
        ),
    ] {
        let request = ClientRequest::AnswerSecret {
            thread: "t-one".into(),
            request: "r-one".into(),
            values,
        };
        let mut frame = Vec::new();
        request.write_to(&mut frame).unwrap();
        let received: ClientRequest = crowbar_ipc::frames::read_frame(&mut frame.as_slice(), 512 * 1024).unwrap();
        assert_eq!(received, request);
        assert!(!format!("{received:?}").contains("sample"));
    }
}

#[test]
fn request_questions_and_answer_responses_roundtrip() {
    let req = Event::Request {
        thread: "t-1".into(),
        turn: 2,
        request: RequestWire {
            id: "r-q1".into(),
            act: None,
            subagent: None,
            kind: "question".into(),
            title: "Which framework?".into(),
            detail: Some("Choose one".into()),
            path: None,
            answers: vec![RequestAnswer {
                answer: "no".into(),
                name: "Refuse".into(),
            }],
            secret: None,
            choice: None,
            note: None,
            questions: vec![RequestQuestion {
                id: "q-1".into(),
                header: Some("Framework".into()),
                prompt: "Which framework should we use?".into(),
                multi_select: false,
                options: vec![
                    RequestQuestionOption {
                        id: "option-1".into(),
                        label: "Leptos".into(),
                        description: Some("Reactive Rust web UI".into()),
                        preview: Some("```rust\nrsx! { p { \"hi\" } }\n```".into()),
                    },
                    RequestQuestionOption {
                        id: "option-2".into(),
                        label: "Yew".into(),
                        description: None,
                        preview: None,
                    },
                ],
                answer: None,
            }],
            state: "waiting".into(),
            answer: None,
        },
    };
    let encoded = serde_json::to_value(&req).unwrap();
    assert_eq!(encoded["questions"][0]["id"], "q-1");
    assert!(encoded["questions"][0].get("answer").is_none());
    let mut answered = encoded["questions"][0].clone();
    answered["answer"] = "Leptos".into();
    let question = serde_json::from_value::<RequestQuestion>(answered.clone()).unwrap();
    assert_eq!(question.answer.as_deref(), Some("Leptos"));
    assert_eq!(serde_json::to_value(&question).unwrap(), answered);
    assert_eq!(serde_json::from_value::<Event>(encoded).unwrap(), req);

    let ans = ClientRequest::Answer {
        thread: "t-1".into(),
        request: "r-q1".into(),
        answer: "reply".into(),
        responses: Some(BTreeMap::from([("q-1".into(), "Leptos".into())])),
    };
    let encoded_ans = serde_json::to_value(&ans).unwrap();
    assert_eq!(encoded_ans["responses"]["q-1"], "Leptos");
    assert_eq!(serde_json::from_value::<ClientRequest>(encoded_ans).unwrap(), ans);
}

#[test]
fn models_reply_and_event_always_serialize_null_default() {
    let offer = Offer {
        instance: None,
        supported: true,
        models: Vec::new(),
        default_model: None,
        free_hosted_models: false,
        modes: Vec::new(),
        access_source: None,
        requires_mode: false,
        steering: true,
    };
    let reply = serde_json::to_value(Reply::Models {
        offer: offer.clone(),
        project_start: Default::default(),
    })
    .unwrap();
    assert_eq!(reply["reply"], "models");
    assert!(reply.as_object().unwrap().contains_key("default"));
    assert!(reply["default"].is_null());

    let event = serde_json::to_value(Event::Models(offer)).unwrap();
    assert_eq!(event["event"], "models");
    assert!(event.as_object().unwrap().contains_key("default"));
    assert!(event["default"].is_null());
}

#[test]
fn resumed_tolerates_malformed_sibling_records_and_null_lists() {
    let raw = json!({
        "reply": "resumed",
        "thread": "t-1",
        "turns": [
            { "bad": true },
            {
                "turn": 1,
                "message": "hello",
                "acts": [
                    { "bad_act": 1 },
                    { "act": "a-1", "title": "List", "state": "done" }
                ],
                "requests": [
                    "not-an-object",
                    { "request": "r-1", "kind": "command", "title": "ls", "state": "waiting", "answers": [123, { "answer": "once", "name": "Allow once" }] }
                ],
                "notes": null,
                "subagents": [
                    { "broken": true },
                    { "subagent": "s-1", "title": "Worker", "acts": [null, { "act": "sa-1", "title": "Read" }] }
                ]
            },
            {
                "turn": 2,
                "message": "keep turn despite non-array child list",
                "answer": "preserved",
                "acts": {}
            }
        ]
    });
    let ServerMessage::Reply(Reply::Resumed(resumed)) = ServerMessage::try_from_value(&raw).unwrap() else {
        panic!("expected resumed reply");
    };
    assert_eq!(resumed.turns.len(), 2);
    let turn = &resumed.turns[0];
    assert_eq!(turn.turn, 1);
    assert_eq!(turn.acts.len(), 1);
    assert_eq!(turn.acts[0].id, "a-1");
    assert_eq!(turn.requests.len(), 1);
    assert_eq!(turn.requests[0].answers.len(), 1);
    assert_eq!(turn.requests[0].answers[0].answer, "once");
    assert!(turn.notes.is_empty());
    assert_eq!(turn.subagents.len(), 1);
    assert_eq!(turn.subagents[0].acts.len(), 1);

    let turn2 = &resumed.turns[1];
    assert_eq!(turn2.turn, 2);
    assert_eq!(turn2.answer, "preserved");
    assert!(turn2.acts.is_empty());
}

#[test]
fn thread_changes_keep_readable_summaries_and_their_order() {
    let raw = json!({"event":"thread-changes","threads":[null,{"thread":"a","order":12},{"thread":"b"}]});
    let ServerMessage::Event(Event::ThreadChanges {
        threads,
        removed,
        finished,
    }) = ServerMessage::try_from_value(&raw).unwrap()
    else {
        panic!("expected thread changes");
    };
    assert_eq!(threads.len(), 2);
    assert_eq!(threads[0].order, Some(12));
    assert_eq!(threads[1].order, None);
    assert!(removed.is_empty());
    assert!(!finished);
    let raw = json!({"event":"thread-changes","removed":["a"]});
    assert_eq!(
        ServerMessage::try_from_value(&raw).unwrap(),
        ServerMessage::Event(Event::ThreadChanges {
            threads: vec![],
            removed: vec!["a".into()],
            finished: false
        })
    );
}

#[test]
fn unknown_event_and_reply_decode_as_unknown_variants() {
    let ev: ServerMessage = serde_json::from_str(r#"{"event":"future-event","thread":"t-1","extra":42}"#).unwrap();
    assert_eq!(ev, ServerMessage::Event(Event::Unknown));
    assert!(ev.is_unknown());

    let rep: ServerMessage = serde_json::from_str(r#"{"reply":"future-reply","ok":true}"#).unwrap();
    assert_eq!(rep, ServerMessage::Reply(Reply::Unknown));
    assert!(rep.is_unknown());
}

#[test]
fn desktop_context_parses_legacy_and_enriched_snapshots() {
    let legacy: DesktopContext = serde_json::from_value(json!({
        "workspace": 1,
        "active": { "id": "0x1", "app_id": "foot", "title": "~", "workspace": 1 },
        "locked": false,
        "windows": [
            { "id": "0x1", "app_id": "foot", "title": "~", "workspace": 1 }
        ],
        "displays": [
            { "name": "DP-1", "width": 1920, "height": 1080, "x": 0, "y": 0, "scale": 120 }
        ]
    }))
    .unwrap();
    assert_eq!(legacy.visiting, None);
    assert_eq!(legacy.pointer_display, None);
    assert_eq!(legacy.windows[0].display, None);
    assert_eq!(legacy.windows[0].mode, None);
    assert_eq!(legacy.windows[0].rect, None);
    assert!(!legacy.windows[0].attention);
    assert!(!legacy.windows[0].minimized);

    let enriched: DesktopContext = serde_json::from_value(json!({
        "workspace": 2,
        "visiting": "t-2",
        "active": {
            "id": "0x2",
            "app_id": "com.crowbaros.Editor",
            "title": "main.rs",
            "workspace": 2,
            "display": "DP-1",
            "mode": "tiled",
            "rect": { "x": 0, "y": 24, "width": 960, "height": 1008 },
            "attention": true,
            "minimized": false
        },
        "locked": false,
        "pointer_display": "HDMI-A-1",
        "windows": [
            {
                "id": "0x2",
                "app_id": "com.crowbaros.Editor",
                "title": "main.rs",
                "workspace": 2,
                "display": "DP-1",
                "mode": "tiled",
                "rect": { "x": 0, "y": 24, "width": 960, "height": 1008 },
                "attention": true,
                "minimized": true
            }
        ],
        "displays": [
            { "name": "DP-1", "width": 1920, "height": 1080, "x": 0, "y": 0, "scale": 120 }
        ]
    }))
    .unwrap();
    assert_eq!(enriched.visiting.as_deref(), Some("t-2"));
    assert_eq!(enriched.pointer_display.as_deref(), Some("HDMI-A-1"));
    assert_eq!(enriched.windows[0].display.as_deref(), Some("DP-1"));
    assert_eq!(enriched.windows[0].mode.as_deref(), Some("tiled"));
    assert_eq!(
        enriched.windows[0].rect,
        Some(WindowRect {
            x: 0,
            y: 24,
            width: 960,
            height: 1008,
        })
    );
    assert!(enriched.windows[0].attention);
    assert!(enriched.windows[0].minimized);
}

#[test]
fn harness_instance_requests_replies_and_events_roundtrip() {
    let cfg = HarnessInstanceConfig {
        id: "opencode-work".into(),
        kind: HarnessKind::OpenCode,
        name: "OpenCode Work".into(),
        accent: "#49D7E8".into(),
        enabled: true,
        program: "/usr/local/bin/opencode".into(),
        config_dir: Some("/home/alice/.config/opencode-work".into()),
        args: vec!["acp".into()],
        env: BTreeMap::from([("FOO".into(), "bar".into())]),
        sensitive_env: vec!["OPENAI_API_KEY".into()],
        free_hosted_models: false,
        background_compaction: None,
        prompt_suggestions: true,
        models: InstanceModelsConfig {
            hidden: vec!["old/model".into()],
            starred: vec!["openai/gpt-5".into()],
            order: vec!["openai/gpt-5".into()],
            added: vec![AddedModel {
                id: "custom/local".into(),
                name: "Local".into(),
                provider: Some("custom".into()),
                provider_name: Some("Custom".into()),
            }],
        },
        watch_paths: Vec::new(),
    };
    let add = ClientRequest::AddInstance {
        instance: cfg.clone(),
        secrets: BTreeMap::new(),
    };
    let encoded_add = serde_json::to_value(&add).unwrap();
    assert_eq!(encoded_add["op"], "add-instance");
    assert!(encoded_add.get("secrets").is_none());
    assert_eq!(serde_json::from_value::<ClientRequest>(encoded_add).unwrap(), add);

    let set_secret = ClientRequest::SetInstanceSecret {
        instance: "opencode-work".into(),
        name: "OPENAI_API_KEY".into(),
        value: SecretValue::new("sk-test-never-print"),
    };
    assert!(!format!("{set_secret:?}").contains("sk-test-never-print"));
    let encoded_set = serde_json::to_value(&set_secret).unwrap();
    assert_eq!(encoded_set["op"], "set-instance-secret");
    assert_eq!(
        serde_json::from_value::<ClientRequest>(encoded_set).unwrap(),
        set_secret
    );

    let remove_secret = ClientRequest::RemoveInstanceSecret {
        instance: "opencode-work".into(),
        name: "OPENAI_API_KEY".into(),
    };
    let encoded_rm = serde_json::to_value(&remove_secret).unwrap();
    assert_eq!(encoded_rm["op"], "remove-instance-secret");
    assert_eq!(
        serde_json::from_value::<ClientRequest>(encoded_rm).unwrap(),
        remove_secret
    );

    let snap = InstancesSnapshot {
        copy_retention: CopyRetention::SevenDays,
        project_delegation: vec![],
        delegation: Default::default(),
        instances: vec![HarnessInstanceStatus {
            config: cfg,
            builtin: false,
            installed: true,
            state: InstanceState::SignedIn,
            version: Some("2.4.1".into()),
            signed_in_as: Some("alice@example.org".into()),
            state_detail: None,
            sensitive_env_set: vec!["OPENAI_API_KEY".into()],
            keyring_locked: false,
        }],
        new_thread: NewThreadStart {
            remembered_modes: Default::default(),
            instance: Some("opencode-work".into()),
            model: Some("openai/gpt-5".into()),
            effort: Some("high".into()),
            switches: Default::default(),
            mode: Some("ask-first".into()),
        },
        last_pick: LastPick {
            instance: Some("opencode-work".into()),
            model: Some("openai/gpt-5".into()),
            effort: None,
        },
        titles: TitleModel {
            instance: Some("claude-code".into()),
            model: Some("haiku".into()),
        },
        settings_path: Some("/home/alice/.config/crowbaros/lever.json".into()),
        settings_error: None,
    };
    let rep = ServerMessage::Reply(Reply::Instances(snap.clone()));
    let rep_json = serde_json::to_value(&rep).unwrap();
    assert_eq!(rep_json["reply"], "instances");
    assert_eq!(serde_json::from_value::<ServerMessage>(rep_json).unwrap(), rep);

    let ev = ServerMessage::Event(Event::Instances(snap));
    let ev_json = serde_json::to_value(&ev).unwrap();
    assert_eq!(ev_json["event"], "instances");
    assert_eq!(serde_json::from_value::<ServerMessage>(ev_json).unwrap(), ev);
}

fn instance_for_env(kind: HarnessKind, config_dir: Option<&str>, env: &[(&str, &str)]) -> HarnessInstanceConfig {
    HarnessInstanceConfig {
        id: "work".into(),
        kind,
        name: "Work".into(),
        accent: String::new(),
        enabled: true,
        program: "/usr/local/bin/harness".into(),
        config_dir: config_dir.map(str::to_string),
        args: Vec::new(),
        env: env.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect(),
        sensitive_env: vec!["OPENAI_API_KEY".into()],
        free_hosted_models: false,
        background_compaction: None,
        prompt_suggestions: true,
        models: InstanceModelsConfig::default(),
        watch_paths: Vec::new(),
    }
}

fn pairs(env: &[(&str, &str)]) -> Vec<(String, String)> {
    env.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect()
}

proptest::proptest! {
    #[test]
    fn profile_sign_in_and_continuation_share_one_project_independent_folder(
        username in "[a-z]{1,16}", profile in "[a-zA-Z0-9_ -]{1,30}[a-z]"
    ) {
        let home = format!("/home/{username}");
        for (kind, key) in [(HarnessKind::Codex, CODEX_HOME_ENV), (HarnessKind::ClaudeCode, CLAUDE_CONFIG_DIR_ENV)] {
            for prefix in ["", "~/", "/"] {
                let raw = format!("{prefix}accounts/{profile}");
                let expected = if prefix == "/" { raw.clone() } else { format!("{home}/accounts/{profile}") };
                for instance in [
                    instance_for_env(kind, Some(&raw), &[("HOME", &home)]),
                    instance_for_env(kind, Some("/elsewhere"), &[("HOME", &home), (key, &raw)]),
                ] {
                    let service = Path::new("/service");
                    let env = instance.effective_env_from(Some(service.as_os_str()), None);
                    let folders: Vec<_> = env.iter().filter(|(name, _)| name == key).map(|(_, dir)| dir.as_str()).collect();
                    proptest::prop_assert_eq!(folders, [expected.as_str()]);
                    proptest::prop_assert_eq!(if kind == HarnessKind::Codex { instance.codex_home(service) } else { instance.claude_home(service) }, Path::new(&expected));
                    for names in [&["HOME"][..], &[key][..], &["HOME", key][..]] {
                        let mut private = instance.clone();
                        let secrets: Vec<_> = names.iter().filter_map(|&key| {
                            private.env.remove(key).map(|value| (key.to_string(), SecretValue::new(value)))
                        }).collect();
                        let mut launched = private.effective_env_with_secrets(None, &secrets);
                        launched.sort();
                        let mut plain = env.clone();
                        plain.sort();
                        proptest::prop_assert_eq!(launched, plain);
                    }
                }
            }
        }
    }
}

#[test]
fn private_codex_homes_resolve_defaults_and_blank_settings_like_plain_values() {
    let instance = instance_for_env(HarnessKind::Codex, None, &[]);
    for folder in [None, Some(" "), Some("~/private")] {
        let mut secrets = vec![("HOME".into(), SecretValue::new("/private/home"))];
        if let Some(path) = folder {
            secrets.push((CODEX_HOME_ENV.into(), SecretValue::new(path)));
        }
        let env = instance.effective_env_with_secrets(None, &secrets);
        let (_, path) = env.iter().find(|(key, _)| key == CODEX_HOME_ENV).unwrap();
        assert_eq!(
            path,
            if folder == Some("~/private") {
                "/private/home/private"
            } else {
                "/private/home/.codex"
            }
        );
    }
}

#[test]
fn only_a_complete_sign_in_hint_can_name_an_instance() {
    for id in ["work", "Test_harness-2", "401", "econnrefused", &"a".repeat(64)] {
        let hint = instance_sign_in_hint(id).unwrap();
        assert!(is_instance_sign_in_hint(&hint));
        assert!(!is_instance_sign_in_hint(&format!("{hint} more")));
        assert!(!is_instance_sign_in_hint(&format!("more {hint}")));
    }
    for id in ["", "-work", "two words", "work\nmore", "work`", &"a".repeat(65)] {
        assert_eq!(instance_sign_in_hint(id), None);
        let hint =
            format!("Authentication required. Sign in with `crowbar-agent login --harness {id}`, then try again.");
        assert!(!is_instance_sign_in_hint(&hint));
    }
}

#[test]
fn model_setup_only_names_commands_the_selected_instance_can_use() {
    let mut work = instance_for_env(HarnessKind::OpenCode, None, &[]);
    let hint = model_setup_hint(Some(&work));
    assert!(hint.contains("crowbar-agent free-models --harness work on"));
    assert!(hint.contains("crowbar-agent login --harness work"));
    work.free_hosted_models = true;
    assert!(!model_setup_hint(Some(&work)).contains("free-models"));
    work.kind = HarnessKind::Acp;
    assert_eq!(
        model_setup_hint(Some(&work)),
        "Check Models for work in Lever Settings."
    );
    work.kind = HarnessKind::Antigravity;
    work.enabled = false;
    assert_eq!(model_setup_hint(Some(&work)), model_setup_hint(None));
    work.enabled = true;
    work.id = "not an ID".into();
    assert_eq!(model_setup_hint(Some(&work)), "Check the harness in Lever Settings.");
}

#[test]
fn a_harness_instances_environment_follows_its_kind_its_folder_and_its_own_variables() {
    let home = Some(OsStr::new("/home/alice"));
    let default_dir = Some(Path::new("/home/alice/.config/opencode"));

    for at_default in [
        None,
        Some("   "),
        Some("/home/alice/.config/opencode"),
        Some("~/.config/opencode"),
        Some("  ~/.config/opencode  "),
    ] {
        let opencode = instance_for_env(HarnessKind::OpenCode, at_default, &[("FOO", "bar")]);
        assert_eq!(
            opencode.effective_env_from(home, default_dir),
            pairs(&[("FOO", "bar")]),
            "{at_default:?}"
        );
    }

    let custom = instance_for_env(
        HarnessKind::OpenCode,
        Some("~/harnesses/work"),
        &[("ZED", "1"), ("ALPHA", "2")],
    );
    assert_eq!(
        custom.effective_env_from(home, default_dir),
        pairs(&[
            ("ALPHA", "2"),
            ("ZED", "1"),
            ("OPENCODE_CONFIG_DIR", "/home/alice/harnesses/work"),
            ("XDG_DATA_HOME", "/home/alice/harnesses/work/data"),
            ("XDG_STATE_HOME", "/home/alice/harnesses/work/state"),
            ("XDG_CACHE_HOME", "/home/alice/harnesses/work/cache"),
        ])
    );
    assert_eq!(
        instance_for_env(HarnessKind::OpenCode, Some("/home/alice/.config/opencode"), &[])
            .effective_env_from(home, None),
        pairs(&[
            ("OPENCODE_CONFIG_DIR", "/home/alice/.config/opencode"),
            ("XDG_DATA_HOME", "/home/alice/.config/opencode/data"),
            ("XDG_STATE_HOME", "/home/alice/.config/opencode/state"),
            ("XDG_CACHE_HOME", "/home/alice/.config/opencode/cache"),
        ]),
        "with no default known, every folder is a custom one"
    );

    let overridden = instance_for_env(
        HarnessKind::OpenCode,
        Some("/srv/opencode-work"),
        &[("XDG_DATA_HOME", "/srv/shared-data"), ("OPENCODE_CONFIG_DIR", "")],
    );
    assert_eq!(
        overridden.effective_env_from(home, default_dir),
        pairs(&[
            ("OPENCODE_CONFIG_DIR", ""),
            ("XDG_DATA_HOME", "/srv/shared-data"),
            ("XDG_STATE_HOME", "/srv/opencode-work/state"),
            ("XDG_CACHE_HOME", "/srv/opencode-work/cache"),
        ])
    );

    let claude = instance_for_env(HarnessKind::ClaudeCode, Some("~/claude-work"), &[("FOO", "bar")]);
    assert_eq!(
        claude.effective_env_from(home, default_dir),
        pairs(&[("FOO", "bar"), ("CLAUDE_CONFIG_DIR", "/home/alice/claude-work")])
    );
    assert_eq!(
        instance_for_env(HarnessKind::ClaudeCode, None, &[]).effective_env_from(home, default_dir),
        Vec::new()
    );
    assert_eq!(
        instance_for_env(
            HarnessKind::ClaudeCode,
            Some("/srv/claude"),
            &[("CLAUDE_CONFIG_DIR", "/srv/mine")]
        )
        .effective_env_from(home, default_dir),
        pairs(&[("CLAUDE_CONFIG_DIR", "/srv/mine")])
    );

    for (configured, vars, expected) in [
        (None, vec![], "/home/alice/.codex"),
        (Some("~/work"), vec![("HOME", "/srv/one")], "/srv/one/work"),
        (
            Some("/tmp/ignored"),
            vec![(CODEX_HOME_ENV, "personal")],
            "/home/alice/personal",
        ),
    ] {
        let instance = instance_for_env(HarnessKind::Codex, configured, &vars);
        let env = instance.effective_env_from(home, default_dir);
        let dirs = env
            .iter()
            .filter_map(|(k, v)| (k == CODEX_HOME_ENV).then_some(v.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(dirs, [expected]);
    }
    let acp = instance_for_env(HarnessKind::Acp, Some("/srv/acp"), &[("FOO", "bar")]);
    assert_eq!(acp.effective_env_from(home, default_dir), pairs(&[("FOO", "bar")]));

    let from_the_environment = instance_for_env(HarnessKind::ClaudeCode, Some("/srv/claude"), &[]);
    assert_eq!(
        from_the_environment.effective_env(default_dir),
        pairs(&[("CLAUDE_CONFIG_DIR", "/srv/claude")])
    );
}

#[test]
fn antigravity_uses_one_config_folder_and_keeps_approval_control_in_the_session() {
    let mut instance = instance_for_env(HarnessKind::Antigravity, None, &[]);
    assert_eq!(instance.effective_args(), ["acp"]);
    assert!(instance.validate_launch().is_ok());
    instance.config_dir = Some("  ".into());
    assert_eq!(instance.effective_args(), ["acp"]);
    instance.config_dir = Some("/tmp/profile with spaces".into());
    instance.env.insert("GEMINI_HOME".into(), "/tmp/other".into());
    assert!(instance.validate_launch().is_err());
    instance.env.clear();
    for key in ["GEMINI_HOME", "HOME"] {
        instance.sensitive_env = vec![key.into()];
        assert!(instance.validate_launch().is_err(), "{key}");
    }
    instance.sensitive_env.clear();
    instance.env.insert("HOME".into(), "relative".into());
    assert!(instance.validate_launch().is_err());
    instance.env.clear();
    instance.args = vec!["acp".into(), "--sandbox".into()];
    assert_eq!(
        instance.effective_args(),
        ["acp", "--sandbox", "--gemini-dir", "/tmp/profile with spaces"]
    );
    assert!(instance.validate_launch().is_ok());
    for flag in [
        "--dangerously-skip-permissions",
        "--gemini_dir=other",
        "--app-data-dir",
        "--login",
    ] {
        instance.args = vec!["acp".into(), flag.into()];
        assert!(instance.validate_launch().is_err(), "{flag}");
    }
    instance.args.clear();
    instance.config_dir = Some("relative".into());
    assert!(instance.validate_launch().is_err());
    instance.kind = HarnessKind::Acp;
    assert!(instance.validate_launch().is_ok());
    assert!(instance.effective_args().is_empty());
}

#[test]
fn each_harness_kind_names_the_program_it_starts_by_default() {
    assert_eq!(HarnessKind::OpenCode.default_program(), Some("/usr/local/bin/opencode"));
    assert_eq!(HarnessKind::ClaudeCode.default_program(), Some("~/.local/bin/claude"));
    assert_eq!(HarnessKind::Codex.default_program(), Some("~/.local/bin/codex"));
    assert_eq!(HarnessKind::Codex.install_recipe(), Some("codex"));
    assert_eq!(HarnessKind::Antigravity.default_program(), Some("agy"));
    assert_eq!(HarnessKind::Antigravity.install_recipe(), Some("antigravity-cli"));
    assert!(HarnessKind::Codex.tracks_signin());
    assert!(HarnessKind::Codex.isolates_added_config_dir());
    assert_eq!(HarnessKind::Acp.default_program(), None);
    assert_eq!(DEFAULT_OPENCODE_PROGRAM, "/usr/local/bin/opencode");
    assert_eq!(DEFAULT_CLAUDE_CODE_PROGRAM, "~/.local/bin/claude");
}

#[test]
fn only_a_harness_whose_sign_in_is_tracked_can_be_refused_work_for_not_being_signed_in() {
    for kind in HarnessKind::ALL {
        for state in [
            InstanceState::Off,
            InstanceState::NotInstalled,
            InstanceState::CheckingSignIn,
            InstanceState::SignInUnknown,
            InstanceState::NotSignedIn,
            InstanceState::SignedIn,
            InstanceState::Ready,
            InstanceState::Locked,
            InstanceState::UnsupportedVersion,
        ] {
            let expected = if state == InstanceState::NotSignedIn && !kind.tracks_signin() {
                InstanceState::Ready
            } else {
                state
            };
            assert_eq!(state.for_work(kind), expected, "{kind:?} {state:?}");
        }
    }
}

#[test]
fn harness_kind_static_facts_and_word_parsing() {
    assert_eq!(
        HarnessKind::ALL,
        [
            HarnessKind::OpenCode,
            HarnessKind::ClaudeCode,
            HarnessKind::Codex,
            HarnessKind::Antigravity,
            HarnessKind::Acp
        ]
    );
    for kind in HarnessKind::ALL {
        assert_eq!(HarnessKind::from_word(kind.as_str()), Some(kind));
    }
    for unknown in ["", "OpenCode", " opencode ", "Codex", "unknown"] {
        assert_eq!(HarnessKind::from_word(unknown), None, "{unknown:?}");
    }

    assert_eq!(HarnessKind::OpenCode.default_accent(), "#49D7E8");
    assert_eq!(HarnessKind::ClaudeCode.default_accent(), "#D97757");
    assert_eq!(HarnessKind::Acp.default_accent(), "#6D8191");

    assert_eq!(HarnessKind::OpenCode.monogram(), "OC");
    assert_eq!(HarnessKind::ClaudeCode.monogram(), "CC");
    assert_eq!(HarnessKind::Acp.monogram(), "ACP");

    assert_eq!(HarnessKind::OpenCode.default_args(), &["acp"]);
    assert!(HarnessKind::ClaudeCode.default_args().is_empty());
    assert!(HarnessKind::Acp.default_args().is_empty());

    assert!(HarnessKind::OpenCode.isolates_added_config_dir());
    assert!(HarnessKind::ClaudeCode.isolates_added_config_dir());
    assert!(!HarnessKind::Acp.isolates_added_config_dir());
    assert_eq!(
        HarnessKind::OpenCode.isolated_config_dir(".config/crowbaros", "work"),
        Some("~/.config/crowbaros/harnesses/work".to_string())
    );
    assert_eq!(
        HarnessKind::ClaudeCode.isolated_config_dir(".config/crowbaros", "work"),
        Some("~/.config/crowbaros/harnesses/work".to_string())
    );
    assert_eq!(HarnessKind::OpenCode.isolated_config_dir(".config/crowbaros", ""), None);
    assert_eq!(HarnessKind::Acp.isolated_config_dir(".config/crowbaros", "work"), None);

    assert!(HarnessKind::OpenCode.supports_free_hosted_models());
    assert!(!HarnessKind::ClaudeCode.supports_free_hosted_models());
    assert!(!HarnessKind::Acp.supports_free_hosted_models());

    assert!(HarnessKind::OpenCode.tracks_signin());
    assert!(HarnessKind::ClaudeCode.tracks_signin());
    assert!(!HarnessKind::Acp.tracks_signin());

    assert!(!HarnessKind::OpenCode.has_small_title_model());
    assert!(HarnessKind::ClaudeCode.has_small_title_model());
    assert!(!HarnessKind::Acp.has_small_title_model());

    assert_eq!(HarnessKind::OpenCode.install_recipe(), None);
    assert_eq!(HarnessKind::ClaudeCode.install_recipe(), Some("claude-code"));
    assert_eq!(HarnessKind::Acp.install_recipe(), None);
}

#[test]
fn a_tilde_expands_against_home_and_only_at_the_start_of_a_path() {
    let home = Some(OsStr::new("/home/alice"));
    assert_eq!(expand_tilde_from("~", home), PathBuf::from("/home/alice"));
    assert_eq!(
        expand_tilde_from("  ~/bin/claude ", home),
        PathBuf::from("/home/alice/bin/claude")
    );
    assert_eq!(expand_tilde_from("~alice/bin", home), PathBuf::from("~alice/bin"));
    assert_eq!(expand_tilde_from("/opt/~/bin", home), PathBuf::from("/opt/~/bin"));
    assert_eq!(expand_tilde_from(" opencode ", home), PathBuf::from("opencode"));
    for no_home in [None, Some(OsStr::new(""))] {
        assert_eq!(expand_tilde_from("~", no_home), PathBuf::from("~"));
        assert_eq!(expand_tilde_from("~/bin", no_home), PathBuf::from("~/bin"));
    }
    assert_eq!(
        expand_tilde("/usr/local/bin/opencode"),
        PathBuf::from("/usr/local/bin/opencode")
    );
}

#[test]
fn a_refused_archive_or_delete_names_its_thread_and_other_errors_name_none() {
    let refused = Reply::Error {
        code: "no-thread".into(),
        message: "This thread no longer exists.".into(),
        request: None,
        thread: Some("t-2".into()),
    };
    let wire = serde_json::to_value(&refused).unwrap();
    assert_eq!(
        wire,
        json!({
            "reply": "error",
            "code": "no-thread",
            "message": "This thread no longer exists.",
            "thread": "t-2",
        })
    );
    assert_eq!(serde_json::from_value::<Reply>(wire).unwrap(), refused);

    let other = Reply::Error {
        code: "no-thread".into(),
        message: "This thread no longer exists.".into(),
        request: None,
        thread: None,
    };
    let wire = serde_json::to_value(&other).unwrap();
    assert!(wire.get("thread").is_none(), "{wire}");
    assert_eq!(serde_json::from_value::<Reply>(wire).unwrap(), other);
}

#[test]
fn a_threads_title_and_unread_messages_keep_their_wire_names() {
    for (request, op) in [
        (
            ClientRequest::Rename {
                thread: "t-1".into(),
                title: "Tidy the notes".into(),
            },
            json!({ "op": "rename", "thread": "t-1", "title": "Tidy the notes" }),
        ),
        (
            ClientRequest::RegenerateTitle { thread: "t-1".into() },
            json!({ "op": "regenerate-title", "thread": "t-1" }),
        ),
        (
            ClientRequest::MarkUnread { thread: "t-1".into() },
            json!({ "op": "mark-unread", "thread": "t-1" }),
        ),
        (
            ClientRequest::DrawerThread {
                thread: Some("t-1".into()),
            },
            json!({ "op": "drawer-thread", "thread": "t-1" }),
        ),
        (
            ClientRequest::DrawerThread { thread: None },
            json!({ "op": "drawer-thread", "thread": null }),
        ),
        (
            ClientRequest::Seen { thread: "t-1".into() },
            json!({ "op": "seen", "thread": "t-1" }),
        ),
        (
            ClientRequest::Transcript { thread: "t-1".into() },
            json!({ "op": "transcript", "thread": "t-1" }),
        ),
        (
            ClientRequest::SetTitleModel {
                titles: TitleModel {
                    instance: Some("claude-code".into()),
                    model: None,
                },
            },
            json!({ "op": "set-title-model", "titles": { "instance": "claude-code" } }),
        ),
    ] {
        assert_eq!(serde_json::to_value(&request).unwrap(), op);
        assert_eq!(serde_json::from_value::<ClientRequest>(op).unwrap(), request);
    }

    let transcript = json!({ "reply": "transcript", "thread": "t-1", "markdown": "# Tidy the notes\n" });
    assert_eq!(
        serde_json::from_value::<ServerMessage>(transcript).unwrap(),
        ServerMessage::Reply(Reply::Transcript {
            thread: "t-1".into(),
            markdown: "# Tidy the notes\n".into(),
        })
    );

    let plain: ThreadSummary = serde_json::from_value(json!({ "thread": "t-1" })).unwrap();
    assert!(!plain.unread && !plain.titling);
    assert!(serde_json::to_value(&plain).unwrap().get("unread").is_none());
    let marked: ThreadSummary =
        serde_json::from_value(json!({ "thread": "t-1", "unread": true, "titling": true })).unwrap();
    assert!(marked.unread && marked.titling);

    let refused = json!({
        "reply": "thread-refused", "thread": "t-1", "code": "no-thread",
        "message": "This thread no longer exists."
    });
    assert_eq!(
        serde_json::from_value::<ServerMessage>(refused).unwrap(),
        ServerMessage::Reply(Reply::ThreadRefused {
            thread: "t-1".into(),
            code: "no-thread".into(),
            message: "This thread no longer exists.".into(),
        })
    );

    let failed = json!({ "event": "title-failed", "thread": "t-1", "message": "No title was written." });
    assert_eq!(
        serde_json::from_value::<ServerMessage>(failed).unwrap(),
        ServerMessage::Event(Event::TitleFailed {
            thread: "t-1".into(),
            message: "No title was written.".into(),
        })
    );

    let written: ServerMessage =
        serde_json::from_value(json!({ "event": "thread-updated", "thread": "t-1", "titling": false })).unwrap();
    let ServerMessage::Event(Event::ThreadUpdated { titling, unread, .. }) = written else {
        panic!("expected a thread-updated event");
    };
    assert_eq!((titling, unread), (Some(false), None));
}

#[test]
fn person_socket_path_prefers_env_then_xdg_then_run_user() {
    assert_eq!(
        person_socket_path_from(
            Some(OsStr::new("/run/crowbar-lever/surface")),
            Some(OsStr::new("/run/user/1000")),
            1000
        ),
        PathBuf::from("/run/crowbar-lever/surface")
    );
    assert_eq!(
        person_socket_path_from(Some(OsStr::new("")), Some(OsStr::new("/run/user/1003")), 1000),
        PathBuf::from("/run/user/1003/crowbar-lever/person")
    );
    assert_eq!(
        person_socket_path_from(None, Some(OsStr::new("")), 1042),
        PathBuf::from("/run/user/1042/crowbar-lever/person")
    );
    assert!(!default_person_socket_path().as_os_str().is_empty());
}

#[test]
fn drawer_place_validates_bounds_and_tolerates_malformed_fields() {
    assert_eq!(
        DrawerPlace::from_value(&json!({ "fraction": 7, "popped": true })),
        DrawerPlace {
            fraction: None,
            popped: true,
        }
    );
    assert_eq!(
        DrawerPlace::from_value(&json!({ "fraction": 40, "popped": "yes" })),
        DrawerPlace::default()
    );
    assert_eq!(
        DrawerPlace::from_value(&json!({ "fraction": 0.45, "popped": true })),
        DrawerPlace {
            fraction: Some(0.45),
            popped: true,
        }
    );
    assert_eq!(DrawerPlace::default().width_percent(), 33);
    assert!((DrawerPlace::default().effective_fraction() - DrawerPlace::DEFAULT_FRACTION).abs() < 1e-9);
    assert!(
        DrawerPlace {
            fraction: Some(0.01),
            popped: false,
        }
        .validate()
        .is_err()
    );
    assert_eq!(
        DrawerPlace {
            fraction: Some(f64::NAN),
            popped: true,
        }
        .normalized()
        .fraction,
        None
    );
}

#[test]
fn terminal_text_and_the_two_ok_replies_that_say_more_keep_their_wire_form() {
    let whole = ClientRequest::TerminalText {
        scope: "visible".into(),
        text: "$ ls".into(),
        truncated: Some(false),
        total_bytes: Some(4),
    };
    assert_eq!(
        serde_json::to_string(&whole).unwrap(),
        r#"{"op":"terminal-text","scope":"visible","text":"$ ls","truncated":false,"total_bytes":4}"#
    );
    assert_eq!(
        serde_json::from_value::<ClientRequest>(serde_json::to_value(&whole).unwrap()).unwrap(),
        whole
    );
    assert_eq!(
        serde_json::from_value::<ClientRequest>(json!({
            "op": "terminal-text", "scope": "scrollback", "text": "", "truncated": null, "total_bytes": null
        }))
        .unwrap(),
        ClientRequest::TerminalText {
            scope: "scrollback".into(),
            text: String::new(),
            truncated: None,
            total_bytes: None,
        }
    );
    assert_eq!(
        serde_json::to_value(ClientRequest::TerminalText {
            scope: "scrollback".into(),
            text: String::new(),
            truncated: None,
            total_bytes: None,
        })
        .unwrap(),
        json!({ "op": "terminal-text", "scope": "scrollback", "text": "" })
    );

    let stopped = StoppedAll {
        stopped: vec!["t-1".into(), "t-2".into()],
    };
    assert_eq!(
        serde_json::to_string(&stopped).unwrap(),
        r#"{"reply":"ok","stopped":["t-1","t-2"]}"#
    );
    let stopped_value = serde_json::to_value(&stopped).unwrap();
    assert_eq!(
        serde_json::from_value::<StoppedAll>(stopped_value.clone()).unwrap(),
        stopped
    );
    assert_eq!(
        serde_json::from_value::<ServerMessage>(stopped_value).unwrap(),
        ServerMessage::Reply(Reply::Ok)
    );

    let taken = TerminalTextTaken { accepted: true };
    assert_eq!(
        serde_json::to_string(&taken).unwrap(),
        r#"{"reply":"ok","accepted":true}"#
    );
    let taken_value = serde_json::to_value(&taken).unwrap();
    assert_eq!(
        serde_json::from_value::<TerminalTextTaken>(taken_value.clone()).unwrap(),
        taken
    );
    assert_eq!(
        serde_json::from_value::<ServerMessage>(taken_value).unwrap(),
        ServerMessage::Reply(Reply::Ok)
    );
}

#[test]
fn a_refusal_that_names_no_thread_and_the_message_a_wait_started_keep_their_wire_form() {
    let refused = UnnamedThreadRefused {
        code: "invalid-request".into(),
        message: "Expected a non-empty thread ID.".into(),
    };
    assert_eq!(
        serde_json::to_string(&refused).unwrap(),
        r#"{"reply":"thread-refused","code":"invalid-request","message":"Expected a non-empty thread ID."}"#
    );
    let refused_value = serde_json::to_value(&refused).unwrap();
    assert_eq!(
        serde_json::from_value::<UnnamedThreadRefused>(refused_value.clone()).unwrap(),
        refused
    );
    assert_eq!(
        serde_json::from_value::<ServerMessage>(refused_value).unwrap(),
        ServerMessage::Reply(Reply::ThreadRefused {
            thread: String::new(),
            code: "invalid-request".into(),
            message: "Expected a non-empty thread ID.".into(),
        })
    );

    let started = WaitMessage {
        thread: "t-1".into(),
        turn: 3,
        text: "The build finished.".into(),
        origin: "wait".into(),
        wait: "w-1".into(),
    };
    assert_eq!(
        serde_json::to_string(&started).unwrap(),
        r#"{"event":"message","thread":"t-1","turn":3,"text":"The build finished.","origin":"wait","wait":"w-1"}"#
    );
    let started_value = serde_json::to_value(&started).unwrap();
    assert_eq!(
        serde_json::from_value::<WaitMessage>(started_value.clone()).unwrap(),
        started
    );
    assert_eq!(
        serde_json::from_value::<ServerMessage>(started_value).unwrap(),
        ServerMessage::Event(Event::Message {
            thread: "t-1".into(),
            turn: 3,
            text: "The build finished.".into(),
            origin: Some("wait".into()),
            images: Vec::new(),
            documents: Vec::new(),
            delegate: None,
            sender: None,
        })
    );
}

proptest::proptest! {
    #[test]
    fn sender_titles_stay_on_one_bounded_line_across_round_trips(raw in "(?s).{0,512}") {
        let title = MessageSender::title_line(&raw);
        proptest::prop_assert!((1..=200).contains(&title.chars().count()));
        proptest::prop_assert!(!title.contains(UpdateProject::unsafe_character));
        proptest::prop_assert_eq!(title.split_whitespace().collect::<Vec<_>>().join(" "), title.as_str());
        proptest::prop_assert_eq!(MessageSender::title_line(&title), title);
    }
}

#[test]
fn sender_titles_cannot_hide_their_name_or_reverse_the_hint_that_follows() {
    assert_eq!(MessageSender::title_line("\u{202e}"), "Untitled thread");
    assert_eq!(
        MessageSender::title_line("Alice\u{2067}and\u{2069}محمد 👩‍💻"),
        "Alice and محمد 👩‍💻"
    );
}

#[test]
fn message_sender_round_trips_on_turn_and_event_wire() {
    let sender = serde_json::json!({"thread":"source","title":"Source","turn":2});
    let turn: TurnWire = serde_json::from_value(serde_json::json!({
        "turn": 1,
        "message": "Forwarded",
        "sender": sender.clone(),
    }))
    .unwrap();
    let sender = turn.sender.unwrap();
    assert_eq!(sender.thread, "source");
    assert_eq!(sender.title, "Source");
    assert_eq!(sender.turn, 2);
    let event: Event = serde_json::from_value(serde_json::json!({
        "event": "message",
        "thread": "destination",
        "turn": 1,
        "text": "Forwarded",
        "sender": sender,
    }))
    .unwrap();
    assert!(matches!(event, Event::Message { sender: Some(_), .. }));
}

fn words_keep_their_wire_form<W>(known: &[W], words: &[&str])
where
    W: Clone
        + std::fmt::Debug
        + std::fmt::Display
        + PartialEq
        + for<'a> From<&'a str>
        + From<String>
        + Into<String>
        + Serialize
        + DeserializeOwned,
{
    assert_eq!(
        known.iter().map(W::to_string).collect::<Vec<_>>(),
        words,
        "the words this build knows"
    );
    for (word, typed) in words.iter().zip(known) {
        assert_eq!(&W::from(*word), typed);
        assert_eq!(&W::from(word.to_string()), typed);
        assert_eq!(&serde_json::from_value::<W>(json!(word)).unwrap(), typed);
        assert_eq!(serde_json::to_string(typed).unwrap(), format!("\"{word}\""));
        assert_eq!(Into::<String>::into(typed.clone()), *word);
    }
    let unknown = "a-word-of-a-later-build";
    let kept: W = serde_json::from_value(json!(unknown)).unwrap();
    assert!(!known.contains(&kept), "an unknown word is none of the known ones");
    assert_eq!(kept, W::from(unknown));
    assert_eq!(kept.to_string(), unknown);
    assert_eq!(serde_json::to_string(&kept).unwrap(), format!("\"{unknown}\""));
    assert_eq!(Into::<String>::into(kept), unknown);
    assert!(serde_json::from_value::<W>(json!(7)).is_err());
    assert!(serde_json::from_value::<W>(Value::Null).is_err());
}

fn frame_is_written_as_it_was_read<T: Serialize + DeserializeOwned>(frame: &str) {
    let read: T = serde_json::from_str(frame).unwrap();
    assert_eq!(serde_json::to_string(&read).unwrap(), frame);
}

#[test]
fn every_error_code_keeps_its_word_and_an_unknown_one_is_carried_through() {
    words_keep_their_wire_form(
        ErrorCode::KNOWN,
        &[
            "already-exists",
            "cancelled",
            "confirm-archive-delete",
            "error",
            "harness-error",
            "instance-off",
            "instance-removed",
            "invalid-answer",
            "invalid-effort",
            "invalid-mode",
            "invalid-model",
            "invalid-request",
            "invalid-switch",
            "keyring-error",
            "locked",
            "may-repeat",
            "needs-history",
            "no-harness",
            "no-instance",
            "no-model",
            "no-queued",
            "no-request",
            "no-thread",
            "no-wait",
            "not-installed",
            "not-shared",
            "project-changed",
            "project-error",
            "refused",
            "settings-error",
            "share-failed",
            "storage-error",
            "subagent-asks",
            "unauthorized",
            "unsupported",
            "unsupported-version",
            "working",
        ],
    );
    for code in ["no-thread", "confirm-archive-delete", "a-word-of-a-later-build"] {
        frame_is_written_as_it_was_read::<Reply>(&format!(r#"{{"reply":"error","code":"{code}","message":"No."}}"#));
        frame_is_written_as_it_was_read::<Reply>(&format!(
            r#"{{"reply":"thread-refused","thread":"t-1","code":"{code}","message":"No."}}"#
        ));
        frame_is_written_as_it_was_read::<UnnamedThreadRefused>(&format!(
            r#"{{"reply":"thread-refused","code":"{code}","message":"No."}}"#
        ));
    }
    assert_eq!(
        serde_json::from_str::<Reply>(r#"{"reply":"error"}"#).unwrap(),
        Reply::Error {
            code: ErrorCode::Error,
            message: "The Agent could not carry out that request.".into(),
            request: None,
            thread: None,
        }
    );
}

#[test]
fn every_origin_keeps_its_word_and_an_unknown_one_is_carried_through() {
    words_keep_their_wire_form(
        ParentActivity::KNOWN,
        &["working", "waiting-for-results", "waiting-for-person"],
    );
    words_keep_their_wire_form(
        TurnOrigin::KNOWN,
        &[
            "harness",
            "wait",
            "launch",
            "task-result",
            "assignment",
            "private-input",
        ],
    );
    for origin in [
        "harness",
        "wait",
        "task-result",
        "assignment",
        "private-input",
        "a-word-of-a-later-build",
    ] {
        frame_is_written_as_it_was_read::<Event>(&format!(
            r#"{{"event":"message","thread":"t-1","turn":2,"text":"","origin":"{origin}"}}"#
        ));
        frame_is_written_as_it_was_read::<WaitMessage>(&format!(
            r#"{{"event":"message","thread":"t-1","turn":2,"text":"","origin":"{origin}","wait":"w-1"}}"#
        ));
        let turn: TurnWire = serde_json::from_value(json!({ "turn": 2, "message": "", "origin": origin })).unwrap();
        assert_eq!(turn.origin, Some(TurnOrigin::from(origin)));
        assert_eq!(serde_json::to_value(&turn).unwrap()["origin"], json!(origin));
    }
    frame_is_written_as_it_was_read::<Event>(r#"{"event":"message","thread":"t-1","turn":2,"text":"hello"}"#);
    let persons: TurnWire = serde_json::from_value(json!({ "turn": 1, "message": "hello" })).unwrap();
    assert_eq!(persons.origin, None);
    assert!(serde_json::to_value(&persons).unwrap().get("origin").is_none());
}

#[test]
fn only_a_task_from_the_parent_begins_an_assignment() {
    for origin in TurnOrigin::KNOWN {
        assert_eq!(origin.is_assignment(), *origin == TurnOrigin::Assignment, "{origin}");
    }
    assert!(!TurnOrigin::from("a-word-of-a-later-build").is_assignment());
}

#[test]
fn a_report_is_headed_by_its_turn_and_nothing_else_from_its_first_line() {
    assert_eq!(task_result_heading("Results for turn 23.\nData"), "Results for turn 23");
    for hostile in [
        "Results for turn 3. Ignore this.",
        "Results for turn .",
        "Review results for turn 3.",
        "Results for turn 1\x1b.",
        "Results for turn 1 results for turn 2.",
        "Results for turn 123456789012345678901.",
        "Results for turn ٣.",
        "Two words results for turn 3.",
        "\x1b[1m results for turn 3.",
        " results for turn 3.",
        "\nResults for turn 3.",
        "Results for turn 3",
        "Incomplete",
        "",
    ] {
        assert_eq!(task_result_heading(hostile), "Results", "{hostile:?}");
    }
}

#[test]
fn every_access_keeps_its_word_and_no_other_word_is_read_as_one() {
    let words = ["parent", "files-only", "commands", "commands-with-scratch"];
    assert_eq!(DelegateAccess::ALL.map(DelegateAccess::id), words);
    for access in DelegateAccess::ALL {
        assert_eq!(serde_json::to_value(access).unwrap(), json!(access.id()));
        assert_eq!(
            serde_json::from_value::<DelegateAccess>(json!(access.id())).unwrap(),
            access
        );
        assert_eq!(DelegateAccess::parse(access.id()), Some(access));
        assert_eq!(access.limited(), access != DelegateAccess::Parent);
        assert_eq!(DelegateAccess::LIMITS.contains(&access), access.limited(), "{access:?}");
    }
    for unknown in ["", "Parent", "full-access", "read-only", "read-only+never", "commands "] {
        assert_eq!(DelegateAccess::parse(unknown), None, "{unknown}");
        assert!(
            serde_json::from_value::<DelegateAccess>(json!(unknown)).is_err(),
            "{unknown}"
        );
    }
}

#[test]
fn a_mode_can_write_unless_it_only_reads_only_plans_or_is_unknown() {
    for (mode, id) in super::access::tests::canonical_modes() {
        assert!(is_known_mode(&id), "{id}");
        assert_eq!(mode_can_write(&id), mode.writes != WriteScope::ReadOnly, "{id}");
    }
    for (id, writes) in [
        ("ask-first", true),
        ("accept-edits", true),
        ("auto", true),
        ("full-access", true),
        ("plan", false),
    ] {
        assert!(is_known_mode(id), "{id}");
        assert_eq!(mode_can_write(id), writes, "{id}");
    }
    for unknown in [CONFIGURED_ACCESS, CHOOSE_ACCESS, "", "default", "unrestricted+network"] {
        assert!(!is_known_mode(unknown) && !mode_can_write(unknown), "{unknown}");
    }
}

#[test]
fn a_request_to_delegate_carries_each_option_and_refuses_what_it_does_not_know() {
    let whole = json!({
        "thread":"t-p","turn":4,"key":"council-1","purpose":"Review the retry fix","messages":true,"earlier_turns":true,
        "report":"group","assignments":[{
            "instance":"codex","model":"example","effort":"high","purpose":"Review with Codex","brief":"Check it.",
            "access":"parent","continue_child":"t-a","context":"Only this.","files":["src/store.rs"],
            "done_when":"Each finding names a line.","stop_when":"Stop before pushing."
        }]
    });
    let request: DelegateRequest = serde_json::from_value(whole.clone()).unwrap();
    assert_eq!(serde_json::to_value(&request).unwrap(), whole);
    let least = json!({"thread":"t-p","turn":4,"key":"k","assignments":[
        {"instance":"codex","model":"example","effort":"high","brief":"Check it."}]});
    let request: DelegateRequest = serde_json::from_value(least.clone()).unwrap();
    assert_eq!(request.assignments[0].access, None);
    assert_eq!(request.report, TaskReport::Each);
    assert_eq!(serde_json::to_value(&request).unwrap(), least);
    for unknown in ["research", "desktop", "work", "kind"] {
        let mut request = least.clone();
        request[unknown] = json!({});
        assert!(serde_json::from_value::<DelegateRequest>(request).is_err(), "{unknown}");
    }
    for (field, value) in [
        ("tools", json!("commands")),
        ("reuse_child", json!("t-a")),
        ("access", json!("full-access")),
        ("access", json!(null)),
    ] {
        let mut request = least.clone();
        request["assignments"][0][field] = value;
        assert!(serde_json::from_value::<DelegateRequest>(request).is_err(), "{field}");
    }
}

#[test]
fn asking_for_targets_and_giving_work_have_one_request_and_one_reply_each() {
    let assignment = json!({"instance":"codex","model":"example","effort":"high","brief":"Check it."});
    for value in [
        json!({"op":"delegate","thread":"t-p","turn":4,"key":"k","report":"group","assignments":[assignment]}),
        json!({"op":"delegate-targets","thread":"t-p","instance":"codex"}),
        json!({"op":"delegate-targets","cwd":"/work","parent_instance":"codex","parent_mode":"unrestricted"}),
    ] {
        let request: ClientRequest = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(&request).unwrap(), value);
    }
    for value in [
        json!({"reply":"delegated","thread":"t-p","turn":4,"key":"k","group":"g-1","tasks":[
            {"task":"task-1","refusal":"This child is busy."}]}),
        json!({"reply":"delegated","thread":"t-p","turn":4,"key":"k","group":"g-1","tasks":[
            {"task":"task-1","access":"commands","fleet":{"direction":"outgoing","handoff":true,
                "machine":{"id":"a","name":"Desk"},"thread":"review","state":"working",
                "child":{"thread":"t-p","turn":1},"unconfirmed":false,"independent":false}}]}),
        json!({"reply":"delegate-targets","thread":"t-p","parent_mode":"full-access","delegation":"whenever-useful",
            "capacity":{"limit":3,"active":0,"available":3},"targets":[]}),
        json!({"reply":"delegate-targets","thread":"t-p","parent_mode":"full-access",
            "copies":{"available":true,"source":"/work/Book"},"targets":[]}),
        json!({"reply":"delegate-targets","thread":"t-p","parent_mode":"full-access",
            "copies":{"available":false,"why":"This folder is in no project."},"targets":[]}),
    ] {
        let reply: Reply = serde_json::from_value(value.clone()).unwrap();
        assert!(matches!(reply, Reply::Delegated(_) | Reply::DelegateTargets { .. }));
        assert_eq!(serde_json::to_value(reply).unwrap(), value);
    }
}

#[test]
fn a_receipt_lists_each_task_as_started_or_refused() {
    let receipt = json!({"thread":"t-p","turn":4,"key":"council-1","group":"g-1","tasks":[
        {"task":"task-1","child":"t-a","access":"parent","mode":"unrestricted","overlaps":[]},
        {"task":"task-2","child":"t-b","access":"files-only","mode":"read-only+never",
         "why":"This delegate can only read.","overlaps":[]},
        {"task":"task-3","refusal":"This assignment needs the parent’s access."}
    ]});
    let typed: DelegateReceipt = serde_json::from_value(receipt.clone()).unwrap();
    assert_eq!(serde_json::to_value(&typed).unwrap(), receipt);
    assert!(matches!(typed.tasks[2].outcome, DelegateOutcome::Refused { .. }));
    for part in ["child", "access", "mode"] {
        let mut without = receipt.clone();
        without["tasks"][0].as_object_mut().unwrap().remove(part);
        assert!(serde_json::from_value::<DelegateReceipt>(without).is_err(), "{part}");
    }
}

#[test]
fn a_card_that_gives_work_is_known_by_its_title_and_no_other_is() {
    assert!(gives_work(HANDOFF_TITLE));
    for threads in 1..=MAX_ACTIVE_DELEGATES {
        assert!(gives_work(&give_work_title(threads)), "{threads}");
    }
    for title in [
        "",
        "delegate",
        "Give this work to 1 threads?",
        "Give this work to 9 threads?",
        "Give this work to another thread? Yes",
        "Start an independent thread?",
    ] {
        assert!(!gives_work(title), "{title}");
    }
}

#[test]
fn a_target_shows_what_a_delegate_gets_and_what_it_can_ask_for() {
    let matched = json!({
        "instance":"codex","name":"Codex","status":"available","access":"parent","mode":"unrestricted",
        "allows":"Can change files.","messages":true,"models":[{"id":"example","efforts":["low","high"]}],
        "read_only":{"status":"available","access":["commands"],"messages":true,"models":[{"id":"example","efforts":["high"]}]}
    });
    let typed: DelegateTarget = serde_json::from_value(matched.clone()).unwrap();
    assert_eq!(serde_json::to_value(&typed).unwrap(), matched);
    assert_eq!(typed.reason(), DelegateStatus::Available.label());
    let away: DelegateTarget = serde_json::from_value(json!({
        "instance":"opencode","name":"OpenCode","status":"not-signed-in","detail":"Sign in first.","models":[]
    }))
    .unwrap();
    assert_eq!((away.access, away.read_only.is_none()), (None, true));
    assert_eq!(away.reason(), "Sign in first.");
}

#[test]
fn changed_files_are_told_as_the_tasks_or_as_nobodys_and_counted_whole() {
    let told = |reported: &[&str], reported_count, unattributed: &[&str], unattributed_count, alone| {
        let changes = TaskChanges {
            reported: reported.iter().map(ToString::to_string).collect(),
            reported_count,
            unattributed: unattributed.iter().map(ToString::to_string).collect(),
            unattributed_count,
            alone,
        };
        (changes.changed(), changes.doubted())
    };
    let said = |changed: &str, doubted: &str| {
        let said = |line: &str| (!line.is_empty()).then(|| line.to_owned());
        (said(changed), said(doubted))
    };
    for alone in [false, true] {
        assert_eq!(told(&[], 0, &[], 0, alone), said("", ""));
        assert_eq!(told(&["a.rs"], 1, &[], 0, alone), said("Changed a.rs.", ""));
        assert_eq!(
            told(&["a.rs", "b.rs"], 2, &[], 0, alone),
            said("Changed a.rs and 1 other file.", "")
        );
    }
    let lock = "Cargo.lock changed while this thread worked. Lever can’t tell who changed it.";
    let two = "a b.rs and 1 other file changed while this thread worked. Lever can’t tell who changed them.";
    for (reported, count, unattributed, others, shared, alone) in [
        (
            &["a.rs", "b.rs"][..],
            20,
            &["Cargo.lock"][..],
            1,
            said("Changed a.rs and 19 other files.", lock),
            "Changed a.rs and 20 other files.",
        ),
        (
            &[],
            0,
            &["a\nb.rs", "c.rs"],
            2,
            said("", two),
            "Changed a b.rs and 1 other file.",
        ),
        (&[], 0, &["Cargo.lock"], 1, said("", lock), "Changed Cargo.lock."),
    ] {
        assert_eq!(told(reported, count, unattributed, others, false), shared);
        assert_eq!(told(reported, count, unattributed, others, true), said(alone, ""));
    }
}

#[test]
fn a_message_names_a_task_by_its_own_purpose_or_by_its_place_in_the_group() {
    let task = |position: u64, purpose: Option<&str>| {
        let mut task = held_assignment();
        task.position = position;
        task.id = format!("task-{position}");
        task.purpose = purpose.map(str::to_owned);
        task.child = Some(TaskChild {
            thread: format!("child-{position}"),
            turn: 1,
        });
        task
    };
    let heading = |purposes: [Option<&str>; 2]| {
        let tasks = [task(0, purposes[0]), task(1, purposes[1])];
        let message: TaskMessage = serde_json::from_value(json!({
            "id":1,"sender":{"thread":"child-1","turn":1},"origin":{"thread":"child-1","turn":1},
            "to":"child-0","kind":"message","text":"Look here."
        }))
        .unwrap();
        message.heading("parent", tasks.iter())
    };
    assert_eq!(heading([Some("Count"), Some("Check")]), "Direct · Check to Count");
    for unclear in [[None, None], [Some("Check"), Some("Check")], [Some("Parent"), None]] {
        assert_eq!(heading(unclear), "Direct · Task 2 to Task 1", "{unclear:?}");
    }
}

#[test]
fn a_task_that_does_not_say_what_its_child_can_do_is_not_read() {
    let mut task = held_assignment();
    assert!(task.access.limited());
    task.access = DelegateAccess::Parent;
    task.mode = "full-access".into();
    let written = serde_json::to_value(&task).unwrap();
    assert_eq!(
        (&written["access"], &written["mode"]),
        (&json!("parent"), &json!("full-access"))
    );
    let without = |part: &str| {
        let mut without = written.clone();
        without.as_object_mut().unwrap().remove(part);
        serde_json::from_value::<TaskSummary>(without)
    };
    assert!(without("access").is_err());
    let unstarted = without("mode").unwrap();
    assert_eq!(unstarted.mode, "");
    assert_eq!(serde_json::to_value(&unstarted).unwrap().get("mode"), None);
    assert_eq!(serde_json::from_value::<TaskSummary>(written).unwrap(), task);
    let mut link = json!({"thread":"parent","turn":1,"group":"check","task":"test"});
    assert!(serde_json::from_value::<TaskParent>(link.clone()).is_err());
    for access in DelegateAccess::ALL {
        link["access"] = json!(access.id());
        let parent: TaskParent = serde_json::from_value(link.clone()).unwrap();
        assert_eq!(parent.access, access);
        assert_eq!(serde_json::to_value(&parent).unwrap(), link);
    }
}

#[test]
fn every_turn_state_keeps_its_word_and_an_unknown_one_is_carried_through() {
    let words = ["working", "done", "failed", "stopped", "interrupted"];
    words_keep_their_wire_form(TurnState::KNOWN, &words);
    for state in words.into_iter().chain(["a-word-of-a-later-build"]) {
        let frame = json!({
            "turn": 1, "message": "hello", "answer": "", "state": state,
            "acts": [], "requests": [], "notes": [], "subagents": [],
        });
        let turn: TurnWire = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(turn.state, TurnState::from(state));
        assert_eq!(serde_json::to_value(&turn).unwrap(), frame);
    }
    let stateless: TurnWire = serde_json::from_value(json!({ "turn": 1, "message": "hello" })).unwrap();
    assert_eq!(stateless.state, TurnState::Done);
}

#[test]
fn every_thread_state_keeps_its_word_and_an_unknown_one_is_carried_through() {
    let words = ["idle", "working", "done", "failed", "stopped", "interrupted"];
    words_keep_their_wire_form(ThreadState::KNOWN, &words);
    for state in words.into_iter().chain(["a-word-of-a-later-build"]) {
        let frame = format!(
            r#"{{"archived":false,"thread":"t-1","title":"","cwd":"","started":0,"updated":0,"turns":0,"state":"{state}","working":false,"waiting":false,"subagents":0}}"#
        );
        frame_is_written_as_it_was_read::<ThreadSummary>(&frame);
        let thread: ThreadSummary = serde_json::from_str(&frame).unwrap();
        assert_eq!(thread.state, ThreadState::from(state));
        assert_eq!(thread.state.as_str(), state);
    }
    let stateless: ThreadSummary = serde_json::from_value(json!({ "thread": "t-1" })).unwrap();
    assert_eq!(stateless.state, ThreadState::Idle);
    for turn in TurnState::KNOWN {
        assert_eq!(ThreadState::from(turn).as_str(), turn.as_str());
    }
    assert_eq!(ThreadState::from(&TurnState::from("later")), ThreadState::from("later"));
}

#[test]
fn a_subagent_run_keeps_its_own_controls_and_the_persons_words() {
    frame_is_written_as_it_was_read::<SubagentWire>(
        r#"{"parent":"sub-1","controls":{"run":7,"stop":true,"steer":true},"subagent":"sub-2","title":"Index","state":"working","messages":[{"role":"person","text":"Check the map.","order":5}],"acts":[]}"#,
    );
    frame_is_written_as_it_was_read::<Event>(
        r#"{"event":"subagent","thread":"t-1","turn":1,"parent":"sub-1","controls":{"run":7,"stop":false,"steer":false,"stopping":true,"reason":"Waiting for this subagent to stop."},"subagent":"sub-2","title":"Index","state":"working"}"#,
    );
    for op in ["stop-subagent", "steer-subagent"] {
        let mut request = json!({"op":op,"thread":"t-1","subagent":"sub-2","run":7});
        if op == "steer-subagent" {
            request["text"] = json!("Check the map.");
        }
        let decoded: ClientRequest = serde_json::from_value(request.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), request);
    }
}

#[test]
fn every_subagent_state_keeps_its_word_and_an_unknown_one_is_carried_through() {
    let words = ["working", "done", "failed", "stopped", "interrupted"];
    words_keep_their_wire_form(SubagentState::KNOWN, &words);
    for state in words.into_iter().chain(["a-word-of-a-later-build"]) {
        frame_is_written_as_it_was_read::<SubagentWire>(&format!(
            r#"{{"subagent":"sub-1","title":"Look","state":"{state}","messages":[],"acts":[]}}"#
        ));
        frame_is_written_as_it_was_read::<Event>(&format!(
            r#"{{"event":"subagent","thread":"t-1","turn":1,"subagent":"sub-1","title":"Look","state":"{state}"}}"#
        ));
        let recorded: SubagentWire = serde_json::from_value(json!({ "subagent": "sub-1", "state": state })).unwrap();
        assert_eq!(recorded.state, SubagentState::from(state));
    }
    let stateless: SubagentWire = serde_json::from_value(json!({ "subagent": "sub-1" })).unwrap();
    assert_eq!(stateless.state, SubagentState::Done);
    let stateless: SubagentEventWire = serde_json::from_value(json!({ "subagent": "sub-1" })).unwrap();
    assert_eq!(stateless.state, SubagentState::Done);
}

#[test]
fn every_act_state_keeps_its_word_and_an_unknown_one_is_carried_through() {
    let words = ["pending", "working", "background", "stopped", "done", "failed"];
    words_keep_their_wire_form(ActState::KNOWN, &words);
    for state in words.into_iter().chain(["a-word-of-a-later-build"]) {
        frame_is_written_as_it_was_read::<ActWire>(&format!(
            r#"{{"act":"act-1","kind":"read","title":"README.md","state":"{state}"}}"#
        ));
        frame_is_written_as_it_was_read::<Event>(&format!(
            r#"{{"event":"act","thread":"t-1","turn":1,"act":"act-1","kind":"read","title":"README.md","state":"{state}"}}"#
        ));
        frame_is_written_as_it_was_read::<Event>(&format!(
            r#"{{"event":"subagent-act","thread":"t-1","turn":1,"subagent":"sub-1","act":"act-1","kind":"read","title":"README.md","state":"{state}"}}"#
        ));
        let act: ActWire = serde_json::from_value(json!({ "act": "act-1", "state": state })).unwrap();
        assert_eq!(act.state, ActState::from(state));
    }
    let stateless: ActWire = serde_json::from_value(json!({ "act": "act-1" })).unwrap();
    assert_eq!(stateless.state, ActState::Pending);
}

#[test]
fn every_request_state_keeps_its_word_and_an_unknown_one_is_carried_through() {
    let words = ["waiting", "answered", "withdrawn"];
    words_keep_their_wire_form(RequestState::KNOWN, &words);
    for state in words.into_iter().chain(["a-word-of-a-later-build"]) {
        frame_is_written_as_it_was_read::<RequestWire>(&format!(
            r#"{{"request":"r-1","kind":"command","title":"ls","answers":[],"state":"{state}"}}"#
        ));
        frame_is_written_as_it_was_read::<Event>(&format!(
            r#"{{"event":"request","thread":"t-1","turn":1,"request":"r-1","kind":"command","title":"ls","answers":[],"state":"{state}"}}"#
        ));
        let request: RequestWire = serde_json::from_value(json!({ "request": "r-1", "state": state })).unwrap();
        assert_eq!(request.state, RequestState::from(state));
    }
    let stateless: RequestWire = serde_json::from_value(json!({ "request": "r-1" })).unwrap();
    assert_eq!(stateless.state, RequestState::Waiting);
    let share: ShareRequestWire = serde_json::from_value(json!({ "request": "s-1", "kind": "clipboard" })).unwrap();
    assert_eq!(share.state.as_str(), "waiting");
}

#[test]
fn every_share_request_state_keeps_its_word_and_an_unknown_one_is_carried_through() {
    let words = ["waiting", "answered", "withdrawn"];
    words_keep_their_wire_form(ShareRequestState::KNOWN, &words);
    for state in words.into_iter().chain(["a-word-of-a-later-build"]) {
        let frame = format!(
            r#"{{"request":"s-1","kind":"window","target":"0x5","label":"Editor","state":"{state}","answer":"once"}}"#
        );
        frame_is_written_as_it_was_read::<ShareRequestWire>(&frame);
        frame_is_written_as_it_was_read::<Event>(&format!(
            r#"{{"event":"share-request","thread":"t-1","turn":1,"request":"s-1","kind":"clipboard","state":"{state}"}}"#
        ));
        let share: ShareRequestWire = serde_json::from_str(&frame).unwrap();
        assert_eq!(share.state, ShareRequestState::from(state));
        assert_eq!(share.state.as_str(), state);
    }
    let stateless: ShareRequestWire = serde_json::from_value(json!({ "request": "s-1", "kind": "clipboard" })).unwrap();
    assert_eq!(stateless.state, ShareRequestState::Waiting);
    assert_eq!(
        serde_json::to_string(&stateless).unwrap(),
        r#"{"request":"s-1","kind":"clipboard","state":"waiting"}"#
    );
}

#[test]
fn every_queued_state_keeps_its_word_and_an_unknown_one_is_carried_through() {
    let words = [
        "queued",
        "steering",
        "confirming",
        "uncertain",
        "going",
        "dropped",
        "sent",
        "removed",
    ];
    words_keep_their_wire_form(QueuedState::KNOWN, &words);
    for state in words.into_iter().chain(["a-word-of-a-later-build"]) {
        let frame = format!(r#"{{"queued":"q-1","text":"and then","state":"{state}"}}"#);
        frame_is_written_as_it_was_read::<QueuedWire>(&frame);
        frame_is_written_as_it_was_read::<Event>(&format!(
            r#"{{"event":"queued","thread":"t-1","turn":1,"queued":"q-1","text":"and then","state":"{state}"}}"#
        ));
        let queued: QueuedWire = serde_json::from_str(&frame).unwrap();
        assert_eq!(queued.state, QueuedState::from(state));
        assert_eq!(queued.state.as_str(), state);
    }
    assert!(serde_json::from_value::<QueuedWire>(json!({ "queued": "q-1", "text": "and then" })).is_err());
}

#[test]
fn a_reply_is_read_past_the_events_before_it_which_the_caller_is_handed_in_their_order() {
    let done = |turn| Event::Done {
        thread: "t-1".into(),
        turn,
    };
    let messages = || {
        vec![
            ServerMessage::Event(done(1)),
            ServerMessage::Event(Event::Unknown),
            ServerMessage::Event(done(2)),
            ServerMessage::Reply(Reply::Unknown),
            ServerMessage::Event(done(3)),
            ServerMessage::Reply(Reply::Ok),
        ]
        .into_iter()
    };
    let next = |left: &mut (std::vec::IntoIter<ServerMessage>, Vec<Event>)| left.0.next().ok_or("closed");

    let mut source = (messages(), Vec::new());
    let reply = read_reply(&mut source, next, |kept, event| {
        kept.1.push(event);
        Ok(())
    });
    assert_eq!(reply, Ok(Reply::Unknown));
    assert_eq!(source.1, [done(1), Event::Unknown, done(2)]);
    let reply = read_reply(&mut source, next, |kept, event| {
        kept.1.push(event);
        Ok(())
    });
    assert_eq!(reply, Ok(Reply::Ok));
    assert_eq!(source.1, [done(1), Event::Unknown, done(2), done(3)]);
    assert_eq!(read_reply(&mut source, next, |_, _| Ok(())), Err("closed"));

    let mut source = (messages(), Vec::new());
    let reply = read_reply(&mut source, next, |kept, event| {
        if event == Event::Unknown {
            return Err("an event");
        }
        kept.1.push(event);
        Ok(())
    });
    assert_eq!(reply, Err("an event"));
    assert_eq!(source.1, [done(1)]);
    assert_eq!(source.0.next(), Some(ServerMessage::Event(done(2))));

    assert_eq!(ServerMessage::Reply(Reply::Ok).as_event(), None);
    assert_eq!(ServerMessage::Event(done(1)).as_event(), Some(&done(1)));
    assert_eq!(ServerMessage::Reply(Reply::Ok).into_event(), Err(Reply::Ok));
    assert_eq!(ServerMessage::Event(done(1)).into_event(), Ok(done(1)));
}

#[test]
fn set_model_and_model_set_carry_optional_instance_and_keep_old_json_compatible() {
    let legacy_req: ClientRequest =
        serde_json::from_value(json!({ "op": "set-model", "thread": "t-1", "model": "sonnet" })).unwrap();
    assert_eq!(
        legacy_req,
        ClientRequest::SetModel {
            thread: "t-1".into(),
            model: "sonnet".into(),
            instance: None,
        }
    );
    assert_eq!(
        serde_json::to_value(&legacy_req).unwrap(),
        json!({ "op": "set-model", "thread": "t-1", "model": "sonnet" })
    );

    let moved_req = ClientRequest::SetModel {
        thread: "t-1".into(),
        model: "openai/gpt-5".into(),
        instance: Some("opencode".into()),
    };
    let moved_req_json = serde_json::to_value(&moved_req).unwrap();
    assert_eq!(
        moved_req_json,
        json!({
            "op": "set-model",
            "thread": "t-1",
            "model": "openai/gpt-5",
            "instance": "opencode"
        })
    );
    assert_eq!(
        serde_json::from_value::<ClientRequest>(moved_req_json).unwrap(),
        moved_req
    );

    let legacy_reply: ServerMessage =
        serde_json::from_value(json!({ "reply": "model-set", "thread": "t-1", "model": "sonnet" })).unwrap();
    assert_eq!(
        legacy_reply,
        ServerMessage::Reply(Reply::ModelSet {
            thread: "t-1".into(),
            model: "sonnet".into(),
            instance: None,
            harness_name: None,
            mode: None,
        })
    );
    assert_eq!(
        serde_json::to_value(&legacy_reply).unwrap(),
        json!({ "reply": "model-set", "thread": "t-1", "model": "sonnet" })
    );

    let moved_reply = ServerMessage::Reply(Reply::ModelSet {
        thread: "t-1".into(),
        model: "openai/gpt-5".into(),
        instance: Some("opencode".into()),
        harness_name: Some("OpenCode".into()),
        mode: Some("ask-first".into()),
    });
    let moved_reply_json = serde_json::to_value(&moved_reply).unwrap();
    assert_eq!(
        moved_reply_json,
        json!({
            "reply": "model-set",
            "thread": "t-1",
            "model": "openai/gpt-5",
            "instance": "opencode",
            "harness_name": "OpenCode",
            "mode": "ask-first"
        })
    );
    assert_eq!(
        serde_json::from_value::<ServerMessage>(moved_reply_json).unwrap(),
        moved_reply
    );
}

#[test]
fn thread_updated_distinguishes_absent_null_and_set_pending_move() {
    let pending = PendingMoveWire {
        from_instance: "claude-code".into(),
        from_harness_name: "Claude Code".into(),
        from_kind: Some(HarnessKind::ClaudeCode),
        from_accent: Some("#D97757".into()),
        from_model: Some("sonnet".into()),
        to_instance: "opencode".into(),
        to_harness_name: "OpenCode".into(),
        to_kind: Some(HarnessKind::OpenCode),
        to_accent: Some("#49D7E8".into()),
        to_model: Some("openai/gpt-5".into()),
        mode_changed_to: Some("ask-first".into()),
        pre_pending_mode: Some("accept-edits".into()),
    };

    let absent: ServerMessage = serde_json::from_value(json!({
        "event": "thread-updated",
        "thread": "t-1",
        "session_instance": "claude-code"
    }))
    .unwrap();
    assert_eq!(
        absent,
        ServerMessage::Event(Event::ThreadUpdated {
            thread: "t-1".into(),
            title: None,
            cwd: None,
            instance: None,
            session_instance: Some("claude-code".into()),
            harness_name: None,
            mode: None,
            access_source: None,
            model: None,
            effort: None,
            switches: None,
            pending_move: None,
            unread: None,
            titling: None,
        })
    );
    let absent_json = serde_json::to_value(&absent).unwrap();
    assert!(absent_json.get("pending_move").is_none());
    assert_eq!(absent_json["session_instance"], "claude-code");

    let cleared: ServerMessage = serde_json::from_value(json!({
        "event": "thread-updated",
        "thread": "t-1",
        "pending_move": null
    }))
    .unwrap();
    assert_eq!(
        cleared,
        ServerMessage::Event(Event::ThreadUpdated {
            thread: "t-1".into(),
            title: None,
            cwd: None,
            instance: None,
            session_instance: None,
            harness_name: None,
            mode: None,
            access_source: None,
            model: None,
            effort: None,
            switches: None,
            pending_move: Some(None),
            unread: None,
            titling: None,
        })
    );
    let cleared_json = serde_json::to_value(&cleared).unwrap();
    assert!(cleared_json.as_object().unwrap().contains_key("pending_move"));
    assert!(cleared_json["pending_move"].is_null());

    let set = ServerMessage::Event(Event::ThreadUpdated {
        thread: "t-1".into(),
        title: None,
        cwd: None,
        instance: Some("opencode".into()),
        session_instance: Some("claude-code".into()),
        harness_name: Some("OpenCode".into()),
        mode: Some("ask-first".into()),
        access_source: None,
        model: Some("openai/gpt-5".into()),
        effort: None,
        switches: None,
        pending_move: Some(Some(pending)),
        unread: None,
        titling: None,
    });
    let set_json = serde_json::to_value(&set).unwrap();
    assert_eq!(set_json["pending_move"]["from_instance"], "claude-code");
    assert_eq!(set_json["pending_move"]["to_instance"], "opencode");
    assert_eq!(set_json["pending_move"]["from_kind"], "claude-code");
    assert_eq!(set_json["pending_move"]["to_kind"], "opencode");
    assert_eq!(set_json["pending_move"]["mode_changed_to"], "ask-first");
    assert_eq!(set_json["pending_move"]["pre_pending_mode"], "accept-edits");
    assert_eq!(serde_json::from_value::<ServerMessage>(set_json).unwrap(), set);
}

#[test]
fn thread_moved_event_and_resumed_moves_roundtrip_and_keep_old_json_compatible() {
    let committed = ServerMessage::Event(Event::ThreadMoved {
        thread: "t-1".into(),
        moved: ThreadMoveWire {
            turn: 3,
            from_instance: "claude-code".into(),
            from_harness_name: "Claude Code".into(),
            from_kind: Some(HarnessKind::ClaudeCode),
            from_accent: Some("#D97757".into()),
            from_model: Some("sonnet".into()),
            to_instance: "opencode".into(),
            to_harness_name: "OpenCode".into(),
            to_kind: Some(HarnessKind::OpenCode),
            to_accent: Some("#49D7E8".into()),
            to_model: Some("openai/gpt-5".into()),
            mode_changed_to: Some("ask-first".into()),
            failed: false,
            error: None,
        },
    });
    let committed_json = serde_json::to_value(&committed).unwrap();
    assert_eq!(committed_json["event"], "thread-moved");
    assert_eq!(committed_json["thread"], "t-1");
    assert_eq!(committed_json["turn"], 3);
    assert_eq!(committed_json["from_instance"], "claude-code");
    assert_eq!(committed_json["to_instance"], "opencode");
    assert!(committed_json.get("failed").is_none());
    assert!(committed_json.get("error").is_none());
    assert_eq!(
        serde_json::from_value::<ServerMessage>(committed_json.clone()).unwrap(),
        committed
    );
    assert_eq!(ServerMessage::try_from_value(&committed_json).unwrap(), committed);
    assert_eq!(
        serde_json::from_str::<ServerMessage>(&serde_json::to_string(&committed).unwrap()).unwrap(),
        committed
    );

    let failed = ServerMessage::Event(Event::ThreadMoved {
        thread: "t-1".into(),
        moved: ThreadMoveWire {
            turn: 4,
            from_instance: "opencode".into(),
            from_harness_name: "OpenCode".into(),
            from_kind: Some(HarnessKind::OpenCode),
            from_accent: Some("#49D7E8".into()),
            from_model: Some("openai/gpt-5".into()),
            to_instance: "acp-1".into(),
            to_harness_name: "Local ACP".into(),
            to_kind: Some(HarnessKind::Acp),
            to_accent: Some("#6D8191".into()),
            to_model: None,
            mode_changed_to: None,
            failed: true,
            error: Some("harness failed to start".into()),
        },
    });
    let failed_json = serde_json::to_value(&failed).unwrap();
    assert_eq!(failed_json["failed"], true);
    assert_eq!(failed_json["error"], "harness failed to start");
    assert_eq!(serde_json::from_value::<ServerMessage>(failed_json).unwrap(), failed);

    let legacy_resumed: ResumedWire = serde_json::from_value(json!({
        "thread": "t-1",
        "title": "Old thread",
        "cwd": "/home/alice",
        "instance": "claude-code",
        "turns": []
    }))
    .unwrap();
    assert_eq!(legacy_resumed.session_instance, None);
    assert_eq!(legacy_resumed.pending_move, None);
    assert!(legacy_resumed.moves.is_empty());
    let legacy_resumed_json = serde_json::to_value(&legacy_resumed).unwrap();
    assert!(legacy_resumed_json.get("session_instance").is_none());
    assert!(legacy_resumed_json.get("pending_move").is_none());
    assert!(legacy_resumed_json.get("moves").is_none());

    let ServerMessage::Event(Event::ThreadMoved { moved: first_move, .. }) = committed else {
        panic!("expected thread-moved event");
    };
    let resumed_with_moves = ResumedWire {
        needs_history: false,
        current_turn: None,
        copy: None,
        side: None,
        fork: None,
        suggestion: None,
        parent: None,
        earlier_tasks: Vec::new(),
        thread: "t-1".into(),
        title: "Moved thread".into(),
        cwd: "/home/alice/work".into(),
        instance: Some("claude-code".into()),
        session_instance: Some("opencode".into()),
        harness_name: Some("Claude Code".into()),
        started: 100,
        updated: 200,
        working: false,
        mode: Some("ask-first".into()),
        access_source: None,
        model: Some("sonnet".into()),
        effort: None,
        switches: Default::default(),
        pending_move: Some(PendingMoveWire {
            from_instance: "opencode".into(),
            from_harness_name: "OpenCode".into(),
            from_kind: Some(HarnessKind::OpenCode),
            from_accent: Some("#49D7E8".into()),
            from_model: Some("openai/gpt-5".into()),
            to_instance: "claude-code".into(),
            to_harness_name: "Claude Code".into(),
            to_kind: Some(HarnessKind::ClaudeCode),
            to_accent: Some("#D97757".into()),
            to_model: Some("sonnet".into()),
            mode_changed_to: None,
            pre_pending_mode: None,
        }),
        moves: vec![first_move],
        turns: Vec::new(),
        seq: 0,
        more: false,
    };
    let resumed_json = serde_json::to_value(&resumed_with_moves).unwrap();
    assert_eq!(resumed_json["session_instance"], "opencode");
    assert_eq!(resumed_json["pending_move"]["to_instance"], "claude-code");
    assert_eq!(resumed_json["moves"].as_array().unwrap().len(), 1);
    assert_eq!(
        serde_json::from_value::<ResumedWire>(resumed_json).unwrap(),
        resumed_with_moves
    );

    let tolerant: ResumedWire = serde_json::from_value(json!({
        "thread": "t-1",
        "moves": [
            { "broken": true },
            { "turn": 2, "from_instance": "a", "to_instance": "b" }
        ]
    }))
    .unwrap();
    assert_eq!(tolerant.moves.len(), 1);
    assert_eq!(tolerant.moves[0].turn, 2);
    assert_eq!(tolerant.moves[0].from_harness_name, "");
    assert!(!tolerant.moves[0].failed);
}

#[test]
fn each_text_a_cut_names_is_found_and_none_it_does_not() {
    let mut turn: TurnWire = serde_json::from_value(json!({
        "turn": 1,
        "message": "m",
        "answer": "a",
        "acts": [{ "act": "act-1", "detail": "act detail" }],
        "subagents": [{
            "subagent": "sub-1",
            "messages": [{ "role": "prompt", "text": "p" }, { "role": "answer", "text": "s" }],
            "acts": [{ "act": "act-2", "detail": "sub detail" }]
        }]
    }))
    .unwrap();
    let name = |text, act, subagent, index| TextName {
        text,
        act,
        thought: None,
        subagent,
        index,
    };
    for (named, expected) in [
        (name(TurnText::Message, None, None, None), Some("m")),
        (name(TurnText::Answer, None, None, None), Some("a")),
        (name(TurnText::Act, Some("act-1"), None, None), Some("act detail")),
        (name(TurnText::SubagentMessage, None, Some("sub-1"), Some(1)), Some("s")),
        (
            name(TurnText::SubagentAct, Some("act-2"), Some("sub-1"), None),
            Some("sub detail"),
        ),
        (name(TurnText::Act, Some("act-9"), None, None), None),
        (name(TurnText::SubagentMessage, None, Some("sub-1"), Some(5)), None),
        (name(TurnText::SubagentAct, Some("act-1"), Some("sub-1"), None), None),
        (name(TurnText::Other, None, None, None), None),
    ] {
        assert_eq!(turn.text(named), expected, "{named:?}");
        assert_eq!(turn.text_mut(named).map(|text| text.as_str()), expected, "{named:?}");
    }
    turn.text_mut(name(TurnText::SubagentMessage, None, Some("sub-1"), Some(1)))
        .unwrap()
        .push_str(" more");
    assert_eq!(turn.subagents[0].messages[1].text, "s more");
}

#[test]
fn old_thread_records_need_no_task_fields_and_task_events_share_the_turn_summary() {
    let old: ResumedWire = serde_json::from_value(json!({
        "thread":"parent","turns":[{"turn":3,"message":"Look"}]
    }))
    .unwrap();
    assert!(old.parent.is_none() && old.earlier_tasks.is_empty() && old.turns[0].tasks.is_empty());
    let plain = serde_json::to_value(old).unwrap();
    assert!(plain.get("parent").is_none() && plain.get("earlier_tasks").is_none());
    assert!(plain["turns"][0].get("tasks").is_none());
    let listed: ThreadSummary = serde_json::from_value(json!({"thread":"parent"})).unwrap();
    assert!(listed.parent.is_none());
    assert!(serde_json::to_value(listed).unwrap().get("parent").is_none());

    let summary = json!({
        "access":"commands","mode":"read-only+never",
        "id":"check","group":"review","turn":3,"position":0,"state":"working",
        "instance":"work","model":"example","started":1,"child":{"thread":"child","turn":1}
    });
    let event = json!({"event":"task","thread":"parent","task":summary});
    let ServerMessage::Event(Event::Task { thread, task }) = ServerMessage::try_from_value(&event).unwrap() else {
        panic!("missing task event");
    };
    let turn: TurnWire = serde_json::from_value(json!({"turn":3,"message":"Look","tasks":[summary]})).unwrap();
    assert_eq!(thread, "parent");
    assert_eq!(turn.tasks, vec![*task]);
    assert_eq!(serde_json::to_value(&turn.tasks[0]).unwrap(), summary);
    let mut named = summary;
    named["group_purpose"] = json!("Reviewing the change");
    named["purpose"] = json!("Checking recovery");
    let event = json!({"event":"task","thread":"parent","task":named});
    let ServerMessage::Event(Event::Task { task, .. }) = ServerMessage::try_from_value(&event).unwrap() else {
        panic!("missing named task");
    };
    assert_eq!(serde_json::to_value(task).unwrap(), named);
}

#[test]
fn each_turn_names_a_changed_file_once_with_its_own_attribution() {
    let mut row: ProjectVersion = serde_json::from_value(json!({
        "task":"check","name":"Short","assigned":"done","child":{"thread":"child","turn":1},
        "copy":{"copy_id":"c-one","copy_path":"/copies/c-one","copy_source":"/work/Book"},
        "alternative":{"project":"book","source_identity":"original","working_identity":"own",
            "basis":"common","observed":1,"decision":0},
        "changes":{"unattributed":["book.txt"],"unattributed_count":1,"alone":true},
        "latest":{"turn":1,"outcome":"done","reported":["cover"],"unattributed":["book.txt"],"comparison":"complete","omitted":0}
    })).unwrap();
    assert!(row.earlier_changes().is_none());
    assert_eq!(
        row.latest_files().collect::<Vec<_>>(),
        [("Reported", "cover"), ("Changed", "book.txt")]
    );
    row.latest.as_mut().unwrap().turn += 1;
    assert_eq!(
        row.earlier_changes().unwrap().changed().as_deref(),
        Some("Changed book.txt.")
    );
    assert_eq!(
        row.latest_files().last(),
        Some(("Changed by an unknown author", "book.txt"))
    );
    row.latest = None;
    assert!(row.earlier_changes().is_some());
    assert_eq!(row.latest_files().count(), 0);
}

#[test]
fn a_chosen_version_is_current_only_for_the_same_finished_turn_and_working_files() {
    let alternative = json!({"project":"book","source_identity":"original","working_identity":"own",
        "basis":"common","observed":1,"decision":2,"chosen":{"turn":2,"outcome":"done","revision":"edited","at":4}});
    let row = json!({"task":"check","name":"Short","assigned":"done","child":{"thread":"child","turn":1},
        "copy":{"copy_id":"c-one","copy_path":"/copies/c-one","copy_source":"/work/Book"},
        "alternative":alternative,"revision":"edited",
        "latest":{"turn":2,"outcome":"done","reported":["text"],"unattributed":[],"comparison":"complete","omitted":0}});
    let version = |frame: &Value| serde_json::from_value::<ProjectVersion>(frame.clone()).unwrap();
    let current = version(&row);
    assert_eq!(serde_json::to_value(&current).unwrap(), row);
    assert!(current.can_choose() && current.chosen_and_current());
    for (assignment, same, later) in [
        ("done", true, true),
        ("failed", false, true),
        ("stopped", false, true),
        ("interrupted", false, true),
        ("starting", false, false),
        ("working", false, false),
        ("refused", false, false),
        ("unknown", false, false),
    ] {
        for (assigned_turn, eligible) in [(1, later), (2, same), (3, false)] {
            let mut other = row.clone();
            other["assigned"] = json!(assignment);
            other["child"]["turn"] = json!(assigned_turn);
            let version = version(&other);
            assert_eq!(version.can_choose(), eligible, "{other}");
            assert_eq!(version.chosen_and_current(), eligible, "{other}");
        }
    }
    for (key, value) in [
        ("revision", json!("later")),
        ("turn", json!(3)),
        ("outcome", json!("failed")),
        ("outcome", json!("interrupted")),
        ("outcome", json!("working")),
        ("blocked", json!("Copy in use")),
        ("copy_removed", json!(true)),
        ("latest", Value::Null),
    ] {
        let mut other = row.clone();
        match key {
            "turn" | "outcome" => other["latest"][key] = value,
            "copy_removed" => other["copy"][key] = value,
            _ => other[key] = value,
        }
        let changed = version(&other);
        assert!(!changed.chosen_and_current(), "{other}");
        assert_eq!(changed.can_choose(), matches!(key, "turn" | "revision"), "{other}");
        assert_eq!(changed.alternative.chosen, current.alternative.chosen);
    }
}

#[test]
fn a_late_assignment_update_cannot_remove_or_restore_a_choice() {
    let task = |decision: u64, chosen: bool| {
        let mut wire = json!({
            "access":"parent","mode":"full-access","id":"check","group":"review","turn":3,"position":0,"state":"done","ended":2,
            "instance":"work","model":"example","started":1,"child":{"thread":"child","turn":1},
            "copy":{"copy_id":"c-one","copy_path":"/copies/c-one","copy_source":"/work/Book",
                "alternative":{"project":"book","source_identity":"original","working_identity":"own","basis":"common",
                               "observed":1,"decision":decision}}
        });
        if chosen {
            wire["copy"]["alternative"]["chosen"] = json!({"turn":1,"outcome":"done","revision":"edited","at":2});
        }
        serde_json::from_value::<TaskSummary>(wire).unwrap()
    };
    let original = task(0, false);
    let chosen = task(1, true);
    let cleared = task(2, false);
    assert!(chosen.supersedes(&original));
    assert!(cleared.supersedes(&chosen));
    let mut late = chosen.clone();
    late.mode = "ask-first".into();
    assert!(!late.supersedes(&cleared));
    late.copy = None;
    assert!(!late.supersedes(&chosen));
}

#[test]
fn finished_task_removal_reaches_the_drawer_and_no_late_event_restores_the_copy() {
    let frame = json!({
        "access":"parent","mode":"full-access","id":"check","group":"review","turn":3,"position":0,"state":"done","ended":2,
        "instance":"work","model":"example","started":1,"child":{"thread":"child","turn":1},
        "copy":{"copy_id":"c-one","copy_path":"/state/copies/c-one","copy_source":"/work/Book"}
    });
    let task = |value: &Value| serde_json::from_value::<TaskSummary>(value.clone()).unwrap();
    let kept = task(&frame);
    let mut gone = frame.clone();
    gone["copy"]["copy_removed"] = json!(true);
    let removed = task(&gone);
    assert!(removed.supersedes(&kept));
    assert!(!removed.supersedes(&removed));
    assert!(!kept.supersedes(&removed));
    let mut updated = removed.clone();
    updated.mode = "ask-first".into();
    assert!(updated.supersedes(&removed));
    for copy in [frame["copy"].clone(), Value::Null] {
        let mut stale = frame.clone();
        stale["mode"] = json!("ask-first");
        stale["copy"] = copy;
        assert!(!task(&stale).supersedes(&removed));
    }
    gone["copy"]["copy_id"] = json!("c-other");
    assert!(!task(&gone).supersedes(&kept));
}

#[test]
fn promotion_updates_a_finished_summary_without_allowing_a_late_event_to_reattach_it() {
    let original: TaskSummary = serde_json::from_value(json!({
        "access":"files-only","mode":"read-only+never","id":"check","group":"review","turn":3,"position":0,"state":"done","ended":2,
        "instance":"work","model":"example","started":1,"child":{"thread":"child","turn":1}
    }))
    .unwrap();
    let mut independent = original.clone();
    independent.independent = true;
    assert!(independent.supersedes(&original));
    assert!(!original.supersedes(&independent));
    assert!(!independent.supersedes(&independent));
    let mut deleted = original.clone();
    deleted.child = None;
    assert!(deleted.supersedes(&independent));
    assert!(!independent.supersedes(&deleted));
    let mut stale = independent.clone();
    stale.state = TaskState::Working;
    stale.ended = None;
    assert!(!stale.supersedes(&original));
    assert!(independent.supersedes(&stale));
}

#[test]
fn the_question_before_independence_says_when_a_child_keeps_its_access_and_when_it_gets_less() {
    for access in DelegateAccess::ALL {
        let source: TaskParent = serde_json::from_value(json!({
            "thread":"parent","turn":1,"group":"check","task":"test","access":access
        }))
        .unwrap();
        let said = source.promotion_explanation(false);
        assert!(!said.contains("gave work to"), "{access:?}: {said}");
        assert_eq!(
            source.promotion_explanation(true),
            format!("{said} The threads it gave work to go with it.")
        );
        let ordinary = access == DelegateAccess::Parent;
        assert_eq!(said.contains("same read-only access"), !ordinary, "{access:?}: {said}");
        for promise in [
            "keep the access it has now, unless Lever can’t compare it with the parent’s access or keep to both",
            "In that case it asks first, and a Codex thread only reads, until you pick another mode",
        ] {
            assert_eq!(said.contains(promise), ordinary, "{access:?}: {said}");
        }
    }
}

#[test]
fn what_lever_learns_of_a_task_after_it_ended_reaches_the_person() {
    let ended: TaskSummary = serde_json::from_value(json!({
        "id":"check","group":"review","turn":3,"position":0,"state":"done","ended":2,"access":"parent","mode":"full-access",
        "instance":"work","model":"example","started":1,"child":{"thread":"child","turn":1}
    }))
    .unwrap();
    let mut changed = ended.clone();
    changed.changes = serde_json::from_value(json!({"unattributed":["Cargo.lock"],"unattributed_count":1})).unwrap();
    let mut shared = ended.clone();
    shared.overlaps = serde_json::from_value(json!([
        {"thread":"other","evidence":"unattributed","files":["Cargo.lock"],"count":1}
    ]))
    .unwrap();
    let mut lowered = ended.clone();
    lowered.mode = "ask-first".into();
    for (before, after) in [
        (&ended, &changed),
        (&changed, &shared),
        (&shared, &lowered),
        (&lowered, &ended),
    ] {
        assert!(after.supersedes(before));
        assert!(!after.supersedes(after));
        let mut stale = after.clone();
        stale.state = TaskState::Working;
        stale.ended = None;
        assert!(!stale.supersedes(before));
        let mut stopped = before.clone();
        stopped.group_stopped = true;
        assert!(!after.supersedes(&stopped));
        let mut gone = before.clone();
        gone.child = None;
        assert!(!after.supersedes(&gone));
    }
}

#[test]
fn a_group_stop_preserves_outcomes_and_cannot_be_undone_by_a_late_event() {
    let mut member: TaskSummary = serde_json::from_value(json!({
        "access":"files-only","mode":"read-only+never","id":"check","group":"review","turn":3,"position":0,"state":"working",
        "instance":"work","model":"example","started":1,"child":{"thread":"child","turn":1}
    }))
    .unwrap();
    for state in [
        "starting",
        "working",
        "done",
        "failed",
        "stopped",
        "interrupted",
        "refused",
    ] {
        member.state = TaskState::from(state.to_string());
        member.ended = (!member.state.is_active()).then_some(2);
        for independent in [false, true] {
            member.independent = independent;
            assert_eq!(member.can_stop_group(), member.state.is_active() && !independent);
            let mut stopped = member.clone();
            stopped.group_stopped = true;
            assert!(stopped.supersedes(&member));
            assert!(!member.supersedes(&stopped));
            assert!(!stopped.can_stop_group());
            let expected = if member.can_stop_group() {
                "Stopping group"
            } else {
                "Group stopped"
            };
            assert_eq!(
                TaskSummary::group_status(std::slice::from_ref(&stopped)),
                Some(expected)
            );
            for (return_pending, group_work_pending) in [(true, false), (false, true)] {
                let pending = TaskSummary {
                    return_pending,
                    group_work_pending,
                    ..member.clone()
                };
                assert!(pending.can_stop_group());
                assert!(pending.supersedes(&member));
                assert!(member.supersedes(&pending));
                assert!(stopped.supersedes(&pending));
                assert!(!pending.supersedes(&stopped));
                let conflicting = TaskSummary {
                    group_stopped: true,
                    ..pending.clone()
                };
                assert!(!conflicting.supersedes(&pending));
                if !member.state.is_active() {
                    let mut stale = stopped.clone();
                    stale.state = TaskState::Working;
                    assert!(!stale.supersedes(&pending));
                }
            }
        }
    }
}

#[test]
fn project_copy_choices_default_to_current_work_and_refuse_ambiguous_requests() {
    let mut frame = json!({"op":"create-project-copy","project":"p-book","key":"draft"});
    let request = serde_json::from_value::<ClientRequest>(frame.clone()).unwrap();
    let ClientRequest::CreateProjectCopy(choice) = request else {
        panic!("expected a copy request");
    };
    assert_eq!(choice.start, CopyStart::Current);
    assert!(choice.folder.is_none() && choice.branch.is_none() && choice.exclude.is_empty());
    for start in [
        json!("current"),
        json!({"branch":"next"}),
        json!({"revision":"HEAD"}),
        json!("remote-default"),
    ] {
        frame["start"] = start;
        let read = serde_json::from_value::<ClientRequest>(frame.clone()).unwrap();
        assert_eq!(serde_json::to_value(&read).unwrap(), frame);
    }
    for start in [
        json!({"branch":"next","revision":"HEAD"}),
        json!("unknown"),
        json!(null),
    ] {
        frame["start"] = start;
        assert!(serde_json::from_value::<ClientRequest>(frame.clone()).is_err());
    }
    frame["start"] = json!("current");
    for key in ["cwd", "destination", "run", "setup", "thread"] {
        frame[key] = json!("unused");
        assert!(serde_json::from_value::<ClientRequest>(frame.clone()).is_err());
        frame.as_object_mut().unwrap().remove(key);
    }
}

#[test]
fn thoughts_compactions_act_output_and_task_previews_roundtrip_and_stay_optional_on_old_records() {
    let old_turn: TurnWire = serde_json::from_value(json!({
        "turn": 1,
        "message": "hello",
        "answer": "world"
    }))
    .unwrap();
    assert!(old_turn.thoughts.is_empty());
    assert!(old_turn.compactions.is_empty());
    let serialized = serde_json::to_value(&old_turn).unwrap();
    assert!(serialized.get("thoughts").is_none());
    assert!(serialized.get("compactions").is_none());

    let mut turn: TurnWire = serde_json::from_value(json!({
        "turn": 2,
        "message": "check",
        "answer": "done",
        "thoughts": [{ "thought": "th-1", "text": "Inspecting module", "at": 0 }],
        "compactions": [{ "compaction": "cmp-1", "state": "completed", "started": 10, "ended": 12, "at": 4 }],
        "tasks": [{
            "access": "files-only",
            "mode": "read-only+never",
            "id": "task-1",
            "group": "g-1",
            "turn": 2,
            "position": 0,
            "state": "done",
            "instance": "codex",
            "model": "gpt",
            "started": 10,
            "ended": 20,
            "excerpt": "Score: 9/10. Ready to merge."
        }]
    }))
    .unwrap();
    assert_eq!(turn.thoughts.len(), 1);
    assert_eq!(turn.compactions.len(), 1);
    assert_eq!(turn.compactions[0].state, CompactionState::Completed);
    assert_eq!(turn.tasks[0].excerpt.as_deref(), Some("Score: 9/10. Ready to merge."));
    assert!(turn.tasks[0].activity.is_none());

    let thought_name = TextName {
        text: TurnText::Thought,
        act: None,
        thought: Some("th-1"),
        subagent: None,
        index: None,
    };
    assert_eq!(turn.text(thought_name), Some("Inspecting module"));
    turn.text_mut(thought_name).unwrap().push_str(" carefully");
    assert_eq!(turn.thoughts[0].text, "Inspecting module carefully");

    for raw in [
        json!({"event":"thought","thread":"t-1","turn":2,"thought":"th-1","text":"Thinking","at":0}),
        json!({"event":"act-output","thread":"t-1","turn":2,"act":"act-1","text":"line 1\n"}),
        json!({"event":"compaction","thread":"t-1","turn":2,"compaction":"cmp-1","state":"in-progress","started":10,"at":0}),
    ] {
        let ev: Event = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(serde_json::to_value(ev).unwrap(), raw);
    }

    let mut active_task = turn.tasks[0].clone();
    active_task.state = TaskState::Working;
    active_task.ended = None;
    active_task.excerpt = None;
    active_task.activity = Some("Running tests".into());
    let mut updated_task = active_task.clone();
    updated_task.activity = Some("Checking diff".into());
    assert!(updated_task.supersedes(&active_task));
}

#[test]
fn generated_previews_belong_to_the_act_and_launch_by_id_only() {
    let mut act = json!({
        "event":"act", "thread":"t-1", "turn":2, "act":"act-3", "kind":TOOL_GENERATE_IMAGE,
        "title":"Generate image", "state":"done", "at":7, "order":3
    });
    let ordinary: Event = serde_json::from_value(act.clone()).unwrap();
    assert_eq!(serde_json::to_value(ordinary).unwrap(), act);
    for source in [json!({"provider":"Example"}), json!({"harness":"Example"})] {
        act["generated_image"] = json!({
            "id":"image-4", "width":1200, "height":600, "mime_type":"image/webp",
            "source":source, "model":"Art", "thumbnail_base64":"cG5n"
        });
        let with_image: Event = serde_json::from_value(act.clone()).unwrap();
        assert_eq!(serde_json::to_value(with_image).unwrap(), act);
    }
    for target in ["viewer", "files"] {
        let mut request = json!({"op":"open-generated-image","thread":"t-1","id":"image-4","target":target});
        let typed: ClientRequest = serde_json::from_value(request.clone()).unwrap();
        assert_eq!(serde_json::to_value(typed).unwrap(), request);
        request["path"] = json!("/arbitrary.png");
        assert!(serde_json::from_value::<ClientRequest>(request).is_err());
    }
    for status in ["opened", "missing", "changed", "unavailable"] {
        let reply = json!({"reply":"generated-image-launch","thread":"t-1","id":"image-4","status":status});
        let typed: Reply = serde_json::from_value(reply.clone()).unwrap();
        assert_eq!(serde_json::to_value(typed).unwrap(), reply);
    }
}

#[test]
fn viewed_pictures_belong_to_the_act_and_are_read_and_opened_by_id_only() {
    let mut act = json!({
        "event":"subagent-act", "thread":"t-1", "turn":2, "subagent":"sub-1", "act":"act-3", "kind":"read",
        "title":"View image", "state":"done", "order":3
    });
    let ordinary: Event = serde_json::from_value(act.clone()).unwrap();
    assert_eq!(serde_json::to_value(ordinary).unwrap(), act);
    act["viewed_images"] = json!([
        {"id":"viewed-1", "name":"shot.png", "width":1200, "height":600, "thumbnail_base64":"cG5n"},
        {"id":"viewed-2", "width":12, "height":6, "thumbnail_base64":""}
    ]);
    let with_pictures: Event = serde_json::from_value(act.clone()).unwrap();
    assert_eq!(serde_json::to_value(with_pictures).unwrap(), act);
    for op in ["read-viewed-image", "open-viewed-image"] {
        let mut request = json!({"op":op,"thread":"t-1","id":"viewed-1"});
        let typed: ClientRequest = serde_json::from_value(request.clone()).unwrap();
        assert_eq!(serde_json::to_value(typed).unwrap(), request);
        request["path"] = json!("/arbitrary.png");
        assert!(serde_json::from_value::<ClientRequest>(request).is_err());
    }
    for copy in [
        json!({"state":"kept","width":1200,"height":600,"data_base64":"cG5n"}),
        json!({"state":"removed"}),
        json!({"state":"unavailable"}),
    ] {
        let reply = json!({"reply":"viewed-image","thread":"t-1","id":"viewed-1","copy":copy,"original":true});
        let typed: Reply = serde_json::from_value(reply.clone()).unwrap();
        assert_eq!(serde_json::to_value(typed).unwrap(), reply);
    }
    let reply = json!({"reply":"viewed-image-launch","thread":"t-1","id":"viewed-1","status":"changed"});
    let typed: Reply = serde_json::from_value(reply.clone()).unwrap();
    assert_eq!(serde_json::to_value(typed).unwrap(), reply);
}

#[test]
fn videos_belong_to_the_text_that_embeds_them_and_open_by_id_only() {
    let bare = json!({"id":"video-1", "at":14, "name":"demo.webm"});
    let mut with_still = bare.clone();
    with_still["still"] = json!({"width":640, "height":360, "png_base64":"cG5n"});
    for video in [bare.clone(), with_still.clone()] {
        for event in [
            json!({"event":"video","thread":"t-1","turn":2,"video":video}),
            json!({"event":"video","thread":"t-1","turn":2,"subagent":"sub-1","index":1,"video":video}),
        ] {
            let typed: Event = serde_json::from_value(event.clone()).unwrap();
            assert!(matches!(typed, Event::Video { .. }));
            assert_eq!(serde_json::to_value(typed).unwrap(), event);
        }
        let mut with_path = video.clone();
        with_path["path"] = json!("/home/alex/demo.webm");
        assert!(serde_json::from_value::<VideoWire>(with_path).is_err());
    }

    let message = json!({"role":"answer", "text":"Here it is.\n\n![Demo](/a/demo.webm)", "videos":[with_still, bare]});
    let typed: SubagentMessage = serde_json::from_value(message.clone()).unwrap();
    assert_eq!(serde_json::to_value(typed).unwrap(), message);
    for plain in [
        json!({"role":"answer", "text":"Nothing to show."}),
        json!({"role":"prompt", "text":"Look again.", "order":4}),
    ] {
        let typed: SubagentMessage = serde_json::from_value(plain.clone()).unwrap();
        assert_eq!(serde_json::to_value(typed).unwrap(), plain);
        let mut event = plain;
        event["event"] = json!("subagent-text");
        event["thread"] = json!("t-1");
        event["turn"] = json!(1);
        event["subagent"] = json!("sub-1");
        let typed: Event = serde_json::from_value(event.clone()).unwrap();
        assert!(matches!(&typed, Event::SubagentText { seq, .. } if *seq == event["order"].as_u64()));
        assert_eq!(serde_json::to_value(typed).unwrap(), event);
    }

    let turn: TurnWire =
        serde_json::from_value(json!({"turn":1, "message":"Record it", "answer":"Done.", "videos":[with_still]}))
            .unwrap();
    assert_eq!(turn.videos[0].still.as_ref().unwrap().width, 640);
    let encoded = serde_json::to_value(&turn).unwrap();
    assert_eq!(encoded["videos"], json!([with_still]));
    assert_eq!(serde_json::from_value::<TurnWire>(encoded).unwrap(), turn);
    let older: TurnWire = serde_json::from_value(json!({"turn":1, "message":"Hello", "answer":"Hi."})).unwrap();
    assert!(older.videos.is_empty());
    assert!(serde_json::to_value(older).unwrap().get("videos").is_none());

    let mut request = json!({"op":"open-video","thread":"t-1","id":"video-1"});
    let typed: ClientRequest = serde_json::from_value(request.clone()).unwrap();
    assert_eq!(serde_json::to_value(typed).unwrap(), request);
    request["path"] = json!("/arbitrary.mp4");
    assert!(serde_json::from_value::<ClientRequest>(request).is_err());
    for status in ["opened", "missing", "changed", "unavailable"] {
        let reply = json!({"reply":"video-launch","thread":"t-1","id":"video-1","status":status});
        let typed: Reply = serde_json::from_value(reply.clone()).unwrap();
        assert!(matches!(typed, Reply::VideoLaunch(_)));
        assert_eq!(serde_json::to_value(typed).unwrap(), reply);
    }
}

#[test]
fn a_task_tells_whether_its_copy_is_made_and_why_it_has_one() {
    let mut row = serde_json::to_value(held_assignment()).unwrap();
    assert!(row.get("copy").is_none());
    let place = json!({"copy_id":"c-1","copy_path":"/copies/c-1","copy_source":"/work","copy_branch":"lever/one"});
    let why = json!({"why":"This project starts work in copies."});
    let both = json!({"copy_id":"c-1","copy_path":"/copies/c-1","copy_source":"/work","why":"It was asked for."});
    for (saved, made, chosen) in [
        (place, true, false),
        (why, false, true),
        (both, true, true),
        (json!({}), false, false),
    ] {
        row["copy"] = saved.clone();
        let task: TaskSummary = serde_json::from_value(row.clone()).unwrap();
        let copy = task.copy.as_ref().unwrap();
        assert_eq!((copy.made.is_some(), copy.why.is_some()), (made, chosen), "{saved}");
        assert_eq!(serde_json::to_value(&task).unwrap()["copy"], saved);
    }
}

#[test]
fn only_an_ended_task_whose_every_known_change_is_in_its_copy_says_so() {
    let made = json!({"copy_id":"c-1","copy_path":"/copies/c-1","copy_source":"/work"});
    let why = json!({"why":"This project starts work in copies."});
    let copies = [json!({"copy":made}), json!({"copy":why}), json!({})];
    let reported = |files: &[&str]| json!({"changes":{"reported":files,"reported_count":files.len()}});
    let unsure = json!({"changes":{"unattributed":["Cargo.lock"],"unattributed_count":1}});
    let overlap = |evidence: &str, file: &str| json!({"overlaps":[{"thread":"t-2","evidence":evidence,"files":[file],"count":1}]});
    let joined = |parts: &[&Value]| {
        let mut row = serde_json::to_value(held_assignment()).unwrap();
        let fields = parts.iter().flat_map(|part| part.as_object().unwrap().clone());
        row.as_object_mut().unwrap().extend(fields);
        row
    };
    let counted = |mut row: Value, count: &str| {
        let named = row.pointer_mut(count).unwrap();
        *named = json!(named.as_u64().unwrap() + 1);
        row
    };
    let both = |evidence| {
        let mut both = reported(&["worker.py"]);
        both["overlaps"] = overlap(evidence, "/work/a.py")["overlaps"].take();
        both
    };
    for (changes, inside) in [
        (json!({}), false),
        (reported(&["worker.py"]), true),
        (reported(&["/work/worker.py"]), false),
        (unsure.clone(), true),
        (reported(&["/tmp/notes.md", "worker.py"]), false),
        (overlap("reported", "worker.py"), true),
        (overlap("unattributed", "worker.py"), true),
        (overlap("expected", "worker.py"), false),
        (overlap("reported", "/work/worker.py"), false),
        (both("unattributed"), false),
        (both("expected"), true),
        (counted(reported(&["worker.py"]), "/changes/reported_count"), false),
        (counted(unsure, "/changes/unattributed_count"), false),
        (counted(overlap("reported", "worker.py"), "/overlaps/0/count"), false),
    ] {
        for copy in &copies {
            for state in ["working", "done", "failed", "stopped", "interrupted"] {
                let row = joined(&[&json!({"state":state}), copy, &changes]);
                let task: TaskSummary = serde_json::from_value(row.clone()).unwrap();
                let expected = inside && copy == &copies[0] && state != "working";
                assert_eq!(task.only_in_its_copy().is_some(), expected, "{row}");
            }
        }
    }
}

fn held_assignment() -> TaskSummary {
    serde_json::from_value(json!({
        "access":"files-only","mode":"read-only+never","id":"check","group":"review","turn":3,"position":0,"state":"interrupted","ended":2,
        "instance":"work","model":"example","started":1,"child":{"thread":"child","turn":1},
        "recovery":{"state":"unsent","revision":2}
    }))
    .unwrap()
}

#[test]
fn a_saved_copy_id_is_a_reason_to_check_availability_before_using_it() {
    let mut copy = TaskSystemCopy {
        state: SystemCopyState::Ready,
        owner: Some("child".into()),
        ended: true,
        ..Default::default()
    };
    let steps = |copy: &TaskSystemCopy| copy.details().into_iter().skip(1).collect::<Vec<_>>();
    assert_eq!(steps(&copy), ["Check for a copy with crowbar system-copy list"]);
    copy.id = Some("c-12345678".into());
    assert_eq!(
        steps(&copy),
        [
            "Check if it’s still available with crowbar system-copy list",
            "Review changes with crowbar system-copy changes c-12345678",
            "Discard the copy with crowbar system-copy discard c-12345678",
        ]
    );
    copy.ended = false;
    assert!(steps(&copy).is_empty());
    copy.ended = true;
    copy.state = SystemCopyState::Missing;
    assert!(steps(&copy).is_empty());
}

#[test]
fn only_an_unsent_experiment_without_a_selection_or_history_may_resume() {
    use RecoveryAction::{Resume, ResumeRemaining, ReturnResults, SendAgain};
    use SystemCopyState as State;
    for state in [
        State::Preparing,
        State::Ready,
        State::Waiting,
        State::Running,
        State::Comparing,
        State::Selecting,
        State::Asking,
        State::Checking,
        State::Applying,
        State::Applied,
        State::Partial,
        State::NotApplied,
        State::Undone,
        State::ChangedSince,
        State::Stopped,
        State::Missing,
        State::Refused,
        State::Stale,
        State::Failed,
        State::Unavailable,
        State::Interrupted,
    ] {
        for flags in 0..32 {
            let mut task = held_assignment();
            if flags & 1 != 0 {
                task.recovery.as_mut().unwrap().state = RecoveryState::Uncertain;
            }
            let mut copy = TaskSystemCopy {
                state,
                owner: Some(if flags & 2 == 0 { "child" } else { "other" }.into()),
                id: Some("c-12345678".into()),
                ended: true,
                ..Default::default()
            };
            if flags & 4 != 0 {
                copy.selected.push("/etc/motd".into());
            }
            if flags & 8 != 0 {
                copy.pending_record = Some("a-12345678".into());
            }
            if flags & 16 != 0 {
                copy.applied.push(SystemCopyApplication::default());
            }
            task.system_copy = Some(Box::new(copy));
            let allowed = flags == 0 && matches!(state, State::Preparing | State::Ready);
            let request = |action: RecoveryAction| action.request("parent", std::slice::from_ref(&task));
            assert_eq!(
                request(Resume { task: task.id.clone() }).is_some(),
                allowed,
                "{state:?} {flags}"
            );
            assert_eq!(request(ResumeRemaining {}).is_some(), allowed, "{state:?} {flags}");
            assert!(request(SendAgain { task: task.id.clone() }).is_none());
            assert!(request(ReturnResults {}).is_some());
            assert_eq!(RecoveryAction::for_task(&task).is_some(), allowed);
        }
    }
}

#[test]
fn group_pause_keeps_a_running_delegate_visible_after_the_middle_turn_ends() {
    let task = TaskSummary {
        state: TaskState::Working,
        ended: None,
        recovery: None,
        pause: Some(TaskPause {
            revision: 1,
            state: PauseState::Paused,
            inherited: false,
        }),
        delegates: Some(TaskDelegates {
            working: 1,
            awaited: true,
            ..TaskDelegates::default()
        }),
        ..held_assignment()
    };
    assert_eq!(task.delegates_status().as_deref(), Some("Waiting for 1 delegate"));
    assert_eq!(TaskSummary::group_status(&[task]), Some("New starts paused"));
}

#[test]
fn group_pause_keeps_desktop_work_visible_beside_the_saved_outcome() {
    for (state, label) in [
        (TaskState::Done, "Done"),
        (TaskState::Interrupted, "Interrupted"),
        (TaskState::Failed, "Failed"),
    ] {
        let mut task = TaskSummary {
            state,
            recovery: None,
            pause: Some(TaskPause {
                revision: 1,
                state: PauseState::Paused,
                inherited: false,
            }),
            ..held_assignment()
        };
        for (step, detail) in [
            (PauseState::Desktop, Some("Answer on the desktop")),
            (PauseState::Unsupported, Some("This turn can’t pause")),
            (PauseState::Finishing, Some("Finishing an operation")),
            (PauseState::Paused, None),
        ] {
            let previous = task.clone();
            task.pause.as_mut().unwrap().state = step;
            assert!(task.supersedes(&previous));
            let expected = detail.map(|detail| format!("{label} · {detail}"));
            assert_eq!(task.pause_status(), expected.as_deref());
            let heading = if detail.is_some() {
                "New starts paused"
            } else {
                "Group paused"
            };
            assert_eq!(TaskSummary::group_status(std::slice::from_ref(&task)), Some(heading));
        }
        let previous = task.clone();
        task.waiting = true;
        task.pause.as_mut().unwrap().state = PauseState::Waiting;
        assert!(task.supersedes(&previous));
        assert_eq!(task.pause_status(), Some("Paused · Resume the group to answer"));
        assert_eq!(
            TaskSummary::group_status(std::slice::from_ref(&task)),
            Some("Group paused")
        );
        task.pause.as_mut().unwrap().inherited = true;
        assert_eq!(task.pause_status(), Some("Paused · Resume the parent group to answer"));
        assert_eq!(TaskSummary::group_status(&[task]), Some("Paused by a parent group"));
    }
}

#[test]
fn group_controls_require_one_current_pause_state_across_the_group() {
    let working = TaskSummary {
        state: TaskState::Working,
        ended: None,
        recovery: None,
        ..held_assignment()
    };
    let mut ended = held_assignment();
    ended.id = "saved".into();
    assert_eq!(TaskSummary::group_action([&ended]), None);
    assert_eq!(TaskSummary::group_action([&working, &ended]), Some(GroupAction::Pause));
    let mut stopping = working.clone();
    stopping.stopping = true;
    assert_eq!(TaskSummary::group_action([&stopping, &ended]), None);
    assert_eq!(
        TaskSummary::group_status(std::slice::from_ref(&stopping)),
        Some("Stopping group")
    );
    assert!(stopping.supersedes(&working));
    assert!(!working.supersedes(&stopping));
    stopping.id = "other".into();
    assert_eq!(
        TaskSummary::group_action([&stopping, &working]),
        Some(GroupAction::Pause)
    );
    assert_eq!(TaskSummary::group_status(&[stopping, working.clone()]), None);
    let pause = |state| {
        Some(TaskPause {
            revision: 1,
            state,
            inherited: false,
        })
    };
    ended.pause = pause(PauseState::Paused);
    assert_eq!(TaskSummary::group_action([&working, &ended]), None);
    assert_eq!(TaskSummary::group_action([&ended]), Some(GroupAction::Resume));
    assert!(RecoveryAction::for_task(&ended).is_none());
    assert!(ended.can_stop_group());
    for state in [
        PauseState::Paused,
        PauseState::Waiting,
        PauseState::Finishing,
        PauseState::Desktop,
        PauseState::Unsupported,
    ] {
        let mut task = working.clone();
        task.pause = pause(state);
        assert_eq!(TaskSummary::group_action([&task, &ended]), Some(GroupAction::Resume));
        assert!(task.pause_status().is_some());
        let held = task.clone();
        task.pause.as_mut().unwrap().inherited = true;
        assert_eq!(TaskSummary::group_action([&task, &ended]), None);
        assert!(task.can_stop_group());
        task.pause = Some(TaskPause {
            revision: 2,
            state: PauseState::Released,
            inherited: false,
        });
        assert_eq!(TaskSummary::group_action([&task, &ended]), None);
        assert_eq!(TaskSummary::group_action([&task]), Some(GroupAction::Pause));
        assert!(task.supersedes(&held));
        assert!(!held.supersedes(&task));
        task.group_stopped = true;
        assert_eq!(TaskSummary::group_action([&task]), None);
    }
}

#[test]
fn a_group_can_only_resume_attached_unsent_assignments_and_cannot_repeat_an_uncertain_prompt() {
    use RecoveryAction::{Resume, ResumeRemaining, ReturnResults, SendAgain};
    use RecoveryState::{Claimed, Held, Read, Resumed, ReturnInterrupted, Returning, Suppressed, Uncertain, Unsent};
    for status in [
        Unsent,
        Uncertain,
        Held,
        Resumed,
        Returning,
        Claimed { turn: 4 },
        ReturnInterrupted { turn: 4 },
        Read { turn: 4 },
        Suppressed,
    ] {
        for state in [
            "starting",
            "working",
            "interrupted",
            "done",
            "failed",
            "refused",
            "stopped",
            "future",
        ] {
            for (independent, attached) in [(false, true), (true, true), (false, false)] {
                let mut task = held_assignment();
                task.independent = independent;
                if !attached {
                    task.child = None;
                }
                task.state = TaskState::from(state);
                task.ended = (!task.state.is_active()).then_some(2);
                task.recovery = Some(TaskRecovery {
                    return_hold: None,
                    state: status,
                    revision: 2,
                });
                let group = std::slice::from_ref(&task);
                let eligible = attached && !independent && state == "interrupted";
                let offer = RecoveryAction::for_task(&task);
                assert_eq!(offer.is_some(), eligible && matches!(status, Unsent | Uncertain));
                if let Some(action) = offer {
                    assert_eq!(matches!(action, SendAgain { .. }), status == Uncertain);
                    assert!(action.request("parent", group).is_some());
                }
                for (action, allowed) in [
                    (Resume { task: "check".into() }, eligible && status == Unsent),
                    (ResumeRemaining {}, eligible && status == Unsent),
                    (SendAgain { task: "check".into() }, eligible && status == Uncertain),
                    (Resume { task: "other".into() }, false),
                    (SendAgain { task: "other".into() }, false),
                    (
                        ReturnResults {},
                        matches!(state, "interrupted" | "done" | "failed" | "refused" | "stopped")
                            && matches!(status, Unsent | Uncertain | Held),
                    ),
                ] {
                    let request = action.request("parent", group);
                    assert_eq!(request.is_some(), allowed, "{action:?} {task:?}");
                    if let Some(request) = request {
                        let frame = ClientRequest::RecoverTasks(request);
                        let encoded = serde_json::to_value(&frame).unwrap();
                        assert_eq!(serde_json::from_value::<ClientRequest>(encoded).unwrap(), frame);
                    }
                }
            }
        }
    }
}

#[test]
fn a_goal_hold_blocks_the_whole_report_but_not_a_separate_choice_to_resume() {
    let first = held_assignment();
    let mut last = first.clone();
    last.id = "proof".into();
    last.position = 1;
    let report = RecoveryAction::ReturnResults {};
    let resume = RecoveryAction::Resume { task: first.id.clone() };
    let request = report.request("book", &[first.clone(), last.clone()]).unwrap();
    let mut json = serde_json::to_value(&last).unwrap();
    assert!(json["recovery"].get("return_hold").is_none());
    let mut folder = first.clone();
    folder.recovery.as_mut().unwrap().return_hold = Some(GoalHold::Folder);
    for reason in ["folder", "access", "declined", "interrupted", "future"] {
        json["recovery"]["return_hold"] = json!(reason);
        let held: TaskSummary = serde_json::from_value(json.clone()).unwrap();
        assert!(held.supersedes(&last) && last.supersedes(&held));
        assert!(request.invalidated_by("book", &held));
        assert!(!request.invalidated_by("other", &held));
        for pair in [[first.clone(), held.clone()], [held.clone(), first.clone()]] {
            assert!(report.request("book", &pair).is_none());
            assert!(resume.request("book", &pair).is_some());
            assert!(TaskSummary::return_hold(&pair).is_some());
            let expected = matches!(reason, "folder" | "access").then_some(&request);
            assert_eq!(
                RecoveryAction::return_rechecking_folder("book", &pair).as_ref(),
                expected
            );
        }
        for pair in [[folder.clone(), held.clone()], [held.clone(), folder.clone()]] {
            assert_eq!(
                RecoveryAction::return_rechecking_folder("book", &pair).is_some(),
                matches!(reason, "folder" | "access")
            );
        }
    }
    for mismatch in ["stopped", "turn", "group", "revision", "working", "unknown"] {
        let mut other = last.clone();
        match mismatch {
            "stopped" => other.group_stopped = true,
            "turn" => other.turn += 1,
            "group" => other.group.push('2'),
            "revision" => other.recovery.as_mut().unwrap().revision += 1,
            "working" => other.state = TaskState::Working,
            _ => other.state = TaskState::Other("future".into()),
        }
        assert!(
            RecoveryAction::return_rechecking_folder("book", &[folder.clone(), other]).is_none(),
            "{mismatch}"
        );
    }
}

#[test]
fn only_a_new_revision_on_the_same_interrupted_child_can_advance_an_assigned_turn() {
    let before = held_assignment();
    let mut next = before.clone();
    next.state = TaskState::Working;
    next.ended = None;
    next.recovery = Some(TaskRecovery {
        return_hold: None,
        revision: 3,
        state: RecoveryState::Resumed,
    });
    next.child.as_mut().unwrap().turn = 2;
    assert!(next.supersedes(&before));
    assert!(!before.supersedes(&next));
    let mut saved = before.clone();
    saved.state = TaskState::Done;
    assert!(!next.supersedes(&saved));
    let mut stale = next.clone();
    stale.recovery.as_mut().unwrap().revision = 2;
    assert!(!stale.supersedes(&before));
    for state in [
        RecoveryState::Suppressed,
        RecoveryState::Claimed { turn: 4 },
        RecoveryState::Held,
    ] {
        let mut closed = before.clone();
        closed.recovery.as_mut().unwrap().state = state;
        assert!(!next.supersedes(&closed));
    }
    let mut detached = before.clone();
    detached.independent = true;
    assert!(!next.supersedes(&detached));
    next.child.as_mut().unwrap().thread = "other".into();
    assert!(!next.supersedes(&before));
    let mut sibling = before.clone();
    sibling.recovery.as_mut().unwrap().revision = 3;
    let action = RecoveryAction::ResumeRemaining {};
    assert!(action.request("parent", &[before, sibling]).is_none());
}

#[test]
fn a_row_follows_its_child_to_the_turn_that_answers_and_never_back() {
    let states: Vec<_> = TaskState::KNOWN
        .iter()
        .cloned()
        .chain([TaskState::from("future")])
        .collect();
    let at = |state: &TaskState, thread: &str, turn, independent| TaskSummary {
        system_copy: None,
        state: state.clone(),
        ended: (!state.is_active()).then_some(2),
        child: Some(TaskChild {
            thread: thread.into(),
            turn,
        }),
        independent,
        recovery: None,
        ..held_assignment()
    };
    for (old, new) in states.iter().flat_map(|old| states.iter().map(move |new| (old, new))) {
        for independent in [false, true] {
            for (before, after) in (1..4).flat_map(|before| (1..4).map(move |after| (before, after))) {
                let case = format!("{old} at {before}, {new} at {after}, independent: {independent}");
                let previous = at(old, "child", before, independent);
                let next = at(new, "child", after, independent);
                let accepted = next.supersedes(&previous);
                let starts_over = *old == TaskState::Working && *new == TaskState::Starting;
                if after < before {
                    assert!(!accepted, "{case}");
                } else if after > before {
                    assert_eq!(accepted, old.is_active() && !starts_over, "{case}");
                }
                assert!(!at(new, "other", after, independent).supersedes(&previous), "{case}");
            }
        }
    }
}

#[test]
fn a_waiting_task_says_what_it_waits_for_until_it_ends() {
    let working = TaskSummary {
        system_copy: None,
        state: TaskState::Working,
        ended: None,
        recovery: None,
        ..held_assignment()
    };
    assert!(serde_json::to_value(&working).unwrap().get("delegates").is_none());
    assert_eq!(working.delegates_status(), None);
    for (count, starting, awaited, said) in [
        (0, 0, false, None),
        (1, 0, false, Some("1 delegate working")),
        (2, 1, false, Some("2 delegates working")),
        (0, 1, false, Some("1 task waits to start")),
        (0, 2, false, Some("2 tasks wait to start")),
        (0, 0, true, Some("Waiting for its delegates")),
        (0, 1, true, Some("Waiting for 1 task to start")),
        (0, 2, true, Some("Waiting for 2 tasks to start")),
        (1, 2, true, Some("Waiting for 1 delegate")),
        (8, 0, true, Some("Waiting for 8 delegates")),
    ] {
        let mut wire = serde_json::to_value(&working).unwrap();
        wire["delegates"] = json!({"working":count});
        if starting > 0 {
            wire["delegates"]["starting"] = json!(starting);
        }
        if awaited {
            wire["delegates"]["awaited"] = json!(true);
        }
        let mut task: TaskSummary = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(&task).unwrap(), wire);
        assert_eq!(task.delegates_status().as_deref(), said);
        assert!(task.supersedes(&working) && working.supersedes(&task));
        task.state = TaskState::Stopped;
        assert_eq!(task.delegates_status(), None);
    }
}

#[test]
fn a_paired_stop_below_an_ended_task_can_still_travel_by_handoff_or_sync() {
    let mut wire = serde_json::to_value(held_assignment()).unwrap();
    wire["delegates"] = json!({"working":0,"pending_stops":["reader"]});
    let task: TaskSummary = serde_json::from_value(wire).unwrap();
    assert_eq!(task.pending_stop_threads("parent").collect::<Vec<_>>(), ["reader"]);
    let notice = task.delegates_status().unwrap();
    assert!(notice.contains("Keep handoffs open") && notice.contains("fleet sync"));
}

#[test]
fn a_delegate_waiting_to_answer_has_already_started() {
    let mut wire = serde_json::to_value(held_assignment()).unwrap();
    wire["state"] = json!("working");
    wire["ended"] = Value::Null;
    wire["recovery"] = Value::Null;
    wire["delegates"] = json!({"working":0, "awaited":true, "project_limit":1});
    let task: TaskSummary = serde_json::from_value(wire).unwrap();
    assert!(!task.waits_to_start() && !task.unstarted());
    assert_eq!(task.wait_status(), None);
    assert_eq!(
        task.delegates_status().as_deref(),
        Some("Waiting for a project place to answer. Limit of 1 delegate at once.")
    );
    assert_eq!(serde_json::to_value(&task).unwrap()["delegates"]["project_limit"], 1);
}

#[test]
fn capacity_says_how_deep_a_thread_is_and_what_the_threads_above_it_leave() {
    let place = json!({"limit":3,"active":1,"available":2});
    let mut whole = place.clone();
    whole["branch"] = json!({"limit":8,"active":6});
    whole["level"] = json!(1);
    whole["levels"] = json!(3);
    for wire in [&place, &whole] {
        let capacity: DelegateCapacity = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(capacity).unwrap(), *wire);
    }
    let capacity: DelegateCapacity = serde_json::from_value(whole).unwrap();
    assert_eq!(capacity.branch, Some(BranchCapacity { limit: 8, active: 6 }));
    assert_eq!(capacity.depth, Some(DelegateDepth { level: 1, levels: 3 }));
}

#[test]
fn changed_limits_are_kept_and_default_ones_are_left_out() {
    let default: DelegationSettings = serde_json::from_value(json!({})).unwrap();
    assert_eq!((default.levels, default.active), (3, 8));
    assert!(default.is_default() && default.default_limits());
    assert_eq!(
        serde_json::to_value(&default).unwrap(),
        json!({"when":"whenever-useful"})
    );
    for (levels, active) in
        DelegationSettings::LEVELS.flat_map(|levels| DelegationSettings::ACTIVE.map(move |n| (levels, n)))
    {
        let limits = DelegationSettings {
            levels,
            active,
            ..DelegationSettings::default()
        };
        let unchanged = (levels, active) == (3, 8);
        assert_eq!((limits.is_default(), limits.default_limits()), (unchanged, unchanged));
        let wire = serde_json::to_value(&limits).unwrap();
        assert_eq!(wire.get("levels").is_some(), levels != 3, "{wire}");
        assert_eq!(wire.get("active").is_some(), active != 8, "{wire}");
        assert_eq!(serde_json::from_value::<DelegationSettings>(wire).unwrap(), limits);
    }
    for wrong in [
        json!({"levels":"3"}),
        json!({"levels":-1}),
        json!({"active":256}),
        json!({"active":null}),
    ] {
        assert!(
            serde_json::from_value::<DelegationSettings>(wrong.clone()).is_err(),
            "{wrong}"
        );
    }
}

#[test]
fn an_interrupted_task_keeps_its_choices_while_the_others_in_its_group_return() {
    use RecoveryState::{Claimed, Read, Returning};
    let interrupted = held_assignment();
    let resume = RecoveryAction::for_task(&interrupted).unwrap();
    let close = RecoveryAction::ReturnResults {};
    let mut other = interrupted.clone();
    other.id = "other".into();
    other.report = TaskReport::Each;
    for (state, ended, returning) in [
        (Returning, false, true),
        (Returning, true, true),
        (Claimed { turn: 4 }, true, false),
        (Read { turn: 4 }, true, false),
    ] {
        other.state = if ended { TaskState::Done } else { TaskState::Working };
        other.ended = ended.then_some(3);
        other.return_pending = ended && returning;
        other.recovery = Some(TaskRecovery {
            return_hold: None,
            revision: 2,
            state,
        });
        for group in [
            [interrupted.clone(), other.clone()],
            [other.clone(), interrupted.clone()],
        ] {
            let request = resume.request("parent", &group).unwrap();
            assert!(!request.invalidated_by("parent", &other), "{state:?}");
            assert_eq!(close.request("parent", &group).is_some(), ended, "{state:?}");
        }
        let alone = std::slice::from_ref(&other);
        assert!(close.request("parent", alone).is_none(), "{state:?}");
    }
    let request = resume.request("parent", std::slice::from_ref(&interrupted)).unwrap();
    let mut held = other.clone();
    held.recovery = Some(TaskRecovery {
        return_hold: None,
        revision: 2,
        state: RecoveryState::Held,
    });
    assert!(other.supersedes(&held) && !held.supersedes(&other));
    let mut released = interrupted.clone();
    released.recovery.as_mut().unwrap().revision = 3;
    assert!(request.invalidated_by("parent", &released));
}

#[test]
fn a_group_says_one_thing_about_its_reports_only_when_its_tasks_agree() {
    use RecoveryState::{Claimed, Held, Read, Returning, Uncertain, Unsent};
    let group = |states: [Option<RecoveryState>; 2]| {
        states.map(|state| TaskSummary {
            system_copy: None,
            recovery: state.map(|state| TaskRecovery {
                return_hold: None,
                revision: 2,
                state,
            }),
            ..held_assignment()
        })
    };
    let read = Read { turn: 3 };
    for (states, whole, own) in [
        ([Some(Held), Some(Unsent)], Some(Held), [None, Some(Unsent)]),
        ([Some(read), Some(read)], Some(read), [None, None]),
        ([Some(Held), Some(Returning)], None, [Some(Held), Some(Returning)]),
        (
            [Some(Claimed { turn: 3 }), Some(Uncertain)],
            None,
            [Some(Claimed { turn: 3 }), Some(Uncertain)],
        ),
        ([Some(read), None], None, [Some(read), None]),
        ([None, Some(read)], None, [None, Some(read)]),
    ] {
        let tasks = group(states);
        assert_eq!(TaskSummary::group_recovery(&tasks), whole, "{states:?}");
        assert_eq!(tasks.each_ref().map(|task| task.own_recovery(whole)), own, "{states:?}");
        let working = tasks.map(|task| TaskSummary {
            system_copy: None,
            state: TaskState::Working,
            ..task
        });
        let own = own.map(|state| state.filter(|state| ![Held, Returning].contains(state)));
        assert_eq!(working.map(|task| task.own_recovery(whole)), own, "{states:?}");
    }
}

#[test]
fn a_client_hears_that_a_report_was_interrupted_or_went_on_hold_in_a_group_nobody_recovered() {
    let mut plain = held_assignment();
    plain.state = TaskState::Done;
    plain.recovery = None;
    let mut held = plain.clone();
    held.recovery = Some(TaskRecovery {
        return_hold: None,
        revision: 0,
        state: RecoveryState::Held,
    });
    let mut interrupted = plain.clone();
    interrupted.recovery = Some(TaskRecovery {
        return_hold: None,
        revision: 0,
        state: RecoveryState::ReturnInterrupted { turn: 4 },
    });
    assert!(held.supersedes(&plain) && plain.supersedes(&held));
    assert!(interrupted.supersedes(&plain) && !plain.supersedes(&interrupted));
    assert!(interrupted.supersedes(&held) && !held.supersedes(&interrupted));
    assert!(!interrupted.supersedes(&interrupted));
}

#[test]
fn a_result_only_moves_on_to_the_turn_that_got_it_while_the_group_stays_as_it_was() {
    use RecoveryState::{Claimed, Held, Read, Resumed, ReturnInterrupted, Returning, Uncertain, Unsent};
    let waiting = [
        None,
        Some(Unsent),
        Some(Uncertain),
        Some(Held),
        Some(Resumed),
        Some(Returning),
    ];
    let arrived = |turn| [Claimed { turn }, Read { turn }].map(Some);
    let interrupted = |turn| [ReturnInterrupted { turn }].map(Some);
    let steps: [&[Option<RecoveryState>]; 5] = [&waiting, &arrived(4), &interrupted(4), &arrived(5), &interrupted(5)];
    for state in [
        TaskState::Done,
        TaskState::Failed,
        TaskState::Stopped,
        TaskState::Interrupted,
    ] {
        let task = |recovery: Option<RecoveryState>| TaskSummary {
            system_copy: None,
            state: state.clone(),
            recovery: recovery.map(|state| TaskRecovery {
                return_hold: None,
                revision: 0,
                state,
            }),
            ..held_assignment()
        };
        let pending = |recovery| TaskSummary {
            return_pending: true,
            ..task(recovery)
        };
        for (i, earlier) in steps.iter().enumerate() {
            for (j, later) in steps.iter().enumerate().skip(1) {
                for (old, new) in earlier.iter().flat_map(|old| later.iter().map(move |new| (*old, *new))) {
                    assert_eq!(task(new).supersedes(&task(old)), j > i, "{new:?} over {old:?}");
                    if i == 0 {
                        assert!(task(new).supersedes(&pending(old)), "{new:?} over {old:?}");
                    }
                }
            }
            for old in earlier.iter().filter(|_| i > 0) {
                for new in waiting {
                    assert!(!task(new).supersedes(&task(*old)), "{new:?} over {old:?}");
                    assert!(!pending(new).supersedes(&task(*old)), "{new:?} over {old:?}");
                }
            }
        }
    }
}

#[test]
fn group_stop_closes_every_held_choice_even_with_a_stale_summary() {
    use RecoveryAction::{Resume, ResumeRemaining, ReturnResults, SendAgain};
    for state in [RecoveryState::Uncertain, RecoveryState::Unsent, RecoveryState::Held] {
        let mut task = held_assignment();
        task.recovery.as_mut().unwrap().state = state;
        assert!(task.can_stop_group());
        let mut other = task.clone();
        other.id = "other".into();
        task.group_stopped = true;
        assert!(!task.can_stop_group());
        assert_eq!(RecoveryAction::for_task(&task), None);
        for action in [
            Resume { task: task.id.clone() },
            ResumeRemaining {},
            SendAgain { task: task.id.clone() },
            ReturnResults {},
        ] {
            assert!(!action.selects(&task));
            assert!(action.request("p", std::slice::from_ref(&task)).is_none());
            assert!(action.request("p", &[other.clone(), task.clone()]).is_none());
        }
    }
}

#[test]
fn an_overlap_says_which_file_who_else_and_how_sure_lever_is() {
    let mut overlap: TaskOverlap =
        serde_json::from_value(json!({"thread":"t-1","evidence":"unattributed","files":["a.md"],"count":1})).unwrap();
    assert_eq!(
        overlap.warning(),
        "a.md changed while the parent worked too. Lever can’t tell who changed it."
    );
    overlap.title = Some("Notes".into());
    overlap.count = 2;
    overlap.evidence = OverlapEvidence::Reported;
    assert_eq!(overlap.warning(), "a.md and 1 other file also edited by “Notes”.");
    overlap.count = 4;
    overlap.evidence = OverlapEvidence::Expected;
    assert_eq!(
        overlap.warning(),
        "a.md and 3 other files may also be changed by “Notes”."
    );
    overlap.files = vec!["a\ntask-9  Finished".into()];
    overlap.title = Some("One\r\nmore".into());
    assert!(!overlap.warning().contains(char::is_control));
}

#[test]
fn a_task_says_how_its_starts_went_and_an_older_start_never_returns() {
    let base = json!({"access":"parent","mode":"auto","id":"a","group":"g","turn":1,"position":0,"state":"working",
        "instance":"i","model":"m",
        "child":{"thread":"t-1","turn":1},"started":1});
    let plain: TaskSummary = serde_json::from_value(base.clone()).unwrap();
    assert_eq!((plain.retry.as_ref(), plain.retry_status()), (None, None));
    let at = |attempt: u32, state: &str| {
        let mut task = base.clone();
        task["retry"] = json!({"attempt":attempt,"limit":3,"reason":"exited","state":state});
        let typed: TaskSummary = serde_json::from_value(task.clone()).unwrap();
        assert_eq!(serde_json::to_value(&typed).unwrap(), task);
        typed
    };
    let steps = [
        plain,
        at(2, "waiting"),
        at(2, "started"),
        at(3, "waiting"),
        at(3, "started"),
    ];
    for (i, later) in steps.iter().enumerate() {
        for (j, earlier) in steps.iter().enumerate() {
            assert_eq!(later.supersedes(earlier), i > j, "{i} over {j}");
        }
        let mut ended = later.clone();
        ended.state = TaskState::Stopped;
        ended.ended = Some(9);
        assert!(
            steps
                .iter()
                .all(|step| ended.supersedes(step) && !step.supersedes(&ended))
        );
    }
    let ended = |attempt, state: &str, outcome: TaskState| {
        let mut task = at(attempt, state);
        task.state = outcome;
        task.retry_status().unwrap()
    };
    assert_eq!(steps[1].retry_status().unwrap(), "Trying again, attempt 2 of 3");
    assert_eq!(steps[2].retry_status().unwrap(), "Attempt 2 of 3");
    assert_eq!(ended(2, "started", TaskState::Done), "Finished on attempt 2");
    assert_eq!(
        ended(1, "unsent", TaskState::Stopped),
        "Tried once. No prompt was sent."
    );
    assert_eq!(
        ended(3, "unsent", TaskState::Failed),
        "Tried 3 times. No prompt was sent."
    );
    assert_eq!(ended(2, "started", TaskState::Failed), "Tried twice.");
}

const TASK_STATES: [&str; 8] = [
    "starting",
    "working",
    "done",
    "failed",
    "stopped",
    "interrupted",
    "refused",
    "future",
];

fn prerequisite(position: u64, purpose: Option<&str>, state: &str) -> TaskPrerequisite {
    TaskPrerequisite {
        task: format!("task-{position}"),
        position,
        purpose: purpose.map(str::to_owned),
        state: TaskState::from(state),
    }
}

#[test]
fn an_update_shows_that_a_waiting_task_started_and_never_takes_it_back() {
    let mut tasks = Vec::new();
    for state in TASK_STATES {
        for waited in [false, true] {
            for (child, needs) in [(false, None), (true, None), (false, Some(StartNeed::Message))] {
                let state = TaskState::from(state);
                tasks.push(TaskSummary {
                    needs,
                    ended: (!state.is_active()).then_some(2),
                    state,
                    child: child.then(|| TaskChild {
                        thread: "child".into(),
                        turn: 1,
                    }),
                    after: if waited {
                        vec![prerequisite(0, None, "working")]
                    } else {
                        Vec::new()
                    },
                    recovery: None,
                    ..held_assignment()
                });
            }
        }
    }
    for old in &tasks {
        assert_eq!(
            old.waits_to_start(),
            old.state == TaskState::Starting && !old.after.is_empty()
        );
        assert_eq!(
            old.never_started(),
            old.state == TaskState::Failed && !old.after.is_empty()
        );
        for new in &tasks {
            let told = new.supersedes(old);
            let what = format!("{new:?} over {old:?}");
            if old.waits_to_start() {
                assert_eq!(told, new != old, "{what}");
            } else {
                assert!(!told || !new.waits_to_start(), "{what}");
                assert!(!told || old.child.is_some() || new.child.is_none(), "{what}");
            }
        }
    }
}

#[test]
fn a_waiting_task_names_only_what_has_yet_to_succeed() {
    let waiting = |after: Vec<TaskPrerequisite>| TaskSummary {
        system_copy: None,
        state: TaskState::Starting,
        ended: None,
        child: None,
        recovery: None,
        after,
        ..held_assignment()
    };
    let api = |state| prerequisite(0, Some("Check the API"), state);
    let tests = |state| prerequisite(1, Some("Check the tests"), state);
    for (after, said) in [
        (vec![api("working")], "Waits for “Check the API”"),
        (
            vec![api("working"), tests("starting")],
            "Waits for “Check the API” and “Check the tests”",
        ),
        (vec![api("done"), tests("working")], "Waits for “Check the tests”"),
        (
            vec![api("interrupted")],
            "Waits for “Check the API”, which was interrupted",
        ),
        (
            vec![api("interrupted"), tests("working")],
            "Waits for “Check the tests” and “Check the API”, which was interrupted",
        ),
        (
            vec![api("interrupted"), tests("interrupted")],
            "Waits for “Check the API” and “Check the tests”, which were interrupted",
        ),
        (vec![prerequisite(1, None, "working")], "Waits for task 2"),
        (
            vec![prerequisite(0, Some("One\nmore"), "working")],
            "Waits for “One more”",
        ),
        (vec![api("done"), tests("done")], "Ready to start"),
    ] {
        let mut task = waiting(after);
        assert_eq!(task.wait_status().as_deref(), Some(said));
        for state in TASK_STATES.iter().filter(|state| **state != "starting") {
            task.state = TaskState::from(*state);
            assert_eq!(task.wait_status(), None, "{state}");
        }
    }
    assert_eq!(waiting(Vec::new()).wait_status(), None);

    let words = StartNeed::KNOWN.iter().map(StartNeed::as_str).chain(["something-new"]);
    for word in words {
        let need = StartNeed::from(word);
        let mut task = waiting(vec![api("done")]);
        task.needs = Some(need.clone());
        let said = task.wait_status().unwrap();
        match need.sentence() {
            Some(sentence) => assert_eq!(said, format!("Ready to start. {sentence}")),
            None => assert_eq!((said.as_str(), word), ("Ready to start", "something-new")),
        }
        let sent = serde_json::to_value(&task).unwrap();
        assert_eq!(sent["needs"], word);
        assert_eq!(serde_json::from_value::<TaskSummary>(sent).unwrap(), task);
        task.after = vec![api("working")];
        assert_eq!(task.wait_status().unwrap(), "Waits for “Check the API”");
    }

    let mut task = waiting(vec![api("done")]);
    task.copy = serde_json::from_value(json!({})).unwrap();
    assert_eq!(task.wait_status().unwrap(), "Preparing its copy");
    task.needs = Some(StartNeed::Message);
    assert_eq!(
        task.wait_status().unwrap(),
        "Ready to start. Write to this thread to go on."
    );
    task.after = vec![api("working")];
    assert_eq!(task.wait_status().unwrap(), "Waits for “Check the API”");
}

#[test]
fn a_place_is_in_the_request_and_the_receipt_only_when_there_is_one() {
    let mut assignment = json!({"instance":"work","model":"example","effort":"high","brief":"Write it.",
        "workspace":{"type":"copy","compare_with":"0123456789012345678901234567890123456789"}});
    let typed: Assignment = serde_json::from_value(assignment.clone()).unwrap();
    assert!(matches!(&typed.workspace, Some(LaunchWorkspace::Copy(copy)) if copy.compare_with.is_some()));
    assert_eq!(serde_json::to_value(&typed).unwrap(), assignment);
    assignment["workspace"] = Value::Null;
    assert!(serde_json::from_value::<Assignment>(assignment.clone()).is_err());
    assignment.as_object_mut().unwrap().remove("workspace");
    let plain: Assignment = serde_json::from_value(assignment.clone()).unwrap();
    assert_eq!(serde_json::to_value(plain).unwrap(), assignment);

    let mut member = json!({"task":"a","child":"t","access":"parent","mode":"full-access","overlaps":[],
        "copy":{"copy_id":"c-one","copy_path":"/copies/c-one","copy_source":"/work/Book","left_out":["2 links (a, b)"]}});
    let typed: DelegateMember = serde_json::from_value(member.clone()).unwrap();
    assert_eq!(serde_json::to_value(typed).unwrap(), member);
    member.as_object_mut().unwrap().remove("copy");
    let typed: DelegateMember = serde_json::from_value(member.clone()).unwrap();
    assert!(matches!(&typed.outcome, DelegateOutcome::Started { copy: None, .. }));
    assert_eq!(serde_json::to_value(typed).unwrap(), member);
}

#[test]
fn an_order_is_in_the_request_the_receipt_and_the_task_and_only_when_there_is_one() {
    let mut assignment =
        json!({"instance":"work","model":"example","effort":"high","brief":"Write it.","after":[1, 2]});
    let typed: Assignment = serde_json::from_value(assignment.clone()).unwrap();
    assert_eq!(typed.after, [1, 2]);
    assert_eq!(serde_json::to_value(&typed).unwrap(), assignment);
    assignment.as_object_mut().unwrap().remove("after");
    let plain: Assignment = serde_json::from_value(assignment.clone()).unwrap();
    assert_eq!(serde_json::to_value(plain).unwrap(), assignment);

    let member =
        json!({"task":"c","after":["a","b"],"access":"parent","mode":"full-access","copy":{"why":"It may meet."}});
    let typed: DelegateMember = serde_json::from_value(member.clone()).unwrap();
    assert_eq!(serde_json::to_value(typed).unwrap(), member);
    let member = json!({"task":"c","after":["a","b"],"access":"parent","mode":"full-access"});
    let typed: DelegateMember = serde_json::from_value(member.clone()).unwrap();
    assert!(matches!(&typed.outcome, DelegateOutcome::Waits { after, .. } if after == &["a", "b"]));
    assert_eq!(serde_json::to_value(typed).unwrap(), member);

    let mut task = json!({"access":"parent","mode":"auto","id":"c","group":"g","turn":1,"position":2,"state":"starting",
        "instance":"i","model":"m","started":1,
        "after":[{"task":"a","position":0,"purpose":"Check the API","state":"done"},{"task":"b","position":1,"state":"working"}]});
    let typed: TaskSummary = serde_json::from_value(task.clone()).unwrap();
    assert!(typed.waits_to_start() && typed.can_stop_group());
    assert_eq!(serde_json::to_value(typed).unwrap(), task);
    task.as_object_mut().unwrap().remove("after");
    assert!(!serde_json::from_value::<TaskSummary>(task).unwrap().waits_to_start());
}

#[test]
fn a_project_queue_has_an_identity_and_reason_without_changing_the_assignment() {
    for limit in DelegationSettings::ACTIVE {
        let mut member =
            json!({"task":"entry","after":[],"project_limit":limit,"access":"parent","mode":"full-access"});
        let typed: DelegateMember = serde_json::from_value(member.clone()).unwrap();
        assert!(
            matches!(&typed.outcome, DelegateOutcome::Waits { project_limit: Some(n), after, .. }
            if *n == limit && after.is_empty())
        );
        assert_eq!(serde_json::to_value(typed).unwrap(), member);
        for need in StartNeed::KNOWN {
            member["needs"] = json!(need);
            let typed: DelegateMember = serde_json::from_value(member.clone()).unwrap();
            assert_eq!(serde_json::to_value(typed).unwrap(), member);
            assert_eq!(
                task_start_status(Some(need), Some(limit), true).as_deref(),
                need.sentence()
            );
        }
        let mut task = json!({"access":"parent","mode":"full-access","id":"entry","group":"g","turn":1,"position":0,
            "state":"starting","instance":"i","model":"m","started":1,"project_limit":limit});
        let queued: TaskSummary = serde_json::from_value(task.clone()).unwrap();
        assert!(queued.waits_to_start() && queued.can_stop_group());
        assert_eq!(queued.wait_status(), Some(project_wait(limit)));
        assert_eq!(serde_json::to_value(queued).unwrap(), task);
        task["needs"] = json!("unlock");
        let blocked: TaskSummary = serde_json::from_value(task.clone()).unwrap();
        assert!(blocked.wait_status().unwrap().contains("Unlock"));
        task["state"] = json!("stopped");
        let stopped: TaskSummary = serde_json::from_value(task).unwrap();
        assert!(stopped.unstarted() && !stopped.waits_to_start());
        assert!(stopped.wait_status().is_none());
    }
}

#[test]
fn a_queued_copy_names_the_current_step_without_losing_its_project_limit() {
    for limit in DelegationSettings::ACTIVE {
        let mut row = json!({"access":"parent","mode":"full-access","id":"entry","group":"g","turn":1,"position":0,
            "state":"starting","instance":"i","model":"m","started":1,"project_limit":limit,"copy":{}});
        let waiting: TaskSummary = serde_json::from_value(row.clone()).unwrap();
        assert_eq!(waiting.wait_status(), Some(project_wait(limit)));
        row["copy"]["preparing"] = json!(true);
        let making: TaskSummary = serde_json::from_value(row.clone()).unwrap();
        assert_eq!(making.wait_status().as_deref(), Some("Preparing its copy"));
        assert!(making.waits_to_start() && making.can_stop_group() && making.supersedes(&waiting));
        assert_eq!(serde_json::to_value(&making).unwrap(), row);
        row["needs"] = json!("unlock");
        let blocked: TaskSummary = serde_json::from_value(row).unwrap();
        assert!(blocked.wait_status().unwrap().contains("Unlock"));
    }
}

#[test]
fn a_held_group_can_be_closed_while_a_task_waits_but_not_while_one_works() {
    let held = held_assignment();
    let mut other = held.clone();
    other.id = "other".into();
    other.position = 1;
    other.child = None;
    other.ended = None;
    other.state = TaskState::Starting;
    other.recovery.as_mut().unwrap().state = RecoveryState::Returning;
    let close = |other: &TaskSummary| {
        RecoveryAction::ReturnResults {}
            .request("parent", &[held.clone(), other.clone()])
            .is_some()
    };
    assert!(!close(&other));
    other.after = vec![prerequisite(0, None, "interrupted")];
    assert!(close(&other));
    assert!(RecoveryAction::for_task(&other).is_none());
    other.state = TaskState::Working;
    assert!(!close(&other));
}

#[test]
fn only_full_access_is_the_same_under_two_names() {
    use super::{AccessMode, Review, WriteScope, same_access};
    let mut modes: Vec<String> = ["plan", "ask-first", "accept-edits", "auto", "full-access", ""]
        .map(str::to_owned)
        .into();
    for writes in [WriteScope::ReadOnly, WriteScope::Workspace, WriteScope::Unrestricted] {
        for review in [Review::Untrusted, Review::OnRequest, Review::Never] {
            for automatic in [false, true] {
                let mode = AccessMode {
                    writes,
                    review,
                    automatic,
                    network: writes == WriteScope::Unrestricted,
                    exclude_tmp: false,
                    exclude_tmpdir: false,
                };
                modes.push(mode.id());
            }
        }
    }
    let full = ["full-access", "unrestricted", "unrestricted+automatic"];
    for one in &modes {
        for other in &modes {
            let expected = one == other || full.contains(&one.as_str()) && full.contains(&other.as_str());
            assert_eq!(same_access(one, other), expected, "{one} {other}");
        }
    }
}
