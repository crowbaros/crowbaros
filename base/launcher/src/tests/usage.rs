// SPDX-License-Identifier: MIT

use super::{
    FakeRunner, Home, MAX_IN_FLIGHT, SHELL_UID, accept_shell_connections, ask, exchange_json, person, test_shell_server,
};
use crowbar_protocol::launcher::{LauncherUsage, MAX_REPLY_BYTES, Reply};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::{fs::PermissionsExt, net::UnixListener},
    sync::Barrier,
};
use tempfile::TempDir;

fn request(home: &Home, peer: u32, body: &Value) -> Value {
    let (reply, commands) = ask(format!("{body}\n").as_bytes(), peer, &person(home.path()));
    assert!(commands.is_empty());
    reply
}

#[test]
fn usage_is_private_survives_a_restart_and_only_accepts_bounded_choices_from_the_shell() {
    let home = Home::new();
    let read = json!({"op":"launcher_usage"});
    let record = json!({"op":"record_launcher_use","id":"foot.desktop","query":"term"});
    let path = home.path().join(".local/state/crowbaros/launcher.json");
    assert_eq!(request(&home, SHELL_UID, &read), json!({"ok":true,"entries":[]}));
    for body in [&read, &record] {
        assert_eq!(request(&home, SHELL_UID + 1, body)["ok"], false);
    }
    for bad in [
        json!({"op":"record_launcher_use", "id":""}),
        json!({"op":"record_launcher_use", "id":"a".repeat(256)}),
        json!({"op":"record_launcher_use", "id":"one", "query":"a".repeat(49)}),
        json!({"op":"record_launcher_use", "id":"one", "query":"two words"}),
        json!({"op":"record_launcher_use", "id":"one", "query":null}),
        json!({"op":"record_launcher_use", "id":"one", "last_used":1}),
        json!({"op":"record_launcher_use", "id":"one", "path":"other"}),
        json!({"op":"launcher_usage", "path":"other"}),
    ] {
        assert_eq!(request(&home, SHELL_UID, &bad)["ok"], false);
    }
    assert!(!path.exists());
    assert_eq!(request(&home, SHELL_UID, &record), json!({"ok":true}));
    let Reply::Accepted(usage) =
        serde_json::from_value::<Reply<LauncherUsage>>(request(&home, SHELL_UID, &read)).unwrap()
    else {
        panic!("The shell could not read its choice");
    };
    assert_eq!(usage.entries().len(), 2);
    assert_eq!(usage.entries()[0].id, "foot.desktop");
    assert_eq!(usage.entries()[1].query.as_deref(), Some("term"));
    assert!(usage.entries()[0].last_used > 0);
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(
        fs::metadata(path.parent().unwrap()).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        serde_json::from_slice::<LauncherUsage>(&fs::read(path).unwrap()).unwrap(),
        usage
    );
}

#[test]
fn history_never_follows_a_link_or_reads_a_large_or_invalid_file() {
    let read = json!({"op":"launcher_usage"});
    let record = json!({"op":"record_launcher_use","id":"one"});
    let home = Home::new();
    let other = TempDir::new().unwrap();
    let local = home.path().join(".local");
    std::os::unix::fs::symlink(other.path(), &local).unwrap();
    for body in [&read, &record] {
        assert_eq!(request(&home, SHELL_UID, body)["ok"], false);
    }
    assert_eq!(fs::read_dir(other.path()).unwrap().count(), 0);
    fs::remove_file(&local).unwrap();
    let path = local.join("state/crowbaros/launcher.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let target = other.path().join("target");
    fs::write(&target, b"untouched").unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    for body in [&read, &record] {
        assert_eq!(request(&home, SHELL_UID, body)["ok"], false);
    }
    assert_eq!(fs::read(&target).unwrap(), b"untouched");
    fs::remove_file(&path).unwrap();
    fs::hard_link(&target, &path).unwrap();
    for body in [&read, &record] {
        assert_eq!(request(&home, SHELL_UID, body)["ok"], false);
    }
    fs::remove_file(&path).unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"untouched");
    let entries = (0..97)
        .map(|i| json!({"id":i.to_string(),"last_used":1,"millionths":1_000_000}))
        .collect::<Vec<_>>();
    for bytes in [
        vec![b' '; MAX_REPLY_BYTES + 1],
        b"{}".to_vec(),
        serde_json::to_vec(&json!({"entries":entries})).unwrap(),
    ] {
        fs::write(&path, &bytes).unwrap();
        assert_eq!(request(&home, SHELL_UID, &read)["ok"], false);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(request(&home, SHELL_UID, &record), json!({"ok":true}));
        let restored: LauncherUsage = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(restored.entries().len(), 1);
        assert_eq!(restored.entries()[0].id, "one");
    }
}

#[test]
fn simultaneous_selections_do_not_lose_counts() {
    let home = Home::new();
    let backlight = TempDir::new().unwrap();
    let sock_dir = TempDir::new().unwrap();
    let socket = sock_dir.path().join("shell.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = test_shell_server(&home, &backlight, MAX_IN_FLIGHT);
    let writers = 8;
    let accept = accept_shell_connections(server, listener, writers, FakeRunner::new);
    let barrier = Barrier::new(writers);
    std::thread::scope(|scope| {
        for _ in 0..writers {
            scope.spawn(|| {
                barrier.wait();
                let reply = exchange_json(&socket, &json!({"op":"record_launcher_use","id":"foot.desktop"}));
                assert_eq!(reply, json!({"ok":true}));
            });
        }
    });
    accept.join().unwrap();
    let reply = request(&home, SHELL_UID, &json!({"op":"launcher_usage"}));
    let Reply::Accepted(usage) = serde_json::from_value::<Reply<LauncherUsage>>(reply).unwrap() else {
        panic!("The shell could not read its history");
    };
    assert_eq!(usage.entries().len(), 1);
    let entry = &usage.entries()[0];
    assert!((entry.weight(entry.last_used) - writers as f64).abs() < 0.01);
}
