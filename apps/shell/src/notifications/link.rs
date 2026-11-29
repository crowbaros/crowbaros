// SPDX-License-Identifier: MIT
//! The shell's end of the notification link: a socket at
//! `CROWBAR_NOTIFY_SOCKET` that takes the person's account
//! (`CROWBAR_NOTIFY_UID`) and the shell's own, as the display bridge does.
//! Base makes its directory the shell's, and the person's group's alone.
//!
//! One service is connected at a time: a new one takes the place of the
//! last, whose cards are taken down. What it sends is bounded: frames, the
//! notifications waiting for the interface, and the answers waiting for the
//! service. What is over is dropped, and answered as never drawn.

use crate::events::{Event, Sender};
use crowbar_ipc::frames::{FrameError, VERSION_1, read_frame, read_frame_bytes, states_version, write_frame};
use crowbar_ipc::notifications::{CloseReason, MAX_FRAME, ToService, ToShell};
use serde_json::json;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The most notifications waiting for the interface. A flood past this is
/// dropped before it reaches it.
pub const MAX_PENDING: usize = 8;
/// The most answers waiting to be written to the service.
const MAX_ANSWERS: usize = 64;
/// How long the service has to state its version, and the shell to write
/// an answer.
const DEADLINE: Duration = Duration::from_secs(2);

/// The connected service, and which connection it is.
type Current = Arc<Mutex<Option<(u64, UnixStream)>>>;

/// What the interface holds of the link.
#[derive(Clone)]
pub struct Link {
    answers: SyncSender<ToService>,
    pending: Arc<AtomicUsize>,
}

impl Link {
    /// Tells the service a card went away, or was never drawn.
    pub fn closed(&self, id: u32, reason: CloseReason) {
        let _ = self.answers.try_send(ToService::Closed { id, reason });
    }

    /// The interface took one notification.
    pub fn taken(&self) {
        // Each notification passed on was counted once, and is taken once.
        self.pending.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Whether a peer may connect: the person's account, or the shell's own.
fn allowed(peer: u32, own: u32, person: Option<u32>) -> bool {
    peer == own || person == Some(peer)
}

/// Starts the link at `CROWBAR_NOTIFY_SOCKET`, if the shell was given one.
pub fn start_from_env(tx: Sender) -> Option<Link> {
    let path = PathBuf::from(std::env::var_os("CROWBAR_NOTIFY_SOCKET")?);
    let person = std::env::var("CROWBAR_NOTIFY_UID")
        .ok()
        .and_then(|s| s.parse::<u32>().ok());
    match start(&path, person, tx) {
        Ok(link) => {
            log::info!("SHELL notifications listening={}", path.display());
            Some(link)
        }
        Err(error) => {
            log::warn!("SHELL notifications {}: {error}", path.display());
            None
        }
    }
}

/// Listens at `path` for the notification service.
pub fn start(path: &Path, person: Option<u32>, tx: Sender) -> std::io::Result<Link> {
    let _ = fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o660))?;
    let own = unsafe { libc::geteuid() };
    let current: Current = Arc::new(Mutex::new(None));
    let pending = Arc::new(AtomicUsize::new(0));
    let (answers, waiting) = sync_channel(MAX_ANSWERS);
    let link = Link { answers, pending };
    {
        let current = current.clone();
        std::thread::spawn(move || write_answers(&waiting, &current));
    }
    {
        let link = link.clone();
        std::thread::spawn(move || accept(&listener, own, person, &current, &link, &tx));
    }
    Ok(link)
}

fn write_answers(waiting: &Receiver<ToService>, current: &Current) {
    for answer in waiting {
        let stream = current
            .lock()
            .ok()
            .and_then(|c| c.as_ref().and_then(|(_, s)| s.try_clone().ok()));
        if let Some(mut stream) = stream {
            let _ = stream.set_write_timeout(Some(DEADLINE));
            let _ = write_frame(&mut stream, &answer);
        }
    }
}

fn accept(listener: &UnixListener, own: u32, person: Option<u32>, current: &Current, link: &Link, tx: &Sender) {
    static CONNECTIONS: AtomicU64 = AtomicU64::new(0);
    for stream in listener.incoming().flatten() {
        let Ok(peer) = crowbar_ipc::peer_uid(&stream) else {
            continue;
        };
        if !allowed(peer, own, person) {
            log::warn!("SHELL notifications refused uid={peer}");
            continue;
        }
        let mut stream = stream;
        if handshake(&mut stream).is_err() {
            log::warn!("SHELL notifications refused a peer that did not state version 1");
            continue;
        }
        let Ok(reading) = stream.try_clone() else {
            continue;
        };
        let number = CONNECTIONS.fetch_add(1, Ordering::Relaxed) + 1;
        let replaced = current.lock().ok().and_then(|mut c| c.replace((number, stream)));
        if let Some((_, old)) = replaced {
            // The last service's cards go before this one's can come.
            let _ = old.shutdown(std::net::Shutdown::Both);
            let _ = tx.send(Event::NotificationsEnded);
        }
        log::info!("SHELL notifications connected uid={peer}");
        let (current, link, tx) = (current.clone(), link.clone(), tx.clone());
        std::thread::spawn(move || read_service(reading, number, &current, &link, &tx));
    }
}

fn handshake(stream: &mut UnixStream) -> Result<(), FrameError> {
    stream.set_read_timeout(Some(DEADLINE))?;
    stream.set_write_timeout(Some(DEADLINE))?;
    let hello = read_frame_bytes(stream, 64)?;
    if !states_version(&hello, VERSION_1) {
        return Err(FrameError::VersionMismatch { expected: VERSION_1 });
    }
    write_frame(stream, &json!({ "version": VERSION_1 }))?;
    stream.set_read_timeout(None)?;
    Ok(())
}

/// Reads the service's frames until it goes, or sends one the shell does
/// not take, and passes each to the interface while few enough wait.
fn read_service(mut stream: UnixStream, number: u64, current: &Current, link: &Link, tx: &Sender) {
    while let Ok(message) = read_frame::<ToShell>(&mut stream, MAX_FRAME) {
        if link.pending.fetch_add(1, Ordering::AcqRel) >= MAX_PENDING {
            link.taken();
            if let ToShell::Show { id, .. } = message {
                link.closed(id, CloseReason::Undefined);
            }
            continue;
        }
        if tx.send(Event::Notification(message)).is_err() {
            return;
        }
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
    let ours = current.lock().ok().is_some_and(|mut c| match c.as_ref() {
        Some((n, _)) if *n == number => {
            c.take();
            true
        }
        _ => false,
    });
    // A service that took this one's place keeps its cards: the shell took
    // this one's down when it came.
    if ours {
        log::info!("SHELL notifications connected=false");
        let _ = tx.send(Event::NotificationsEnded);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events;
    use crowbar_ipc::frames::FramedStream;
    use crowbar_ipc::notifications::Urgency;
    use std::time::Instant;

    fn temp_sock(label: &str) -> PathBuf {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "crowbaros-shell-notify-{}-{label}-{id}.sock",
            std::process::id()
        ))
    }

    fn connect(path: &Path) -> FramedStream {
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut framed = FramedStream::connect_before(path, MAX_FRAME, deadline).unwrap();
        framed.handshake_before(VERSION_1, deadline).unwrap();
        framed
    }

    fn show(id: u32) -> ToShell {
        ToShell::Show {
            id,
            app: "app".into(),
            summary: "s".into(),
            body: String::new(),
            urgency: Urgency::Normal,
            timeout_ms: None,
        }
    }

    fn next(rx: &mut events::Receiver) -> Event {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match rx.try_recv() {
                Ok(event) => return event,
                Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
                Err(_) => panic!("no event"),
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
    fn the_service_states_its_version_sends_cards_and_hears_answers() {
        let path = temp_sock("link");
        let (tx, mut rx) = events::channel();
        let link = start(&path, None, tx).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o660);
        let mut service = connect(&path);
        service.write_frame(&show(5)).unwrap();
        match next(&mut rx) {
            Event::Notification(message) => assert_eq!(message, show(5)),
            other => panic!("unexpected {other:?}"),
        }
        link.taken();
        link.closed(5, CloseReason::Dismissed);
        let answer: ToService = service.read_frame().unwrap();
        assert_eq!(
            answer,
            ToService::Closed {
                id: 5,
                reason: CloseReason::Dismissed
            }
        );
        drop(service);
        assert!(matches!(next(&mut rx), Event::NotificationsEnded));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn a_peer_with_another_version_is_refused() {
        let path = temp_sock("version");
        let (tx, _rx) = events::channel();
        let _link = start(&path, None, tx).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut peer = FramedStream::connect_before(&path, MAX_FRAME, deadline).unwrap();
        assert!(peer.handshake_before(2, deadline).is_err());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn a_flood_is_held_to_what_the_interface_can_take_and_the_rest_answered() {
        let path = temp_sock("flood");
        let (tx, mut rx) = events::channel();
        let _link = start(&path, None, tx).unwrap();
        let mut service = connect(&path);
        // The interface takes nothing while the flood comes.
        for id in 0..(MAX_PENDING as u32 + 4) {
            service.write_frame(&show(id)).unwrap();
        }
        let mut dropped = Vec::new();
        for _ in 0..4 {
            let ToService::Closed { id, reason } = service.read_frame().unwrap();
            assert_eq!(reason, CloseReason::Undefined);
            dropped.push(id);
        }
        assert_eq!(
            dropped,
            (MAX_PENDING as u32..MAX_PENDING as u32 + 4).collect::<Vec<_>>()
        );
        let mut passed = 0;
        while let Ok(Event::Notification(_)) = rx.try_recv() {
            passed += 1;
        }
        assert_eq!(passed, MAX_PENDING);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn a_frame_too_long_ends_the_connection() {
        let path = temp_sock("long");
        let (tx, mut rx) = events::channel();
        let _link = start(&path, None, tx).unwrap();
        let service = connect(&path);
        let mut raw = service.into_inner();
        use std::io::Write;
        raw.write_all(&((MAX_FRAME as u32) + 1).to_be_bytes()).unwrap();
        assert!(matches!(next(&mut rx), Event::NotificationsEnded));
        let _ = fs::remove_file(&path);
    }
}
