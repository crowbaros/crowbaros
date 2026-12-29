// SPDX-License-Identifier: MIT

use super::{LeverSettings, MemoryKeyring, TempDir, bytes_contain, make_service, wait_for_probe};
use crate::common::{LIMIT, mcp_reply, mcp_request};
use crowbar_fs::inotify::Inotify;
use crowbar_protocol::lever::{
    ANTIGRAVITY_INSTANCE_ID, CLAUDE_CODE_INSTANCE_ID, CODEX_INSTANCE_ID, OPENCODE_INSTANCE_ID,
};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn profiles(dir: &Path) -> LeverSettings {
    let mut settings = LeverSettings::default();
    for instance in &mut settings.instances {
        let profile = dir.join(&instance.id);
        fs::create_dir_all(&profile).unwrap();
        instance.config_dir = Some(profile.display().to_string());
        instance.env.insert("HOME".into(), dir.display().to_string());
        if instance.id == OPENCODE_INSTANCE_ID {
            instance.env.insert(
                "OPENCODE_CONFIG".into(),
                profile.join("custom.json").display().to_string(),
            );
            instance.env.insert("OPENCODE_CONFIG_CONTENT".into(), "{}".into());
        }
        instance.enabled = true;
    }
    settings
}

fn choose(preview: &Value, choices: &[(usize, &str)]) -> Value {
    let rows: Vec<_> = choices
        .iter()
        .map(|(index, name)| json!({"index":index, "name":name}))
        .collect();
    json!({"op":"import-mcp-servers", "preview":preview["id"], "selected": rows})
}

#[test]
fn shared_mcp_a_concurrent_edit_waits_for_rollback_and_reports_a_late_keyring_lock() {
    for locked in [false, true] {
        let dir = TempDir::new();
        let keys = MemoryKeyring::unlocked();
        let (mut service, mut log, _, path, ..) = make_service(&dir, Some(profiles(&dir.0)), Arc::clone(&keys));
        wait_for_probe(&mut service, &mut log);
        let request = json!({"op":"change-mcp-servers","action":"save","setup":{
            "name":"books","target":{"transport":"command","program":"books"},
            "enabled":true, "variables":["KEY"]
        },"values":{"KEY":"example-staged"}});
        let peer = 345;
        let outcome = service.handle_request(peer, true, false, &request, &mut log);
        assert!(outcome.reply.is_none());
        let deadline = Instant::now() + LIMIT;
        let staged = || keys.holds_value(r#"{"KEY":"example-staged"}"#);
        while !staged() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        fs::write(&path, b"{}").unwrap();
        keys.set_locked(locked);
        let reply = mcp_reply(&mut service, &mut log, peer);
        assert_eq!(reply["code"], if locked { "keyring-error" } else { "refused" });
        assert!(!reply.to_string().contains("example-staged"));
        assert_eq!(staged(), locked);
        assert_eq!(fs::read(&path).unwrap(), b"{}");
        service.shutdown(&mut log).unwrap();
    }
}

#[test]
fn only_explicit_import_reads_four_private_sources_and_copies_the_selected_values() {
    let dir = TempDir::new();
    let keys = MemoryKeyring::unlocked();
    let settings = profiles(&dir.0);
    let claude = dir.0.join(CLAUDE_CODE_INSTANCE_ID).join(".claude.json");
    let codex = dir.0.join(CODEX_INSTANCE_ID).join("config.toml");
    let opencode = dir.0.join(OPENCODE_INSTANCE_ID).join("opencode.jsonc");
    let agy = dir.0.join(ANTIGRAVITY_INSTANCE_ID).join("config/mcp_config.json");
    fs::create_dir_all(agy.parent().unwrap()).unwrap();
    let originals = [
        (&claude, json!({"mcpServers":{
            "books":{"command":"book-server","args":["--catalog","private-argument"],"env":{"KEY":"example-one"}},
            "legacy":{"type":"sse","url":"https://example.org/legacy"},
            "unsafe":{"command":"no","args":["--token=example-unsafe"]}
        }}).to_string()),
        (&codex, r#"[mcp_servers.books]
command = "book-server"
args = ["--catalog", "private-argument"]
env = { KEY = "example-one" }

[mcp_servers.web]
url = "https://example.org/private-path"
http_headers = { Authorization = "Bearer example-web" }

[mcp_servers.indirect]
url = "https://example.org/restricted"
bearer_token_env_var = "EXAMPLE_REFERENCE"
"#.to_owned()),
        (&opencode, r#"{
          "mcp": {
            "books": {"type":"local", "command":["book-server","--catalog","private-argument"], "environment":{"KEY":"example-two"}},
            "outside": {"type":"remote","url":"https://example.org/mcp","headers":{"Key":"{file:/example-unread}"}},
          },
        }"#.to_owned()),
        (&agy, json!({"mcpServers":{
            "web":{"serverUrl":"https://example.org/private-path","headers":{"Authorization":"Bearer example-web"}},
            "notes":{"command":"note-server","env":{"KEY":"example-notes"},"disabled":true},
            "restricted":{"command":"other","includeTools":["read"]}
        }}).to_string()),
    ];
    for (file, text) in &originals {
        fs::write(file, text).unwrap();
    }
    let (mut service, mut log, _, path, db, log_file) = make_service(&dir, Some(settings), Arc::clone(&keys));
    wait_for_probe(&mut service, &mut log);
    let monitor = Inotify::new().unwrap();
    monitor.add_watch(&agy, libc::IN_OPEN).unwrap();
    let list = json!({"op":"mcp-servers"});
    let inspect = json!({"op":"preview-mcp-servers"});
    let config = json!({"op":"change-mcp-servers","action":"save","setup":{
        "name":"manual","target":{"transport":"command","program":"manual-server"},"enabled":true
    }});
    assert_eq!(mcp_request(&mut service, &mut log, &config)["reply"], "ok");
    let saved = mcp_request(&mut service, &mut log, &list);
    assert_eq!(saved["servers"].as_array().unwrap().len(), 1);
    let uninvited = json!({"op":"import-mcp-servers", "preview":"invalid","selected":[{"index":0,"name":"books"}]});
    assert_eq!(mcp_request(&mut service, &mut log, &uninvited)["code"], "refused");
    assert!(monitor.read(1024).events.is_empty());
    let preview = mcp_request(&mut service, &mut log, &inspect);
    assert!(!monitor.read(1024).events.is_empty());
    assert_eq!(preview["reply"], "mcp-preview", "{preview}");
    let entries = preview["entries"].as_array().unwrap();
    let index = |name: &str, source: &str| {
        entries
            .iter()
            .position(|item| item["name"] == name && item["sources"].to_string().contains(source))
            .unwrap_or_else(|| panic!("missing {name} from {source}"))
    };
    let first = index("books", "Claude Code");
    let second = index("books", "OpenCode");
    let web = index("web", "Antigravity");
    let notes = index("notes", "Antigravity");
    assert_eq!(entries.iter().filter(|e| e["selectable"] == true).count(), 4);
    assert_eq!(index("books", "Codex"), first);
    assert_ne!(first, second);
    assert_eq!(index("web", "Codex"), web);
    for item in [first, second] {
        assert_eq!(entries[item]["conflict"], true);
    }
    for name in ["unsafe", "legacy", "indirect", "outside", "restricted"] {
        let row = &entries[index(name, "")];
        assert_eq!(row["selectable"], false);
        assert!(row["detail"].as_str().is_some_and(|s| !s.is_empty()));
    }
    for hidden in [
        "example-one",
        "example-two",
        "example-web",
        "example-notes",
        "example-unsafe",
        "EXAMPLE_REFERENCE",
        "private-argument",
        "private-path",
        "example-unread",
    ] {
        assert!(!preview.to_string().contains(hidden));
    }
    assert!(!keys.holds_value(r#"{"KEY":"example-one"}"#));
    let conflict = choose(&preview, &[(first, "books"), (second, "BOOKS")]);
    assert_eq!(mcp_request(&mut service, &mut log, &conflict)["code"], "refused");
    let disabled = choose(&preview, &[(index("legacy", ""), "turn-on")]);
    assert_eq!(mcp_request(&mut service, &mut log, &disabled)["code"], "refused");
    let selected = choose(&preview, &[(first, "book-list"), (web, "web"), (notes, "notes")]);
    assert_eq!(mcp_request(&mut service, &mut log, &selected)["reply"], "ok");
    assert_eq!(mcp_request(&mut service, &mut log, &selected)["code"], "refused");
    assert!(keys.holds_value(r#"{"KEY":"example-one"}"#));
    assert!(keys.holds_value(r#"{"Authorization":"Bearer example-web"}"#));
    assert!(keys.holds_value(r#"{"KEY":"example-notes"}"#));
    assert!(!keys.holds_value(r#"{"KEY":"example-two"}"#));
    let after = mcp_request(&mut service, &mut log, &list);
    let servers = after["servers"].as_array().unwrap();
    assert_eq!(servers.len(), 4);
    assert_eq!(servers[1]["server"]["setup"]["name"], "book-list");
    assert_eq!(servers[3]["server"]["setup"]["enabled"], false);
    let another = mcp_request(&mut service, &mut log, &inspect);
    assert_eq!(another["entries"][first]["selectable"], false);
    assert_eq!(another["entries"][web]["selectable"], false);
    assert_eq!(another["entries"][second]["selectable"], true);
    for (file, text) in &originals {
        assert!(fs::read_to_string(file).unwrap() == *text);
    }
    for file in [
        path,
        db.clone(),
        db.with_extension("sqlite-wal"),
        db.with_extension("sqlite-shm"),
        log_file,
    ] {
        if file.exists() {
            let data = fs::read(file).unwrap();
            for private in [
                "example-one",
                "example-two",
                "example-web",
                "example-notes",
                "example-unsafe",
                "example-unread",
            ] {
                assert!(!bytes_contain(&data, private.as_bytes()));
            }
        }
    }
    service.shutdown(&mut log).unwrap();
}

#[test]
fn a_private_value_changed_after_preview_invalidates_the_selection_and_a_locked_keyring_saves_nothing() {
    let dir = TempDir::new();
    let settings = profiles(&dir.0);
    let keys = MemoryKeyring::unlocked();
    let source = dir.0.join(CLAUDE_CODE_INSTANCE_ID).join(".claude.json");
    let write = |value: &str| {
        let doc = json!({"mcpServers":{
            "first":{"command":"first-program"},
            "second":{"command":"second-program","env":{"KEY":value}}
        }});
        fs::write(&source, doc.to_string()).unwrap();
    };
    write("example-old");
    let (mut service, mut log, _, path, ..) = make_service(&dir, Some(settings), Arc::clone(&keys));
    wait_for_probe(&mut service, &mut log);
    let before = fs::read(&path).unwrap();
    let inspect = json!({"op":"preview-mcp-servers"});
    let preview = mcp_request(&mut service, &mut log, &inspect);
    let choices = [(0, "first"), (1, "second")];
    write("example-new");
    let stale = mcp_request(&mut service, &mut log, &choose(&preview, &choices));
    assert_eq!(stale["code"], "refused");
    assert!(!stale.to_string().contains("example-"));
    let next = mcp_request(&mut service, &mut log, &inspect);
    assert_eq!(preview["entries"], next["entries"]);
    assert_ne!(preview["id"], next["id"]);
    keys.set_locked(true);
    let locked = mcp_request(&mut service, &mut log, &choose(&next, &choices));
    assert!(locked["message"].as_str().unwrap().contains("locked"));
    assert_eq!(fs::read(&path).unwrap(), before);
    keys.set_locked(false);
    assert_eq!(
        mcp_request(&mut service, &mut log, &choose(&next, &choices))["reply"],
        "ok"
    );
    assert!(keys.holds_value(r#"{"KEY":"example-new"}"#));
    service.shutdown(&mut log).unwrap();
}

#[test]
fn shared_mcp_review_reload_retires_only_gone_or_replaced_keys_and_retries_after_unlock() {
    let dir = TempDir::new();
    let keys = MemoryKeyring::unlocked();
    let (mut service, mut log, _, path, ..) = make_service(&dir, Some(profiles(&dir.0)), Arc::clone(&keys));
    wait_for_probe(&mut service, &mut log);
    for name in ["keep", "gone", "changed", "restored"] {
        let request = json!({"op":"change-mcp-servers","action":"save","setup":{
            "name":name,"target":{"transport":"command","program":"books"},
            "enabled":true,"variables":["KEY"]
        },"values":{"KEY":format!("dummy-{name}")}});
        assert_eq!(mcp_request(&mut service, &mut log, &request)["reply"], "ok");
    }
    let contains = |name: &str| keys.holds_value(&json!({"KEY":format!("dummy-{name}")}).to_string());
    let mut file = service.settings_snapshot().clone();
    file.mcp_servers[0].setup.enabled = false;
    file.mcp_servers[0].setup.name = "renamed".into();
    let restore = file.mcp_servers.pop().unwrap();
    file.mcp_servers[2].revision = "0".repeat(32);
    file.mcp_servers.remove(1);
    keys.set_locked(true);
    let reload =
        |settings: &LeverSettings, service: &mut crowbar_lever::service::Service, log: &mut crowbar_lever::log::Log| {
            crowbar_lever::settings::write_settings_file(&path, settings).unwrap();
            service.on_settings_changed(log);
            assert_eq!(service.settings_snapshot().mcp_servers, settings.mcp_servers);
        };
    reload(&file, &mut service, &mut log);
    file.mcp_servers.push(restore);
    reload(&file, &mut service, &mut log);
    assert!(contains("keep") && contains("restored"));
    keys.set_locked(false);
    service.on_keyring_changed(&mut log);
    let deadline = Instant::now() + Duration::from_secs(5);
    while contains("gone") || contains("changed") {
        assert!(Instant::now() < deadline, "orphaned values remain");
        service.on_probe_ready(&mut log);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(contains("keep") && contains("restored"));
    service.shutdown(&mut log).unwrap();
}
