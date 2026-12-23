use super::*;
use crate::acp::{AcpDialect, AcpHarness, testing};
use crate::antigravity::AntigravityDialect;
use crate::harness::{Harness, HarnessConfig, HarnessEvent};
use crate::mcp::McpServerSpec;
use crowbar_protocol::lever::HarnessKind;
use serde_json::json;
use std::path::Path;

fn spec() -> McpServerSpec {
    let action = |name: &str, mutates, needs_root| ActionPermission {
        tool_name: name.into(),
        mutates,
        needs_root,
    };
    McpServerSpec::crowbar("lever".into(), Path::new("socket"), "fixture", "").with_action_permissions(vec![
        action("theme_edit", true, false),
        action("theme_show", false, false),
        action("software_install", true, true),
    ])
}

fn dialect(thread: Option<&str>) -> AntigravityDialect {
    AntigravityDialect {
        server: LeverServer::for_thread(&HarnessLaunchOptions {
            thread_id: thread.map(str::to_owned),
            mcp_server: Some(spec()),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[test]
fn a_threads_server_keeps_a_name_of_its_own() {
    let name = |thread| dialect(thread).enrich_mcp_server(&spec()).name;
    let one = name(Some("t-1"));
    assert_eq!(one, name(Some("t-1")));
    assert_ne!(one, name(Some("t-2")));
    assert!(mcp::names_our_server(&one));
    for bare in [None, Some("")] {
        assert_eq!(name(bare), mcp::MCP_SERVER_NAME);
        let update = json!({"name":"call_mcp_tool","kind":"execute","title":"MCP Tool list_waits",
            "rawInput":{"ServerName":name(bare),"ToolName":"list_waits","Arguments":{}}});
        assert!(dialect(bare).lever_call(&update).is_none());
    }
    let mut other = spec();
    other.name = "pictures".into();
    assert_eq!(dialect(Some("t-1")).enrich_mcp_server(&other), other);
}

#[test]
fn a_call_is_levers_only_when_the_cli_the_server_and_the_tool_all_say_so() {
    let dialect = dialect(Some("t-1"));
    let server = dialect.enrich_mcp_server(&spec()).name;
    let renamed = format!("{server}_b2855a89");
    let upper = server.to_uppercase();
    let mut levers = Vec::new();
    for name in [
        json!("call_mcp_tool"),
        json!("run_command"),
        json!("mcp_pictures_call_mcp_tool"),
        json!(null),
    ] {
        for kind in ["execute", "other", "read"] {
            for source in ["crowbar", "pictures", &server, &renamed, &upper, ""] {
                for tool in [
                    "list_waits",
                    "set_wait",
                    "theme_edit",
                    "theme_show",
                    "software_install",
                    "unknown",
                ] {
                    let update = json!({"name":name,"kind":kind,"title":format!("MCP Tool {tool}"),
                        "rawInput":{"ServerName":source,"ToolName":tool,"Arguments":{"role":"accent"}}});
                    let genuine = name == "call_mcp_tool" && kind == "execute" && source == server && tool != "unknown";
                    let call = dialect.lever_call(&update);
                    assert_eq!(call.is_some(), genuine, "{update}");
                    assert_eq!(
                        dialect.tool_description(&update),
                        genuine.then(|| (format!("crowbar_{tool}"), None)),
                        "{update}"
                    );
                    if let Some(call) = call {
                        assert_eq!(call.arguments, &json!({"role":"accent"}));
                        levers.push((call.tool.to_owned(), call.guarded));
                    }
                }
            }
        }
    }
    let levers: Vec<_> = levers.iter().map(|(tool, guarded)| (tool.as_str(), *guarded)).collect();
    assert_eq!(
        levers,
        [
            ("list_waits", true),
            ("set_wait", false),
            ("theme_edit", false),
            ("theme_show", true),
            ("software_install", true)
        ]
    );
}

#[test]
fn a_mode_on_its_way_to_the_session_already_decides_a_waiting_request() {
    let config = HarnessConfig {
        id: "work".into(),
        name: "Work".into(),
        program: "/bin/cat".into(),
        args: Vec::new(),
        env: Vec::new(),
        watch_paths: Vec::new(),
        kind: HarnessKind::Antigravity,
    };
    let mut harness =
        AcpHarness::spawn_with_dialect(&config, HarnessLaunchOptions::default(), Box::new(dialect(Some("t-1"))))
            .unwrap();
    assert!(harness.bind_session("t-1", "s-1"));
    let mut tell = |harness: &mut AcpHarness, message: Value| {
        let mut events = Vec::new();
        testing::handle_message(harness, message, &mut events);
        events
    };
    let mode = |value: &str| {
        json!({"configOptions":[{"id":"mode","category":"mode","name":"Mode","type":"select","currentValue":value,
            "options":[{"value":"default","name":"Default"},{"value":"accept-edits","name":"Accept edits"}]}]})
    };
    let mut confirm = |harness: &mut AcpHarness, value: &str| {
        let said = (0..20)
            .flat_map(|id| tell(harness, json!({"jsonrpc":"2.0","id":id,"result":mode(value)})))
            .filter(|event| matches!(event, HarnessEvent::ModeSet { .. }))
            .count();
        assert_eq!(said, 1);
    };
    harness.set_session_mode("t-1", None, "s-1", "full-access");
    confirm(&mut harness, "accept-edits");
    assert_eq!(harness.session_current_mode("s-1"), Some("full-access"));
    let mut events = Vec::new();
    testing::handle_message(
        &mut harness,
        json!({"jsonrpc":"2.0","id":"ask","method":"session/request_permission","params":{"sessionId":"s-1",
            "toolCall":{"toolCallId":"call","name":"run_command","kind":"execute","title":"printf ready",
                "rawInput":{"CommandLine":"printf ready"}},
            "options":[{"optionId":"allow","name":"Allow","kind":"allow_once"}]}}),
        &mut events,
    );
    let Some(HarnessEvent::PermissionRequested { handle, .. }) = events.pop() else {
        panic!("{events:?}");
    };
    assert!(harness.allows_request(handle));
    harness.set_session_mode("t-1", None, "s-1", "accept-edits");
    assert!(!harness.allows_request(handle));
    confirm(&mut harness, "accept-edits");
    assert_eq!(harness.session_current_mode("s-1"), Some("accept-edits"));
    assert!(!harness.allows_request(handle));
    Box::new(harness).kill_tree(&[]);
}
