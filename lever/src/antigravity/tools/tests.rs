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

fn bound() -> (AcpHarness, String) {
    let home = std::env::temp_dir().join(format!("crowbar-antigravity-{}", crate::sys::random_hex(8)));
    let config = HarnessConfig {
        id: "work".into(),
        name: "Work".into(),
        program: "/bin/cat".into(),
        args: Vec::new(),
        env: vec![("HOME".into(), home.to_str().unwrap().into())],
        watch_paths: Vec::new(),
        kind: HarnessKind::Antigravity,
    };
    let dialect = dialect(Some("t-1"));
    let server = dialect.enrich_mcp_server(&spec()).name;
    let mut harness =
        AcpHarness::spawn_with_dialect(&config, HarnessLaunchOptions::default(), Box::new(dialect)).unwrap();
    assert!(harness.bind_session("t-1", "s-1"));
    (harness, server)
}

fn tell(harness: &mut AcpHarness, message: Value) -> Vec<HarnessEvent> {
    let mut events = Vec::new();
    testing::handle_message(harness, message, &mut events);
    events
}

#[test]
fn a_threads_server_keeps_a_name_of_its_own() {
    let name = |thread| dialect(thread).enrich_mcp_server(&spec()).name;
    let one = name(Some("t-1"));
    assert_eq!(one, name(Some("t-1")));
    assert_ne!(one, name(Some("t-2")));
    for bare in [None, Some("")] {
        assert_eq!(name(bare), mcp::MCP_SERVER_NAME);
        let update = json!({"name":"call_mcp_tool","kind":"execute","title":"MCP Tool list_waits",
            "rawInput":{"ServerName":name(bare),"ToolName":"list_waits","Arguments":{}}});
        assert!(dialect(bare).lever_call(&update).is_none());
    }
    for unrelated in ["pictures", "crowbar_notes", "lever_books_f1e2d3c4b5a6"] {
        let mut other = spec();
        other.name = unrelated.into();
        assert_eq!(dialect(Some("t-1")).enrich_mcp_server(&other), other);
    }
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
            for source in [
                "crowbar",
                "pictures",
                "lever_books_f1e2d3c4b5a6",
                &server,
                &renamed,
                &upper,
                "",
            ] {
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
fn full_access_starts_only_when_the_cli_confirms_it_and_covers_only_requests_with_a_one_time_choice() {
    let (mut harness, _) = bound();
    let mode = |value: &str| {
        json!({"configOptions":[{"id":"mode","category":"mode","name":"Mode","type":"select","currentValue":value,
            "options":[{"value":"default","name":"Default"},{"value":"accept-edits","name":"Accept edits"}]}]})
    };
    let report = |harness: &mut AcpHarness, value: &str| {
        let mut update = mode(value);
        update["sessionUpdate"] = json!("config_option_update");
        tell(
            harness,
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":update}}),
        )
    };
    let reply = |harness: &mut AcpHarness, body: Value| {
        (0..40)
            .flat_map(|id| {
                let mut message = body.clone();
                message["jsonrpc"] = json!("2.0");
                message["id"] = json!(id);
                tell(harness, message)
            })
            .map(|event| matches!(event, HarnessEvent::ModeSet { .. }))
            .collect::<Vec<_>>()
    };
    for (body, confirmed) in [
        (json!({"error":{"code":-32603,"message":"failed"}}), false),
        (json!({"result":{}}), false),
        (json!({"result":{"configOptions":[]}}), false),
        (json!({"result":mode("default")}), false),
        (json!({"result":mode("accept-edits")}), true),
    ] {
        harness.set_session_mode("t-1", None, "s-1", "full-access");
        assert_eq!(harness.session_current_mode("s-1"), None);
        for value in ["accept-edits", "default", "accept-edits"] {
            report(&mut harness, value);
            assert_ne!(harness.session_current_mode("s-1"), Some("full-access"), "{body}");
        }
        assert_eq!(reply(&mut harness, body.clone()).contains(&true), confirmed, "{body}");
        report(&mut harness, "accept-edits");
        assert_eq!(
            harness.session_current_mode("s-1"),
            Some(if confirmed { "full-access" } else { "accept-edits" }),
            "{body}"
        );
    }
    harness.set_session_mode("t-1", None, "s-1", "accept-edits");
    report(&mut harness, "accept-edits");
    assert_eq!(harness.session_current_mode("s-1"), Some("accept-edits"));

    for (option, covered) in [("allow_once", true), ("allow_always", false), ("reject_once", false)] {
        let mut events = tell(
            &mut harness,
            json!({"jsonrpc":"2.0","id":option,"method":"session/request_permission","params":{"sessionId":"s-1",
                "toolCall":{"toolCallId":option,"name":"run_command","kind":"execute","title":"printf ready",
                    "rawInput":{"CommandLine":"printf ready"}},
                "options":[{"optionId":"choice","name":"Choice","kind":option}]}}),
        );
        let Some(HarnessEvent::PermissionRequested { handle, .. }) = events.pop() else {
            panic!("{events:?}");
        };
        for mode in ["ask-first", "accept-edits", "auto", "plan", "full-access", "unknown"] {
            assert_eq!(
                harness.mode_covers_request(handle, mode),
                covered && mode == "full-access",
                "{option} {mode}"
            );
        }
    }
    Box::new(harness).kill_tree(&[]);
}

#[test]
fn only_a_picture_from_the_threads_own_server_stays_out_of_the_drawer() {
    let (mut harness, server) = bound();
    for (source, title, pictures) in [
        (server.as_str(), "crowbar_capture_window", 0),
        ("crowbar", "MCP Tool capture_window", 0),
        ("crowbar_evil", "MCP Tool capture_window", 1),
        ("crowbar_0123456789ab", "MCP Tool capture_window", 1),
        ("pictures", "MCP Tool capture_window", 1),
    ] {
        let events = tell(
            &mut harness,
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s-1","update":{
                "sessionUpdate":"tool_call","toolCallId":source,"name":"call_mcp_tool","kind":"execute",
                "status":"completed","title":"MCP Tool capture_window",
                "rawInput":{"ServerName":source,"ToolName":"capture_window","Arguments":{}},
                "content":[{"type":"content","content":{"type":"image","mimeType":"image/png","data":"bytes"}}]
            }}}),
        );
        let shown: usize = events
            .iter()
            .map(|event| match event {
                HarnessEvent::ActImages { images, .. } => images.len(),
                HarnessEvent::Act { title: told, .. } => {
                    assert_eq!(told.as_deref(), Some(title));
                    0
                }
                _ => 0,
            })
            .sum();
        assert_eq!(shown, pictures, "{source}");
    }
    Box::new(harness).kill_tree(&[]);
}

#[test]
fn only_levers_own_image_tool_is_covered_by_full_access() {
    let (mut harness, server) = bound();
    let arguments = json!({"prompt":"A kite"});
    let lever = |arguments: &Value| {
        json!({"name":"call_mcp_tool","kind":"execute","title":"MCP Tool generate_image",
            "rawInput":{"ServerName":server,"ToolName":"generate_image","Arguments":arguments}})
    };
    let native = |kind: &str| {
        json!({"name":"generate_image","kind":kind,"title":"Run generate_image",
            "rawInput":{"Prompt":"A kite","ImageName":"kite"}})
    };
    for (call, title, kind, detail, covered) in [
        (
            lever(&arguments),
            "crowbar_generate_image",
            "generate_image",
            None,
            true,
        ),
        (
            lever(&json!({"prompt":"A kite","code":"preview"})),
            "crowbar_generate_image",
            "other",
            Some(json!({"prompt":"A kite","code":"preview"})),
            true,
        ),
        (native("other"), "Run generate_image", "other", None, false),
        (native("edit"), "Run generate_image", "edit", None, false),
        (
            json!({"name":"mcp_pictures_draw","kind":"other","title":"Run crowbar_generate_image","rawInput":arguments}),
            "Run crowbar_generate_image",
            "generate_image",
            None,
            false,
        ),
    ] {
        let mut request = call.clone();
        request["toolCallId"] = json!("call");
        let mut events = tell(
            &mut harness,
            json!({"jsonrpc":"2.0","id":"ask","method":"session/request_permission","params":{"sessionId":"s-1",
            "toolCall":request,"options":[
                {"optionId":"allow","name":"Allow","kind":"allow_once"},
                {"optionId":"deny","name":"Deny","kind":"reject_once"}
            ]}}),
        );
        let Some(HarnessEvent::PermissionRequested {
            handle,
            title: told,
            kind: told_kind,
            detail: told_detail,
            ..
        }) = events.pop()
        else {
            panic!("{events:?}");
        };
        assert_eq!((told.as_str(), told_kind.as_deref()), (title, Some(kind)), "{call}");
        let told_detail = told_detail.map(|text| serde_json::from_str::<Value>(&text).unwrap());
        assert_eq!(told_detail, detail, "{call}");
        for mode in ["ask-first", "accept-edits", "auto", "plan", "full-access"] {
            assert_eq!(
                harness.mode_covers_request(handle, mode),
                covered && mode == "full-access",
                "{mode} {call}"
            );
        }
    }
    Box::new(harness).kill_tree(&[]);
}
