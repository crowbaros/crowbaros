// SPDX-License-Identifier: MIT

use super::*;
use crate::{Identity, fingerprint};
use rustls::{ServerConnection, StreamOwned};
use serde_json::json;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::Arc;

#[test]
fn wildcard_binding_does_not_require_a_multicast_route_at_startup() {
    let listener = DiscoveryListener::bind_at((Ipv4Addr::UNSPECIFIED, 0).into()).unwrap();
    assert_ne!(listener.socket().local_addr().unwrap().port(), 0);
}

#[test]
fn explicit_null_announce_is_a_reply_not_a_request() {
    let mut packet = json!(Announcement::local("Phone", &"f".repeat(64), PORT));
    packet["announce"] = serde_json::Value::Null;
    assert!(!serde_json::from_value::<Announcement>(packet).unwrap().announce);
}

#[test]
fn published_multicast_shape_round_trips_on_loopback_and_expires_from_the_latest_packet() {
    let first = DiscoveryListener::bind_at("127.0.0.1:0".parse().unwrap()).unwrap();
    let second = DiscoveryListener::bind_at("127.0.0.1:0".parse().unwrap()).unwrap();
    let mut buffer = [0; MAX_ANNOUNCEMENT + 1];
    assert!(second.receive(&mut buffer).unwrap().is_none());
    let mut local = Announcement::local("Desk", &"a".repeat(64), PORT);
    local.announce = true;
    let packet = announcement_bytes(&local).unwrap();
    let expected = json!({
        "alias":"Desk", "version":"2.0", "deviceModel":"CrowbarOS", "deviceType":"desktop",
        "fingerprint":"A".repeat(64), "port":53317, "protocol":"https", "announce":true
    });
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&packet).unwrap(), expected);
    let destination = second.socket().local_addr().unwrap();
    first.socket().send_to(&packet, destination).unwrap();
    let (length, source) = second.receive(&mut buffer).unwrap().unwrap();
    let mut nearby = Discovery::new();
    let peer = nearby.parse_and_add(source, &buffer[..length], 1).unwrap();
    assert_eq!(peer.address, source.ip().to_string());
    assert_eq!(peer.port, PORT);
    assert!(!peer.trusted);
    local.fingerprint.make_ascii_lowercase();
    local.alias = "Updated".into();
    let latest = nearby.announce(destination, local, 10).unwrap();
    assert_eq!(nearby.peers(10 + PEER_TTL.as_secs() - 1), [latest]);
    assert!(nearby.peers(10 + PEER_TTL.as_secs()).is_empty());
}

#[test]
fn unverified_announcements_cannot_redirect_a_live_device_or_prolong_its_address() {
    let mut discovery = Discovery::new();
    let first = "192.0.2.1:53317".parse().unwrap();
    let second = "192.0.2.2:53317".parse().unwrap();
    let mut info = Announcement::local("Desk", &"a".repeat(64), PORT);
    let peer = discovery.announce(first, info.clone(), 1).unwrap();
    assert!(discovery.announce(second, info.clone(), 2).is_err());
    info.port += 1;
    assert!(discovery.announce(first, info.clone(), 3).is_err());
    assert_eq!(discovery.peers(4), [peer]);
    assert!(discovery.announce(second, info.clone(), 1 + PEER_TTL.as_secs()).is_ok());
    let moved = discovery.record(first, info, 2 + PEER_TTL.as_secs(), true).unwrap();
    assert_eq!(moved.address, first.ip().to_string());
}

#[test]
fn malformed_oversized_or_unencrypted_devices_never_enter_the_cache() {
    let mut nearby = Discovery::new();
    let source = "192.0.2.4:53317".parse().unwrap();
    for (field, value) in [
        ("fingerprint", json!("bogus")),
        ("port", json!(0)),
        ("protocol", json!("http")),
        ("version", json!("1.0")),
        ("alias", json!("\u{1b}")),
        ("deviceModel", json!("x".repeat(129))),
    ] {
        let mut packet = json!(Announcement::local("Desk", &"a".repeat(64), PORT));
        packet[field] = value;
        assert!(
            nearby
                .parse_and_add(source, &serde_json::to_vec(&packet).unwrap(), 1)
                .is_err()
        );
    }
    assert!(nearby.parse_and_add(source, &vec![0; MAX_ANNOUNCEMENT + 1], 1).is_err());
    assert!(nearby.peers(1).is_empty());
    for index in 0..MAX_PEERS {
        nearby
            .announce(source, Announcement::local("Desk", &format!("{index:064x}"), PORT), 10)
            .unwrap();
    }
    let extra = Announcement::local("Phone", &"a".repeat(64), PORT);
    assert!(nearby.announce(source, extra.clone(), 11).is_err());
    assert_eq!(nearby.peers(11).len(), MAX_PEERS);
    assert!(nearby.announce(source, extra, 10 + PEER_TTL.as_secs()).is_ok());
}

fn registration_response(status: &str, body: &[u8], wrong_pin: bool) -> Result<Announcement, DiscoveryError> {
    let dir = tempfile::tempdir().unwrap();
    let server = Identity::load_or_generate(&dir.path().join("server")).unwrap();
    let client = Identity::load_or_generate(&dir.path().join("client")).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let local = Announcement::local("Desk", &client.fingerprint, PORT);
    let mut announcement = Announcement::local("Nearby", &server.fingerprint, address.port());
    if wrong_pin {
        announcement.fingerprint.clone_from(&client.fingerprint);
    }
    let peer = Discovery::new().announce(address, announcement, 1).unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let (socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let connection = ServerConnection::new(Arc::new(server.server_config().unwrap())).unwrap();
            let mut tls = StreamOwned::new(connection, socket);
            let mut reader = BufReader::new(&mut tls);
            let mut line = String::new();
            if wrong_pin {
                assert!(reader.read_line(&mut line).is_err());
                return;
            }
            reader.read_line(&mut line).unwrap();
            assert_eq!(line, "POST /api/localsend/v2/register HTTP/1.1\r\n");
            let mut length = None;
            loop {
                line.clear();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = Some(value.trim().parse::<usize>().unwrap());
                }
            }
            let mut data = vec![0; length.unwrap()];
            reader.read_exact(&mut data).unwrap();
            assert_eq!(serde_json::from_slice::<Announcement>(&data).unwrap(), local);
            assert_eq!(
                fingerprint(&tls.conn.peer_certificates().unwrap()[0]),
                client.fingerprint
            );
            write!(
                tls,
                "HTTP/1.1 {status}\r\nConnection: close\r\nLocation: /unexpected\r\nContent-Length: {}\r\n\r\n",
                body.len()
            )
            .unwrap();
            tls.write_all(body).unwrap();
            tls.flush().unwrap();
        });
        let result = register(&client, &peer, &local);
        if let Ok(remote) = &result {
            assert_eq!(remote.fingerprint, server.fingerprint);
            assert_eq!(remote.port, address.port());
            assert_eq!(remote.protocol, "https");
        }
        result
    })
}

#[test]
fn registration_uses_the_verified_certificate_and_defaults_omitted_fields() {
    let body = br#"{"alias":"Phone","version":"2.0","deviceType":null,"deviceModel":null,"download":true}"#;
    let remote = registration_response("200 OK", body, false).unwrap();
    assert_eq!(remote.alias, "Phone");
    assert!(remote.device_type.is_empty() && remote.device_model.is_empty() && !remote.announce);
    let mismatch = json!({"alias":"Phone","version":"2.0","fingerprint":"a".repeat(64)});
    assert!(registration_response("200 OK", &serde_json::to_vec(&mismatch).unwrap(), false).is_err());
    assert!(registration_response("200 OK", body, true).is_err());
    assert!(registration_response("302 Found", body, false).is_err());
    assert!(registration_response("200 OK", &vec![b' '; MAX_ANNOUNCEMENT + 1], false).is_err());
}

#[test]
fn registration_and_discovery_require_a_specific_unicast_device_address() {
    let dir = tempfile::tempdir().unwrap();
    let local = Identity::load_or_generate(dir.path()).unwrap();
    let announcement = Announcement::local("Desk", &local.fingerprint, PORT);
    let mut discovery = Discovery::new();
    let mut peer = discovery
        .announce("192.0.2.1:53317".parse().unwrap(), announcement.clone(), 1)
        .unwrap();
    peer.port = 0;
    assert!(peer_address(&peer).is_err());
    peer.port = PORT;
    for ip in ["0.0.0.0", "224.0.0.167", "255.255.255.255", "::", "ff02::1"] {
        let address = SocketAddr::new(ip.parse().unwrap(), PORT);
        assert!(matches!(
            discovery.announce(address, announcement.clone(), 1),
            Err(DiscoveryError::Invalid)
        ));
        peer.address = ip.into();
        assert!(matches!(
            register(&local, &peer, &announcement),
            Err(DiscoveryError::Invalid)
        ));
    }
}
