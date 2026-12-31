//! Unit tests for Claude Code protocol builders, formatters, permission
//! filtering, and private `0600` MCP configuration handling.

mod reports;
mod schedule;
mod workflow;
use super::events::usable_task_title;
use super::format::{
    CLAUDE_MODES, crowbar_mcp_tool_name, format_exit_plan_mode, format_permission_request, format_tool_call,
    format_tool_result_detail, from_claude_mode, normalize_tool_name, parse_account_auth, parse_ask_user_question,
    parse_initialize_catalog, parse_initialize_commands, redact_claude_text, single_choice_answers_map,
    structured_question_answers_map, to_claude_mode,
};
use super::protocol::{
    allow_control_response, is_valid_uuid, new_uuid_v4, question_updated_input, session_permission_updates,
    user_message_line,
};
use super::transport::{SCRUBBED_CLAUDE_ENV, prepare_spawn_env, probe_args, write_private_mcp_config};
use crate::actions::ActionPermission;
use crate::harness::{AccountRequest, PromptImage};
use crate::mcp::{McpServerSpec, needs_no_second_ask};
use proptest::prelude::*;
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
enum Request {
    Switches(crate::harness::Switches),
    Effort,
    Command { ultracode: bool },
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Answer {
    Refused,
    TakenUnread,
    Taken,
}

fn requests() -> impl Strategy<Value = Vec<(Request, Answer, Option<usize>)>> {
    let state = prop::option::of(any::<bool>());
    let switches = (state.clone(), state).prop_map(|(fast, ultracode)| {
        let asked = [("fast", fast), ("ultracode", ultracode)];
        let asked = asked.into_iter().filter_map(|(id, on)| Some((id.to_owned(), on?)));
        Request::Switches(asked.collect())
    });
    let request = prop_oneof![4 => switches, 1 => Just(Request::Effort), 2 => any::<bool>().prop_map(|ultracode| Request::Command { ultracode })];
    let answer = prop_oneof![2 => Just(Answer::Refused), 1 => Just(Answer::TakenUnread), 1 => Just(Answer::Taken)];
    prop::collection::vec((request, answer, prop::option::weighted(0.8, 0..4usize)), 1..12)
}

proptest! {
    #[test]
    fn no_switch_is_on_unseen_once_settled_whatever_is_answered_and_when(requests in requests()) {
        let mut state = super::switches::SwitchState::default();
        state.read_models(&json!({"models":[{"value":"quick","supportsFastMode":true}]}));
        let reads = |ultracode: bool| json!({"applied":{"ultracode":ultracode,"ultracodeAvailable":true}});
        let offers = state.offers("quick", &reads(false));
        state.start(&reads(false));
        let mut runs: crate::harness::Switches = [("fast".to_owned(), false), ("ultracode".to_owned(), false)].into();
        let mut waiting: Vec<(usize, Option<u64>, Answer, Option<serde_json::Value>)> = Vec::new();
        let mut turned_on = false;
        for (now, (request, answer, after)) in requests.into_iter().enumerate() {
            let ok = answer != Answer::Refused;
            let (number, read) = match request {
                Request::Switches(asked) => {
                    turned_on |= asked.values().any(|on| *on);
                    if ok {
                        runs.extend(asked.clone());
                    }
                    (Some(state.ask(asked)), None)
                }
                Request::Effort => {
                    let (settings, kept) = state.effort_settings("low");
                    if ok {
                        runs.insert("ultracode".into(), settings["ultracode"] == true);
                    }
                    (kept, None)
                }
                Request::Command { ultracode } => {
                    turned_on |= ultracode;
                    runs.insert("ultracode".into(), ultracode);
                    (Some(state.ask_ultracode()), Some(reads(ultracode)))
                }
            };
            if let Some(after) = after {
                waiting.push((now + after, number, answer, read));
            }
            let (due, later) = waiting.into_iter().partition(|(due, ..)| *due <= now);
            waiting = later;
            let due: Vec<_> = due;
            for (_, number, answer, read) in due {
                match (number, read) {
                    (Some(number), Some(read)) if answer == Answer::Taken => {
                        state.read_ultracode(number, &read);
                    }
                    (Some(_), Some(_)) | (None, _) => {}
                    (Some(number), None) if answer == Answer::TakenUnread => state.took_fast(number),
                    (Some(number), None) => state.answered(number, answer == Answer::Taken),
                }
                let seen = state.now(&offers);
                prop_assert!(!state.settled(&offers) || runs.iter().all(|(id, on)| !on || seen[id]), "{runs:?} {seen:?}");
            }
            prop_assert!(turned_on || state.certain(&offers));
        }
        let (certain, seen) = (state.certain(&offers), state.now(&offers));
        for (_, number, answer, _) in waiting.into_iter().filter(|(.., read)| read.is_none()) {
            number.into_iter().for_each(|number| state.answered(number, answer != Answer::Refused));
            prop_assert!(!certain || state.now(&offers) == seen, "{seen:?}");
        }
        let was_off = state.certain(&offers) && state.now(&offers).values().all(|on| !on);
        let off = [("fast".to_owned(), false), ("ultracode".to_owned(), false)].into();
        let last = state.ask(off);
        prop_assert_eq!(state.certain(&offers), was_off);
        state.took_fast(last);
        prop_assert_eq!(state.settle(last, &reads(false)), Ok(()));
        prop_assert!(state.settled(&offers));
        prop_assert!(state.now(&offers).values().all(|on| !on));
    }
}

#[test]
fn a_wait_request_shows_the_note_and_trigger_without_echoing_the_note_in_the_act() {
    let input = json!({"on":"file_changed","path":"report.md","note":"Summarize the changes.","repeat":true});
    let name = "mcp__crowbar__set_wait";
    let home = Path::new("/home/person");
    let request = format_permission_request(name, &input, home, None);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&request.detail.unwrap()).unwrap(),
        input
    );
    for arguments in [input, json!({"on":"time","in_minutes":600,"note":"Read the report."})] {
        let act = format_tool_call(name, &arguments, home, None);
        assert!(act.detail.is_none());
    }
}

#[test]
fn what_was_typed_for_one_model_turns_nothing_on_for_the_next() {
    use super::{ClaudeHarness, PendingControl};
    use crate::harness::{HarnessEvent, HarnessLaunchOptions};
    for (picked, counts_as_typed) in [("quick", true), ("other", false)] {
        let options = HarnessLaunchOptions {
            thread_id: Some("t".into()),
            ..Default::default()
        };
        let mut h = ClaudeHarness::spawn_with_options(&claude_thread_config(), options).unwrap();
        let asked: crate::harness::Switches = [("fast".to_owned(), false)].into();
        let sent = PendingControl::SwitchesSent {
            thread_id: "t".into(),
            number: h.switches.ask(asked.clone()),
            asked,
            typed: true,
        };
        let read = PendingControl::ReadSwitches {
            thread_id: "t".into(),
            read: h.switches.ask_ultracode(),
            typed: true,
        };
        let set = PendingControl::SetModel {
            thread_id: "t".into(),
            turn: None,
            session_id: "session".into(),
            model: picked.into(),
            before: None,
        };
        if counts_as_typed {
            h.session_models.insert("session".into(), "quick".into());
        }
        for (id, control) in [("sent", sent), ("read", read), ("set", set)] {
            h.pending_controls.insert(id.into(), control);
        }
        let mut events = Vec::new();
        for (id, subtype) in [("set", "success"), ("sent", "error"), ("read", "success")] {
            h.handle_message(
                json!({"type":"control_response","response":{"subtype":subtype,"request_id":id,
                    "response":{"applied":{"ultracode":true}}}}),
                &mut events,
            );
        }
        let typed: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                HarnessEvent::SwitchesChanged { typed, .. } => Some(*typed),
                _ => None,
            })
            .collect();
        assert_eq!(typed, [counts_as_typed; 2], "{picked}");
    }
}

#[test]
fn ignores_shell_scripts_as_subagent_titles() {
    assert_eq!(
        usable_task_title(Some("Check the wallpaper")),
        Some("Check the wallpaper".into())
    );
    assert_eq!(
        usable_task_title(Some("python parser audit")),
        Some("python parser audit".into())
    );
    assert_eq!(
        usable_task_title(Some("for the settings screen")),
        Some("for the settings screen".into())
    );
    assert_eq!(usable_task_title(Some("cd /tmp/work\npython3 render.py")), None);
    assert_eq!(usable_task_title(Some("rev=1")), None);
}

#[test]
fn ignores_non_agent_task_events() {
    use super::ClaudeHarness;
    use crate::harness::HarnessLaunchOptions;

    let options = HarnessLaunchOptions {
        thread_id: Some("parent".into()),
        ..Default::default()
    };
    let mut harness = ClaudeHarness::spawn_with_options(&claude_thread_config(), options).unwrap();
    harness.thread_to_session.insert("parent".into(), "session".into());
    let mut events = Vec::new();
    harness.handle_message(
        json!({
            "type": "system",
            "subtype": "task_started",
            "task_type": "local_bash",
            "task_id": "bash-task",
            "tool_use_id": "bash-call",
            "description": "cd /tmp && cargo test"
        }),
        &mut events,
    );
    harness.handle_message(
        json!({
            "type": "system",
            "subtype": "task_progress",
            "task_id": "bash-task",
            "description": "cargo test"
        }),
        &mut events,
    );
    harness.handle_message(
        json!({
            "type": "system",
            "subtype": "task_notification",
            "task_id": "bash-task",
            "status": "completed"
        }),
        &mut events,
    );
    assert!(
        events.is_empty(),
        "non-agent tasks must not become subagents: {events:?}"
    );

    harness.handle_message(
        json!({
            "type": "system",
            "subtype": "task_started",
            "task_type": "local_agent",
            "task_id": "agent-task",
            "tool_use_id": "agent-call",
            "description": "Review the settings screen"
        }),
        &mut events,
    );
    assert!(
        events.iter().any(|event| matches!(event, crate::harness::HarnessEvent::SubagentUpdated { harness_subagent_id, .. } if harness_subagent_id == "agent-task")),
        "local agent tasks must still become subagents: {events:?}"
    );

    events.clear();
    harness.handle_message(
        json!({
            "type": "system",
            "subtype": "task_started",
            "task_type": "local_workflow",
            "task_id": "workflow-task",
            "description": "Review the workflow"
        }),
        &mut events,
    );
    assert!(
        events.iter().any(|event| matches!(event, crate::harness::HarnessEvent::SubagentUpdated { harness_subagent_id, .. } if harness_subagent_id == "workflow-task")),
        "agent workflows must still become subagents: {events:?}"
    );

    for (task_type, task_id) in [
        ("remote_agent", "remote-task"),
        ("in_process_teammate", "teammate-task"),
        ("teammate", "plain-teammate-task"),
    ] {
        events.clear();
        harness.handle_message(
            json!({
                "type": "system",
                "subtype": "task_started",
                "task_type": task_type,
                "task_id": task_id,
                "description": "Review the changes"
            }),
            &mut events,
        );
        assert!(
            events.iter().any(|event| matches!(event, crate::harness::HarnessEvent::SubagentUpdated { harness_subagent_id, .. } if harness_subagent_id == task_id)),
            "{task_type} tasks must still become subagents: {events:?}"
        );
    }

    events.clear();
    harness.handle_message(
        json!({
            "type": "system",
            "subtype": "task_started",
            "task_id": "legacy-agent",
            "description": "Review the legacy task"
        }),
        &mut events,
    );
    assert!(
        events.iter().any(|event| matches!(event, crate::harness::HarnessEvent::SubagentUpdated { harness_subagent_id, .. } if harness_subagent_id == "legacy-agent")),
        "tasks without task_type must remain compatible: {events:?}"
    );

    events.clear();
    harness.handle_message(
        json!({
            "type": "system",
            "subtype": "task_started",
            "task_type": "monitor_mcp",
            "task_id": "mcp-task",
            "description": "Run an MCP task"
        }),
        &mut events,
    );
    assert!(events.is_empty(), "MCP tasks must not become subagents: {events:?}");

    events.clear();
    harness.handle_message(
        json!({
            "type": "system",
            "subtype": "task_started",
            "task_type": "local_agent",
            "task_id": "fallback-task",
            "description": "cd /tmp",
            "prompt": "Review the project\n\nRead every module and report problems."
        }),
        &mut events,
    );
    assert!(
        events.iter().any(|event| matches!(event, crate::harness::HarnessEvent::SubagentUpdated { harness_subagent_id, title: Some(title), .. } if harness_subagent_id == "fallback-task" && title == "Review the project")),
        "an unusable description must fall back to the prompt: {events:?}"
    );

    events.clear();
    harness.handle_message(
        json!({
            "type": "system",
            "subtype": "task_progress",
            "task_id": "fallback-task",
            "description": "cd /tmp"
        }),
        &mut events,
    );
    assert!(
        events.is_empty(),
        "a shell description must not replace a useful title: {events:?}"
    );

    events.clear();
    harness.handle_message(
        json!({
            "type": "system",
            "subtype": "task_progress",
            "task_id": "fallback-task",
            "description": "Review the settings screen"
        }),
        &mut events,
    );
    assert!(
        events.iter().any(|event| matches!(event, crate::harness::HarnessEvent::SubagentUpdated { harness_subagent_id, title: Some(title), .. } if harness_subagent_id == "fallback-task" && title == "Review the settings screen")),
        "a usable progress description must update the title: {events:?}"
    );
}

#[test]
fn maps_all_five_modes_bidirectionally() {
    let pairs = [
        ("ask-first", "default"),
        ("accept-edits", "acceptEdits"),
        ("auto", "auto"),
        ("plan", "plan"),
        ("full-access", "bypassPermissions"),
    ];
    assert_eq!(
        CLAUDE_MODES,
        ["ask-first", "accept-edits", "auto", "plan", "full-access"]
    );
    for (lever, claude) in pairs {
        assert_eq!(to_claude_mode(lever), Some(claude));
        assert_eq!(from_claude_mode(claude), Some(lever));
    }
    assert_eq!(from_claude_mode("manual"), Some("ask-first"));
    assert_eq!(from_claude_mode("dontAsk"), None);
    assert_eq!(to_claude_mode("unknown"), None);
}

#[test]
fn parses_account_auth_and_signed_in_as() {
    assert_eq!(
        parse_account_auth(&json!({ "tokenSource": "none", "apiProvider": "firstParty" })),
        (false, None)
    );
    assert_eq!(
        parse_account_auth(&json!({
            "tokenSource": "oauth",
            "email": " person@example.org ",
            "apiProvider": "firstParty"
        })),
        (true, Some("person@example.org".to_string()))
    );
    assert_eq!(
        parse_account_auth(&json!({
            "tokenSource": "none",
            "apiKeySource": "ANTHROPIC_API_KEY",
            "apiProvider": "firstParty"
        })),
        (true, None)
    );
    assert_eq!(
        parse_account_auth(&json!({
            "tokenSource": "none",
            "apiProvider": "bedrock"
        })),
        (true, None)
    );
}

#[test]
fn a_claude_model_is_named_with_its_version_where_its_description_gives_one() {
    let init = json!({
        "models": [
            {
                "value": "default",
                "displayName": "Default (recommended)",
                "description": "Use the default model (currently Opus 5.5) · $4/$20 per Mtok"
            },
            {
                "value": "opus",
                "displayName": "Opus",
                "description": "Opus 5.5 · Best for everyday, complex tasks · $4/$20 per Mtok"
            },
            {
                "value": "claude-fable-5-2[1m]",
                "displayName": "Fable",
                "description": "Fable 5.2 · Most capable for your hardest tasks"
            },
            { "value": "sonnet", "displayName": "Sonnet", "description": "Sonnet is the efficient one" },
            { "value": "haiku", "displayName": "Haiku" }
        ]
    });
    let names: Vec<String> = parse_initialize_catalog(&init)
        .models
        .into_iter()
        .map(|m| m.name)
        .collect();
    assert_eq!(
        names,
        ["Default (recommended)", "Opus 5.5", "Fable 5.2", "Sonnet", "Haiku"]
    );
}

#[test]
fn parses_initialize_catalog_models_efforts_and_commands() {
    let init = json!({
        "models": [
            {
                "value": "default",
                "resolvedModel": "claude-sonnet-4-6",
                "displayName": "Default (recommended)",
                "supportsEffort": true,
                "supportedEffortLevels": ["low", "medium", "high", "xhigh", "max"]
            },
            {
                "value": "haiku",
                "resolvedModel": "claude-haiku-4-5",
                "displayName": "Haiku",
                "supportsEffort": false,
                "supportedEffortLevels": ["low"]
            }
        ],
        "commands": [
            { "name": "compact", "description": "Compact context", "argumentHint": "[focus]" },
            { "name": "/compact", "description": "Duplicate", "argumentHint": "" },
            { "name": "cost", "description": "Show cost", "argumentHint": "" }
        ]
    });
    let parsed = parse_initialize_catalog(&init);
    assert!(parsed.supported);
    assert_eq!(parsed.default_model.as_deref(), Some("default"));
    assert_eq!(parsed.modes.len(), 5);
    assert_eq!(parsed.models.len(), 2);
    assert_eq!(parsed.models[0].provider.as_ref().unwrap().0, "anthropic");

    let def_efforts = parsed.efforts.get("default").unwrap();
    assert_eq!(def_efforts.len(), 5);
    assert_eq!(def_efforts[3].id, "xhigh");
    assert_eq!(def_efforts[3].name, "Extra high");
    assert!(parsed.efforts["haiku"].is_empty());

    let cmds = parse_initialize_commands(&init);
    assert_eq!(cmds.len(), 2);
    assert_eq!(cmds[0].name, "compact");
    assert_eq!(cmds[0].hint.as_deref(), Some("[focus]"));
    assert_eq!(cmds[1].name, "cost");
    assert_eq!(cmds[1].hint, None);
}

#[test]
fn always_allow_drops_set_mode_and_forces_session_destination() {
    let suggestions = vec![
        json!({
            "type": "addRules",
            "rules": [{ "toolName": "Bash", "ruleContent": "ls:*" }],
            "behavior": "allow",
            "destination": "localSettings"
        }),
        json!({
            "type": "addDirectories",
            "directories": ["/tmp/demo"],
            "destination": "projectSettings"
        }),
        json!({
            "type": "setMode",
            "mode": "acceptEdits",
            "destination": "session"
        }),
    ];
    let filtered = session_permission_updates(&suggestions);
    assert_eq!(filtered.len(), 2);
    assert!(filtered.iter().all(|u| u["type"] != "setMode"));
    assert!(filtered.iter().all(|u| u["destination"] == "session"));

    let set_mode_only = session_permission_updates(&[json!({
        "type": "setMode",
        "mode": "acceptEdits",
        "destination": "session"
    })]);
    assert!(
        set_mode_only.is_empty(),
        "setMode-only must offer no Always allow rules"
    );
    assert!(
        session_permission_updates(&[]).is_empty(),
        "empty suggestions must offer no Always allow rules"
    );
}

#[test]
fn test_commands_with_descriptions_keep_only_the_invocation_in_the_label() {
    let home = Path::new("/work");
    for invocation in [
        "cargo test",
        "go test",
        "npm test",
        "python3 -m unittest",
        "pytest",
        "vitest",
    ] {
        let input = json!({"command":format!("{invocation} private_filter"),"description":"Check the draft"});
        let act = format_tool_call("Bash", &input, home, None);
        assert!(crowbar_protocol::lever::is_test_command(&act.title), "{}", act.title);
        assert!(act.title.contains("Check the draft") && !act.title.contains("private_filter"));
        assert_eq!(
            format_permission_request("Bash", &input, home, None).detail.unwrap(),
            input["command"]
        );
    }
    for command in [
        "echo pytest",
        "echo test\ncargo test",
        "cargo\ntest",
        "cargo test-example",
    ] {
        let input = json!({"command":command, "description":"cargo test results"});
        let act = format_tool_call("Bash", &input, home, None);
        assert!(!crowbar_protocol::lever::is_test_command(&act.title), "{}", act.title);
    }
}

#[test]
fn a_shell_permission_keeps_every_line_of_the_command_including_its_last_line() {
    let home = Path::new("/home/person");
    for lines in [1, 399, 400, 401, 402, 450] {
        for tail in ["", "  \n"] {
            let command = format!("{}printf '終わり'{tail}", "printf 'start'\n".repeat(lines - 1));
            let input = json!({"command":command,"description":"Show the result"});
            let request = format_permission_request("Bash", &input, home, None);
            assert_eq!(request.kind, "command");
            assert_eq!(request.title, "Show the result");
            assert_eq!(
                request.detail.as_deref(),
                Some(command.as_str()),
                "{lines} lines ending in {tail:?}"
            );
            let act = format_tool_call("Bash", &input, home, None);
            assert!(act.detail.unwrap().lines().count() <= 400);
        }
    }
}

#[test]
fn only_the_image_tool_can_request_image_permission() {
    let home = std::path::Path::new("/home/person");
    let command = format_permission_request(
        "Bash",
        &serde_json::json!({"command":"printf hello","description":"Run crowbar_generate_image"}),
        home,
        None,
    );
    assert_eq!(command.kind, "command");
    assert_eq!(command.detail.as_deref(), Some("printf hello"));
    let image = format_permission_request(
        "mcp__crowbar__generate_image",
        &serde_json::json!({"prompt":"A kite"}),
        home,
        None,
    );
    assert_eq!(image.kind, "generate_image");
    assert_ne!(image.title, command.title);
}

#[test]
fn crowbar_mcp_tools_normalize_and_auto_allow_root_and_readonly() {
    assert_eq!(crowbar_mcp_tool_name("mcp__crowbar__run_as_root"), Some("run_as_root"));
    assert_eq!(
        normalize_tool_name("mcp__crowbar__read_clipboard"),
        "crowbar_read_clipboard"
    );
    assert_eq!(normalize_tool_name("mcp__other__thing"), "mcp_other_thing");

    let perms = vec![
        ActionPermission {
            tool_name: "wifi_scan".into(),
            mutates: false,
            needs_root: false,
        },
        ActionPermission {
            tool_name: "package_install".into(),
            mutates: true,
            needs_root: true,
        },
        ActionPermission {
            tool_name: "notes_create".into(),
            mutates: true,
            needs_root: false,
        },
    ];
    assert!(needs_no_second_ask("run_as_root", &perms));
    assert!(needs_no_second_ask("run_as_root_in_order", &perms));
    assert!(needs_no_second_ask("desktop_context", &perms));
    assert!(needs_no_second_ask("read_clipboard", &perms));
    assert!(needs_no_second_ask("read_thread", &perms));
    assert!(needs_no_second_ask("list_threads", &perms));
    assert!(needs_no_second_ask("wait_thread", &perms));
    assert!(needs_no_second_ask("list_harnesses", &perms));
    assert!(needs_no_second_ask("wifi_scan", &perms));
    assert!(needs_no_second_ask("package_install", &perms));

    assert!(!needs_no_second_ask("make_project", &perms));
    assert!(!needs_no_second_ask("launch_thread", &perms));
    let launch = format_permission_request(
        "mcp__crowbar__launch_thread",
        &json!({
            "plain_talk":true,"model":"small","mode":"ask-first","message":"Check the conclusion"
        }),
        Path::new("/home/person"),
        None,
    );
    let detail = launch.detail.unwrap();
    assert!(detail.contains("No project") && detail.contains("Check the conclusion"));
    assert!(!detail.contains('{'));
    assert!(!needs_no_second_ask("set_wait", &perms));
    assert!(!needs_no_second_ask("notes_create", &perms));
    assert!(!needs_no_second_ask("unknown_dynamic", &perms));

    let read_thread_call = format_tool_call(
        "mcp__crowbar__read_thread",
        &json!({ "turn": 1 }),
        Path::new("/home/person"),
        None,
    );
    assert_eq!(read_thread_call.kind, "read");
    assert_eq!(read_thread_call.title, "crowbar_read_thread");

    let list_threads_call = format_tool_call(
        "mcp__crowbar__list_threads",
        &json!({}),
        Path::new("/home/person"),
        None,
    );
    assert_eq!(list_threads_call.kind, "read");
    assert_eq!(list_threads_call.title, "crowbar_list_threads");
}

#[test]
fn a_thread_action_request_shows_the_harness_arguments_as_words() {
    let detail = format_permission_request(
        "mcp__crowbar__send_thread",
        &json!({"thread_id":"chapter","delivery":"restart","mode":"ask-first","instance":"draft","model":"example","effort":"high","message":"Check this.\nKeep the dates."}),
        Path::new("/tmp"),
        None,
    ).detail.unwrap();
    for text in [
        "chapter",
        "Stop the running turn",
        "ask-first",
        "draft",
        "example",
        "high",
    ] {
        assert!(detail.contains(text), "{detail}");
    }
    assert!(detail.ends_with("Message\nCheck this.\nKeep the dates."));
    assert!(!detail.contains('{'));
}

#[test]
fn share_tool_results_never_keep_share_payloads_in_act_detail() {
    assert_eq!(
        format_tool_result_detail("crowbar_read_clipboard", true, Some(&json!("SECRET_CLIPBOARD")), false),
        None
    );
    let detail = format_tool_result_detail(
        "Bash",
        false,
        Some(&json!("hello\n<shared-clipboard>\nSECRET\n</shared-clipboard>\nworld")),
        false,
    )
    .unwrap();
    assert!(!detail.contains("SECRET"));
    assert!(detail.contains("hello"));
    assert!(detail.contains("world"));
}

#[test]
fn a_failure_lever_reports_is_kept_whole_and_other_output_stays_short() {
    let text = (1..=1000).map(|n| format!("line {n}")).collect::<Vec<_>>().join("\n");
    let mut p = Pictured::new();
    let mut detail = |tool: &str, input: serde_json::Value, failed| {
        p.call(tool, tool, &input, None);
        p.events.clear();
        p.result(tool, &json!(text), failed, None);
        let shown = p.events.drain(..).find_map(|event| match event {
            crate::harness::HarnessEvent::Act { detail, .. } => detail,
            _ => None,
        });
        shown.unwrap()
    };
    assert_eq!(detail("mcp__crowbar__launch_thread", json!({}), true), text);
    for (tool, input, failed) in [
        ("mcp__crowbar__list_threads", json!({}), false),
        ("Bash", json!({"command":"crowbar_check.sh"}), true),
        ("mcp__other__build", json!({}), true),
    ] {
        let shown = detail(tool, input, failed);
        assert_eq!(shown.lines().count(), 400, "{tool}");
        assert!(shown.ends_with("line 399\n… 601 more lines"), "{tool}");
    }
}

#[test]
fn formats_edit_diff_ask_question_and_exit_plan_mode() {
    let edit = format_tool_call(
        "Edit",
        &json!({
            "file_path": "/tmp/a.txt",
            "old_string": "alpha\nbeta",
            "new_string": "alpha\ngamma"
        }),
        Path::new("/home/person"),
        None,
    );
    assert_eq!(edit.kind, "edit");
    assert_eq!(edit.path.as_deref(), Some("/tmp/a.txt"));
    let diff = edit.detail.unwrap();
    assert!(diff.contains("-beta"), "{diff}");
    assert!(diff.contains("+gamma"), "{diff}");

    let ask_input = json!({
        "questions": [
            {
                "question": "Which color?",
                "header": "Color",
                "options": [
                    { "label": "Blue", "description": "Like the sky", "preview": "color: #6ea8fe" },
                    { "label": "Green", "description": "Like moss" }
                ],
                "multiSelect": false
            }
        ]
    });
    let parsed_q = parse_ask_user_question(&ask_input);
    assert_eq!(parsed_q.questions.len(), 1);
    assert_eq!(parsed_q.questions[0].id, "q-1");
    assert_eq!(
        parsed_q.questions[0].options[0].preview.as_deref(),
        Some("color: #6ea8fe")
    );
    assert_eq!(parsed_q.questions[0].options[1].preview, None);
    assert_eq!(parsed_q.answers[0], ("option-1".into(), "Blue".into()));
    assert_eq!(parsed_q.answers[1], ("option-2".into(), "Green".into()));
    assert_eq!(parsed_q.answers[2], ("no".into(), "Skip".into()));

    let single = single_choice_answers_map(&parsed_q.questions, &parsed_q.raw_question_keys, "option-2").unwrap();
    assert_eq!(single.get("Which color?").unwrap(), "Green");
    let updated = question_updated_input(&ask_input, &single);
    assert_eq!(updated["answers"]["Which color?"], "Green");
    assert_eq!(
        allow_control_response("r1", updated, None, Some("tu_1"))["response"]["response"]["toolUseID"],
        "tu_1"
    );

    let mut structured = BTreeMap::new();
    structured.insert("q-1".to_string(), "Purple".to_string());
    let custom_ans =
        structured_question_answers_map(&parsed_q.questions, &parsed_q.raw_question_keys, &structured).unwrap();
    assert_eq!(custom_ans.get("Which color?").unwrap(), "Purple");

    let tmp_plans = std::env::temp_dir().join(format!("crowbar-plan-fmt-{}", new_uuid_v4()));
    std::fs::create_dir_all(tmp_plans.join(".claude/plans")).unwrap();
    let plan_file = tmp_plans.join(".claude/plans/p.md");
    std::fs::write(&plan_file, "1. Disk step\n2. Second disk step").unwrap();
    let outside_file = tmp_plans.join("secret.key");
    std::fs::write(&outside_file, "PRIVATE_KEY").unwrap();
    let symlink_plan = tmp_plans.join(".claude/plans/link.md");
    std::os::unix::fs::symlink(&outside_file, &symlink_plan).unwrap();

    let tracked = HashMap::from([(
        plan_file.to_string_lossy().into_owned(),
        "stale cached text".to_string(),
    )]);
    let plans_dir = tmp_plans.join(".claude/plans");
    let (title, body) = format_exit_plan_mode(
        &json!({}),
        &plans_dir,
        &tracked,
        Some(plan_file.to_string_lossy().as_ref()),
    );
    assert_eq!(title, "Approve this plan?");
    assert_eq!(body.as_deref(), Some("1. Disk step\n2. Second disk step"));

    let (_, outside_body) = format_exit_plan_mode(
        &json!({ "planFilePath": outside_file.to_string_lossy() }),
        &plans_dir,
        &tracked,
        None,
    );
    assert_eq!(outside_body, None);
    let (_, sym_body) = format_exit_plan_mode(
        &json!({ "planFilePath": symlink_plan.to_string_lossy() }),
        &plans_dir,
        &tracked,
        None,
    );
    assert_eq!(sym_body, None);

    let custom_plans = tmp_plans.join("custom-cfg/plans");
    std::fs::create_dir_all(&custom_plans).unwrap();
    let custom_file = custom_plans.join("c.md");
    std::fs::write(&custom_file, "Custom config plan").unwrap();
    let (_, custom_body) = format_exit_plan_mode(
        &json!({ "planFilePath": custom_file.to_string_lossy() }),
        &custom_plans,
        &HashMap::new(),
        None,
    );
    assert_eq!(custom_body.as_deref(), Some("Custom config plan"));
    let _ = std::fs::remove_dir_all(&tmp_plans);
}

#[test]
fn redacts_internal_ids_and_builds_valid_uuid_v4_and_user_blocks() {
    let uuid = new_uuid_v4();
    assert!(is_valid_uuid(&uuid), "{uuid}");
    assert_eq!(&uuid[14..15], "4");
    assert!(matches!(&uuid[19..20], "8" | "9" | "a" | "b"), "{uuid}");

    let command = user_message_line(&uuid, "m-0", None, &[], &[], "/compact");
    assert_eq!(command["message"]["content"], "/compact");
    let focused = user_message_line(&uuid, "m-0", None, &[], &[], " /compact keep the plan ");
    assert_eq!(focused["message"]["content"], "/compact keep the plan");
    for ordinary in ["/COMPACT", "/compact\nmore"] {
        assert!(user_message_line(&uuid, "m-0", None, &[], &[], ordinary)["message"]["content"].is_array());
    }
    let msg = user_message_line(
        &uuid,
        "m-1",
        Some("Desktop context"),
        &[PromptImage {
            mime_type: "image/png".into(),
            data_base64: "AQID".into(),
        }],
        &[],
        "Describe this",
    );
    assert_eq!(msg["type"], "user");
    assert_eq!(msg["message"]["content"][0]["text"], "Desktop context\n");
    assert_eq!(msg["message"]["content"][1]["type"], "image");
    assert_eq!(msg["message"]["content"][2]["text"], "Describe this");

    let cleaned = redact_claude_text("failed for toolu_123 via mcp__crowbar__bash", vec!["toolu_123"]);
    assert!(!cleaned.contains("toolu_123"));
    assert!(!cleaned.contains("mcp__"));
    assert!(cleaned.contains("crowbar_bash"));
}

#[test]
fn history_redaction_matches_whole_ids_across_many_calls_and_respects_unicode_word_boundaries() {
    use super::format::HistoryRedactor;

    let calls: Vec<_> = (0..2048).map(|i| format!("toolu_{i}")).collect();
    let redactor = HistoryRedactor::new(calls.iter().rev().map(String::as_str)).unwrap();
    for call in &calls {
        let input = format!("é{call} {call}… {call}é ({call}) mcp__crowbar__bash");
        let expected = format!("é{call} [redacted]… {call}é ([redacted]) crowbar_bash");
        assert_eq!(redactor.clean(&input), expected);
    }
    let huge = "x".repeat(HistoryRedactor::MAX_ID_BYTES + 1);
    assert!(HistoryRedactor::new(std::iter::once(huge.as_str())).is_err());
}

#[test]
fn writes_and_cleans_private_0600_mcp_config_and_scrubs_env() {
    let spec = McpServerSpec::crowbar(
        PathBuf::from("/usr/bin/crowbar-lever"),
        Path::new("/tmp/tools.sock"),
        "super-secret-auth-token",
        "ses-tok",
    );
    let path = {
        let cfg = write_private_mcp_config(&[spec]).unwrap();
        let meta = std::fs::symlink_metadata(cfg.path()).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        let text = std::fs::read_to_string(cfg.path()).unwrap();
        assert!(text.contains("super-secret-auth-token"));
        assert!(text.contains("mcp-bridge"));
        cfg.path().to_path_buf()
    };
    assert!(!path.exists(), "TempMcpConfigFile must unlink on Drop");

    let (env_set, env_remove) = prepare_spawn_env(
        &[
            ("CLAUDE_CONFIG_DIR".into(), "/tmp/instance-two".into()),
            ("CROWBAR_MCP_AUTH".into(), "leaked".into()),
        ],
        Some("t-1"),
        None,
        false,
    );
    for key in SCRUBBED_CLAUDE_ENV {
        if *key != "CLAUDE_CONFIG_DIR" {
            assert!(env_remove.contains(key), "missing scrubbed key {key}");
        }
    }
    assert!(env_remove.contains(&"CROWBAR_MCP_AUTH"));
    assert!(!env_set.iter().any(|(k, _)| k == "CROWBAR_MCP_AUTH"));
    assert!(
        env_set
            .iter()
            .any(|(k, v)| k == "CLAUDE_CONFIG_DIR" && v == "/tmp/instance-two")
    );

    let args = probe_args();
    assert!(args.contains(&"--no-session-persistence".to_string()));
    if !Path::new("/etc/claude-code/managed-mcp.json").exists() {
        assert!(args.contains(&"--strict-mcp-config".to_string()));
    }
}

#[test]
fn claude_code_keeps_the_chosen_model_unless_the_instance_says_otherwise() {
    let kept = |env: &[(String, String)]| {
        let (set, _) = super::transport::prepare_spawn_env(env, Some("t-1"), None, false);
        set.into_iter()
            .find(|(name, _)| name == "CLAUDE_CODE_DISABLE_MODEL_ACCESS_FALLBACK")
            .map(|(_, value)| value)
    };
    assert_eq!(kept(&[]).as_deref(), Some("1"));
    let own = [("CLAUDE_CODE_DISABLE_MODEL_ACCESS_FALLBACK".to_owned(), "0".to_owned())];
    assert_eq!(kept(&own).as_deref(), Some("0"));
}

#[test]
fn claude_code_never_inherits_a_setting_to_wait_for_its_tools() {
    let name = "MCP_CONNECTION_NONBLOCKING";
    for is_probe in [false, true] {
        let (set, removed) = prepare_spawn_env(&[], Some("t-1"), None, is_probe);
        assert!(removed.contains(&name));
        assert!(!set.iter().any(|(k, _)| k == name));

        let own = [(name.to_owned(), "0".to_owned())];
        let (set, removed) = prepare_spawn_env(&own, Some("t-1"), None, is_probe);
        assert!(!removed.contains(&name));
        assert!(set.contains(&own[0]));
    }
}

#[test]
fn initialize_error_and_version_floor_clear_pending_state_without_retry() {
    use super::*;
    use crate::harness::{Harness, HarnessConfig, HarnessEvent, HarnessLaunchOptions};
    use crowbar_protocol::lever::HarnessKind;

    let make_harness = |is_thread: bool, resuming: bool| {
        let cfg = HarnessConfig {
            id: "claude-code".into(),
            name: "Claude Code".into(),
            program: "/bin/false".into(),
            args: Vec::new(),
            env: vec![("HOME".into(), "/home/person".into())],
            watch_paths: Vec::new(),
            kind: HarnessKind::ClaudeCode,
        };
        let opts = HarnessLaunchOptions {
            session_continuation_key: None,
            sensitive_env: Vec::new(),
            thread_id: is_thread.then(|| "t-init".into()),
            cgroup_dir: None,
            mcp_server: None,
            shared_mcp_servers: Vec::new(),
            wayland_display: None,
            free_hosted_models: false,
            background_compaction: None,
            prompt_suggestions: false,
            limited: None,
            limited_home: None,
            image_generation: None,
            unsaved: false,
        };
        let mut h = ClaudeHarness::spawn_with_options(&cfg, opts).unwrap();
        if is_thread {
            h.pending_session = Some(PendingSessionSpawn {
                thread_id: "t-init".into(),
                turn: 1,
                cwd: "/tmp".into(),
                mcp_servers: Vec::new(),
            });
            h.resuming_existing = resuming;
            h.pending_controls.insert(
                "req_init".into(),
                PendingControl::InitializeThread {
                    request: AccountRequest::start(),
                    thread_id: "t-init".into(),
                    turn: 1,
                    session_id: new_uuid_v4(),
                    afresh: false,
                    requested_hooks: false,
                },
            );
        } else {
            h.pending_controls.insert(
                "req_init".into(),
                PendingControl::InitializeProbe(AccountRequest::start()),
            );
        }
        h
    };

    for resuming in [true, false] {
        let mut h = make_harness(true, resuming);
        let mut events = Vec::new();
        h.handle_message(
            json!({
                "type": "control_response",
                "response": {
                    "subtype": "error",
                    "request_id": "req_init",
                    "error": "Authentication expired"
                }
            }),
            &mut events,
        );
        assert!(matches!(events.first(), Some(HarnessEvent::SessionFailed { .. })));
        assert!(h.pending_session.is_none());
        assert!(!h.resuming_existing);
        assert!(h.transport.is_none());
        assert!(!h.can_retry_missing_resume());
        let eof_events = h.on_readable();
        assert!(
            !eof_events
                .iter()
                .any(|e| matches!(e, HarnessEvent::SessionFailed { .. }))
        );
    }

    let mut refused = make_harness(false, false);
    let result = json!({"type":"result","subtype":"error_during_execution","is_error":true,
        "startup_failure_reason":"config_file_invalid","errors":["Missing value."]});
    let events = heard(&mut refused, result.clone());
    assert!(matches!(events.as_slice(), [HarnessEvent::InitializeFailed { failure }]
        if failure.message.contains("Missing value.") && failure.passing.is_none()));
    assert!(refused.pending_controls.is_empty());
    assert!(heard(&mut refused, result).is_empty());
    assert!(refused.on_readable().is_empty());

    let mut probe_h = make_harness(false, false);
    let mut probe_events = Vec::new();
    probe_h.handle_message(
        json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": "req_init",
                "response": { "claude_code_version": "2.1.200", "models": [], "commands": [] }
            }
        }),
        &mut probe_events,
    );
    assert!(matches!(
        probe_events.as_slice(),
        [HarnessEvent::InitializeFailed { failure }] if failure.message.contains("2.1.200")
    ));
    assert!(!probe_h.is_initialized());

    let mut thr_h = make_harness(true, true);
    let mut thr_events = Vec::new();
    thr_h.handle_message(
        json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": "req_init",
                "response": { "claude_code_version": "2.1.200", "models": [], "commands": [] }
            }
        }),
        &mut thr_events,
    );
    assert!(matches!(
        thr_events.as_slice(),
        [HarnessEvent::SessionFailed { failure: crate::harness::Failure { message, .. }, .. }] if message.contains("2.1.200")
    ));
    assert!(thr_h.pending_session.is_none());
    assert!(!thr_h.resuming_existing);
}

#[test]
fn a_startup_refusal_during_the_settings_check_neither_resumes_afresh_nor_finishes_twice() {
    use super::{ClaudeHarness, PendingControl, PendingSessionSpawn};
    use crate::harness::{HarnessEvent, HarnessLaunchOptions};
    let options = HarnessLaunchOptions {
        thread_id: Some("thread".into()),
        ..Default::default()
    };
    let mut harness = ClaudeHarness::spawn_with_options(&claude_thread_config(), options).unwrap();
    harness.resuming_existing = true;
    harness.pending_session = Some(PendingSessionSpawn {
        thread_id: "thread".into(),
        turn: 4,
        cwd: "/tmp".into(),
        mcp_servers: Vec::new(),
    });
    harness.pending_controls.insert(
        "init".into(),
        PendingControl::InitializeThread {
            request: AccountRequest::start(),
            thread_id: "thread".into(),
            turn: 4,
            session_id: new_uuid_v4(),
            afresh: false,
            requested_hooks: false,
        },
    );
    let init = json!({"type":"control_response","response":{"request_id":"init","subtype":"success","response":{}}});
    assert!(heard(&mut harness, init).is_empty());
    let result = json!({"type":"result","subtype":"error_during_execution","is_error":true,
        "startup_failure_reason":"org_config_refused","result":"No conversation found. Policy refused."});
    let events = heard(&mut harness, result.clone());
    assert!(
        matches!(events.as_slice(), [HarnessEvent::SessionFailed { thread_id, turn:4, failure, .. }]
        if thread_id == "thread" && failure.passing.is_none() && failure.message.contains("Policy refused."))
    );
    assert!(!harness.retried_fresh);
    assert!(heard(&mut harness, result).is_empty());
}

#[test]
fn stream_events_require_active_turn_and_dedup_multiple_assistant_text_blocks() {
    use super::*;
    use crate::harness::{HarnessConfig, HarnessEvent, HarnessLaunchOptions};
    use crowbar_protocol::lever::HarnessKind;

    let cfg = HarnessConfig {
        id: "claude-code".into(),
        name: "Claude Code".into(),
        program: "/bin/false".into(),
        args: Vec::new(),
        env: vec![("HOME".into(), "/home/person".into())],
        watch_paths: Vec::new(),
        kind: HarnessKind::ClaudeCode,
    };
    let mut h = ClaudeHarness::spawn_with_options(
        &cfg,
        HarnessLaunchOptions {
            session_continuation_key: None,
            sensitive_env: Vec::new(),
            thread_id: Some("t-stream".into()),
            cgroup_dir: None,
            mcp_server: None,
            shared_mcp_servers: Vec::new(),
            wayland_display: None,
            free_hosted_models: false,
            background_compaction: None,
            prompt_suggestions: false,
            limited: None,
            limited_home: None,
            image_generation: None,
            unsaved: false,
        },
    )
    .unwrap();

    let mut stray_events = Vec::new();
    h.handle_message(
        json!({
            "type": "stream_event",
            "event": {
                "type": "content_block_delta",
                "delta": { "type": "text_delta", "text": "stray" }
            }
        }),
        &mut stray_events,
    );
    assert!(stray_events.is_empty());

    h.active_turn = Some((1, "t-stream".into()));
    let mut events = Vec::new();
    h.handle_message(
        json!({
            "type": "stream_event",
            "event": { "type": "content_block_delta", "delta": { "type": "text_delta", "text": "Part 1 Part 2" } }
        }),
        &mut events,
    );
    h.handle_message(
        json!({
            "type": "assistant",
            "message": {
                "content": [
                    { "type": "text", "text": "Part 1" },
                    { "type": "text", "text": "Part 2" }
                ]
            }
        }),
        &mut events,
    );
    let chunks: Vec<&str> = events
        .iter()
        .filter_map(|e| match e {
            HarnessEvent::TextChunk { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(chunks, ["Part 1 Part 2"]);
}

#[test]
fn can_use_tool_omits_and_rejects_always_without_usable_rules_and_edit_invalidates_plan_cache() {
    use super::*;
    use crate::harness::{Harness, HarnessConfig, HarnessEvent, HarnessLaunchOptions};
    use crowbar_protocol::lever::HarnessKind;

    let tmp = std::env::temp_dir().join(format!("crowbar-plan-edit-{}", new_uuid_v4()));
    let custom_cfg = tmp.join("cfg");
    let plans = custom_cfg.join("plans");
    std::fs::create_dir_all(&plans).unwrap();
    let plan_path = plans.join("mine.md");

    let cfg = HarnessConfig {
        id: "claude-code".into(),
        name: "Claude Code".into(),
        program: "/bin/false".into(),
        args: Vec::new(),
        env: vec![
            ("HOME".into(), tmp.to_string_lossy().into_owned()),
            ("CLAUDE_CONFIG_DIR".into(), custom_cfg.to_string_lossy().into_owned()),
        ],
        watch_paths: Vec::new(),
        kind: HarnessKind::ClaudeCode,
    };
    let mut h = ClaudeHarness::spawn_with_options(
        &cfg,
        HarnessLaunchOptions {
            session_continuation_key: None,
            sensitive_env: Vec::new(),
            thread_id: Some("t-perm".into()),
            cgroup_dir: None,
            mcp_server: None,
            shared_mcp_servers: Vec::new(),
            wayland_display: None,
            free_hosted_models: false,
            background_compaction: None,
            prompt_suggestions: false,
            limited: None,
            limited_home: None,
            image_generation: None,
            unsaved: false,
        },
    )
    .unwrap();
    h.active_turn = Some((1, "t-perm".into()));

    let mut events = Vec::new();
    h.handle_message(
        json!({
            "type": "control_request",
            "request_id": "cr_1",
            "request": {
                "subtype": "can_use_tool",
                "tool_name": "Bash",
                "input": { "command": "rm -rf /tmp/x" },
                "permission_suggestions": [{ "type": "setMode", "mode": "acceptEdits", "destination": "session" }],
                "tool_use_id": "tu_1"
            }
        }),
        &mut events,
    );
    let Some(HarnessEvent::PermissionRequested { handle, answers, .. }) = events.first() else {
        panic!("expected PermissionRequested");
    };
    let answer_keys: Vec<&str> = answers.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(answer_keys, ["once", "no"]);
    assert!(!h.answer_permission(*handle, Some("always")));
    assert!(h.answer_permission(*handle, Some("once")));

    let mut ev2 = Vec::new();
    h.handle_message(
        json!({
            "type": "assistant",
            "message": {
                "content": [{
                    "type": "tool_use",
                    "id": "tu_w",
                    "name": "Write",
                    "input": { "file_path": plan_path.to_string_lossy(), "content": "Full plan" }
                }]
            }
        }),
        &mut ev2,
    );
    assert!(!h.tracked_plan_files.contains_key(plan_path.to_string_lossy().as_ref()));
    h.handle_message(
        json!({
            "type": "user",
            "message": { "content": [{ "type": "tool_result", "tool_use_id": "tu_w", "is_error": false }] }
        }),
        &mut ev2,
    );
    assert_eq!(
        h.tracked_plan_files
            .get(plan_path.to_string_lossy().as_ref())
            .map(String::as_str),
        Some("Full plan")
    );
    h.handle_message(
        json!({
            "type": "assistant",
            "message": {
                "content": [{
                    "type": "tool_use",
                    "id": "tu_e",
                    "name": "Edit",
                    "input": { "file_path": plan_path.to_string_lossy(), "old_string": "Full", "new_string": "Only fragment" }
                }]
            }
        }),
        &mut ev2,
    );
    assert!(!h.tracked_plan_files.contains_key(plan_path.to_string_lossy().as_ref()));
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn private_mcp_config_refuses_symlinks_and_sweeps_dead_pid_orphans() {
    use super::transport::{sweep_stale_mcp_configs_in, write_private_mcp_config_in};

    let tmp = std::env::temp_dir().join(format!("crowbar-mcp-sec-{}", new_uuid_v4()));
    let rt = tmp.join("runtime");
    std::fs::create_dir_all(&rt).unwrap();

    let spec = McpServerSpec::crowbar(
        PathBuf::from("/usr/bin/crowbar-lever"),
        Path::new("/tmp/tools.sock"),
        "tok",
        "ses",
    );
    let dropped_path = {
        let cfg = write_private_mcp_config_in(Some(rt.as_os_str()), std::slice::from_ref(&spec)).unwrap();
        let meta = std::fs::symlink_metadata(cfg.path()).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        let dir_meta = std::fs::symlink_metadata(rt.join("crowbar-lever/claude-mcp")).unwrap();
        assert_eq!(dir_meta.permissions().mode() & 0o777, 0o700);
        cfg.path().to_path_buf()
    };
    assert!(!dropped_path.exists());

    let mcp_dir = rt.join("crowbar-lever/claude-mcp");
    let dead_orphan = mcp_dir.join("mcp-9999999-deadbeef.json");
    let live_file = mcp_dir.join(format!("mcp-{}-feedface.json", std::process::id()));
    std::fs::write(&dead_orphan, b"{}").unwrap();
    std::fs::write(&live_file, b"{}").unwrap();
    sweep_stale_mcp_configs_in(Some(rt.as_os_str()));
    assert!(!dead_orphan.exists(), "dead-PID orphan must be swept");
    assert!(live_file.exists(), "live-PID config file must not be removed");

    let sym_rt = tmp.join("sym-runtime");
    std::os::unix::fs::symlink(&rt, &sym_rt).unwrap();
    assert!(write_private_mcp_config_in(Some(sym_rt.as_os_str()), std::slice::from_ref(&spec)).is_err());

    let rt2 = tmp.join("runtime2");
    std::fs::create_dir_all(rt2.join("crowbar-lever")).unwrap();
    std::os::unix::fs::symlink(&mcp_dir, rt2.join("crowbar-lever/claude-mcp")).unwrap();
    assert!(write_private_mcp_config_in(Some(rt2.as_os_str()), &[spec]).is_err());

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn probe_and_thread_account_replies_keep_the_order_of_their_initialize_requests() {
    use super::{ClaudeHarness, PendingControl};
    use crate::harness::{HarnessEvent, HarnessLaunchOptions};

    for thread in [false, true] {
        let options = HarnessLaunchOptions {
            thread_id: Some("thread".into()),
            ..Default::default()
        };
        let mut harness = ClaudeHarness::spawn_with_options(&claude_thread_config(), options).unwrap();
        let request = AccountRequest::start();
        let pending = if thread {
            PendingControl::InitializeThread {
                request,
                thread_id: "thread".into(),
                turn: 1,
                session_id: new_uuid_v4(),
                afresh: false,
                requested_hooks: false,
            }
        } else {
            PendingControl::InitializeProbe(request)
        };
        harness.pending_controls.insert("init".into(), pending);
        let later = AccountRequest::start();
        let response = json!({"type":"control_response","response":{
            "request_id":"init","subtype":"success","response":{"account":{"tokenSource":"none"}}
        }});
        assert!(heard(&mut harness, response).iter().any(|event| matches!(
            event, HarnessEvent::AccountChecked { request: original, authenticated:false, .. }
            if *original == request && *original < later
        )));
    }
}

#[test]
fn probe_claude_account_parses_response_delivered_with_immediate_eof() {
    use super::probe::probe_claude_account;
    use std::time::Duration;

    let tmp = std::env::temp_dir().join(format!("crowbar-probe-eof-{}", new_uuid_v4()));
    std::fs::create_dir_all(&tmp).unwrap();
    let script = tmp.join("fast-claude");
    std::fs::write(
        &script,
        r#"#!/bin/sh
IFS= read -r request || exit 1
printf '%s\n' '{"type":"control_response","response":{"subtype":"success","request_id":"probe_init","response":{"claude_code_version":"2.1.337","account":{"tokenSource":"oauth","email":"fast@example.org"}}}}'
"#,
    )
    .unwrap();
    let mut perms = std::fs::metadata(&script).unwrap().permissions();
    perms.set_mode(0o700);
    std::fs::set_permissions(&script, perms).unwrap();

    let got = probe_claude_account(&script, &super::builtin_instance(), &[], Duration::from_secs(3))
        .expect("should parse response even on immediate EOF");
    let account = got.answer.unwrap();
    assert!(account.authenticated);
    assert_eq!(account.signed_in_as.as_deref(), Some("fast@example.org"));
    assert_eq!(got.version.as_deref(), Some("2.1.337"));
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn can_steer_requires_active_turn_without_deferred_finish_or_stop() {
    use super::*;
    use crate::harness::{Harness, HarnessConfig, HarnessEvent, HarnessLaunchOptions};
    use crowbar_protocol::lever::HarnessKind;

    let cfg = HarnessConfig {
        id: "claude-code".into(),
        name: "Claude Code".into(),
        program: "/bin/false".into(),
        args: Vec::new(),
        env: vec![("HOME".into(), "/home/person".into())],
        watch_paths: Vec::new(),
        kind: HarnessKind::ClaudeCode,
    };
    let mut h = ClaudeHarness::spawn_with_options(
        &cfg,
        HarnessLaunchOptions {
            session_continuation_key: None,
            sensitive_env: Vec::new(),
            thread_id: Some("t-steer".into()),
            cgroup_dir: None,
            mcp_server: None,
            shared_mcp_servers: Vec::new(),
            wayland_display: None,
            free_hosted_models: false,
            background_compaction: None,
            prompt_suggestions: false,
            limited: None,
            limited_home: None,
            image_generation: None,
            unsaved: false,
        },
    )
    .unwrap();
    h.session_to_thread.insert("ses-1".into(), "t-steer".into());

    assert!(!h.can_steer("ses-1"));
    h.active_turn = Some((1, "t-steer".into()));
    assert!(h.can_steer("ses-1"));
    assert!(!h.can_steer("other-ses"));

    h.stop_requested = true;
    assert!(!h.can_steer("ses-1"));
    h.stop_requested = false;

    h.active_turn = None;
    h.deferred_turn_finish = Some((1, "t-steer".into(), TurnOutcome::Done));
    assert!(!h.can_steer("ses-1"));

    h.steer(
        "t-steer",
        42,
        "ses-1",
        None,
        crate::harness::PromptAttachments::default(),
        "late message",
    );
    assert!(h.pending_steers.is_empty());
    assert!(matches!(
        h.pending_events.back(),
        Some(HarnessEvent::SteerAnswered {
            steer: 42,
            taken: Err(_),
        })
    ));
}

#[test]
fn cancel_async_message_distinguishes_confirmed_cancel_stop_and_unconfirmed() {
    use super::*;
    use crate::harness::{HarnessConfig, HarnessEvent, HarnessLaunchOptions, TurnOutcome};
    use crowbar_protocol::lever::HarnessKind;

    let make_harness = |outcome: TurnOutcome| {
        let cfg = HarnessConfig {
            id: "claude-code".into(),
            name: "Claude Code".into(),
            program: "/bin/false".into(),
            args: Vec::new(),
            env: vec![("HOME".into(), "/home/person".into())],
            watch_paths: Vec::new(),
            kind: HarnessKind::ClaudeCode,
        };
        let mut h = ClaudeHarness::spawn_with_options(
            &cfg,
            HarnessLaunchOptions {
                session_continuation_key: None,
                sensitive_env: Vec::new(),
                thread_id: Some("t-cancel".into()),
                cgroup_dir: None,
                mcp_server: None,
                shared_mcp_servers: Vec::new(),
                wayland_display: None,
                free_hosted_models: false,
                background_compaction: None,
                prompt_suggestions: false,
                limited: None,
                limited_home: None,
                image_generation: None,
                unsaved: false,
            },
        )
        .unwrap();
        h.pending_steers.push(PendingSteer {
            steer_id: 7,
            uuid: "u-7".into(),
            initialized: false,
            cancel_sent: true,
            hurried: false,
        });
        h.pending_controls.insert(
            "req_c".into(),
            PendingControl::CancelAsyncMessage {
                steer_id: 7,
                uuid: "u-7".into(),
            },
        );
        h.deferred_turn_finish = Some((1, "t-cancel".into(), outcome));
        h
    };

    let mut h1 = make_harness(TurnOutcome::Done);
    let mut ev1 = Vec::new();
    h1.handle_message(
        json!({
            "type": "control_response",
            "response": { "subtype": "success", "request_id": "req_c", "response": { "cancelled": true } }
        }),
        &mut ev1,
    );
    assert!(matches!(
        ev1.first(),
        Some(HarnessEvent::SteerAnswered {
            steer: 7,
            taken: Err(_)
        })
    ));

    let mut h2 = make_harness(TurnOutcome::Done);
    let mut ev2 = Vec::new();
    h2.handle_message(
        json!({
            "type": "control_response",
            "response": { "subtype": "success", "request_id": "req_c", "response": { "cancelled": false } }
        }),
        &mut ev2,
    );
    assert!(matches!(
        ev2.first(),
        Some(HarnessEvent::SteerUnconfirmed { steer: 7, taken: true })
    ));

    let mut h3 = make_harness(TurnOutcome::Done);
    let mut ev3 = Vec::new();
    h3.handle_message(
        json!({
            "type": "control_response",
            "response": { "subtype": "error", "request_id": "req_c", "error": "already ran" }
        }),
        &mut ev3,
    );
    assert!(matches!(
        ev3.first(),
        Some(HarnessEvent::SteerUnconfirmed { steer: 7, taken: true })
    ));

    let mut h4 = make_harness(TurnOutcome::Stopped);
    let mut ev4 = Vec::new();
    h4.handle_message(
        json!({
            "type": "control_response",
            "response": { "subtype": "success", "request_id": "req_c", "response": { "cancelled": false } }
        }),
        &mut ev4,
    );
    assert!(matches!(
        ev4.first(),
        Some(HarnessEvent::SteerAnswered { steer: 7, taken: Err(msg) }) if msg == "Stopped before the message was taken."
    ));
}

#[test]
fn empty_second_text_block_does_not_duplicate_first_streamed_block() {
    use super::*;
    use crate::harness::{HarnessConfig, HarnessEvent, HarnessLaunchOptions};
    use crowbar_protocol::lever::HarnessKind;

    let cfg = HarnessConfig {
        id: "claude-code".into(),
        name: "Claude Code".into(),
        program: "/bin/false".into(),
        args: Vec::new(),
        env: vec![("HOME".into(), "/home/person".into())],
        watch_paths: Vec::new(),
        kind: HarnessKind::ClaudeCode,
    };
    let mut h = ClaudeHarness::spawn_with_options(
        &cfg,
        HarnessLaunchOptions {
            session_continuation_key: None,
            sensitive_env: Vec::new(),
            thread_id: Some("t-blk".into()),
            cgroup_dir: None,
            mcp_server: None,
            shared_mcp_servers: Vec::new(),
            wayland_display: None,
            free_hosted_models: false,
            background_compaction: None,
            prompt_suggestions: false,
            limited: None,
            limited_home: None,
            image_generation: None,
            unsaved: false,
        },
    )
    .unwrap();
    h.active_turn = Some((1, "t-blk".into()));

    let mut events = Vec::new();
    h.handle_message(
        json!({ "type": "stream_event", "event": { "type": "message_start" } }),
        &mut events,
    );
    h.handle_message(
        json!({
            "type": "stream_event",
            "event": { "type": "content_block_delta", "delta": { "type": "text_delta", "text": "Hello" } }
        }),
        &mut events,
    );
    h.handle_message(
        json!({
            "type": "stream_event",
            "event": { "type": "content_block_start", "content_block": { "type": "text", "text": "" } }
        }),
        &mut events,
    );
    h.handle_message(
        json!({
            "type": "assistant",
            "message": { "content": [{ "type": "text", "text": "Hello" }] }
        }),
        &mut events,
    );
    let chunks: Vec<&str> = events
        .iter()
        .filter_map(|e| match e {
            HarnessEvent::TextChunk { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(chunks, ["Hello"]);
}

#[test]
fn a_program_that_cannot_be_executed_fails_the_turn_as_missing() {
    use super::*;
    use crate::harness::{Harness, HarnessConfig, HarnessEvent, HarnessLaunchOptions};
    use crowbar_protocol::lever::HarnessKind;

    let cfg = HarnessConfig {
        id: "claude".into(),
        name: "Claude Code".into(),
        program: "/dev/null".into(),
        args: Vec::new(),
        env: Vec::new(),
        watch_paths: Vec::new(),
        kind: HarnessKind::ClaudeCode,
    };
    let options = HarnessLaunchOptions {
        session_continuation_key: None,
        sensitive_env: Vec::new(),
        thread_id: Some("t-gone".into()),
        cgroup_dir: None,
        mcp_server: None,
        shared_mcp_servers: Vec::new(),
        wayland_display: None,
        free_hosted_models: false,
        background_compaction: None,
        prompt_suggestions: false,
        limited: None,
        limited_home: None,
        image_generation: None,
        unsaved: false,
    };
    let mut h = ClaudeHarness::spawn_with_options(&cfg, options).unwrap();
    h.ensure_session("t-gone", 1, "/", None, &[]);
    let failure = match h.pending_events.pop_back() {
        Some(HarnessEvent::SessionFailed { failure, .. }) => failure,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        failure.cause,
        Some(crowbar_protocol::lever::FailureCause::HarnessMissing)
    );
    assert!(failure.message.starts_with("could not start harness"), "{failure:?}");
}

#[test]
fn format_exit_plan_mode_normalizes_tracked_plan_path() {
    let tracked = HashMap::from([("/tmp/plans/p.md".to_string(), "Normalized plan body".to_string())]);
    let (_, body) = format_exit_plan_mode(
        &json!({ "planFilePath": "/tmp/plans/../plans/p.md" }),
        Path::new("/tmp/nonexistent-plans"),
        &tracked,
        None,
    );
    assert_eq!(body.as_deref(), Some("Normalized plan body"));
}

#[test]
fn an_os_actions_call_carries_every_field_of_its_input() {
    let home = Path::new("/home/person");
    let search = format_permission_request(
        "mcp__crowbar__software_search",
        &json!({ "query": "firefox", "limit": 5 }),
        home,
        None,
    );
    assert_eq!(search.title, "crowbar_software_search");
    let input: serde_json::Value = serde_json::from_str(&search.detail.expect("the input")).unwrap();
    assert_eq!(input, json!({ "query": "firefox", "limit": 5 }));

    let act = format_tool_call(
        "mcp__crowbar__software_search",
        &json!({ "query": "firefox", "limit": 5 }),
        home,
        None,
    );
    assert_eq!(act.detail.as_deref(), Some("firefox"));
    let terminal = format_permission_request(
        "mcp__crowbar__read_terminal",
        &json!({ "path": "/dev/pts/3" }),
        home,
        None,
    );
    assert_eq!(terminal.detail.as_deref(), Some("/dev/pts/3"));
}

#[test]
fn claude_auto_allow_classifies_every_builtin_mcp_tool_consistently() {
    let defs = crate::mcp::tool_definitions();
    let tools = defs.as_array().expect("tool_definitions array");
    assert!(!tools.is_empty());
    for def in tools {
        let name = def["name"].as_str().expect("tool name");
        let auto = needs_no_second_ask(name, &[]);
        let expected_gated = matches!(
            name,
            crate::mcp::TOOL_MAKE_PROJECT | crate::mcp::TOOL_SET_WAIT | crate::mcp::TOOL_GENERATE_IMAGE
        );
        assert_eq!(auto, !expected_gated, "tool {name}");
        if def["annotations"]["readOnlyHint"].as_bool() == Some(true) {
            assert!(auto, "read-only tool {name} must be auto-allowed");
        }
    }
    assert!(!needs_no_second_ask(crate::mcp::TOOL_GENERATE_IMAGE, &[]));
}

#[test]
fn user_message_line_embeds_pdf_documents_and_falls_back_for_other_or_oversized() {
    use crate::harness::PromptDocument;

    let dir = std::env::temp_dir().join(format!("crowbar-claude-doc-{}", crate::sys::random_hex(4)));
    std::fs::create_dir_all(&dir).unwrap();
    let small_pdf = dir.join("report.pdf");
    std::fs::write(&small_pdf, b"%PDF-1.7\nhello\n").unwrap();
    let notes_md = dir.join("notes.md");
    std::fs::write(&notes_md, b"# notes").unwrap();
    let big_pdf = dir.join("huge.pdf");
    std::fs::write(&big_pdf, b"%PDF-1.7\nbig\n").unwrap();

    let docs = vec![
        PromptDocument {
            name: "report.pdf".into(),
            mime_type: "application/pdf".into(),
            size: 15,
            path: small_pdf.clone(),
        },
        PromptDocument {
            name: "notes.md".into(),
            mime_type: "text/markdown".into(),
            size: 7,
            path: notes_md.clone(),
        },
        PromptDocument {
            name: "huge.pdf".into(),
            mime_type: "application/pdf".into(),
            size: 11 * 1024 * 1024,
            path: big_pdf.clone(),
        },
    ];

    let line = user_message_line("ses-1", "uuid-1", None, &[], &docs, "summarize");
    let content = line["message"]["content"].as_array().expect("content array");

    let doc_blocks: Vec<&serde_json::Value> = content.iter().filter(|b| b["type"] == "document").collect();
    assert_eq!(doc_blocks.len(), 1);
    assert_eq!(doc_blocks[0]["title"], "report.pdf");
    assert_eq!(doc_blocks[0]["source"]["type"], "base64");
    assert_eq!(doc_blocks[0]["source"]["media_type"], "application/pdf");
    assert!(!doc_blocks[0]["source"]["data"].as_str().unwrap_or_default().is_empty());

    let text_blocks: Vec<&str> = content
        .iter()
        .filter(|b| b["type"] == "text")
        .filter_map(|b| b["text"].as_str())
        .collect();
    assert!(
        text_blocks
            .iter()
            .any(|t| t.contains("notes.md") && t.contains(&notes_md.display().to_string())),
        "{text_blocks:?}"
    );
    assert!(
        text_blocks
            .iter()
            .any(|t| t.contains("huge.pdf") && t.contains(&big_pdf.display().to_string())),
        "{text_blocks:?}"
    );
    assert_eq!(text_blocks.last().copied(), Some("summarize"));

    let attachment_only = user_message_line("ses-1", "uuid-2", None, &[], &docs[..1], "");
    let only_content = attachment_only["message"]["content"].as_array().expect("content array");
    assert_eq!(only_content.len(), 1);
    assert_eq!(only_content[0]["type"], "document");

    let image_only = user_message_line(
        "ses-1",
        "uuid-3",
        None,
        &[PromptImage {
            mime_type: "image/png".into(),
            data_base64: "iVBORw0KGgo=".into(),
        }],
        &[],
        "",
    );
    let img_content = image_only["message"]["content"].as_array().expect("content array");
    assert_eq!(img_content.len(), 1);
    assert_eq!(img_content[0]["type"], "image");

    let _ = std::fs::remove_dir_all(&dir);
}

pub(super) fn claude_thread_config() -> crate::harness::HarnessConfig {
    crate::harness::HarnessConfig {
        id: "claude-code".into(),
        name: "Claude Code".into(),
        program: "/bin/false".into(),
        args: Vec::new(),
        env: Vec::new(),
        watch_paths: Vec::new(),
        kind: crowbar_protocol::lever::HarnessKind::ClaudeCode,
    }
}

#[test]
fn claude_catalog_offers_efforts_without_answering_unrequested_probes() {
    use super::ClaudeHarness;
    use crate::harness::{Harness, HarnessEvent, HarnessLaunchOptions};

    let options = HarnessLaunchOptions {
        thread_id: Some("parent".into()),
        ..Default::default()
    };
    let mut harness = ClaudeHarness::spawn_with_options(&claude_thread_config(), options).unwrap();
    let catalog = parse_initialize_catalog(&json!({"models":[
        {"value":"default"},
        {"value":"sonnet","supportsEffort":true,"supportedEffortLevels":["high"]}
    ]}));
    let mut events = Vec::new();
    let start = super::PendingSessionStart {
        thread_id: "parent".into(),
        session_id: new_uuid_v4(),
        afresh: false,
        catalog,
        mode: "full-access".into(),
    };
    harness.session_ready(start, Some("default".into()), &mut events);
    assert!(
        matches!(events.as_slice(), [HarnessEvent::SessionReady { catalog: Some(catalog), .. }] if catalog.efforts["sonnet"][0].id == "high")
    );
    harness.pending_events.clear();
    harness.probe_models("/tmp");
    assert!(matches!(
        harness.pending_events.make_contiguous(),
        [HarnessEvent::ModelsProbed { result: Ok(catalog), .. }] if catalog.efforts["sonnet"][0].id == "high" && catalog.efforts["default"].is_empty()
    ));
}

#[test]
fn claude_limited_delegate_refuses_extra_arguments_before_starting_the_cli() {
    use super::ClaudeHarness;
    use crate::harness::{Harness, HarnessEvent, HarnessLaunchOptions, LimitedSession};

    let mut config = claude_thread_config();
    config.args.push("--dangerously-skip-permissions".into());
    let options = HarnessLaunchOptions {
        thread_id: Some("review".into()),
        limited: Some(LimitedSession {
            system_copy: false,
            collaborate: false,
            delegates: false,
            access: crowbar_protocol::lever::DelegateAccess::FilesOnly,
            cwd: "/tmp".into(),
            model: "sonnet".into(),
            effort: "high".into(),
        }),
        ..Default::default()
    };
    let mut harness = ClaudeHarness::spawn_with_options(&config, options).unwrap();
    harness.ensure_session("review", 1, "/tmp", None, &[]);
    assert!(harness.transport.is_none());
    assert!(
        matches!(harness.pending_events.back(), Some(HarnessEvent::SessionFailed {failure: crate::harness::Failure { message, .. }, .. }) if message.contains("extra arguments"))
    );
}

#[test]
fn target_discovery_only_waits_while_a_session_is_opening() {
    use super::{ClaudeHarness, PendingControl, PendingSessionSpawn};
    use crate::harness::{Harness, HarnessLaunchOptions};
    use std::task::Poll;
    let options = HarnessLaunchOptions {
        thread_id: Some("parent".into()),
        ..Default::default()
    };
    let mut harness = ClaudeHarness::spawn_with_options(&claude_thread_config(), options).unwrap();
    harness.pending_session = Some(PendingSessionSpawn {
        thread_id: "parent".into(),
        turn: 1,
        cwd: "/tmp".into(),
        mcp_servers: Vec::new(),
    });
    harness.pending_controls.insert(
        "start".into(),
        PendingControl::InitializeThread {
            request: AccountRequest::start(),
            thread_id: "parent".into(),
            turn: 1,
            session_id: "session".into(),
            afresh: false,
            requested_hooks: true,
        },
    );
    assert_eq!(harness.task_calls_ready(), Poll::Pending);
    harness.pending_session = None;
    assert_eq!(harness.task_calls_ready(), Poll::Ready(false));
}

#[test]
fn private_call_evidence_expires_even_when_the_tool_result_never_arrives() {
    use super::ClaudeHarness;
    use crate::harness::{Harness, HarnessLaunchOptions};
    let options = HarnessLaunchOptions {
        thread_id: Some("parent".into()),
        ..Default::default()
    };
    let mut h = ClaudeHarness::spawn_with_options(&claude_thread_config(), options).unwrap();
    h.thread_to_session.insert("parent".into(), "session".into());
    let mut events = Vec::new();
    let input = json!({"label":"Code","reason":"Pair the tablet"});
    h.send_prompt("parent", 1, "session", None, Default::default(), "Pair");
    h.handle_message(
        json!({"type":"assistant","session_id":"session","parent_tool_use_id":null,
            "message":{"role":"assistant","content":[{"type":"tool_use","id":"first","name":"mcp__crowbar__request_secret","input":input}]}}),
        &mut events,
    );
    assert_eq!(
        h.request_call_session("parent", Some("first"), "request_secret", &input),
        Some("session")
    );
    h.handle_message(json!({"type":"result","subtype":"error","is_error":true}), &mut events);
    h.send_prompt("parent", 2, "session", None, Default::default(), "Try again");
    assert_eq!(
        h.request_call_session("parent", Some("first"), "request_secret", &input),
        None
    );
}

#[test]
fn a_resumed_native_task_notification_does_not_finish_the_queued_parent_command() {
    use super::ClaudeHarness;
    use crate::harness::{HarnessEvent, HarnessLaunchOptions};
    let options = HarnessLaunchOptions {
        thread_id: Some("parent".into()),
        ..Default::default()
    };
    let mut harness = ClaudeHarness::spawn_with_options(&claude_thread_config(), options).unwrap();
    harness.active_turn = Some((2, "parent".into()));
    harness.caller.begin("next");
    let mut events = Vec::new();
    harness.handle_message(
        json!({"type":"result","subtype":"success","num_turns":0,
        "origin":{"kind":"task-notification"},"result":"","is_error":false}),
        &mut events,
    );
    assert!(events.is_empty());
    assert!(harness.active_turn.is_some());
    harness.handle_message(
        json!({"type":"result","subtype":"success","num_turns":1,
        "user_message_uuid":"next","result":"Done","is_error":false}),
        &mut events,
    );
    assert!(matches!(
        events.as_slice(),
        [HarnessEvent::PromptFinished { turn: 2, .. }]
    ));
}

#[test]
fn compaction_uses_claudes_own_enabled_threshold_and_discards_stale_replies() {
    use super::{ClaudeHarness, PendingControl};
    use crate::harness::{HarnessEvent, HarnessLaunchOptions};
    let options = HarnessLaunchOptions {
        thread_id: Some("t".into()),
        ..Default::default()
    };
    let mut harness = ClaudeHarness::spawn_with_options(&claude_thread_config(), options).unwrap();
    for (enabled, threshold, expected) in [
        (true, Some(900), true),
        (false, Some(900), false),
        (true, None, false),
        (true, Some(0), false),
        (true, Some(1100), false),
    ] {
        let mut events = Vec::new();
        let response = json!({"type":"control_response","response":{"request_id":"usage","subtype":"success","response":{
            "totalTokens":720,"maxTokens":1000,"isAutoCompactEnabled":enabled,"autoCompactThreshold":threshold
        }}});
        let request = || PendingControl::Context { session_id: "s".into() };
        harness.pending_controls.insert("usage".into(), request());
        harness.handle_message(response.clone(), &mut events);
        assert!(
            matches!(events.as_slice(),[HarnessEvent::ContextUsage{session_id, usage:Some(usage)}] if session_id=="s" && usage.near_limit()==expected)
        );
        harness.pending_controls.insert("usage".into(), request());
        harness.forget_context_request();
        harness.handle_message(response, &mut events);
        assert_eq!(events.len(), 1);
    }
}

#[test]
fn claude_suggestions_follow_success_in_the_same_session() {
    use super::ClaudeHarness;
    use crate::harness::{HarnessEvent, HarnessLaunchOptions};
    let options = HarnessLaunchOptions {
        thread_id: Some("parent".into()),
        prompt_suggestions: true,
        ..Default::default()
    };
    let mut h = ClaudeHarness::spawn_with_options(&claude_thread_config(), options).unwrap();
    let mut events = Vec::new();
    h.thread_to_session.insert("parent".into(), "session".into());
    h.active_turn = Some((7, "parent".into()));
    let hint = |id| json!({"type":"prompt_suggestion","session_id":id,"suggestion":"Run tests"});
    h.handle_message(hint("session"), &mut events);
    assert!(events.is_empty());
    h.handle_message(json!({"type":"result","subtype":"success"}), &mut events);
    events.clear();
    h.handle_message(hint("other"), &mut events);
    assert!(events.is_empty());
    h.handle_message(hint("session"), &mut events);
    assert!(
        matches!(events.as_slice(),[HarnessEvent::PromptSuggestion { turn:7,text:Some(text),..}] if text=="Run tests")
    );
    events.clear();
    h.reset_thread_ephemeral();
    h.handle_message(hint("session"), &mut events);
    assert!(events.is_empty());
}

#[test]
fn claude_streams_thinking_and_compacting_status() {
    use super::ClaudeHarness;
    use crate::harness::{CompactionStatus, HarnessEvent, HarnessLaunchOptions};
    let options = HarnessLaunchOptions {
        thread_id: Some("t-1".into()),
        ..Default::default()
    };
    let mut h = ClaudeHarness::spawn_with_options(&claude_thread_config(), options).unwrap();
    h.thread_to_session.insert("t-1".into(), "s-1".into());
    h.active_turn = Some((1, "t-1".into()));

    let mut events = Vec::new();
    h.handle_message(
        json!({"type":"stream_event","event":{"type":"message_start"}}),
        &mut events,
    );
    h.handle_message(
        json!({"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"thinking"}}}),
        &mut events,
    );
    h.handle_message(
        json!({"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Inspecting "}}}),
        &mut events,
    );
    h.handle_message(
        json!({"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"code"}}}),
        &mut events,
    );
    h.handle_message(
        json!({"type":"assistant","message":{"content":[
            {"type":"thinking","thinking":"Inspecting code"},
            {"type":"tool_use","id":"call-1","name":"Bash","input":{"command":"tail -f app.log"}}
        ]}}),
        &mut events,
    );
    let thoughts: Vec<_> = events
        .iter()
        .filter_map(|ev| match ev {
            HarnessEvent::ThoughtChunk {
                harness_thought_id,
                text,
                ..
            } => Some((harness_thought_id.clone(), text.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(thoughts.len(), 2, "{thoughts:?}");
    assert_eq!(thoughts[0].0, thoughts[1].0);
    assert_eq!(format!("{}{}", thoughts[0].1, thoughts[1].1), "Inspecting code");

    events.clear();
    h.handle_message(
        json!({"type":"stream_event","event":{"type":"message_start"}}),
        &mut events,
    );
    h.handle_message(
        json!({"type":"assistant","message":{"content":[
            {"type":"thinking","thinking":"Fallback block"}
        ]}}),
        &mut events,
    );
    assert!(
        matches!(
            events.as_slice(),
            [HarnessEvent::ThoughtChunk { harness_thought_id: Some(id), text, .. }]
                if Some(id.clone()) != thoughts[0].0 && text == "Fallback block"
        ),
        "{events:?}"
    );

    events.clear();
    h.handle_message(
        json!({"type":"system","subtype":"status","status":"compacting"}),
        &mut events,
    );
    assert!(
        matches!(events.as_slice(), [HarnessEvent::Compaction { status: CompactionStatus::InProgress, session_id, id: None }] if session_id == "s-1"),
        "{events:?}"
    );
}

#[test]
fn private_claude_accounts_resume_only_the_same_store_without_discovering_or_recording_its_path() {
    use super::ClaudeHarness;
    use crate::harness::{Harness, HarnessEvent, HarnessLaunchOptions};
    use crate::keyring::{Keyring, MemoryKeyring};
    use crate::settings::{to_harness_config, to_harness_config_with_secrets};

    let root = std::env::temp_dir().join(format!("claude-private-{}", new_uuid_v4()));
    let keys = MemoryKeyring::unlocked();
    for (key, relative, expected) in [
        ("HOME", None, ".claude"),
        ("HOME", Some("~/account"), "account"),
        ("CLAUDE_CONFIG_DIR", Some("~/team/one"), "team/one"),
        ("CLAUDE_CONFIG_DIR", Some("team/two"), "team/two"),
    ] {
        let mut instance = super::builtin_instance();
        instance.enabled = true;
        instance.program = "/bin/false".into();
        instance.sensitive_env = vec![key.into()];
        let home = root.join("private-home");
        let account = home.join(expected);
        std::fs::create_dir_all(account.join("projects")).unwrap();
        let value = if key == "HOME" {
            instance.config_dir = relative.map(String::from);
            home.to_str().unwrap()
        } else {
            instance.env.insert("HOME".into(), home.display().to_string());
            relative.unwrap()
        };
        keys.seed(&instance.id, key, value);
        let scope = super::claude_continuation_key(&instance, &root);
        let mut other = instance.clone();
        other.id = "other".into();
        assert_ne!(scope, super::claude_continuation_key(&other, &root));
        assert!(super::discoverer(&to_harness_config(&instance), None, instance.sensitive_env.clone()).is_none());
        instance.watch_paths = vec![root.display().to_string()];
        assert!(
            crate::factory::discoverer_for_harness_with_keyring(
                &to_harness_config(&instance),
                keys.clone(),
                instance.sensitive_env.clone(),
            )
            .is_none()
        );

        let launch = |saved: Option<String>| {
            let secrets = keys.read_env(&instance.id, &instance.sensitive_env).unwrap();
            let cfg = to_harness_config_with_secrets(&instance, &secrets);
            let options = HarnessLaunchOptions {
                thread_id: Some("thread".into()),
                session_continuation_key: saved,
                sensitive_env: instance.sensitive_env.clone(),
                ..Default::default()
            };
            ClaudeHarness::spawn_with_options(&cfg, options).unwrap()
        };
        let first = launch(None);
        assert_eq!(super::configured_dir(&first.config), account);
        if relative.is_some() {
            assert!(
                first
                    .config
                    .env
                    .iter()
                    .any(|(name, path)| name == "CLAUDE_CONFIG_DIR" && Path::new(path) == account)
            );
        }
        let saved = first.session_continuation_key().unwrap().to_string();
        assert!(!saved.contains("private-home") && !saved.contains(expected));
        drop(first);
        let limited_key = || {
            crate::factory::limited_store(&instance, |vars| {
                assert_eq!(vars, [key]);
                let values = keys.read_env(&instance.id, vars).ok()?;
                Some(to_harness_config_with_secrets(&instance, &values))
            })
        };
        let limited = || {
            let values = keys.read_env(&instance.id, &instance.sensitive_env).unwrap();
            let config = to_harness_config_with_secrets(&instance, &values);
            let options = HarnessLaunchOptions {
                thread_id: Some("reader".into()),
                session_continuation_key: Some(saved.clone()),
                sensitive_env: instance.sensitive_env.clone(),
                limited: Some(crate::harness::LimitedSession {
                    system_copy: false,
                    collaborate: false,
                    delegates: false,
                    access: crowbar_protocol::lever::DelegateAccess::FilesOnly,
                    cwd: "/tmp".into(),
                    model: "sonnet".into(),
                    effort: "high".into(),
                }),
                ..Default::default()
            };
            ClaudeHarness::spawn_with_options(&config, options)
        };
        assert!(limited_key().as_ref() == Some(&saved));
        assert!(limited().unwrap().session_continuation_key() == Some(saved.as_str()));
        let can_recover = || {
            crate::factory::can_resume_parent(&instance, Some(&saved), &scope, None, || {
                let secrets = keys.read_env(&instance.id, &instance.sensitive_env).ok()?;
                Some(to_harness_config_with_secrets(&instance, &secrets))
            })
        };
        assert!(can_recover());
        let id = new_uuid_v4();
        let mut resumed = launch(Some(saved.clone()));
        resumed.ensure_session("thread", 2, root.to_str().unwrap(), Some(&id), &[]);
        assert!(resumed.resuming_existing && resumed.transport.is_some());
        Box::new(resumed).kill_tree(&[]);

        keys.seed(&instance.id, key, root.join("different").to_str().unwrap());
        assert!(!can_recover());
        assert!(limited_key().as_ref() != Some(&saved));
        assert!(limited().is_err());
        let mut changed = launch(Some(saved.clone()));
        changed.ensure_session("thread", 3, root.to_str().unwrap(), Some(&id), &[]);
        assert!(changed.transport.is_none());
        assert!(matches!(
            changed.pending_events.back(),
            Some(HarnessEvent::SessionFailed { .. })
        ));
        keys.seed(&instance.id, key, value);
        assert!(can_recover());
        assert!(limited_key().as_ref() == Some(&saved));
        assert!(limited().is_ok());
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_malformed_transcript_is_reported_each_scan_and_read_only_when_it_changes() {
    use crowbar_fs::inotify::Inotify;
    use std::fs;

    let home = std::env::temp_dir().join(format!("claude-cache-{}", new_uuid_v4()));
    let project = home.join(".claude/projects/sample");
    fs::create_dir_all(&project).unwrap();
    let id = new_uuid_v4();
    let path = project.join(format!("{id}.jsonl"));
    let complete =
        json!({"type":"user","cwd":home,"sessionId":id,"message":{"role":"user","content":"Hello"}}).to_string();
    fs::write(&path, format!("{complete}{{")).unwrap();
    let reads = Inotify::new().unwrap();
    reads.add_watch(&path, libc::IN_ACCESS).unwrap();
    let mut cfg = claude_thread_config();
    cfg.env.push(("HOME".into(), home.display().to_string()));
    let discovery = super::discoverer(&cfg, None, Vec::new()).unwrap();
    for first in [true, false] {
        fs::write(project.join("unrelated"), "").unwrap();
        let listing = discovery.list_sessions().unwrap();
        assert_eq!(listing.unreadable, 1);
        assert!(listing.sessions.is_empty());
        assert_eq!(!reads.read(4096).events.is_empty(), first);
    }
    fs::write(&path, complete).unwrap();
    let repaired = discovery.list_sessions().unwrap();
    assert!(!reads.read(4096).events.is_empty());
    assert_eq!(repaired.unreadable, 0);
    assert_eq!(repaired.sessions.len(), 1);
    assert_eq!(repaired.sessions[0].title.as_deref(), Some("Hello"));
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn listing_a_project_again_rejects_a_link_swapped_in_after_enumeration() {
    use super::transcript::{entries, projects};
    use std::fs;
    use std::os::unix::fs::symlink;

    let home = std::env::temp_dir().join(format!("claude-list-{}", new_uuid_v4()));
    let root = home.join("projects");
    let project = root.join("project");
    let elsewhere = home.join("elsewhere");
    fs::create_dir_all(&project).unwrap();
    let dirs = projects(&root).unwrap();
    assert_eq!(dirs, [PathBuf::from("project")]);
    fs::rename(&project, &elsewhere).unwrap();
    symlink(&elsewhere, &project).unwrap();
    assert!(entries(&root, &dirs[0]).is_err());
    let linked = home.join("linked");
    symlink(&root, &linked).unwrap();
    assert!(projects(&linked).is_err());
    fs::remove_dir_all(home).unwrap();
}

struct Pictured {
    harness: super::ClaudeHarness,
    events: Vec<crate::harness::HarnessEvent>,
}

type Pictures = Vec<(Option<String>, String, Vec<(Option<String>, Option<String>)>)>;

impl Pictured {
    fn new() -> Self {
        let mut config = claude_thread_config();
        config.env.push(("HOME".into(), "/home/person".into()));
        let options = crate::harness::HarnessLaunchOptions {
            thread_id: Some("t".into()),
            ..Default::default()
        };
        let mut harness = super::ClaudeHarness::spawn_with_options(&config, options).unwrap();
        harness.active_turn = Some((1, "t".into()));
        harness.thread_to_session.insert("t".into(), "session".into());
        Self {
            harness,
            events: Vec::new(),
        }
    }

    fn call(&mut self, id: &str, tool: &str, input: &serde_json::Value, parent: Option<&str>) {
        self.harness.handle_message(
            json!({"type":"assistant","parent_tool_use_id":parent,
                "message":{"content":[{"type":"tool_use","id":id,"name":tool,"input":input}]}}),
            &mut self.events,
        );
    }

    fn result(&mut self, id: &str, content: &serde_json::Value, is_error: bool, parent: Option<&str>) {
        self.harness.handle_message(
            json!({"type":"user","parent_tool_use_id":parent,"message":{"role":"user","content":[
                {"type":"tool_result","tool_use_id":id,"content":content,"is_error":is_error}]}}),
            &mut self.events,
        );
    }

    fn pictures(&mut self) -> Pictures {
        use crate::harness::HarnessEvent;
        let events = std::mem::take(&mut self.events);
        for (before, event) in events.iter().zip(events.iter().skip(1)) {
            if let HarnessEvent::ActImages { harness_call_id, .. } = event {
                assert!(
                    matches!(before, HarnessEvent::Act { harness_call_id: act, state: Some(state), .. }
                        | HarnessEvent::SubagentAct { harness_call_id: act, state: Some(state), .. }
                        if act == harness_call_id && state == "done"),
                    "{before:?}"
                );
            }
        }
        events
            .into_iter()
            .filter_map(|event| match event {
                HarnessEvent::ActImages {
                    thread_id,
                    harness_subagent_id,
                    harness_call_id,
                    images,
                } => {
                    assert_eq!(thread_id, "t");
                    let images = images
                        .into_iter()
                        .map(|image| (image.path.map(|path| path.display().to_string()), image.data_base64))
                        .collect();
                    Some((harness_subagent_id, harness_call_id, images))
                }
                _ => None,
            })
            .collect()
    }

    fn once(&mut self, id: &str, tool: &str, input: &serde_json::Value, content: &serde_json::Value) -> Pictures {
        self.call(id, tool, input, None);
        self.result(id, content, false, None);
        self.pictures()
    }
}

#[test]
fn an_edit_is_reported_once_it_succeeds_whoever_made_it() {
    let mut p = Pictured::new();
    let edited = |p: &mut Pictured| -> Vec<String> {
        std::mem::take(&mut p.events)
            .into_iter()
            .filter_map(|event| match event {
                crate::harness::HarnessEvent::FilesEdited { paths, .. } => Some(paths),
                _ => None,
            })
            .flatten()
            .map(|path| path.display().to_string())
            .collect()
    };
    for (id, tool, key, fails) in [
        ("a", "Edit", "file_path", false),
        ("b", "Write", "file_path", false),
        ("c", "NotebookEdit", "notebook_path", false),
        ("d", "Edit", "file_path", true),
        ("e", "Read", "file_path", false),
    ] {
        p.call(id, tool, &json!({key:format!("/work/{id}")}), None);
        assert!(edited(&mut p).is_empty(), "{tool}");
        p.result(id, &json!("ok"), fails, None);
        let reported = !fails && tool != "Read";
        let expected: Vec<_> = reported.then(|| format!("/work/{id}")).into_iter().collect();
        assert_eq!(edited(&mut p), expected, "{tool}");
        p.result(id, &json!("ok"), fails, None);
        assert!(edited(&mut p).is_empty(), "{tool}");
    }
}

fn picture(data: &str) -> serde_json::Value {
    json!({"type":"image","source":{"type":"base64","data":data,"media_type":"image/png"}})
}

fn said(agent: Option<&str>, call: &str, images: &[(Option<&str>, &str)]) -> Pictures {
    let images = images
        .iter()
        .map(|(path, data)| (path.map(str::to_owned), Some((*data).to_owned())))
        .collect();
    vec![(agent.map(str::to_owned), call.to_owned(), images)]
}

#[test]
fn an_image_claude_reads_is_reported_as_it_saw_it_with_the_file() {
    let mut p = Pictured::new();
    for (path, file) in [
        ("/shots/a.png", "/shots/a.png"),
        ("/shots/link", "/shots/link"),
        ("~/a.png", "/home/person/a.png"),
        ("a.png", "a.png"),
        ("../work/a.png", "../work/a.png"),
        ("~other/a.png", "~other/a.png"),
    ] {
        let wanted = said(None, path, &[(Some(file), "bytes")]);
        assert_eq!(
            p.once(path, "Read", &json!({"file_path":path}), &json!([picture("bytes")])),
            wanted,
            "{path}"
        );
    }
    assert_eq!(
        p.once(
            "text",
            "Read",
            &json!({"file_path":"/shots/a.png"}),
            &json!("1\tfn main() {}")
        ),
        []
    );
}

#[test]
fn another_servers_pictures_are_reported_and_crowbars_never_are() {
    let mut p = Pictured::new();
    let content = json!([
        {"type":"text","text":"here"},
        picture("first"),
        {"type":"image","source":{"type":"url","url":"https://example.org/a.png"}},
        {"type":"image","source":{"type":"file","file_id":"f","data":"no"}},
        picture(""),
        picture("second"),
        {"type":"text","text":"[Image: source: /home/person/.claude/a.png]"}
    ]);
    for tool in [
        "snap",
        "click",
        "zoom",
        "capture_window",
        "read_clipboard",
        "generate_image",
    ] {
        let other = format!("mcp__pics__{tool}");
        assert_eq!(
            p.once(&other, &other, &json!({"file_path":"/work/a.png"}), &content),
            said(None, &other, &[(None, "first"), (None, "second")])
        );
        let ours = format!("mcp__crowbar__{tool}");
        assert_eq!(p.once(&ours, &ours, &json!({}), &content), []);
        p.call(&other, &other, &json!({}), None);
        assert_eq!(p.once(&other, &ours, &json!({}), &content), [], "a reused call id");
    }
}

#[test]
fn a_failed_or_unknown_claude_call_reports_no_picture() {
    let mut p = Pictured::new();
    let content = json!([picture("bytes")]);
    p.call("failed", "mcp__pics__snap", &json!({}), None);
    p.result("failed", &content, true, None);
    p.result("failed", &content, false, None);
    p.result("never-started", &content, false, None);
    assert_eq!(p.pictures(), []);
    p.call("left", "mcp__pics__snap", &json!({}), None);
    assert_eq!(p.harness.picture_calls.len(), 1);
    p.harness.reset_thread_ephemeral();
    assert!(p.harness.picture_calls.is_empty());
}

#[test]
fn a_claude_call_reports_at_most_the_pictures_an_act_can_hold() {
    use crate::harness::MAX_IMAGES_IN_ACT;
    let mut p = Pictured::new();
    for count in [0, 1, MAX_IMAGES_IN_ACT, MAX_IMAGES_IN_ACT + 1] {
        let content = (0..count).map(|n| picture(&format!("p{n}"))).collect();
        let reported = p.once(&count.to_string(), "mcp__pics__snap", &json!({}), &content);
        assert_eq!(
            reported.first().map_or(0, |(_, _, images)| images.len()),
            count.min(MAX_IMAGES_IN_ACT)
        );
    }
}

#[test]
fn a_subagents_pictures_keep_its_name_even_when_they_came_before_it_was_known() {
    for early in [false, true] {
        let mut p = Pictured::new();
        p.call("launch", "Agent", &json!({"description":"Look","prompt":"Look"}), None);
        let started = json!({"type":"system","subtype":"task_started","task_id":"task","tool_use_id":"launch",
            "description":"Look","prompt":"Look"});
        if !early {
            p.harness.handle_message(started.clone(), &mut p.events);
        }
        p.call("read", "Read", &json!({"file_path":"/shots/a.png"}), Some("launch"));
        p.result("read", &json!([picture("bytes")]), false, Some("launch"));
        if early {
            assert_eq!(p.pictures(), []);
            p.harness.handle_message(started, &mut p.events);
        }
        assert_eq!(
            p.pictures(),
            said(Some("task"), "read", &[(Some("/shots/a.png"), "bytes")]),
            "{early}"
        );
    }
}

fn idle_claude() -> super::ClaudeHarness {
    let options = crate::harness::HarnessLaunchOptions {
        thread_id: Some("t".into()),
        ..Default::default()
    };
    let mut harness = super::ClaudeHarness::spawn_with_options(&claude_thread_config(), options).unwrap();
    harness.thread_to_session.insert("t".into(), "s".into());
    harness
}

fn heard(harness: &mut super::ClaudeHarness, message: serde_json::Value) -> Vec<crate::harness::HarnessEvent> {
    let mut events = Vec::new();
    harness.handle_message(message, &mut events);
    events
}

fn init() -> serde_json::Value {
    json!({"type":"system","subtype":"init","session_id":"s"})
}

fn spoken() -> serde_json::Value {
    json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Back."}]}})
}

fn reported(result: &str) -> serde_json::Value {
    json!({"type":"result","subtype":result,"is_error":result != "success","origin":{"kind":"task-notification"}})
}

fn retry(attempt: u64) -> serde_json::Value {
    json!({"type":"system","subtype":"api_retry","attempt":attempt,"error_status":null})
}

fn send(harness: &mut super::ClaudeHarness, turn: u64) -> String {
    use crate::harness::Harness;
    harness.send_prompt("t", turn, "s", None, crate::harness::PromptAttachments::default(), "Hi");
    harness.prompt_uuid.clone().unwrap()
}

fn lifecycle(uuid: &str, state: &str) -> serde_json::Value {
    json!({"type":"command_lifecycle","session_id":"s","command_uuid":uuid,"state":state,"reason":"Full."})
}

#[test]
fn a_run_is_one_turn_from_its_init_to_its_result() {
    use crate::harness::{Harness, HarnessEvent, TurnOutcome};
    let mut harness = idle_claude();
    assert!(heard(&mut harness, spoken()).is_empty());
    assert!(heard(&mut harness, reported("success")).is_empty());
    harness.stop_requested = true;
    assert!(matches!(
        heard(&mut harness, init()).as_slice(),
        [HarnessEvent::OwnTurnBegan { .. }]
    ));
    assert!(harness.runs_own_turn() && harness.has_background_work());
    assert!(heard(&mut harness, init()).is_empty());
    assert!(matches!(
        heard(&mut harness, spoken()).as_slice(),
        [HarnessEvent::TextChunk { .. }]
    ));
    assert!(matches!(
        heard(&mut harness, reported("success")).as_slice(),
        [HarnessEvent::OwnTurnFinished {
            outcome: TurnOutcome::Done,
            ..
        }]
    ));
    assert!(!harness.has_background_work());
    assert!(heard(&mut harness, spoken()).is_empty());
}

#[test]
fn a_run_that_cannot_reach_its_model_ends_with_the_reason() {
    use crate::harness::{HarnessEvent, TurnOutcome};
    use crowbar_protocol::lever::FailureCause;
    let mut harness = idle_claude();
    heard(&mut harness, init());
    for attempt in 1..=5 {
        heard(&mut harness, retry(attempt));
    }
    let events = heard(&mut harness, reported("error_during_execution"));
    assert!(
        matches!(events.as_slice(), [HarnessEvent::OwnTurnFinished { outcome: TurnOutcome::Failed(failure), .. }]
            if failure.cause == Some(FailureCause::Unreachable)),
        "{events:?}"
    );
}

#[test]
fn a_message_waiting_on_a_run_that_cannot_reach_its_model_ends_with_the_reason() {
    use crate::harness::{HarnessEvent, TurnOutcome};
    use crowbar_protocol::lever::FailureCause;
    let mut harness = idle_claude();
    heard(&mut harness, init());
    let uuid = send(&mut harness, 2);
    for attempt in 1..=5 {
        heard(&mut harness, retry(attempt));
    }
    let events = heard(&mut harness, lifecycle(&uuid, "cancelled"));
    assert!(
        matches!(events.as_slice(), [HarnessEvent::PromptFinished { turn: 2, outcome: TurnOutcome::Failed(failure), .. }]
            if failure.cause == Some(FailureCause::Unreachable)),
        "{events:?}"
    );
    assert!(heard(&mut harness, reported("error_during_execution")).is_empty());
}

#[test]
fn a_message_claude_code_lets_go_ends_its_turn_once_and_the_run_goes_on_in_its_own() {
    use crate::harness::{HarnessEvent, TurnOutcome};
    for (state, run_first) in [
        ("cancelled", true),
        ("discarded", true),
        ("refused", true),
        ("refused", false),
    ] {
        let mut harness = idle_claude();
        let uuid = if run_first {
            heard(&mut harness, init());
            send(&mut harness, 2)
        } else {
            let uuid = send(&mut harness, 2);
            assert!(heard(&mut harness, init()).is_empty());
            assert!(matches!(
                heard(&mut harness, spoken()).as_slice(),
                [HarnessEvent::TextChunk { .. }]
            ));
            uuid
        };
        let events = heard(&mut harness, lifecycle(&uuid, state));
        assert!(
            matches!(events.as_slice(), [
                HarnessEvent::PromptFinished { turn: 2, outcome: TurnOutcome::Failed(failure), .. },
                HarnessEvent::OwnTurnBegan { .. },
            ] if failure.message == "Full." && failure.prompt_refused),
            "{events:?}"
        );
        assert!(heard(&mut harness, lifecycle(&uuid, state)).is_empty());
        assert!(matches!(
            heard(&mut harness, reported("success")).as_slice(),
            [HarnessEvent::OwnTurnFinished { .. }]
        ));
    }
}

#[test]
fn a_stop_before_a_message_is_taken_drops_the_run_until_its_result() {
    use crate::harness::{Harness, HarnessEvent, TurnOutcome};
    let mut harness = idle_claude();
    heard(&mut harness, init());
    let uuid = send(&mut harness, 2);
    harness.cancel_session("s");
    assert!(matches!(
        heard(&mut harness, lifecycle(&uuid, "cancelled")).as_slice(),
        [HarnessEvent::PromptFinished {
            turn: 2,
            outcome: TurnOutcome::Stopped,
            ..
        }]
    ));
    assert!(harness.own_turn_abandoned().is_some());
    assert!(heard(&mut harness, spoken()).is_empty());
    let uuid = send(&mut harness, 3);
    let request = |id: &str, agent: Option<&str>| {
        json!({"type":"control_request","request_id":id,"request":{"subtype":"can_use_tool",
            "tool_name":"Bash","input":{"command":"ls"},"tool_use_id":id,"agent_id":agent}})
    };
    for late in [spoken(), retry(5), init(), request("late", None)] {
        assert!(heard(&mut harness, late.clone()).is_empty(), "{late}");
    }
    assert!(matches!(
        heard(&mut harness, request("agent", Some("inside-a-workflow"))).as_slice(),
        [HarnessEvent::PermissionRequested { .. }]
    ));
    assert!(harness.own_turn_abandoned().is_some());
    assert!(heard(&mut harness, reported("error_during_execution")).is_empty());
    assert!(harness.own_turn_abandoned().is_none() && !harness.has_background_work());
    heard(&mut harness, lifecycle(&uuid, "started"));
    assert!(matches!(
        heard(&mut harness, json!({"type":"result","subtype":"success"})).as_slice(),
        [HarnessEvent::PromptFinished {
            turn: 3,
            outcome: TurnOutcome::Done,
            ..
        }]
    ));
}

fn stream_report(harness: &mut super::ClaudeHarness) {
    use crate::harness::HarnessEvent::{TextChunk, ThoughtChunk};
    let delta =
        |delta: serde_json::Value| json!({"type":"stream_event","event":{"type":"content_block_delta","delta":delta}});
    let thinking = delta(json!({"type":"thinking_delta","thinking":"Checking."}));
    let working = delta(json!({"type":"text_delta","text":"Working."}));
    assert!(matches!(heard(harness, thinking).as_slice(), [ThoughtChunk { text, .. }] if text == "Checking."));
    assert!(matches!(heard(harness, working).as_slice(), [TextChunk { text, .. }] if text == "Working."));
}

fn answer(thought: &str, text: &str) -> serde_json::Value {
    json!({"type":"assistant","message":{"role":"assistant","content":[
        {"type":"thinking","thinking":thought},{"type":"text","text":text}
    ]}})
}

#[test]
fn a_report_is_not_repeated_when_claude_lets_a_waiting_message_go() {
    use crate::harness::HarnessEvent::{OwnTurnBegan, PromptFinished, SteerAnswered, TextChunk, ThoughtChunk};
    for (state, steered) in [
        ("refused", false),
        ("discarded", false),
        ("cancelled", false),
        ("refused", true),
    ] {
        let mut harness = idle_claude();
        heard(&mut harness, init());
        stream_report(&mut harness);
        let uuid = send(&mut harness, 2);
        if steered {
            harness.pending_steers.push(super::PendingSteer {
                steer_id: 9,
                uuid: "steer".into(),
                initialized: false,
                cancel_sent: false,
                hurried: false,
            });
        }
        let events = heard(&mut harness, lifecycle(&uuid, state));
        if steered {
            assert!(events.is_empty());
            assert!(matches!(
                heard(&mut harness, lifecycle("steer", "cancelled")).as_slice(),
                [
                    SteerAnswered { .. },
                    PromptFinished { turn: 2, .. },
                    OwnTurnBegan { .. }
                ]
            ));
        } else {
            assert!(matches!(
                events.as_slice(),
                [PromptFinished { turn: 2, .. }, OwnTurnBegan { .. }]
            ));
        }
        let copy = heard(&mut harness, answer("Checking.", "Working."));
        assert!(copy.is_empty(), "{state}, steered {steered}: {copy:?}");
        let rest = heard(&mut harness, answer("Checked.", "Done."));
        assert!(
            matches!(rest.as_slice(), [ThoughtChunk { text: thought, .. }, TextChunk { text, .. }]
            if thought == "Checked." && text == "Done.")
        );
    }
}

#[test]
fn a_message_sent_while_claude_streams_a_run_gets_only_its_own_reply() {
    use crate::harness::HarnessEvent::{PromptFinished, TextChunk, ThoughtChunk};
    use crate::harness::TurnOutcome;
    for (final_frame, separate_result) in [(true, true), (false, true), (false, false)] {
        let mut harness = idle_claude();
        heard(&mut harness, init());
        stream_report(&mut harness);

        let uuid = send(&mut harness, 2);
        if final_frame {
            let copy = heard(&mut harness, answer("Checking.", "Working."));
            assert!(copy.is_empty(), "{copy:?}");
        }
        if separate_result {
            assert!(heard(&mut harness, reported("success")).is_empty());
        }
        heard(&mut harness, lifecycle(&uuid, "started"));
        let result = if separate_result {
            heard(&mut harness, init());
            json!({"type":"result","subtype":"success"})
        } else {
            reported("success")
        };
        let reply = heard(&mut harness, answer("Checked.", "They pass."));
        assert!(
            matches!(reply.as_slice(), [ThoughtChunk { text: thought, .. }, TextChunk { text, .. }]
                if thought == "Checked." && text == "They pass."),
            "{reply:?}"
        );
        assert!(matches!(
            heard(&mut harness, result).as_slice(),
            [PromptFinished {
                turn: 2,
                outcome: TurnOutcome::Done,
                ..
            }]
        ));
    }
}

#[test]
fn a_message_waiting_on_a_run_is_not_ended_by_that_runs_result() {
    use crate::harness::HarnessEvent;
    for result in [reported("success"), json!({"type":"result","subtype":"success"})] {
        let mut harness = idle_claude();
        heard(&mut harness, init());
        let uuid = send(&mut harness, 2);
        assert!(heard(&mut harness, result.clone()).is_empty(), "{result}");
        heard(&mut harness, lifecycle(&uuid, "started"));
        assert!(heard(&mut harness, init()).is_empty());
        assert!(matches!(
            heard(&mut harness, json!({"type":"result","subtype":"success"})).as_slice(),
            [HarnessEvent::PromptFinished { turn: 2, .. }]
        ));
    }
}

#[test]
fn an_abandoned_run_says_nothing_more_and_the_next_one_is_a_turn() {
    use crate::harness::{Harness, HarnessEvent};
    let mut harness = idle_claude();
    heard(&mut harness, init());
    Harness::abandon_own_turn(&mut harness, "s");
    assert!(heard(&mut harness, spoken()).is_empty());
    assert!(!harness.runs_own_turn() && harness.own_turn_abandoned().is_some());
    assert!(heard(&mut harness, reported("error_during_execution")).is_empty());
    assert!(harness.own_turn_abandoned().is_none());
    assert!(matches!(
        heard(&mut harness, init()).as_slice(),
        [HarnessEvent::OwnTurnBegan { .. }]
    ));
}

#[test]
fn a_run_begins_its_own_turn_only_after_the_turn_of_a_message_let_go_has_ended() {
    use crate::harness::HarnessEvent;
    let mut harness = idle_claude();
    heard(&mut harness, init());
    let uuid = send(&mut harness, 2);
    harness.pending_steers.push(super::PendingSteer {
        steer_id: 9,
        uuid: "steer".into(),
        initialized: false,
        cancel_sent: false,
        hurried: false,
    });
    assert!(heard(&mut harness, lifecycle(&uuid, "refused")).is_empty());
    let events = heard(&mut harness, spoken());
    assert!(
        matches!(events.as_slice(), [HarnessEvent::TextChunk { .. }]),
        "{events:?}"
    );
    assert!(matches!(
        heard(&mut harness, lifecycle("steer", "cancelled")).as_slice(),
        [
            HarnessEvent::SteerAnswered { .. },
            HarnessEvent::PromptFinished { turn: 2, .. },
            HarnessEvent::OwnTurnBegan { .. }
        ]
    ));
}

#[test]
fn a_refused_tool_in_a_turn_claude_code_began_leaves_the_evidence_of_another_call() {
    use crate::harness::Harness;
    let mut harness = idle_claude();
    let input = json!({"label":"Token"});
    heard(&mut harness, json!({"type":"system","subtype":"init","session_id":"s"}));
    heard(
        &mut harness,
        json!({"type":"assistant","session_id":"s","parent_tool_use_id":null,"message":{"role":"assistant","content":[
            {"type":"tool_use","id":"secret","name":"mcp__crowbar__request_secret","input":input}
        ]}}),
    );
    heard(
        &mut harness,
        json!({"type":"control_request","request_id":"h","request":{
            "subtype":"hook_callback","callback_id":"lever-delegation","tool_use_id":"other","input":{}}}),
    );
    assert_eq!(
        harness.request_call_session("t", Some("secret"), "request_secret", &input),
        Some("s")
    );
    heard(&mut harness, json!({"type":"result","subtype":"success"}));
    assert_eq!(
        harness.request_call_session("t", Some("secret"), "request_secret", &input),
        None
    );
}

#[test]
fn background_work_holds_the_harness_until_the_last_of_it_ends() {
    use super::ClaudeHarness;
    use crate::harness::{Harness, HarnessLaunchOptions};
    let options = HarnessLaunchOptions {
        thread_id: Some("t".into()),
        ..Default::default()
    };
    let mut harness = ClaudeHarness::spawn_with_options(&claude_thread_config(), options).unwrap();
    harness.thread_to_session.insert("t".into(), "s".into());
    assert!(harness.background_work_changed_at().is_none());
    for (tasks, holds) in [
        (json!([{"task_id":"a"},{"task_id":"b"}]), true),
        (json!([{"task_id":"b"}]), true),
        (json!([{"task_id":"watch","ambient":true}]), false),
        (json!([{"task_id":"c"}]), true),
        (json!([]), false),
        (json!([]), false),
    ] {
        let previous = harness.background_work_changed_at();
        let changed = harness.has_background_work() != holds;
        let before = std::time::Instant::now();
        harness.handle_message(
            json!({"type":"system","subtype":"background_tasks_changed","tasks":tasks}),
            &mut Vec::new(),
        );
        assert_eq!(harness.has_background_work(), holds, "{tasks}");
        if changed {
            assert!(
                harness.background_work_changed_at().is_some_and(|at| at >= before),
                "{tasks}"
            );
        } else {
            assert_eq!(harness.background_work_changed_at(), previous, "{tasks}");
        }
    }
}

#[test]
fn native_controls_workflow_completion_survives_an_exit_with_stdout_held_open() {
    for suffix in ["", "{"] {
        workflow_completion_at_exit(suffix, false);
    }
}

#[test]
fn native_controls_workflow_completion_survives_more_than_one_read_budget_at_exit() {
    workflow_completion_at_exit("", true);
}

fn workflow_completion_at_exit(suffix: &str, backlog: bool) {
    use crate::harness::{Harness, HarnessEvent};
    use std::time::{Duration, Instant};

    let mut harness = idle_claude();
    let session = new_uuid_v4();
    harness.thread_to_session.insert("t".into(), session.clone());
    let config = std::env::temp_dir().join(new_uuid_v4());
    harness
        .config
        .env
        .push((super::CLAUDE_CONFIG_DIR_ENV.into(), config.display().to_string()));
    let env = super::transport::SpawnEnv {
        clear: true,
        set: &[],
        remove: &[],
    };
    let notification = json!({"type":"system","session_id":session,"subtype":"task_notification","task_id":"group",
            "tool_use_id":"launch","status":"completed"});
    let args = [
        "-c".into(),
        r#"printf '%s\n%s' "$1" "$2"; exec 3<&0; read -r line <&3 &"#.into(),
        "workflow".into(),
        notification.to_string(),
        suffix.into(),
    ];
    let mut transport = super::ClaudeTransport::spawn("Claude", "/bin/sh", &args, env, None, None, None).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !transport.process.has_exited() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    if backlog {
        transport.process.replay_after_read_budget(&notification);
    }
    harness.transport = Some(transport);
    for event in [
        json!({"type":"system","session_id":session,"subtype":"task_started","task_type":"local_workflow",
            "task_id":"group","tool_use_id":"launch","workflow_name":"Check the index"}),
        json!({"type":"user","session_id":session,"message":{"role":"user","content":[
            {"type":"tool_result","tool_use_id":"launch","content":"Workflow launched"}]},
            "tool_use_result":{"status":"async_launched","taskId":"group","taskType":"local_workflow","runId":"wf_index"}}),
    ] {
        heard(&mut harness, event);
    }
    assert_eq!(
        harness.task_to_thread["group"].workflow_folder.as_deref(),
        Some("wf_index")
    );
    let mut events = Vec::new();
    loop {
        events.extend(harness.on_readable());
        if events.iter().any(|event| matches!(event, HarnessEvent::Exited)) || harness.has_exited() {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let completed = events.iter().any(|event| {
        matches!(event, HarnessEvent::SubagentUpdated {
            harness_subagent_id, state: Some(state), ..
        } if harness_subagent_id == "group" && state == "done")
    });
    assert!(completed, "{suffix:?} {events:?}");
}

#[test]
fn a_command_whose_turn_ended_without_its_result_is_not_waited_on() {
    use crate::harness::Harness;
    for own in [false, true] {
        let mut harness = idle_claude();
        let env = super::transport::SpawnEnv {
            clear: false,
            set: &[],
            remove: &[],
        };
        harness.transport =
            Some(super::ClaudeTransport::spawn("Claude", "/bin/cat", &[], env, None, None, None).unwrap());
        if own {
            heard(&mut harness, init());
        } else {
            let uuid = send(&mut harness, 1);
            heard(&mut harness, lifecycle(&uuid, "started"));
        }
        heard(
            &mut harness,
            json!({"type":"system","subtype":"task_started","task_id":"task","tool_use_id":"call",
                "task_type":"local_bash","is_backgrounded":false}),
        );
        heard(&mut harness, reported("success"));
        send(&mut harness, 2);
        harness.hurry_message();
        assert!(
            !harness
                .pending_controls
                .values()
                .any(|control| matches!(control, super::PendingControl::MoveToBackground { .. })),
            "own turn: {own}"
        );
    }
}

#[test]
fn each_run_of_a_subagent_gives_its_own_prompt_and_one_run_gives_it_once() {
    use crate::harness::HarnessEvent;
    let started = |run: Option<&str>, call: &str, prompt: Option<&str>| {
        let mut started = json!({"type":"system","subtype":"task_started","task_id":"helper","tool_use_id":call,
            "description":"Check worker","subagent_type":"general-purpose","is_backgrounded":true,"spawn_depth":1,
            "task_type":"local_agent"});
        if let Some(run) = run {
            started["run_id"] = json!(run);
        }
        if let Some(prompt) = prompt {
            started["prompt"] = json!(prompt);
        }
        started
    };
    let runs = |numbered: bool| {
        let run = |id: &'static str| numbered.then_some(id);
        [
            (started(run("0a-1"), "call-1", Some("Check the worker")), true),
            (started(run("0a-1"), "call-1", Some("Check the worker")), false),
            (started(run("0b-2"), "call-2", Some("Now run the tests")), true),
            (started(run("0c-3"), "call-3", Some("Now run the tests")), true),
            (started(run("0d-4"), "call-4", None), false),
            (started(run("0e-5"), "call-5", Some("Check worker")), true),
        ]
    };
    for numbered in [true, false] {
        let mut harness = idle_claude();
        for (index, (message, prompts)) in runs(numbered).into_iter().enumerate() {
            let expected = message["prompt"].as_str().unwrap_or_default().to_owned();
            let given: Vec<_> = heard(&mut harness, message)
                .into_iter()
                .filter_map(|event| match event {
                    HarnessEvent::SubagentMessage { role, text, begins, .. } => Some((role, text, begins)),
                    _ => None,
                })
                .collect();
            let wanted = if prompts {
                vec![("prompt".to_owned(), expected, true)]
            } else {
                Vec::new()
            };
            assert_eq!(given, wanted, "{numbered} {index}");
        }
    }
}

#[test]
fn claudes_own_background_command_tracks_its_task_from_the_result_to_the_notification() {
    use crate::harness::HarnessEvent;
    for immediately in [true, false] {
        let mut harness = idle_claude();
        heard(&mut harness, init());
        heard(
            &mut harness,
            json!({"type":"assistant", "message":{"role":"assistant","content":[
            {"type":"tool_use", "id":"call","name":"Bash","input":{"command":"make","description":"Build"}}]}}),
        );
        heard(
            &mut harness,
            json!({"type":"system","subtype":"task_started","task_id":"build",
            "tool_use_id":"call","task_type":"local_bash","is_backgrounded":immediately}),
        );
        if !immediately {
            heard(
                &mut harness,
                json!({"type":"system","subtype":"task_updated","task_id":"build",
                "patch":{"is_backgrounded":true}}),
            );
        }
        let result = heard(
            &mut harness,
            json!({"type":"user","message":{"role":"user","content":[
            {"type":"tool_result","tool_use_id":"call","content":"Task output file","is_error":false}]}}),
        );
        assert!(result.iter().any(|event|matches!(event, HarnessEvent::Act {
            harness_call_id, state:Some(state), detail:Some(detail), ..
        } if harness_call_id=="call" && state=="background" && !detail.contains("your message") && !detail.contains("file"))),"{result:?}");
        let finished = json!({"type":"system","subtype":"task_notification","task_id":"build",
            "tool_use_id":"call","status":"failed","summary":"Build failed with exit code 7"});
        let mut unrelated = finished.clone();
        unrelated["task_id"] = json!("other");
        assert!(heard(&mut harness, unrelated).is_empty());
        let result = heard(&mut harness, finished.clone());
        assert!(
            matches!(result.as_slice(), [HarnessEvent::Act {
            harness_call_id, state:Some(state), detail:Some(detail), ..
        }] if harness_call_id=="call" && state=="failed" && detail.contains("exit code 7")),
            "{result:?}"
        );
        assert!(heard(&mut harness, finished).is_empty());
    }
}

#[test]
fn a_helpers_foreground_bash_can_be_backgrounded_by_claude_but_not_by_lever() {
    use crate::harness::HarnessEvent;
    for owner in [json!({"owned_by_subagent":true}), json!({"parent_task_id":"helper"})] {
        let mut harness = idle_claude();
        heard(&mut harness, init());
        heard(
            &mut harness,
            json!({"type":"system","subtype":"task_started","task_id":"helper","tool_use_id":"launch",
            "task_type":"local_agent","is_backgrounded":true}),
        );
        heard(
            &mut harness,
            json!({"type":"assistant","parent_tool_use_id":"launch","message":{"role":"assistant","content":[
            {"type":"tool_use","id":"call","name":"Bash","input":{"command":"make"}}]}}),
        );
        let mut task = json!({"type":"system","subtype":"task_started","task_id":"build",
            "tool_use_id":"call","task_type":"local_bash","is_backgrounded":false});
        task.as_object_mut().unwrap().extend(owner.as_object().unwrap().clone());
        heard(&mut harness, task);
        assert!(harness.step_work.take_waited_on().is_empty());
        heard(
            &mut harness,
            json!({"type":"system","subtype":"task_updated","task_id":"build",
            "patch":{"is_backgrounded":true}}),
        );
        let result = heard(
            &mut harness,
            json!({"type":"user","parent_tool_use_id":"launch","message":{"role":"user","content":[
            {"type":"tool_result","tool_use_id":"call","content":"Ready","is_error":false}]}}),
        );
        let reported = |events: &[HarnessEvent], wanted: &str| {
            events.iter().any(|event| {
                matches!(event, HarnessEvent::SubagentAct {
                harness_subagent_id, harness_call_id, state:Some(state), ..
            } if harness_subagent_id=="helper" && harness_call_id=="call" && state==wanted)
            })
        };
        assert!(reported(&result, "background"), "{result:?}");
        let ended = heard(
            &mut harness,
            json!({"type":"system","subtype":"task_notification","task_id":"build",
            "tool_use_id":"call","status":"completed"}),
        );
        assert!(reported(&ended, "done"), "{ended:?}");
    }
}

#[test]
fn auto_support_distinguishes_unlisted_models_from_an_older_harness() {
    let modern = parse_initialize_catalog(&json!({"models":[
        {"value":"default","supportsAutoMode":true},
        {"value":"custom"},
        {"value":"disabled","supportsAutoMode":false}
    ]}));
    assert_eq!(
        modern.models.iter().map(|m| m.auto_unavailable).collect::<Vec<_>>(),
        [false, true, true]
    );
    let legacy = parse_initialize_catalog(&json!({"models":[{"value":"default"}]}));
    assert!(!legacy.models[0].auto_unavailable);
}

proptest! {
    #[test]
    fn usage_limit_repeated_claude_429_needs_the_same_known_account_session_and_model_before_reset(
        delta in prop_oneof![1..=crate::mcp::MAX_WAIT_AHEAD_SECS, -2000i64..=0, any::<i64>()],
        elapsed in 0..=1200i64,
        changes in prop_oneof![Just(0u8), 1u8..=7],
        unknown in prop_oneof![Just(0u8), 1u8..=7],
    ) {
        use crowbar_protocol::lever::FailureCause;
        let now = 1_800_000_000i64;
        let at = now.saturating_add(delta);
        let error = json!({"api_error_status":429});
        let mut api = super::failure::ApiFailure::default();
        api.rate_limit(
            &json!({"status":"rejected","resetsAt":at}),
            (unknown & 1 == 0).then_some("session"),
            (unknown & 2 == 0).then_some("account"),
            (unknown & 4 == 0).then_some("model"),
        );
        let first = api.end(&error, String::new(), now);
        prop_assert_eq!(first.cause, Some(FailureCause::UsageLimit));
        api.begin_prompt(
            if changes & 1 == 0 { "session" } else { "other" },
            Some(if changes & 2 == 0 { "account" } else { "other" }),
            Some(if changes & 4 == 0 { "model" } else { "other" }),
            now,
        );
        let next = api.end(&error, String::new(), now + elapsed);
        let applies = changes == 0 && unknown == 0 && delta > elapsed && delta <= crate::mcp::MAX_WAIT_AHEAD_SECS;
        prop_assert_eq!(next.resets_at, applies.then_some(at));
        let expected = if applies { FailureCause::UsageLimit } else { FailureCause::RateLimited };
        prop_assert_eq!(next.cause, Some(expected));
    }
}

#[test]
fn machine_activity_reports_claude_result_tokens_and_keeps_the_estimate_separate() {
    use crate::harness::{Harness, HarnessEvent};
    use crowbar_protocol::lever::{ReportedTokens, UsageAmount};
    for (session, input, expected) in [
        ("s", json!(5), Some(19_u64)),
        ("s", json!(u64::MAX), None),
        ("s", json!(-1), None),
        ("other", json!(5), None),
    ] {
        let mut harness = idle_claude();
        heard(&mut harness, init());
        let mut result = reported("success");
        result["session_id"] = json!(session);
        result["usage"] =
            json!({"input_tokens":input,"output_tokens":2,"cache_creation_input_tokens":9,"cache_read_input_tokens":3});
        result["total_cost_usd"] = json!(0.0032);
        let events = heard(&mut harness, result);
        let report = events.iter().find_map(|event| match event {
            HarnessEvent::Usage { session_id, usage } if session_id == "s" => Some(usage),
            _ => None,
        });
        if session == "s" {
            let report = report.unwrap();
            assert_eq!(report.tokens, expected.map(ReportedTokens::Result));
            assert_eq!(report.result_estimate, UsageAmount::new(0.0032, "USD"));
            assert_eq!(report.session_cost, None);
        } else {
            assert!(report.is_none());
        }
        Box::new(harness).kill_tree(&[]);
    }
}

#[test]
fn machine_activity_a_second_claude_estimate_is_a_total_with_no_per_turn_price() {
    use crate::harness::{Harness, HarnessEvent};
    let mut harness = idle_claude();
    let mut labels = Vec::new();
    for total in [3.0, 3.1] {
        heard(&mut harness, init());
        let mut result = reported("success");
        result["session_id"] = json!("s");
        result["total_cost_usd"] = json!(total);
        result["usage"] = json!({"input_tokens": 4, "output_tokens": 3});
        let events = heard(&mut harness, result);
        labels.push(
            events
                .iter()
                .find_map(|event| match event {
                    HarnessEvent::Usage { session_id, usage } if session_id == "s" => Some(usage.description()),
                    _ => None,
                })
                .unwrap(),
        );
    }
    Box::new(harness).kill_tree(&[]);
    assert_eq!(
        labels,
        [
            "Reported tokens in last result 7 · Cost unknown · Estimated total 3 USD",
            "Reported tokens in last result 7 · Cost unknown · Estimated total 3.1 USD",
        ]
    );
}
