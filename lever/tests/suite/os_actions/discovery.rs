use crate::common::fake_root_helper::{Answer, FakeRootHelper};
use crate::common::{
    Stub, TempDir, handshake, link_fixture, my_uid, read_until, resume, send, text_of, turn_events, write_script,
};
use crowbar_protocol::describe::CatalogDescription;
use crowbar_protocol::lever::action_tool_name;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Duration;

fn list_tools(server: &Value) -> Value {
    let command = server["command"].as_array().unwrap();
    let mut bridge = Command::new(command[0].as_str().unwrap())
        .args(command[1..].iter().map(|arg| arg.as_str().unwrap()))
        .env_clear()
        .envs(
            server["environment"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(key, value)| (key, value.as_str().unwrap())),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = bridge.stdin.take().unwrap();
    for (id, method) in [(1, "initialize"), (2, "tools/list")] {
        writeln!(input, "{}", json!({"id":id,"jsonrpc":"2.0","method":method})).unwrap();
    }
    drop(input);
    let output = bridge.wait_with_output().unwrap();
    assert!(output.status.success());
    let mut replies = serde_json::Deserializer::from_slice(&output.stdout).into_iter::<Value>();
    let initialized = replies.next().unwrap().unwrap();
    assert!(
        initialized["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("CrowbarOS")
    );
    replies.next().unwrap().unwrap()["result"]["tools"].take()
}

fn check_catalog(catalog: &CatalogDescription, config: &Value) {
    let server = &config["mcp"]["crowbar"];
    assert_eq!(server["codemode"], false);
    let listed = list_tools(server);
    let tools: HashMap<_, _> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| (tool["name"].as_str().unwrap(), tool))
        .collect();
    assert_eq!(tools.len(), listed.as_array().unwrap().len());
    assert!(!tools.contains_key("services_missing"));
    assert_eq!(
        tools["software_search"]["description"],
        "Search Void packages by name or description."
    );
    assert_eq!(
        tools["services_restart"]["description"],
        "Restart a service. Runs as root and may require the person's yes."
    );
    for action in &catalog.actions {
        let name = action_tool_name(&action.thing, &action.act);
        let tool = tools[name.as_str()];
        assert_eq!(tool["inputSchema"], action.input_schema, "{name}");
        assert_eq!(tool["annotations"]["readOnlyHint"], !action.mutates, "{name}");
        assert_eq!(tool["annotations"]["destructiveHint"], action.mutates, "{name}");
        let permission = if action.mutates && !action.needs_root {
            "ask"
        } else {
            "allow"
        };
        for agent in ["crowbar-ask-first", "crowbar-ask-first-general"] {
            assert_eq!(
                config["agent"][agent]["permission"][format!("crowbar_{name}")]["*"],
                permission,
                "{name}"
            );
        }
    }
}

#[test]
fn a_large_catalog_keeps_the_first_and_last_actions_callable_with_their_own_permissions() {
    let dir = TempDir::new();
    let bin = link_fixture(&dir.0, "crowbar", "os_actions/large_catalog.py");
    let description = Command::new(&bin).arg("describe").output().unwrap();
    assert!(description.status.success());
    assert!(description.stdout.len() > 256 * 1024);
    let catalog: CatalogDescription = serde_json::from_slice(&description.stdout).unwrap();
    assert_eq!(catalog.actions.len(), 512);
    let helper = FakeRootHelper::spawn(&dir.0.join("helper"), |_| Answer::No);
    let env = dir.0.join("harness.json");
    let script = write_script(
        &dir.0,
        &json!({
            "modes":true,
            "turns":[{"match":"check", "steps":[
                {"kind":"mcp_call","id":"common","tool":"software_search","arguments":{"query":"editor","limit":2},"reply":"{mcp_result}"},
                {"kind":"mcp_call","id":"rare","tool":"services_restart","arguments":{"name":"example"},"reply":"{mcp_result}"}
            ]}]
        }),
    );
    let lever = Stub::new(&script).capture_env(&env).start_with_env(
        &dir.0,
        my_uid(),
        &[
            ("CROWBAR_BIN", bin.to_str().unwrap()),
            ("CROWBAR_ROOT_HELPER_SOCKET", helper.path.to_str().unwrap()),
        ],
    );
    let mut peer = handshake(&lever.person);
    peer.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let (thread, turn) = send(&mut peer, None, "check");
    read_until(&mut peer, |event| event["event"] == "act");
    let harness: Value = serde_json::from_slice(&fs::read(env).unwrap()).unwrap();
    let config: Value = serde_json::from_str(harness["OPENCODE_CONFIG_CONTENT"].as_str().unwrap()).unwrap();
    check_catalog(&catalog, &config);
    let events = turn_events(&mut peer, &thread, turn);
    assert!(!events.iter().any(|e| e["event"] == "request"));
    let answer = text_of(&events);
    assert!(answer.contains(&thread) && answer.contains("refused"), "{answer}");
    let requests = helper.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["thread_id"], thread);
    assert_eq!(
        requests[0]["act"],
        json!({"kind":"action","thing":"services","act":"restart","args":{"name":"example"}})
    );
    let saved = resume(&mut peer, &thread);
    let acts = &saved["turns"][0]["acts"];
    assert_eq!(acts[0]["title"], "crowbar_software_search");
    assert_eq!(acts[0]["state"], "done");
    assert_eq!(acts[1]["title"], "crowbar_services_restart");
    assert_eq!(acts[1]["state"], "failed");
}

#[test]
fn viewer_mcp_offer_is_saved_once_in_the_calling_thread() {
    use crate::common::write_frame;
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new();
    let bin = dir.0.join("crowbar");
    let input = dir.0.join("book.pdf");
    fs::write(&input, b"sample").unwrap();
    let descriptor = json!({
        "schema_version": 1,
        "actions": [{
            "thing": "viewer", "act": "open", "summary": "Open files in Viewer.",
            "description": "Open files.", "mutates": true, "needs_root": false,
            "input_schema": {"type":"object","properties":{
                "paths":{"type":"array","items":{"type":"string"}},
                "for":{"type":"string"}, "page":{"type":"integer"}
            }},
            "output_schema": {"type":"object"}
        }]
    });
    fs::write(
        &bin,
        format!(
            r#"#!/usr/bin/env python3
import json, os, sys
if sys.argv[1] == "describe":
    print('{descriptor}')
else:
    assert sys.argv[1:] == ["viewer", "open", "--json", "--input", "-"]
    assert os.environ["CROWBAR_THREAD_ID"]
    args = json.load(sys.stdin)
    assert args["for"] == "person"
    print(json.dumps({{"status":"offered", "inspect":{{"open":args}}}}))
"#
        ),
    )
    .unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    let script = write_script(
        &dir.0,
        &json!({"modes":true,"turns":[
            {"match":"start","steps":[{"kind":"text","text":"Ready"}]},
            {"match":"inspect","steps":[{
                "kind":"mcp_call","id":"offer","tool":"viewer_open",
                "arguments":{"paths":[input],"for":"person","page":3},"reply":"{mcp_result}"
            }]}
        ]}),
    );
    let lever = Stub::new(&script).start_with_env(&dir.0, my_uid(), &[("CROWBAR_BIN", bin.to_str().unwrap())]);
    let mut peer = handshake(&lever.person);
    peer.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    let (thread, turn) = send(&mut peer, None, "start");
    turn_events(&mut peer, &thread, turn);
    write_frame(
        &mut peer,
        &json!({"op":"set-mode","thread":thread,"mode":"full-access"}),
    )
    .unwrap();
    read_until(&mut peer, |e| e["reply"] == "mode-set");
    let (_, turn) = send(&mut peer, Some(&thread), "inspect");
    let events = turn_events(&mut peer, &thread, turn);
    let answer = text_of(&events);
    assert!(answer.contains("offered"), "{answer}");
    let cards = |items: &[Value]| {
        items
            .iter()
            .filter(|e| e["kind"] == crowbar_protocol::viewer::INSPECT)
            .cloned()
            .collect::<Vec<_>>()
    };
    let live = cards(&events);
    assert_eq!(live.len(), 1);
    let saved = resume(&mut peer, &thread);
    let stored = cards(saved["turns"][1]["acts"].as_array().unwrap());
    assert_eq!(stored.len(), 1);
    assert_eq!(live[0]["detail"], stored[0]["detail"]);
    let request: Value = serde_json::from_str(stored[0]["detail"].as_str().unwrap()).unwrap();
    assert_eq!(request["open"]["paths"], json!([input]));
    assert_eq!(request["open"]["page"], 3);
}
