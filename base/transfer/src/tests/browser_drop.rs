// SPDX-License-Identifier: MIT

use super::*;
use crowbar_protocol::transfer::{BrowserDropStatus, BrowserUrl};
use crowbar_transfer::browser::BrowserDropConfig;
use std::io::Read;
use std::thread::JoinHandle;

fn start(fixture: &Fixture, idle: Duration) -> (UnixStream, JoinHandle<()>, Reply) {
    let shared = Arc::clone(&fixture.service.shared);
    let mut config = BrowserDropConfig::new(Ipv4Addr::LOCALHOST.into(), fixture.dir.path().join("received"));
    config.idle_timeout = idle;
    let (client, server) = UnixStream::pair().unwrap();
    client.set_read_timeout(Some(WAIT)).unwrap();
    let worker = thread::spawn(move || {
        let _ = browser::serve_config(&shared, BufReader::new(&server), Ok(config));
    });
    let reply = serde_json::from_str(&read_bounded_line(&client, MAX_FRAME).unwrap()).unwrap();
    (client, worker, reply)
}

fn owner_command(client: &mut UnixStream, request: Request) -> Reply {
    line_exchange_stream(client, &request, MAX_FRAME, WAIT, WAIT).unwrap()
}

fn endpoint(reply: Reply) -> (SocketAddr, String) {
    let Reply::BrowserStarted { url: BrowserUrl(url) } = reply else {
        panic!("expected a private link")
    };
    let (address, token) = url.strip_prefix("http://").unwrap().split_once('/').unwrap();
    (address.parse().unwrap(), token.to_owned())
}

fn upload(address: SocketAddr, token: &str, route: &str, body: &str) {
    let mut stream = TcpStream::connect_timeout(&address, WAIT).unwrap();
    stream.set_read_timeout(Some(WAIT)).unwrap();
    write!(
        stream,
        "POST /{token}/{route} HTTP/1.1\r\nHost: localhost\r\nX-Crowbar-Filename: photo.jpg\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    ).unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).unwrap();
    assert!(reply.starts_with("HTTP/1.1 201"));
}

#[test]
fn a_session_has_one_owner_and_status_shares_only_the_count() {
    let fixture = Fixture::new(local(), WAIT);
    let mut events = BufReader::new(fixture.events());
    let (mut client, worker, reply) = start(&fixture, WAIT);
    let (address, token) = endpoint(reply);
    assert!(matches!(event(&mut events), Event::BrowserDropChanged { status } if status.active));
    let (_, second, reply) = start(&fixture, WAIT);
    assert!(matches!(reply, Reply::Error { .. }));
    second.join().unwrap();

    let path = fixture.dir.path().join("staged.private");
    fs::write(&path, b"data").unwrap();
    let stage = Request::BrowserStage {
        path: path.display().to_string(),
    };
    assert!(matches!(fixture.call(stage.clone()), Reply::Error { .. }));
    let Reply::BrowserStaged { file } = owner_command(&mut client, stage) else {
        panic!("expected staging")
    };
    let status = fixture.status();
    assert_eq!(
        status.browser_drop,
        BrowserDropStatus {
            active: true,
            staged_count: 1
        }
    );
    assert!(!status.config.discoverable);
    let snapshot = serde_json::to_string(&status).unwrap();
    for private in [&token, &file.id, &file.name] {
        assert!(!snapshot.contains(private));
    }
    assert!(matches!(event(&mut events), Event::BrowserDropChanged { status } if status.staged_count == 1));
    assert!(matches!(fixture.call(Request::BrowserStop), Reply::Error { .. }));
    let remove = Request::BrowserUnstage { id: file.id };
    assert!(matches!(fixture.call(remove.clone()), Reply::Error { .. }));
    assert!(matches!(
        owner_command(&mut client, remove),
        Reply::BrowserUnstaged { .. }
    ));
    assert!(matches!(event(&mut events), Event::BrowserDropChanged { status } if status.staged_count == 0));

    upload(address, &token, "upload", "photo");
    assert!(matches!(event(&mut events), Event::BrowserProgress { total: 5, .. }));
    while !matches!(event(&mut events), Event::TransferCompleted { .. }) {}
    upload(address, &token, "text", "https://example.org");
    let status = fixture.status();
    assert_eq!(status.recent.len(), 2);
    assert_eq!(status.recent[0].text.as_deref(), Some("https://example.org"));
    assert!(status.recent[0].paths.is_empty());
    assert_eq!(fs::read(&status.recent[1].paths[0]).unwrap(), b"photo");
    assert!(
        status
            .recent
            .iter()
            .all(|item| !item.verified && item.sender == "Browser Drop")
    );
    assert!(!serde_json::to_string(&status).unwrap().contains(&token));
    assert!(fixture.notices.try_recv().is_err());
    assert_eq!(owner_command(&mut client, Request::BrowserStop), Reply::BrowserStopped);
    assert!(TcpStream::connect(address).is_err());
    worker.join().unwrap();
    assert_eq!(fixture.status().browser_drop, BrowserDropStatus::default());
}

#[test]
fn a_paused_upload_shows_the_last_bytes_and_disconnect_leaves_no_partial_file() {
    let fixture = Fixture::new(local(), WAIT);
    let mut events = BufReader::new(fixture.events());
    let (owner, worker, reply) = start(&fixture, WAIT);
    let (address, token) = endpoint(reply);
    assert!(matches!(event(&mut events), Event::BrowserDropChanged { .. }));
    let mut client = TcpStream::connect_timeout(&address, WAIT).unwrap();
    let header = format!(
        "POST /{token}/upload HTTP/1.1\r\nHost: localhost\r\nX-Crowbar-Filename: notes.txt\r\nContent-Length: 100\r\n\r\npartial"
    );
    client.write_all(header.as_bytes()).unwrap();
    assert!(matches!(
        event(&mut events),
        Event::BrowserProgress {
            received: 0,
            total: 100,
            ..
        }
    ));
    assert!(matches!(
        event(&mut events),
        Event::BrowserProgress {
            received: 7,
            total: 100,
            ..
        }
    ));
    drop(owner);
    worker.join().unwrap();
    assert!(fixture.status().recent.is_empty());
    assert_eq!(fs::read_dir(fixture.dir.path().join("received")).unwrap().count(), 0);
    assert!(TcpStream::connect(address).is_err());
}

#[test]
fn owner_disconnect_and_idle_both_retire_the_private_link() {
    let fixture = Fixture::new(local(), WAIT);
    for idle in [WAIT, Duration::from_millis(160)] {
        let (client, worker, reply) = start(&fixture, idle);
        let (address, _) = endpoint(reply);
        if idle == WAIT {
            drop(client);
        }
        let deadline = Instant::now() + WAIT;
        while fixture.status().browser_drop.active {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        worker.join().unwrap();
        assert!(TcpStream::connect(address).is_err());
    }
}

#[test]
fn connected_lan_addresses_come_first_without_offering_disconnected_or_duplicate_interfaces() {
    use nix::ifaddrs::InterfaceAddress;
    use nix::net::if_::InterfaceFlags as Flags;
    use std::net::{IpAddr, Ipv6Addr};

    let running = Flags::IFF_UP | Flags::IFF_RUNNING;
    let adapter = |name: &str, address: IpAddr, flags| InterfaceAddress {
        interface_name: name.into(),
        flags,
        address: Some(SocketAddr::new(address, 0).into()),
        netmask: None,
        broadcast: None,
        destination: None,
    };
    let public = IpAddr::from([192, 0, 2, 1]);
    let local = IpAddr::from([192, 168, 255, 254]);
    let unique = IpAddr::from(Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, 1));
    let entries = [
        adapter("public", public, running),
        adapter("down", [192, 0, 2, 2].into(), Flags::IFF_UP),
        adapter("lan6", unique, running),
        adapter("lan", local, running),
        adapter("lan-alias", local, running),
        adapter("loop", [192, 0, 2, 3].into(), running | Flags::IFF_LOOPBACK),
    ];
    let mut reverse = entries.clone();
    reverse.reverse();
    for order in [entries, reverse] {
        let result = browser::connected_interfaces(order);
        assert_eq!(
            result.iter().map(|i| (i.address, i.name.as_str())).collect::<Vec<_>>(),
            [(local, "lan"), (unique, "lan6"), (public, "public")]
        );
    }
}

#[test]
fn the_public_request_requires_a_connected_non_loopback_interface() {
    let fixture = Fixture::new(local(), WAIT);
    for address in [Ipv4Addr::LOCALHOST, Ipv4Addr::UNSPECIFIED, Ipv4Addr::BROADCAST] {
        assert!(matches!(
            fixture.call(Request::BrowserStart {
                address: address.into()
            }),
            Reply::Error { .. }
        ));
    }
    let Reply::BrowserInterfaces { interfaces } = fixture.call(Request::BrowserInterfaces) else {
        panic!("missing interfaces")
    };
    assert!(
        interfaces
            .iter()
            .all(|i| !i.address.is_loopback() && !i.address.is_unspecified())
    );
    assert_eq!(fixture.status().browser_drop, BrowserDropStatus::default());
}
