// SPDX-License-Identifier: MIT

use super::*;
use crate::keyring::MemoryKeyring;
use crate::shared_mcp::{Change, session};
use crowbar_protocol::lever::{McpChange, McpSetup};
use proptest::prelude::*;
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, Cursor};
use std::os::unix::fs::{PermissionsExt, symlink};

fn command(path: &Path) -> McpSetup {
    McpSetup {
        name: "books".into(),
        enabled: true,
        start_with_session: false,
        variables: vec!["KEY".into()],
        excluded: Vec::new(),
        target: McpTarget::Command {
            program: "python3".into(),
            args: vec![path.display().to_string()],
        },
    }
}

fn save(keys: &dyn Keyring, setup: McpSetup, expected: Option<SharedMcpServer>, secret: &str) -> SharedMcpServer {
    let current = expected.iter().cloned().collect();
    let edit = McpChange::Save {
        expected,
        setup,
        values: [("KEY".into(), secret.into())].into(),
    };
    let mut change = Change::prepare(current, edit, keys).unwrap();
    change.cleanup(true, keys).unwrap();
    change.servers.remove(0)
}

fn program(path: &Path, tool: &str) {
    let source = r#"import json, os, sys
from pathlib import Path
assert not any(k.startswith("CROWBAR_MCP_") for k in os.environ)
key = os.environ["KEY"]
with Path(__file__).with_suffix(".starts").open("a") as log:
    print("start", file=log)
for line in sys.stdin:
    message = json.loads(line)
    if message["method"] == "initialize":
        result = {"protocolVersion":"2025-06-18","capabilities":{"tools":{}}, "instructions":"Read " + key}
    elif message["method"] == "notifications/initialized":
        continue
    else:
        assert message["method"] == "tools/list"
        schema = {"type":"object", "properties":{"field":{"type":"string","default":key}}}
        result = {"tools":[{"name":"$tool","description":"Search " + key,
                 "inputSchema":schema, "_meta":{"private":"omit-me"}}],"_meta":{"other":"omit-me"}}
    print(json.dumps({"jsonrpc":"2.0","id":message["id"],"result":result}),flush=True)
"#;
    fs::write(path, source.replace("$tool", tool)).unwrap();
}

fn list(cache: &ToolCache, server: &SharedMcpServer) -> Value {
    session_replies(cache, server)[2].clone()
}

fn session_replies(cache: &ToolCache, server: &SharedMcpServer) -> Vec<Value> {
    let mut messages = Vec::new();
    for request in [
        crate::shared_mcp::initialize(),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":3,"method":"ping"}),
        json!({"jsonrpc":"2.0","id":"tools","method":"tools/list"}),
    ] {
        crate::shared_mcp::send(&mut messages, &request).unwrap();
    }
    let mut output = Vec::new();
    assert!(
        session::Waiting::default()
            .wait(
                server,
                &mut cache.session(server, &Values::new()),
                &mut Cursor::new(messages),
                &mut output
            )
            .unwrap()
            .is_none()
    );
    let replies: Vec<Value> = output
        .lines()
        .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
        .collect();
    assert_eq!(replies.len(), 3);
    assert_eq!(replies[2]["id"], "tools");
    replies
}

#[test]
fn shared_mcp_cache_uses_the_same_settings_directory_through_aliases() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    fs::create_dir_all(real.join("child")).unwrap();
    let link = dir.path().join("alias");
    symlink(&real, &link).unwrap();
    let keys = MemoryKeyring::unlocked();
    let server = save(keys.as_ref(), command(&real.join("books.py")), None, "dummy-key");
    let direct = ToolCache::for_settings(Some(&real.join("settings")));
    for parent in [real.join("child/.."), link] {
        let cache = ToolCache::for_settings(Some(&parent.join("settings")));
        cache.reserve(&server).unwrap();
        cache.session(&server, &Values::new()).save(&Tools::default()).unwrap();
        assert_eq!(cache.path, direct.path);
        assert_eq!(direct.load(&server).unwrap().len(), 0);
    }
}

#[test]
fn shared_mcp_cache_follows_the_settings_parent_created_by_the_first_save() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    fs::create_dir_all(real.join("child")).unwrap();
    let link = dir.path().join("alias");
    symlink(real.join("child"), &link).unwrap();
    let keys = MemoryKeyring::unlocked();
    let server = save(keys.as_ref(), command(&real.join("books.py")), None, "dummy-key");
    let parent = link.join("../new/subdir");
    let cache = ToolCache::for_settings(Some(&parent.join("settings")));
    assert!(cache.reserve(&server).is_err());
    assert!(!real.join("new").exists());
    fs::create_dir_all(&parent).unwrap();
    cache.reserve(&server).unwrap();
    cache.session(&server, &Values::new()).save(&Tools::default()).unwrap();
    let direct = ToolCache::for_settings(Some(&real.join("new/subdir/settings")));
    assert_eq!(direct.load(&server).unwrap(), Tools::default());
    let mut spec = crate::shared_mcp::registration(Path::new("/bin/lever"), &server).unwrap();
    cache.register(&mut spec);
    let (_, encoded) = spec.env.iter().find(|(key, _)| key == ENV_CACHE).unwrap();
    assert_eq!(
        STANDARD.decode(encoded).unwrap(),
        direct.path.unwrap().as_os_str().as_bytes()
    );
}

#[test]
fn shared_mcp_background_discovery_restarts_a_changed_command_list_from_the_first_page() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("books.py");
    fs::write(
        &source,
        r#"import json, sys
page = 0
for line in sys.stdin:
    message = json.loads(line)
    if message["method"] == "initialize":
        result = {"protocolVersion":"2025-06-18","capabilities":{"tools":{}}}
    elif message["method"] == "notifications/initialized":
        continue
    else:
        assert message["method"] == "tools/list"
        page += 1
        assert message["params"] == ({"cursor":"more"} if page == 2 else {})
        if page == 1:
            result = {"tools":[{"name":"old","inputSchema":{}}],"nextCursor":"more"}
        elif page == 2:
            print(json.dumps({"jsonrpc":"2.0","method":"notifications/tools/list_changed"}), flush=True)
            result = {"tools":[]}
        else:
            assert page == 3
            result = {"tools":[{"name":"new","inputSchema":{}}]}
    print(json.dumps({"jsonrpc":"2.0","id":message["id"],"result":result}), flush=True)
"#,
    )
    .unwrap();
    let cache = ToolCache::for_settings(Some(&dir.path().join("settings")));
    let keys = MemoryKeyring::unlocked();
    let server = save(keys.as_ref(), command(&source), None, "dummy-key");
    cache.refresh(&server, keys.as_ref(), &AtomicBool::new(false));
    assert_eq!(
        list(&cache, &server)["result"]["tools"],
        json!([{"name":"new","inputSchema":{}}])
    );
}

#[test]
fn shared_mcp_cache_fits_guidance_beside_a_full_tool_list() {
    let dir = tempfile::tempdir().unwrap();
    let cache = ToolCache::for_settings(Some(&dir.path().join("settings")));
    let keys = MemoryKeyring::unlocked();
    let server = save(
        keys.as_ref(),
        command(&dir.path().join("books.py")),
        None,
        "dummy-private-key",
    );
    cache.reserve(&server).unwrap();
    let mut tools = tools::Pages::default()
        .list(|request, _| {
            Ok(json!({"jsonrpc":"2.0","id":request["id"],"result":{"tools":[{
                "name":"read","inputSchema":{},"description":"x".repeat(tools::MAX_BYTES - 2048)
            }]}}))
        })
        .unwrap();
    tools.instructions = Some("y".repeat(4096));
    cache.session(&server, &Values::new()).save(&tools).unwrap();
    assert_eq!(cache.load(&server).unwrap(), tools);
}

#[test]
fn shared_mcp_cache_backs_off_if_the_discovered_list_cannot_be_published() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("books.py");
    program(&source, "read");
    let cache = ToolCache::for_settings(Some(&dir.path().join("settings")));
    let keys = MemoryKeyring::unlocked();
    let server = save(keys.as_ref(), command(&source), None, "dummy-private-key");
    let file = cache.path.as_ref().unwrap().join(name(&server).unwrap());
    let content = fs::read_to_string(&source).unwrap();
    let unlink = format!("Path({}).unlink()\n", serde_json::to_string(&file).unwrap());
    fs::write(
        &source,
        content.replace("key = os.environ", &(unlink + "key = os.environ")),
    )
    .unwrap();
    assert_eq!(cache.check(&server, keys.as_ref()), Err(WRITE_FAILED));
    cache.refresh(&server, keys.as_ref(), &AtomicBool::new(false));
    assert_eq!(fs::read_to_string(source.with_extension("starts")).unwrap(), "start\n");
}

#[test]
fn shared_mcp_saved_guidance_is_masked_and_returned_during_initialization() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("server.py");
    program(&source, "read");
    let cache = ToolCache::for_settings(Some(&dir.path().join("settings")));
    let keys = MemoryKeyring::unlocked();
    let server = save(keys.as_ref(), command(&source), None, "dummy-private-key");
    assert_eq!(cache.check(&server, keys.as_ref()), Ok(1));
    let messages = session_replies(&cache, &server);
    assert_eq!(messages[0]["result"]["instructions"], "Read [redacted]");
    assert_eq!(fs::read_to_string(source.with_extension("starts")).unwrap(), "start\n");
}

#[test]
fn shared_mcp_background_refresh_does_not_repeat_a_failure_until_the_program_changes() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("books.py");
    let starts = source.with_extension("starts");
    let cache = ToolCache::for_settings(Some(&dir.path().join("settings")));
    let keys = MemoryKeyring::unlocked();
    let server = save(keys.as_ref(), command(&source), None, "dummy-private-key");
    program(&source, "");
    let active = AtomicBool::new(false);
    assert!(cache.check(&server, keys.as_ref()).is_err());
    cache.refresh(&server, keys.as_ref(), &active);
    assert_eq!(fs::read_to_string(&starts).unwrap(), "start\n");
    assert!(cache.check(&server, keys.as_ref()).is_err());
    assert_eq!(fs::read_to_string(&starts).unwrap(), "start\nstart\n");
    program(&source, "read");
    cache.refresh(&server, keys.as_ref(), &active);
    assert_eq!(list(&cache, &server)["result"]["tools"][0]["name"], "read");
}

#[test]
fn shared_mcp_session_start_servers_are_only_launched_on_explicit_check_or_in_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("books.py");
    let starts = source.with_extension("starts");
    let cache = ToolCache::for_settings(Some(&dir.path().join("settings")));
    let keys = MemoryKeyring::unlocked();
    let mut setup = command(&source);
    setup.start_with_session = true;
    let server = save(keys.as_ref(), setup, None, "dummy-private-key");
    program(&source, "read");
    cache.refresh(&server, keys.as_ref(), &AtomicBool::new(false));
    assert!(!starts.exists());
    assert_eq!(cache.check(&server, keys.as_ref()), Ok(1));
    assert_eq!(fs::read_to_string(&starts).unwrap(), "start\n");
}

#[test]
fn shared_mcp_only_discovery_needs_the_keyring_and_neither_lists_nor_probes_start_a_disabled_server() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("books.py");
    let starts = source.with_extension("starts");
    let cache = ToolCache::for_settings(Some(&dir.path().join("settings")));
    let keys = MemoryKeyring::unlocked();
    let mut server = save(keys.as_ref(), command(&source), None, "dummy-private-key");
    program(&source, "read");
    server.setup.enabled = false;
    cache.refresh(&server, keys.as_ref(), &AtomicBool::new(false));
    assert!(!starts.exists());
    server.setup.enabled = true;
    assert!(list(&cache, &server)["error"].is_object());
    assert!(!starts.exists());
    cache.refresh(&server, keys.as_ref(), &AtomicBool::new(false));
    let file = cache.path.as_ref().unwrap().join(name(&server).unwrap());
    let bytes = fs::read_to_string(&file).unwrap();
    assert!(!bytes.contains("dummy-private-key") && !bytes.contains("omit-me"));
    assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
    keys.set_locked(true);
    assert_eq!(cache.check(&server, keys.as_ref()), Err(secrets::LOCKED));
    let saved = list(&cache, &server);
    assert_eq!(saved["result"]["tools"][0]["description"], "Search [redacted]");
    assert!(
        saved["result"]["tools"][0]["inputSchema"]["properties"]["field"]
            .get("default")
            .is_none()
    );
    assert_eq!(fs::read_to_string(&starts).unwrap(), "start\n");
    keys.set_locked(false);
    let replacement = save(
        keys.as_ref(),
        server.setup.clone(),
        Some(server.clone()),
        "replacement-value",
    );
    assert_ne!(name(&replacement), name(&server));
    assert!(cache.load(&replacement).is_err());
    let running = cache.session(&server, &Values::new());
    cache.retain(std::slice::from_ref(&replacement), &AtomicBool::new(false));
    assert!(!file.exists());
    assert_eq!(running.save(&Tools::default()), Err(WRITE_FAILED));
    assert!(!file.exists());
    cache.refresh(&replacement, keys.as_ref(), &AtomicBool::new(false));
    assert_eq!(fs::read_to_string(&starts).unwrap(), "start\nstart\n");
    assert_eq!(list(&cache, &replacement)["result"]["tools"][0]["name"], "read");
}

#[test]
fn shared_mcp_cancelling_a_refresh_during_a_keyring_read_skips_startup_and_publication() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("books.py");
    program(&source, "read");
    let cache = ToolCache::for_settings(Some(&dir.path().join("settings")));
    let keys = MemoryKeyring::unlocked();
    let server = save(keys.as_ref(), command(&source), None, "dummy-private-key");
    let file = cache.path.as_ref().unwrap().join(name(&server).unwrap());
    let cancelled = AtomicBool::new(false);
    let (release, gate) = std::sync::mpsc::channel();
    keys.delay_next_read(gate);
    std::thread::scope(|scope| {
        scope.spawn(|| cache.refresh(&server, keys.as_ref(), &cancelled));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !file.exists() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        cancelled.store(true, Ordering::Release);
        cache.retain(&[], &AtomicBool::new(false));
        release.send(()).unwrap();
    });
    assert!(!source.with_extension("starts").exists());
    assert!(!file.exists());
}

#[test]
fn shared_mcp_rechecks_an_expired_list_and_a_replaced_program_independently_of_listing() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("server.py");
    let starts = source.with_extension("starts");
    let cache = ToolCache::for_settings(Some(&dir.path().join("settings")));
    let keys = MemoryKeyring::unlocked();
    let server = save(keys.as_ref(), command(&source), None, "dummy-private-key");
    program(&source, "read");
    cache.refresh(&server, keys.as_ref(), &AtomicBool::new(false));
    cache.refresh(&server, keys.as_ref(), &AtomicBool::new(false));
    assert_eq!(fs::read_to_string(&starts).unwrap(), "start\n");
    let replacement = dir.path().join("new");
    program(&replacement, "new");
    fs::rename(&replacement, &source).unwrap();
    cache.refresh(&server, keys.as_ref(), &AtomicBool::new(false));
    assert_eq!(list(&cache, &server)["result"]["tools"][0]["name"], "new");
    let file = cache.path.as_ref().unwrap().join(name(&server).unwrap());
    let mut saved = cache.read(&server).unwrap();
    saved.checked = SystemTime::now().checked_sub(AGE).unwrap();
    fs::write(&file, serde_json::to_vec(&saved).unwrap()).unwrap();
    assert_eq!(list(&cache, &server)["result"]["tools"][0]["name"], "new");
    assert_eq!(fs::read_to_string(&starts).unwrap(), "start\nstart\n");
    cache.refresh(&server, keys.as_ref(), &AtomicBool::new(false));
    assert_eq!(fs::read_to_string(&starts).unwrap(), "start\nstart\nstart\n");
    let mut other = server.clone();
    other.setup.excluded.push("other".into());
    assert!(cache.load(&other).is_err());
    fs::write(&source, "print('not an MCP message', flush=True)").unwrap();
    cache.refresh(&server, keys.as_ref(), &AtomicBool::new(false));
    assert_eq!(list(&cache, &server)["result"]["tools"][0]["name"], "new");
}

#[test]
fn shared_mcp_rejects_corrupt_oversized_replayed_and_nonprivate_cache_entries() {
    let dir = tempfile::tempdir().unwrap();
    let cache = ToolCache::for_settings(Some(&dir.path().join("settings")));
    let keys = MemoryKeyring::unlocked();
    let server = save(
        keys.as_ref(),
        command(&dir.path().join("books.py")),
        None,
        "dummy-private-key",
    );
    cache.reserve(&server).unwrap();
    let session = cache.session(&server, &Values::new());
    session.save(&Tools::default()).unwrap();
    let folder = cache.path.as_ref().unwrap();
    let file = folder.join(name(&server).unwrap());
    let original = fs::read(&file).unwrap();
    assert_eq!(cache.load(&server).unwrap().len(), 0);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(cache.load(&server), Err(UNAVAILABLE));
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(&file, b"{").unwrap();
    assert_eq!(cache.load(&server), Err(UNAVAILABLE));
    let mut doc: Value = serde_json::from_slice(&original).unwrap();
    doc["tools"]["definitions"] = json!([{"name":"bad"}]);
    fs::write(&file, doc.to_string()).unwrap();
    assert_eq!(cache.load(&server), Err(UNAVAILABLE));
    fs::File::create(&file).unwrap().set_len(LIMIT + 1).unwrap();
    assert_eq!(cache.load(&server), Err(UNAVAILABLE));
    let mut other = server.clone();
    other.setup.name = "maps".into();
    let replay = folder.join(name(&other).unwrap());
    fs::rename(&file, &replay).unwrap();
    fs::write(&replay, &original).unwrap();
    assert_eq!(cache.load(&other), Err(UNAVAILABLE));
    symlink(&replay, &file).unwrap();
    assert_eq!(cache.load(&server), Err(UNAVAILABLE));
    session.save(&Tools::default()).unwrap();
    assert_eq!(fs::read(&replay).unwrap(), original);
    assert_eq!(cache.load(&server).unwrap().len(), 0);
}

proptest! {
    #[test]
    fn shared_mcp_separates_saved_tools_by_every_public_setting_and_revision(
        field in 0..8usize, text in "[a-z]{1,16}",
    ) {
        let mut base = SharedMcpServer {
            id: "0123456789ab".into(), revision: "1".repeat(32),
            setup: command(Path::new("/example/server.py")),
        };
        let original = name(&base).unwrap();
        match field {
            0 => base.id = "0123456789ac".into(),
            1 => base.revision = "2".repeat(32),
            2 => base.setup.name.push_str(&text),
            3 => base.setup.variables.push(text),
            4 => base.setup.target = McpTarget::Command { program: text, args: Vec::new() },
            5 => base.setup.excluded.push(text),
            6 => base.setup.enabled = false,
            _ => base.setup.start_with_session = true,
        }
        prop_assert_ne!(name(&base).unwrap(), original);
    }
}

#[test]
fn shared_mcp_a_superseded_probe_cannot_reserve_its_removed_revision() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("server.py");
    let cache = ToolCache::for_settings(Some(&dir.path().join("settings")));
    let keys = MemoryKeyring::unlocked();
    let server = save(keys.as_ref(), command(&source), None, "dummy-private-key");
    let retiring = cache.session(&server, &Values::new());
    let cancelled = AtomicBool::new(true);
    assert!(cache.discover_if_current(&server, keys.as_ref(), &cancelled).is_err());
    assert_eq!(retiring.save(&Tools::default()), Err(WRITE_FAILED));
    assert!(cache.load(&server).is_err());
}

#[test]
fn shared_mcp_a_list_already_offered_survives_removal_for_that_adapter_only() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("server.py");
    program(&source, "read");
    let cache = ToolCache::for_settings(Some(&dir.path().join("settings")));
    let keys = MemoryKeyring::unlocked();
    let server = save(keys.as_ref(), command(&source), None, "dummy-private-key");
    assert_eq!(cache.check(&server, keys.as_ref()), Ok(1));
    cache.clone().retain(&[], &AtomicBool::new(true));
    assert_eq!(cache.load(&server).unwrap().len(), 1);
    let mut live = cache.session(&server, &Values::new());
    let mut waiting = session::Waiting::default();
    let mut init = Vec::new();
    crate::shared_mcp::send(&mut init, &crate::shared_mcp::initialize()).unwrap();
    waiting
        .wait(&server, &mut live, &mut Cursor::new(init), &mut Vec::new())
        .unwrap();
    cache.retain(&[], &AtomicBool::new(false));
    assert!(cache.load(&server).is_err());
    let mut output = Vec::new();
    let mut input = Vec::new();
    crate::shared_mcp::send(&mut input, &json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})).unwrap();
    waiting
        .wait(&server, &mut live, &mut Cursor::new(input), &mut output)
        .unwrap();
    let reply: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(reply["result"]["tools"][0]["name"], "read");
    let tools = live.load().unwrap().clone();
    assert_eq!(live.save(&tools), Err(WRITE_FAILED));
}
