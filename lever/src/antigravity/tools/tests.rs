use super::*;
use crate::acp::AcpDialect;
use crate::antigravity::AntigravityDialect;
use crate::mcp::McpServerSpec;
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
