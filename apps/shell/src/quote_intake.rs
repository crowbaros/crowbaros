// SPDX-License-Identifier: MIT
//! The shell's quote intake socket: a `SO_PEERCRED`-checked Unix socket at
//! `CROWBAR_QUOTE_SOCKET` (default `/run/crowbar-quote/socket`) that accepts
//! framed `crowbar_protocol::quote` submissions from the person's account
//! (`CROWBAR_QUOTE_UID`) or the shell itself and routes them into the floating
//! Quote popover.

use crate::channel::Sender;
use crowbar_ipc::frames::{
    FrameError, VERSION_1, read_frame, read_frame_bytes, states_version, version_frame, write_frame,
};
use crowbar_protocol::quote::{
    MAX_FRAME, QuoteImage, QuoteMetadata, QuoteReply, QuoteRequest, SOCKET_ENV, validate_request,
};
use std::fmt;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const IO_DEADLINE: Duration = Duration::from_secs(5);
const UI_REPLY_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_CONCURRENT: usize = 4;
const MAX_PENDING: usize = 4;

type ReplySender = SyncSender<Result<(), String>>;

#[derive(Clone)]
struct ReplySlot(Arc<Mutex<Option<ReplySender>>>);

impl fmt::Debug for ReplySlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ReplySlot")
    }
}

/// One validated quote submission received on the shell's quote intake socket.
#[derive(Clone, Debug)]
pub(crate) struct QuoteIntake {
    pub(crate) text: Option<String>,
    pub(crate) images: Vec<QuoteImage>,
    pub(crate) metadata: QuoteMetadata,
    reply: ReplySlot,
}

impl QuoteIntake {
    /// Sends the UI thread's accept/refuse result back to the waiting socket peer.
    pub(crate) fn respond(&self, result: Result<(), String>) {
        if let Ok(mut guard) = self.reply.0.lock()
            && let Some(tx) = guard.take()
        {
            let _ = tx.try_send(result);
        }
    }
}

fn allowed(peer: u32, own: u32, person: Option<u32>) -> bool {
    peer == own || person == Some(peer)
}

/// Starts the quote intake listener at `CROWBAR_QUOTE_SOCKET`, if configured.
pub(crate) fn start_from_env(tx: Sender<QuoteIntake>) {
    let Some(path) = std::env::var_os(SOCKET_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    else {
        return;
    };
    let person = std::env::var("CROWBAR_QUOTE_UID")
        .ok()
        .and_then(|s| s.parse::<u32>().ok());
    match start(&path, person, tx) {
        Ok(()) => log::info!("SHELL quote-intake listening={}", path.display()),
        Err(error) => log::warn!("SHELL quote-intake {}: {error}", path.display()),
    }
}

/// Listens at `path` for framed quote submissions from `person` (or the shell's own UID).
pub(crate) fn start(path: &Path, person: Option<u32>, tx: Sender<QuoteIntake>) -> std::io::Result<()> {
    let _ = fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o660))?;
    let own = crowbar_ipc::peer::current_euid();
    std::thread::spawn(move || accept(&listener, own, person, &tx));
    Ok(())
}

fn accept(listener: &UnixListener, own: u32, person: Option<u32>, tx: &Sender<QuoteIntake>) {
    let active = Arc::new(AtomicUsize::new(0));
    let pending = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming().flatten() {
        let Ok(peer) = crowbar_ipc::peer_uid(&stream) else {
            continue;
        };
        if !allowed(peer, own, person) {
            log::warn!("SHELL quote-intake refused uid={peer}");
            continue;
        }
        if active.fetch_add(1, Ordering::AcqRel) >= MAX_CONCURRENT {
            active.fetch_sub(1, Ordering::AcqRel);
            continue;
        }
        let active = active.clone();
        let pending = pending.clone();
        let tx = tx.clone();
        std::thread::spawn(move || {
            handle_peer(stream, &pending, &tx);
            active.fetch_sub(1, Ordering::AcqRel);
        });
    }
}

fn handshake(stream: &mut UnixStream) -> Result<(), FrameError> {
    stream.set_read_timeout(Some(IO_DEADLINE))?;
    stream.set_write_timeout(Some(IO_DEADLINE))?;
    let hello = read_frame_bytes(stream, 64)?;
    if !states_version(&hello, VERSION_1) {
        return Err(FrameError::VersionMismatch { expected: VERSION_1 });
    }
    stream.write_all(&version_frame(VERSION_1))?;
    Ok(())
}

fn handle_peer(mut stream: UnixStream, pending: &AtomicUsize, tx: &Sender<QuoteIntake>) {
    if handshake(&mut stream).is_err() {
        log::warn!("SHELL quote-intake refused a peer that did not state version 1");
        return;
    }
    let request = match read_frame::<QuoteRequest>(&mut stream, MAX_FRAME) {
        Ok(req) => req,
        Err(error) => {
            let _ = write_frame(
                &mut stream,
                &QuoteReply::Error {
                    message: format!("Invalid quote request: {error}"),
                },
            );
            return;
        }
    };
    if let Err(message) = validate_request(&request) {
        let _ = write_frame(&mut stream, &QuoteReply::Error { message });
        return;
    }
    if pending.fetch_add(1, Ordering::AcqRel) >= MAX_PENDING {
        pending.fetch_sub(1, Ordering::AcqRel);
        let _ = write_frame(
            &mut stream,
            &QuoteReply::Error {
                message: "Too many pending quotes; try again".to_string(),
            },
        );
        return;
    }
    let QuoteRequest::Submit { text, images, metadata } = request;
    let (reply_tx, reply_rx) = sync_channel(1);
    let intake = QuoteIntake {
        text,
        images,
        metadata,
        reply: ReplySlot(Arc::new(Mutex::new(Some(reply_tx)))),
    };
    let reply = if tx.send(intake).is_err() {
        QuoteReply::Error {
            message: "Shell is no longer accepting quotes".to_string(),
        }
    } else {
        match reply_rx.recv_timeout(UI_REPLY_TIMEOUT) {
            Ok(Ok(())) => QuoteReply::Ok,
            Ok(Err(message)) => QuoteReply::Error { message },
            Err(_) => QuoteReply::Error {
                message: "Timed out waiting for shell to open quote popover".to_string(),
            },
        }
    };
    pending.fetch_sub(1, Ordering::AcqRel);
    let _ = write_frame(&mut stream, &reply);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channel::{Receiver, channel};
    use crowbar_ipc::frames::FramedStream;
    use crowbar_protocol::quote::submit_to;
    use std::time::Instant;

    fn temp_sock(label: &str) -> PathBuf {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "crowbaros-shell-quote-{}-{label}-{id}.sock",
            std::process::id()
        ))
    }

    fn next(rx: &mut Receiver<QuoteIntake>) -> QuoteIntake {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match rx.try_recv() {
                Ok(item) => return item,
                Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
                Err(_) => panic!("no quote intake event"),
            }
        }
    }

    #[test]
    fn only_the_person_and_the_shell_may_connect() {
        assert!(allowed(1003, 1001, Some(1003)));
        assert!(allowed(1001, 1001, Some(1003)));
        assert!(!allowed(0, 1001, Some(1003)));
        assert!(!allowed(1002, 1001, Some(1003)));
        assert!(!allowed(1003, 1001, None));
    }

    #[test]
    fn accepts_valid_quote_and_returns_ui_reply() {
        let path = temp_sock("ok");
        let (tx, mut rx) = channel();
        start(&path, None, tx).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o660);

        let ui = std::thread::spawn(move || {
            let item = next(&mut rx);
            assert_eq!(item.text.as_deref(), Some("quoted text"));
            assert_eq!(item.metadata.app.as_deref(), Some("chromium"));
            assert_eq!(item.metadata.url.as_deref(), Some("https://example.org"));
            item.respond(Ok(()));
        });

        submit_to(
            &path,
            &QuoteRequest::Submit {
                text: Some("quoted text".into()),
                images: vec![],
                metadata: QuoteMetadata {
                    app: Some("chromium".into()),
                    url: Some("https://example.org".into()),
                    ..Default::default()
                },
            },
            Duration::from_secs(2),
        )
        .unwrap();
        ui.join().unwrap();
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn propagates_ui_rejection_such_as_locked_desktop() {
        let path = temp_sock("locked");
        let (tx, mut rx) = channel();
        start(&path, None, tx).unwrap();

        let ui = std::thread::spawn(move || {
            let item = next(&mut rx);
            item.respond(Err("Desktop is locked".into()));
        });

        let err = submit_to(
            &path,
            &QuoteRequest::Submit {
                text: Some("hello".into()),
                images: vec![],
                metadata: QuoteMetadata::default(),
            },
            Duration::from_secs(2),
        )
        .unwrap_err();
        assert_eq!(err, "Desktop is locked");
        ui.join().unwrap();
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn rejects_wrong_protocol_version_and_does_not_block_on_silent_peer() {
        let path = temp_sock("version-and-silent");
        let (tx, mut rx) = channel();
        start(&path, None, tx).unwrap();

        let _silent = UnixStream::connect(&path).unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut wrong = FramedStream::connect_before(&path, MAX_FRAME, deadline).unwrap();
        assert!(wrong.handshake_before(2, deadline).is_err());

        let ui = std::thread::spawn(move || {
            let item = next(&mut rx);
            item.respond(Ok(()));
        });
        submit_to(
            &path,
            &QuoteRequest::Submit {
                text: Some("still works".into()),
                images: vec![],
                metadata: QuoteMetadata::default(),
            },
            Duration::from_secs(2),
        )
        .unwrap();
        ui.join().unwrap();
        let _ = fs::remove_file(&path);
    }
}
