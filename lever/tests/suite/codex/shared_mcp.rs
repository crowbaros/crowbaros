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
    save_server(person, marker, "books", false)
}

fn save_server(person: &mut UnixStream, marker: &Path, name: &str, eager: bool) -> SharedMcpServer {
    let request = json!({
        "op":"change-mcp-servers","action":"save",
        "setup":{"name":name,"start_with_session":eager,"target":{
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
        .find(|item| item["server"]["setup"]["name"] == name)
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
    assert_eq!(starts(&marker), 1);
    let check = json!({"op":"check-mcp-server","server":server});
    let reply = call(&mut person, check.clone());
    assert_eq!(reply["tools"], 1, "{reply}");
    assert_eq!(fs::read_to_string(&marker).unwrap(), "listed\n");
    assert_eq!(starts(&marker), 2);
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

fn ready(dir: &Path, instance: Value, state: &str) -> (RunningLever, UnixStream, Value) {
    let file = dir.join("settings.json");
    let settings =
        json!({"version":SETTINGS_VERSION,"instances":[instance],"new_thread":{},"mcp_servers":[unavailable(dir)]});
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
    (lever, person, models)
}

fn starts(marker: &Path) -> usize {
    fs::read_to_string(marker.with_extension("starts"))
        .unwrap()
        .lines()
        .count()
}

fn shared_threads(dir: &Path, idle: &str) -> (RunningLever, UnixStream) {
    let file = dir.join("settings.json");
    let instance = codex_instance("fixture", "Fixture", dir);
    let settings = json!({"version":SETTINGS_VERSION,"instances":[instance],"new_thread":{}});
    fs::write(&file, settings.to_string()).unwrap();
    fs::write(dir.join("call-shared"), "").unwrap();
    let lever = RunningLever::start_raw(
        dir,
        my_uid(),
        my_uid(),
        &[
            "--settings".into(),
            file.display().to_string(),
            "--idle-timeout-ms".into(),
            idle.into(),
        ],
        &[],
    );
    let mut person = handshake(&lever.person);
    configure(&mut person, &dir.join("shared"));
    (lever, person)
}

fn shared_thread(dir: &Path, person: &mut UnixStream) -> (String, u32) {
    let marker = dir.join("shared");
    let count = starts(&marker);
    let (thread, turn) = send(person, None, "hello");
    let events = turn_events(person, &thread, turn);
    assert_eq!(text_of(&events), "answered", "{events:?}");
    assert_eq!(starts(&marker), count + 1);
    (thread, shared_pid(&marker))
}

fn shared_pid(marker: &Path) -> u32 {
    let pids = fs::read_to_string(marker.with_extension("starts")).unwrap();
    let pid = pids.lines().last().unwrap().parse().unwrap();
    assert!(crate::common::alive(pid));
    pid
}

fn wait_for_shared_exit(pid: u32) {
    wait_within(std::time::Duration::from_secs(8), "the shared server to stop", || {
        !crate::common::alive(pid)
    });
}

#[test]
fn shared_mcp_stop_waits_for_the_harness_to_interrupt_a_turn_before_cleanup() {
    let dir = TempDir::new();
    let (lever, mut person) = shared_threads(&dir.0, "60000");
    let hold = dir.0.join("hold-interrupt");
    fs::write(&hold, "").unwrap();
    let (thread, turn) = send(&mut person, None, "wait");
    let event = read_until(&mut person, |v| v["event"] == "text" || v["event"] == "failed");
    assert_eq!(event["text"], "waiting", "{event}");
    let pid = shared_pid(&dir.0.join("shared"));
    let mut admin = handshake(&lever.person);
    assert_eq!(call(&mut admin, json!({"op":"stop","thread":thread}))["reply"], "ok");
    wait_within(
        std::time::Duration::from_secs(5),
        "the interrupt or server exit",
        || dir.0.join("interrupts").exists() || !crate::common::alive(pid),
    );
    assert!(crate::common::alive(pid), "server ended before the harness replied");
    fs::remove_file(hold).unwrap();
    assert_eq!(
        turn_events(&mut person, &thread, turn).last().unwrap()["event"],
        "stopped"
    );
    wait_for_shared_exit(pid);
}

#[test]
fn shared_mcp_stop_and_archive_end_only_the_selected_threads_server() {
    let dir = TempDir::new();
    let (_lever, mut person) = shared_threads(&dir.0, "60000");
    let (one, first) = shared_thread(&dir.0, &mut person);
    let (two, second) = shared_thread(&dir.0, &mut person);
    assert_ne!(first, second);
    assert!(crate::common::alive(first));
    assert_eq!(call(&mut person, json!({"op":"stop","thread":one}))["reply"], "ok");
    wait_for_shared_exit(first);
    assert!(crate::common::alive(second));
    assert_eq!(
        call(&mut person, json!({"op":"archive","thread":two}))["reply"],
        "archived"
    );
    wait_for_shared_exit(second);
}

#[test]
fn machine_activity_links_each_shared_mcp_process_to_its_thread_and_previews_only_that_stop() {
    let dir = TempDir::new();
    let (lever, mut person) = shared_threads(&dir.0, "60000");
    let (one, first) = shared_thread(&dir.0, &mut person);
    let (two, second) = shared_thread(&dir.0, &mut person);
    let mut inspect = |query: Value| {
        let reply = call(&mut person, json!({"op":"inspect-activity","request":5,"query":query}));
        assert_eq!(reply["reply"], "activity-report", "{reply}");
        reply["report"].clone()
    };
    let snapshot = inspect(json!({"action":"read"}));
    let rows = snapshot["threads"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{snapshot}");
    assert!(!snapshot.to_string().contains("shared_server.py"));
    for (thread, pid) in [(&one, first), (&two, second)] {
        let matches: Vec<_> = rows
            .iter()
            .flat_map(|row| {
                row["processes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(move |process| (row, process))
            })
            .filter(|(_, process)| process["pid"] == pid)
            .collect();
        let [(owner, server)] = matches.as_slice() else {
            panic!("{snapshot}")
        };
        assert_eq!(owner["thread"], *thread);
        assert_eq!(server["role"], "mcp-server");
        assert_eq!(owner["working"], false);
    }
    let review = inspect(json!({"action":"preview","thread":one}));
    assert_eq!(review["targets"].as_array().unwrap().len(), 1);
    assert_eq!(review["targets"][0]["thread"], one);
    assert!(crate::common::alive(first) && crate::common::alive(second));
    let mut peer = handshake(&lever.person);
    let renamed = call(&mut peer, json!({"op":"rename","thread":one,"title":"Library"}));
    assert_eq!(renamed["reply"], "ok", "{renamed}");
    assert_ne!(review["targets"][0]["title"], "Library");
    assert_eq!(
        inspect(json!({"action":"preview","thread":one}))["targets"][0]["title"],
        "Library"
    );
    let stopped = inspect(json!({"action":"stop","thread":one,"preview":review["preview"]}));
    assert_eq!(stopped["view"], "stopped", "{stopped}");
    wait_for_shared_exit(first);
    assert!(crate::common::alive(second));
    let report = inspect(json!({"action":"read"}));
    assert!(report["threads"].as_array().unwrap().iter().all(|row| {
        row["processes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|process| process["pid"] != first)
    }));
}

#[test]
fn shared_mcp_stop_all_ends_both_servers_between_turns() {
    let dir = TempDir::new();
    let (_lever, mut person) = shared_threads(&dir.0, "60000");
    let (_, first) = shared_thread(&dir.0, &mut person);
    let (_, second) = shared_thread(&dir.0, &mut person);
    assert_eq!(call(&mut person, json!({"op":"stop-all"}))["reply"], "ok");
    wait_for_shared_exit(first);
    wait_for_shared_exit(second);
}

#[test]
fn shared_mcp_idle_timeout_ends_a_lazy_listener_without_listing_a_background_command() {
    let dir = TempDir::new();
    fs::write(dir.0.join("listen"), "").unwrap();
    let (lever, mut person) = shared_threads(&dir.0, "500");
    let (thread, pid) = shared_thread(&dir.0, &mut person);
    wait_for_shared_exit(pid);
    assert!(lever.log_text().contains(&format!("for {thread} after idle timeout")));
    assert_eq!(resume(&mut person, &thread)["turns"][0]["acts"], json!([]));
}

fn discovery(dir: &Path, instance: Value, state: &str, model: Option<&str>) -> String {
    let (_lever, mut person, models) = ready(dir, instance, state);
    let model = model.map_or_else(|| real_claude::large_model(&models), str::to_owned);
    let marker = dir.join("shared");
    let server = configure(&mut person, &marker);
    let unused = dir.join("unused");
    let eager = dir.join("eager");
    save_server(&mut person, &unused, "maps", false);
    save_server(&mut person, &eager, "clock", true);
    assert!(!eager.with_extension("starts").exists());
    for saved in [&marker, &unused] {
        assert_eq!(starts(saved), 1);
    }
    let events = make_calls(&mut person, dir, &model);
    wait_within(PATIENCE, "the opted-in server to start with the session", || {
        eager.exists()
    });
    assert_eq!(starts(&marker), 2);
    assert_eq!(starts(&unused), 1);
    let answer = text_of(&events);
    assert!(answer.contains("shared_book"), "{answer}");
    assert!(answer.contains("The illustrated fixture"), "{answer}");
    assert!(dir.join("called").exists());
    assert!(!dir.join("unexpected").exists());
    assert!(dir.join("original").exists());
    server.registered_name()
}

fn make_calls(person: &mut UnixStream, dir: &Path, model: &str) -> Vec<Value> {
    let mode = if model == CODE_MODE {
        "unrestricted"
    } else {
        "full-access"
    };
    let sent = call(
        person,
        json!({"op":"send","cwd":dir,"instance":"real","model":model,"mode":mode,"text":"Make the calls"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let events = turn_events(person, sent["thread"].as_str().unwrap(), 1);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    events
}

#[test]
#[ignore = "needs CROWBAR_CODEX, dbus-run-session and gnome-keyring-daemon"]
fn real_secret_service_keeps_values_out_of_a_codex_thread() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    let dir = TempDir::new();
    let home = dir.0.join("keyring-home");
    fs::create_dir(&home).unwrap();
    let mut bus = Command::new("/usr/bin/dbus-run-session")
        .env_clear()
        .env("HOME", &home)
        .env("XDG_RUNTIME_DIR", &home)
        .env("PATH", "/usr/bin:/bin")
        .current_dir(&home)
        .args(["--", "/usr/bin/python3"])
        .arg(fixture().with_file_name("shared_keyring.py"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut address = String::new();
    BufReader::new(bus.stdout.take().unwrap())
        .read_line(&mut address)
        .unwrap();
    assert!(address.starts_with("unix:"));
    let calls = json!([{"name":"shared_book","arguments":{}}]);
    let (_model, instance) = real_codex(&dir.0, CODE_MODE, &calls);
    let file = dir.0.join("settings.json");
    let settings = json!({"version":SETTINGS_VERSION,"instances":[instance],"new_thread":{}});
    fs::write(&file, settings.to_string()).unwrap();
    let lever = RunningLever::start_raw(
        &dir.0,
        my_uid(),
        my_uid(),
        &["--settings".into(), file.display().to_string()],
        &[("DBUS_SESSION_BUS_ADDRESS", address.trim())],
    );
    let mut person = handshake(&lever.person);
    instance_ready(&mut person, &dir.0, "real", "signed-in");
    let saved = configure(&mut person, &dir.0.join("shared"));
    let private = "fixture-keyring-value";
    let mut setup = saved.setup.clone();
    setup.variables.push("KEY".into());
    let crowbar_protocol::lever::McpTarget::Command { args, .. } = &mut setup.target else {
        unreachable!()
    };
    args[1] = dir.0.join("keyring").display().to_string();
    let edit =
        json!({"op":"change-mcp-servers","action":"save","expected":saved,"setup":setup,"values":{"KEY":private}});
    let reply = call(&mut person, edit);
    assert_eq!(reply["reply"], "ok", "{reply}");
    let list = call(&mut person, json!({"op":"mcp-servers"}));
    assert_eq!(list["servers"][0]["key"], "set");
    let server = &list["servers"][0]["server"];
    assert_eq!(
        call(&mut person, json!({"op":"check-mcp-server","server":server}))["tools"],
        1
    );
    let first = call(
        &mut person,
        json!({"op":"send","cwd":dir.0,"instance":"real","model":CODE_MODE,
        "mode":"unrestricted","text":"Which speed?"}),
    );
    let thread = first["thread"].as_str().unwrap();
    assert_eq!(turn_events(&mut person, thread, 1).last().unwrap()["event"], "done");
    assert!(!dir.0.join("called").exists());
    assert_eq!(starts(&dir.0.join("keyring")), 2);
    let remove = json!({"op":"change-mcp-servers","action":"remove","expected":server});
    assert_eq!(call(&mut person, remove)["reply"], "ok");
    let sent = call(
        &mut person,
        json!({"op":"send","thread":thread,"text":"Make the calls"}),
    );
    assert_eq!(sent["reply"], "sent");
    let events = turn_events(&mut person, thread, 2);
    assert!(!serde_json::to_string(&events).unwrap().contains(private));
    assert!(text_of(&events).contains("The illustrated fixture [redacted]"));
    assert!(!fs::read_to_string(&file).unwrap().contains(private));
    assert!(!lever.log_text().contains(private));
    assert_eq!(starts(&dir.0.join("keyring")), 3);
    assert_eq!(call(&mut person, json!({"op":"mcp-servers"}))["servers"], json!([]));
    drop(lever);
    drop(bus.stdin.take());
    assert!(bus.wait().unwrap().success());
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

fn antigravity(dir: &Path) -> (real_client::Model, Value, PathBuf, String) {
    let (model, port) = real_client::start_script("shared_antigravity.py", &[]);
    let home = dir.join("home");
    let config = home.join(".gemini");
    fs::create_dir_all(config.join("antigravity-cli")).unwrap();
    fs::write(
        config.join("antigravity-cli/settings.json"),
        r#"{"modelProvider":"gemini","permissions":{"deny":["mcp(books/shared_book)"]}}"#,
    )
    .unwrap();
    fs::create_dir_all(config.join("config")).unwrap();
    let path = config.join("config/mcp_config.json");
    let native = json!({"mcpServers":{"books":{
        "command":"/usr/bin/python3","args":[fixture(),dir.join("original")]
    }}})
    .to_string();
    fs::write(&path, &native).unwrap();
    let env = real_client::only_loopback(json!({
        "HOME": home, "GEMINI_API_KEY":"sample-only",
        "GOOGLE_GEMINI_BASE_URL":format!("http://127.0.0.1:{port}"),
    }));
    let instance = json!({
        "id":"real","kind":"antigravity","name":"Real","enabled":true,
        "program":std::env::var("CROWBAR_ANTIGRAVITY").unwrap(),"config_dir":config,
        "args":["acp","--disable-telemetry"],"env":env
    });
    (model, instance, path, native)
}

#[test]
#[ignore = "needs CROWBAR_ANTIGRAVITY, an Antigravity CLI release Lever accepts"]
fn real_antigravity_calls_the_shared_mcp_tool_alongside_its_original() {
    let dir = TempDir::new();
    let (_model, instance, path, native) = antigravity(&dir.0);
    discovery(&dir.0, instance, "ready", Some("gemini-4-neon"));
    assert_eq!(fs::read_to_string(path).unwrap(), native);
}

#[test]
#[ignore = "needs CROWBAR_ANTIGRAVITY, an Antigravity CLI release Lever accepts"]
fn real_antigravity_denies_the_registered_tool_even_in_full_access() {
    let dir = TempDir::new();
    let (_model, instance, _, _) = antigravity(&dir.0);
    let (_lever, mut person, _) = ready(&dir.0, instance, "ready");
    let server = configure(&mut person, &dir.0.join("shared"));
    let rule = format!("mcp({}/shared_book)", server.registered_name());
    let settings = json!({"modelProvider":"gemini", "permissions":{"deny":[rule]}});
    fs::write(
        dir.0.join("home/.gemini/antigravity-cli/settings.json"),
        settings.to_string(),
    )
    .unwrap();
    let answer = text_of(&make_calls(&mut person, &dir.0, "gemini-4-neon"));
    assert!(answer.contains("Permission denied"), "{answer}");
    assert!(answer.contains(&server.registered_name()), "{answer}");
    assert!(!dir.0.join("called").exists());
    assert_eq!(starts(&dir.0.join("shared")), 1);
}

fn transport(case: &str) {
    let home = TempDir::new();
    let result = std::process::Command::new("/usr/bin/python3")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &home.0)
        .current_dir(&home.0)
        .arg(fixture().with_file_name("shared_transport.py"))
        .arg(case)
        .arg(crate::common::BIN)
        .status()
        .unwrap();
    assert!(result.success(), "{case}");
}

#[test]
fn shared_mcp_transport_cancellation_reaches_a_pending_http_request_and_frees_the_client() {
    transport("cancel");
    transport("cancel-close");
}

#[test]
fn shared_mcp_transport_recovers_a_lost_session_without_replaying_a_call() {
    transport("expired");
}

#[test]
fn shared_mcp_transport_keeps_a_late_answer_out_of_a_replacement_session() {
    transport("late");
}

#[test]
fn shared_mcp_correlates_reused_question_ids_across_sessions() {
    transport("reuse-number");
    transport("reuse-string");
}

#[test]
fn shared_mcp_transport_answers_server_questions_during_an_event_stream() {
    transport("question");
    transport("unsupported");
}

#[test]
fn shared_mcp_transport_rejects_invalid_stdout_and_answers_the_waiting_client() {
    transport("invalid");
}

#[test]
fn shared_mcp_lazy_command_starts_on_call_and_refreshes_its_tools() {
    transport("lazy");
}

#[test]
fn shared_mcp_lazy_start_honors_cancellation() {
    transport("lazy-cancel");
}

#[test]
fn shared_mcp_lazy_http_connects_when_a_tool_is_called() {
    transport("lazy-http");
}
