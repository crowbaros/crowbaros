// SPDX-License-Identifier: MIT

use super::*;
use std::io::Cursor;

fn peer() -> Peer {
    Peer {
        fingerprint: "a".repeat(64),
        alias: "Phone".into(),
        model: "Example".into(),
        device_type: "mobile".into(),
        address: "192.0.2.4".into(),
        port: 53317,
        protocol: "https".into(),
        expires_at: 30,
        trusted: false,
    }
}

fn send(items: Vec<TransferItem>) -> Request {
    Request::Send {
        peer: "Phone".into(),
        items,
    }
}

fn config() -> TransferConfig {
    let mut config = TransferConfig::with_defaults("Desk", "/home/person/Downloads");
    config.trusted_peers.push(TrustedPeer {
        fingerprint: peer().fingerprint,
        alias: "Phone".into(),
        model: "Example".into(),
        trusted_at: 10,
    });
    config
}

#[test]
fn every_request_survives_a_bounded_line() {
    let id = "session".to_owned();
    for request in [
        Request::Status,
        Request::Discoverability,
        Request::Devices,
        Request::Recent,
        Request::Events,
        Request::BrowserInterfaces,
        Request::BrowserStart {
            address: IpAddr::from([192, 0, 2, 4]),
        },
        Request::BrowserStage {
            path: "/tmp/photo".into(),
        },
        Request::BrowserUnstage { id: "opaque".into() },
        Request::BrowserStop,
        Request::Set {
            discoverable: Some(true),
            alias: Some("Desk".into()),
            download_dir: Some("/tmp/files".into()),
            trust_peer: config().trusted_peers.pop(),
            revoke_peer: None,
        },
        Request::Set {
            discoverable: Some(false),
            alias: None,
            download_dir: None,
            trust_peer: None,
            revoke_peer: Some(peer().fingerprint),
        },
        send(vec![
            TransferItem::File { path: "/tmp/a".into() },
            TransferItem::Folder { path: "/tmp/d".into() },
            TransferItem::Text { text: "\nhello".into() },
            TransferItem::Url {
                url: "https://example.org".into(),
            },
        ]),
        Request::Accept {
            id: id.clone(),
            trust: false,
        },
        Request::Accept {
            id: id.clone(),
            trust: true,
        },
        Request::Decline { id: id.clone() },
        Request::Cancel { id },
    ] {
        let mut line = Cursor::new(encode(&request, MAX_FRAME).unwrap());
        assert_eq!(read_request(&mut line).unwrap(), request);
    }
}

#[test]
fn every_reply_and_event_round_trips_including_escaped_text_and_progress() {
    let transfer = TransferRecord {
        id: "session".into(),
        sender: "Phone".into(),
        fingerprint: peer().fingerprint,
        verified: true,
        text: Some("\0".repeat(MAX_TEXT)),
        ..TransferRecord::default()
    };
    let id = transfer.id.clone();
    let status = TransferStatus {
        config: config(),
        browser_drop: BrowserDropStatus {
            active: true,
            staged_count: 1,
        },
        pending: vec![transfer.clone()],
        recent: vec![transfer.clone()],
        outgoing: [
            SendOutcome::Completed,
            SendOutcome::Cancelled,
            SendOutcome::Failed {
                message: "The device declined the transfer".into(),
            },
        ]
        .into_iter()
        .map(|outcome| SendRecord {
            id: id.clone(),
            alias: peer().alias,
            fingerprint: peer().fingerprint,
            timestamp: 12,
            outcome,
        })
        .collect(),
        active: vec![Progress {
            id: id.clone(),
            received: 7,
            total: Some(8),
            sending: true,
        }],
    };
    for reply in [
        Reply::Status { status },
        Reply::Discoverability { discoverable: true },
        Reply::Config { config: config() },
        Reply::Devices { devices: vec![peer()] },
        Reply::Sent { id: id.clone() },
        Reply::Accepted { id: id.clone() },
        Reply::Declined { id: id.clone() },
        Reply::Cancelled { id: id.clone() },
        Reply::Recent {
            items: vec![transfer.clone()],
        },
        Reply::Subscribed,
        Reply::BrowserInterfaces {
            interfaces: vec![BrowserInterface {
                name: "demo".into(),
                address: IpAddr::from([192, 0, 2, 4]),
            }],
        },
        Reply::BrowserStarted {
            url: BrowserUrl("http://192.0.2.4:8080/example".into()),
        },
        Reply::BrowserStaged {
            file: StagedFile {
                id: id.clone(),
                name: "photo".into(),
                length: 4,
            },
        },
        Reply::BrowserUnstaged { id: id.clone() },
        Reply::BrowserStopped,
        Reply::Error {
            message: "Unavailable".into(),
        },
    ] {
        let mut bytes = vec![];
        write_reply(&mut bytes, &reply).unwrap();
        assert_eq!(read_frame::<Reply>(&mut bytes.as_slice(), MAX_FRAME).unwrap(), reply);
    }
    for event in [
        Event::BrowserDropChanged {
            status: BrowserDropStatus::default(),
        },
        Event::BrowserProgress {
            id: id.clone(),
            name: "photo".into(),
            received: 1,
            total: 4,
        },
        Event::ConfigChanged { config: config() },
        Event::Discovered { peer: peer() },
        Event::TransferPending {
            transfer: transfer.clone(),
        },
        Event::TransferStarted {
            id: id.clone(),
            sending: true,
        },
        Event::TransferProgress {
            id: id.clone(),
            received: 7,
            total: Some(8),
        },
        Event::TransferCompleted { transfer },
        Event::TransferFailed {
            id: id.clone(),
            message: "Network failure".into(),
        },
        Event::TransferCancelled { id },
    ] {
        let mut bytes = vec![];
        write_event(&mut bytes, &event).unwrap();
        assert_eq!(read_frame::<Event>(&mut bytes.as_slice(), MAX_EVENT).unwrap(), event);
    }
}

#[test]
fn new_fields_are_ignored_and_required_fields_and_known_operations_remain_required() {
    let mut input = &b"{\"op\":\"accept\",\"id\":\"one\",\"extra\":true}\n"[..];
    assert_eq!(
        read_request(&mut input).unwrap(),
        Request::Accept {
            id: "one".into(),
            trust: false
        }
    );
    let reply: Reply = serde_json::from_str(r#"{"op":"sent","id":"one","extra":true}"#).unwrap();
    assert_eq!(reply, Reply::Sent { id: "one".into() });
    let event: Event = serde_json::from_str(r#"{"kind":"transfer_started","id":"one","future":1}"#).unwrap();
    assert_eq!(
        event,
        Event::TransferStarted {
            id: "one".into(),
            sending: false
        }
    );
    assert!(serde_json::from_str::<Request>(r#"{"op":"decline"}"#).is_err());
    assert!(serde_json::from_str::<Request>(r#"{"op":"future"}"#).is_err());
}

#[test]
fn bounds_include_the_newline_and_never_publish_part_of_an_oversized_frame() {
    let mut line = br#"{"op":"status"}"#.to_vec();
    line.resize(MAX_FRAME - 1, b' ');
    line.push(b'\n');
    assert_eq!(read_request(&mut line.as_slice()).unwrap(), Request::Status);
    line.insert(0, b' ');
    assert!(read_request(&mut line.as_slice()).is_err());
    assert!(read_request(&mut &br#"{"op":"status"}"#[..]).is_err());
    let mut output = vec![];
    let overhead = encode(&Reply::Error { message: String::new() }, MAX_FRAME)
        .unwrap()
        .len();
    for extra in [0, 1] {
        let reply = Reply::Error {
            message: "x".repeat(MAX_FRAME - overhead + extra),
        };
        assert_eq!(write_reply(&mut output, &reply).is_ok(), extra == 0);
        assert_eq!(output.len(), MAX_FRAME);
    }
    let event = Event::TransferCancelled {
        id: "x".repeat(MAX_EVENT),
    };
    assert!(write_event(&mut output, &event).is_err());
    assert_eq!(output.len(), MAX_FRAME);
}

#[test]
fn validation_limits_item_count_path_text_and_fingerprint_before_connecting() {
    let file = TransferItem::File {
        path: format!("/{}", "a".repeat(MAX_PATH - 1)),
    };
    assert!(send(vec![file.clone(); MAX_ITEMS]).validate().is_ok());
    assert!(send(vec![file; MAX_ITEMS + 1]).validate().is_err());
    assert!(send(vec![]).validate().is_err());
    for path in ["relative", "/a/../b", "/a\n", &format!("/{}", "a".repeat(MAX_PATH))] {
        assert!(
            send(vec![TransferItem::Folder { path: path.into() }])
                .validate()
                .is_err()
        );
    }
    let escaped = TransferItem::Text {
        text: "\0".repeat(MAX_TEXT),
    };
    assert!(encode(&send(vec![escaped.clone()]), MAX_FRAME).is_ok());
    let oversized = send(vec![escaped; 6]);
    assert_eq!(exchange(&oversized).unwrap_err().kind(), io::ErrorKind::InvalidInput);
    assert!(
        send(vec![TransferItem::Text {
            text: "a".repeat(MAX_TEXT + 1)
        }])
        .validate()
        .is_err()
    );
    assert!(
        send(vec![TransferItem::Url {
            url: "file:///etc/example".into()
        }])
        .validate()
        .is_err()
    );
    assert!(config().trusts(&"A".repeat(64)));
    assert!(!config().trusts("Phone"));
    assert!(!valid_fingerprint(&"f".repeat(63)));
    assert!(!valid_fingerprint(&"g".repeat(64)));
    assert!(valid_alias(&"π".repeat(MAX_ALIAS)));
    assert!(!valid_alias(&"π".repeat(MAX_ALIAS + 1)));
}

#[test]
fn both_ends_require_the_person_and_subscription_keeps_buffered_events() {
    assert_eq!(
        socket_path(1003),
        PathBuf::from("/run/user/1003/crowbar-transfer/socket")
    );
    let (reader, mut writer) = UnixStream::pair().unwrap();
    let uid = crowbar_ipc::current_euid();
    verify_person_peer(&reader, uid).unwrap();
    assert_eq!(
        verify_person_peer(&writer, uid.wrapping_add(1)).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    write_reply(&mut writer, &Reply::Subscribed).unwrap();
    let event = Event::Discovered { peer: peer() };
    write_event(&mut writer, &event).unwrap();
    writer.write_all(b"unfinished").unwrap();
    drop(writer);
    let mut stream = events(BufReader::new(reader)).unwrap();
    assert_eq!(stream.next().unwrap().unwrap(), event);
    assert!(stream.next().unwrap().is_err());
    assert!(stream.next().is_none());
}
