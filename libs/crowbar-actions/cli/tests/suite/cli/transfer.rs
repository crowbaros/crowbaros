// SPDX-License-Identifier: MIT

use super::{TempHome, Value};
use crowbar_protocol::transfer::{
    BrowserDropStatus, MAX_ITEMS, MAX_TEXT, Peer, Progress, Reply, Request, SOCKET_ENV, SendOutcome, SendRecord,
    TransferConfig, TransferItem, TransferRecord, TransferStatus, TrustedPeer, read_request, write_reply,
};
use serde_json::json;
use std::io::{self, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::process::Output;
use std::time::{Duration, Instant};

fn exchange(home: &TempHome, args: &[&str], stdin: Option<&str>, expected: Request, reply: Option<Reply>) -> Output {
    let path = home.root.join("socket");
    let listener = UnixListener::bind(&path).unwrap();
    listener.set_nonblocking(true).unwrap();
    let output = std::thread::scope(|scope| {
        let command = scope.spawn(|| home.run_with_env(args, stdin, &[(SOCKET_ENV, path.to_str().unwrap())]));
        let until = Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if command.is_finished() {
                        panic!(
                            "command exited before contacting the service: {:?}",
                            command.join().unwrap()
                        );
                    }
                    assert!(Instant::now() < until, "timed out waiting for {args:?}");
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(error) => panic!("{error}"),
            }
        };
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        stream.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
        assert_eq!(read_request(&mut BufReader::new(&stream)).unwrap(), expected);
        if let Some(reply) = reply {
            write_reply(&mut stream, &reply).unwrap();
        } else {
            stream.write_all(b"not JSON\n").unwrap();
        }
        drop(stream);
        command.join().unwrap()
    });
    std::fs::remove_file(path).unwrap();
    output
}

fn json_output(output: &Output) -> Value {
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stdout.len() <= 256 * 1024, "{} bytes", output.stdout.len());
    serde_json::from_slice(&output.stdout).unwrap()
}

fn fails(output: &Output, code: i32, kind: &str) {
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    assert!(output.stdout.is_empty());
    let err: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(err["error"]["kind"], kind);
}

fn peer() -> Peer {
    Peer {
        alias: "Phone".into(),
        model: "Example".into(),
        device_type: "mobile".into(),
        address: "192.0.2.1".into(),
        port: 53317,
        protocol: "https".into(),
        fingerprint: "A".repeat(64),
        expires_at: 30,
        trusted: true,
    }
}

fn config() -> TransferConfig {
    let mut config = TransferConfig::with_defaults("Desk", "/tmp/Downloads");
    config.discoverable = true;
    config
}

#[test]
fn status_and_devices_use_the_service_for_json_and_readable_output() {
    let home = TempHome::new("transfer");
    let status = TransferStatus {
        config: config(),
        browser_drop: BrowserDropStatus {
            active: true,
            staged_count: 2,
        },
        active: vec![Progress {
            id: "job".into(),
            received: 3,
            total: Some(5),
            sending: true,
        }],
        pending: vec![TransferRecord {
            id: "review".into(),
            sender: "Phone".into(),
            text: Some("Private preview".into()),
            total_bytes: 15,
            verified: true,
            ..TransferRecord::default()
        }],
        recent: vec![TransferRecord {
            id: "done".into(),
            text: Some("hello".into()),
            ..TransferRecord::default()
        }],
        ..TransferStatus::default()
    };
    let reply = Reply::Status { status };
    let out = exchange(
        &home,
        &["transfer", "status", "--json"],
        None,
        Request::Status,
        Some(reply.clone()),
    );
    let value = json_output(&out);
    assert_eq!(value["config"], json!(config()));
    assert_eq!(value["browser_drop"], json!({"active":true,"staged_count":2}));
    assert_eq!(value["active"][0]["received"], 3);
    assert_eq!(value["pending"][0]["id"], "review");
    assert_eq!(value["pending"][0]["total_bytes"], 15);
    assert_eq!(value["pending"][0]["verified"], true);
    assert!(value["pending"][0]["text"].is_null());
    assert!(!value.to_string().contains("Private preview"));
    assert_eq!(value["recent"][0]["text"], "hello");
    assert_eq!(value["truncated"], false);
    let out = exchange(&home, &["transfer", "status"], None, Request::Status, Some(reply));
    let text = String::from_utf8(out.stdout).unwrap();
    for part in [
        "Device: Desk",
        "Browser Drop: active (2 staged)",
        "Discoverable: true",
        "sending  3 bytes of 5",
        "Pending: 1",
        "Recent: 1",
    ] {
        assert!(text.contains(part), "{text}");
    }
    let reply = Reply::Devices { devices: vec![peer()] };
    let out = exchange(
        &home,
        &["transfer", "devices", "--json", "--input", "-"],
        Some("{}"),
        Request::Devices,
        Some(reply.clone()),
    );
    assert_eq!(json_output(&out), json!({"devices":[peer()], "truncated":false}));
    let out = exchange(&home, &["transfer", "devices"], None, Request::Devices, Some(reply));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("Phone  Example  trusted") && text.contains(&peer().fingerprint));
}

#[test]
fn a_declined_send_can_be_identified_by_its_id_after_the_job_ends() {
    let home = TempHome::new("transfer-declined");
    let id = "declined-job";
    let sent = exchange(
        &home,
        &["transfer", "send", "Phone", "--text", "example", "--json"],
        None,
        Request::Send {
            peer: "Phone".into(),
            items: vec![TransferItem::Text { text: "example".into() }],
        },
        Some(Reply::Sent { id: id.into() }),
    );
    let job = json_output(&sent);
    let reply = Reply::Status {
        status: TransferStatus {
            config: config(),
            outgoing: vec![SendRecord {
                id: id.into(),
                alias: peer().alias,
                fingerprint: peer().fingerprint,
                timestamp: 123,
                outcome: SendOutcome::Failed {
                    message: "Declined by the device".into(),
                },
            }],
            ..TransferStatus::default()
        },
    };
    let out = exchange(
        &home,
        &["transfer", "status", "--json"],
        None,
        Request::Status,
        Some(reply.clone()),
    );
    let status = json_output(&out);
    assert_eq!(status["outgoing"][0]["id"], job["id"]);
    assert_eq!(status["outgoing"][0]["result"], "failed");
    assert_eq!(status["outgoing"][0]["message"], "Declined by the device");
    let out = exchange(&home, &["transfer", "status"], None, Request::Status, Some(reply));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains(id) && text.contains("Declined by the device"));
}

#[test]
fn settings_change_only_the_named_fields_and_cannot_add_trust() {
    let home = TempHome::new("transfer");
    let expected = Request::Set {
        discoverable: Some(true),
        alias: Some("Desk".into()),
        download_dir: Some("/tmp/Downloads".into()),
        trust_peer: None,
        revoke_peer: Some(peer().fingerprint),
    };
    let args = [
        "transfer",
        "set",
        "--discoverable=true",
        "--alias",
        "Desk",
        "--download-dir",
        "/tmp/Downloads",
        "--revoke-peer",
        &peer().fingerprint,
        "--json",
    ];
    let reply = Reply::Config { config: config() };
    let out = exchange(&home, &args, None, expected, Some(reply.clone()));
    let value = json_output(&out);
    assert_eq!(value["alias"], "Desk");
    assert_eq!(value["trusted_peers"], json!([]));
    assert_eq!(value["truncated"], false);
    let alias = Request::Set {
        alias: Some("Desk".into()),
        discoverable: None,
        download_dir: None,
        trust_peer: None,
        revoke_peer: None,
    };
    let out = exchange(
        &home,
        &["transfer", "set", "--input", "-"],
        Some(r#"{"alias":"Desk"}"#),
        alias,
        Some(reply),
    );
    assert!(String::from_utf8(out.stdout).unwrap().contains("Device: Desk"));
}

#[test]
fn sends_preserve_item_order_and_distinguish_files_folders_urls_and_text() {
    let home = TempHome::new("transfer");
    let path = home.root.join("a=b");
    std::fs::write(&path, "test").unwrap();
    let folder = home.root.join("folder");
    std::fs::create_dir(&folder).unwrap();
    let path = path.to_str().unwrap();
    let folder = folder.to_str().unwrap();
    let items = vec![
        TransferItem::File { path: path.into() },
        TransferItem::Folder { path: folder.into() },
        TransferItem::Text { text: "a=b".into() },
        TransferItem::Url {
            url: "https://example.org".into(),
        },
    ];
    let reply = Reply::Sent { id: "job".into() };
    let args = [
        "transfer",
        "send",
        "Phone",
        path,
        folder,
        "--text=a=b",
        "--url",
        "https://example.org",
    ];
    let out = exchange(
        &home,
        &args,
        None,
        Request::Send {
            peer: "Phone".into(),
            items: items.clone(),
        },
        Some(reply.clone()),
    );
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "Started transfer job\n");
    let input = json!({"peer":peer().fingerprint, "items":items}).to_string();
    let out = exchange(
        &home,
        &["transfer", "send", "--input", "-", "--json"],
        Some(&input),
        Request::Send {
            peer: peer().fingerprint,
            items,
        },
        Some(reply),
    );
    assert_eq!(json_output(&out), json!({"id":"job"}));
}

#[test]
fn invalid_inputs_fail_before_contacting_the_service() {
    let home = TempHome::new("transfer");
    let socket = home.root.join("missing");
    let env = [(SOCKET_ENV, socket.to_str().unwrap())];
    for input in [
        &["status", "--alias", "Desk"][..],
        &["devices", "--input", "null"],
        &["set"],
        &["set", "--discoverable", "maybe"],
        &["set", "--alias", "Desk", "--alias=Desk"],
        &["set", "--trust-peer", "Phone"],
        &["set", "--input", r#"{"trust_peer":{}}"#],
        &["send", "Phone"],
        &["send", "Phone", "--text", ""],
        &["send", "Phone", "--url=file:///etc/example"],
        &[
            "send",
            "--input",
            r#"{"peer":"Phone","items":[{"kind":"file","path":"relative"}]}"#,
        ],
        &[
            "send",
            "--input",
            r#"{"peer":"Phone","items":[{"kind":"text","text":"hi"}],"extra":true}"#,
        ],
    ] {
        let mut args = vec!["transfer", "--json"];
        args.extend_from_slice(input);
        fails(&home.run_with_env(&args, None, &env), 2, "invalid-input");
    }
    let input = json!({"peer":"Phone", "items":[{"kind":"text", "text":"x".repeat(MAX_TEXT + 1)}]});
    fails(
        &home.run_with_env(
            &["transfer", "send", "--input", "-", "--json"],
            Some(&input.to_string()),
            &env,
        ),
        2,
        "invalid-input",
    );
    fails(
        &home.run_with_env(&["transfer", "status", "--json"], None, &env),
        4,
        "unavailable",
    );
}

#[test]
fn invalid_and_rejected_replies_remain_distinct() {
    let home = TempHome::new("transfer");
    for reply in [None, Some(Reply::Subscribed)] {
        let out = exchange(&home, &["transfer", "status", "--json"], None, Request::Status, reply);
        fails(&out, 1, "io-error");
    }
    let reply = Reply::Error {
        message: "No such nearby device.".into(),
    };
    let out = exchange(
        &home,
        &["transfer", "devices", "--json"],
        None,
        Request::Devices,
        Some(reply),
    );
    fails(&out, 2, "invalid-input");
}

#[test]
fn large_replies_fit_lever_and_mark_omissions_without_losing_active_or_pending_ids() {
    let home = TempHome::new("transfer");
    let record = TransferRecord {
        id: "review".into(),
        text: Some("\0".repeat(MAX_TEXT)),
        ..TransferRecord::default()
    };
    let status = TransferStatus {
        config: config(),
        browser_drop: BrowserDropStatus::default(),
        active: vec![Progress {
            id: "job".into(),
            ..Progress::default()
        }],
        pending: vec![record.clone()],
        recent: vec![record; 3],
        ..TransferStatus::default()
    };
    let out = exchange(
        &home,
        &["transfer", "status", "--json"],
        None,
        Request::Status,
        Some(Reply::Status { status }),
    );
    let value = json_output(&out);
    assert_eq!(value["truncated"], true);
    assert_eq!(value["pending"][0]["id"], "review");
    assert!(value["pending"][0]["text"].is_null());
    assert_eq!(value["recent"][0]["text"], "\0".repeat(MAX_TEXT));
    assert_eq!(value["active"][0]["id"], "job");
    let name = "🦀".repeat(128);
    let devices = (0..MAX_ITEMS)
        .map(|i| Peer {
            fingerprint: format!("{i:064x}"),
            alias: name.clone(),
            model: name.clone(),
            ..peer()
        })
        .collect();
    let out = exchange(
        &home,
        &["transfer", "devices", "--json"],
        None,
        Request::Devices,
        Some(Reply::Devices { devices }),
    );
    let value = json_output(&out);
    assert_eq!(value["truncated"], true);
    assert!((1..MAX_ITEMS).contains(&value["devices"].as_array().unwrap().len()));
    let mut huge = config();
    huge.trusted_peers = (0..MAX_ITEMS)
        .map(|i| TrustedPeer {
            fingerprint: format!("{i:064x}"),
            alias: name.clone(),
            model: name.clone(),
            trusted_at: 42,
        })
        .collect();
    let expected = Request::Set {
        alias: Some("Desk".into()),
        discoverable: None,
        download_dir: None,
        trust_peer: None,
        revoke_peer: None,
    };
    let out = exchange(
        &home,
        &["transfer", "set", "--alias", "Desk", "--json"],
        None,
        expected,
        Some(Reply::Config { config: huge }),
    );
    let value = json_output(&out);
    assert_eq!(value["truncated"], true);
    assert_eq!(value["alias"], "Desk");
    assert!((1..MAX_ITEMS).contains(&value["trusted_peers"].as_array().unwrap().len()));
}
