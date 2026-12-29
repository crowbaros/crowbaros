// SPDX-License-Identifier: MIT

use super::real_client::{CODE_MODE, PATIENCE, instance_ready, real_codex};
use super::*;
use crate::common::wait_within;
use crowbar_protocol::lever::SharedMcpServer;
use std::fs;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/suite/codex/shared_server.py")
}

fn configure(person: &mut UnixStream, marker: &Path) -> SharedMcpServer {
    let request = json!({
        "op":"change-mcp-servers","action":"save",
        "setup":{"name":"books","target":{
            "transport":"command","program":"/usr/bin/python3","args":[fixture(),marker]
        },"enabled":true}
    });
    let reply = call(person, request);
    assert_eq!(reply["reply"], "ok", "{reply}");
    let listed = call(person, json!({"op":"mcp-servers"}));
    let item = listed["servers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["server"]["setup"]["name"] == "books")
        .unwrap();
    serde_json::from_value(item["server"].clone()).unwrap()
}

fn unavailable(dir: &Path) -> SharedMcpServer {
    serde_json::from_value(json!({
        "id":"f1e2d3c4b5a6","revision":"a".repeat(32),
        "setup":{"name":"locked","target":{
            "transport":"command","program":"/usr/bin/python3","args":[fixture(),dir.join("unexpected")]
        },"enabled":true,"variables":["KEY"]}
    }))
    .unwrap()
}

#[test]
fn shared_mcp_check_runs_the_configured_server_and_explains_a_missing_program() {
    let dir = TempDir::new();
    let marker = dir.0.join("checked");
    let lever = start(&dir.0);
    let mut person = handshake(&lever.person);
    let server = configure(&mut person, &marker);
    let check = json!({"op":"check-mcp-server","server":server});
    let reply = call(&mut person, check.clone());
    assert_eq!(reply["tools"], 1, "{reply}");
    assert_eq!(fs::read_to_string(&marker).unwrap(), "listed\n");
    let mut setup = json!(server.setup);
    setup["target"] = json!({"transport":"command","program":dir.0.join("missing")});
    let edit = json!({"op":"change-mcp-servers","action":"save","expected":server,"setup":setup});
    assert_eq!(call(&mut person, edit)["reply"], "ok");
    assert_eq!(call(&mut person, check)["code"], "refused");
    let current = call(&mut person, json!({"op":"mcp-servers"}));
    let failed = call(
        &mut person,
        json!({"op":"check-mcp-server","server":current["servers"][0]["server"]}),
    );
    assert!(
        failed["message"].as_str().unwrap().starts_with("Program not found."),
        "{failed}"
    );
}

fn discovery(dir: &Path, instance: Value, state: &str, model: Option<&str>) -> String {
    let file = dir.join("settings.json");
    let settings = json!({"version":6,"instances":[instance],"new_thread":{},"mcp_servers":[unavailable(dir)]});
    fs::write(&file, settings.to_string()).unwrap();
    let lever = RunningLever::start_raw(
        dir,
        my_uid(),
        my_uid(),
        &["--settings".into(), file.display().to_string()],
        &[("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")],
    );
    let mut person = handshake(&lever.person);
    let listed = call(&mut person, json!({"op":"mcp-servers"}));
    assert_eq!(listed["servers"][0]["key"], "locked", "{listed}");
    let models = instance_ready(&mut person, dir, "real", state);
    let model = model.map_or_else(|| real_claude::large_model(&models), str::to_owned);
    let marker = dir.join("shared");
    let server = configure(&mut person, &marker);
    assert!(!marker.exists());
    let mode = if model == CODE_MODE { "unrestricted" } else { "full-access" };
    let sent = call(
        &mut person,
        json!({"op":"send","cwd":dir,"instance":"real","model":model,"mode":mode,"text":"Make the calls"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let events = turn_events(&mut person, sent["thread"].as_str().unwrap(), 1);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    wait_within(PATIENCE, "the harness to list the shared tools", || marker.exists());
    let answer = text_of(&events);
    assert!(answer.contains("shared_book"), "{answer}");
    assert!(answer.contains("The illustrated fixture"), "{answer}");
    assert!(!dir.join("unexpected").exists());
    assert!(dir.join("original").exists());
    server.registered_name()
}

#[test]
#[ignore = "needs CROWBAR_CODEX, a Codex release Lever accepts"]
fn real_codex_keeps_the_harness_server_and_lists_the_shared_mcp_tools() {
    let dir = TempDir::new();
    let calls = json!([{"name":"offered","arguments":{}},{"name":"shared_book","arguments":{}}]);
    let (_model, instance) = real_codex(&dir.0, CODE_MODE, &calls);
    let file = dir.0.join("real/config.toml");
    let original = dir.0.join("original");
    let before = format!(
        "{}\n[mcp_servers.books]\ncommand=\"/usr/bin/python3\"\nargs={}\n",
        fs::read_to_string(&file).unwrap(),
        json!([fixture(), original])
    );
    fs::write(&file, &before).unwrap();
    let name = discovery(&dir.0, instance, "signed-in", Some(CODE_MODE));
    assert!(name.starts_with("lever_books_"));
    assert!(original.exists());
    assert_eq!(fs::read_to_string(file).unwrap(), before);
}

#[test]
#[ignore = "needs CROWBAR_CLAUDE, an installed Claude Code"]
fn real_claude_lists_the_shared_mcp_tools() {
    let dir = TempDir::new();
    let (_model, mut instance) = real_claude::real_claude(&dir.0, &json!([{"name":"shared_book","arguments":{}}]));
    instance["env"]["ENABLE_TOOL_SEARCH"] = json!("false");
    let path = dir.0.join("account/.claude.json");
    let native =
        json!({"books":{"type":"stdio","command":"/usr/bin/python3","args":[fixture(),dir.0.join("original")]}});
    fs::write(&path, json!({"mcpServers":native}).to_string()).unwrap();
    discovery(&dir.0, instance, "signed-in", None);
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap()["mcpServers"],
        native
    );
}

#[test]
#[ignore = "needs CROWBAR_OPENCODE, an OpenCode release Lever accepts"]
fn real_opencode_lists_the_shared_mcp_tools() {
    let dir = TempDir::new();
    let (_model, instance) = real_opencode::real_opencode(&dir.0, &json!([{"name":"shared_book","arguments":{}}]));
    let path = dir.0.join("real/opencode.json");
    let native = json!({"mcp":{"books":{
        "type":"local","command":["/usr/bin/python3",fixture(),dir.0.join("original")]
    }}})
    .to_string();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, &native).unwrap();
    discovery(&dir.0, instance, "not-signed-in", Some(real_opencode::MODEL));
    assert_eq!(fs::read_to_string(path).unwrap(), native);
}

#[test]
#[ignore = "needs CROWBAR_ANTIGRAVITY and unprivileged network namespaces"]
fn real_antigravity_lists_the_shared_mcp_tools_without_a_prompt() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let dir = TempDir::new();
    let lever = start(&dir.0);
    let mut person = handshake(&lever.person);
    let marker = dir.0.join("shared");
    let server = configure(&mut person, &marker);
    let exe = Path::new(env!("CARGO_BIN_EXE_crowbar-lever"));
    let request = [server, unavailable(&dir.0)].map(|server| {
        let spec = crowbar_lever::shared_mcp::registration(exe, &server).unwrap();
        let env = spec
            .env
            .into_iter()
            .filter(|(key, _)| key != "DBUS_SESSION_BUS_ADDRESS")
            .map(|(name, value)| json!({"name":name,"value":value}))
            .collect::<Vec<_>>();
        json!({"name":spec.name,"command":spec.command,"args":spec.args,"env":env})
    });
    let mut child = Command::new("/usr/bin/unshare")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &dir.0)
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
        .env("GEMINI_API_KEY", "sample-only")
        .args([
            "--user",
            "--map-current-user",
            "--net",
            "--pid",
            "--fork",
            "--kill-child",
            "--",
            "/usr/bin/python3",
        ])
        .arg(fixture().with_file_name("shared_antigravity.py"))
        .arg(std::env::var_os("CROWBAR_ANTIGRAVITY").unwrap())
        .current_dir(&dir.0)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&request).unwrap())
        .unwrap();
    assert!(child.wait().unwrap().success());
    assert!(marker.exists());
    assert!(dir.0.join("original").exists());
    assert!(!dir.0.join("unexpected").exists());
}
