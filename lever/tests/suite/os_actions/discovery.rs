use crate::common::fake_root_helper::{Answer, FakeRootHelper};
use crate::common::{
    RunningLever, TempDir, handshake, my_uid, read_until, resume, send, stub_bin, text_of, turn_events, write_script,
};
use crowbar_protocol::describe::CatalogDescription;
use crowbar_protocol::lever::action_tool_name;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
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
    let bin = dir.0.join("crowbar");
    fs::write(&bin, include_str!("large_catalog.py")).unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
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
    let lever = RunningLever::start_with_env(
        &dir.0,
        my_uid(),
        my_uid(),
        &[
            "--harness".into(),
            stub_bin().into(),
            "--harness-arg".into(),
            "--script".into(),
            "--harness-arg".into(),
            script.display().to_string(),
            "--harness-arg".into(),
            "--env-out".into(),
            "--harness-arg".into(),
            env.display().to_string(),
        ],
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
