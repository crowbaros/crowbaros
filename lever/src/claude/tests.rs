//! Unit tests for Claude Code protocol builders, formatters, permission
//! filtering, and private `0600` MCP configuration handling.

use super::format::{
    CLAUDE_MODES, crowbar_mcp_tool_name, format_exit_plan_mode, format_tool_call, format_tool_result_detail,
    from_claude_mode, normalize_tool_name, parse_account_auth, parse_ask_user_question, parse_initialize_catalog,
    parse_initialize_commands, redact_claude_text, should_auto_allow_crowbar_mcp, single_choice_answers_map,
    structured_question_answers_map, to_claude_mode,
};
use super::protocol::{
    allow_control_response, is_valid_uuid, new_uuid_v4, question_updated_input, session_permission_updates,
    user_message_line,
};
use super::transport::{SCRUBBED_CLAUDE_ENV, prepare_spawn_env, probe_args, write_private_mcp_config};
use crate::actions::ActionPermission;
use crate::harness::PromptImage;
use crate::mcp::McpServerSpec;
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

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
    assert!(parsed.catalog.supported);
    assert_eq!(parsed.catalog.default_model.as_deref(), Some("default"));
    assert_eq!(parsed.catalog.modes.len(), 5);
    assert_eq!(parsed.catalog.models.len(), 2);
    assert_eq!(parsed.catalog.models[0].provider.as_ref().unwrap().0, "anthropic");

    let def_efforts = parsed.efforts.get("default").unwrap();
    assert_eq!(def_efforts.len(), 5);
    assert_eq!(def_efforts[3].id, "xhigh");
    assert_eq!(def_efforts[3].name, "Extra high");
    assert!(!parsed.efforts.contains_key("haiku"));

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
    let filtered = session_permission_updates(&suggestions, "Bash");
    assert_eq!(filtered.len(), 2);
    assert!(filtered.iter().all(|u| u["type"] != "setMode"));
    assert!(filtered.iter().all(|u| u["destination"] == "session"));

    let fallback = session_permission_updates(
        &[json!({"type": "setMode", "mode": "acceptEdits", "destination": "session"})],
        "Write",
    );
    assert_eq!(fallback.len(), 1);
    assert_eq!(fallback[0]["type"], "addRules");
    assert_eq!(fallback[0]["destination"], "session");
    assert_eq!(fallback[0]["rules"][0]["toolName"], "Write");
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
    assert!(should_auto_allow_crowbar_mcp("run_as_root", &perms));
    assert!(should_auto_allow_crowbar_mcp("run_as_root_in_order", &perms));
    assert!(should_auto_allow_crowbar_mcp("desktop_context", &perms));
    assert!(should_auto_allow_crowbar_mcp("read_clipboard", &perms));
    assert!(should_auto_allow_crowbar_mcp("wifi_scan", &perms));
    assert!(should_auto_allow_crowbar_mcp("package_install", &perms));

    assert!(!should_auto_allow_crowbar_mcp("make_project", &perms));
    assert!(!should_auto_allow_crowbar_mcp("set_wait", &perms));
    assert!(!should_auto_allow_crowbar_mcp("notes_create", &perms));
    assert!(!should_auto_allow_crowbar_mcp("unknown_dynamic", &perms));
}

#[test]
fn share_tool_results_never_keep_share_payloads_in_act_detail() {
    assert_eq!(
        format_tool_result_detail("crowbar_read_clipboard", Some(&json!("SECRET_CLIPBOARD")), false),
        None
    );
    let detail = format_tool_result_detail(
        "Bash",
        Some(&json!("hello\n<shared-clipboard>\nSECRET\n</shared-clipboard>\nworld")),
        false,
    )
    .unwrap();
    assert!(!detail.contains("SECRET"));
    assert!(detail.contains("hello"));
    assert!(detail.contains("world"));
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

    let tracked = HashMap::from([(
        "/home/person/.claude/plans/p.md".to_string(),
        "1. Step one\n2. Step two".to_string(),
    )]);
    let (title, body) = format_exit_plan_mode(&json!({}), &tracked, Some("/home/person/.claude/plans/p.md"));
    assert_eq!(title, "Approve this plan?");
    assert_eq!(body.as_deref(), Some("1. Step one\n2. Step two"));
}

#[test]
fn redacts_internal_ids_and_builds_valid_uuid_v4_and_user_blocks() {
    let uuid = new_uuid_v4();
    assert!(is_valid_uuid(&uuid), "{uuid}");
    assert_eq!(&uuid[14..15], "4");
    assert!(matches!(&uuid[19..20], "8" | "9" | "a" | "b"), "{uuid}");

    let msg = user_message_line(
        &uuid,
        "m-1",
        Some("Desktop context"),
        &[PromptImage {
            mime_type: "image/png".into(),
            data_base64: "AQID".into(),
        }],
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
