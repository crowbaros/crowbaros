// SPDX-License-Identifier: MIT

use super::*;
use crate::{Discovery, Identity, fingerprint, register};
use crowbar_protocol::transfer::{Event, Peer, TransferItem, TransferRecord};
use rustls::{ClientConnection, StreamOwned};
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener};
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

struct MemoryInbox {
    local: Announcement,
    destination: PathBuf,
    registered: Mutex<Vec<Announcement>>,
    events: Mutex<Vec<Event>>,
    approve: AtomicBool,
}

impl Inbox for MemoryInbox {
    fn local(&self) -> Announcement {
        self.local.clone()
    }

    fn register(&self, _: SocketAddr, peer: Announcement, _: bool) {
        self.registered.lock().unwrap().push(peer);
    }

    fn approve(&self, record: &TransferRecord, _: &Cancellation, _: &TcpStream) -> Option<PathBuf> {
        self.events.lock().unwrap().push(Event::TransferPending {
            transfer: record.clone(),
        });
        self.approve.load(Ordering::Relaxed).then(|| self.destination.clone())
    }

    fn report(&self, event: Event) {
        self.events.lock().unwrap().push(event);
    }
}

struct Loopback {
    source: Identity,
    address: SocketAddr,
    inbox: Arc<MemoryInbox>,
    stop: Arc<AtomicBool>,
    server: Option<thread::JoinHandle<()>>,
    dir: tempfile::TempDir,
}

impl Drop for Loopback {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect(self.address);
        if let Some(worker) = self.server.take() {
            worker.join().unwrap();
        }
    }
}

impl Loopback {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let source = Identity::load_or_generate(&dir.path().join("source")).unwrap();
        let target = Identity::load_or_generate(&dir.path().join("target")).unwrap();
        let server = Receiver::new(&target).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let inbox = Arc::new(MemoryInbox {
            local: Announcement::local("Desk", &target.fingerprint, address.port()),
            destination: dir.path().join("receiver"),
            registered: Mutex::default(),
            events: Mutex::default(),
            approve: AtomicBool::new(true),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let handler = Arc::clone(&inbox);
        let stopped = Arc::clone(&stop);
        let server = Some(thread::spawn(move || {
            for stream in listener.incoming() {
                if stopped.load(Ordering::Acquire) {
                    break;
                }
                let _ = server.serve(stream.unwrap(), handler.as_ref());
            }
        }));
        Self {
            source,
            address,
            inbox,
            stop,
            server,
            dir,
        }
    }

    fn local(&self) -> Announcement {
        Announcement::local("Phone", &self.source.fingerprint, 53317)
    }

    fn peer(&self) -> Peer {
        Discovery::new().announce(self.address, self.inbox.local(), 0).unwrap()
    }

    fn send(&self, items: &[TransferItem]) -> io::Result<()> {
        send(
            &self.source,
            self.local(),
            &self.peer(),
            items,
            &Cancellation::default(),
            |_, _| {},
        )
    }

    fn request(&self, method: &str, target: &str, data: &[u8]) -> (u16, Value) {
        let config = self.source.pinned_client_config(&self.inbox.local.fingerprint).unwrap();
        self.request_with(config, method, target, data)
    }

    fn request_with(&self, config: rustls::ClientConfig, method: &str, target: &str, data: &[u8]) -> (u16, Value) {
        let mut stream = StreamOwned::new(
            ClientConnection::new(Arc::new(config), self.address.ip().into()).unwrap(),
            TcpStream::connect(self.address).unwrap(),
        );
        stream.sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write!(
            stream,
            "{method} {target} HTTP/1.1\r\nHost: localhost\r\ncontent-length: {}\r\n\r\n",
            data.len()
        )
        .unwrap();
        stream.write_all(data).unwrap();
        stream.flush().unwrap();
        let (status, body) = http::response(&mut BufReader::new(stream), true).unwrap();
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    fn offer(&self, name: &str) -> Value {
        json!({
            "info": {
                "alias": "Phone", "version": "2.0", "deviceModel": null, "deviceType": "mobile",
                "protocol": "https", "port": 53317, "fingerprint": self.source.fingerprint,
                "download": false
            },
            "files": {"file 1": {"id": "file 1", "size": 3, "fileName": name, "fileType": "text/plain",
                "sha256": fingerprint(b"abc"), "metadata": null, "preview": null}}
        })
    }

    fn prepare(&self, offer: Value) -> (u16, Value) {
        self.request(
            "POST",
            "/api/localsend/v2/prepare-upload",
            &serde_json::to_vec(&offer).unwrap(),
        )
    }
}

#[test]
fn a_full_receiver_refuses_before_prompting_for_another_file() {
    let pair = Loopback::new();
    let mut sessions = Vec::new();
    for _ in 0..16 {
        let (status, approval) = pair.prepare(pair.offer("report"));
        assert_eq!(status, 200);
        sessions.push(approval["sessionId"].as_str().unwrap().to_owned());
    }
    assert_eq!(pair.prepare(pair.offer("extra")).0, 429);
    let reviews = pair
        .inbox
        .events
        .lock()
        .unwrap()
        .iter()
        .filter(|event| matches!(event, Event::TransferPending { .. }))
        .count();
    assert_eq!(reviews, 16);
    let cancel = format!("{CANCEL}?sessionId={}", sessions[0]);
    assert_eq!(pair.request("POST", &cancel, &[]).0, 200);
    assert_eq!(pair.prepare(pair.offer("extra")).0, 200);
}

#[test]
fn v2_info_registration_and_pinned_batch_are_interoperable() {
    let pair = Loopback::new();
    let (status, info) = pair.request("GET", "/api/localsend/v2/info", &[]);
    assert_eq!(status, 200);
    assert_eq!(info["alias"], "Desk");
    assert_eq!(info["deviceType"], "desktop");
    let peer = register(&pair.source, &pair.peer(), &pair.local()).unwrap();
    assert_eq!(peer.fingerprint, pair.inbox.local.fingerprint);
    assert_eq!(*pair.inbox.registered.lock().unwrap(), vec![pair.local()]);
    let photo = pair.dir.path().join("photo.jpg");
    let folder = pair.dir.path().join("folder");
    fs::create_dir_all(folder.join("sub")).unwrap();
    let bytes = vec![0x42; 2 * 1024 * 1024 + 1];
    fs::write(&photo, &bytes).unwrap();
    fs::write(folder.join("sub/α.dat"), b"contents").unwrap();
    fs::write(folder.join("empty"), []).unwrap();
    let items = [
        TransferItem::File {
            path: photo.display().to_string(),
        },
        TransferItem::Folder {
            path: folder.display().to_string(),
        },
    ];
    let mut progress = Vec::new();
    send(
        &pair.source,
        pair.local(),
        &pair.peer(),
        &items,
        &Cancellation::default(),
        |n, total| progress.push((n, total)),
    )
    .unwrap();
    assert!(progress.windows(2).all(|pair| pair[0].0 <= pair[1].0));
    let size = bytes.len() as u64 + 8;
    assert_eq!(progress.last(), Some(&(size, size)));
    let received = &pair.inbox.destination;
    assert_eq!(fs::read(received.join("photo.jpg")).unwrap(), bytes);
    assert_eq!(fs::read(received.join("folder/sub/α.dat")).unwrap(), b"contents");
    assert!(received.join("folder/empty").is_file());
    let log = pair.inbox.events.lock().unwrap();
    assert_eq!(
        log.iter()
            .filter(|event| matches!(event, Event::TransferPending { .. }))
            .count(),
        1
    );
    assert!(
        matches!(log.last(), Some(Event::TransferCompleted { transfer }) if transfer.paths.len() == 3 && transfer.total_bytes == size)
    );
}

#[test]
fn messages_finish_at_approval_without_creating_a_file() {
    let pair = Loopback::new();
    for message in [
        "こんにちは\nmessage",
        "https://example.org/test?a=b",
        "line 1\r\nline 2",
    ] {
        pair.send(&[TransferItem::Text { text: message.into() }]).unwrap();
        assert!(matches!(pair.inbox.events.lock().unwrap().last(),
            Some(Event::TransferCompleted { transfer }) if transfer.text.as_deref() == Some(message) && transfer.paths.is_empty()));
    }
    assert!(!pair.inbox.destination.exists());
    pair.inbox.approve.store(false, Ordering::Relaxed);
    assert!(
        pair.send(&[TransferItem::Url {
            url: "https://example.org".into()
        }])
        .is_err()
    );
    assert!(matches!(
        pair.inbox.events.lock().unwrap().last(),
        Some(Event::TransferPending { .. })
    ));
}

#[test]
fn an_upload_only_gets_continue_for_an_approved_file_with_the_right_token() {
    let pair = Loopback::new();
    let (status, approval) = pair.prepare(pair.offer("report"));
    assert_eq!(status, 200);
    let id = approval["sessionId"].as_str().unwrap();
    let approved = approval["files"]["file 1"].as_str().unwrap();
    for (token, expected) in [("wrong", "403 Forbidden"), (approved, "100 Continue")] {
        let config = pair.source.pinned_client_config(&pair.inbox.local.fingerprint).unwrap();
        let mut stream = StreamOwned::new(
            ClientConnection::new(Arc::new(config), pair.address.ip().into()).unwrap(),
            TcpStream::connect(pair.address).unwrap(),
        );
        stream.sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write!(
            stream,
            "POST {UPLOAD}?sessionId={id}&fileId=file%201&token={token} HTTP/1.1\r\nHost: localhost\r\nExpect: 100-continue\r\nContent-Length: 3\r\n\r\n"
        )
        .unwrap();
        stream.flush().unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, format!("HTTP/1.1 {expected}\r\n"));
        if token == approved {
            line.clear();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line, "\r\n");
            reader.get_mut().write_all(b"abc").unwrap();
            reader.get_mut().flush().unwrap();
            assert_eq!(http::response(&mut reader, false).unwrap().0, 200);
        }
    }
}

#[test]
fn independently_encoded_v2_requires_approval_session_token_length_and_checksum() {
    let pair = Loopback::new();
    let upload = |id: &str, token: &str, data: &[u8]| {
        let path = format!("/api/localsend/v2/upload?sessionId={id}&fileId=file%201&token={token}");
        pair.request("POST", &path, data).0
    };
    assert_eq!(upload("missing", "none", b"abc"), 403);
    assert_eq!(pair.prepare(pair.offer("../outside")).0, 400);
    let mut mismatch = pair.offer("a");
    mismatch["info"]["fingerprint"] = json!("a".repeat(64));
    assert_eq!(pair.prepare(mismatch).0, 403);
    assert!(pair.inbox.events.lock().unwrap().is_empty());
    for action in ["cancel", "checksum", "success", "collision"] {
        let (status, reply) = pair.prepare(pair.offer("sub/notes.txt"));
        assert_eq!(status, 200);
        let id = reply["sessionId"].as_str().unwrap();
        let token = reply["files"]["file 1"].as_str().unwrap();
        assert_eq!(upload(id, "other", b"abc"), 403);
        assert_eq!(upload(id, token, b"ab"), 400);
        match action {
            "cancel" => {
                assert_eq!(
                    pair.request("POST", &format!("/api/localsend/v2/cancel?sessionId={id}"), &[])
                        .0,
                    200
                );
                assert!(!pair.inbox.destination.exists());
            }
            "checksum" => {
                assert_eq!(upload(id, token, b"def"), 422);
                assert_eq!(fs::read_dir(pair.inbox.destination.join("sub")).unwrap().count(), 0);
            }
            _ => assert_eq!(upload(id, token, b"abc"), 200),
        }
        assert_eq!(upload(id, token, b"abc"), 403);
    }
    for name in ["notes.txt", "notes (2).txt"] {
        assert_eq!(fs::read(pair.inbox.destination.join("sub").join(name)).unwrap(), b"abc");
    }
}

#[test]
fn wrong_server_pin_and_outgoing_symlinks_fail_before_review() {
    let pair = Loopback::new();
    let mut peer = pair.peer();
    peer.fingerprint.clone_from(&pair.source.fingerprint);
    let message = TransferItem::Text { text: "message".into() };
    assert!(
        send(
            &pair.source,
            pair.local(),
            &peer,
            &[message],
            &Cancellation::default(),
            |_, _| {}
        )
        .is_err()
    );
    assert!(register(&pair.source, &peer, &pair.local()).is_err());
    let folder = pair.dir.path().join("links");
    fs::create_dir(&folder).unwrap();
    symlink(pair.dir.path().join("source"), folder.join("link")).unwrap();
    assert!(
        pair.send(&[TransferItem::Folder {
            path: folder.display().to_string()
        }])
        .is_err()
    );
    assert!(
        pair.send(&[TransferItem::Folder {
            path: folder.join("link").display().to_string()
        }])
        .is_err()
    );
    assert!(pair.inbox.events.lock().unwrap().is_empty());
    assert!(pair.inbox.registered.lock().unwrap().is_empty());
}

#[derive(Debug)]
struct Anonymous;

impl rustls::client::ResolvesClientCert for Anonymous {
    fn resolve(&self, _: &[&[u8]], _: &[rustls::SignatureScheme]) -> Option<Arc<rustls::sign::CertifiedKey>> {
        None
    }

    fn has_certs(&self) -> bool {
        false
    }
}

#[test]
fn a_changed_file_cannot_be_sent_after_its_selection() {
    let pair = Loopback::new();
    let path = pair.dir.path().join("draft.txt");
    let replacement = pair.dir.path().join("other.txt");
    fs::write(&path, b"old").unwrap();
    fs::write(&replacement, b"new").unwrap();
    let item = TransferItem::File {
        path: path.display().to_string(),
    };
    let outcome = send(
        &pair.source,
        pair.local(),
        &pair.peer(),
        &[item],
        &Cancellation::default(),
        |sent, _| {
            if sent == 0 {
                fs::rename(&replacement, &path).unwrap();
            }
        },
    );
    assert!(outcome.unwrap_err().to_string().contains("changed"));
    assert!(!pair.inbox.destination.join("draft.txt").exists());
    assert!(matches!(
        pair.inbox.events.lock().unwrap().last(),
        Some(Event::TransferCancelled { .. })
    ));
}

#[test]
fn a_folder_sends_only_files_with_utf8_relative_paths() {
    use std::os::unix::ffi::OsStrExt;

    let pair = Loopback::new();
    let folder = pair.dir.path().join("album");
    fs::create_dir_all(folder.join("empty")).unwrap();
    let album = TransferItem::Folder {
        path: folder.display().to_string(),
    };
    let error = pair.send(std::slice::from_ref(&album)).unwrap_err();
    assert!(error.to_string().contains("no files"));
    let invalid_name = folder.join(std::ffi::OsStr::from_bytes(b"image-\xff.jpg"));
    fs::write(&invalid_name, b"data").unwrap();
    let error = pair.send(std::slice::from_ref(&album)).unwrap_err();
    assert!(error.to_string().contains("UTF-8"));
    assert!(pair.inbox.events.lock().unwrap().is_empty());
    fs::rename(invalid_name, folder.join("image.jpg")).unwrap();
    pair.send(&[album]).unwrap();
    assert_eq!(
        fs::read(pair.inbox.destination.join("album/image.jpg")).unwrap(),
        b"data"
    );
    assert!(!pair.inbox.destination.join("album/empty").exists());
}

#[test]
fn a_client_without_a_certificate_cannot_prove_a_pin_by_claiming_it_in_json() {
    let pair = Loopback::new();
    let mut config = pair.source.pinned_client_config(&pair.inbox.local.fingerprint).unwrap();
    config.client_auth_cert_resolver = Arc::new(Anonymous);
    let offer = pair.offer("photo.jpg");
    let registration = serde_json::to_vec(&offer["info"]).unwrap();
    assert_eq!(
        pair.request_with(config.clone(), "POST", REGISTER, &registration).0,
        200
    );
    let registered = pair.inbox.registered.lock().unwrap().clone();
    assert_eq!(registered.len(), 1);
    assert_eq!(registered[0].fingerprint, pair.source.fingerprint);
    let mut mismatch = offer["info"].clone();
    mismatch["fingerprint"] = json!("c".repeat(64));
    assert_eq!(
        pair.request("POST", REGISTER, &serde_json::to_vec(&mismatch).unwrap())
            .0,
        403
    );
    assert_eq!(*pair.inbox.registered.lock().unwrap(), registered);
    pair.inbox.approve.store(false, Ordering::Relaxed);
    let data = serde_json::to_vec(&offer).unwrap();
    assert_eq!(pair.request_with(config, "POST", PREPARE, &data).0, 403);
    let events = pair.inbox.events.lock().unwrap();
    assert!(matches!(events.as_slice(), [Event::TransferPending { transfer }] if !transfer.verified));
    assert!(!pair.inbox.destination.exists());
}

#[test]
fn cancellation_interrupts_a_stream_before_the_complete_file_is_visible() {
    let pair = Loopback::new();
    let path = pair.dir.path().join("large");
    fs::File::create(&path).unwrap().set_len(4 * 1024 * 1024).unwrap();
    let item = TransferItem::File {
        path: path.display().to_string(),
    };
    let cancel = Cancellation::default();
    let result = send(&pair.source, pair.local(), &pair.peer(), &[item], &cancel, |sent, _| {
        if sent > 0 {
            cancel.cancel();
        }
    });
    assert!(result.is_err());
    assert_eq!(pair.request("GET", INFO, &[]).0, 200);
    if pair.inbox.destination.exists() {
        assert_eq!(fs::read_dir(&pair.inbox.destination).unwrap().count(), 0);
    }
    let events = pair.inbox.events.lock().unwrap();
    assert!(
        events
            .iter()
            .all(|event| !matches!(event, Event::TransferCompleted { .. }))
    );
}
