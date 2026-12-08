//! Unit tests for ACP formatting, dialect isolation, history replay, and session routing.

use super::dialect::{AcpDialect, ChildUpdateBody, GenericAcpDialect, OpenCodeAcpDialect, dialect_for_config};
use super::format::{
    extract_effort, extract_model_catalog, extract_modes, harness_commands, line_diff, redact_ids, request_detail,
    tool_detail, value_to_detail,
};
use super::history::HistoryBuilder;
use super::*;
use crate::harness::{EffortOption, HarnessCommand, HarnessDialect, ModelOption};
use crate::mcp;
use crate::opencode::{ASK_FIRST_AGENT, build_harness_env, opencode_config_content};
use agent_client_protocol_schema::v1::{AvailableCommandsUpdate, SessionConfigOption, ToolCallUpdateFields, ToolKind};
use serde_json::{Value, json};
use std::path::Path;

const MAX_DETAIL_LINES: usize = 400;

#[test]
fn an_id_is_redacted_as_a_whole_word_and_the_longest_first() {
    assert_eq!(
        redact_ids("failed on call-10 after call-1", vec!["call-1", "call-10"]),
        "failed on [redacted] after [redacted]"
    );
    assert_eq!(redact_ids("vec1 failed in c1", vec!["c1"]), "vec1 failed in [redacted]");
    assert_eq!(
        redact_ids("failed after 10 seconds", vec!["1"]),
        "failed after 10 seconds"
    );
    assert_eq!(
        redact_ids("session s-9: s-9.", vec!["s-9", ""]),
        "session [redacted]: [redacted]."
    );
    // An ID that follows itself at once is inside a longer word both times.
    assert_eq!(redact_ids("c1c1 and ac1c1", vec!["c1"]), "c1c1 and ac1c1");
    assert_eq!(redact_ids("c1 c1", vec!["c1"]), "[redacted] [redacted]");
}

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

    // 1. OpenCode rawOutput shape `{ "output": "<json>", "metadata": { ... } }`
    let opencode_raw = json!({
        "output": snapshot_json,
        "metadata": { "sessionID": "ses_1", "truncated": false }
    });
    let from_opencode = tool_detail(&[], Some(&opencode_raw), Some(&json!({}))).expect("opencode rawOutput detail");
    let parsed: crowbar_ipc::protocol::DesktopContext = serde_json::from_str(&from_opencode).unwrap();
    assert_eq!(parsed.workspace, 2);
    assert_eq!(parsed.pointer_display.as_deref(), Some("DP-1"));
    assert_eq!(parsed.displays.len(), 1);

    // 2. Raw MCP CallToolResult shape `{ "content": [{ "type": "text", "text": "<json>" }] }`
    let mcp_raw = json!({
        "content": [{ "type": "text", "text": snapshot_json }]
    });
    let from_mcp = tool_detail(&[], Some(&mcp_raw), None).expect("mcp rawOutput detail");
    let parsed_mcp: crowbar_ipc::protocol::DesktopContext = serde_json::from_str(&from_mcp).unwrap();
    assert_eq!(parsed_mcp.windows[0].id, "0x2");

    // 3. Unrelated tools with `rawOutput.output` keep existing fallback behavior
    //    (do not hijack persisted act detail with arbitrary stdout).
    let unrelated_out = json!({ "output": "total 42\ndrwxr-xr-x", "exit": 0 });
    assert_eq!(
        tool_detail(&[], Some(&unrelated_out), Some(&json!({ "command": "ls -la" }))),
        Some("ls -la".to_string())
    );
    assert_eq!(tool_detail(&[], Some(&unrelated_out), None), None);

    // 4. End-to-end ACP replay (`HistoryBuilder`) from an OpenCode-shaped
    //    `ToolCall` + `ToolCallUpdate` produces an act whose detail parses as
    //    `DesktopContext` (the exact payload the shell drawer formats).
    let mut builder = HistoryBuilder::new();
    let dialect = OpenCodeAcpDialect::default();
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
    let act_ctx: crowbar_ipc::protocol::DesktopContext =
        serde_json::from_str(act.detail.as_deref().expect("act detail")).unwrap();
    assert_eq!(act_ctx.workspace, 2);
    assert_eq!(act_ctx.windows[0].id, "0x2");
}

#[test]
fn opencode_config_content_disables_self_update_adds_ask_first_and_preserves_other_keys() {
    let default_cfg: Value = serde_json::from_str(&opencode_config_content(None, &[])).unwrap();
    assert_eq!(default_cfg["update"], json!("disable"));
    assert_eq!(default_cfg["default_agent"], json!(ASK_FIRST_AGENT));
    assert_eq!(default_cfg["agent"][ASK_FIRST_AGENT]["mode"], json!("primary"));
    assert_eq!(
        default_cfg["agent"][ASK_FIRST_AGENT]["permission"]["bash"],
        json!({ "*": "ask" })
    );
    assert_eq!(
        default_cfg["agent"][ASK_FIRST_AGENT]["permission"]["edit"],
        json!({ "*": "ask" })
    );
    assert_eq!(
        default_cfg["agent"][ASK_FIRST_AGENT]["permission"]["crowbar_*"],
        json!({ "*": "ask" })
    );
    assert_eq!(
        default_cfg["agent"][ASK_FIRST_AGENT]["permission"]["crowbar_make_project"],
        json!({ "*": "ask" })
    );
    assert_eq!(
        default_cfg["agent"][ASK_FIRST_AGENT]["permission"]["crowbar_desktop_context"],
        json!({ "*": "allow" })
    );
    assert_eq!(
        default_cfg["agent"][ASK_FIRST_AGENT]["permission"]["subagent"],
        json!({
            "*": "ask",
            "general": "deny",
            "explore": "deny",
            "crowbar-ask-first-general": "allow",
            "crowbar-ask-first-explore": "allow"
        })
    );
    assert_eq!(
        default_cfg["agent"]["crowbar-ask-first-general"]["mode"],
        json!("subagent")
    );
    assert_eq!(
        default_cfg["agent"]["crowbar-ask-first-general"]["permission"]["bash"],
        json!({ "*": "ask" })
    );
    assert_eq!(
        default_cfg["agent"]["crowbar-ask-first-general"]["permission"]["edit"],
        json!({ "*": "ask" })
    );
    assert_eq!(
        default_cfg["agent"]["crowbar-ask-first-explore"]["mode"],
        json!("subagent")
    );
    assert_eq!(
        default_cfg["agent"]["crowbar-ask-first-explore"]["permission"]["bash"],
        json!({ "*": "ask" })
    );
    assert_eq!(
        default_cfg["agent"]["build"]["permission"]["subagent"]["crowbar-ask-first-*"],
        json!("deny")
    );
    assert_eq!(
        default_cfg["agent"]["plan"]["permission"]["subagent"]["crowbar-ask-first-*"],
        json!("deny")
    );

    let merged: Value = serde_json::from_str(&opencode_config_content(
        Some(r#"{"model":"stub/stub-1","update":"auto","agent":{"mine":{"mode":"primary"}}}"#),
        &[],
    ))
    .unwrap();
    assert_eq!(merged["model"], json!("stub/stub-1"));
    assert_eq!(merged["update"], json!("disable"));
    assert_eq!(merged["default_agent"], json!(ASK_FIRST_AGENT));
    assert_eq!(merged["agent"]["mine"], json!({ "mode": "primary" }));
    assert_eq!(merged["agent"][ASK_FIRST_AGENT]["mode"], json!("primary"));

    assert_eq!(
        serde_json::from_str::<Value>(&opencode_config_content(Some("not-json"), &[])).unwrap()["update"],
        json!("disable")
    );
}

#[test]
fn harness_env_toggles_free_hosted_models_without_losing_extra_env() {
    // Without extra env, free_hosted_models=false also disables models.opencode.ai fetch.
    let (default_off, _) = build_harness_env(&[], None, &[], false);
    assert!(default_off.contains(&("OPENCODE_DISABLE_FREE_MODELS".into(), "1".into())));
    assert!(default_off.contains(&("OPENCODE_DISABLE_MODELS_FETCH".into(), "1".into())));

    let (default_on, rm_default_on) = build_harness_env(&[], None, &[], true);
    assert!(!default_on.iter().any(|(k, _)| k == "OPENCODE_DISABLE_FREE_MODELS"));
    assert!(!default_on.iter().any(|(k, _)| k == "OPENCODE_DISABLE_MODELS_FETCH"));
    assert_eq!(rm_default_on, vec!["OPENCODE_DISABLE_FREE_MODELS"]);

    // Even an explicit `=0` cannot re-enable models.opencode.ai fetch while free Models are off.
    let override_zero = vec![("OPENCODE_DISABLE_MODELS_FETCH".to_string(), "0".to_string())];
    let (forced_off, _) = build_harness_env(&override_zero, None, &[], false);
    assert!(forced_off.contains(&("OPENCODE_DISABLE_MODELS_FETCH".into(), "1".into())));
    assert!(!forced_off.contains(&("OPENCODE_DISABLE_MODELS_FETCH".into(), "0".into())));

    // Explicit --harness-env OPENCODE_DISABLE_MODELS_FETCH=1 is preserved in both states.
    let extra = vec![("OPENCODE_DISABLE_MODELS_FETCH".to_string(), "1".to_string())];
    let (set_off, rm_off) = build_harness_env(&extra, None, &[], false);
    assert_eq!(
        set_off
            .iter()
            .filter(|(k, _)| k == "OPENCODE_DISABLE_MODELS_FETCH")
            .count(),
        1
    );
    assert!(set_off.contains(&("OPENCODE_DISABLE_FREE_MODELS".into(), "1".into())));
    assert!(
        set_off
            .iter()
            .any(|(k, v)| k == "OPENCODE_CONFIG_CONTENT" && v.contains("disable"))
    );
    assert!(rm_off.is_empty());

    let (set_on, rm_on) = build_harness_env(&extra, None, &[], true);
    assert!(set_on.contains(&("OPENCODE_DISABLE_MODELS_FETCH".into(), "1".into())));
    assert!(!set_on.iter().any(|(k, _)| k == "OPENCODE_DISABLE_FREE_MODELS"));
    assert_eq!(rm_on, vec!["OPENCODE_DISABLE_FREE_MODELS"]);
}

#[test]
fn generic_acp_dialect_injects_no_opencode_env_or_extensions() {
    let cfg = HarnessConfig {
        id: "gemini".into(),
        name: "Gemini".into(),
        program: "/usr/bin/gemini".into(),
        args: vec!["--acp".into()],
        env: vec![("CUSTOM".into(), "1".into())],
        watch_paths: Vec::new(),
        dialect: Some(HarnessDialect::GenericAcp),
    };
    let dialect = dialect_for_config(&cfg);
    let (env_set, env_remove) = dialect.prepare_spawn_env(&cfg, HarnessLaunchOptions::default());
    assert_eq!(env_set, vec![("CUSTOM".into(), "1".into())]);
    assert!(env_remove.is_empty());
    let (disc_set, disc_remove) = dialect.prepare_discovery_env(&cfg);
    assert_eq!(disc_set, vec![("CUSTOM".into(), "1".into())]);
    assert_eq!(disc_remove, vec!["PWD"]);
    assert!(dialect.initialize_client_meta().is_none());
    assert!(dialect.steering_method().is_none());
    assert!(dialect.child_update_notification_method().is_none());
    assert!(!dialect.holds_prompt_during_subagent_request());
    assert_eq!(dialect.harness_mode("ask-first"), Some("ask-first"));
    let spec = McpServerSpec::crowbar(PathBuf::from("/bin/lever"), Path::new("/tmp/t.sock"), "a", "s");
    assert!(
        !dialect
            .enrich_mcp_server(&spec)
            .env
            .iter()
            .any(|(k, _)| k == mcp::ENV_MCP_META_SESSION_KEY)
    );

    let mut oc = OpenCodeAcpDialect::default();
    assert!(oc.holds_prompt_during_subagent_request());
    assert!(
        oc.enrich_mcp_server(&spec)
            .env
            .contains(&(mcp::ENV_MCP_META_SESSION_KEY.into(), "ai.opencode/sessionID".into()))
    );
    // When OpenCode receives crowbar via OPENCODE_CONFIG_CONTENT (codemode: false),
    // ACP session requests omit crowbar for real OpenCode so experimental.mcp.add
    // cannot overwrite codemode: false, while non-OpenCode harnesses still get it.
    let (oc_env, _) = oc.prepare_spawn_env(
        &cfg,
        HarnessLaunchOptions {
            free_hosted_models: false,
            mcp_server: Some(spec.clone()),
            ..HarnessLaunchOptions::default()
        },
    );
    let oc_cfg: Value =
        serde_json::from_str(&oc_env.iter().find(|(k, _)| k == "OPENCODE_CONFIG_CONTENT").unwrap().1).unwrap();
    assert_eq!(oc_cfg["mcp"]["crowbar"]["codemode"], false);
    assert!(oc.include_acp_mcp_server(&spec), "non-opencode harness still uses ACP");
    oc.on_initialize(Some("opencode"));
    assert!(
        !oc.include_acp_mcp_server(&spec),
        "real opencode must not re-add crowbar via ACP and clobber codemode: false"
    );
}

#[test]
fn wrapper_launcher_gets_opencode_dialect_consistently_across_launch_and_discovery() {
    let wrapper_cfg = HarnessConfig {
        id: "harness-1".into(),
        name: "Custom Wrapper".into(),
        program: "/usr/local/bin/agent-wrapper".into(),
        args: vec!["acp".into()],
        env: vec![
            ("XDG_DATA_HOME".into(), "/tmp/fake-xdg-data".into()),
            ("OPENCODE_DB".into(), String::new()),
        ],
        watch_paths: Vec::new(),
        dialect: None,
    };
    let dialect = dialect_for_config(&wrapper_cfg);
    let (spawn_env, _) = dialect.prepare_spawn_env(&wrapper_cfg, HarnessLaunchOptions::default());
    assert!(
        spawn_env.iter().any(|(k, _)| k == "OPENCODE_CONFIG_CONTENT"),
        "wrapper launcher using default dialect must keep OpenCode spawn env"
    );
    let (disc_env, _) = dialect.prepare_discovery_env(&wrapper_cfg);
    assert!(
        disc_env.iter().any(|(k, _)| k == "OPENCODE_CONFIG_CONTENT"),
        "wrapper launcher using default dialect must keep OpenCode discovery env"
    );
    assert_eq!(dialect.steering_method(), Some("_session/steering"));
    assert!(dialect.holds_prompt_during_subagent_request());

    // Explicit OpenCode dialect selects OpenCodeSessionDiscoverer (watching OpenCode's
    // DB and using OpenCode classification) even when the wrapper has a custom name/path.
    let explicit_oc = HarnessConfig {
        dialect: Some(HarnessDialect::OpenCodeAcp),
        ..wrapper_cfg.clone()
    };
    let oc_disc = discoverer_for_harness(&explicit_oc).expect("explicit opencode dialect gets discoverer");
    assert!(oc_disc.needs_classification());
    assert!(
        oc_disc
            .watch_specs()
            .iter()
            .any(|s| s.dir == Path::new("/tmp/fake-xdg-data/opencode")),
        "explicit opencode wrapper must watch OpenCode's DB path: {:?}",
        oc_disc.watch_specs()
    );

    // Explicit GenericAcp opts out of OpenCode discovery even if named OpenCode.
    let explicit_generic = HarnessConfig {
        name: "OpenCode".into(),
        program: "/usr/local/bin/opencode".into(),
        dialect: Some(HarnessDialect::GenericAcp),
        ..wrapper_cfg.clone()
    };
    assert!(discoverer_for_harness(&explicit_generic).is_none());

    // Spawning a real child via the production AcpHarnessFactory applies the same dialect.
    let mut factory = AcpHarnessFactory;
    let cat_wrapper = HarnessConfig {
        program: "/bin/cat".into(),
        args: Vec::new(),
        ..wrapper_cfg
    };
    let harness = factory
        .spawn(&cat_wrapper, HarnessLaunchOptions::default())
        .expect("spawn via production factory");
    assert!(harness.capabilities().holds_prompt_during_subagent_request);
    harness.kill_tree(&[]);
}

#[test]
fn no_models_error_is_recognized_by_error_name_or_message() {
    let oc = OpenCodeAcpDialect::default();
    assert!(oc.is_no_models_error(
        &json!({ "code": -32603, "message": "Internal error", "data": { "errorName": "CatalogNotReady" } }),
        "Internal error"
    ));
    assert!(oc.is_no_models_error(
        &json!({ "code": -32603, "message": "Internal error: No models are available" }),
        "Internal error: No models are available"
    ));
    assert!(!oc.is_no_models_error(&json!({ "code": -32603, "message": "Timeout" }), "Timeout"));
    // Transient errors mentioning the catalog must NOT masquerade as an empty catalog.
    assert!(!oc.is_no_models_error(
        &json!({ "code": -32603, "message": "Model catalog request timed out" }),
        "Model catalog request timed out"
    ));

    let generic = GenericAcpDialect;
    assert!(!generic.is_no_models_error(
        &json!({ "code": -32603, "message": "Internal error", "data": { "errorName": "CatalogNotReady" } }),
        "Internal error"
    ));
    assert!(!generic.is_no_models_error(
        &json!({ "code": -32603, "message": "Model catalog request timed out" }),
        "Model catalog request timed out"
    ));
    assert!(generic.is_no_models_error(
        &json!({ "code": -32603, "message": "No models are available" }),
        "No models are available"
    ));
}

#[test]
fn a_change_shows_as_the_lines_it_removes_and_adds_with_a_few_around_it() {
    assert_eq!(
        line_diff(Some("alpha line\n"), "beta line\n"),
        "-alpha line\n+beta line"
    );
    assert_eq!(line_diff(None, "hello\nworld\n"), "+hello\n+world");
    let old = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";
    let new = "1\n2\n3\n4\nfive\n6\n7\n8\n9\n";
    assert_eq!(line_diff(Some(old), new), " 2\n 3\n 4\n-5\n+five\n 6\n 7\n 8");
    let long: String = (0..1000).map(|n| format!("{n}\n")).collect();
    let shown = line_diff(None, &long);
    assert_eq!(shown.lines().count(), MAX_DETAIL_LINES + 1);
    assert!(shown.ends_with("… 600 more lines put in"));

    // A long replacement shows what it takes out and what it puts in.
    let old: String = (0..450).map(|n| format!("old {n}\n")).collect();
    let new: String = (0..450).map(|n| format!("new {n}\n")).collect();
    let shown = line_diff(Some(&old), &new);
    let lines: Vec<&str> = shown.lines().collect();
    assert_eq!(lines.len(), MAX_DETAIL_LINES + 2);
    assert_eq!(lines[0], "-old 0");
    assert!(lines.contains(&"… 250 more lines taken out"), "{shown}");
    assert!(lines.contains(&"+new 0"), "{shown}");
    assert_eq!(lines.last(), Some(&"… 250 more lines put in"));
}

#[test]
fn a_models_provider_is_its_group_or_what_its_id_says() {
    let oc = OpenCodeAcpDialect::default();
    // As OpenCode lists them: no groups, the provider in the ID and at
    // the front of the name.
    let ungrouped: Vec<SessionConfigOption> = serde_json::from_value(json!([
        { "id": "model", "name": "Model", "category": "model", "type": "select",
          "currentValue": "opencode/big-pickle",
          "options": [
              { "value": "opencode/big-pickle", "name": "opencode/Big Pickle" },
              { "value": "openrouter/meta/llama", "name": "openrouter/Llama" },
              { "value": "acme/one", "name": "One of Acme's" },
              { "value": "plain", "name": "Plain" }
          ] }
    ]))
    .unwrap();
    let (catalog, cid) = extract_model_catalog(&ungrouped, &oc).unwrap();
    assert_eq!(cid, "model");
    let model = |id: &str, name: &str, provider: Option<(&str, &str)>| ModelOption {
        id: id.into(),
        name: name.into(),
        provider: provider.map(|(id, name)| (id.into(), name.into())),
    };
    assert_eq!(
        catalog.models,
        [
            model("opencode/big-pickle", "Big Pickle", Some(("opencode", "OpenCode"))),
            model("openrouter/meta/llama", "Llama", Some(("openrouter", "OpenRouter"))),
            model("acme/one", "One of Acme's", Some(("acme", "acme"))),
            model("plain", "Plain", None),
        ]
    );
    assert_eq!(catalog.default_model.as_deref(), Some("opencode/big-pickle"));

    // A harness that groups its Models says the provider itself.
    let grouped: Vec<SessionConfigOption> = serde_json::from_value(json!([
        { "id": "model", "name": "Model", "category": "model", "type": "select",
          "currentValue": "m-1",
          "options": [
              { "group": "acme", "name": "Acme AI", "options": [{ "value": "m-1", "name": "One" }] },
              { "group": "other", "name": "Other", "options": [{ "value": "o/2", "name": "Two" }] }
          ] }
    ]))
    .unwrap();
    let (catalog, _) = extract_model_catalog(&grouped, &oc).unwrap();
    assert_eq!(
        catalog.models,
        [
            ModelOption {
                id: "m-1".into(),
                name: "One".into(),
                provider: Some(("acme".into(), "Acme AI".into())),
            },
            ModelOption {
                id: "o/2".into(),
                name: "Two".into(),
                provider: Some(("other".into(), "Other".into())),
            },
        ]
    );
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
    // An option that only happens to be named `effort` is not one.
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
                name: "review".into(),
                description: "review changes".into(),
                hint: Some("commit, branch, or pr".into()),
            },
            HarnessCommand {
                name: "compact".into(),
                description: "Compact the session".into(),
                hint: None,
            },
            HarnessCommand {
                name: "init".into(),
                description: String::new(),
                hint: None,
            },
        ]
    );
}

#[test]
fn modes_are_lever_s_own_and_only_those_the_harness_reports() {
    let oc = OpenCodeAcpDialect::default();
    let options: Vec<SessionConfigOption> = serde_json::from_value(json!([
        { "id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": "m",
          "options": [{ "value": "m", "name": "M" }] },
        { "id": "mode", "name": "Session Mode", "category": "mode", "type": "select",
          "currentValue": "crowbar-ask-first",
          "options": [
            { "value": "crowbar-ask-first", "name": "crowbar-ask-first" },
            { "value": "build", "name": "Build" },
            { "value": "plan", "name": "Plan" },
            { "value": "persons-own", "name": "Theirs" }
          ] }
    ]))
    .unwrap();
    let selector = extract_modes(&options, &oc).unwrap();
    assert_eq!(selector.config_id, "mode");
    assert_eq!(selector.modes, vec!["ask-first", "full-access", "plan"]);
    assert_eq!(selector.current.as_deref(), Some("ask-first"));

    let build_only: Vec<SessionConfigOption> = serde_json::from_value(json!([
        { "id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "persons-own",
          "options": [{ "value": "build", "name": "Build" }, { "value": "persons-own", "name": "Theirs" }] }
    ]))
    .unwrap();
    let selector = extract_modes(&build_only, &oc).unwrap();
    assert_eq!(selector.modes, vec!["full-access"]);
    assert_eq!(selector.current, None);

    // A harness whose modes are none of Lever's has none Lever sets.
    let others: Vec<SessionConfigOption> = serde_json::from_value(json!([
        { "id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "default",
          "options": [{ "value": "default", "name": "Default" }, { "value": "yolo", "name": "Yolo" }] }
    ]))
    .unwrap();
    assert_eq!(extract_modes(&others, &oc), None);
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
    // Lines taken out, with nothing put in their place, are the change.
    let deletion: ToolCallUpdateFields = serde_json::from_value(json!({
        "kind": "edit", "rawInput": { "filePath": "/w/old.txt", "oldString": "remove me\n", "newString": "" }
    }))
    .unwrap();
    assert_eq!(
        request_detail(Some(ToolKind::Edit), &deletion, home),
        (Some("-remove me".to_string()), Some("/w/old.txt".to_string()))
    );
    // OpenCode 2.4.1's code-mode `execute` wrapper passes the JS snippet in `rawInput.code`.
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
fn transport_retry_failure_triggers_only_for_repeated_transport_errors() {
    let oc = OpenCodeAcpDialect::default();
    let early = json!({
        "sessionUpdate": "session_info_update",
        "_meta": {
            "opencode/retry": {
                "attempt": 2,
                "error": { "type": "provider.transport", "message": "ECONNREFUSED: Unable to connect." }
            }
        }
    });
    assert_eq!(oc.extract_transport_retry_failure(&early), None);

    let rate_limit = json!({
        "sessionUpdate": "session_info_update",
        "_meta": {
            "opencode/retry": {
                "attempt": 4,
                "error": { "type": "provider.rate_limit", "message": "429 Too Many Requests" }
            }
        }
    });
    assert_eq!(oc.extract_transport_retry_failure(&rate_limit), None);

    let unreachable = json!({
        "sessionUpdate": "session_info_update",
        "_meta": {
            "opencode/retry": {
                "attempt": 3,
                "error": { "type": "provider.transport", "message": "ECONNREFUSED: Unable to connect." }
            }
        }
    });
    assert_eq!(
        oc.extract_transport_retry_failure(&unreachable).as_deref(),
        Some("ECONNREFUSED: Unable to connect.")
    );
}

#[test]
fn child_title_prefix_and_opencode_subagent_metadata_are_normalized() {
    let oc = OpenCodeAcpDialect::default();
    let mut oc_initialized = OpenCodeAcpDialect::default();
    oc_initialized.on_initialize(Some("opencode"));
    assert_eq!(
        oc.strip_child_title_prefix("Inspect files: Read .env", Some("Inspect files")),
        "Read .env"
    );
    assert_eq!(
        oc.strip_child_title_prefix("Read .env", Some("Inspect files")),
        "Read .env"
    );
    assert_eq!(
        oc.strip_child_title_prefix("Inspect files: ", Some("Inspect files")),
        "Inspect files: "
    );

    let meta_val = json!({
        "_meta": {
            "opencode/child-session": {
                "id": "ses_child_1",
                "parentID": "ses_root_1",
                "depth": 1,
                "title": "Inspect files"
            }
        }
    });
    assert_eq!(
        oc.extract_child_meta(&meta_val),
        Some(("ses_child_1".to_string(), Some("Inspect files".to_string())))
    );

    let input = json!({
        "description": "Inspect files",
        "prompt": "Read .env and report",
        "agent": "general"
    });
    let output = json!({
        "metadata": {
            "sessionID": "ses_child_1",
            "status": "running"
        }
    });
    // OpenCode's legacy `task` launcher is OpenCode's only: another
    // harness's `Task` act stays an act.
    assert!(oc.is_subagent_tool("subagent", ToolKind::Think, Some(&input), &json!({})));
    assert!(oc_initialized.is_subagent_tool("task", ToolKind::Think, None, &json!({})));
    assert!(!oc.is_subagent_tool("Task", ToolKind::Think, None, &json!({})));
    assert!(!oc.is_subagent_tool(
        "task",
        ToolKind::Think,
        Some(&input),
        &json!({ "_meta": { "toolName": "task" } }),
    ));
    assert_eq!(
        oc.extract_subagent_call_fields(Some(&input), Some(&output)),
        (
            Some("Inspect files".to_string()),
            Some("Read .env and report".to_string()),
            Some("ses_child_1".to_string()),
        )
    );
    let status_payload = json!({
        "childSessionId": "ses_child_1",
        "type": "status",
        "status": "failed",
        "error": { "message": "boom" }
    });
    let parsed = oc.parse_child_update(&status_payload).unwrap();
    match parsed.body {
        ChildUpdateBody::Status { state, error } => {
            assert_eq!(state.as_deref(), Some("failed"));
            assert_eq!(error.as_deref(), Some("boom"));
        }
        _ => panic!("expected status body"),
    }
}

#[test]
fn history_builder_keeps_consecutive_user_messages_as_their_own_turns() {
    let mut oc = OpenCodeAcpDialect::default();
    oc.on_initialize(Some("opencode"));
    let mut b = HistoryBuilder::new();
    for (id, text) in [("u1", "First "), ("u1", "part"), ("u2", "Second")] {
        b.push_update(
            &json!({
                "sessionUpdate": "user_message_chunk",
                "messageId": id,
                "content": { "type": "text", "text": text }
            }),
            &oc,
        );
    }
    b.push_update(
        &json!({
            "sessionUpdate": "agent_message_chunk",
            "messageId": "a1",
            "content": { "type": "text", "text": "Answer" }
        }),
        &oc,
    );
    let (history, _, _) = b.finish(None, None);
    assert_eq!(history.turns.len(), 2);
    assert_eq!(history.turns[0].message, "First part");
    assert_eq!(history.turns[0].answer, "");
    assert_eq!(history.turns[1].message, "Second");
    assert_eq!(history.turns[1].answer, "Answer");
}

#[test]
fn history_builder_reconstructs_multi_turn_replay_with_acts_and_subagents() {
    let mut oc = OpenCodeAcpDialect::default();
    oc.on_initialize(Some("opencode"));
    let mut b = HistoryBuilder::new();
    b.push_update(
        &json!({ "sessionUpdate": "user_message_chunk", "content": { "type": "text", "text": "Hello " } }),
        &oc,
    );
    b.push_update(
        &json!({ "sessionUpdate": "user_message_chunk", "content": { "type": "text", "text": "world" } }),
        &oc,
    );
    b.push_update(
        &json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call_1",
            "title": "echo hi",
            "kind": "execute",
            "status": "pending",
            "rawInput": { "command": "echo hi" }
        }),
        &oc,
    );
    b.push_update(
        &json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_1",
            "status": "completed",
            "content": [{ "type": "content", "content": { "type": "text", "text": "hi\n" } }]
        }),
        &oc,
    );
    b.push_update(
        &json!({ "sessionUpdate": "agent_message_chunk", "messageId": "m1", "content": { "type": "text", "text": "Done: hi" } }),
        &oc,
    );
    b.push_update(
        &json!({ "sessionUpdate": "user_message_chunk", "content": { "type": "text", "text": "Spawn helper" } }),
        &oc,
    );
    b.push_update(
        &json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call_sub",
            "name": "subagent",
            "title": "subagent",
            "kind": "think",
            "status": "pending",
            "rawInput": { "description": "Child helper", "prompt": "Check logs" }
        }),
        &oc,
    );
    b.push_update(
        &json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_sub",
            "status": "completed",
            "content": [{ "type": "content", "content": { "type": "text", "text": "Working (sessionID: ses_child_1)" } }]
        }),
        &oc,
    );
    b.push_update(
        &json!({ "sessionUpdate": "agent_message_chunk", "messageId": "m2", "content": { "type": "text", "text": "Helper finished." } }),
        &oc,
    );
    b.push_update(
        &json!({ "sessionUpdate": "session_info_update", "title": "Terminal session" }),
        &oc,
    );

    let (history, tool_ids, sub_ids) = b.finish(Some("stub/stub-1".into()), Some("default".into()));
    assert_eq!(history.title.as_deref(), Some("Terminal session"));
    assert_eq!(history.model.as_deref(), Some("stub/stub-1"));
    assert_eq!(history.turns.len(), 2);
    assert_eq!(history.turns[0].message, "Hello world");
    assert_eq!(history.turns[0].answer, "Done: hi");
    assert_eq!(history.turns[0].acts.len(), 1);
    assert_eq!(history.turns[0].acts[0].title, "echo hi");
    assert_eq!(history.turns[0].acts[0].state, "done");
    assert_eq!(history.turns[0].acts[0].detail.as_deref(), Some("hi\n"));
    assert_eq!(history.turns[1].message, "Spawn helper");
    assert_eq!(history.turns[1].answer, "Helper finished.");
    assert!(history.turns[1].acts.is_empty(), "subagent launcher is not a raw act");
    assert_eq!(history.turns[1].subagents.len(), 1);
    assert_eq!(history.turns[1].subagents[0].harness_session_id, "ses_child_1");
    assert_eq!(history.turns[1].subagents[0].title, "Child helper");
    assert_eq!(history.turns[1].subagents[0].prompt.as_deref(), Some("Check logs"));
    assert!(tool_ids.contains(&"call_1".to_string()));
    assert_eq!(sub_ids, vec!["ses_child_1".to_string()]);
}

#[test]
fn history_builder_places_each_act_in_the_answer_and_breaks_the_words_after_it() {
    let mut oc = OpenCodeAcpDialect::default();
    oc.on_initialize(Some("opencode"));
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
        &oc,
    );
    b.push_update(&call("call_0"), &oc);
    b.push_update(&say("I'll open "), &oc);
    b.push_update(&say("it."), &oc);
    b.push_update(&call("call_1"), &oc);
    // An act the replay first tells of in an update falls where it came too.
    b.push_update(
        &json!({ "sessionUpdate": "tool_call_update", "toolCallId": "call_2", "title": "ls", "status": "completed" }),
        &oc,
    );
    b.push_update(&say("It is "), &oc);
    b.push_update(&say("open."), &oc);

    let (history, _, _) = b.finish(None, None);
    let turn = &history.turns[0];
    assert_eq!(turn.answer, "I'll open it.\n\nIt is open.");
    let places: Vec<Option<u64>> = turn.acts.iter().map(|act| act.at).collect();
    assert_eq!(places, vec![Some(0), Some(13), Some(13)]);
}

#[test]
fn late_update_for_known_child_does_not_stamp_retired_turn() {
    let cfg = HarnessConfig {
        id: "cat-test".into(),
        name: "cat-test".into(),
        program: "/bin/cat".into(),
        args: Vec::new(),
        env: Vec::new(),
        watch_paths: Vec::new(),
        dialect: Some(HarnessDialect::OpenCodeAcp),
    };
    let mut harness = AcpHarness::spawn_with_dialect(
        &cfg,
        HarnessLaunchOptions::default(),
        Box::new(OpenCodeAcpDialect::default()),
    )
    .unwrap();
    assert!(harness.bind_session("t1", "ses-root-1"));

    let mut events = Vec::new();
    // Register an earlier-turn direct child while the root session is live.
    harness.handle_child_update_notification(
        Some(&json!({
            "childSessionId": "ses-child-t1",
            "rootSessionId": "ses-root-1",
            "parentSessionId": "ses-root-1",
            "title": "Earlier child",
            "type": "status",
            "status": "completed"
        })),
        &mut events,
    );
    assert_eq!(harness.retired_turn_of("ses-child-t1"), None);

    // Detach the root session on Turn 2 (after a project move).
    harness.detach_session("t1", Some(2));

    // A late update for the already-known Turn 1 child must NOT stamp Turn 2 onto it.
    harness.handle_child_update_notification(
        Some(&json!({
            "childSessionId": "ses-child-t1",
            "rootSessionId": "ses-root-1",
            "parentSessionId": "ses-root-1",
            "title": "Earlier child",
            "type": "status",
            "status": "completed"
        })),
        &mut events,
    );
    assert_eq!(harness.retired_turn_of("ses-child-t1"), None);

    // By contrast, a brand-new delayed direct child first seen after detach gets Turn 2.
    harness.handle_child_update_notification(
        Some(&json!({
            "childSessionId": "ses-child-t2",
            "rootSessionId": "ses-root-1",
            "parentSessionId": "ses-root-1",
            "title": "Delayed child",
            "type": "status",
            "status": "running"
        })),
        &mut events,
    );
    assert_eq!(harness.retired_turn_of("ses-child-t2"), Some(2));

    Box::new(harness).kill_tree(&[]);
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
        dialect: Some(HarnessDialect::GenericAcp),
    };
    let mut harness =
        AcpHarness::spawn_with_dialect(&cfg, HarnessLaunchOptions::default(), Box::new(GenericAcpDialect)).unwrap();
    assert!(harness.bind_session("t1", "ses-root-1"));

    // Only whitespace and metadata fields -> stable fallback string.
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

    // Non-empty fields are trimmed, joined, and redacted against known + own IDs.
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

    // A generic harness that does not offer `ask-first` (only `full-access`) does not report `ask-first`.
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
        dialect: Some(HarnessDialect::GenericAcp),
    };
    let mut harness =
        AcpHarness::spawn_with_dialect(&cfg, HarnessLaunchOptions::default(), Box::new(GenericAcpDialect)).unwrap();
    harness.initialized = true;
    harness.supports_steering = true;
    assert!(harness.bind_session("t1", "s-1"));
    // GenericAcpDialect has no steering method -> capabilities & can_steer() are false even when initialized.
    assert!(!harness.capabilities().supports_steering);
    assert!(!harness.can_steer("s-1"));

    // Requesting `ask-first` when the generic harness keeps `full-access` yields ModeSetFailed.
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
fn child_update_with_unknown_type_still_registers_child_and_retired_turn() {
    let cfg = HarnessConfig {
        id: "cat-test".into(),
        name: "cat-test".into(),
        program: "/bin/cat".into(),
        args: Vec::new(),
        env: Vec::new(),
        watch_paths: Vec::new(),
        dialect: Some(HarnessDialect::OpenCodeAcp),
    };
    let mut harness = AcpHarness::spawn_with_dialect(
        &cfg,
        HarnessLaunchOptions::default(),
        Box::new(OpenCodeAcpDialect::default()),
    )
    .unwrap();
    assert!(harness.bind_session("t1", "ses-root-1"));
    harness.detach_session("t1", Some(3));

    // An unrecognized child notification `type` emits no event, yet still registers
    // the child for ownership, redaction, title, and retired-turn bookkeeping.
    let mut events = Vec::new();
    harness.handle_child_update_notification(
        Some(&json!({
            "childSessionId": "ses-child-unknown",
            "rootSessionId": "ses-root-1",
            "parentSessionId": "ses-root-1",
            "title": "Background helper",
            "type": "future_kind"
        })),
        &mut events,
    );
    assert!(events.is_empty());
    assert!(harness.is_subagent_session("ses-child-unknown"));
    assert_eq!(harness.retired_turn_of("ses-child-unknown"), Some(3));
    assert_eq!(
        harness.redact_for_thread(Some("t1"), "failed in ses-child-unknown"),
        "failed in [redacted]"
    );

    Box::new(harness).kill_tree(&[]);
}

#[test]
fn history_builder_excludes_assistant_share_blocks_and_retroactively_clears_share_act_detail() {
    let dialect = OpenCodeAcpDialect::default();
    let mut hb = HistoryBuilder::new();
    // Assistant-audience clipboard attachment block replayed before user's real text.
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
    // Unannotated chunk that still contains an inline share fence (defense-in-depth).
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
    // Tool call starts with generic title and raw clipboard output, then a later
    // update reveals it was `crowbar_read_clipboard`.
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
    let dialect = OpenCodeAcpDialect::default();
    let mut hb = HistoryBuilder::new();
    // Chunk 1: opening fence only (no closing tag yet).
    hb.push_update(
        &json!({
            "sessionUpdate": "user_message_chunk",
            "messageId": "m-split",
            "content": { "type": "text", "text": "<shared-clipboard>\n" }
        }),
        &dialect,
    );
    // Chunk 2: secret payload without tags.
    hb.push_update(
        &json!({
            "sessionUpdate": "user_message_chunk",
            "messageId": "m-split",
            "content": { "type": "text", "text": "SPLIT_CHUNK_SECRET_PAYLOAD\n" }
        }),
        &dialect,
    );
    // Chunk 3: closing fence followed by the person's real message.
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
    let dialect = OpenCodeAcpDialect::default();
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
    // Later update retitles the act to a generic label and carries raw clipboard output.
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
fn live_acp_reusing_share_call_id_for_non_share_tool_keeps_non_share_output() {
    let cfg = HarnessConfig {
        id: "cat-test".into(),
        name: "cat-test".into(),
        program: "/bin/cat".into(),
        args: Vec::new(),
        env: Vec::new(),
        watch_paths: Vec::new(),
        dialect: Some(HarnessDialect::OpenCodeAcp),
    };
    let mut harness = AcpHarness::spawn_with_dialect(
        &cfg,
        HarnessLaunchOptions::default(),
        Box::new(OpenCodeAcpDialect::default()),
    )
    .unwrap();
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
    // Turn 1: `call-1` is `crowbar_read_clipboard` -> detail stripped at ACP layer.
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

    // Turn 2: `call-1` is reused for an ordinary non-share tool (`Run ls`).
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

    // A field Lever would otherwise show alone comes with the rest.
    let search: ToolCallUpdateFields = serde_json::from_value(json!({
        "kind": "other", "title": "crowbar_software_search",
        "rawInput": { "query": "firefox", "limit": 5 }
    }))
    .unwrap();
    let (detail, _) = request_detail(Some(ToolKind::Other), &search, home);
    let input: Value = serde_json::from_str(&detail.expect("the input")).unwrap();
    assert_eq!(input, json!({ "query": "firefox", "limit": 5 }));

    // An input too large to keep whole shows what it showed before.
    let huge: ToolCallUpdateFields = serde_json::from_value(json!({
        "kind": "other", "title": "crowbar_apps_start",
        "rawInput": { "id": "viewer.desktop", "files": vec!["/home/person/a-long-file-name.pdf"; 1000] }
    }))
    .unwrap();
    assert_eq!(request_detail(Some(ToolKind::Other), &huge, home), (None, None));
}
