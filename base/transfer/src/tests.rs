// SPDX-License-Identifier: MIT

use super::*;
use crate::desktop::Notice;
use crowbar_ipc::line::{line_exchange_stream, read_bounded_line, write_json_line};
use crowbar_protocol::transfer::{MAX_FRAME, Peer, SendOutcome, TransferStatus, TrustedPeer};
use crowbar_transfer::{Discovery, announcement_bytes};
use std::io::Write;
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::sync::mpsc::{Receiver, sync_channel};
use std::time::Instant;

mod browser_drop;

const WAIT: Duration = Duration::from_secs(20);

struct Fixture {
    service: Arc<Service>,
    notices: Receiver<Notice>,
    dir: tempfile::TempDir,
}

fn socket(service: &Arc<Service>) -> UnixStream {
    let service = Arc::clone(service);
    let (client, server) = UnixStream::pair().unwrap();
    client.set_read_timeout(Some(WAIT)).unwrap();
    thread::spawn(move || {
        let _ = service.client(server, crowbar_ipc::current_euid());
    });
    client
}

fn config(dir: &Path) -> ConfigStore {
    ConfigStore::new(dir.join("config/settings.json"))
}

fn local() -> SocketAddr {
    (Ipv4Addr::LOCALHOST, 0).into()
}

fn toggle(discoverable: bool) -> Request {
    Request::Set {
        discoverable: Some(discoverable),
        alias: None,
        download_dir: None,
        trust_peer: None,
        revoke_peer: None,
    }
}

impl Fixture {
    fn new(address: SocketAddr, approval: Duration) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = config(dir.path());
        store
            .save(&TransferConfig::with_defaults(
                "Desk",
                dir.path().join("received").display().to_string(),
            ))
            .unwrap();
        let (desktop, notices) = sync_channel(16);
        let service = Service::new(store, &dir.path().join("identity"), address, desktop, approval).unwrap();
        Self {
            service: Arc::new(service),
            notices,
            dir,
        }
    }

    fn call(&self, request: Request) -> Reply {
        line_exchange_stream(&mut socket(&self.service), &request, MAX_FRAME, WAIT, WAIT).unwrap()
    }

    fn status(&self) -> TransferStatus {
        let Reply::Status { status } = self.call(Request::Status) else {
            panic!("missing status")
        };
        status
    }

    fn enable(&self) -> SocketAddr {
        assert!(matches!(self.call(toggle(true)), Reply::Config { .. }));
        self.service.network.lock().unwrap().as_ref().unwrap().address
    }

    fn peer(&self) -> Peer {
        let address = self.service.network.lock().unwrap().as_ref().unwrap().address;
        let info = Announcement::local("Desk", &self.service.shared.identity.fingerprint, address.port());
        Discovery::new().announce(address, info, now_seconds()).unwrap()
    }

    fn events(&self) -> UnixStream {
        let mut stream = socket(&self.service);
        write_json_line(&mut stream, &Request::Events).unwrap();
        assert_eq!(read_bounded_line(&stream, MAX_FRAME).unwrap(), r#"{"op":"subscribed"}"#);
        stream
    }

    fn incoming(&self, item: TransferItem) -> thread::JoinHandle<io::Result<()>> {
        let phone = Identity::load_or_generate(&self.dir.path().join("phone")).unwrap();
        let peer = self.peer();
        thread::spawn(move || {
            send(
                &phone,
                Announcement::local("Phone", &phone.fingerprint, PORT),
                &peer,
                &[item],
                &Cancellation::default(),
                |_, _| {},
            )
        })
    }

    fn pending(&self) -> TransferRecord {
        assert_eq!(self.notices.recv_timeout(WAIT).unwrap(), Notice::Review);
        let pending = self.status().pending;
        assert_eq!(pending.len(), 1);
        pending[0].clone()
    }
}

fn message() -> TransferItem {
    TransferItem::Text { text: "hello".into() }
}

#[test]
fn a_symlinked_download_folder_is_refused_before_it_is_saved() {
    let fixture = Fixture::new(local(), WAIT);
    let before = fixture.status().config;
    let link = fixture.dir.path().join("link");
    std::os::unix::fs::symlink(fixture.dir.path(), &link).unwrap();
    let request = Request::Set {
        download_dir: Some(link.join("received").display().to_string()),
        discoverable: None,
        alias: None,
        trust_peer: None,
        revoke_peer: None,
    };
    assert!(matches!(fixture.call(request), Reply::Error { .. }));
    assert_eq!(fixture.status().config, before);
    assert_eq!(config(fixture.dir.path()).load().unwrap(), before);
}

#[test]
fn an_occupied_port_at_startup_preserves_the_saved_choice_across_unrelated_edits() {
    let block = TcpListener::bind(local()).unwrap();
    let address = block.local_addr().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let start = || {
        Service::new(
            config(dir.path()),
            &dir.path().join("identity"),
            address,
            sync_channel(16).0,
            WAIT,
        )
        .unwrap()
    };
    let store = config(dir.path());
    let mut saved = TransferConfig::with_defaults("Desk", "/downloads");
    saved.discoverable = true;
    store.save(&saved).unwrap();
    let service = start();
    assert!(!service.shared.lock().config.discoverable);
    let changed = service
        .handle(Request::Set {
            discoverable: None,
            alias: Some("Studio".into()),
            download_dir: None,
            trust_peer: None,
            revoke_peer: None,
        })
        .unwrap();
    assert!(matches!(changed, Reply::Config { config } if !config.discoverable));
    saved.alias = "Studio".into();
    assert_eq!(store.load().unwrap(), saved);
    drop(service);
    drop(block);
    let settings = dir.path().join("config/settings.json");
    let original = fs::File::open(&settings).unwrap();
    let service = start();
    assert!(service.shared.lock().config.discoverable);
    assert_eq!(
        original.metadata().unwrap().ino(),
        fs::metadata(&settings).unwrap().ino()
    );
    service.handle(toggle(false)).unwrap();
    assert!(!store.load().unwrap().discoverable);
}

#[test]
fn off_binds_nothing_and_toggle_releases_both_protocols_even_during_a_handshake() {
    let block = UdpSocket::bind(local()).unwrap();
    let address = block.local_addr().unwrap();
    let fixture = Fixture::new(address, WAIT);
    assert!(!fixture.status().config.discoverable);
    assert!(matches!(fixture.call(toggle(true)), Reply::Error { .. }));
    assert!(!config(fixture.dir.path()).load().unwrap().discoverable);
    drop(TcpListener::bind(address).unwrap());
    drop(block);
    assert_eq!(fixture.enable(), address);
    assert!(UdpSocket::bind(address).is_err());
    let mut handshake = TcpStream::connect(address).unwrap();
    handshake.set_read_timeout(Some(WAIT)).unwrap();
    handshake.write_all(&[22]).unwrap();
    assert!(matches!(fixture.call(toggle(false)), Reply::Config { .. }));
    assert!(!fixture.status().config.discoverable);
    assert!(TcpStream::connect(address).is_err());
    drop(UdpSocket::bind(address).unwrap());
    drop(TcpListener::bind(address).unwrap());
    assert_eq!(fixture.enable(), address);
}

#[test]
fn approval_persists_only_verified_trust_and_completes_before_a_notification() {
    let fixture = Fixture::new(local(), WAIT);
    fixture.enable();
    let path = fixture.dir.path().join("notes.txt");
    fs::write(&path, b"saved once").unwrap();
    let file = TransferItem::File {
        path: path.display().to_string(),
    };
    let sending = fixture.incoming(file.clone());
    let pending = fixture.pending();
    assert!(pending.verified);
    assert_eq!(pending.paths, ["notes.txt"]);
    assert_eq!(pending.total_bytes, 10);
    assert!(fixture.status().recent.is_empty());
    assert!(!fixture.dir.path().join("received").exists());
    assert!(matches!(
        fixture.call(Request::Accept {
            id: pending.id.clone(),
            trust: true
        }),
        Reply::Accepted { .. }
    ));
    sending.join().unwrap().unwrap();
    let saved = config(fixture.dir.path()).load().unwrap();
    assert!(saved.trusts(&pending.fingerprint));
    let received = fixture.status().recent;
    assert_eq!(received.len(), 1);
    assert_eq!(fs::read(&received[0].paths[0]).unwrap(), b"saved once");
    assert!(fixture.notices.try_recv().is_err());
    let Fixture { service, dir, .. } = fixture;
    drop(service);
    let (desktop, notices) = sync_channel(4);
    let restarted = Service::new(config(dir.path()), &dir.path().join("identity"), local(), desktop, WAIT).unwrap();
    let fixture = Fixture {
        service: Arc::new(restarted),
        dir,
        notices,
    };
    assert!(fixture.status().config.discoverable);
    fixture.incoming(file).join().unwrap().unwrap();
    assert_eq!(
        fixture.notices.recv_timeout(WAIT).unwrap(),
        Notice::Received("Phone".into())
    );
    let status = fixture.status();
    assert!(status.pending.is_empty());
    assert!(status.recent[0].paths[0].ends_with("notes (2).txt"));
    assert!(matches!(
        fixture.call(Request::Set {
            discoverable: None,
            alias: None,
            download_dir: None,
            trust_peer: None,
            revoke_peer: Some(pending.fingerprint)
        }),
        Reply::Config { .. }
    ));
    let sending = fixture.incoming(message());
    let pending = fixture.pending();
    assert_eq!(pending.text.as_deref(), Some("hello"));
    assert!(matches!(
        fixture.call(Request::Decline { id: pending.id }),
        Reply::Declined { .. }
    ));
    assert!(sending.join().unwrap().is_err());
    assert_eq!(fixture.status().recent.len(), 1);
}

#[test]
fn timeout_and_disabling_during_review_dismiss_the_card_without_accepting() {
    for disable in [false, true] {
        let fixture = Fixture::new(local(), if disable { WAIT } else { Duration::from_millis(300) });
        fixture.enable();
        let mut events = BufReader::new(fixture.events());
        let sending = fixture.incoming(message());
        let record = loop {
            if let Event::TransferPending { transfer } = event(&mut events) {
                break transfer;
            }
        };
        assert_eq!(fixture.notices.recv_timeout(WAIT).unwrap(), Notice::Review);
        if disable {
            fixture.call(toggle(false));
        }
        assert!(sending.join().unwrap().is_err());
        let status = fixture.status();
        assert!(status.recent.is_empty() && status.active.is_empty() && status.pending.is_empty());
        assert!(matches!(
            fixture.call(Request::Accept {
                id: record.id,
                trust: true
            }),
            Reply::Error { .. }
        ));
        assert!(fixture.status().config.trusted_peers.is_empty());
    }
}

#[test]
fn unverified_claim_never_auto_accepts_or_creates_a_persistent_pin() {
    let fixture = Fixture::new(local(), WAIT);
    let fingerprint = "a".repeat(64);
    fixture
        .service
        .configure(Some(true), |config| {
            pin(
                config,
                TrustedPeer {
                    fingerprint: fingerprint.clone(),
                    ..TrustedPeer::default()
                },
            );
        })
        .unwrap();
    assert_eq!(
        config(fixture.dir.path()).load().unwrap().trusted_peers[0].fingerprint,
        fingerprint.to_ascii_uppercase()
    );
    let transfer = TransferRecord {
        id: "incoming".into(),
        sender: "Phone".into(),
        fingerprint,
        ..TransferRecord::default()
    };
    let admission = fixture
        .service
        .shared
        .lock()
        .incoming(&transfer, local().ip(), &Cancellation::default(), WAIT);
    assert!(matches!(admission, Some(state::Admission::Review(_))));
    let pending = fixture.pending();
    assert!(matches!(
        fixture.call(Request::Accept {
            id: pending.id.clone(),
            trust: true
        }),
        Reply::Error { .. }
    ));
    assert!(matches!(
        fixture.call(Request::Accept {
            id: pending.id,
            trust: false
        }),
        Reply::Accepted { .. }
    ));
}

#[test]
fn status_keeps_the_senders_outcome_after_a_real_decline_or_acceptance() {
    let sender = Fixture::new(local(), WAIT);
    let receiver = Fixture::new(local(), WAIT);
    sender.enable();
    let address = receiver.enable();
    let pin = &receiver.peer().fingerprint;
    sender
        .service
        .shared
        .lock()
        .discover(address, Announcement::local("Peer", pin, address.port()), false)
        .unwrap();
    let mut events = BufReader::new(sender.events());
    for accept in [false, true] {
        let Reply::Sent { id } = sender.call(Request::Send {
            peer: "Peer".into(),
            items: vec![message()],
        }) else {
            panic!("send not queued")
        };
        let pending = receiver.pending();
        let request = if accept {
            Request::Accept {
                id: pending.id,
                trust: false,
            }
        } else {
            Request::Decline { id: pending.id }
        };
        assert!(!matches!(receiver.call(request), Reply::Error { .. }));
        while !matches!(
            event(&mut events),
            Event::TransferFailed { .. } | Event::TransferCompleted { .. }
        ) {}
        let status = sender.status();
        assert!(status.active.is_empty() && status.recent.is_empty());
        let result = &status.outgoing[0];
        assert_eq!(result.id, id);
        assert_eq!(&result.fingerprint, pin);
        assert_eq!(result.alias, "Peer");
        if accept {
            assert_eq!(result.outcome, SendOutcome::Completed);
        } else {
            assert!(matches!(&result.outcome, SendOutcome::Failed { message } if message.contains("declined")));
        }
    }
}

#[test]
fn live_discovery_ambiguous_names_and_cancel_use_the_same_local_service_as_the_client() {
    let sender = Fixture::new(local(), WAIT);
    let receiver = Fixture::new(local(), WAIT);
    let address = sender.enable();
    receiver.enable();
    let events = sender.events();
    let mut events = BufReader::new(events);
    let peer = receiver.peer();
    let udp = UdpSocket::bind(local()).unwrap();
    for fingerprint in [&peer.fingerprint, &"d".repeat(64)] {
        let info = Announcement::local("Desk", fingerprint, peer.port);
        udp.send_to(&announcement_bytes(&info).unwrap(), address).unwrap();
        assert!(matches!(event(&mut events), Event::Discovered { .. }));
    }
    let Reply::Devices { devices } = sender.call(Request::Devices) else {
        panic!("missing devices")
    };
    assert_eq!(devices.len(), 2);
    let request = |selector: &str| Request::Send {
        peer: selector.into(),
        items: vec![message()],
    };
    assert!(matches!(sender.call(request("Desk")), Reply::Error { message } if message.contains("fingerprint")));
    let Reply::Sent { id } = sender.call(request(&peer.fingerprint)) else {
        panic!("send not queued")
    };
    let record = receiver.pending();
    assert!(sender.status().active[0].sending);
    assert!(matches!(sender.call(Request::Cancel { id }), Reply::Cancelled { .. }));
    let deadline = Instant::now() + WAIT;
    while !receiver.status().pending.is_empty() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    assert!(matches!(
        receiver.call(Request::Accept {
            id: record.id,
            trust: false
        }),
        Reply::Error { .. }
    ));
    assert!(sender.status().active.is_empty());
    assert_eq!(sender.status().outgoing[0].outcome, SendOutcome::Cancelled);
    sender.call(toggle(false));
    assert!(matches!(sender.call(Request::Devices), Reply::Devices { devices } if devices.is_empty()));
}

fn event(reader: &mut BufReader<UnixStream>) -> Event {
    let frame = crowbar_ipc::line::read_buffered_bounded_bytes(reader, MAX_FRAME, false).unwrap();
    serde_json::from_slice(&frame).unwrap()
}

#[test]
fn subscriptions_leave_room_for_status_and_reconfiguration() {
    let fixture = Fixture::new(local(), WAIT);
    let _streams = (0..24).map(|_| fixture.events()).collect::<Vec<_>>();
    assert!(matches!(fixture.call(Request::Events), Reply::Error { .. }));
    assert!(matches!(fixture.call(toggle(true)), Reply::Config { .. }));
    assert!(fixture.status().config.discoverable);
}

#[test]
fn socket_is_private_incomplete_clients_are_isolated_and_events_continue_after_status() {
    let fixture = Fixture::new(local(), WAIT);
    let uid = crowbar_ipc::current_euid();
    let path = fixture.dir.path().join("run/socket");
    let listener = bind(&path, uid).unwrap();
    assert_eq!(path.symlink_metadata().unwrap().mode() & 0o777, 0o600);
    assert!(bind(&path, uid).is_err());
    drop(listener);
    drop(bind(&path, uid).unwrap());
    let (a, _) = UnixStream::pair().unwrap();
    assert_eq!(
        fixture.service.client(a, uid.wrapping_add(1)).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    let mut bad = socket(&fixture.service);
    bad.write_all(b"{").unwrap();
    let _ = socket(&fixture.service);
    let mut events = BufReader::new(fixture.events());
    for enabled in [true, false, true] {
        fixture.call(toggle(enabled));
        assert!(matches!(event(&mut events), Event::ConfigChanged { config } if config.discoverable == enabled));
        assert_eq!(fixture.status().config.discoverable, enabled);
        assert_eq!(
            fixture.call(Request::Discoverability),
            Reply::Discoverability { discoverable: enabled }
        );
    }
}
