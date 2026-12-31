use super::*;
use crate::acp::testing::{HistoryBuilder, extract_model_catalog, extract_modes, handle_message};
use crate::acp::{AcpDialect, AcpHarness, ChildUpdateBody, GenericAcpDialect};
use crate::discovery::{Classified, DiscoveryRunner, KnownSessions, Listing, SessionDiscoverer};
use crate::harness::{
    ExternalSession, Harness, HarnessConfig, HarnessEvent, HarnessLaunchOptions, ModelOption, ViewedImage,
};
use crate::mcp::McpServerSpec;
use crate::sys;
use agent_client_protocol_schema::v1::{SessionConfigOption, ToolKind};
use crowbar_fs::dir_watcher::Target;
use crowbar_protocol::lever::{FailureCause, HarnessKind};
use proptest::prelude::*;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[test]
fn background_compaction_changes_only_the_requested_setting() {
    let existing = r#"{"compaction":{"background":false,"auto":false,"reserved":4096,},"model":"custom/m",}"#;
    for enabled in [None, Some(true), Some(false)] {
        let config: Value =
            serde_json::from_str(&opencode_config_content_with_mcp(Some(existing), &[], None, enabled)).unwrap();
        assert_eq!(
            config["compaction"],
            json!({"background":enabled.unwrap_or(false),"auto":false,"reserved":4096})
        );
        assert_eq!(config["model"], "custom/m");
    }
    let default: Value = serde_json::from_str(&opencode_config_content(None, &[])).unwrap();
    assert!(default.get("compaction").is_none());
}

#[test]
fn settings_with_comments_and_trailing_commas_are_read() {
    let text = r#"{
            // the person's own
            "permission": { "bash": { "rm *": "deny", }, /* and edits */ "edit": "ask", },
            "url": "https://example.org/a//b",
            "quote": "a \" // not a comment",
        }"#;
    assert_eq!(
        parse_jsonc(text),
        Some(json!({
            "permission": { "bash": { "rm *": "deny" }, "edit": "ask" },
            "url": "https://example.org/a//b",
            "quote": "a \" // not a comment",
        }))
    );
    let commented = "{ \"permission\": { \"bash\": {\n  \"rm *\": \"deny\", // keep\n  // \"ls\": \"allow\"\n} } }";
    assert_eq!(
        parse_jsonc(commented),
        Some(json!({ "permission": { "bash": { "rm *": "deny" } } }))
    );
    assert_eq!(parse_jsonc("{\"a\": [1, /* two */],}"), Some(json!({ "a": [1] })));
    assert_eq!(parse_jsonc("[1, 2]"), None);
    assert_eq!(parse_jsonc("not json"), None);
}

#[test]
fn ask_first_asks_before_all_and_keeps_the_persons_own_rules_after_it() {
    let with_builtin_rules = |mut rules: Value| {
        rules["crowbar_act_on_tree"] = rules["crowbar_click"].clone();
        rules["crowbar_request_secret"] = rules["crowbar_desktop_context"].clone();
        rules["crowbar_generate_image"] = rules["crowbar_make_project"].clone();
        rules["crowbar_integrate_task"] = rules["crowbar_cancel_task"].clone();
        rules["crowbar_task_workspace"] = rules["crowbar_cancel_task"].clone();
        for tool in [
            "crowbar_request_thread",
            "crowbar_work_limits",
            "crowbar_find_notes",
            "crowbar_read_personal_skill",
            "crowbar_keep_note",
            "crowbar_project_goal",
            "crowbar_start_recording",
            "crowbar_stop_recording",
            "crowbar_task_message",
            "crowbar_task_messages",
            "crowbar_remove_task_copies",
        ] {
            rules[tool] = rules["crowbar_desktop_context"].clone();
        }
        rules
    };
    assert_eq!(
        ask_first_permission(&[]),
        with_builtin_rules(json!({
            "bash": { "*": "ask" },
            "edit": { "*": "ask" },
            "crowbar_*": { "*": "ask" },
            "crowbar_make_project": { "*": "ask" },
            "crowbar_set_wait": { "*": "ask" },
            "crowbar_launch_thread": { "*": "ask" },
            "crowbar_update_project": { "*": "ask" },
            "crowbar_run_project_script": { "*": "ask" },
            "crowbar_delegate": { "*": "allow" },
            "crowbar_cancel_task": { "*": "ask" },
            "crowbar_send_thread": { "*": "ask" },
            "crowbar_stop_thread": { "*": "ask" },
            "crowbar_desktop_context": { "*": "allow" },
            "crowbar_read_clipboard": { "*": "allow" },
            "crowbar_read_selection": { "*": "allow" },
            "crowbar_capture_window": { "*": "allow" },
            "crowbar_capture_display": { "*": "allow" },
            "crowbar_capture": { "*": "allow" },
            "crowbar_click": { "*": "allow" },
            "crowbar_double_click": { "*": "allow" },
            "crowbar_drag": { "*": "allow" },
            "crowbar_scroll": { "*": "allow" },
            "crowbar_type": { "*": "allow" },
            "crowbar_key": { "*": "allow" },
            "crowbar_wait": { "*": "allow" },
            "crowbar_zoom": { "*": "allow" },
            "crowbar_read_terminal": { "*": "allow" },
            "crowbar_read_tree": { "*": "allow" },
            "crowbar_list_waits": { "*": "allow" },
            "crowbar_end_wait": { "*": "allow" },
            "crowbar_run_as_root": { "*": "allow" },
            "crowbar_run_as_root_in_order": { "*": "allow" },
            "crowbar_read_thread": { "*": "allow" },
            "crowbar_delegate_targets": { "*": "allow" },
            "crowbar_task_result": { "*": "allow" },
            "crowbar_wait_thread": { "*": "allow" },
            "crowbar_list_harnesses": { "*": "allow" },
            "crowbar_list_projects": { "*": "allow" },
            "crowbar_list_threads": { "*": "allow" }
        }))
    );

    let theirs = json!({
        "permission": {
            "bash": { "*": "allow", "git status": "allow", "rm *": "deny" },
            "edit": { "secret/**": "deny" },
            "webfetch": "deny",
            "crowbar_capture_display": "deny"
        }
    });
    let permission = ask_first_permission(&[theirs]);
    assert_eq!(
        permission,
        with_builtin_rules(json!({
            "bash": { "*": "ask", "git status": "allow", "rm *": "deny" },
            "edit": { "*": "ask", "secret/**": "deny" },
            "crowbar_*": { "*": "ask" },
            "crowbar_make_project": { "*": "ask" },
            "crowbar_set_wait": { "*": "ask" },
            "crowbar_launch_thread": { "*": "ask" },
            "crowbar_update_project": { "*": "ask" },
            "crowbar_run_project_script": { "*": "ask" },
            "crowbar_delegate": { "*": "allow" },
            "crowbar_cancel_task": { "*": "ask" },
            "crowbar_send_thread": { "*": "ask" },
            "crowbar_stop_thread": { "*": "ask" },
            "crowbar_desktop_context": { "*": "allow" },
            "crowbar_read_clipboard": { "*": "allow" },
            "crowbar_read_selection": { "*": "allow" },
            "crowbar_capture_window": { "*": "allow" },
            "crowbar_capture_display": { "*": "deny" },
            "crowbar_capture": { "*": "allow" },
            "crowbar_click": { "*": "allow" },
            "crowbar_double_click": { "*": "allow" },
            "crowbar_drag": { "*": "allow" },
            "crowbar_scroll": { "*": "allow" },
            "crowbar_type": { "*": "allow" },
            "crowbar_key": { "*": "allow" },
            "crowbar_wait": { "*": "allow" },
            "crowbar_zoom": { "*": "allow" },
            "crowbar_read_terminal": { "*": "allow" },
            "crowbar_read_tree": { "*": "allow" },
            "crowbar_list_waits": { "*": "allow" },
            "crowbar_end_wait": { "*": "allow" },
            "crowbar_run_as_root": { "*": "allow" },
            "crowbar_run_as_root_in_order": { "*": "allow" },
            "crowbar_read_thread": { "*": "allow" },
            "crowbar_delegate_targets": { "*": "allow" },
            "crowbar_task_result": { "*": "allow" },
            "crowbar_wait_thread": { "*": "allow" },
            "crowbar_list_harnesses": { "*": "allow" },
            "crowbar_list_projects": { "*": "allow" },
            "crowbar_list_threads": { "*": "allow" }
        }))
    );
    let bash: Vec<&String> = permission["bash"].as_object().unwrap().keys().collect();
    assert_eq!(bash, ["*", "git status", "rm *"]);
    let top_keys: Vec<&String> = permission.as_object().unwrap().keys().collect();
    let star_pos = top_keys.iter().position(|k| k.as_str() == "crowbar_*").unwrap();
    let make_pos = top_keys
        .iter()
        .position(|k| k.as_str() == "crowbar_make_project")
        .unwrap();
    let ctx_pos = top_keys
        .iter()
        .position(|k| k.as_str() == "crowbar_desktop_context")
        .unwrap();
    let clip_pos = top_keys
        .iter()
        .position(|k| k.as_str() == "crowbar_read_clipboard")
        .unwrap();
    let sel_pos = top_keys
        .iter()
        .position(|k| k.as_str() == "crowbar_read_selection")
        .unwrap();
    let cap_win_pos = top_keys
        .iter()
        .position(|k| k.as_str() == "crowbar_capture_window")
        .unwrap();
    let cap_disp_pos = top_keys
        .iter()
        .position(|k| k.as_str() == "crowbar_capture_display")
        .unwrap();
    assert!(
        make_pos > star_pos
            && ctx_pos > star_pos
            && clip_pos > star_pos
            && sel_pos > star_pos
            && cap_win_pos > star_pos
            && cap_disp_pos > star_pos
    );

    assert_eq!(
        ask_first_permission(&[json!({ "permission": { "crowbar_act_on_tree": "deny" } })])["crowbar_act_on_tree"],
        json!({ "*": "deny" })
    );
    let deny_all = json!({ "permission": { "bash": { "git *": "allow", "*": "deny" }, "edit": "deny" } });
    let permission = ask_first_permission(&[deny_all]);
    let bash: Vec<(&String, &Value)> = permission["bash"].as_object().unwrap().iter().collect();
    assert_eq!(
        bash,
        [
            (&"git *".to_string(), &json!("allow")),
            (&"*".to_string(), &json!("deny"))
        ]
    );
    assert_eq!(permission["edit"], json!({ "*": "deny" }));

    let every = json!({ "permission": { "*": "deny", "read": "allow", "bash": { "git status": "allow" } } });
    assert_eq!(
        ask_first_permission(&[every]),
        with_builtin_rules(json!({
            "bash": { "*": "deny", "git status": "allow" },
            "edit": { "*": "deny" },
            "crowbar_*": { "*": "deny" },
            "crowbar_make_project": { "*": "deny" },
            "crowbar_set_wait": { "*": "deny" },
            "crowbar_launch_thread": { "*": "deny" },
            "crowbar_update_project": { "*": "deny" },
            "crowbar_run_project_script": { "*": "deny" },
            "crowbar_delegate": { "*": "deny" },
            "crowbar_cancel_task": { "*": "deny" },
            "crowbar_send_thread": { "*": "deny" },
            "crowbar_stop_thread": { "*": "deny" },
            "crowbar_desktop_context": { "*": "deny" },
            "crowbar_read_clipboard": { "*": "deny" },
            "crowbar_read_selection": { "*": "deny" },
            "crowbar_capture_window": { "*": "deny" },
            "crowbar_capture_display": { "*": "deny" },
            "crowbar_capture": { "*": "deny" },
            "crowbar_click": { "*": "deny" },
            "crowbar_double_click": { "*": "deny" },
            "crowbar_drag": { "*": "deny" },
            "crowbar_scroll": { "*": "deny" },
            "crowbar_type": { "*": "deny" },
            "crowbar_key": { "*": "deny" },
            "crowbar_wait": { "*": "deny" },
            "crowbar_zoom": { "*": "deny" },
            "crowbar_read_terminal": { "*": "deny" },
            "crowbar_read_tree": { "*": "deny" },
            "crowbar_list_waits": { "*": "deny" },
            "crowbar_end_wait": { "*": "deny" },
            "crowbar_run_as_root": { "*": "deny" },
            "crowbar_run_as_root_in_order": { "*": "deny" },
            "crowbar_read_thread": { "*": "deny" },
            "crowbar_delegate_targets": { "*": "deny" },
            "crowbar_task_result": { "*": "deny" },
            "crowbar_wait_thread": { "*": "deny" },
            "crowbar_list_harnesses": { "*": "deny" },
            "crowbar_list_projects": { "*": "deny" },
            "crowbar_list_threads": { "*": "deny" }
        }))
    );
    let listed = json!({ "permissions": [
            { "action": "shell", "resource": "rm *", "effect": "deny" },
            { "action": "edit", "resource": "secret/**", "effect": "deny" },
            { "action": "read", "resource": "*", "effect": "deny" }
        ] });
    assert_eq!(
        ask_first_permission(&[listed]),
        with_builtin_rules(json!({
            "bash": { "*": "ask", "rm *": "deny" },
            "edit": { "*": "ask", "secret/**": "deny" },
            "crowbar_*": { "*": "ask" },
            "crowbar_make_project": { "*": "ask" },
            "crowbar_set_wait": { "*": "ask" },
            "crowbar_launch_thread": { "*": "ask" },
            "crowbar_update_project": { "*": "ask" },
            "crowbar_run_project_script": { "*": "ask" },
            "crowbar_delegate": { "*": "allow" },
            "crowbar_cancel_task": { "*": "ask" },
            "crowbar_send_thread": { "*": "ask" },
            "crowbar_stop_thread": { "*": "ask" },
            "crowbar_desktop_context": { "*": "allow" },
            "crowbar_read_clipboard": { "*": "allow" },
            "crowbar_read_selection": { "*": "allow" },
            "crowbar_capture_window": { "*": "allow" },
            "crowbar_capture_display": { "*": "allow" },
            "crowbar_capture": { "*": "allow" },
            "crowbar_click": { "*": "allow" },
            "crowbar_double_click": { "*": "allow" },
            "crowbar_drag": { "*": "allow" },
            "crowbar_scroll": { "*": "allow" },
            "crowbar_type": { "*": "allow" },
            "crowbar_key": { "*": "allow" },
            "crowbar_wait": { "*": "allow" },
            "crowbar_zoom": { "*": "allow" },
            "crowbar_read_terminal": { "*": "allow" },
            "crowbar_read_tree": { "*": "allow" },
            "crowbar_list_waits": { "*": "allow" },
            "crowbar_end_wait": { "*": "allow" },
            "crowbar_run_as_root": { "*": "allow" },
            "crowbar_run_as_root_in_order": { "*": "allow" },
            "crowbar_read_thread": { "*": "allow" },
            "crowbar_delegate_targets": { "*": "allow" },
            "crowbar_task_result": { "*": "allow" },
            "crowbar_wait_thread": { "*": "allow" },
            "crowbar_list_harnesses": { "*": "allow" },
            "crowbar_list_projects": { "*": "allow" },
            "crowbar_list_threads": { "*": "allow" }
        }))
    );

    let denied =
        ask_first_permission(&[json!({"permission":{"crowbar_send_thread":"deny","crowbar_stop_thread":"deny"}})]);
    assert_eq!(denied["crowbar_send_thread"], json!({"*":"deny"}));
    assert_eq!(denied["crowbar_stop_thread"], json!({"*":"deny"}));

    let deny_make = json!({ "permission": { "crowbar_make_project": "deny" } });
    let perm_deny_make = ask_first_permission(&[deny_make]);
    assert_eq!(perm_deny_make["crowbar_*"], json!({ "*": "ask" }));
    assert_eq!(perm_deny_make["crowbar_make_project"], json!({ "*": "deny" }));
    assert_eq!(perm_deny_make["crowbar_desktop_context"], json!({ "*": "allow" }));
    assert_eq!(perm_deny_make["crowbar_read_clipboard"], json!({ "*": "allow" }));
    assert_eq!(perm_deny_make["crowbar_read_selection"], json!({ "*": "allow" }));

    let ask_ctx = json!({ "permission": { "crowbar_desktop_context": "ask" } });
    assert_eq!(
        ask_first_permission(&[ask_ctx])["crowbar_desktop_context"],
        json!({ "*": "ask" })
    );
    let deny_ctx = json!({ "permission": { "crowbar_desktop_context": "deny" } });
    assert_eq!(
        ask_first_permission(&[deny_ctx])["crowbar_desktop_context"],
        json!({ "*": "deny" })
    );
    let ask_clip = json!({ "permission": { "crowbar_read_clipboard": "ask" } });
    assert_eq!(
        ask_first_permission(&[ask_clip])["crowbar_read_clipboard"],
        json!({ "*": "ask" })
    );
    let deny_sel = json!({ "permission": { "crowbar_read_selection": "deny" } });
    assert_eq!(
        ask_first_permission(&[deny_sel])["crowbar_read_selection"],
        json!({ "*": "deny" })
    );
    let deny_all_crowbar = json!({ "permission": { "crowbar_*": "deny" } });
    let perm_deny_all = ask_first_permission(&[deny_all_crowbar]);
    assert_eq!(perm_deny_all["crowbar_desktop_context"], json!({ "*": "deny" }));
    assert_eq!(perm_deny_all["crowbar_read_clipboard"], json!({ "*": "deny" }));
    assert_eq!(perm_deny_all["crowbar_read_selection"], json!({ "*": "deny" }));

    let existing_agent_override = json!({
        "agent": {
            ASK_FIRST_AGENT: {
                "permission": {
                    "crowbar_desktop_context": "deny",
                    "bash": { "git status": "allow" }
                }
            }
        }
    })
    .to_string();
    let cfg_with_override: Value =
        serde_json::from_str(&opencode_config_content(Some(&existing_agent_override), &[])).unwrap();
    assert_eq!(
        cfg_with_override["agent"][ASK_FIRST_AGENT]["permission"]["crowbar_desktop_context"],
        json!({ "*": "deny" })
    );
    assert_eq!(
        cfg_with_override["agent"][ASK_FIRST_AGENT]["permission"]["bash"],
        json!({ "*": "ask", "git status": "allow" })
    );
    assert_eq!(
        cfg_with_override["agent"][ASK_FIRST_GENERAL_SUBAGENT]["permission"]["bash"],
        json!({ "*": "ask" })
    );
    assert_eq!(
        cfg_with_override["agent"][ASK_FIRST_GENERAL_SUBAGENT]["permission"]["crowbar_desktop_context"],
        json!({ "*": "allow" })
    );
    assert_eq!(
        cfg_with_override["agent"][ASK_FIRST_EXPLORE_SUBAGENT]["permission"]["bash"],
        json!({ "*": "ask" })
    );
    let first_pass = opencode_config_content(None, &[]);
    let second_pass = opencode_config_content(Some(&first_pass), &[]);
    let second_cfg: Value = serde_json::from_str(&second_pass).unwrap();
    assert_eq!(
        second_cfg["agent"][ASK_FIRST_AGENT]["permission"]["crowbar_desktop_context"],
        json!({ "*": "allow" })
    );
    assert_eq!(
        second_cfg["agent"][ASK_FIRST_AGENT]["permission"]["crowbar_make_project"],
        json!({ "*": "ask" })
    );

    let deny_pattern = json!({ "permissions": [
            { "action": "crowbar_make_*", "resource": "*", "effect": "deny" }
        ] });
    assert_eq!(
        ask_first_permission(&[deny_pattern])["crowbar_make_project"],
        json!({ "*": "deny" })
    );

    let patterned = json!({
        "permission": { "sh*": { "rm *": "deny" } },
        "permissions": [{ "action": "ed?t", "resource": "secret/**", "effect": "deny" }]
    });
    assert_eq!(
        ask_first_permission(&[patterned]),
        with_builtin_rules(json!({
            "bash": { "*": "ask", "rm *": "deny" },
            "edit": { "*": "ask", "secret/**": "deny" },
            "crowbar_*": { "*": "ask" },
            "crowbar_make_project": { "*": "ask" },
            "crowbar_set_wait": { "*": "ask" },
            "crowbar_launch_thread": { "*": "ask" },
            "crowbar_update_project": { "*": "ask" },
            "crowbar_run_project_script": { "*": "ask" },
            "crowbar_delegate": { "*": "allow" },
            "crowbar_cancel_task": { "*": "ask" },
            "crowbar_send_thread": { "*": "ask" },
            "crowbar_stop_thread": { "*": "ask" },
            "crowbar_desktop_context": { "*": "allow" },
            "crowbar_read_clipboard": { "*": "allow" },
            "crowbar_read_selection": { "*": "allow" },
            "crowbar_capture_window": { "*": "allow" },
            "crowbar_capture_display": { "*": "allow" },
            "crowbar_capture": { "*": "allow" },
            "crowbar_click": { "*": "allow" },
            "crowbar_double_click": { "*": "allow" },
            "crowbar_drag": { "*": "allow" },
            "crowbar_scroll": { "*": "allow" },
            "crowbar_type": { "*": "allow" },
            "crowbar_key": { "*": "allow" },
            "crowbar_wait": { "*": "allow" },
            "crowbar_zoom": { "*": "allow" },
            "crowbar_read_terminal": { "*": "allow" },
            "crowbar_read_tree": { "*": "allow" },
            "crowbar_list_waits": { "*": "allow" },
            "crowbar_end_wait": { "*": "allow" },
            "crowbar_run_as_root": { "*": "allow" },
            "crowbar_run_as_root_in_order": { "*": "allow" },
            "crowbar_read_thread": { "*": "allow" },
            "crowbar_delegate_targets": { "*": "allow" },
            "crowbar_task_result": { "*": "allow" },
            "crowbar_wait_thread": { "*": "allow" },
            "crowbar_list_harnesses": { "*": "allow" },
            "crowbar_list_projects": { "*": "allow" },
            "crowbar_list_threads": { "*": "allow" }
        }))
    );
    let older = json!({
        "permission": { "ba*": { "ls": "allow" }, "write": { "secret/**": "deny" }, "bash": { "rm *": "deny" } }
    });
    assert_eq!(
        ask_first_permission(&[older]),
        with_builtin_rules(json!({
            "bash": { "*": "ask", "rm *": "deny" },
            "edit": { "*": "ask", "secret/**": "deny" },
            "crowbar_*": { "*": "ask" },
            "crowbar_make_project": { "*": "ask" },
            "crowbar_set_wait": { "*": "ask" },
            "crowbar_launch_thread": { "*": "ask" },
            "crowbar_update_project": { "*": "ask" },
            "crowbar_run_project_script": { "*": "ask" },
            "crowbar_delegate": { "*": "allow" },
            "crowbar_cancel_task": { "*": "ask" },
            "crowbar_send_thread": { "*": "ask" },
            "crowbar_stop_thread": { "*": "ask" },
            "crowbar_desktop_context": { "*": "allow" },
            "crowbar_read_clipboard": { "*": "allow" },
            "crowbar_read_selection": { "*": "allow" },
            "crowbar_capture_window": { "*": "allow" },
            "crowbar_capture_display": { "*": "allow" },
            "crowbar_capture": { "*": "allow" },
            "crowbar_click": { "*": "allow" },
            "crowbar_double_click": { "*": "allow" },
            "crowbar_drag": { "*": "allow" },
            "crowbar_scroll": { "*": "allow" },
            "crowbar_type": { "*": "allow" },
            "crowbar_key": { "*": "allow" },
            "crowbar_wait": { "*": "allow" },
            "crowbar_zoom": { "*": "allow" },
            "crowbar_read_terminal": { "*": "allow" },
            "crowbar_read_tree": { "*": "allow" },
            "crowbar_list_waits": { "*": "allow" },
            "crowbar_end_wait": { "*": "allow" },
            "crowbar_run_as_root": { "*": "allow" },
            "crowbar_run_as_root_in_order": { "*": "allow" },
            "crowbar_read_thread": { "*": "allow" },
            "crowbar_delegate_targets": { "*": "allow" },
            "crowbar_task_result": { "*": "allow" },
            "crowbar_wait_thread": { "*": "allow" },
            "crowbar_list_harnesses": { "*": "allow" },
            "crowbar_list_projects": { "*": "allow" },
            "crowbar_list_threads": { "*": "allow" }
        }))
    );
    assert!(matches_wildcard("shell", "*"));
    assert!(matches_wildcard("shell", "s*l"));
    assert!(!matches_wildcard("shell", "sh"));
    assert!(!matches_wildcard("bash", "edit"));

    let first = json!({ "permission": { "bash": { "rm *": "deny", "ls": "allow" } } });
    let second = json!({ "permission": { "shell": { "rm *": "ask" } } });
    assert_eq!(
        ask_first_permission(&[first, second])["bash"],
        json!({ "*": "ask", "ls": "allow", "rm *": "ask" })
    );
    let order: Vec<String> = ask_first_permission(&[
        json!({ "permission": { "bash": { "rm *": "deny", "ls": "allow" } } }),
        json!({ "permission": { "bash": { "rm *": "deny" } } }),
    ])["bash"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    assert_eq!(order, ["*", "ls", "rm *"]);
}

#[test]
fn the_database_watched_is_the_one_opencode_uses() {
    let env = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    };
    let data = [("XDG_DATA_HOME", "/data"), ("OPENCODE_DB", "")];
    assert_eq!(
        database_path(&env(&data)),
        Some(PathBuf::from("/data/opencode/opencode.db"))
    );
    let named = [("XDG_DATA_HOME", "/data"), ("OPENCODE_DB", "profile.db")];
    assert_eq!(
        database_path(&env(&named)),
        Some(PathBuf::from("/data/opencode/profile.db"))
    );
    let absolute = [("XDG_DATA_HOME", "/data"), ("OPENCODE_DB", "/elsewhere/work.db")];
    assert_eq!(
        database_path(&env(&absolute)),
        Some(PathBuf::from("/elsewhere/work.db"))
    );
    assert_eq!(database_path(&env(&[("OPENCODE_DB", ":memory:")])), None);
    let climbing = [("XDG_DATA_HOME", "/data"), ("OPENCODE_DB", "retired/../profile.db")];
    assert_eq!(
        database_path(&env(&climbing)),
        Some(PathBuf::from("/data/opencode/profile.db"))
    );

    let config = HarnessConfig {
        id: "opencode".into(),
        name: "OpenCode".into(),
        program: "opencode".into(),
        args: vec!["acp".into()],
        env: env(&named),
        watch_paths: Vec::new(),
        kind: HarnessKind::OpenCode,
    };
    let specs = watch_specs_for(&config);
    assert_eq!(specs.len(), 1);
    assert_eq!(specs[0].dir, PathBuf::from("/data/opencode"));
    assert_eq!(
        specs[0].filenames,
        ["profile.db", "profile.db-wal", "profile.db-journal", "profile.db-shm"]
    );
}

#[test]
fn a_database_that_is_a_link_is_watched_where_it_leads() {
    let root = std::env::temp_dir().join(format!("lever-db-link-{}", sys::random_hex(4)));
    let data = root.join("data").join("opencode");
    let moved = root.join("moved");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&moved).unwrap();
    let watched = |target_exists: bool| {
        let _ = std::fs::remove_file(data.join("opencode.db"));
        let _ = std::fs::remove_file(moved.join("real.db"));
        if target_exists {
            std::fs::write(moved.join("real.db"), "").unwrap();
        }
        std::os::unix::fs::symlink(moved.join("real.db"), data.join("opencode.db")).unwrap();
        let config = HarnessConfig {
            id: "opencode".into(),
            name: "OpenCode".into(),
            program: "opencode".into(),
            args: vec!["acp".into()],
            env: vec![
                ("XDG_DATA_HOME".into(), root.join("data").to_string_lossy().into_owned()),
                ("OPENCODE_DB".into(), String::new()),
            ],
            watch_paths: Vec::new(),
            kind: HarnessKind::OpenCode,
        };
        watch_specs_for(&config)
    };
    let target_dir = std::fs::canonicalize(&moved).unwrap();
    for target_exists in [true, false] {
        let specs = watched(target_exists);
        assert!(specs.iter().any(|spec| spec.dir == data), "{specs:?}");
        let target = specs
            .iter()
            .find(|spec| spec.dir == target_dir)
            .unwrap_or_else(|| panic!("the target is not watched: {specs:?}"));
        assert_eq!(
            target.filenames,
            ["real.db", "real.db-wal", "real.db-journal", "real.db-shm"]
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_database_link_is_followed_as_the_system_follows_it() {
    let root = std::env::temp_dir().join(format!("lever-db-links-{}", sys::random_hex(4)));
    let real = std::fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(root.file_name().unwrap());
    let watched_dirs = |data_home: &Path| -> Vec<(PathBuf, Vec<String>)> {
        let config = HarnessConfig {
            id: "opencode".into(),
            name: "OpenCode".into(),
            program: "opencode".into(),
            args: vec!["acp".into()],
            env: vec![
                ("XDG_DATA_HOME".into(), data_home.to_string_lossy().into_owned()),
                ("OPENCODE_DB".into(), String::new()),
            ],
            watch_paths: Vec::new(),
            kind: HarnessKind::OpenCode,
        };
        watch_specs_for(&config)
            .into_iter()
            .map(|spec| (spec.dir, spec.filenames))
            .collect()
    };

    std::fs::create_dir_all(root.join("disk/oc")).unwrap();
    std::fs::create_dir_all(root.join("disk/shared")).unwrap();
    std::fs::create_dir_all(root.join("home/share")).unwrap();
    std::os::unix::fs::symlink(root.join("disk/oc"), root.join("home/share/opencode")).unwrap();
    std::os::unix::fs::symlink("../shared/real.db", root.join("disk/oc/opencode.db")).unwrap();
    let specs = watched_dirs(&root.join("home/share"));
    assert!(
        specs
            .iter()
            .any(|(dir, names)| *dir == real.join("disk/shared") && names[0] == "real.db"),
        "{specs:?}"
    );

    std::fs::create_dir_all(root.join("chain/opencode")).unwrap();
    std::fs::create_dir_all(root.join("chain/middle")).unwrap();
    std::fs::create_dir_all(root.join("chain/end")).unwrap();
    std::os::unix::fs::symlink(root.join("chain/end/last.db"), root.join("chain/middle/next.db")).unwrap();
    std::os::unix::fs::symlink(
        root.join("chain/middle/next.db"),
        root.join("chain/opencode/opencode.db"),
    )
    .unwrap();
    let specs = watched_dirs(&root.join("chain"));
    assert!(
        specs
            .iter()
            .any(|(dir, names)| *dir == real.join("chain/end") && names[0] == "last.db"),
        "{specs:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_persons_settings_are_read_where_opencode_reads_them() {
    let dir = std::env::temp_dir().join(format!("lever-opencode-{}", std::process::id()));
    let config = dir.join("xdg/opencode");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("opencode.json"), r#"{"permission":{"bash":{"a":"deny"}}}"#).unwrap();
    std::fs::write(
        config.join("opencode.jsonc"),
        "{ // c\n \"permission\": {\"bash\": {\"b\": \"deny\"}} }",
    )
    .unwrap();
    let named = dir.join("named.json");
    std::fs::write(&named, r#"{"permission":{"bash":{"c":"deny"}}}"#).unwrap();
    let env = vec![
        ("XDG_CONFIG_HOME".to_string(), dir.join("xdg").display().to_string()),
        ("OPENCODE_CONFIG".to_string(), named.display().to_string()),
        ("OPENCODE_CONFIG_DIR".to_string(), String::new()),
    ];
    let documents = person_settings(&env);
    let config: Value = serde_json::from_str(&opencode_config_content(
        Some(r#"{"permission":{"bash":{"d":"deny"}}}"#),
        &documents,
    ))
    .unwrap();
    assert_eq!(
        config["agent"][ASK_FIRST_AGENT]["permission"]["bash"],
        json!({ "*": "ask", "a": "deny", "b": "deny", "c": "deny", "d": "deny" })
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn parses_opencode_cli_session_export_json() {
    let top = parse_cli_session_export(
        r#"{"info":{"id":"ses_1","title":"Fix bug","time":{"created":1795756613112}},"messages":[{"role":"user"}]}"#,
    )
    .unwrap();
    assert_eq!(
        top,
        ExportSummary {
            has_parent: false,
            has_messages: true,
            archived: false,
            title: Some("Fix bug".into()),
            created_secs: Some(1_795_756_613),
        }
    );
    let child =
        parse_cli_session_export(r#"{"info":{"id":"ses_child","parentID":"ses_1"},"messages":[{"role":"user"}]}"#)
            .unwrap();
    assert_eq!(
        child,
        ExportSummary {
            has_parent: true,
            has_messages: true,
            archived: false,
            title: None,
            created_secs: None,
        }
    );
    let empty = parse_cli_session_export(r#"{"info":{"id":"ses_empty"},"messages":[]}"#).unwrap();
    assert_eq!(
        empty,
        ExportSummary {
            has_parent: false,
            has_messages: false,
            archived: false,
            title: None,
            created_secs: None,
        }
    );
    let archived =
        parse_cli_session_export(r#"{"info":{"id":"ses_a","time":{"archived":1795756614000}},"messages":[{}]}"#)
            .unwrap();
    assert!(archived.archived);
}

/// A stand-in for `opencode session export`, answering from
/// files in its directory and logging each call.
struct FakeOpenCode {
    dir: PathBuf,
}

impl FakeOpenCode {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("lever-fake-opencode-{}", sys::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("opencode");
        std::fs::write(
            &script,
            "#!/bin/sh\n\
                 d=\"$FAKE_OPENCODE_DIR\"\n\
                 echo \"$2 $4\" >> \"$d/calls\"\n\
                 case \"$2\" in\n\
                 export)\n\
                 [ -f \"$d/hang-$4\" ] && exec sleep 30\n\
                 [ -f \"$d/slow-$4\" ] && sleep 1\n\
                 [ -f \"$d/export-$4.json\" ] || exit 1\n\
                 cat \"$d/export-$4.json\" ;;\n\
                 esac\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        Self { dir }
    }

    fn config(&self) -> HarnessConfig {
        HarnessConfig {
            id: "opencode".into(),
            name: "OpenCode".into(),
            program: self.dir.join("opencode").to_string_lossy().into_owned(),
            args: vec!["acp".into()],
            env: vec![
                ("FAKE_OPENCODE_DIR".into(), self.dir.to_string_lossy().into_owned()),
                (
                    "XDG_DATA_HOME".into(),
                    self.dir.join("data").to_string_lossy().into_owned(),
                ),
            ],
            watch_paths: Vec::new(),
            kind: HarnessKind::OpenCode,
        }
    }

    fn discoverer(&self, timeout: Duration) -> OpenCodeSessionDiscoverer {
        struct NoopLister;
        impl SessionDiscoverer for NoopLister {
            fn watch_specs(&self) -> Vec<Target> {
                Vec::new()
            }
            fn has_store_data(&self) -> bool {
                false
            }
            fn list_sessions(&self) -> Result<Listing, String> {
                Ok(Listing::default())
            }
        }
        let mut discoverer = OpenCodeSessionDiscoverer::with_cli_timeout(self.config(), Box::new(NoopLister), timeout);
        if timeout >= Duration::from_secs(5) {
            discoverer.foreground_wait = timeout * 9 / 10;
        }
        discoverer
    }

    fn write(&self, name: &str, content: &str) {
        std::fs::write(self.dir.join(name), content).unwrap();
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn session(&self, id: &str, stamp: &str) -> ExternalSession {
        ExternalSession {
            relocated_from: Vec::new(),
            continuation_key: None,
            harness_session_id: id.into(),
            cwd: self.dir.to_string_lossy().into_owned(),
            title: None,
            created: None,
            updated: crate::discovery::parse_rfc3339_unix(stamp),
            stamp: Some(stamp.into()),
            is_subagent: false,
        }
    }
}

impl Drop for FakeOpenCode {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn by_id(sessions: &[ExternalSession]) -> HashMap<&str, bool> {
    sessions
        .iter()
        .map(|s| (s.harness_session_id.as_str(), s.is_subagent))
        .collect()
}

#[test]
fn only_positive_evidence_makes_a_session_a_thread_or_a_subagent() {
    let fake = FakeOpenCode::new();
    fake.write(
        "export-ses_root.json",
        r#"{"info":{"id":"ses_root","title":"Fix bug"},"messages":[{}]}"#,
    );
    fake.write("export-ses_empty.json", r#"{"info":{"id":"ses_empty"},"messages":[]}"#);
    fake.write(
        "export-ses_renamed.json",
        r#"{"info":{"id":"ses_renamed","title":"Named"},"messages":[]}"#,
    );
    fake.write(
        "export-ses_child.json",
        r#"{"info":{"id":"ses_child","parentID":"ses_root"},"messages":[{}]}"#,
    );
    fake.write(
        "export-ses_archived.json",
        r#"{"info":{"id":"ses_archived","time":{"archived":4000}},"messages":[{}]}"#,
    );
    let mut discoverer = fake.discoverer(Duration::from_secs(10));
    discoverer.classify_budget = Duration::from_secs(60);
    let ids = [
        "ses_root",
        "ses_empty",
        "ses_renamed",
        "ses_child",
        "ses_archived",
        "ses_unknown",
        "ses_known",
    ];
    let first = "2026-01-01T00:00:00.100Z";
    let sessions = |stamp: &str| ids.iter().map(|id| fake.session(id, stamp)).collect::<Vec<_>>();
    let mut known = KnownSessions {
        owned: ["ses_known".to_string()].into(),
        ..KnownSessions::default()
    };

    let found = discoverer.classify_sessions(sessions(first), &known);
    assert!(found.changed_after);
    let kept_ids = by_id(&found.sessions);
    assert_eq!(kept_ids.get("ses_root"), Some(&false));
    let root = found
        .sessions
        .iter()
        .find(|s| s.harness_session_id == "ses_root")
        .unwrap();
    assert_eq!(
        root.title.as_deref(),
        Some("Fix bug"),
        "the export's title fills a missing one"
    );
    assert_eq!(kept_ids.get("ses_child"), Some(&true));
    assert_eq!(
        kept_ids.get("ses_known"),
        Some(&false),
        "a session Lever knows is not exported"
    );
    assert!(!kept_ids.contains_key("ses_empty"));
    assert!(!kept_ids.contains_key("ses_renamed"), "a rename is not a message");
    assert!(!kept_ids.contains_key("ses_archived"));
    assert!(!kept_ids.contains_key("ses_unknown"));
    assert!(!fake.calls().iter().any(|c| c.ends_with("ses_known")));
    let mut quiet: Vec<_> = found.quiet.iter().map(|(sid, _)| sid.as_str()).collect();
    quiet.sort_unstable();
    assert_eq!(quiet, ["ses_archived", "ses_empty", "ses_renamed"]);

    known.quiet = found.quiet.into_iter().collect();
    known.owned.extend(["ses_root".to_string()]);
    known.ignored.extend(["ses_child".to_string()]);
    let calls_before = fake.calls().len();
    let again = discoverer.classify_sessions(sessions(first), &known);
    assert!(fake.calls()[calls_before..].is_empty(), "{:?}", fake.calls());
    assert!(!again.changed_after, "nothing was exported");
    let again_ids = by_id(&again.sessions);
    for quiet in ["ses_empty", "ses_archived", "ses_renamed"] {
        assert!(!again_ids.contains_key(quiet), "{quiet} was handed on as a thread");
    }
    assert!(again.retry_at.is_some(), "the failed export's retry is asked for");

    fake.write(
        "export-ses_empty.json",
        r#"{"info":{"id":"ses_empty"},"messages":[{}]}"#,
    );
    let found = discoverer.classify_sessions(sessions("2026-01-01T00:00:00.500Z"), &known);
    assert_eq!(by_id(&found.sessions).get("ses_empty"), Some(&false));
}

#[test]
fn a_classification_command_that_hangs_is_ended_and_tried_again_later() {
    let fake = FakeOpenCode::new();
    fake.write("export-ses_slow.json", r#"{"info":{"id":"ses_slow"},"messages":[{}]}"#);
    fake.write("hang-ses_slow", "");
    let mut discoverer = fake.discoverer(Duration::from_millis(300));
    let session = || vec![fake.session("ses_slow", "2026-01-01T00:00:01Z")];
    let started = Instant::now();
    let found = discoverer.classify_sessions(session(), &KnownSessions::default());
    assert!(found.sessions.is_empty());
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "took {:?}",
        started.elapsed()
    );

    std::fs::remove_file(fake.dir.join("hang-ses_slow")).unwrap();
    let found = discoverer.classify_sessions(session(), &KnownSessions::default());
    assert!(found.sessions.is_empty() && !found.changed_after);
    assert!(found.retry_at.is_some());
    let changed = vec![fake.session("ses_slow", "2026-01-01T00:00:02Z")];
    discoverer.cli_timeout = Duration::from_secs(20);
    discoverer.foreground_wait = Duration::from_secs(18);
    let found = discoverer.classify_sessions(changed, &KnownSessions::default());
    assert_eq!(by_id(&found.sessions).get("ses_slow"), Some(&false));
}

fn listing_now() -> KnownSessions {
    KnownSessions {
        listing_started: Some(Instant::now()),
        ..KnownSessions::default()
    }
}

#[test]
fn an_inconclusive_confirmation_waits_for_its_own_session_and_preserves_cli_backoff() {
    for change in ["gone", "owned", "ignored", "child", "title", "stamp"] {
        let fake = FakeOpenCode::new();
        let mut discoverer = fake.discoverer(Duration::from_secs(20));
        discoverer.export_retry = Duration::from_secs(60);
        let mut busy = fake.session("ses_busy", "");
        busy.stamp = None;
        for name in ["busy", "sibling"] {
            fake.write(&format!("export-ses_{name}.json"), r#"{"info":{},"messages":[{}]}"#);
        }
        let mut known = listing_now();
        for _ in 0..3 {
            let mut found = discoverer.classify_sessions(vec![busy.clone()], &known);
            assert_eq!(found.sessions.len(), 1);
            known
                .unverified
                .insert("ses_busy".into(), found.sessions.pop().unwrap());
            known.listing_started = Some(Instant::now());
        }
        let now = Instant::now();
        let rejected = discoverer.classify_sessions(vec![busy.clone()], &known);
        assert!(rejected.sessions.is_empty());
        let retry = rejected.retry_at.unwrap();
        assert!(retry >= now + Duration::from_secs(60));
        let mut known = listing_now();
        for revision in 0..6 {
            known.listing_fingerprint = revision;
            known.writes.latest = Some(Instant::now());
            let mut rows = vec![busy.clone()];
            if revision % 2 != 0 {
                rows.push(fake.session("ses_sibling", &revision.to_string()));
            }
            let found = discoverer.classify_sessions(rows, &known);
            assert_eq!(found.retry_at, Some(retry));
            assert_eq!(found.sessions.len(), usize::from(revision % 2 != 0));
            assert!(found.sessions.iter().all(|s| s.harness_session_id == "ses_sibling"));
        }
        assert!(discoverer.failures().is_empty());
        let mut rows = vec![busy.clone()];
        match change {
            "gone" => rows.clear(),
            "owned" => assert!(known.owned.insert("ses_busy".into())),
            "ignored" => assert!(known.ignored.insert("ses_busy".into())),
            "child" => rows[0].is_subagent = true,
            "title" => rows[0].title = Some("Edited".into()),
            "stamp" => rows[0].stamp = Some("new".into()),
            _ => unreachable!(),
        }
        let changed = discoverer.classify_sessions(rows, &known);
        assert!(changed.retry_at.is_none());
        if !matches!(change, "title" | "stamp") {
            assert_eq!(fake.calls().len(), 6);
            let reappeared = discoverer.classify_sessions(vec![busy], &listing_now());
            assert_eq!(reappeared.sessions.len(), 1);
        }
        assert_eq!(fake.calls().len(), 7);
        std::fs::remove_file(fake.dir.join("export-ses_busy.json")).unwrap();
        let mut failed = fake.session("ses_busy", "");
        failed.stamp = None;
        let found = discoverer.classify_sessions(vec![failed], &listing_now());
        assert!(found.retry_at.is_some());
        assert_eq!(discoverer.failures()["ses_busy"].count, 1);
    }
}

#[test]
fn only_a_repeated_listing_with_an_intact_wal_can_explain_the_observed_writes() {
    for (initial, next, repeats) in [
        (None, None, true),
        (Some(1), Some(1), true),
        (None, Some(1), false),
        (Some(1), None, false),
        (Some(0), Some(0), false),
        (Some(2), Some(2), false),
        (Some(usize::MAX), Some(usize::MAX), false),
    ] {
        for size in [None, Some(0), Some(1), Some(2), Some(3)] {
            for replace in [false, true] {
                let fake = FakeOpenCode::new();
                let data = fake.dir.join("data/opencode");
                std::fs::create_dir_all(&data).unwrap();
                std::fs::write(data.join("opencode.db"), b"data").unwrap();
                let wal = data.join("opencode.db-wal");
                std::fs::write(&wal, b"ab").unwrap();
                fake.write("export-ses_active.json", r#"{"info":{},"messages":[{}]}"#);
                let discoverer = fake.discoverer(Duration::from_secs(20));
                let session = fake.session("ses_active", "2026-01-01T00:00:01Z");
                let mut known = listing_now();
                known.startup_writes = initial;
                known.listing_writes = 2;
                let mut found = discoverer.classify_sessions(vec![session.clone()], &known);
                known
                    .unverified
                    .insert("ses_active".into(), found.sessions.pop().unwrap());
                known.listing_started = Some(Instant::now());
                let mut writes = crate::discovery::StoreWrites::default();
                writes.previous[0] = Some(Instant::now());
                if replace {
                    std::fs::rename(&wal, data.join("previous")).unwrap();
                }
                if let Some(size) = size {
                    std::fs::write(&wal, vec![0; size]).unwrap();
                } else if !replace {
                    std::fs::remove_file(&wal).unwrap();
                }
                writes.latest = Some(Instant::now());
                known.startup_writes = next;
                let repeated = discoverer.classify_sessions(vec![session], &known);
                let check = repeated.verification.unwrap();
                assert!(check.relisted);
                assert_eq!(
                    check.needs_listing(writes),
                    !repeats || replace || size.is_none_or(|len| len < 2),
                    "startup writes {initial:?} and {next:?}, WAL size {size:?}, replaced {replace}"
                );
                assert_eq!(fake.calls(), ["export ses_active"]);
            }
        }
    }
}

#[test]
fn a_delayed_empty_export_without_a_stamp_clears_past_failures() {
    let fake = FakeOpenCode::new();
    let mut discoverer = fake.discoverer(Duration::from_secs(20));
    let mut session = fake.session("ses_empty", "");
    session.stamp = None;
    let failed = discoverer.classify_sessions(vec![session.clone()], &listing_now());
    assert!(failed.retry_at.is_some());
    discoverer.failures().get_mut("ses_empty").unwrap().retry = Instant::now();
    fake.write("slow-ses_empty", "");
    discoverer.foreground_wait = Duration::from_millis(100);
    fake.write("export-ses_empty.json", r#"{"info":{},"messages":[]}"#);
    let retry = discoverer.classify_sessions(vec![session.clone()], &listing_now());
    retry.rescan_when_done.unwrap().join().unwrap();
    let found = discoverer.classify_sessions(vec![session], &listing_now());
    assert!(found.sessions.is_empty() && !found.pending && !found.more);
    assert!(!discoverer.failures().contains_key("ses_empty"));
}

#[test]
fn a_ready_classification_is_returned_before_another_slow_recheck() {
    let fake = FakeOpenCode::new();
    let mut discoverer = fake.discoverer(Duration::from_secs(20));
    let mut slow = fake.session("ses_slow", "");
    slow.stamp = None;
    fake.write("export-ses_slow.json", r#"{"info":{},"messages":[]}"#);
    discoverer.classify_sessions(vec![slow.clone()], &listing_now());

    fake.write("slow-ses_slow", "");
    discoverer.foreground_wait = Duration::from_millis(100);
    let mut changed = listing_now();
    changed.writes.latest = changed.listing_started;
    let recheck = discoverer.classify_sessions(vec![slow.clone()], &changed);
    recheck.rescan_when_done.unwrap().join().unwrap();
    discoverer.classify_sessions(vec![slow.clone()], &listing_now());
    std::fs::remove_file(fake.dir.join("slow-ses_slow")).unwrap();
    discoverer.foreground_wait = Duration::from_secs(18);

    fake.write("export-ses_new.json", r#"{"info":{},"messages":[{}]}"#);
    let new = fake.session("ses_new", "2026-01-01T00:00:01Z");
    let mut written = listing_now();
    written.writes.latest = written.listing_started;
    written.writes.background = written.listing_started;
    let found = discoverer.classify_sessions(vec![slow.clone(), new], &written);
    assert_eq!(by_id(&found.sessions).get("ses_new"), Some(&false));
    assert_eq!(fake.calls(), ["export ses_slow", "export ses_slow", "export ses_new"]);
    assert!(found.more);
    written.listing_started = Some(Instant::now());
    let remaining = discoverer.classify_sessions(vec![slow], &written);
    assert!(!remaining.more);
    assert_eq!(fake.calls().last().unwrap(), "export ses_slow");
}

#[test]
fn a_background_timeout_only_backs_off_a_session_that_still_needs_an_export() {
    for case in ["unseen", "owned", "gone"] {
        let fake = FakeOpenCode::new();
        fake.write("hang-ses_slow", "");
        let discoverer = fake.discoverer(Duration::from_millis(700));
        let session = || vec![fake.session("ses_slow", "2026-01-01T00:00:01Z")];
        let first = discoverer.classify_sessions(session(), &listing_now());
        assert!(first.pending && first.retry_at.is_none());
        first.rescan_when_done.unwrap().join().unwrap();
        let mut known = listing_now();
        if case == "owned" {
            known.owned.insert("ses_slow".to_string());
        }
        let found = discoverer.classify_sessions(if case == "gone" { vec![] } else { session() }, &known);
        assert!(!found.pending && !found.changed_after);
        assert_eq!(found.retry_at.is_some(), case == "unseen");
        assert_eq!(discoverer.failures().contains_key("ses_slow"), case == "unseen");
        assert_eq!(fake.calls(), ["export ses_slow"]);
    }
}

fn finished_scan(runner: &mut DiscoveryRunner) -> Classified {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some((outcome, _)) = runner.take_result() {
            return outcome.unwrap().0;
        }
        assert!(Instant::now() < deadline, "waiting for classification");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_listing_write_reaches_the_service_before_the_next_export_can_write() {
    for request in ["2", "3", "both"] {
        let fake = FakeOpenCode::new();
        fake.write(
            "opencode",
            r#"#!/bin/sh
if [ "$2" = export ]; then
    echo "$2 $4" >> "$FAKE_OPENCODE_DIR/calls"
    echo export >> "$OPENCODE_DB-wal"
    echo '{"info":{},"messages":[{}]}'
    exit
fi
read -r request
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"list":{}}}}}'
for id in 2 3; do
    read -r request
    if [ "$WRITE_ON" = "$id" ] || [ "$WRITE_ON" = both ]; then
        echo listed >> "$OPENCODE_DB-wal"
    fi
    echo '{"jsonrpc":"2.0","id":'"$id"',"result":{"sessions":[{"sessionId":"ses_ready","cwd":"/tmp"}]}}'
done
"#,
        );
        let mut config = fake.config();
        config.env.extend([
            ("OPENCODE_DB".into(), fake.dir.join("opencode.db").display().to_string()),
            ("WRITE_ON".into(), request.into()),
        ]);
        let mut source = export_discoverer(&config, None, &[]);
        source.foreground_wait = Duration::from_secs(14);
        let mut runner = DiscoveryRunner::new(Box::new(source)).unwrap();
        let mut watcher = crate::watcher::StoreWatcher::new(runner.watch_specs())
            .unwrap()
            .unwrap();
        runner.request_scan(listing_now());
        let mut fd = libc::pollfd {
            fd: runner.fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        assert_eq!(sys::poll(std::slice::from_mut(&mut fd), 20_000).unwrap(), 1);
        assert!(watcher.drain_changed());
        assert!(fake.calls().is_empty(), "write on request {request}");
        assert!(runner.take_result().is_none());
        let found = finished_scan(&mut runner);
        assert!(watcher.drain_changed());
        assert_eq!(fake.calls(), ["export ses_ready"]);
        assert_eq!(by_id(&found.sessions).get("ses_ready"), Some(&false));
    }
}

#[test]
fn a_late_notification_for_an_initialization_write_does_not_invalidate_a_fresh_listing() {
    for later_write in [true, false] {
        let fake = FakeOpenCode::new();
        fake.write(
            "opencode",
            r#"#!/bin/sh
echo started >> "$OPENCODE_DB-wal"
read -r request
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"list":{}}}}}'
for id in 2 3; do
    read -r request
    echo '{"jsonrpc":"2.0","id":'"$id"',"result":{"sessions":[{"sessionId":"ses_ready","cwd":"/tmp","updatedAt":"2026-01-01T00:00:00Z"}]}}'
done
"#,
        );
        let mut config = fake.config();
        config
            .env
            .push(("OPENCODE_DB".into(), fake.dir.join("opencode.db").display().to_string()));
        let mut runner = DiscoveryRunner::new(discoverer(&config, None, vec![]).unwrap()).unwrap();
        let mut watcher = crate::watcher::StoreWatcher::new(runner.watch_specs())
            .unwrap()
            .unwrap();
        let mut known = listing_now();
        known
            .unverified
            .insert("ses_ready".into(), fake.session("ses_ready", "2026-01-01T00:00:00Z"));
        runner.request_scan(known);
        let mut writes = crate::discovery::StoreWrites::default();
        let mut fd = libc::pollfd {
            fd: runner.fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let found = loop {
            assert_eq!(sys::poll(std::slice::from_mut(&mut fd), 20_000).unwrap(), 1);
            if later_write && writes.latest.is_none() {
                fake.write("opencode.db-wal", "another change");
            }
            if watcher.drain_changed() {
                writes.latest = Some(Instant::now());
            }
            if let Some((outcome, _)) = runner.take_result() {
                break outcome.unwrap().0;
            }
        };
        assert!(writes.latest.is_some());
        assert_eq!(by_id(&found.sessions).get("ses_ready"), Some(&false));
        let check = found.verification.unwrap();
        assert!(check.relisted);
        assert_eq!(check.needs_listing(writes), later_write);
    }
}

#[test]
fn a_listing_with_an_explicit_watch_settles_when_startup_writes_reach_the_service_late() {
    check_late_startup_writes_settle(r#"{"list":{}}"#);
}

#[test]
fn a_harness_that_cannot_list_settles_when_its_startup_writes_reach_the_service_late() {
    check_late_startup_writes_settle("{}");
}

fn check_late_startup_writes_settle(session_capabilities: &str) {
    use crate::discovery::{DiscoverySchedule, PassEnd};

    let fake = FakeOpenCode::new();
    fake.write("store", "");
    fake.write(
        "opencode",
        r#"#!/bin/sh
read -r request
echo startup >> "$FAKE_OPENCODE_DIR/store"
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":'"$SESSION_CAPABILITIES"'}}}'
for id in 2 3; do
    read -r request
    echo '{"jsonrpc":"2.0","id":'"$id"',"result":{"sessions":[]}}'
done
"#,
    );
    let mut config = fake.config();
    config
        .env
        .push(("SESSION_CAPABILITIES".into(), session_capabilities.into()));
    config.watch_paths.push(fake.dir.join("store"));
    let mut runner = DiscoveryRunner::new(discoverer(&config, None, vec![]).unwrap()).unwrap();
    assert!(!runner.needs_classification());
    let mut watcher = crate::watcher::StoreWatcher::new(runner.watch_specs())
        .unwrap()
        .unwrap();
    let mut schedule = DiscoverySchedule::new(Duration::ZERO, Duration::from_secs(2));
    schedule.request(Instant::now());
    for _ in 0..2 {
        assert!(schedule.take_due(Instant::now()));
        runner.request_scan(listing_now());
        let (mut found, fingerprint) = loop {
            let mut fd = libc::pollfd {
                fd: runner.fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            assert_eq!(sys::poll(std::slice::from_mut(&mut fd), 20_000).unwrap(), 1);
            if watcher.drain_changed() {
                schedule.store_changed(Instant::now(), true);
            }
            if let Some((outcome, _)) = runner.take_result() {
                break outcome.unwrap();
            }
        };
        schedule.observe_handoff(&mut found);
        schedule.pass_finished(
            Instant::now(),
            PassEnd::Listed {
                fingerprint,
                changed_after: found.changed_after,
                progressed: false,
            },
        );
    }
    assert_eq!(schedule.wait(Instant::now()), None);
}

#[test]
fn a_store_write_after_a_quiet_follow_up_is_seen_before_its_result_is_collected() {
    let fake = FakeOpenCode::new();
    std::fs::create_dir_all(fake.dir.join("data/opencode")).unwrap();
    fake.write(
        "opencode",
        r#"#!/bin/sh
read -r request
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"list":{}}}}}'
for id in 2 3; do
    read -r request
    echo '{"jsonrpc":"2.0","id":'"$id"',"result":{"sessions":[]}}'
done
"#,
    );
    let mut runner = DiscoveryRunner::new(discoverer(&fake.config(), None, vec![]).unwrap()).unwrap();
    let mut watcher = crate::watcher::StoreWatcher::new(runner.watch_specs())
        .unwrap()
        .unwrap();
    let debounce = Duration::from_millis(40);
    for (reconciling, late) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut schedule = crate::discovery::DiscoverySchedule::new(debounce, Duration::from_secs(2));
        let first = Instant::now()
            .checked_sub(crate::discovery::RECONCILE_AFTER + Duration::from_secs(1))
            .unwrap();
        schedule.request_followup(first);
        assert!(schedule.take_due(first));
        let quiet = crate::discovery::PassEnd::Listed {
            fingerprint: crate::discovery::listing_fingerprint(&[]),
            changed_after: false,
            progressed: false,
        };
        schedule.pass_finished(first, quiet);
        schedule.request_followup(first);
        assert!(schedule.take_due(first));
        let overlap = crate::discovery::PassEnd::Listed {
            fingerprint: crate::discovery::listing_fingerprint(&[]),
            changed_after: true,
            progressed: false,
        };
        if reconciling {
            let mut at = first;
            for delay in [debounce, debounce, debounce, crate::discovery::RECONCILE_AFTER] {
                schedule.store_changed(at, true);
                schedule.pass_finished(at, overlap);
                assert_eq!(schedule.wait(at), Some(delay));
                at += delay;
                assert!(schedule.take_due(at));
            }
        }
        let background = schedule.writes.background;
        if !late {
            fake.write("data/opencode/opencode.db-wal", "already in the listing");
            assert!(watcher.drain_changed());
            schedule.store_changed(Instant::now(), true);
        }
        runner.request_scan(listing_now());
        let mut fd = libc::pollfd {
            fd: runner.fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        assert_eq!(sys::poll(std::slice::from_mut(&mut fd), 20_000).unwrap(), 1);
        if late {
            fake.write("data/opencode/opencode.db-wal", "new session");
            assert!(watcher.drain_changed());
            schedule.store_changed(Instant::now(), true);
        }
        let (outcome, _) = runner.take_result().unwrap();
        let (mut found, fingerprint) = outcome.unwrap();
        schedule.observe_handoff(&mut found);
        let now = Instant::now();
        schedule.pass_finished(
            now,
            crate::discovery::PassEnd::Listed {
                fingerprint,
                changed_after: found.changed_after,
                progressed: false,
            },
        );
        assert_eq!(
            schedule.take_due(now + debounce),
            late,
            "reconciling={reconciling}, late={late}"
        );
        if reconciling && late {
            let mut at = now + debounce;
            for _ in 0..2 {
                schedule.store_changed(at, true);
                schedule.pass_finished(at, overlap);
                assert_eq!(schedule.wait(at), Some(debounce));
                at += debounce;
                assert!(schedule.take_due(at));
            }
            schedule.store_changed(at, true);
            schedule.pass_finished(at, overlap);
            assert_eq!(schedule.wait(at), None);
            assert_eq!(schedule.writes.background, background);
        }
    }
}

#[test]
fn a_write_after_a_live_reply_with_only_a_stalled_export_gets_one_more_listing() {
    use crate::discovery::{DiscoverySchedule, PassEnd, RECONCILE_AFTER, listing_fingerprint};

    let fake = FakeOpenCode::new();
    std::fs::create_dir_all(fake.dir.join("data/opencode")).unwrap();
    fake.write("slow-ses_old", "");
    let old = vec![fake.session("ses_old", "2026-01-01T00:00:01Z")];
    let source = fake.discoverer(Duration::from_secs(2));
    let initial = source.classify_sessions(old.clone(), &listing_now());
    assert!(initial.pending);
    let listing = listing_now();
    initial.rescan_when_done.unwrap().join().unwrap();
    let mut runner = DiscoveryRunner::new(Box::new(source)).unwrap();
    let mut watcher = crate::watcher::StoreWatcher::new(runner.watch_specs())
        .unwrap()
        .unwrap();

    let mut schedule = DiscoverySchedule::new(Duration::ZERO, Duration::from_secs(2));
    let first = Instant::now().checked_sub(RECONCILE_AFTER).unwrap();
    let end = PassEnd::Listed {
        fingerprint: listing_fingerprint(&old),
        changed_after: true,
        progressed: false,
    };
    schedule.request(first);
    for _ in 0..5 {
        assert!(schedule.take_due(first));
        schedule.store_changed(first, true);
        schedule.pass_finished(first, end);
    }
    let now = Instant::now();
    assert!(schedule.take_due(now));
    let background = schedule.writes.background;
    runner.request_classify(old, listing);
    let mut fd = libc::pollfd {
        fd: runner.fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    assert_eq!(sys::poll(std::slice::from_mut(&mut fd), 20_000).unwrap(), 1);
    fake.write("data/opencode/opencode.db-wal", "new session");
    assert!(watcher.drain_changed());
    let write = Instant::now();
    schedule.store_changed(write, true);
    let (outcome, _) = runner.take_result().unwrap();
    let (mut found, _) = outcome.unwrap();
    assert!(found.pending && found.changed_after);
    schedule.observe_handoff(&mut found);
    schedule.pass_finished(write, end);
    assert!(schedule.take_due(write));
    schedule.store_changed(write, true);
    schedule.observe_handoff(&mut found);
    schedule.pass_finished(write, end);
    assert_eq!(schedule.wait(write), None);
    assert_eq!(schedule.writes.background, background);
    assert_eq!(fake.calls(), ["export ses_old"]);
}

#[test]
fn a_first_message_after_a_quiet_delayed_export_gets_one_foreground_check() {
    use crate::discovery::{DiscoverySchedule, PassEnd, RECONCILE_AFTER, listing_fingerprint};

    let fake = FakeOpenCode::new();
    std::fs::create_dir_all(fake.dir.join("data/opencode")).unwrap();
    fake.write(
        "opencode",
        r#"#!/bin/sh
if [ "$2" = export ]; then
    echo "$2 $4" >> "$FAKE_OPENCODE_DIR/calls"
    [ -f "$FAKE_OPENCODE_DIR/slow" ] && sleep 1
    exec cat "$FAKE_OPENCODE_DIR/response"
fi
read -r request
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"list":{}}}}}'
for id in 2 3; do
    read -r request
    echo '{"jsonrpc":"2.0","id":'"$id"',"result":{"sessions":[{"sessionId":"ses_ready","cwd":"/tmp"}]}}'
done
"#,
    );
    let mut source = export_discoverer(&fake.config(), None, &[]);
    source.foreground_wait = Duration::from_secs(14);
    source.classify_budget = Duration::from_secs(60);
    let rows = source.list_sessions().unwrap().sessions;
    let fingerprint = listing_fingerprint(&rows);
    fake.write("response", r#"{"info":{},"messages":[]}"#);
    let initial = source.classify_sessions(rows.clone(), &listing_now());
    assert!(!initial.pending && initial.sessions.is_empty());
    let debounce = Duration::from_millis(40);
    let mut schedule = DiscoverySchedule::new(debounce, Duration::from_secs(2));
    let listed = |changed_after| PassEnd::Listed {
        fingerprint,
        changed_after,
        progressed: false,
    };
    let at = Instant::now();
    schedule.store_changed(at, false);
    schedule.request(at);
    assert!(schedule.take_due(at));
    schedule.pass_finished(at, listed(initial.changed_after));
    schedule.reconcile_write(at, at);
    assert!(schedule.take_due(at + RECONCILE_AFTER));
    let before = schedule.writes.background;
    fake.write("slow", "");
    source.foreground_wait = Duration::from_millis(100);
    let known = KnownSessions {
        writes: schedule.writes,
        ..listing_now()
    };
    let pending = source.classify_sessions(rows, &known);
    assert!(pending.pending && pending.rechecking);
    pending.rescan_when_done.unwrap().join().unwrap();
    std::fs::remove_file(fake.dir.join("slow")).unwrap();
    source.foreground_wait = Duration::from_secs(14);
    let mut runner = DiscoveryRunner::new(Box::new(source)).unwrap();
    let mut watcher = crate::watcher::StoreWatcher::new(runner.watch_specs())
        .unwrap()
        .unwrap();
    runner.request_scan(known);
    let mut fd = libc::pollfd {
        fd: runner.fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    assert_eq!(sys::poll(std::slice::from_mut(&mut fd), 20_000).unwrap(), 1);
    fake.write("response", r#"{"info":{},"messages":[{}]}"#);
    fake.write("data/opencode/opencode.db-wal", "first message");
    assert!(watcher.drain_changed());
    schedule.store_changed(Instant::now(), true);
    let (outcome, _) = runner.take_result().unwrap();
    let (mut found, current) = outcome.unwrap();
    assert_eq!(current, fingerprint);
    assert!(!found.changed_after && !found.pending && !found.rechecking);
    schedule.observe_handoff(&mut found);
    schedule.rechecking = found.rechecking;
    let now = Instant::now();
    schedule.pass_finished(now, listed(found.changed_after));
    assert!(schedule.take_due(now + debounce));
    assert_eq!(schedule.writes.background, before);
    runner.request_scan(KnownSessions {
        writes: schedule.writes,
        ..listing_now()
    });
    let arrived = finished_scan(&mut runner);
    assert_eq!(by_id(&arrived.sessions).get("ses_ready"), Some(&false));
    assert_eq!(fake.calls(), ["export ses_ready"; 3]);
    assert!(!arrived.pending && !arrived.more && arrived.reconcile.is_none());
    schedule.pass_finished(Instant::now(), listed(arrived.changed_after));
    assert_eq!(schedule.wait(Instant::now()), None);
}

#[test]
fn an_export_finishing_during_another_scan_requests_one_fresh_listing_when_idle() {
    let fake = FakeOpenCode::new();
    fake.write("hang-ses_old", "");
    fake.write("hang-ses_second", "");
    let mut runner = DiscoveryRunner::new(Box::new(fake.discoverer(Duration::from_millis(700)))).unwrap();
    let old = || fake.session("ses_old", "2026-01-01T00:00:01Z");
    runner.request_classify(vec![old()], listing_now());
    let overlapping = listing_now();
    assert!(finished_scan(&mut runner).pending);
    runner.request_classify(
        vec![old(), fake.session("ses_second", "2026-01-01T00:00:02Z")],
        overlapping,
    );
    assert!(!runner.take_deferred_rescan());
    let second = finished_scan(&mut runner);
    assert!(second.pending && second.retry_at.is_some());
    assert!(runner.take_deferred_rescan());
    assert!(!runner.take_deferred_rescan());
    runner.request_classify(vec![old()], listing_now());
    let last = finished_scan(&mut runner);
    assert!(!last.pending && last.retry_at.is_some());
    assert_eq!(fake.calls(), ["export ses_old", "export ses_second"]);
}

#[test]
fn a_session_the_harness_changed_starts_its_failures_again() {
    let fake = FakeOpenCode::new();
    let discoverer = fake.discoverer(Duration::from_secs(20));
    let found = discoverer.classify_sessions(
        vec![fake.session("ses_bad", "2026-01-01T00:00:01Z")],
        &KnownSessions::default(),
    );
    assert!(found.sessions.is_empty());
    discoverer.failures().get_mut("ses_bad").unwrap().retry = Instant::now();
    discoverer.classify_sessions(
        vec![fake.session("ses_bad", "2026-01-01T00:00:01Z")],
        &KnownSessions::default(),
    );
    assert_eq!(discoverer.failures()["ses_bad"].count, 2);
    discoverer.classify_sessions(
        vec![fake.session("ses_bad", "2026-01-01T00:00:02Z")],
        &KnownSessions::default(),
    );
    assert_eq!(discoverer.failures()["ses_bad"].count, 1, "its wait is short again");
}

#[test]
fn the_newest_session_is_classified_first_and_the_rest_wait_for_the_next_pass() {
    let fake = FakeOpenCode::new();
    for id in ["ses_old", "ses_new"] {
        fake.write(
            &format!("export-{id}.json"),
            &format!(r#"{{"info":{{"id":"{id}"}},"messages":[{{}}]}}"#),
        );
    }
    fake.write("hang-ses_old", "");
    let discoverer = fake.discoverer(Duration::from_secs(60));
    let sessions = vec![
        fake.session("ses_old", "2026-01-01T00:00:01Z"),
        fake.session("ses_new", "2026-01-02T00:00:01Z"),
        fake.session("ses_older", "2025-01-01T00:00:01Z"),
    ];
    let started = Instant::now();
    let found = discoverer.classify_sessions(sessions, &KnownSessions::default());
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "took {:?}",
        started.elapsed()
    );
    assert_eq!(by_id(&found.sessions).get("ses_new"), Some(&false));
    assert_eq!(fake.calls().first().map(String::as_str), Some("export ses_new"));
    assert!(found.more, "what is left waits for the next pass");
    assert!(!fake.calls().iter().any(|c| c.ends_with("ses_older")));
    assert!(
        discoverer.failures().get("ses_old").is_none(),
        "running out of the pass's time is no failure"
    );
}

#[test]
fn opencode_config_injects_crowbar_mcp_with_codemode_disabled_and_preserves_other_servers() {
    let spec = McpServerSpec::crowbar(
        PathBuf::from("/usr/local/bin/crowbar-lever"),
        Path::new("/tmp/tools.sock"),
        "secret-auth",
        "",
    );
    let existing = r#"{"mcp":{"other":{"type":"local","command":["foo"]}}}"#;
    let out: Value = serde_json::from_str(&opencode_config_content_with_mcp(
        Some(existing),
        &[],
        Some(&spec),
        None,
    ))
    .expect("valid JSON");
    assert_eq!(out["mcp"]["other"]["command"], json!(["foo"]));
    let crowbar = &out["mcp"]["crowbar"];
    assert_eq!(crowbar["type"], "local");
    assert_eq!(
        crowbar["command"],
        json!(["/usr/local/bin/crowbar-lever", "mcp-bridge"])
    );
    assert_eq!(crowbar["codemode"], false);
    assert_eq!(crowbar["timeout"], OPENCODE_MCP_TIMEOUT_MS);
    assert_eq!(crowbar["environment"]["CROWBAR_MCP_SOCKET"], "/tmp/tools.sock");
    assert_eq!(crowbar["environment"]["CROWBAR_MCP_AUTH"], "secret-auth");
    assert_eq!(
        crowbar["environment"]["CROWBAR_MCP_META_SESSION_KEY"],
        "ai.opencode/sessionID"
    );
    assert!(
        crowbar["environment"].get("CROWBAR_MCP_SESSION").is_none(),
        "empty per-session token should be omitted on shared OpenCode server"
    );
}

#[test]
fn opencode_ask_first_allows_readonly_and_root_os_actions_and_asks_for_non_root_mutating_ones() {
    let spec = McpServerSpec::crowbar(
        PathBuf::from("/usr/local/bin/crowbar-lever"),
        Path::new("/tmp/tools.sock"),
        "secret-auth",
        "",
    )
    .with_action_permissions(vec![
        crate::actions::ActionPermission {
            tool_name: "appearance_get".to_string(),
            mutates: false,
            needs_root: false,
        },
        crate::actions::ActionPermission {
            tool_name: "appearance_set".to_string(),
            mutates: true,
            needs_root: false,
        },
        crate::actions::ActionPermission {
            tool_name: "snapshots_list".to_string(),
            mutates: false,
            needs_root: true,
        },
        crate::actions::ActionPermission {
            tool_name: "software_install".to_string(),
            mutates: true,
            needs_root: true,
        },
    ]);
    let first_pass = opencode_config_content_with_mcp(None, &[], Some(&spec), None);
    let out: Value = serde_json::from_str(&first_pass).expect("valid JSON");
    let perm = &out["agent"][ASK_FIRST_AGENT]["permission"];
    assert_eq!(perm["crowbar_appearance_get"], json!({ "*": "allow" }));
    assert_eq!(perm["crowbar_appearance_set"], json!({ "*": "ask" }));
    assert_eq!(perm["crowbar_snapshots_list"], json!({ "*": "allow" }));
    assert_eq!(perm["crowbar_software_install"], json!({ "*": "allow" }));

    let top_keys: Vec<&String> = perm.as_object().unwrap().keys().collect();
    let star_pos = top_keys.iter().position(|k| k.as_str() == "crowbar_*").unwrap();
    for tool in [
        "crowbar_appearance_get",
        "crowbar_appearance_set",
        "crowbar_snapshots_list",
        "crowbar_software_install",
    ] {
        let pos = top_keys.iter().position(|k| k.as_str() == tool).unwrap();
        assert!(pos > star_pos, "{tool} must follow crowbar_*");
    }

    let sub_perm = &out["agent"][ASK_FIRST_GENERAL_SUBAGENT]["permission"];
    assert_eq!(sub_perm["crowbar_appearance_get"], json!({ "*": "allow" }));
    assert_eq!(sub_perm["crowbar_appearance_set"], json!({ "*": "ask" }));
    assert_eq!(sub_perm["crowbar_snapshots_list"], json!({ "*": "allow" }));
    assert_eq!(sub_perm["crowbar_software_install"], json!({ "*": "allow" }));

    let second_pass = opencode_config_content_with_mcp(Some(&first_pass), &[], Some(&spec), None);
    let out_second: Value = serde_json::from_str(&second_pass).expect("valid JSON");
    assert_eq!(out_second["agent"][ASK_FIRST_AGENT]["permission"], *perm);

    let person = [json!({
        "permission": {
            "crowbar_appearance_get": "deny",
            "crowbar_appearance_set": "allow",
            "crowbar_snapshots_list": "ask",
            "crowbar_software_install": "deny"
        }
    })];
    let out_override: Value =
        serde_json::from_str(&opencode_config_content_with_mcp(None, &person, Some(&spec), None)).expect("valid JSON");
    let p_override = &out_override["agent"][ASK_FIRST_AGENT]["permission"];
    assert_eq!(p_override["crowbar_appearance_get"], json!({ "*": "deny" }));
    assert_eq!(p_override["crowbar_appearance_set"], json!({ "*": "ask" }));
    assert_eq!(p_override["crowbar_snapshots_list"], json!({ "*": "ask" }));
    assert_eq!(p_override["crowbar_software_install"], json!({ "*": "deny" }));

    let person_wildcard = [json!({
        "permission": { "crowbar_*": "deny" },
        "agent": {
            ASK_FIRST_AGENT: {
                "permission": {
                    "crowbar_software_install": "ask"
                }
            }
        }
    })];
    let out_wild: Value = serde_json::from_str(&opencode_config_content_with_mcp(
        None,
        &person_wildcard,
        Some(&spec),
        None,
    ))
    .expect("valid JSON");
    assert_eq!(
        out_wild["agent"][ASK_FIRST_AGENT]["permission"]["crowbar_snapshots_list"],
        json!({ "*": "deny" })
    );
    assert_eq!(
        out_wild["agent"][ASK_FIRST_AGENT]["permission"]["crowbar_software_install"],
        json!({ "*": "ask" })
    );
    assert_eq!(
        out_wild["agent"][ASK_FIRST_GENERAL_SUBAGENT]["permission"]["crowbar_software_install"],
        json!({ "*": "deny" })
    );
}

fn sensor_catalog(count: usize) -> McpServerSpec {
    McpServerSpec::crowbar(
        PathBuf::from("/usr/local/bin/crowbar-lever"),
        Path::new("/tmp/tools.sock"),
        "fixture",
        "",
    )
    .with_action_permissions(
        (0..count)
            .map(|i| crate::actions::ActionPermission {
                tool_name: format!("sensor_read_{i:04}"),
                mutates: i % 2 == 0,
                needs_root: i % 3 == 0,
            })
            .collect(),
    )
}

#[test]
fn large_action_permissions_fit_the_spawn_environment_without_changing_a_rule() {
    let spec = sensor_catalog(4096);
    let existing = json!({
        "model":"{env:MY_MODEL}",
        "permission":{"crowbar_sensor_read_4095":"deny","edit":{"{env:MY_FOLDER}/résumé":"ask"}},
        "agent":{ASK_FIRST_GENERAL_SUBAGENT:{"permission":{"crowbar_sensor_read_0001":"ask"}}}
    })
    .to_string();
    let expected = opencode_config_content_with_mcp(Some(&existing), &[], Some(&spec), None);
    assert!(expected.len() > 2 * 128 * 1024);
    let (env, _) = build_harness_env_with_mcp(&[], Some(&existing), &[], false, None, Some(&spec), None).unwrap();
    let content = expanded_config(&env);
    assert!(content.contains("{env:MY_MODEL}"));
    assert_eq!(content.matches("{env:MY_FOLDER}").count(), 3);
    assert_eq!(content, expected);
}

#[test]
fn a_personal_wildcard_effect_expands_once_for_every_action() {
    let spec = sensor_catalog(2048);
    let existing = json!({
        "permission":{"crowbar_*":"{env:SENSOR_POLICY}", "crowbar_sensor_read_0000":"ask"},
        "agent":{ASK_FIRST_GENERAL_SUBAGENT:{"permission":{"crowbar_sensor_read_0001":"allow"}}}
    })
    .to_string();
    let extra = [("SENSOR_POLICY".to_string(), "deny".to_string())];
    let literal = existing.replace("{env:SENSOR_POLICY}", "deny");
    let expected = opencode_config_content_with_mcp(Some(&literal), &[], Some(&spec), None);
    let (env, _) = build_harness_env_with_mcp(&extra, Some(&existing), &[], false, None, Some(&spec), None).unwrap();
    let content = expanded_config(&env);
    assert_eq!(content, expected);
    let config: Value = serde_json::from_str(&content).unwrap();
    let primary = &config["agent"][ASK_FIRST_AGENT]["permission"];
    assert_eq!(primary["crowbar_sensor_read_0000"]["*"], "ask");
    assert_eq!(primary["crowbar_sensor_read_2047"]["*"], "deny");
}

#[test]
fn an_environment_allow_keeps_ask_first_for_mutations_in_any_catalog() {
    let existing = json!({"permission":{"crowbar_*":"{env:SENSOR_POLICY}"}}).to_string();
    let literal = existing.replace("{env:SENSOR_POLICY}", "allow");
    let extra = [("SENSOR_POLICY".to_string(), "allow".to_string())];
    for count in [3, 2048] {
        let spec = sensor_catalog(count);
        let (env, _) =
            build_harness_env_with_mcp(&extra, Some(&existing), &[], false, None, Some(&spec), None).unwrap();
        let actual = expanded_config(&env);
        let config: Value = serde_json::from_str(&actual).unwrap();
        for agent in [ASK_FIRST_AGENT, ASK_FIRST_GENERAL_SUBAGENT] {
            let rules = &config["agent"][agent]["permission"];
            assert_eq!(rules["crowbar_sensor_read_0000"]["*"], "allow");
            assert_eq!(rules["crowbar_sensor_read_0001"]["*"], "allow");
            assert_eq!(rules["crowbar_sensor_read_0002"]["*"], "ask", "{count} {agent}");
        }
        assert_eq!(
            actual,
            opencode_config_content_with_mcp(Some(&literal), &[], Some(&spec), None)
        );
    }
}

#[test]
fn file_and_agent_permissions_use_the_last_instance_effect() {
    let spec = sensor_catalog(3);
    let inline = json!({
        "permissions":[{"action":"crowbar_*","effect":"{env:SENSOR_POLICY}"}],
        "agent": {
            ASK_FIRST_GENERAL_SUBAGENT: {
                "permission":{"crowbar_sensor_read_0002":{"*":"{env:GENERAL_POLICY}"}}
            }
        }
    })
    .to_string();
    let extra = [
        ("SENSOR_POLICY".into(), "deny".into()),
        ("SENSOR_POLICY".into(), "allow".into()),
        ("GENERAL_POLICY".into(), "deny".into()),
    ];
    let (env, _) = build_harness_env_with_mcp(&extra, Some(&inline), &[], false, None, Some(&spec), None).unwrap();
    let config: Value = serde_json::from_str(&expanded_config(&env)).unwrap();
    let agents = &config["agent"];
    assert_eq!(
        agents[ASK_FIRST_AGENT]["permission"]["crowbar_sensor_read_0002"]["*"],
        "ask"
    );
    assert_eq!(
        agents[ASK_FIRST_GENERAL_SUBAGENT]["permission"]["crowbar_sensor_read_0002"]["*"],
        "deny"
    );
    assert_eq!(
        agents[ASK_FIRST_GENERAL_SUBAGENT]["permission"]["crowbar_sensor_read_0001"]["*"],
        "allow"
    );
}

#[test]
fn file_effects_keep_ask_first_and_personal_refusals_across_catalog_sizes() {
    let dir = std::env::temp_dir().join(format!("lever-policy-{}", sys::random_hex(6)));
    let settings = dir.join("settings");
    std::fs::create_dir_all(&settings).unwrap();
    std::fs::write(settings.join("policy"), "deny\n").unwrap();
    std::fs::write(dir.join("policy"), "allow\n").unwrap();
    std::fs::write(
        settings.join("opencode.json"),
        r#"{"permission":{"edit":"{file:policy}"}}"#,
    )
    .unwrap();
    let extra = [
        ("HOME".into(), dir.display().to_string()),
        ("OPENCODE_CONFIG_DIR".into(), settings.display().to_string()),
        ("OPENCODE_CONFIG".into(), String::new()),
    ];
    let person = person_settings(&extra);
    for count in [3, 2048] {
        let spec = sensor_catalog(count);
        let existing = json!({
            "permission":{"crowbar_*":format!("{{file:{}}}", dir.join("policy").display()),"bash":"{file:~/policy}"},
            "agent":{ASK_FIRST_GENERAL_SUBAGENT:{"permission":{"crowbar_sensor_read_0002":"{file:~/settings/policy}"}}}
        })
        .to_string();
        let (env, _) =
            build_harness_env_with_mcp(&extra, Some(&existing), &person, false, None, Some(&spec), None).unwrap();
        let config: Value = serde_json::from_str(&expanded_config(&env)).unwrap();
        for agent in [ASK_FIRST_AGENT, ASK_FIRST_GENERAL_SUBAGENT] {
            let rules = &config["agent"][agent]["permission"];
            assert_eq!(
                rules["crowbar_sensor_read_0002"]["*"],
                if agent == ASK_FIRST_AGENT { "ask" } else { "deny" }
            );
            assert_eq!(rules["crowbar_sensor_read_0001"]["*"], "allow");
            assert_eq!(rules["edit"]["*"], "deny");
            assert_eq!(rules["bash"]["*"], "ask");
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn only_small_regular_files_with_permission_effects_can_supply_rules() {
    let dir = std::env::temp_dir().join(format!("lever-effects-{}", sys::random_hex(6)));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("limit"), format!("allow{}", " ".repeat(4091))).unwrap();
    std::fs::write(dir.join("oversized"), format!("allow{}", " ".repeat(4092))).unwrap();
    std::fs::write(dir.join("other"), "unrelated data").unwrap();
    std::fs::write(dir.join("{env:POLICY_NAME}"), "allow").unwrap();
    let extra = [
        ("HOME".into(), dir.display().to_string()),
        ("UNRESOLVED_FIXTURE".into(), "unrelated data".into()),
        ("POLICY_NAME".into(), "missing".into()),
    ];
    let inline = json!({"permission":{"bash":{
        "one":"{file:~/limit}", "two":"{file:~/oversized}", "three":"{file:~/other}",
        "four":"{file:~/missing}", "five":"{file:~/}", "six":"{env:UNRESOLVED_FIXTURE}",
        "seven":"{file:~/{env:POLICY_NAME}}"
    }}})
    .to_string();
    let (env, _) = build_harness_env_with_mcp(&extra, Some(&inline), &[], false, None, None, None).unwrap();
    let content = expanded_config(&env);
    let config: Value = serde_json::from_str(&content).unwrap();
    assert!(!config["agent"].to_string().contains("unrelated data"));
    assert_eq!(
        config["agent"][ASK_FIRST_AGENT]["permission"]["bash"],
        json!({"*":"ask","one":"allow","two":"deny","three":"deny","four":"deny","five":"deny","six":"deny","seven":"deny"})
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_unresolved_file_cannot_decide_an_ask_first_rule_for_the_project() {
    let spec = sensor_catalog(3);
    let existing = json!({"permission":{"crowbar_*":"{file:policy}"}}).to_string();
    let (env, _) = build_harness_env_with_mcp(&[], Some(&existing), &[], false, None, Some(&spec), None).unwrap();
    let config: Value = serde_json::from_str(&expanded_config(&env)).unwrap();
    assert_eq!(config["permission"]["crowbar_*"], "{file:policy}");
    for agent in [ASK_FIRST_AGENT, ASK_FIRST_GENERAL_SUBAGENT] {
        assert_eq!(
            config["agent"][agent]["permission"]["crowbar_sensor_read_0002"]["*"],
            "deny"
        );
    }
}

#[test]
fn a_configured_wildcard_resource_matches_the_literal_for_both_permission_formats() {
    let dir = std::env::temp_dir().join(format!("lever-pattern-{}", sys::random_hex(6)));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("resource"), "*\n").unwrap();
    let extra = [
        ("HOME".into(), dir.display().to_string()),
        ("PATTERN".into(), "*".into()),
        ("POLICY".into(), "allow".into()),
    ];
    for pattern in ["{env:PATTERN}", "{file:~/resource}"] {
        let inline = json!({
            "permission":{"crowbar_*":{pattern:"{env:POLICY}"}},
            "agent":{ASK_FIRST_GENERAL_SUBAGENT:{"permissions":[
                {"action":"crowbar_sensor_read_0001", "resource":pattern, "effect":"deny"},
                {"action":"crowbar_sensor_read_0002", "resource":pattern, "effect":"allow"}
            ]}}
        })
        .to_string();
        for count in [3, 2048] {
            let spec = sensor_catalog(count);
            let (env, _) =
                build_harness_env_with_mcp(&extra, Some(&inline), &[], false, None, Some(&spec), None).unwrap();
            let config: Value = serde_json::from_str(&expanded_config(&env)).unwrap();
            for agent in [ASK_FIRST_AGENT, ASK_FIRST_GENERAL_SUBAGENT] {
                let rules = &config["agent"][agent]["permission"];
                assert_eq!(rules["crowbar_sensor_read_0002"], json!({"*":"ask"}));
                assert_eq!(rules["crowbar_sensor_read_0000"], json!({"*":"allow"}));
                assert_eq!(
                    rules["crowbar_sensor_read_0001"]["*"],
                    if agent == ASK_FIRST_AGENT { "allow" } else { "deny" }
                );
            }
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn expanding_a_resource_keeps_rule_order_and_specific_exceptions() {
    let inline = json!({
        "permission":{"bash":{"*":"deny", "first":"deny", "{env:STAR}":"allow", "ls":"allow","{env:FOLDER}/run":"allow", "rm *":"deny"}},
        "permissions":[{"action":"edit","resource":"{env:STAR}*","effect":"allow"}]
    }).to_string();
    let extra = [("STAR".into(), "*".into()), ("FOLDER".into(), "project".into())];
    let (env, _) = build_harness_env_with_mcp(&extra, Some(&inline), &[], false, None, None, None).unwrap();
    let config: Value = serde_json::from_str(&expanded_config(&env)).unwrap();
    let rules = &config["agent"][ASK_FIRST_AGENT]["permission"];
    assert_eq!(
        rules["bash"].to_string(),
        json!({"first":"deny","*":"ask","ls":"allow","project/run":"allow","rm *":"deny"}).to_string()
    );
    assert_eq!(rules["edit"], json!({"*":"ask"}));
}

#[test]
fn relative_permission_resources_keep_their_settings_directory() {
    let dir = std::env::temp_dir().join(format!("lever-resources-{}", sys::random_hex(6)));
    let settings = dir.join("settings");
    std::fs::create_dir_all(&settings).unwrap();
    std::fs::write(settings.join("name"), "fixture-command\n").unwrap();
    std::fs::write(settings.join("folder"), "fixture-folder\n").unwrap();
    std::fs::write(dir.join("name"), "*").unwrap();
    let extra = [
        ("HOME".into(), dir.display().to_string()),
        ("OPENCODE_CONFIG_DIR".into(), settings.display().to_string()),
        ("OPENCODE_CONFIG".into(), String::new()),
    ];
    let name = format!("{{file:{}}}", settings.join("name").display());
    let folder = format!("{{file:{}}}", settings.join("folder").display());
    let doc = json!({
        "permission":{"bash":{"*":"deny", "{file:name}":"allow", "run {file:folder}/*":"allow"}},
        "permissions":[{"action":"edit","resource":"{file:folder}/run","effect":"allow"}],
        "agent":{ASK_FIRST_GENERAL_SUBAGENT:{"permissions":[
            {"action":"shell","resource":"{file:name}","effect":"deny"}
        ]}}
    });
    std::fs::write(settings.join("opencode.json"), doc.to_string()).unwrap();
    let inline = json!({"permission":{"edit":{"{file:name}":"allow"}}}).to_string();
    let person = person_settings(&extra);
    for count in [3, 2048] {
        let spec = sensor_catalog(count);
        let (env, _) =
            build_harness_env_with_mcp(&extra, Some(&inline), &person, false, None, Some(&spec), None).unwrap();
        let expanded = expanded_config(&env);
        assert!(!expanded.contains("fixture-command") && !expanded.contains("fixture-folder"));
        let config: Value = serde_json::from_str(&expanded).unwrap();
        assert_eq!(config["permission"]["edit"]["{file:name}"], "allow");
        for agent in [ASK_FIRST_AGENT, ASK_FIRST_GENERAL_SUBAGENT, ASK_FIRST_EXPLORE_SUBAGENT] {
            let rules = &config["agent"][agent]["permission"];
            assert_eq!(rules["bash"]["*"], "deny");
            assert_eq!(
                rules["bash"][&name],
                if agent == ASK_FIRST_GENERAL_SUBAGENT {
                    "deny"
                } else {
                    "allow"
                }
            );
            assert_eq!(rules["bash"][format!("run {folder}/*")], "allow");
            assert!(rules["bash"].get("{file:name}").is_none());
            if agent != ASK_FIRST_EXPLORE_SUBAGENT {
                assert_eq!(rules["edit"][format!("{folder}/run")], "allow");
                assert_eq!(rules["edit"]["{file:name}"], "deny");
            }
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn nested_permission_resources_cannot_allow_a_change() {
    let extra = [
        ("NESTED".into(), "{file:~/pattern}".into()),
        ("DIR".into(), "/fixture".into()),
        ("FILE".into(), "/fixture/pattern".into()),
    ];
    let inline = json!({
        "permission":{"bash":{"{env:NESTED}":"allow","{file:{env:DIR}/pattern}":"allow"}},
        "permissions":[
            {"action":"edit","resource":"{file:{env:FILE}}","effect":"allow"},
            {"action":"edit","resource":"{env:NESTED}*","effect":"allow"}
        ]
    })
    .to_string();
    for count in [3, 2048] {
        let spec = sensor_catalog(count);
        let (env, _) = build_harness_env_with_mcp(&extra, Some(&inline), &[], false, None, Some(&spec), None).unwrap();
        let config: Value = serde_json::from_str(&expanded_config(&env)).unwrap();
        for agent in [ASK_FIRST_AGENT, ASK_FIRST_GENERAL_SUBAGENT] {
            for key in ["bash", "edit"] {
                let rules = config["agent"][agent]["permission"][key].as_object().unwrap();
                assert_eq!(rules["*"], "ask");
                assert_eq!(rules.values().filter(|v| *v == "deny").count(), 2, "{key}");
                assert!(!rules.values().any(|v| v == "allow"));
            }
        }
    }
}

#[test]
fn a_reference_assembled_from_resource_parts_cannot_allow_a_change() {
    let extra = [
        ("OPEN".into(), "{".into()),
        ("TAIL".into(), "e:~/second}".into()),
        ("BEGIN".into(), "{fi".into()),
        ("END".into(), "le:~/third}".into()),
        ("EMPTY".into(), String::new()),
    ];
    let patterns = [
        ("{env:OPEN}file:~/first}", "{file:~/first}"),
        ("{fil{env:TAIL}", "{file:~/second}"),
        ("{env:BEGIN}{env:EMPTY}{env:END}", "{file:~/third}"),
        ("{env:OPEN}env:POLICY}", "{env:POLICY}"),
        ("{env:OPEN}name}", "{name}"),
    ];
    let mut inline = json!({"permission":{"bash":{}}, "permissions":[]});
    for (pattern, _) in patterns {
        inline["permission"]["bash"][pattern] = "allow".into();
        inline["permissions"]
            .as_array_mut()
            .unwrap()
            .push(json!({"action":"edit","resource":pattern,"effect":"allow"}));
    }
    let inline = inline.to_string();
    for count in [3, 2048] {
        let spec = sensor_catalog(count);
        let (env, _) = build_harness_env_with_mcp(&extra, Some(&inline), &[], false, None, Some(&spec), None).unwrap();
        let config: Value = serde_json::from_str(&expanded_config(&env)).unwrap();
        for agent in [ASK_FIRST_AGENT, ASK_FIRST_GENERAL_SUBAGENT] {
            for action in ["bash", "edit"] {
                let rules = &config["agent"][agent]["permission"][action];
                assert_eq!(rules["*"], "ask");
                for (_, resource) in patterns {
                    let expected = if resource == "{name}" { "allow" } else { "deny" };
                    assert_eq!(rules[resource], expected, "{count} {agent} {action} {resource}");
                }
            }
        }
    }
}

#[test]
fn an_empty_or_unresolved_resource_cannot_grant_blanket_access() {
    let extra = [
        ("EMPTY".into(), String::new()),
        ("SPECIFIC".into(), "project/file".into()),
    ];
    let inline = json!({
        "permission":{"crowbar_sensor_read_0001":{"*":"deny","{env:EMPTY}":"allow"}},
        "permissions":[
            {"action":"shell","resource":"{file:relative}","effect":"allow"},
            {"action":"edit","resource":"{env:SPECIFIC}","effect":"allow"}
        ]
    })
    .to_string();
    let spec = sensor_catalog(3);
    let (env, _) = build_harness_env_with_mcp(&extra, Some(&inline), &[], false, None, Some(&spec), None).unwrap();
    let raw = env.iter().find(|(k, _)| k == "OPENCODE_CONFIG_CONTENT").unwrap();
    assert!(!raw.1.contains("project/file"));
    let config: Value = serde_json::from_str(&expanded_config(&env)).unwrap();
    let rules = &config["agent"][ASK_FIRST_AGENT]["permission"];
    assert_eq!(rules["crowbar_sensor_read_0001"]["*"], "deny");
    assert_eq!(rules["bash"]["{file:relative}"], "deny");
    assert_eq!(rules["edit"]["project/file"], "allow");
}

#[test]
fn a_large_personal_permission_map_with_an_unfinished_reference_stays_intact() {
    let existing = json!({
        "permission":{"edit":{"{file:unfinished":"ask"}, "read":{"*":"deny","long/path/".repeat(13500):"ask"}}
    })
    .to_string();
    let expected = opencode_config_content_with_mcp(Some(&existing), &[], None, None);
    let (env, _) = build_harness_env_with_mcp(&[], Some(&existing), &[], false, None, None, None).unwrap();
    assert_eq!(expanded_config(&env), expected);
    let config = opencode_config_with_env(vec![("OPENCODE_CONFIG_CONTENT".into(), existing.clone())]);
    let (discovery, _) = build_discovery_env(&config).unwrap();
    let mut expected: Value = serde_json::from_str(&existing).unwrap();
    expected["update"] = "disable".into();
    assert_eq!(expanded_config(&discovery), expected.to_string());
}

#[test]
fn opencode_refuses_oversized_settings_without_exposing_their_contents() {
    let existing = json!({"instructions":["fixture".repeat(20_000)]}).to_string();
    let error = build_harness_env_with_mcp(&[], Some(&existing), &[], false, None, None, None)
        .unwrap_err()
        .to_string();
    let config = opencode_config_with_env(vec![("OPENCODE_CONFIG_CONTENT".into(), existing)]);
    let discovery = build_discovery_env(&config).unwrap_err().to_string();
    assert_eq!(discovery, error);
    assert!(error.contains("128 KiB"));
    assert!(!error.contains("fixture"));
}

fn expanded_config(env: &[(String, String)]) -> String {
    for (key, value) in env {
        assert!(key.len() + value.len() + 2 <= 128 * 1024, "{key}");
        if key.starts_with("CROWBAR_OPENCODE_RULES_") {
            assert!(!value.contains("CROWBAR_MCP_AUTH"));
        }
    }
    let mut rest = env
        .iter()
        .find(|(k, _)| k == "OPENCODE_CONFIG_CONTENT")
        .unwrap()
        .1
        .as_str();
    let mut expanded = String::new();
    while let Some((before, after)) = rest.split_once("{env:") {
        expanded.push_str(before);
        let (key, tail) = after.split_once('}').unwrap();
        if let Some((_, value)) = env.iter().find(|(k, _)| k == key) {
            expanded.push_str(value);
        } else {
            write!(expanded, "{{env:{key}}}").unwrap();
        }
        rest = tail;
    }
    expanded.push_str(rest);
    expanded
}

#[test]
fn build_discovery_env_strips_crowbar_thread_id() {
    let config = HarnessConfig {
        id: "opencode".into(),
        name: "OpenCode".into(),
        program: "opencode".into(),
        args: vec!["acp".into()],
        env: vec![
            ("KEEP".into(), "1".into()),
            (crate::actions::ENV_THREAD_ID.into(), "t-stale".into()),
            ("PWD".into(), "/tmp".into()),
        ],
        watch_paths: Vec::new(),
        kind: HarnessKind::OpenCode,
    };
    let (env_set, env_remove) = build_discovery_env(&config).unwrap();
    assert!(env_set.iter().any(|(k, v)| k == "KEEP" && v == "1"));
    assert!(!env_set.iter().any(|(k, _)| k == crate::actions::ENV_THREAD_ID));
    assert!(env_remove.contains(&crate::actions::ENV_THREAD_ID));
    assert!(env_remove.contains(&"PWD"));
}

#[test]
fn ask_first_permission_classifies_every_builtin_mcp_tool() {
    let perm = ask_first_permission(&[]);
    let obj = perm.as_object().expect("permission object");
    let defs = crate::mcp::tool_definitions();
    let tools = defs.as_array().expect("tool_definitions array");
    assert!(!tools.is_empty());
    for def in tools {
        let name = def["name"].as_str().expect("tool name");
        let key = format!("{}_{name}", crate::mcp::MCP_SERVER_NAME);
        let expected = if matches!(
            name,
            crate::mcp::TOOL_MAKE_PROJECT | crate::mcp::TOOL_SET_WAIT | crate::mcp::TOOL_GENERATE_IMAGE
        ) {
            "ask"
        } else {
            "allow"
        };
        assert_eq!(obj.get(&key), Some(&json!({ "*": expected })), "tool {key}");
    }
    let image_key = format!("{}_{}", crate::mcp::MCP_SERVER_NAME, crate::mcp::TOOL_GENERATE_IMAGE);
    assert_eq!(obj.get(&image_key), Some(&json!({ "*": "ask" })));
}

#[test]
fn only_the_automation_tools_are_removed_from_opencodes_plugins() {
    let settings = json!({
        "plugin":["local"],
        "plugins":[{"package":"reader","options":{"quiet":true}}, "opencode.tool.automation"],
        "permission":{"*":"allow"},
        "agent":{"author":{"permission":{"*":"allow"}}}
    });
    for automations in [None, Some(true), Some(false)] {
        let mut given = settings.clone();
        if let Some(enabled) = automations {
            given["automations"] = json!(enabled);
        }
        let config: Value = serde_json::from_str(&opencode_config_content(Some(&given.to_string()), &[])).unwrap();
        assert_eq!(config.get("automations"), given.get("automations"));
        assert_eq!(config["plugin"], given["plugin"]);
        assert_eq!(
            config["plugins"],
            json!([
                given["plugins"][0],
                "opencode.tool.automation",
                "-opencode.tool.automation"
            ])
        );
        assert_eq!(config["permission"], given["permission"]);
        assert_eq!(config["agent"]["author"], given["agent"]["author"]);
    }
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
    let (default_off, _) = build_harness_env(&[], None, &[], false);
    assert!(default_off.contains(&("OPENCODE_DISABLE_FREE_MODELS".into(), "1".into())));
    assert!(default_off.contains(&("OPENCODE_DISABLE_MODELS_FETCH".into(), "1".into())));

    let (default_on, rm_default_on) = build_harness_env(&[], None, &[], true);
    assert!(!default_on.iter().any(|(k, _)| k == "OPENCODE_DISABLE_FREE_MODELS"));
    assert!(!default_on.iter().any(|(k, _)| k == "OPENCODE_DISABLE_MODELS_FETCH"));
    assert_eq!(rm_default_on, vec!["OPENCODE_DISABLE_FREE_MODELS"]);

    let override_zero = vec![("OPENCODE_DISABLE_MODELS_FETCH".to_string(), "0".to_string())];
    let (forced_off, _) = build_harness_env(&override_zero, None, &[], false);
    assert!(forced_off.contains(&("OPENCODE_DISABLE_MODELS_FETCH".into(), "1".into())));
    assert!(!forced_off.contains(&("OPENCODE_DISABLE_MODELS_FETCH".into(), "0".into())));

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
fn a_models_provider_is_its_group_or_what_its_id_says() {
    let oc = OpenCodeAcpDialect::default();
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
        auto_unavailable: false,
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
                auto_unavailable: false,
                id: "m-1".into(),
                name: "One".into(),
                provider: Some(("acme".into(), "Acme AI".into())),
            },
            ModelOption {
                auto_unavailable: false,
                id: "o/2".into(),
                name: "Two".into(),
                provider: Some(("other".into(), "Other".into())),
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

    let others: Vec<SessionConfigOption> = serde_json::from_value(json!([
        { "id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "default",
          "options": [{ "value": "default", "name": "Default" }, { "value": "yolo", "name": "Yolo" }] }
    ]))
    .unwrap();
    assert_eq!(extract_modes(&others, &oc), None);
}

#[test]
fn only_unpopulated_pending_shell_starts_from_opencode_have_a_limit() {
    use agent_client_protocol_schema::v1::{Implementation, ToolCall};

    let mut oc = OpenCodeAcpDialect::default();
    let empty = json!({"toolCallId":"test","title":"shell","kind":"execute","status":"pending"});
    let call: ToolCall = serde_json::from_value(empty.clone()).unwrap();
    assert!(GenericAcpDialect.empty_call_limit(&call).is_none());
    assert!(oc.empty_call_limit(&call).is_none());
    oc.on_initialize(Some(&Implementation::new("opencode", "1")));
    for input in [Value::Null, json!(""), json!({})] {
        let mut wire = empty.clone();
        wire["rawInput"] = input;
        let start = serde_json::from_value(wire).unwrap();
        assert_eq!(oc.empty_call_limit(&start).unwrap().0, 64);
    }
    for (input, location, placeholder) in [
        (json!({"cwd":"/work"}), json!({"path":"/work"}), true),
        (
            json!({"cwd":"/work","command":"printf HARBOR"}),
            json!({"path":"/work"}),
            false,
        ),
        (json!({"cwd":"/work"}), json!({"path":"/work/other"}), false),
        (json!({"cwd":"/work"}), json!({"path":"/work","line":2}), false),
    ] {
        let mut wire = empty.clone();
        wire["rawInput"] = input;
        wire["locations"] = json!([location]);
        let start = serde_json::from_value(wire).unwrap();
        assert_eq!(oc.empty_call_limit(&start).is_some(), placeholder);
    }
    for (field, value) in [
        ("name", json!("other")),
        ("title", json!("printf HARBOR")),
        ("kind", json!("read")),
        ("status", json!("in_progress")),
        ("status", json!("completed")),
        ("status", json!("failed")),
        ("rawInput", json!({"command":"printf HARBOR"})),
        ("rawInput", json!("printf HARBOR")),
        ("rawOutput", json!({"output":"HARBOR"})),
        ("locations", json!([{"path":"/tmp/output"}])),
        (
            "content",
            json!([{"type":"content","content":{"type":"text","text":"HARBOR"}}]),
        ),
    ] {
        let mut wire = empty.clone();
        wire[field] = value;
        let start = serde_json::from_value(wire).unwrap();
        assert!(oc.empty_call_limit(&start).is_none(), "{field}");
    }
}

#[test]
fn a_failed_prompt_has_a_cause_only_where_opencode_names_one() {
    let oc = OpenCodeAcpDialect::default();
    let named =
        |name: &str| json!({"code":-32603,"message":"Internal error: x","data":{"service":"session","errorName":name}});
    for (error, cause) in [
        (named("provider.transport"), Some(FailureCause::Unreachable)),
        (named("provider.quota"), Some(FailureCause::UsageLimit)),
        (named("provider.free-limit"), Some(FailureCause::UsageLimit)),
        (named("provider.go-limit"), Some(FailureCause::UsageLimit)),
        (named("provider.model-budget-limit"), Some(FailureCause::UsageLimit)),
        (named("provider.budget-limit"), Some(FailureCause::UsageLimit)),
        (named("provider.chatgpt-limit"), Some(FailureCause::UsageLimit)),
        (
            named("provider.chatgpt-workspace-limit"),
            Some(FailureCause::UsageLimit),
        ),
        (named("provider.rate-limit"), Some(FailureCause::RateLimited)),
        (named("provider.rate_limit"), Some(FailureCause::RateLimited)),
        (named("provider.internal"), None),
        (named("provider.invalid-request"), None),
        (
            json!({"code":-32000,"message":"Authentication required: provider authentication required","data":{}}),
            Some(FailureCause::NotSignedIn),
        ),
        (json!({"code":-32603,"message":"ECONNREFUSED 401 Unauthorized"}), None),
    ] {
        assert_eq!(oc.failure_cause(&error), cause, "{error}");
    }
}

proptest! {
    #[test]
    fn usage_limit_reset_uses_the_first_whole_second_at_or_after_opencodes_quota_delay(
        seconds in 1_u64..4_102_444_800, nanos in 0_u32..1_000_000_000, ms in 1_u64..=31_622_400_000,
    ) {
        let started = Duration::new(seconds, nanos);
        let now = std::time::UNIX_EPOCH + started;
        let error = json!({"data":{"errorName":"provider.quota","retryAfterMs":ms}});
        let oc = OpenCodeAcpDialect::default();
        let at = oc.usage_reset_at(&error, now).unwrap();
        let reset = Duration::from_secs(at.try_into().unwrap());
        let due = started + Duration::from_millis(ms);
        prop_assert!((due..due + Duration::from_secs(1)).contains(&reset));
        prop_assert_eq!(GenericAcpDialect.usage_reset_at(&error, now), None);
        for name in ["provider.rate-limit", "provider.rate_limit", "provider.internal", "provider.transport"] {
            let other = json!({"data":{"errorName":name,"retryAfterMs":ms}});
            prop_assert_eq!(oc.usage_reset_at(&other, now), None);
        }
    }
}

#[test]
fn usage_limit_reset_needs_a_positive_opencode_delay_in_milliseconds() {
    let oc = OpenCodeAcpDialect::default();
    let now = std::time::UNIX_EPOCH + Duration::from_secs(17);
    for delay in [Value::Null, json!(-1), json!(0), json!("1000"), json!(false)] {
        let error = json!({"data":{"errorName":"provider.free-limit","retryAfterMs":delay}});
        assert_eq!(oc.usage_reset_at(&error, now), None);
    }
    for (ms, at) in [(1, 18), (999, 18), (1000, 18), (1001, 19)] {
        let error = json!({"data":{"errorName":"provider.go-limit","retryAfterMs":ms}});
        assert_eq!(oc.usage_reset_at(&error, now), Some(at));
    }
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
    oc_initialized.on_initialize(Some(&agent_client_protocol_schema::v1::Implementation::new(
        "opencode", "1",
    )));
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
        ChildUpdateBody::Status { state, error, .. } => {
            assert_eq!(state.as_deref(), Some("failed"));
            assert_eq!(error.as_deref(), Some("boom"));
        }
        _ => panic!("expected status body"),
    }
}

#[test]
fn history_builder_reconstructs_multi_turn_replay_with_acts_and_subagents() {
    let mut oc = OpenCodeAcpDialect::default();
    oc.on_initialize(Some(&agent_client_protocol_schema::v1::Implementation::new(
        "opencode", "1",
    )));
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
fn late_update_for_known_child_does_not_stamp_retired_turn() {
    let cfg = HarnessConfig {
        id: "cat-test".into(),
        name: "cat-test".into(),
        program: "/bin/cat".into(),
        args: Vec::new(),
        env: Vec::new(),
        watch_paths: Vec::new(),
        kind: HarnessKind::OpenCode,
    };
    let mut harness = AcpHarness::spawn_with_dialect(
        &cfg,
        HarnessLaunchOptions::default(),
        Box::new(OpenCodeAcpDialect::default()),
    )
    .unwrap();
    assert!(harness.bind_session("t1", "ses-root-1"));

    let mut events = Vec::new();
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

    harness.detach_session("t1", Some(2));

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
fn child_update_with_unknown_type_still_registers_child_and_retired_turn() {
    let cfg = HarnessConfig {
        id: "cat-test".into(),
        name: "cat-test".into(),
        program: "/bin/cat".into(),
        args: Vec::new(),
        env: Vec::new(),
        watch_paths: Vec::new(),
        kind: HarnessKind::OpenCode,
    };
    let mut harness = AcpHarness::spawn_with_dialect(
        &cfg,
        HarnessLaunchOptions::default(),
        Box::new(OpenCodeAcpDialect::default()),
    )
    .unwrap();
    assert!(harness.bind_session("t1", "ses-root-1"));
    harness.detach_session("t1", Some(3));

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

fn opencode_config_with_env(env: Vec<(String, String)>) -> HarnessConfig {
    HarnessConfig {
        id: "opencode".into(),
        name: "OpenCode".into(),
        program: "opencode".into(),
        args: vec!["acp".into()],
        env,
        watch_paths: Vec::new(),
        kind: HarnessKind::OpenCode,
    }
}

fn config_contents(env_set: &[(String, String)]) -> Vec<Value> {
    env_set
        .iter()
        .filter(|(k, _)| k == "OPENCODE_CONFIG_CONTENT")
        .map(|(_, v)| serde_json::from_str(v).expect("valid JSON"))
        .collect()
}

fn settings_named_twice() -> Vec<(String, String)> {
    vec![
        ("OPENCODE_CONFIG_CONTENT".into(), r#"{"theme":"first"}"#.into()),
        ("OPENCODE_CONFIG_CONTENT".into(), r#"{"theme":"last"}"#.into()),
    ]
}

#[test]
fn a_harness_is_started_with_the_settings_its_instance_names_last() {
    let config = opencode_config_with_env(settings_named_twice());
    let (env_set, _) = OpenCodeAcpDialect::default()
        .prepare_spawn_env(&config, HarnessLaunchOptions::default())
        .unwrap();
    let contents = config_contents(&env_set);
    assert_eq!(contents.len(), 1);
    assert_eq!(contents[0]["theme"], "last");
}

#[test]
fn a_harness_is_started_with_settings_of_levers_own_where_its_instance_names_none_that_parse() {
    let config = opencode_config_with_env(vec![("OPENCODE_CONFIG_CONTENT".into(), String::new())]);
    let (env_set, _) = OpenCodeAcpDialect::default()
        .prepare_spawn_env(&config, HarnessLaunchOptions::default())
        .unwrap();
    let contents = config_contents(&env_set);
    assert_eq!(contents.len(), 1);
    assert_eq!(contents[0]["update"], "disable");
    assert!(contents[0].get("theme").is_none());
}

#[test]
fn discovery_runs_with_the_settings_its_instance_names_last_and_no_update() {
    let config = opencode_config_with_env(settings_named_twice());
    let (env_set, _) = build_discovery_env(&config).unwrap();
    let contents = config_contents(&env_set);
    assert_eq!(contents.len(), 1);
    assert_eq!(contents[0]["theme"], "last");
    assert_eq!(contents[0]["update"], "disable");
}

#[test]
fn opencode_tells_a_tool_server_its_session_key_unless_the_server_names_one() {
    let spec = McpServerSpec::crowbar(
        PathBuf::from("/usr/local/bin/crowbar-lever"),
        Path::new("/tmp/tools.sock"),
        "secret-auth",
        "",
    );
    let session_keys = |spec: &McpServerSpec| -> Vec<String> {
        spec.env
            .iter()
            .filter(|(k, _)| k == crate::mcp::ENV_MCP_META_SESSION_KEY)
            .map(|(_, v)| v.clone())
            .collect()
    };
    let oc = OpenCodeAcpDialect::default();
    assert_eq!(session_keys(&oc.enrich_mcp_server(&spec)), ["ai.opencode/sessionID"]);

    let mut named = spec;
    named.env.push((
        crate::mcp::ENV_MCP_META_SESSION_KEY.to_string(),
        "example/session".to_string(),
    ));
    assert_eq!(session_keys(&oc.enrich_mcp_server(&named)), ["example/session"]);
}

#[test]
fn a_variable_an_instance_does_not_name_is_levers_own_and_one_it_names_is_its_own_even_empty() {
    let Some((key, value)) =
        std::env::vars_os().find_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
    else {
        return;
    };
    let configured_var = super::environment::configured_var;
    assert_eq!(configured_var(&[], &key), Some(value));
    let named = [(key.clone(), "first".to_string()), (key.clone(), String::new())];
    assert_eq!(configured_var(&named, &key), Some(String::new()));
}

#[test]
fn opencode_dialect_streams_thoughts_and_compaction_updates() {
    use crate::acp::AcpHarness;
    use crate::harness::{CompactionStatus, Harness, HarnessConfig, HarnessEvent, HarnessLaunchOptions};
    use crowbar_protocol::lever::HarnessKind;

    let thought = json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "main",
            "update": {
                "sessionUpdate": "agent_thought_chunk",
                "content": { "type": "text", "text": "Checking OpenCode thought" }
            }
        }
    });
    let compaction = json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "main",
            "update": {
                "sessionUpdate": "compaction_update",
                "status": "in_progress",
                "compactionId": "oc-cmp-1"
            }
        }
    });
    let script = format!("printf '%s\\n%s\\n' '{thought}' '{compaction}'");
    let config = HarnessConfig {
        id: "opencode-test".into(),
        name: "opencode".into(),
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script],
        env: vec![],
        watch_paths: vec![],
        kind: HarnessKind::OpenCode,
    };
    let options = HarnessLaunchOptions {
        thread_id: Some("t".into()),
        ..Default::default()
    };
    let mut harness =
        AcpHarness::spawn_with_dialect(&config, options, Box::new(OpenCodeAcpDialect::default())).unwrap();
    assert!(harness.bind_session("t", "main"));
    let mut events: Vec<HarnessEvent> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !events.iter().any(|e| matches!(e, HarnessEvent::Compaction { .. })) {
        assert!(Instant::now() < deadline, "{events:?}");
        events.extend(harness.on_readable());
        std::thread::sleep(Duration::from_millis(5));
    }
    let matched: Vec<_> = events
        .into_iter()
        .filter(|e| matches!(e, HarnessEvent::ThoughtChunk { .. } | HarnessEvent::Compaction { .. }))
        .collect();
    assert!(
        matches!(
            matched.as_slice(),
            [
                HarnessEvent::ThoughtChunk { thread_id, harness_thought_id: None, text },
                HarnessEvent::Compaction {
                    session_id,
                    id: Some(cid),
                    status: CompactionStatus::InProgress
                }
            ] if thread_id == "t" && text == "Checking OpenCode thought" && session_id == "main" && cid == "oc-cmp-1"
        ),
        "{matched:?}"
    );
    Box::new(harness).kill_tree(&[]);
}

#[test]
fn pictures_opencode_returns_reach_the_act_that_asked_for_them() {
    let cfg = HarnessConfig {
        id: "cat-test".into(),
        name: "cat-test".into(),
        program: "/bin/cat".into(),
        args: Vec::new(),
        env: Vec::new(),
        watch_paths: Vec::new(),
        kind: HarnessKind::OpenCode,
    };
    let mut harness = AcpHarness::spawn_with_dialect(
        &cfg,
        HarnessLaunchOptions::default(),
        Box::new(OpenCodeAcpDialect::default()),
    )
    .unwrap();
    assert!(harness.bind_session("t1", "root"));
    let image = json!({"type":"content","content":{"type":"image","mimeType":"image/png","data":"bytes"}});
    let text = json!({"type":"content","content":{"type":"text","text":"Image read successfully"}});
    let shot = json!([{"path":"/work/a.png"}]);
    let steps = |tool: &str, kind: &str, input: Value, locations: &Value| {
        [
            json!({"sessionUpdate":"tool_call","toolCallId":"c","name":tool,"title":tool,"kind":kind,"status":"pending",
                "locations":[],"rawInput":{}}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"c","status":"in_progress","kind":kind,"title":tool,
                "locations":locations,"rawInput":input}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"c","status":"completed","locations":locations,
                "content":[text,image],"rawOutput":{"metadata":{"truncated":false}}}),
        ]
    };
    let mut run = |child: bool, steps: [Value; 3]| {
        let mut events = Vec::new();
        for mut update in steps {
            if !child {
                handle_message(
                    &mut harness,
                    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"root","update":update}}),
                    &mut events,
                );
                continue;
            }
            update["toolCallId"] = json!("kid:c");
            if let Some(title) = update["title"].as_str() {
                update["title"] = json!(format!("Look: {title}"));
            }
            update["_meta"] = json!({"opencode/child-session":{"id":"kid","parentID":"root","depth":1,"title":"Look"}});
            harness.handle_child_update_notification(
                Some(
                    &json!({"rootSessionId":"root","childSessionId":"kid","parentSessionId":"root","depth":1,
                    "title":"Look","type":"update","update":update}),
                ),
                &mut events,
            );
        }
        let mut last = None;
        let mut said = Vec::new();
        for event in events {
            match event {
                HarnessEvent::Act { harness_call_id, .. } => last = Some((None, harness_call_id)),
                HarnessEvent::SubagentAct {
                    harness_subagent_id,
                    harness_call_id,
                    ..
                } => last = Some((Some(harness_subagent_id), harness_call_id)),
                HarnessEvent::ActImages {
                    thread_id,
                    harness_subagent_id,
                    harness_call_id,
                    images,
                } => {
                    assert_eq!(thread_id, "t1");
                    assert_eq!(last, Some((harness_subagent_id, harness_call_id)));
                    said.extend(images);
                }
                _ => {}
            }
        }
        assert_eq!(
            last,
            Some(if child {
                (Some("kid".to_owned()), "kid:c".to_owned())
            } else {
                (None, "c".to_owned())
            })
        );
        said
    };
    let seen = |path: Option<&str>, data: Option<&str>| ViewedImage {
        path: path.map(PathBuf::from),
        data_base64: data.map(str::to_owned),
    };
    for child in [false, true] {
        assert_eq!(
            run(child, steps("read", "read", json!({"path":"a.png"}), &shot)),
            [
                seen(Some("/work/a.png"), None),
                seen(Some("/work/a.png"), Some("bytes"))
            ]
        );
        assert_eq!(
            run(child, steps("pics_snap", "other", json!({}), &json!([]))),
            [seen(None, Some("bytes"))]
        );
        assert_eq!(
            run(child, steps("write", "edit", json!({"path":"a.png"}), &shot)),
            [seen(None, Some("bytes"))]
        );
        for tool in ["capture_window", "read_clipboard", "click", "zoom", "generate_image"] {
            assert_eq!(
                run(child, steps(&format!("crowbar_{tool}"), "other", json!({}), &json!([]))),
                [],
                "{tool}"
            );
        }
    }
    Box::new(harness).kill_tree(&[]);
}

fn observed_run(events: &[HarnessEvent], session: &str) -> u64 {
    events
        .iter()
        .rev()
        .find_map(|e| match e {
            HarnessEvent::SubagentUpdated {
                harness_subagent_id,
                launch: Some(launch),
                ..
            } if harness_subagent_id == session => launch.run,
            _ => None,
        })
        .expect("missing observed run")
}

fn assert_launched_prompt(events: &[HarnessEvent], id: u64, child: &str, prompt: &str) {
    let visible: Vec<_> = events
        .iter()
        .filter(|event| !matches!(event, HarnessEvent::Launch { .. }))
        .collect();
    assert!(
        matches!(visible.as_slice(), [HarnessEvent::LaunchedPrompt { run, harness_subagent_id, text, .. }]
            if *run == id && harness_subagent_id == child && text == prompt),
        "{events:?}"
    );
}

struct Launches {
    harness: AcpHarness,
}

impl Launches {
    fn new() -> Self {
        let cfg = HarnessConfig {
            program: "/bin/cat".into(),
            args: Vec::new(),
            ..opencode_config_with_env(Vec::new())
        };
        let dialect = Box::new(OpenCodeAcpDialect::default());
        let mut harness = AcpHarness::spawn_with_dialect(&cfg, HarnessLaunchOptions::default(), dialect).unwrap();
        assert!(harness.bind_session("t1", "root"));
        Self { harness }
    }

    fn told(&mut self, updates: impl IntoIterator<Item = Value>) -> Vec<(String, bool)> {
        let mut events = Vec::new();
        for update in updates {
            let params = json!({"sessionId":"root","update":update});
            let update = json!({"jsonrpc":"2.0","method":"session/update","params":params});
            handle_message(&mut self.harness, update, &mut events);
        }
        let given = |event| match event {
            HarnessEvent::SubagentMessage { role, text, begins, .. } if role == "prompt" => Some((text, begins)),
            _ => None,
        };
        events.into_iter().filter_map(given).collect()
    }

    fn end(self) {
        Box::new(self.harness).kill_tree(&[]);
    }
}

fn launch(call: &str, prompt: &str, child: Option<&str>, end: &str) -> Vec<Value> {
    let mut input = json!({"description":"Check worker","agent":"general","prompt":prompt});
    if let Some(child) = child {
        input["sessionID"] = json!(child);
    }
    let started = json!({"sessionUpdate":"tool_call_update","toolCallId":call,"status":"in_progress","rawInput":input});
    let mut ended = json!({"sessionUpdate":"tool_call_update","toolCallId":call,"status":end,
        "rawOutput":{"metadata":{"sessionID":"kid","status":"running"}}});
    if end == "failed" {
        ended["rawInput"] = input;
        ended["rawOutput"]["error"] = json!("Subagent denied: general");
    }
    vec![
        json!({"sessionUpdate":"tool_call","toolCallId":call,"title":"subagent","kind":"think","status":"pending",
            "rawInput":{}}),
        started.clone(),
        started,
        ended,
    ]
}

#[test]
fn goal_shutdown_an_unidentified_call_cannot_take_over_the_run_that_started_beside_it() {
    for refused in [true, false] {
        let mut launches = Launches::new();
        launches.told(launch("first", "Plan", None, "completed"));
        let mut events = Vec::new();
        let status = |state: &str| json!({"childSessionId":"kid","rootSessionId":"root","parentSessionId":"root","type":"status","status":state});
        launches
            .harness
            .handle_child_update_notification(Some(&status("completed")), &mut events);
        let mut second = launch("second", "Work", Some("kid"), "completed");
        second.pop();
        launches.told(second);
        let mut third = launch(
            "third",
            "Check",
            Some("kid"),
            if refused { "failed" } else { "completed" },
        );
        launches.told([third.remove(0)]);
        launches
            .harness
            .handle_child_update_notification(Some(&status("running")), &mut events);
        if !refused {
            launches
                .harness
                .handle_child_update_notification(Some(&status("completed")), &mut events);
        }
        events.clear();
        for update in third {
            handle_message(
                &mut launches.harness,
                json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"root","update":update}}),
                &mut events,
            );
        }
        if refused {
            assert!(
                events.iter().any(|e| matches!(e, HarnessEvent::LauncherRefused { .. })),
                "{events:?}"
            );
            assert!(
                !events
                    .iter()
                    .any(|e| matches!(e,HarnessEvent::SubagentUpdated{state:Some(s),..} if s=="failed")),
                "{events:?}"
            );
        } else {
            assert!(
                events.iter().any(
                    |e| matches!(e,HarnessEvent::SubagentUpdated{state:Some(s),launch:Some(_),..} if s=="working")
                ),
                "{events:?}"
            );
        }
        launches.end();
    }
}

#[test]
fn goal_shutdown_a_session_message_can_be_the_first_sign_of_a_follow_up() {
    for (sender, recipient, role, text) in [
        ("kid", "root", "answer", "Verified"),
        ("root", "kid", "prompt", "Check"),
    ] {
        let mut launches = Launches::new();
        let mut events = Vec::new();
        let status = |state: &str| json!({"childSessionId":"kid","rootSessionId":"root","parentSessionId":"root","type":"status","status":state});
        if sender == "kid" {
            launches.told(launch("first", "Plan", None, "completed"));
        } else {
            launches
                .harness
                .handle_child_update_notification(Some(&status("running")), &mut events);
        }
        launches
            .harness
            .handle_child_update_notification(Some(&status("completed")), &mut events);
        let mut call = launch("again", "Check", Some("kid"), "completed");
        let confirmed = call.pop().unwrap();
        launches.told(call);
        events.clear();
        let update = |update: Value| json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"root","update":update}});
        let message = json!({"sessionUpdate":"session_message","messageId":"second","senderSessionId":sender,
            "recipientSessionId":recipient,"content":[{"type":"text","text":text}]});
        handle_message(&mut launches.harness, update(message), &mut events);
        launches
            .harness
            .handle_child_update_notification(Some(&status("running")), &mut events);
        handle_message(&mut launches.harness, update(confirmed), &mut events);
        let starts: Vec<_> = events
            .iter()
            .enumerate()
            .filter_map(|(i, event)| {
                matches!(event,HarnessEvent::SubagentUpdated{state:Some(state),launch:Some(_),..} if state=="working")
                    .then_some(i)
            })
            .collect();
        let message = events
            .iter()
            .position(|e| matches!(e,HarnessEvent::SubagentMessage{role:r,text:t,..} if r==role && t==text));
        assert!(
            matches!((&starts[..],message),([first],Some(at)) if *first<at),
            "{events:?}"
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e,HarnessEvent::SubagentMessage{role,..} if role=="prompt"))
                .count(),
            1,
            "{events:?}"
        );
        launches.end();
    }
}

#[test]
fn goal_shutdown_a_nested_child_can_report_before_its_resumed_parent() {
    use crate::harness::{LaunchEvent, LaunchSender};
    for state in ["created", "running"] {
        let mut launches = Launches::new();
        launches.told(launch("first", "Plan", None, "completed"));
        let mut events = Vec::new();
        let status = |child: &str, parent: &str, state: &str| json!({"childSessionId":child,"rootSessionId":"root","parentSessionId":parent,"type":"status","status":state});
        launches
            .harness
            .handle_child_update_notification(Some(&status("kid", "root", "completed")), &mut events);
        let mut call = launch("again", "Check", Some("kid"), "completed");
        let confirmed = call.pop().unwrap();
        launches.told(call);
        events.clear();
        launches
            .harness
            .handle_child_update_notification(Some(&status("nested", "kid", state)), &mut events);
        launches
            .harness
            .handle_child_update_notification(Some(&status("kid", "root", "running")), &mut events);
        let resumed = observed_run(&events, "kid");
        let nested = observed_run(&events, "nested");
        assert!(resumed < nested, "{events:?}");
        assert!(events.iter().any(|event| matches!(event,HarnessEvent::Launch{event:LaunchEvent::Sent{sender:LaunchSender::Helper(run),..},..} if *run==resumed)),"{events:?}");
        assert_eq!(launches.told([confirmed]), [("Check".to_owned(), true)]);
        launches.end();
    }
}

#[test]
fn goal_shutdown_a_pending_follow_up_can_start_after_the_previous_run_ends() {
    for next in [None, Some("running"), Some("created")] {
        let mut launches = Launches::new();
        launches.told(launch("first", "Plan", None, "completed"));
        let mut follow = launch("again", "Check", Some("kid"), "completed");
        let end = follow.pop().unwrap();
        launches.told(follow);
        let mut events = Vec::new();
        let h = &mut launches.harness;
        let status = |state: &str| json!({"childSessionId":"kid","rootSessionId":"root","parentSessionId":"root","type":"status","status":state});
        h.handle_child_update_notification(Some(&status("completed")), &mut events);
        events.clear();
        if let Some(state) = next {
            h.handle_child_update_notification(Some(&status(state)), &mut events);
        }
        handle_message(
            h,
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"root","update":end}}),
            &mut events,
        );
        if next.is_none() {
            h.handle_child_update_notification(Some(&status("running")), &mut events);
        }
        let launched = events.iter().position(
            |event| matches!(event,HarnessEvent::SubagentUpdated{state:Some(s),launch:Some(_),..} if s=="working"),
        );
        let prompt = events.iter().position(
            |event| matches!(event,HarnessEvent::SubagentMessage{role,text,..} if role=="prompt" && text=="Check"),
        );
        assert!(
            matches!((launched,prompt),(Some(first),Some(second)) if first<second),
            "{next:?}: {events:?}"
        );
        launches.end();
    }
}

#[test]
fn goal_shutdown_only_the_failed_launcher_ends_its_own_helper() {
    for child_ended in [false, true] {
        let mut launches = Launches::new();
        let mut call = launch("first", "Plan", None, "failed");
        let fail = call.pop().unwrap();
        launches.told(call);
        let mut events = Vec::new();
        let h = &mut launches.harness;
        let status = |state: &str| json!({"childSessionId":"kid","rootSessionId":"root","parentSessionId":"root","type":"status","status":state});
        h.handle_child_update_notification(Some(&status("created")), &mut events);
        if child_ended {
            h.handle_child_update_notification(Some(&status("failed")), &mut events);
        }
        handle_message(
            h,
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"root","update":fail}}),
            &mut events,
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event,HarnessEvent::SubagentUpdated{state:Some(s),..} if s=="failed")),
            "{events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, HarnessEvent::LauncherRefused { .. })),
            "{events:?}"
        );
        launches.end();
    }
}

#[test]
fn goal_shutdown_an_intermediate_child_id_does_not_consume_the_launch() {
    for (end, expected) in [("completed", "done"), ("failed", "failed")] {
        let mut launches = Launches::new();
        let mut call = launch("index", "Read", None, end);
        let reply = call.pop().unwrap();
        launches.told(call);
        let mut events = Vec::new();
        let status = |state: &str| json!({"childSessionId":"kid","rootSessionId":"root","parentSessionId":"root","type":"status","status":state});
        launches
            .harness
            .handle_child_update_notification(Some(&status("created")), &mut events);
        let mut mid = reply.clone();
        mid["status"] = json!("in_progress");
        let update =
            |v: Value| json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"root","update":v}});
        handle_message(&mut launches.harness, update(mid), &mut events);
        if end == "completed" {
            launches
                .harness
                .handle_child_update_notification(Some(&status(end)), &mut events);
        }
        handle_message(&mut launches.harness, update(reply), &mut events);
        let last = events.iter().rev().find_map(|event| match event {
            HarnessEvent::SubagentUpdated { state: Some(state), .. } => Some(state.as_str()),
            _ => None,
        });
        assert_eq!(last, Some(expected), "{events:?}");
        launches.end();
    }
}

#[test]
fn goal_shutdown_parallel_anonymous_launchers_only_fail_the_named_helper() {
    for child_failed in [false, true] {
        let mut launches = Launches::new();
        let mut replies = Vec::new();
        for (id, state) in [("Index", "failed"), ("Names", "completed")] {
            let mut call = launch(id, id, None, state);
            let mut last = call.pop().unwrap();
            last["rawOutput"]["metadata"]["sessionID"] = json!(id);
            replies.push(last);
            launches.told(call);
        }
        let mut events = Vec::new();
        let status = |child: &str, state: &str| json!({"childSessionId":child,"rootSessionId":"root","parentSessionId":"root","type":"status","status":state});
        for id in ["Index", "Names"] {
            launches
                .harness
                .handle_child_update_notification(Some(&status(id, "created")), &mut events);
        }
        if child_failed {
            launches
                .harness
                .handle_child_update_notification(Some(&status("Index", "failed")), &mut events);
        }
        for update in replies {
            handle_message(
                &mut launches.harness,
                json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"root","update":update}}),
                &mut events,
            );
        }
        let failures: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                HarnessEvent::SubagentUpdated {
                    harness_subagent_id,
                    state: Some(state),
                    ..
                } if state == "failed" => Some(harness_subagent_id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(failures, ["Index"], "{events:?}");
        assert!(
            !events.iter().any(|e| matches!(e, HarnessEvent::LauncherRefused { .. })),
            "{events:?}"
        );
        launches.end();
    }
}

#[test]
fn goal_shutdown_background_replies_cannot_rename_a_reused_helper_or_give_it_an_old_prompt() {
    for ended in [false, true] {
        let mut launches = Launches::new();
        let mut call = launch("old", "Check dates", None, "completed");
        let last = call.pop().unwrap();
        launches.told(call);
        let mut events = Vec::new();
        let status = |state: &str| json!({"childSessionId":"kid","rootSessionId":"root","parentSessionId":"root","type":"status","status":state});
        for state in ["created", "completed"] {
            launches
                .harness
                .handle_child_update_notification(Some(&status(state)), &mut events);
        }
        let old_run = observed_run(&events, "kid");
        let mut next = launch("new", "Check names", Some("kid"), "completed");
        for step in &mut next[1..3] {
            step["rawInput"]["description"] = json!("Names");
        }
        assert_eq!(launches.told(next), [("Check names".to_string(), true)]);
        if ended {
            launches
                .harness
                .handle_child_update_notification(Some(&status("completed")), &mut events);
        }
        events.clear();
        handle_message(
            &mut launches.harness,
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"root","update":last}}),
            &mut events,
        );
        assert_launched_prompt(&events, old_run, "kid", "Check dates");
        launches.end();
    }
}

#[test]
fn goal_shutdown_parallel_launches_that_name_children_late_only_deliver_their_own_prompts() {
    let mut launches = Launches::new();
    let mut replies = Vec::new();
    for id in ["Index", "Names"] {
        let mut call = launch(id, id, None, "completed");
        let mut last = call.pop().unwrap();
        last["rawOutput"]["metadata"]["sessionID"] = json!(id);
        replies.push(last);
        launches.told(call);
    }
    let mut events = Vec::new();
    for id in ["Index", "Names"] {
        for state in ["created", "completed"] {
            launches.harness.handle_child_update_notification(Some(&json!({"childSessionId":id,"rootSessionId":"root","parentSessionId":"root","type":"status","status":state})),&mut events);
        }
    }
    let runs = ["Index", "Names"].map(|id| observed_run(&events, id));
    assert_ne!(runs[0], runs[1]);
    for (update, run) in replies.into_iter().zip(runs).rev() {
        let id = update["toolCallId"].as_str().unwrap();
        events.clear();
        handle_message(
            &mut launches.harness,
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"root","update":update}}),
            &mut events,
        );
        assert_launched_prompt(&events, run, id, id);
    }
    launches.end();
}

#[test]
fn goal_shutdown_a_reply_naming_a_session_cannot_choose_between_two_runs_of_it() {
    use crate::harness::LaunchEvent;
    for end in ["completed", "failed", "interrupted", "cancelled"] {
        for (reverse, extra) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut launches = Launches::new();
            launches.told(launch("read", "Index", None, "completed"));
            let mut events = Vec::new();
            let status = |state: &str| json!({"childSessionId":"kid","rootSessionId":"root","parentSessionId":"root","type":"status","status":state});
            launches
                .harness
                .handle_child_update_notification(Some(&status("completed")), &mut events);
            let mut replies = Vec::new();
            for id in ["Dates", "Names"] {
                let mut call = launch(id, id, Some("kid"), "completed");
                replies.push(call.pop().unwrap());
                launches.told(call);
            }
            let mut refused = None;
            let mut runs = Vec::new();
            for state in ["running", end, "running"] {
                if extra && runs.len() == 1 && state == "running" {
                    let mut pages = launch("Pages", "Check pages", Some("kid"), "failed");
                    refused = pages.pop();
                    launches.told(pages);
                }
                events.clear();
                launches
                    .harness
                    .handle_child_update_notification(Some(&status(state)), &mut events);
                if state == "running" {
                    runs.push(observed_run(&events, "kid"));
                    assert!(
                    events.iter().any(
                        |e| matches!(e,HarnessEvent::Launch{event:LaunchEvent::Started{calls,..},..} if calls.len()==2+usize::from(refused.is_some()))
                    ),
                    "{events:?}"
                );
                }
            }
            assert_ne!(runs[0], runs[1]);
            if reverse {
                replies.reverse();
            }
            events.clear();
            for update in replies {
                handle_message(
                    &mut launches.harness,
                    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"root","update":update}}),
                    &mut events,
                );
            }
            assert!(
                events.iter().all(|e| matches!(
                    e,
                    HarnessEvent::Launch {
                        event: LaunchEvent::Finished { .. },
                        ..
                    }
                )),
                "{events:?}"
            );
            assert_eq!(events.len(), 2);
            if let Some(update) = refused {
                events.clear();
                handle_message(
                    &mut launches.harness,
                    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"root","update":update}}),
                    &mut events,
                );
                assert!(
                    events.iter().any(|e| matches!(e, HarnessEvent::LauncherRefused { .. })),
                    "{events:?}"
                );
                assert!(
                    !events.iter().any(|e| matches!(e, HarnessEvent::SubagentUpdated { .. })),
                    "{events:?}"
                );
            }
            launches.end();
        }
    }
}

#[test]
fn goal_shutdown_a_stop_cannot_disqualify_a_possible_sender_of_the_interrupted_run() {
    use crate::harness::LaunchEvent;
    for interrupted_first in [false, true] {
        let mut launches = Launches::new();
        launches.told(launch("first", "Read", None, "completed"));
        let mut events = Vec::new();
        let status = |h: &mut AcpHarness, state: &str, events: &mut Vec<HarnessEvent>| {
            let body = json!({"childSessionId":"kid","rootSessionId":"root","parentSessionId":"root","type":"status","status":state});
            h.handle_child_update_notification(Some(&body), events);
        };
        status(&mut launches.harness, "completed", &mut events);
        let mut dates = launch("dates", "Dates", Some("kid"), "failed");
        let failed = dates.pop().unwrap();
        launches.told(dates);
        for id in ["names1", "names2"] {
            let mut names = launch(id, "Names", Some("kid"), "completed");
            names.pop();
            launches.told(names);
        }
        status(&mut launches.harness, "running", &mut events);
        let started = observed_run(&events, "kid");
        launches.harness.cancel_session("kid");
        events.clear();
        if interrupted_first {
            status(&mut launches.harness, "interrupted", &mut events);
        }
        handle_message(
            &mut launches.harness,
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"root","update":failed}}),
            &mut events,
        );
        if !interrupted_first {
            status(&mut launches.harness, "interrupted", &mut events);
        }
        assert!(
            events.iter().any(
                |e| matches!(e,HarnessEvent::Launch{event:LaunchEvent::UncertainFailure{run,..},..} if *run==started)
            ),
            "{events:?}"
        );
        launches.end();
    }
}

#[test]
fn goal_shutdown_an_unplaced_acceptance_expires_when_a_distinct_call_starts() {
    use crate::harness::LaunchEvent;
    for late in [false, true] {
        let mut launches = Launches::new();
        launches.told(launch("first", "Read", None, "completed"));
        let mut events = Vec::new();
        let status = |state: &str| json!({"childSessionId":"kid","rootSessionId":"root","parentSessionId":"root","type":"status","status":state});
        launches
            .harness
            .handle_child_update_notification(Some(&status("completed")), &mut events);
        let mut dates = launch("dates", "Dates", Some("kid"), "completed");
        let mut names = launch("names", "Names", Some("kid"), "failed");
        let reply = dates.pop().unwrap();
        let failed = names.pop().unwrap();
        launches.told(dates);
        launches.told(names);
        for state in ["running", "interrupted"] {
            launches
                .harness
                .handle_child_update_notification(Some(&status(state)), &mut events);
        }
        launches.told([failed]);
        let tell = |h: &mut AcpHarness, events: &mut Vec<HarnessEvent>| {
            handle_message(
                h,
                json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"root","update":reply}}),
                events,
            );
        };
        if !late {
            events.clear();
            tell(&mut launches.harness, &mut events);
            assert!(
                !events.iter().any(|event| matches!(
                    event,
                    HarnessEvent::SubagentUpdated { .. } | HarnessEvent::SubagentMessage { .. }
                )),
                "{events:?}"
            );
        }
        assert_eq!(
            launches.told(launch("pages", "Pages", Some("kid"), "completed")),
            [("Pages".to_owned(), true)]
        );
        launches
            .harness
            .handle_child_update_notification(Some(&status("completed")), &mut events);
        events.clear();
        if late {
            tell(&mut launches.harness, &mut events);
        }
        let mut chapters = launch("chapters", "Chapters", Some("kid"), "completed");
        let confirmed = chapters.pop().unwrap();
        launches.told(chapters);
        launches
            .harness
            .handle_child_update_notification(Some(&status("running")), &mut events);
        assert!(
            events
                .iter()
                .all(|e| !matches!(e, HarnessEvent::SubagentMessage { .. })),
            "{events:?}"
        );
        let starts: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                HarnessEvent::Launch {
                    event: LaunchEvent::Started { calls, .. },
                    ..
                } => Some(calls.len()),
                _ => None,
            })
            .collect();
        assert_eq!(starts, [1], "{late}: {events:?}");
        assert_eq!(launches.told([confirmed]), [("Chapters".to_owned(), true)]);
        launches.end();
    }
}

#[test]
fn goal_shutdown_child_metadata_and_standard_status_start_one_run_before_the_act() {
    use crate::harness::LaunchEvent;
    let status =
        json!({"sessionUpdate":"subagent_update","sessionId":"kid","title":"Check","state":{"state":"running"}});
    let act = json!({"sessionUpdate":"tool_call","toolCallId":"kid:read","title":"Read index","kind":"read","status":"pending","rawInput":{},
        "_meta":{"opencode/child-session":{"id":"kid","parentID":"root","depth":1,"title":"Check"}}});
    for updates in [[&status, &act], [&act, &status]] {
        let mut launches = Launches::new();
        for id in ["dates", "names"] {
            let mut call = launch(id, id, None, "completed");
            call.pop();
            launches.told(call);
        }
        let mut events = Vec::new();
        for update in updates {
            handle_message(
                &mut launches.harness,
                json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"root","update":update}}),
                &mut events,
            );
        }
        assert!(
            matches!(&events[..], [
            HarnessEvent::Launch{event:LaunchEvent::Started{calls,..},..},
            HarnessEvent::SubagentUpdated{launch:Some(_),..},..
        ] if calls.len()==2),
            "{events:?}"
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, HarnessEvent::Launch { .. }))
                .count(),
            1,
            "{events:?}"
        );
        assert!(
            events.iter().any(|e| matches!(e, HarnessEvent::SubagentAct { .. })),
            "{events:?}"
        );
        launches.end();
    }
}

#[test]
fn goal_shutdown_the_first_child_update_keeps_every_possible_call() {
    use crate::harness::LaunchEvent;
    for first in [
        json!({"type":"status","status":"running"}),
        json!({"type":"status","status":"created"}),
        json!({"type":"status","status":"completed"}),
        json!({"type":"update","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Working"}}}),
    ] {
        for parent in [None, Some("root")] {
            let mut launches = Launches::new();
            for id in ["dates", "names"] {
                let mut call = launch(id, id, None, "completed");
                call.pop();
                launches.told(call);
            }
            let mut events = Vec::new();
            let mut report = first.clone();
            report["rootSessionId"] = json!("root");
            report["parentSessionId"] = json!(parent);
            report["childSessionId"] = json!("kid");
            launches
                .harness
                .handle_child_update_notification(Some(&report), &mut events);
            let run = observed_run(&events, "kid");
            assert!(
                matches!(&events[..], [
                HarnessEvent::Launch {event: LaunchEvent::Started {run:id,calls},..},
                HarnessEvent::SubagentUpdated {..},..
            ] if *id == run && calls.len()==2),
                "{report}: {events:?}"
            );
            events.clear();
            let next = json!({"type":"status","status":"completed","rootSessionId":"root","childSessionId":"kid"});
            launches
                .harness
                .handle_child_update_notification(Some(&next), &mut events);
            assert!(
                !events.iter().any(|e| matches!(e, HarnessEvent::Launch { .. })),
                "{events:?}"
            );
            launches.end();
        }
    }
}

#[test]
fn goal_shutdown_one_remaining_call_cannot_own_two_anonymous_children() {
    use crate::harness::LaunchEvent;
    let mut launches = Launches::new();
    for id in ["dates", "names"] {
        let mut call = launch(id, id, None, "completed");
        call.pop();
        launches.told(call);
    }
    let mut events = Vec::new();
    for child in ["reader", "writer"] {
        launches.harness.handle_child_update_notification(
            Some(&json!({"childSessionId":child,"rootSessionId":"root","parentSessionId":"root","type":"status","status":"created"})),&mut events);
    }
    assert_ne!(observed_run(&events, "reader"), observed_run(&events, "writer"));
    events.clear();
    for (id, result) in [
        ("names", json!({"status":"failed"})),
        (
            "dates",
            json!({"status":"completed","rawOutput":{"metadata":{"sessionID":"reader","status":"running"}}}),
        ),
    ] {
        let mut update = result;
        update["toolCallId"] = json!(id);
        update["sessionUpdate"] = json!("tool_call_update");
        handle_message(
            &mut launches.harness,
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"root","update":update}}),
            &mut events,
        );
        let matched = events
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    HarnessEvent::Launch {
                        event: LaunchEvent::Matched { .. },
                        ..
                    }
                )
            })
            .count();
        assert_eq!(matched, usize::from(id == "dates"), "{events:?}");
    }
    launches.end();
}

#[test]
fn goal_shutdown_a_late_launcher_never_restarts_an_ended_child() {
    for resumed in [false, true] {
        for end in ["failed", "completed"] {
            let mut launches = Launches::new();
            let mut events = Vec::new();
            let status = |state: &str| json!({"childSessionId":"kid","rootSessionId":"root","parentSessionId":"root","type":"status","status":state});
            if resumed {
                launches.told(launch("first", "Plan", None, "completed"));
                launches
                    .harness
                    .handle_child_update_notification(Some(&status("completed")), &mut events);
            }
            let mut call = launch("check", "Check", resumed.then_some("kid"), "completed");
            let complete = call.pop().unwrap();
            launches.told(call);
            for state in ["created", end] {
                launches
                    .harness
                    .handle_child_update_notification(Some(&status(state)), &mut events);
            }
            let run = observed_run(&events, "kid");
            events.clear();
            let message =
                json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"root","update":complete}});
            handle_message(&mut launches.harness, message, &mut events);
            assert!(
                !events
                    .iter()
                    .any(|e| matches!(e,HarnessEvent::SubagentUpdated{state:Some(state),..} if state=="working")),
                "{end} {resumed}: {events:?}"
            );
            assert_launched_prompt(&events, run, "kid", "Check");
            launches.end();
        }
    }
}

#[test]
fn goal_shutdown_a_helper_that_finishes_before_its_launcher_replies_stays_done() {
    let mut launches = Launches::new();
    let mut call = launch("dates", "Check dates", None, "completed");
    let reply = call.pop().unwrap();
    launches.told(call);
    let mut events = Vec::new();
    for state in ["created", "completed"] {
        let status = json!({"childSessionId":"kid","rootSessionId":"root","parentSessionId":"root","type":"status","status":state});
        launches
            .harness
            .handle_child_update_notification(Some(&status), &mut events);
    }
    let run = observed_run(&events, "kid");
    events.clear();
    handle_message(
        &mut launches.harness,
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"root","update":reply}}),
        &mut events,
    );
    assert_launched_prompt(&events, run, "kid", "Check dates");
    launches.end();
}

#[test]
fn goal_shutdown_late_replies_keep_the_identity_given_when_the_call_began() {
    use crate::harness::{LaunchEvent, LaunchSender};
    let mut launches = Launches::new();
    let mut replies = Vec::new();
    for id in ["Dates", "Names"] {
        let mut call = launch(id, id, None, "completed");
        let mut reply = call.pop().unwrap();
        reply["rawOutput"]["metadata"]["sessionID"] = json!(id);
        let mut events = Vec::new();
        for update in call {
            handle_message(
                &mut launches.harness,
                json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"root","update":update}}),
                &mut events,
            );
        }
        let [
            HarnessEvent::Launch {
                event:
                    LaunchEvent::Sent {
                        call,
                        sender: LaunchSender::Session,
                    },
                ..
            },
        ] = events.as_slice()
        else {
            panic!("expected one launch from the session: {events:?}");
        };
        replies.push((reply, id, *call));
    }
    assert_ne!(replies[0].2, replies[1].2);
    for (reply, id, call) in replies.into_iter().rev() {
        let mut events = Vec::new();
        handle_message(
            &mut launches.harness,
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"root","update":reply}}),
            &mut events,
        );
        let run = observed_run(&events, id);
        assert!(
            events.iter().any(|e| matches!(e, HarnessEvent::Launch {
            event: LaunchEvent::Started {run:r, calls}, ..
        } if *r==run && calls==&[call])),
            "{events:?}"
        );
    }
    launches.end();
}

#[test]
fn goal_shutdown_a_restored_child_waits_for_confirmation() {
    let mut launches = Launches::new();
    let h = &mut launches.harness;
    h.remember_subagents("t1", [("kid".into(), Some(1))].into());
    let mut events = Vec::new();
    let mut call = launch("again", "Check", Some("kid"), "completed");
    let complete = call.pop().unwrap();
    let message = |update: Value| json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"root","update":update}});
    for update in call {
        handle_message(h, message(update), &mut events);
    }
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, HarnessEvent::SubagentUpdated { .. })),
        "{events:?}"
    );
    h.handle_child_update_notification(Some(&json!({"childSessionId":"kid","rootSessionId":"root","parentSessionId":"root","type":"status","status":"running"})),&mut events);
    assert!(
        events.iter().any(
            |event| matches!(event, HarnessEvent::SubagentUpdated { launch: Some(launch), .. } if !launch.unfollowed)
        ),
        "{events:?}"
    );
    handle_message(h, message(complete), &mut events);
    assert_eq!(
        events
            .iter()
            .filter(
                |event| matches!(event,HarnessEvent::SubagentUpdated{state:Some(s),launch:Some(_),..} if s=="working")
            )
            .count(),
        1,
        "{events:?}"
    );
    launches.end();
}

#[test]
fn goal_shutdown_a_root_relaunch_owns_the_prompt_even_before_status() {
    let mut launches = Launches::new();
    let mut events = Vec::new();
    let status = |kid: &str, parent: &str, state: &str| json!({"childSessionId":kid,"rootSessionId":"root","parentSessionId":parent,"type":"status","status":state});
    let h = &mut launches.harness;
    h.handle_child_update_notification(Some(&status("reader", "root", "created")), &mut events);
    h.handle_child_update_notification(Some(&status("kid", "reader", "created")), &mut events);
    h.handle_child_update_notification(Some(&status("kid", "reader", "completed")), &mut events);
    assert_eq!(h.launcher_of("kid"), Some("reader"));
    events.clear();
    for update in launch("again", "Check the ending", Some("kid"), "completed") {
        handle_message(
            h,
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"root","update":update}}),
            &mut events,
        );
    }
    let launched = events.iter().position(
        |event| matches!(event, HarnessEvent::SubagentUpdated {state:Some(s),launch:Some(_),..} if s=="working"),
    );
    let prompt = events
        .iter()
        .position(|event| matches!(event,HarnessEvent::SubagentMessage {role,..} if role=="prompt"));
    assert!(matches!((launched,prompt),(Some(a),Some(b)) if a<b), "{events:?}");
    h.handle_child_update_notification(Some(&status("kid", "reader", "running")), &mut events);
    assert_eq!(h.launcher_of("kid"), None);
    launches.end();
}

#[test]
fn opencode_gives_a_prompt_with_each_launch_of_a_child_and_none_twice() {
    let mut launches = Launches::new();
    for (call, prompt, child) in [
        ("call-1", "Check the worker", None),
        ("call-2", "Now run the tests", Some("kid")),
        ("call-3", "Now run the tests", Some("kid")),
    ] {
        let given = launches.told(launch(call, prompt, child, "completed"));
        assert_eq!(given, [(prompt.to_owned(), true)]);
    }
    launches.end();
}

#[test]
fn two_follow_ups_open_at_once_are_two_prompts_in_the_order_the_child_gets_them() {
    for later_one_first in [false, true] {
        let mut launches = Launches::new();
        launches.told(launch("call-1", "One", None, "completed"));
        let mut two = launch("call-2", "Two", Some("kid"), "completed");
        let mut three = launch("call-3", "Three", Some("kid"), "completed");
        let mut ends = [two.pop().unwrap(), three.pop().unwrap()];
        let mut expected = [("Two".to_owned(), true), ("Three".to_owned(), true)];
        if later_one_first {
            ends.reverse();
            expected.reverse();
        }
        let open = two.into_iter().zip(three).flat_map(|(two, three)| [two, three]);
        assert_eq!(launches.told(open), []);
        assert_eq!(launches.told(ends), expected);
        launches.end();
    }
}

#[test]
fn a_follow_up_opencode_refuses_is_no_prompt_and_the_next_one_is() {
    let mut launches = Launches::new();
    launches.told(launch("call-1", "One", None, "completed"));
    assert_eq!(launches.told(launch("call-2", "Two", Some("kid"), "failed")), []);
    let given = launches.told(launch("call-3", "Three", Some("kid"), "completed"));
    assert_eq!(given, [("Three".to_owned(), true)]);
    launches.end();
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn follow_ups_open_at_once_each_give_their_prompt_once_when_opencode_takes_them(
        taken in proptest::collection::vec(any::<bool>(), 1..5),
        turns in proptest::collection::vec(any::<prop::sample::Index>(), 16),
    ) {
        let mut launches = Launches::new();
        launches.told(launch("call-first", "First", None, "completed"));
        let mut open: Vec<_> = taken
            .iter()
            .enumerate()
            .map(|(n, taken)| {
                let end = if *taken { "completed" } else { "failed" };
                let updates = launch(&format!("call-{n}"), &format!("Prompt {n}"), Some("kid"), end);
                (n, *taken, updates.into_iter())
            })
            .collect();
        let mut updates = Vec::new();
        let mut expected = Vec::new();
        for turn in turns {
            if open.is_empty() {
                break;
            }
            let at = turn.index(open.len());
            let (n, taken, left) = &mut open[at];
            updates.extend(left.next());
            if left.len() == 0 {
                if *taken {
                    expected.push((format!("Prompt {n}"), true));
                }
                open.remove(at);
            }
        }
        prop_assert!(open.is_empty());
        let given = launches.told(updates);
        launches.end();
        prop_assert_eq!(given, expected);
    }
}

#[test]
fn a_background_shell_reports_its_process_after_the_act_and_ignores_output_that_looks_like_one() {
    let mut open = Launches::new();
    let mut run = |tool: &str, output: Value, helper: bool| {
        let mut events = Vec::new();
        for update in [
            json!({"sessionUpdate":"tool_call","toolCallId":"c","name":tool,"title":"shell","kind":"execute","status":"pending"}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"c","status":"completed",
                "content":[{"type":"content","content":{"type":"text","text":"PID: 7"}}],"rawOutput":output}),
        ] {
            if helper {
                open.harness.handle_child_update_notification(
                    Some(
                        &json!({"rootSessionId":"root","childSessionId":"kid","parentSessionId":"root","depth":1,
                                 "type":"update","update":update}),
                    ),
                    &mut events,
                );
            } else {
                handle_message(
                    &mut open.harness,
                    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"root","update":update}}),
                    &mut events,
                );
            }
        }
        events
    };
    let shell = json!({"metadata":{"status":"running","shellID":"sh_1","pid":42}});
    let events = run("shell", shell.clone(), false);
    assert!(
        matches!(&events[..], [
        HarnessEvent::Act{..},
        HarnessEvent::Act{state:Some(state),detail:None,..},
        HarnessEvent::CommandProcess{thread_id,harness_subagent_id:None,harness_call_id,pid:42}
    ] if state=="background" && thread_id=="t1" && harness_call_id=="c"),
        "{events:?}"
    );
    let events = run("shell", shell.clone(), true);
    assert!(
        matches!(&events[..], [
        .., HarnessEvent::SubagentAct { harness_subagent_id, state: Some(state), .. },
        HarnessEvent::CommandProcess { harness_subagent_id: Some(session), harness_call_id, pid: 42, .. }
    ] if state=="background" && session=="kid" && session==harness_subagent_id && harness_call_id=="c"),
        "{events:?}"
    );
    for (tool, output) in [
        ("other", shell),
        ("shell", json!({"metadata":{"status":"running","pid":42}})),
        ("shell", json!({"metadata":{"status":"done","shellID":"sh_1","pid":42}})),
        (
            "shell",
            json!({"metadata":{"status":"running","shellID":"sh_1","pid":"42"}}),
        ),
        ("shell", Value::Null),
    ] {
        assert!(matches!(&run(tool,output,false)[..], [
            HarnessEvent::Act{..}, HarnessEvent::Act{state:Some(state), ..}
        ] if state=="done"));
    }
    open.end();
}

#[test]
fn shared_mcp_tools_keep_their_native_permissions_and_skip_the_bridge_session_key() {
    let bridge = sensor_catalog(1);
    let shared = McpServerSpec {
        name: "lever_books_f1e2d3c4b5a6".into(),
        command: bridge.command.clone(),
        args: vec!["mcp-server".into()],
        env: vec![(crate::shared_mcp::ENV_SETUP.into(), "public".into())],
        action_permissions: Vec::new(),
    };
    let rule = format!("{}*", shared.name);
    let original = json!({
        "type":"local","command":["book-server"],
        "environment":{"CROWBAR_MCP_SERVER":"native-entry-stays-inline"}
    });
    let person = json!({"mcp":{"books":original},"permission":{&rule:"deny"}}).to_string();
    for count in [1, 16] {
        let copies = (0..count)
            .map(|i| {
                let mut copy = shared.clone();
                copy.name.push_str(&i.to_string());
                copy.env[0].1 = "public".repeat(1800);
                copy
            })
            .collect::<Vec<_>>();
        let servers = std::iter::once(&bridge).chain(&copies);
        let (env, _) = build_harness_env_with_mcp(&[], Some(&person), &[], false, None, servers, None).unwrap();
        assert!(
            env.iter()
                .any(|(key, value)| key == "OPENCODE_CONFIG_CONTENT" && value.contains("native-entry-stays-inline"))
        );
        let config: Value = serde_json::from_str(&expanded_config(&env)).unwrap();
        assert_eq!(config["permission"][&rule], "deny");
        assert_eq!(config["mcp"]["books"], original);
        for copy in copies {
            let entry = &config["mcp"][&copy.name];
            assert_eq!(entry["codemode"], false);
            assert_eq!(entry["environment"], json!({"CROWBAR_MCP_SERVER":copy.env[0].1}));
            assert_eq!(entry["command"][1], "mcp-server");
        }
    }
}
