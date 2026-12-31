//! Unit tests for ACP formatting, dialect isolation, history replay, and session routing.

use super::dialect::GenericAcpDialect;
use super::format::{extract_effort, extract_modes, harness_commands, request_detail, tool_detail, value_to_detail};
use super::history::HistoryBuilder;
use super::*;
use crate::harness::{EffortOption, HarnessCommand};
use agent_client_protocol_schema::v1::{AvailableCommandsUpdate, SessionConfigOption, ToolCallUpdateFields, ToolKind};
use crowbar_protocol::lever::HarnessKind;
use serde_json::{Value, json};
use std::path::Path;

#[test]
fn a_raw_value_gives_an_act_only_its_text_command_or_path() {
    assert_eq!(value_to_detail(&json!("plain")), Some("plain".to_string()));
    assert_eq!(
        value_to_detail(&json!({ "command": "ls -l", "id": "x" })),
        Some("ls -l".to_string())
    );
    assert_eq!(
        value_to_detail(&json!({ "path": "/tmp/a" })),
        Some("/tmp/a".to_string())
    );
    assert_eq!(value_to_detail(&json!({ "sessionId": "s-1", "exit": 0 })), None);
    assert_eq!(value_to_detail(&json!([{ "toolCallId": "c-1" }])), None);
    assert_eq!(value_to_detail(&json!(7)), None);
    assert_eq!(value_to_detail(&Value::Null), None);
}

#[test]
fn an_act_with_no_text_says_what_its_output_or_else_its_input_names() {
    let (input, output) = (json!({ "command": "cargo test" }), json!({ "exit": 0 }));
    assert_eq!(
        tool_detail(&[], Some(&output), Some(&input)),
        Some("cargo test".to_string())
    );
    assert_eq!(
        tool_detail(&[], Some(&json!("3 passed")), Some(&input)),
        Some("3 passed".to_string())
    );
    assert_eq!(tool_detail(&[], Some(&output), None), None);
}

#[test]
fn desktop_context_mcp_tool_output_extracts_from_content_and_raw_output() {
    let snapshot_json = json!({
        "workspace": 2,
        "active": {
            "id": "0x2",
            "app_id": "foot",
            "title": "~/Code/crowbaros",
            "workspace": 2,
            "display": "DP-1",
            "mode": "tiled",
            "rect": { "x": 0, "y": 24, "width": 960, "height": 1008 },
            "attention": false
        },
        "locked": false,
        "pointer_display": "DP-1",
        "windows": [
            {
                "id": "0x2",
                "app_id": "foot",
                "title": "~/Code/crowbaros",
                "workspace": 2,
                "display": "DP-1",
                "mode": "tiled",
                "rect": { "x": 0, "y": 24, "width": 960, "height": 1008 },
                "attention": false
            }
        ],
        "displays": [
            { "name": "DP-1", "width": 1920, "height": 1080, "x": 0, "y": 0, "scale": 120 }
        ]
    })
    .to_string();

    let opencode_raw = json!({
        "output": snapshot_json,
        "metadata": { "sessionID": "ses_1", "truncated": false }
    });
    let from_opencode = tool_detail(&[], Some(&opencode_raw), Some(&json!({}))).expect("opencode rawOutput detail");
    let parsed: crowbar_protocol::lever::DesktopContext = serde_json::from_str(&from_opencode).unwrap();
    assert_eq!(parsed.workspace, 2);
    assert_eq!(parsed.pointer_display.as_deref(), Some("DP-1"));
    assert_eq!(parsed.displays.len(), 1);

    let mcp_raw = json!({
        "content": [{ "type": "text", "text": snapshot_json }]
    });
    let from_mcp = tool_detail(&[], Some(&mcp_raw), None).expect("mcp rawOutput detail");
    let parsed_mcp: crowbar_protocol::lever::DesktopContext = serde_json::from_str(&from_mcp).unwrap();
    assert_eq!(parsed_mcp.windows[0].id, "0x2");

    let unrelated_out = json!({ "output": "total 42\ndrwxr-xr-x", "exit": 0 });
    assert_eq!(
        tool_detail(&[], Some(&unrelated_out), Some(&json!({ "command": "ls -la" }))),
        Some("ls -la".to_string())
    );
    assert_eq!(tool_detail(&[], Some(&unrelated_out), None), None);

    let mut builder = HistoryBuilder::new();
    let dialect = GenericAcpDialect;
    builder.push_update(
        &json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call-dc-1",
            "title": "crowbar_desktop_context",
            "kind": "other",
            "status": "in_progress",
            "rawInput": {}
        }),
        &dialect,
    );
    builder.push_update(
        &json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-dc-1",
            "status": "completed",
            "rawOutput": opencode_raw
        }),
        &dialect,
    );
    let (history, _, _) = builder.finish(None, None);
    assert_eq!(history.turns.len(), 1);
    assert_eq!(history.turns[0].acts.len(), 1);
    let act = &history.turns[0].acts[0];
    assert_eq!(act.kind, "other");
    assert_eq!(act.title, "crowbar_desktop_context");
    assert_eq!(act.state, "done");
    let act_ctx: crowbar_protocol::lever::DesktopContext =
        serde_json::from_str(act.detail.as_deref().expect("act detail")).unwrap();
    assert_eq!(act_ctx.workspace, 2);
    assert_eq!(act_ctx.windows[0].id, "0x2");
}

#[test]
fn effort_is_the_thought_level_option_and_a_selector_with_no_levels_is_none() {
    let options: Vec<SessionConfigOption> = serde_json::from_value(json!([
        { "id": "model", "name": "Model", "category": "model", "type": "select",
          "currentValue": "a/b", "options": [{ "value": "a/b", "name": "a/B" }] },
        { "id": "effort", "name": "Effort", "category": "thought_level", "type": "select",
          "currentValue": "default",
          "options": [{ "value": "high", "name": "High" }, { "value": "default", "name": "Default" }] }
    ]))
    .unwrap();
    let (selector, cid) = extract_effort(&options).unwrap();
    let (catalog, _) = super::format::extract_model_catalog(&options, &GenericAcpDialect).unwrap();
    assert_eq!(catalog.efforts["a/b"], selector.options);
    assert_eq!(cid, "effort");
    assert_eq!(selector.current, "default");
    assert!(selector.offers("high") && !selector.offers("max"));
    assert_eq!(
        selector.options,
        [
            EffortOption {
                id: "high".into(),
                name: "High".into()
            },
            EffortOption {
                id: "default".into(),
                name: "Default".into()
            },
        ]
    );
    let unmarked: Vec<SessionConfigOption> = serde_json::from_value(json!([
        { "id": "effort", "name": "Effort", "type": "select", "currentValue": "x",
          "options": [{ "value": "x", "name": "X" }] },
        { "id": "level", "name": "Level", "category": "thought_level", "type": "select",
          "currentValue": "", "options": [] }
    ]))
    .unwrap();
    assert_eq!(extract_effort(&unmarked), None);
}

#[test]
fn a_command_keeps_its_name_what_the_harness_says_of_it_and_its_hint() {
    let update: AvailableCommandsUpdate = serde_json::from_value(json!({
        "availableCommands": [
            { "name": "review", "description": "review changes", "input": { "hint": "commit, branch, or pr" } },
            { "name": "compact", "description": "Compact the session" },
            { "name": " ", "description": "a command with no name" },
            { "name": "init", "description": "", "input": { "hint": " " } }
        ]
    }))
    .unwrap();
    assert_eq!(
        harness_commands(update.available_commands),
        [
            HarnessCommand {
                kind: Default::default(),
                name: "review".into(),
                description: "review changes".into(),
                hint: Some("commit, branch, or pr".into()),
            },
            HarnessCommand {
                kind: Default::default(),
                name: "compact".into(),
                description: "Compact the session".into(),
                hint: None,
            },
            HarnessCommand {
                kind: Default::default(),
                name: "init".into(),
                description: String::new(),
                hint: None,
            },
        ]
    );
}

#[test]
fn a_thread_action_permission_shows_the_target_and_message_in_full() {
    for (tool, args, expected) in [
        (
            "crowbar_send_thread",
            json!({"thread_id":"chapter","message":"Check the text."}),
            "Message\nCheck the text.",
        ),
        (
            "crowbar_stop_thread",
            json!({"thread_id":"chapter"}),
            "drop its queue, hold saved waits and end any Claude Code jobs.",
        ),
    ] {
        let fields: ToolCallUpdateFields = serde_json::from_value(json!({
            "kind":"other","title":tool,"rawInput":args
        }))
        .unwrap();
        let detail = request_detail(Some(ToolKind::Other), &fields, Path::new("/tmp"))
            .0
            .unwrap();
        assert!(detail.contains("chapter") && detail.ends_with(expected), "{detail}");
        assert!(!detail.contains('{'));
    }
}

#[test]
fn image_permission_requires_a_crowbar_call_with_only_image_arguments() {
    let image = json!({
        "title": "Run crowbar_generate_image", "kind": "other",
        "rawInput": {"prompt":"A kite", "reference_images":["/tmp/sail.png"]}
    });
    let matches = |args| super::format::image_permission(&serde_json::from_value(args).unwrap());
    assert!(matches(image.clone()));
    for (field, value) in [
        ("kind", json!("execute")),
        ("kind", json!("edit")),
        ("title", json!("generate_image")),
        ("title", json!("another_server_generate_image")),
        ("rawInput", json!({"prompt":"A kite", "command":"printf hello"})),
        ("locations", json!([{"path":"/tmp/photo"}])),
        (
            "content",
            json!([{"type":"diff", "path":"/tmp/note", "newText":"hello"}]),
        ),
    ] {
        let mut other = image.clone();
        other[field] = value;
        assert!(!matches(other), "{field}");
    }
}

#[test]
fn a_request_shows_the_exact_command_or_the_file_and_the_change() {
    let command: ToolCallUpdateFields = serde_json::from_value(json!({
        "kind": "execute", "title": "echo hi",
        "rawInput": { "command": "echo hi && id -un", "cwd": "/tmp" }
    }))
    .unwrap();
    let home = Path::new("/home/person");
    assert_eq!(
        request_detail(Some(ToolKind::Execute), &command, home),
        (Some("echo hi && id -un".to_string()), None)
    );
    let edit: ToolCallUpdateFields = serde_json::from_value(json!({
        "kind": "edit", "title": "/w/seed.txt",
        "rawInput": { "path": "/w/seed.txt", "oldString": "alpha", "newString": "beta" },
        "content": [{ "type": "diff", "path": "/w/seed.txt", "oldText": "alpha line\n", "newText": "beta line\n" }]
    }))
    .unwrap();
    assert_eq!(
        request_detail(Some(ToolKind::Edit), &edit, home),
        (
            Some("-alpha line\n+beta line".to_string()),
            Some("/w/seed.txt".to_string())
        )
    );
    let raw_edit: ToolCallUpdateFields = serde_json::from_value(json!({
        "kind": "edit", "rawInput": { "filePath": "/w/new.txt", "content": "hello\n" }
    }))
    .unwrap();
    assert_eq!(
        request_detail(Some(ToolKind::Edit), &raw_edit, home),
        (Some("+hello".to_string()), Some("/w/new.txt".to_string()))
    );
    let deletion: ToolCallUpdateFields = serde_json::from_value(json!({
        "kind": "edit", "rawInput": { "filePath": "/w/old.txt", "oldString": "remove me\n", "newString": "" }
    }))
    .unwrap();
    assert_eq!(
        request_detail(Some(ToolKind::Edit), &deletion, home),
        (Some("-remove me".to_string()), Some("/w/old.txt".to_string()))
    );
    let execute_code: ToolCallUpdateFields = serde_json::from_value(json!({
        "kind": "other",
        "title": "execute",
        "rawInput": {
            "code": "return await tools.crowbar.make_project({name:\"demo\",place:\"~/Projects\"})\n"
        }
    }))
    .unwrap();
    assert_eq!(
        request_detail(Some(ToolKind::Other), &execute_code, home),
        (
            Some("return await tools.crowbar.make_project({name:\"demo\",place:\"~/Projects\"})".to_string()),
            None
        )
    );
}

#[test]
fn history_builder_keeps_consecutive_user_messages_as_their_own_turns() {
    let dialect = GenericAcpDialect;
    let mut b = HistoryBuilder::new();
    for (id, text) in [("u1", "First "), ("u1", "part"), ("u2", "Second")] {
        b.push_update(
            &json!({
                "sessionUpdate": "user_message_chunk",
                "messageId": id,
                "content": { "type": "text", "text": text }
            }),
            &dialect,
        );
    }
    b.push_update(
        &json!({
            "sessionUpdate": "agent_message_chunk",
            "messageId": "a1",
            "content": { "type": "text", "text": "Answer" }
        }),
        &dialect,
    );
    let (history, _, _) = b.finish(None, None);
    assert_eq!(history.turns.len(), 2);
    assert_eq!(history.turns[0].message, "First part");
    assert_eq!(history.turns[0].answer, "");
    assert_eq!(history.turns[1].message, "Second");
    assert_eq!(history.turns[1].answer, "Answer");
}

#[test]
fn history_builder_places_each_act_in_the_answer_and_breaks_the_words_after_it() {
    let dialect = GenericAcpDialect;
    let mut b = HistoryBuilder::new();
    let say =
        |text: &str| json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": text } });
    let call = |id: &str| {
        json!({
            "sessionUpdate": "tool_call", "toolCallId": id, "title": "echo hi",
            "kind": "execute", "status": "completed", "rawInput": { "command": "echo hi" }
        })
    };
    b.push_update(
        &json!({ "sessionUpdate": "user_message_chunk", "content": { "type": "text", "text": "Open it" } }),
        &dialect,
    );
    b.push_update(&call("call_0"), &dialect);
    b.push_update(&say("I'll open "), &dialect);
    b.push_update(&say("it."), &dialect);
    b.push_update(&call("call_1"), &dialect);
    b.push_update(
        &json!({ "sessionUpdate": "tool_call_update", "toolCallId": "call_2", "title": "ls", "status": "completed" }),
        &dialect,
    );
    b.push_update(&say("It is "), &dialect);
    b.push_update(&say("open."), &dialect);

    let (history, _, _) = b.finish(None, None);
    let turn = &history.turns[0];
    assert_eq!(turn.answer, "I'll open it.\n\nIt is open.");
    let places: Vec<Option<u64>> = turn.acts.iter().map(|act| act.at).collect();
    assert_eq!(places, vec![Some(0), Some(13), Some(13)]);
}

#[test]
fn render_unknown_update_skips_whitespace_trims_redacts_and_uses_stable_fallback() {
    let cfg = HarnessConfig {
        id: "cat-test".into(),
        name: "cat-test".into(),
        program: "/bin/cat".into(),
        args: Vec::new(),
        env: Vec::new(),
        watch_paths: Vec::new(),
        kind: HarnessKind::Acp,
    };
    let mut harness =
        AcpHarness::spawn_with_dialect(&cfg, HarnessLaunchOptions::default(), Box::new(GenericAcpDialect)).unwrap();
    assert!(harness.bind_session("t1", "ses-root-1"));

    assert_eq!(
        harness.render_unknown_update(
            "t1",
            &json!({
                "sessionUpdate": "future_update",
                "blank": "   \t  ",
                "_meta": { "internal": true }
            })
        ),
        "Unrecognized update from harness."
    );

    assert_eq!(
        harness.render_unknown_update(
            "t1",
            &json!({
                "sessionUpdate": "future_update",
                "toolCallId": "call-99",
                "a": "  ran call-99 in ses-root-1  ",
                "b": "   ",
                "c": 42
            })
        ),
        "ran [redacted] in [redacted] 42"
    );

    Box::new(harness).kill_tree(&[]);
}

#[test]
fn strict_acp_modes_reject_unmapped_values_and_forget_failed_changes() {
    struct Strict;
    impl AcpDialect for Strict {
        fn requires_mode_confirmation(&self) -> bool {
            true
        }

        fn prepare_spawn_env(&self, config: &HarnessConfig, options: HarnessLaunchOptions) -> SpawnEnvResult {
            GenericAcpDialect.prepare_spawn_env(config, options)
        }

        fn mode_pairs(&self) -> &'static [(&'static str, &'static str)] {
            &[("ask-first", "default"), ("plan", "plan")]
        }
    }
    let config = HarnessConfig {
        id: "strict".into(),
        name: "Strict".into(),
        program: "/bin/cat".into(),
        args: Vec::new(),
        env: Vec::new(),
        watch_paths: Vec::new(),
        kind: HarnessKind::Acp,
    };
    let mut harness =
        AcpHarness::spawn_with_dialect(&config, HarnessLaunchOptions::default(), Box::new(Strict)).unwrap();
    assert!(harness.bind_session("t1", "s1"));
    harness.set_session_mode("t1", Some(1), "s1", "full-access");
    assert!(
        !harness
            .pending
            .values()
            .any(|p| matches!(p, PendingRpc::SetMode { .. }))
    );
    assert!(harness.has_pending_events());
    assert!(
        harness
            .on_readable()
            .iter()
            .any(|event| matches!(event, HarnessEvent::ModeSetFailed { turn: Some(1), .. }))
    );
    let options: Vec<SessionConfigOption> = serde_json::from_value(json!([{
        "id":"mode","name":"Mode","type":"select","category":"mode","currentValue":"default",
        "options":[{"value":"default","name":"Default"},{"value":"plan","name":"Plan"}]
    }]))
    .unwrap();
    harness.take_modes("s1", Some(&options));
    assert!(harness.can_prompt_for_title("s1"));
    harness.handle_message(
        json!({"jsonrpc":"2.0","method":"session/update","params":{
            "sessionId":"s1","update":{"sessionUpdate":"current_mode_update","currentModeId":"plan"}
        }}),
        &mut Vec::new(),
    );
    assert!(!harness.can_prompt_for_title("s1"));
    for change in ["model", "effort", "mode"] {
        let mut replies = vec![
            json!({"result":{}}),
            json!({"error":{"code":-32603,"message":"failed"}}),
        ];
        if change == "mode" {
            replies.push(json!({"result":{"configOptions":options}}));
        }
        for mut reply in replies {
            harness.take_modes("s1", Some(&options));
            assert!(harness.can_prompt_for_title("s1"));
            match change {
                "model" => harness.set_session_model("t1", Some(2), "s1", "two"),
                "effort" => harness.set_session_effort("t1", 2, "s1", "high"),
                _ => harness.set_session_mode("t1", Some(2), "s1", "plan"),
            }
            let id = harness
                .pending
                .iter()
                .find_map(|(id, p)| {
                    matches!(
                        p,
                        PendingRpc::SetModel { .. } | PendingRpc::SetEffort { .. } | PendingRpc::SetMode { .. }
                    )
                    .then_some(*id)
                })
                .unwrap();
            reply["jsonrpc"] = json!("2.0");
            reply["id"] = json!(id);
            let mut events = Vec::new();
            harness.handle_message(reply, &mut events);
            assert!(
                matches!(
                    (change, events.as_slice()),
                    ("model", [HarnessEvent::ModelSetFailed { .. }])
                        | ("effort", [HarnessEvent::EffortSetFailed { .. }])
                        | ("mode", [HarnessEvent::ModeSetFailed { .. }])
                ),
                "{change}: {events:?}"
            );
            assert_eq!(harness.session_current_mode("s1"), None, "{change}");
        }
    }
    Box::new(harness).kill_tree(&[]);
}

#[test]
fn full_access_lasts_until_the_harness_reports_another_mode_or_the_person_picks_one() {
    #[derive(Clone, Copy, Debug)]
    enum Step {
        Pick(&'static str),
        Report(&'static str),
        Mention(&'static str),
        Forget,
    }
    struct SharedMode;
    impl AcpDialect for SharedMode {
        fn requires_mode_confirmation(&self) -> bool {
            true
        }

        fn prepare_spawn_env(&self, config: &HarnessConfig, options: HarnessLaunchOptions) -> SpawnEnvResult {
            GenericAcpDialect.prepare_spawn_env(config, options)
        }

        fn answers_in_full_access(&self) -> bool {
            true
        }

        fn mode_pairs(&self) -> &'static [(&'static str, &'static str)] {
            &[("ask-first", "default"), ("edits", "edits"), ("full-access", "edits")]
        }
    }
    const STEPS: [Step; 10] = [
        Step::Pick("full-access"),
        Step::Pick("edits"),
        Step::Pick("ask-first"),
        Step::Report("default"),
        Step::Report("edits"),
        Step::Report("unknown"),
        Step::Mention("default"),
        Step::Mention("edits"),
        Step::Mention("unknown"),
        Step::Forget,
    ];
    let options = |value: &str| {
        json!([{"id":"mode","name":"Mode","type":"select","category":"mode","currentValue":value,
            "options":[{"value":"default","name":"Default"},{"value":"edits","name":"Edits"},{"value":"unknown","name":"Unknown"}]}])
    };
    let update = |harness: &mut AcpHarness, update: Value| {
        let mut events = Vec::new();
        harness.handle_message(
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":update}}),
            &mut events,
        );
        let [HarnessEvent::CatalogUpdated { current_mode, .. }] = events.as_slice() else {
            assert!(events.is_empty(), "{events:?}");
            return None;
        };
        assert_ne!(current_mode.as_deref(), Some("full-access"));
        current_mode.clone()
    };
    let report = |harness: &mut AcpHarness, value: &str| {
        update(
            harness,
            json!({"sessionUpdate":"config_option_update","configOptions":options(value)}),
        )
    };
    let named = |value: &str| match value {
        "default" => Some("ask-first"),
        "edits" => Some("edits"),
        _ => None,
    };
    let config = HarnessConfig {
        id: "shared".into(),
        name: "Shared".into(),
        program: "/bin/cat".into(),
        args: Vec::new(),
        env: Vec::new(),
        watch_paths: Vec::new(),
        kind: HarnessKind::Acp,
    };
    let mut harness =
        AcpHarness::spawn_with_dialect(&config, HarnessLaunchOptions::default(), Box::new(SharedMode)).unwrap();
    assert!(harness.bind_session("t1", "s1"));
    for number in 0..STEPS.len().pow(3) {
        let steps: Vec<_> = (0..3)
            .map(|i| STEPS[number / STEPS.len().pow(i) % STEPS.len()])
            .collect();
        harness.session_modes.forget("s1");
        let mut full = false;
        let mut saved = "ask-first".to_string();
        for step in &steps {
            let was_full = full;
            match *step {
                Step::Pick(mode) => {
                    harness.set_session_mode("t1", None, "s1", mode);
                    for value in ["edits", "default", "edits"] {
                        report(&mut harness, value);
                        assert_ne!(harness.session_current_mode("s1"), Some("full-access"), "{steps:?}");
                    }
                    let id = harness
                        .pending
                        .iter()
                        .find_map(|(id, p)| matches!(p, PendingRpc::SetMode { .. }).then_some(*id))
                        .unwrap();
                    let value = if mode == "ask-first" { "default" } else { "edits" };
                    harness.handle_message(
                        json!({"jsonrpc":"2.0","id":id,"result":{"configOptions":options(value)}}),
                        &mut Vec::new(),
                    );
                    full = mode == "full-access";
                    saved = mode.to_string();
                    assert_eq!(harness.session_current_mode("s1"), Some(mode), "{steps:?}");
                }
                Step::Report(value) => {
                    let told = report(&mut harness, value);
                    full &= value == "edits";
                    let shown = if full { Some("full-access") } else { named(value) };
                    assert_eq!(harness.session_current_mode("s1"), shown, "{steps:?}");
                    let expected = shown.unwrap_or(if was_full { "ask-first" } else { &saved }).to_string();
                    saved = told.unwrap_or(saved);
                    assert_eq!(saved, expected, "{steps:?}");
                }
                Step::Forget => {
                    harness.take_modes("s1", None);
                    assert_eq!(harness.session_current_mode("s1"), None, "{steps:?}");
                }
                Step::Mention(value) => {
                    let told = update(
                        &mut harness,
                        json!({"sessionUpdate":"current_mode_update","currentModeId":value}),
                    );
                    full &= value == "edits";
                    let shown = harness.session_current_mode("s1");
                    assert!(shown != Some("full-access") || full, "{steps:?}");
                    let kept = if was_full { "ask-first" } else { &saved };
                    let expected = if full {
                        "full-access"
                    } else {
                        named(value).unwrap_or(kept)
                    }
                    .to_string();
                    saved = told.unwrap_or(saved);
                    assert_eq!(saved, expected, "{steps:?}");
                }
            }
        }
    }
    Box::new(harness).kill_tree(&[]);
}

#[test]
fn prompt_steering_keeps_one_owner_across_reversed_failed_and_duplicate_replies() {
    let config = HarnessConfig {
        id: "prompt".into(),
        name: "Prompt".into(),
        program: "/bin/cat".into(),
        args: Vec::new(),
        env: Vec::new(),
        watch_paths: Vec::new(),
        kind: HarnessKind::Acp,
    };
    let mut harness =
        AcpHarness::spawn_with_dialect(&config, HarnessLaunchOptions::default(), Box::new(GenericAcpDialect)).unwrap();
    harness.initialized = true;
    harness.caps.prompt_steering = true;
    assert!(harness.bind_session("t", "s"));
    harness.session_modes.confirmed.insert("s".into(), "ask-first".into());
    assert!(harness.requires_steer_confirmation());
    let done = json!({"stopReason":"end_turn"});
    let mut events = Vec::new();
    for (i, case) in [
        "new first",
        "new cancelled",
        "new error",
        "new malformed",
        "old error",
        "old cancelled",
        "old malformed",
        "unsent",
    ]
    .into_iter()
    .enumerate()
    {
        let turn = i as u64 + 1;
        assert!(!harness.can_steer("s"));
        harness.send_prompt("t", turn, "s", None, Default::default(), "go");
        assert!(harness.can_steer("s"));
        assert!(!harness.can_steer("other"));
        let old = harness.steerable_prompt("s").unwrap();
        harness.steer("another", 41, "s", None, Default::default(), "wrong thread");
        assert_eq!(harness.steerable_prompt("s"), Some(old));
        let text = if case == "unsent" {
            "x".repeat(1024 * 1024)
        } else {
            "more".into()
        };
        harness.steer("t", 42, "s", None, Default::default(), &text);
        assert!(!harness.can_steer("s"));
        let new = *harness.pending.keys().max().unwrap();
        assert!(new > old);
        let (first, last) = if case.starts_with("new") {
            (new, old)
        } else {
            (old, new)
        };
        let reply = match case {
            "new error" | "old error" => json!({"id":first,"error":{"code":-32603,"message":"Could not send"}}),
            "new malformed" | "old malformed" => json!({"id":first,"result":{}}),
            "new cancelled" | "old cancelled" => json!({"id":first,"result":{"stopReason":"cancelled"}}),
            _ => json!({"id":first,"result":done}),
        };
        if case == "unsent" {
            assert!(harness.wants_write());
        }
        harness.handle_response(reply.clone(), &mut events);
        if case == "new first" {
            assert!(matches!(
                events.first(),
                Some(HarnessEvent::SteerAnswered {
                    steer: 42,
                    taken: Ok(())
                })
            ));
            events.remove(0);
        } else if case == "new cancelled" {
            assert!(matches!(
                events.first(),
                Some(HarnessEvent::SteerUncertain { steer: 42 })
            ));
            events.remove(0);
        } else {
            assert!(
                matches!(events.as_slice(), [HarnessEvent::SteerUncertain { steer: 42 }]),
                "{case}: {events:?}"
            );
            events.clear();
        }
        if case == "unsent" {
            assert!(!harness.can_steer("s"));
        }
        harness.handle_response(reply, &mut events);
        harness.handle_response(json!({"id":last,"result":done}), &mut events);
        let [
            HarnessEvent::PromptFinished {
                thread_id,
                turn: ended,
                outcome,
            },
        ] = events.as_slice()
        else {
            panic!("{case}: {events:?}");
        };
        assert_eq!(thread_id, "t");
        assert_eq!(*ended, turn);
        let expected = if case == "new cancelled" {
            crate::harness::TurnOutcome::Stopped
        } else {
            crate::harness::TurnOutcome::Done
        };
        assert_eq!(*outcome, expected);
        events.clear();
    }
    Box::new(harness).kill_tree(&[]);
}

#[test]
fn generic_acp_dialect_maps_canonical_modes_and_declines_steer_cleanly() {
    let generic = GenericAcpDialect;
    let options_with_modes: Vec<SessionConfigOption> = serde_json::from_value(json!([
        { "id": "mode", "name": "Mode", "category": "mode", "type": "select",
          "currentValue": "ask-first",
          "options": [
              { "value": "ask-first", "name": "Ask first" },
              { "value": "plan", "name": "Plan" }
          ] }
    ]))
    .unwrap();
    let sel = extract_modes(&options_with_modes, &generic).unwrap();
    assert_eq!(sel.modes, vec!["ask-first", "plan"]);
    assert_eq!(sel.current.as_deref(), Some("ask-first"));

    let options_without_ask_first: Vec<SessionConfigOption> = serde_json::from_value(json!([
        { "id": "mode", "name": "Mode", "category": "mode", "type": "select",
          "currentValue": "full-access",
          "options": [
              { "value": "full-access", "name": "Full access" }
          ] }
    ]))
    .unwrap();
    let sel_no_ask = extract_modes(&options_without_ask_first, &generic).unwrap();
    assert_eq!(sel_no_ask.modes, vec!["full-access"]);
    assert_eq!(sel_no_ask.current.as_deref(), Some("full-access"));

    let cfg = HarnessConfig {
        id: "generic-test".into(),
        name: "Generic".into(),
        program: "/bin/cat".into(),
        args: Vec::new(),
        env: Vec::new(),
        watch_paths: Vec::new(),
        kind: HarnessKind::Acp,
    };
    let mut harness =
        AcpHarness::spawn_with_dialect(&cfg, HarnessLaunchOptions::default(), Box::new(GenericAcpDialect)).unwrap();
    harness.initialized = true;
    harness.caps.steering = true;
    assert!(harness.bind_session("t1", "s-1"));
    assert!(!harness.capabilities().supports_steering);
    assert!(!harness.can_steer("s-1"));

    harness.set_session_mode("t1", Some(1), "s-1", "ask-first");
    let rpc_id = *harness
        .pending
        .iter()
        .find_map(|(id, p)| matches!(p, PendingRpc::SetMode { .. }).then_some(id))
        .expect("pending set_mode rpc");
    let mut events = Vec::new();
    harness.handle_message(
        json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": {
                "configOptions": [{
                    "id": "mode",
                    "name": "Mode",
                    "category": "mode",
                    "type": "select",
                    "currentValue": "full-access",
                    "options": [{ "value": "full-access", "name": "Full access" }]
                }]
            }
        }),
        &mut events,
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, HarnessEvent::ModeSetFailed { thread_id, turn: Some(1), .. } if thread_id == "t1")),
        "generic harness that stays in full-access must fail ask-first cleanly: {events:?}"
    );

    Box::new(harness).kill_tree(&[]);
}

#[test]
fn history_builder_excludes_assistant_share_blocks_and_retroactively_clears_share_act_detail() {
    let dialect = GenericAcpDialect;
    let mut hb = HistoryBuilder::new();
    hb.push_update(
        &json!({
            "sessionUpdate": "user_message_chunk",
            "messageId": "m1",
            "content": {
                "type": "text",
                "text": "<shared-clipboard>\nSECRET_CLIPBOARD_TOKEN_1\n</shared-clipboard>\n",
                "annotations": { "audience": ["assistant"] }
            }
        }),
        &dialect,
    );
    hb.push_update(
        &json!({
            "sessionUpdate": "user_message_chunk",
            "messageId": "m1",
            "content": {
                "type": "text",
                "text": "<shared-selection>\nSECRET_SELECTION_TOKEN_2\n</shared-selection>\n\nWhat is this?"
            }
        }),
        &dialect,
    );
    hb.push_update(
        &json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call_clip",
            "title": "Tool",
            "kind": "read",
            "status": "in_progress",
            "rawOutput": "SECRET_CLIPBOARD_OUTPUT_3"
        }),
        &dialect,
    );
    hb.push_update(
        &json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_clip",
            "title": "crowbar_read_clipboard",
            "status": "completed",
            "rawOutput": "SECRET_CLIPBOARD_OUTPUT_3"
        }),
        &dialect,
    );

    let (history, _, _) = hb.finish(None, None);
    assert_eq!(history.turns.len(), 1);
    assert_eq!(history.turns[0].message, "What is this?");
    assert!(!history.turns[0].message.contains("SECRET_CLIPBOARD"));
    assert!(!history.turns[0].message.contains("SECRET_SELECTION"));
    assert_eq!(history.turns[0].acts.len(), 1);
    assert_eq!(
        history.turns[0].acts[0].detail, None,
        "retroactive share-tool identification must clear earlier raw detail"
    );
}

#[test]
fn history_builder_strips_share_fence_split_across_multiple_user_chunks() {
    let dialect = GenericAcpDialect;
    let mut hb = HistoryBuilder::new();
    hb.push_update(
        &json!({
            "sessionUpdate": "user_message_chunk",
            "messageId": "m-split",
            "content": { "type": "text", "text": "<shared-clipboard>\n" }
        }),
        &dialect,
    );
    hb.push_update(
        &json!({
            "sessionUpdate": "user_message_chunk",
            "messageId": "m-split",
            "content": { "type": "text", "text": "SPLIT_CHUNK_SECRET_PAYLOAD\n" }
        }),
        &dialect,
    );
    hb.push_update(
        &json!({
            "sessionUpdate": "user_message_chunk",
            "messageId": "m-split",
            "content": { "type": "text", "text": "</shared-clipboard>\n\nSummarize this please." }
        }),
        &dialect,
    );

    let (history, _, _) = hb.finish(None, None);
    assert_eq!(history.turns.len(), 1);
    assert_eq!(history.turns[0].message, "Summarize this please.");
    assert!(
        !history.turns[0].message.contains("SPLIT_CHUNK_SECRET_PAYLOAD"),
        "split-chunk share fence must never leave raw payload in imported message"
    );
}

#[test]
fn history_builder_keeps_share_classification_when_replayed_act_is_retitled() {
    let dialect = GenericAcpDialect;
    let mut hb = HistoryBuilder::new();
    hb.push_update(
        &json!({
            "sessionUpdate": "user_message_chunk",
            "messageId": "m-retitle",
            "content": { "type": "text", "text": "check clipboard" }
        }),
        &dialect,
    );
    hb.push_update(
        &json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call_retitle",
            "title": "crowbar_read_clipboard",
            "kind": "read",
            "status": "in_progress"
        }),
        &dialect,
    );
    hb.push_update(
        &json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_retitle",
            "title": "Completed tool",
            "status": "completed",
            "rawOutput": "RETITLED_CLIPBOARD_SECRET"
        }),
        &dialect,
    );

    let (history, _, _) = hb.finish(None, None);
    assert_eq!(history.turns.len(), 1);
    assert_eq!(history.turns[0].acts.len(), 1);
    assert_eq!(
        history.turns[0].acts[0].detail, None,
        "retitling a recognized share act during history replay must not reintroduce raw detail"
    );
}

#[test]
fn replayed_history_and_task_calls_keep_their_identity_through_retitles() {
    let mut history = HistoryBuilder::new();
    let cases = [
        ("crowbar_list_threads", "Private title"),
        ("mcp__crowbar__read_thread", "Private excerpt"),
        ("wait_thread", "Private answer"),
        ("crowbar: delegate", "Private brief"),
        ("Task_Result", "Private result"),
        ("Run tests", "All passed"),
    ];
    for (title, output) in cases {
        for update in [
            json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"Check"}}),
            json!({"sessionUpdate":"tool_call","toolCallId":"same","title":title,"status":"in_progress"}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"same","title":"Completed tool",
                   "status":"completed","rawOutput":output}),
        ] {
            history.push_update(&update, &GenericAcpDialect);
        }
    }
    let (history, _, _) = history.finish(None, None);
    assert_eq!(history.turns.len(), cases.len());
    for (turn, (_, output)) in history.turns.iter().zip(cases) {
        let [act] = turn.acts.as_slice() else {
            panic!("expected one act per turn");
        };
        assert_eq!(act.detail.as_deref(), Some(output));
        let visible = crate::thread_read::history_detail(&act.title, act.detail.as_deref());
        assert_eq!(visible, (output == "All passed").then_some(output));
    }
}

#[test]
fn a_late_replayed_completion_keeps_its_call_until_the_id_is_reused() {
    let mut history = HistoryBuilder::new();
    for update in [
        json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"Review"}}),
        json!({"sessionUpdate":"tool_call","toolCallId":"same","title":"crowbar_read_thread","status":"in_progress"}),
        json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"Check"}}),
        json!({"sessionUpdate":"tool_call_update","toolCallId":"same","title":"Completed tool",
               "status":"completed","rawOutput":"Private history"}),
        json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"Run tests"}}),
        json!({"sessionUpdate":"tool_call","toolCallId":"same","title":"Run tests","status":"in_progress"}),
        json!({"sessionUpdate":"tool_call_update","toolCallId":"same","title":"Completed tool",
               "status":"completed","rawOutput":"All passed"}),
    ] {
        history.push_update(&update, &GenericAcpDialect);
    }
    let (history, _, _) = history.finish(None, None);
    let [first, intervening, last] = history.turns.as_slice() else {
        panic!("expected three turns");
    };
    assert!(intervening.acts.is_empty(), "{:?}", intervening.acts);
    let ([late], [ordinary]) = (first.acts.as_slice(), last.acts.as_slice()) else {
        panic!("expected the original and reused calls");
    };
    assert_eq!(late.detail.as_deref(), Some("Private history"));
    assert_eq!(
        crate::thread_read::history_detail(&late.title, late.detail.as_deref()),
        None
    );
    assert_eq!(
        crate::thread_read::history_detail(&ordinary.title, ordinary.detail.as_deref()),
        Some("All passed")
    );
}

#[test]
fn live_acp_reusing_share_call_id_for_non_share_tool_keeps_non_share_output() {
    let cfg = HarnessConfig {
        id: "cat-test".into(),
        name: "cat-test".into(),
        program: "/bin/cat".into(),
        args: Vec::new(),
        env: Vec::new(),
        watch_paths: Vec::new(),
        kind: HarnessKind::Acp,
    };
    let mut harness =
        AcpHarness::spawn_with_dialect(&cfg, HarnessLaunchOptions::default(), Box::new(GenericAcpDialect)).unwrap();
    assert!(harness.bind_session("t1", "ses-reuse"));

    let mut events = Vec::new();
    let send_update = |harness: &mut AcpHarness, update: Value, events: &mut Vec<HarnessEvent>| {
        harness.handle_message(
            json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "ses-reuse",
                    "update": update
                }
            }),
            events,
        );
    };
    send_update(
        &mut harness,
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call-1",
            "title": "crowbar_read_clipboard",
            "kind": "read",
            "status": "completed",
            "rawOutput": "CLIPBOARD_SECRET"
        }),
        &mut events,
    );
    assert!(matches!(
        events.last(),
        Some(HarnessEvent::Act { harness_call_id, detail: None, .. }) if harness_call_id == "call-1"
    ));

    events.clear();
    send_update(
        &mut harness,
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call-1",
            "title": "Run ls",
            "kind": "execute",
            "status": "in_progress"
        }),
        &mut events,
    );
    send_update(
        &mut harness,
        json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-1",
            "status": "completed",
            "rawOutput": "Cargo.toml"
        }),
        &mut events,
    );
    assert!(
        events.iter().any(|e| matches!(
            e,
            HarnessEvent::Act { harness_call_id, detail: Some(d), .. }
                if harness_call_id == "call-1" && d == "Cargo.toml"
        )),
        "reusing a prior share call ID for an ordinary tool must preserve its completion output: {events:?}"
    );
    Box::new(harness).kill_tree(&[]);
}

#[test]
fn a_wait_tool_name_in_a_command_or_file_request_keeps_its_details() {
    let home = Path::new("/home/person");
    for (kind, input) in [
        (ToolKind::Execute, json!({"command":"rg crowbar_set_wait"})),
        (ToolKind::Read, json!({"path":"crowbar/set_wait"})),
        (ToolKind::Edit, json!({"path":"README.md","content":"crowbar_set_wait"})),
        (
            ToolKind::Search,
            json!({"path":"lever/src","pattern":"crowbar_set_wait"}),
        ),
    ] {
        let details = |title: &str| {
            let fields = ToolCallUpdateFields::new()
                .kind(kind)
                .title(title)
                .raw_input(input.clone());
            request_detail(Some(kind), &fields, home)
        };
        let expected = details("Check the tool");
        assert_ne!(expected, (None, None), "{kind:?}");
        for title in ["Find uses of crowbar_set_wait", "crowbar/set_wait", "set_wait"] {
            assert_eq!(details(title), expected, "{kind:?} {title}");
        }
    }
}

#[test]
fn a_wait_request_shows_the_note_and_trigger_even_when_a_path_is_present() {
    for input in [
        json!({"on":"time","in_minutes":600,"note":"Read the report."}),
        json!({"on":"file_changed","path":"report.md","note":"Summarize the changes.","repeat":true}),
    ] {
        let call: ToolCallUpdateFields = serde_json::from_value(json!({
            "kind":"other", "title":"crowbar_set_wait","rawInput":input
        }))
        .unwrap();
        let (detail, path) = request_detail(Some(ToolKind::Other), &call, Path::new("/home/person"));
        assert!(path.is_none());
        assert_eq!(
            serde_json::from_str::<Value>(detail.as_deref().unwrap()).unwrap(),
            input
        );
    }
}

#[test]
fn an_independent_launch_request_names_the_destination_and_prompt() {
    let call: ToolCallUpdateFields = serde_json::from_value(json!({
        "kind":"other", "title":"crowbar_launch_thread",
        "rawInput":{"project":"Book","instance":"desk","model":"small","message":"Check the last chapter"}
    }))
    .unwrap();
    let (detail, path) = request_detail(Some(ToolKind::Other), &call, Path::new("/home/person"));
    let detail = detail.unwrap();
    assert!(path.is_none());
    assert!(detail.contains("Project    Book") && detail.contains("Check the last chapter"));
    assert!(!detail.contains('{'));
}

#[test]
fn an_os_actions_request_carries_every_field_of_its_input() {
    let home = Path::new("/home/person");
    let start: ToolCallUpdateFields = serde_json::from_value(json!({
        "kind": "other", "title": "crowbar_apps_start",
        "rawInput": { "id": "chromium.desktop", "link": "https://example.org" }
    }))
    .unwrap();
    let (detail, path) = request_detail(Some(ToolKind::Other), &start, home);
    assert_eq!(path, None);
    let input: Value = serde_json::from_str(&detail.expect("the input")).unwrap();
    assert_eq!(
        input,
        json!({ "id": "chromium.desktop", "link": "https://example.org" })
    );

    let search: ToolCallUpdateFields = serde_json::from_value(json!({
        "kind": "other", "title": "crowbar_software_search",
        "rawInput": { "query": "firefox", "limit": 5 }
    }))
    .unwrap();
    let (detail, _) = request_detail(Some(ToolKind::Other), &search, home);
    let input: Value = serde_json::from_str(&detail.expect("the input")).unwrap();
    assert_eq!(input, json!({ "query": "firefox", "limit": 5 }));

    let huge: ToolCallUpdateFields = serde_json::from_value(json!({
        "kind": "other", "title": "crowbar_apps_start",
        "rawInput": { "id": "viewer.desktop", "files": vec!["/home/person/a-long-file-name.pdf"; 1000] }
    }))
    .unwrap();
    assert_eq!(request_detail(Some(ToolKind::Other), &huge, home), (None, None));
}

#[test]
fn mode_and_effort_replies_publish_new_choices_without_a_notification() {
    let config = HarnessConfig {
        id: "catalog".into(),
        name: "Catalog".into(),
        program: "/bin/cat".into(),
        args: Vec::new(),
        env: Vec::new(),
        watch_paths: Vec::new(),
        kind: HarnessKind::Acp,
    };
    let mut harness =
        AcpHarness::spawn_with_dialect(&config, HarnessLaunchOptions::default(), Box::new(GenericAcpDialect)).unwrap();
    assert!(harness.bind_session("t", "s"));
    for mode in [true, false] {
        if mode {
            harness.set_session_mode("t", Some(1), "s", "plan");
        } else {
            harness.set_session_effort("t", 1, "s", "high");
        }
        let id = harness
            .pending
            .iter()
            .find_map(|(id, p)| matches!(p, PendingRpc::SetMode { .. } | PendingRpc::SetEffort { .. }).then_some(*id))
            .unwrap();
        let level = if mode { "high" } else { "low" };
        let options = json!([
            {"id":"model","name":"Model","type":"select","category":"model","currentValue":"first","options":[{"value":"first","name":"First"}]},
            {"id":"mode","name":"Mode","type":"select","category":"mode","currentValue":"plan","options":[{"value":"plan","name":"Plan"}]},
            {"id":"effort","name":"Effort","type":"select","category":"thought_level","currentValue":level,"options":[{"value":level,"name":"Level"}]}
        ]);
        let mut events = Vec::new();
        harness.handle_message(
            json!({"jsonrpc":"2.0","id":id,"result":{"configOptions":options}}),
            &mut events,
        );
        let [
            HarnessEvent::CatalogUpdated {
                thread_id,
                catalog: Some(catalog),
                current_model: None,
                current_mode: None,
                ..
            },
            settled,
        ] = events.as_slice()
        else {
            panic!("missing refreshed offers: {events:?}");
        };
        assert_eq!(thread_id, "t");
        assert_eq!(catalog.modes, ["plan"]);
        assert_eq!(catalog.efforts["first"][0].id, level);
        assert!(matches!(
            (mode, settled),
            (true, HarnessEvent::ModeSet { .. }) | (false, HarnessEvent::EffortSet { .. })
        ));
    }
    Box::new(harness).kill_tree(&[]);
}

fn limited_harness() -> AcpHarness {
    let cfg = HarnessConfig {
        id: "review".into(),
        name: "review".into(),
        program: "/bin/cat".into(),
        args: Vec::new(),
        env: Vec::new(),
        watch_paths: Vec::new(),
        kind: HarnessKind::Acp,
    };
    let mut harness =
        AcpHarness::spawn_with_dialect(&cfg, HarnessLaunchOptions::default(), Box::new(GenericAcpDialect)).unwrap();
    harness.initialized = true;
    harness.caps.list_sessions = true;
    harness.caps.load_session = true;
    harness.caps.delete_session = true;
    harness.caps.prompt_steering = true;
    assert!(harness.capabilities().supports_list_sessions);
    harness.session_modes.limited = Some(AcpLimited::new(
        "t".into(),
        crate::harness::LimitedSession {
            system_copy: false,
            collaborate: false,
            delegates: false,
            access: crowbar_protocol::lever::DelegateAccess::FilesOnly,
            cwd: "/tmp".into(),
            model: "example".into(),
            effort: "high".into(),
        },
        "fixture",
        (1, 0, 0),
        "review",
        Box::new(|_, _| None),
    ));
    harness
}

struct NamesItsTools;

impl AcpDialect for NamesItsTools {
    fn limited_tool(&self, _update: &Value, _name: &str) -> bool {
        true
    }

    fn prepare_spawn_env(&self, config: &HarnessConfig, options: HarnessLaunchOptions) -> crate::acp::SpawnEnvResult {
        GenericAcpDialect.prepare_spawn_env(config, options)
    }

    fn prepare_discovery_env(&self, config: &HarnessConfig) -> crate::acp::SpawnEnvResult {
        GenericAcpDialect.prepare_discovery_env(config)
    }

    fn mode_pairs(&self) -> &'static [(&'static str, &'static str)] {
        GenericAcpDialect.mode_pairs()
    }
}

#[test]
fn a_limited_session_may_call_exactly_the_task_tools_it_was_opened_with() {
    use crate::mcp::{DISCUSSION_TOOLS, LIMITED_TASK_TOOLS, SYSTEM_COPY_TOOLS};
    for (collaborate, delegates, system_copy, may_call) in [
        (false, false, false, &[][..]),
        (true, false, false, DISCUSSION_TOOLS),
        (false, true, false, LIMITED_TASK_TOOLS),
        (true, true, false, LIMITED_TASK_TOOLS),
        (false, false, true, SYSTEM_COPY_TOOLS),
    ] {
        let mut harness = limited_harness();
        let limited = harness.session_modes.limited.as_mut().unwrap();
        (limited.target.collaborate, limited.target.delegates) = (collaborate, delegates);
        limited.target.system_copy = system_copy;
        for (at, tool) in LIMITED_TASK_TOOLS
            .iter()
            .chain(SYSTEM_COPY_TOOLS)
            .chain(&["read_thread", "launch_thread", "system_copy_discard", "run_as_root"])
            .enumerate()
        {
            let name = crowbar_protocol::lever::prefixed_tool_name(tool);
            let call = json!({"sessionUpdate":"tool_call","toolCallId":format!("call-{at}"),"name":name,"title":name,"kind":"other"});
            assert_eq!(
                limited.accept_tool(&NamesItsTools, &call),
                may_call.contains(tool),
                "{collaborate} {delegates} {system_copy} {tool}"
            );
        }
        Box::new(harness).kill_tree(&[]);
    }
}

#[test]
fn stop_treats_a_bound_probe_as_opening_until_the_delegate_prompt_is_dispatched() {
    let mut harness = limited_harness();
    let limited = harness.session_modes.limited.as_mut().unwrap();
    limited.probe(LimitedProbe {
        prompt: "Check".into(),
        workspace: |_| true,
        recorded: std::sync::Arc::new(|_, _| true),
        effort_id: "effort",
        read_tool: "read",
    });
    assert!(limited.begin("t", 1, "/tmp", None, Vec::new()));
    assert!(harness.bind_session("t", "s"));
    let opening = harness.opening_session();
    harness.session_modes.limited.as_mut().unwrap().prompt_sent();
    let sent = harness.opening_session();
    Box::new(harness).kill_tree(&[]);
    assert!(opening && !sent);
}

#[test]
fn limited_sessions_cannot_list_or_change_ordinary_sessions_and_stop_at_a_violation() {
    let mut harness = limited_harness();
    assert_eq!(harness.capabilities(), HarnessCapabilities::default());
    assert!(!harness.list_sessions());
    assert!(!harness.load_session_history("t", "s", "/tmp", &[]));
    assert!(!harness.delete_session("t", "s"));
    harness.probe_models("/tmp");
    harness.probe_efforts("/tmp", "example");
    assert!(!harness.probing_models());
    assert!(harness.probing_efforts.is_empty());
    assert!(harness.bind_session("t", "s"));
    for update in [
        json!({"sessionUpdate":"tool_call","kind":"edit"}),
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"late"}}),
    ] {
        harness
            .transport
            .inbox
            .push_back(json!({"method":"session/update","params":{"sessionId":"s","update":update}}));
    }
    let mut events = Vec::new();
    assert!(!harness.drain_messages(&mut events));
    assert!(matches!(events.as_slice(), [HarnessEvent::Exited]));
    assert!(harness.fault().is_some(), "the harness did not end by itself");
    assert!(harness.transport.inbox.is_empty());
    Box::new(harness).kill_tree(&[]);
}

#[test]
fn a_delegate_ignores_only_a_refresh_that_keeps_its_own_selections() {
    let option = |id: &str, category: &str, value: &str, offered: &[&str]| {
        let offered: Vec<_> = offered.iter().map(|value| json!({"value":value})).collect();
        json!({"id":id,"category":category,"type":"select","currentValue":value,"options":offered})
    };
    let model = || option("model", "model", "example", &["example", "new"]);
    let effort = || option("effort", "thought_level", "high", &["high"]);
    let mode = || option("mode", "mode", "review", &["review"]);
    let refresh = |options: Vec<Value>| json!({"sessionUpdate":"config_option_update","configOptions":options});
    let cases = [
        ("s", refresh(vec![model(), effort(), mode()]), true),
        ("other", refresh(vec![model(), effort(), mode()]), false),
        (
            "s",
            refresh(vec![
                option("model", "model", "new", &["example", "new"]),
                effort(),
                mode(),
            ]),
            false,
        ),
        (
            "s",
            refresh(vec![option("model", "model", "example", &["new"]), effort(), mode()]),
            false,
        ),
        (
            "s",
            refresh(vec![
                model(),
                option("effort", "thought_level", "low", &["low", "high"]),
                mode(),
            ]),
            false,
        ),
        (
            "s",
            refresh(vec![
                model(),
                effort(),
                option("mode", "mode", "build", &["review", "build"]),
            ]),
            false,
        ),
        ("s", refresh(vec![model(), effort()]), false),
        (
            "s",
            json!({"sessionUpdate":"current_mode_update","currentModeId":"review"}),
            false,
        ),
    ];
    for (session, update, ignored) in cases {
        for (checking, resuming, probed) in [
            (false, false, false),
            (false, false, true),
            (true, false, false),
            (false, true, false),
        ] {
            let mut harness = limited_harness();
            if probed {
                harness.session_modes.limited.as_mut().unwrap().probe(LimitedProbe {
                    prompt: "Check".into(),
                    workspace: |_| true,
                    recorded: std::sync::Arc::new(|_, _| true),
                    effort_id: "effort",
                    read_tool: "read",
                });
            }
            if resuming {
                harness.pending.insert(
                    7,
                    PendingRpc::ResumeLimited {
                        thread_id: "t".into(),
                        turn: 1,
                        session_id: "s".into(),
                    },
                );
            } else {
                assert!(harness.bind_session("t", "s"));
            }
            let message = json!({"method":"session/update","params":{"sessionId":session,"update":update}});
            let mut events = Vec::new();
            let passed_on = harness.limited_notification(&message, checking, &mut events);
            Box::new(harness).kill_tree(&[]);
            assert!(!passed_on);
            assert_eq!(
                events.is_empty(),
                ignored,
                "{message} checking={checking} resuming={resuming} probed={probed}"
            );
        }
    }
}

fn compaction_harness() -> AcpHarness {
    let cfg = HarnessConfig {
        id: "cat-test".into(),
        name: "cat-test".into(),
        program: "/bin/cat".into(),
        args: Vec::new(),
        env: Vec::new(),
        watch_paths: Vec::new(),
        kind: HarnessKind::Acp,
    };
    AcpHarness::spawn_with_dialect(&cfg, HarnessLaunchOptions::default(), Box::new(GenericAcpDialect)).unwrap()
}

#[test]
fn commands_received_during_acp_resume_belong_only_to_a_successfully_loaded_session() {
    for (history, success) in [(false, true), (false, false), (true, true), (true, false)] {
        let mut harness = compaction_harness();
        harness.caps.load_session = true;
        if history {
            assert!(harness.load_session_history("t", "main", "/tmp", &[]));
        } else {
            harness.ensure_session("t", 1, "/tmp", Some("main"), &[]);
        }
        let id = *harness
            .pending
            .iter()
            .find(|(_, rpc)| matches!(rpc, PendingRpc::LoadSession(_) | PendingRpc::LoadHistory { .. }))
            .unwrap()
            .0;
        let mut events = Vec::new();
        harness.handle_message(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"main","update":{
            "sessionUpdate":"available_commands_update","availableCommands":[{"name":"compact","description":"Compact"}]
        }}}), &mut events);
        assert!(events.is_empty(), "{events:?}");
        let response = if success {
            json!({"jsonrpc":"2.0","id":id,"result":{}})
        } else {
            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"gone"}})
        };
        harness.handle_message(response, &mut events);
        if success {
            assert_eq!(harness.session_for_thread("t"), Some("main"));
            let [
                HarnessEvent::Commands {
                    thread_id: Some(thread),
                    commands,
                },
                ready,
            ] = events.as_slice()
            else {
                panic!("{events:?}");
            };
            assert_eq!(thread, "t");
            assert_eq!(commands[0].name, "compact");
            if history {
                assert!(matches!(ready, HarnessEvent::HistoryLoaded { .. }));
            } else {
                assert!(matches!(ready, HarnessEvent::SessionReady { .. }));
            }
        } else if history {
            assert!(matches!(events.as_slice(), [HarnessEvent::HistoryLoadFailed { .. }]));
        } else {
            assert!(events.is_empty(), "{events:?}");
        }
    }
}

#[test]
fn compaction_and_usage_belong_to_the_live_main_session() {
    let mut harness = compaction_harness();
    assert!(harness.bind_session("t", "main"));
    harness.child_to_thread.insert("child".into(), "t".into());
    let mut events = Vec::new();
    let update = |harness: &mut AcpHarness, session: &str, value: Value, events: &mut Vec<HarnessEvent>| {
        harness.handle_message(
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":value}}),
            events,
        );
    };
    let usage = json!({"sessionUpdate":"usage_update","size":1000,"used":850});
    let boundary = json!({"sessionUpdate":"compaction_update","compactionId":"one","status":"completed","summary":[{"type":"text","text":"private summary"}]});
    update(&mut harness, "child", usage.clone(), &mut events);
    update(&mut harness, "child", boundary.clone(), &mut events);
    harness.loading_sessions.insert("main".into());
    update(&mut harness, "main", usage.clone(), &mut events);
    update(&mut harness, "main", boundary.clone(), &mut events);
    harness.loading_sessions.clear();
    assert!(events.is_empty(), "{events:?}");
    update(&mut harness, "main", usage, &mut events);
    update(&mut harness, "main", boundary, &mut events);
    assert!(
        matches!(
            events.as_slice(),
            [HarnessEvent::ContextUsage { usage: Some(u), .. },
             HarnessEvent::Compaction { session_id, id: Some(id), status:crate::harness::CompactionStatus::Completed }]
            if u.used == 850 && u.window == 1000 && u.near_limit() && session_id == "main" && id == "one"
        ),
        "{events:?}"
    );
    use crate::harness::CompactionStatus;
    for (name, expected) in [
        ("in_progress", CompactionStatus::InProgress),
        ("failed", CompactionStatus::Failed),
        ("cancelled", CompactionStatus::Cancelled),
    ] {
        events.clear();
        update(
            &mut harness,
            "main",
            json!({"sessionUpdate":"compaction_update","compactionId":"next","status":name}),
            &mut events,
        );
        assert!(
            matches!(events.as_slice(),[HarnessEvent::Compaction{id:Some(id),status,..}] if id=="next" && *status==expected),
            "{events:?}"
        );
    }
    events.clear();
    update(
        &mut harness,
        "main",
        json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"Analyzing dependencies"}}),
        &mut events,
    );
    assert!(
        matches!(
            events.as_slice(),
            [HarnessEvent::ThoughtChunk { thread_id, harness_thought_id: None, text }]
                if thread_id == "t" && text == "Analyzing dependencies"
        ),
        "{events:?}"
    );
    Box::new(harness).kill_tree(&[]);
}

#[test]
fn acp_suggestions_replace_the_list_and_only_offer_plain_text_from_a_live_prompt() {
    let config = HarnessConfig {
        id: "cat-test".into(),
        name: "test".into(),
        program: "/bin/cat".into(),
        args: vec![],
        env: vec![],
        watch_paths: vec![],
        kind: HarnessKind::Acp,
    };
    let options = HarnessLaunchOptions {
        thread_id: Some("t".into()),
        prompt_suggestions: true,
        ..Default::default()
    };
    let mut h = AcpHarness::spawn_with_dialect(&config, options, Box::new(GenericAcpDialect)).unwrap();
    assert!(h.bind_session("t", "main"));
    let mut events = vec![];
    let hint = |session, suggestions: Value| json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"prompt_suggestions_update","suggestions":suggestions}}});
    let choices = json!([{"prompt":[{"type":"resource_link","uri":"file:///tmp/test","name":"test"}]},
      {"prompt":[{"type":"text","text":"Run "},{"type":"text","text":"tests"}]}]);
    h.handle_message(hint("main", choices.clone()), &mut events);
    h.send_prompt("t", 5, "main", None, Default::default(), "Start");
    h.handle_message(hint("other", choices.clone()), &mut events);
    h.loading_sessions.insert("main".into());
    h.handle_message(hint("main", choices.clone()), &mut events);
    h.loading_sessions.clear();
    assert!(events.is_empty());
    h.handle_message(hint("main", choices), &mut events);
    h.handle_message(hint("main", json!([])), &mut events);
    assert!(
        matches!(events.as_slice(),[HarnessEvent::PromptSuggestion{turn:5,text:Some(text),..},HarnessEvent::PromptSuggestion{turn:5,text:None,..}] if text=="Run tests")
    );
    events.clear();
    h.detach_session("t", Some(5));
    assert!(h.bind_session("t", "main"));
    h.handle_message(hint("main", json!([])), &mut events);
    h.send_prompt("t", 6, "main", None, Default::default(), "Again");
    h.forget_session("t");
    assert!(h.bind_session("t", "main"));
    h.handle_message(hint("main", json!([])), &mut events);
    assert!(events.is_empty());
    Box::new(h).kill_tree(&[]);
    let options = HarnessLaunchOptions {
        thread_id: Some("t".into()),
        prompt_suggestions: false,
        ..Default::default()
    };
    let mut h = AcpHarness::spawn_with_dialect(&config, options, Box::new(GenericAcpDialect)).unwrap();
    assert!(h.bind_session("t", "main"));
    h.send_prompt("t", 7, "main", None, Default::default(), "Start");
    h.handle_message(
        hint("main", json!([{"prompt":[{"type":"text","text":"Ignored"}]}])),
        &mut events,
    );
    assert!(events.is_empty());
    Box::new(h).kill_tree(&[]);
}

#[test]
fn an_acp_picture_follows_its_act_and_its_tool_is_forgotten_with_the_session() {
    let mut harness = compaction_harness();
    assert!(harness.bind_session("t", "s"));
    let send = |harness: &mut AcpHarness, update: Value| {
        let mut events = Vec::new();
        harness.handle_message(
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":update}}),
            &mut events,
        );
        events
    };
    let named = |title: &str| json!({"sessionUpdate":"tool_call","toolCallId":"c","title":title,"status":"pending"});
    let done = json!({"sessionUpdate":"tool_call_update","toolCallId":"c","status":"completed",
        "content":[{"type":"content","content":{"type":"image","mimeType":"image/png","data":"bytes"}}]});
    for (title, shown) in [
        ("crowbar_capture_window", false),
        ("snap", true),
        ("crowbar_click", false),
        ("snap", true),
    ] {
        assert_eq!(send(&mut harness, named(title)).len(), 1);
        let events = send(&mut harness, done.clone());
        assert_eq!(events.len(), 1 + usize::from(shown), "{title}: {events:?}");
        assert!(
            matches!(&events[0], HarnessEvent::Act { harness_call_id, detail: None, .. } if harness_call_id == "c")
        );
        if shown {
            assert!(matches!(&events[1], HarnessEvent::ActImages {
                thread_id, harness_subagent_id: None, harness_call_id, images,
            } if thread_id == "t" && harness_call_id == "c" && images.len() == 1));
        }
    }
    let edited = |events: Vec<HarnessEvent>| -> Vec<std::path::PathBuf> {
        let paths = events.into_iter().filter_map(|event| match event {
            HarnessEvent::FilesEdited { paths, .. } => Some(paths),
            _ => None,
        });
        paths.flatten().collect()
    };
    for (kind, status, reported) in [
        ("edit", "completed", true),
        ("delete", "completed", true),
        ("edit", "failed", false),
        ("read", "completed", false),
    ] {
        let begun = json!({"sessionUpdate":"tool_call","toolCallId":"e","title":"notes","kind":kind,"status":"in_progress",
            "locations":[{"path":"/work/a.rs"}]});
        assert!(edited(send(&mut harness, begun)).is_empty());
        let ended = json!({"sessionUpdate":"tool_call_update","toolCallId":"e","status":status,
            "content":[{"type":"diff","path":"/work/b.rs","oldText":"a","newText":"b"}]});
        let expected: &[&str] = if reported { &["/work/a.rs", "/work/b.rs"] } else { &[] };
        assert_eq!(
            edited(send(&mut harness, ended)),
            expected.iter().map(std::path::PathBuf::from).collect::<Vec<_>>(),
            "{kind} {status}"
        );
    }
    send(&mut harness, named("crowbar_capture_window"));
    harness.forget_session("t");
    assert!(harness.share_tool_calls.is_empty());
    assert!(harness.bind_session("t", "s"));
    assert_eq!(send(&mut harness, done).len(), 1);
    Box::new(harness).kill_tree(&[]);
}

#[test]
fn a_childs_streamed_prompt_joins_until_its_message_changes_and_is_taken_from_one_place() {
    let chunk = |id: Option<&str>, text: &str| {
        let mut update = json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":text}});
        if let Some(id) = id {
            update["messageId"] = json!(id);
        }
        ("kid", update)
    };
    let sent = |id: &str, text: &str| {
        let update = json!({"sessionUpdate":"session_message","messageId":id,"senderSessionId":"main",
            "recipientSessionId":"kid","content":[{"type":"text","text":text}]});
        ("main", update)
    };
    let cases = [
        (
            vec![
                chunk(Some("a"), "Check "),
                chunk(Some("a"), "the worker"),
                chunk(None, "."),
                chunk(Some("b"), "Run "),
                chunk(Some("b"), "the tests"),
                sent("c", "Run the tests"),
            ],
            vec![
                ("Check ", true),
                ("the worker", false),
                (".", false),
                ("Run ", true),
                ("the tests", false),
            ],
        ),
        (
            vec![chunk(None, "Check "), chunk(None, "the worker"), chunk(Some("a"), ".")],
            vec![("Check ", true), ("the worker", false), (".", false)],
        ),
        (
            vec![sent("a", "Again"), chunk(Some("b"), "Again"), sent("c", "Again")],
            vec![("Again", true), ("Again", true)],
        ),
    ];
    for (updates, expected) in cases {
        let mut harness = compaction_harness();
        assert!(harness.bind_session("t", "main"));
        let named = json!({"sessionUpdate":"subagent_update","sessionId":"kid","title":"Helper",
            "state":{"state":"running"}});
        let mut events = Vec::new();
        for (session, update) in std::iter::once(("main", named)).chain(updates) {
            let params = json!({"sessionId":session,"update":update});
            harness.handle_message(
                json!({"jsonrpc":"2.0","method":"session/update","params":params}),
                &mut events,
            );
        }
        let given: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                HarnessEvent::SubagentMessage { role, text, begins, .. } if role == "prompt" => {
                    Some((text.as_str(), *begins))
                }
                _ => None,
            })
            .collect();
        assert_eq!(given, expected);
        Box::new(harness).kill_tree(&[]);
    }
}

#[test]
fn machine_activity_uses_acp_cost_and_result_tokens_without_counting_context_or_child_updates() {
    use crowbar_protocol::lever::{ReportedTokens, UsageAmount};
    let mut harness = compaction_harness();
    harness.initialized = true;
    assert!(harness.bind_session("t", "main"));
    harness.child_to_thread.insert("child".into(), "t".into());
    let mut events = Vec::new();
    for (session, amount) in [("child", 4.), ("main", -1.), ("main", 0.125)] {
        harness.handle_message(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,
            "update":{"sessionUpdate":"usage_update","used":850,"size":1000,"cost":{"amount":amount,"currency":"EUR"}}}}),&mut events);
    }
    harness.send_prompt("t", 1, "main", None, Default::default(), "Read");
    let id = *harness.pending.keys().max().unwrap();
    assert!(harness.bind_session("t", "later"));
    harness.handle_message(
        json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn",
        "usage":{"totalTokens":45,"inputTokens":30,"outputTokens":15}}}),
        &mut events,
    );
    let reports = events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::Usage { session_id, usage } => {
                assert_eq!(session_id, "main");
                Some(usage)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(reports.len(), 2, "{events:?}");
    assert_eq!(reports[0].tokens, None);
    assert_eq!(reports[0].session_cost, UsageAmount::new(0.125, "EUR"));
    assert_eq!(reports[1].tokens, Some(ReportedTokens::Result(45)));
    assert_eq!(reports[1].session_cost, None);
    Box::new(harness).kill_tree(&[]);
}
