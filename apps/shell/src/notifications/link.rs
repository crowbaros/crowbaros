// SPDX-License-Identifier: MIT
//! The shell's end of the notification link: a socket at
//! `CROWBAR_NOTIFY_SOCKET` that takes the person's account
//! (`CROWBAR_NOTIFY_UID`) and the shell's own, as the display bridge does.
//! Base makes its directory the shell's, and the person's group's alone.
//!
//! One service is connected at a time: a new one takes the place of the
//! last, whose cards are taken down, and what the last sent after that is
//! not drawn. What it sends is bounded: frames, the
//! notifications waiting for the interface, and the answers waiting for the
//! service. What is over is dropped, and answered as never drawn.

use crate::channel::Sender;
use crowbar_ipc::frames::{
    FrameError, VERSION_1, read_frame, read_frame_bytes, states_version, version_frame, write_frame,
};
use crowbar_protocol::notifications::{CloseReason, MAX_FRAME, SOCKET_ENV, ToService, ToShell};
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What the link to the notification service tells the shell.
#[derive(Clone, Debug)]
pub(crate) enum Event {
    /// A message from the person's notification service, and which
    /// connection of it sent it.
    Notification(u64, ToShell),
    /// The notification service went, or another took its place.
    NotificationsEnded,
}

/// The most notifications waiting for the interface. A flood past this is
/// dropped before it reaches it.
pub(crate) const MAX_PENDING: usize = 8;
/// The most answers waiting to be written to the service.
const MAX_ANSWERS: usize = 64;
/// How long the service has to state its version, and the shell to write
/// an answer.
const DEADLINE: Duration = Duration::from_secs(2);
/// The most peers stating their version at once. One that says nothing
/// holds up no other, and many cannot start many threads.
const MAX_HANDSHAKES: usize = 4;

/// The most cards the service may ask for at once, and then how many a
/// second, across its connections, so connecting again earns nothing. Twice
/// the service's own bound for all apps together, so the service, read late,
/// never meets it: a peer that speaks for itself does.
const SHOW_BURST: u64 = 40;
const SHOWS_PER_SECOND: u64 = 4;

/// What a connection may still ask to show, in thousandths of a card, so it
/// fills by whole milliseconds.
struct ShowBudget {
    held: u64,
    at: Instant,
}

impl ShowBudget {
    fn new(now: Instant) -> Self {
        Self {
            held: SHOW_BURST * 1000,
            at: now,
        }
    }

    /// Whether one more card may be shown at `now`.
    fn take(&mut self, now: Instant) -> bool {
        let ms = now
            .saturating_duration_since(self.at)
            .as_millis()
            .min(u128::from(u32::MAX)) as u64;
        self.held = (self.held + ms * SHOWS_PER_SECOND).min(SHOW_BURST * 1000);
        self.at += Duration::from_millis(ms);
        if self.held < 1000 {
            return false;
        }
        self.held -= 1000;
        true
    }
}

/// The connected service, and which connection it is.
type Current = Arc<Mutex<Option<(u64, UnixStream)>>>;

/// What the interface holds of the link.
#[derive(Clone)]
pub(crate) struct Link {
    /// Answers, each with the connection it is for.
    answers: SyncSender<(u64, ToService)>,
    budget: Arc<Mutex<ShowBudget>>,
    pending: Arc<AtomicUsize>,
    /// The number of the connected service, or 0 with none.
    live: Arc<AtomicU64>,
    /// Whether an end waits for the interface. One end takes every card
    /// down, so a peer that connects again and again queues one at most.
    /// It and `live` are read and written in one order for every thread
    /// (`SeqCst`), so the interface that takes an end and then asks whether
    /// a service is live, and a service going, which clears `live` and then
    /// asks whether an end waits, cannot each miss the other.
    ending: Arc<AtomicBool>,
}

impl Link {
    /// Tells service `number` a card went away, or was never drawn. A
    /// service that took its place does not hear it: it may have given the
    /// same ID to a card of its own.
    pub(crate) fn closed(&self, number: u64, id: u32, reason: CloseReason) {
        let _ = self.answers.try_send((number, ToService::Closed { id, reason }));
    }

    pub(crate) fn pressed(&self, number: u64, id: u32, key: String) {
        let _ = self.answers.try_send((number, ToService::Pressed { id, key }));
    }

    /// Whether a message read from service `number` is from the one
    /// connected now. One that took its place has the screen.
    pub(crate) fn is_live(&self, number: u64) -> bool {
        number != 0 && self.live.load(Ordering::SeqCst) == number
    }

    /// The interface took the end that waited.
    pub(crate) fn end_taken(&self) {
        self.ending.store(false, Ordering::SeqCst);
    }

    /// Tells the interface a connection ended, unless an end already waits.
    fn end(&self, tx: &Sender<Event>) {
        if !self.ending.swap(true, Ordering::SeqCst) {
            let _ = tx.send(Event::NotificationsEnded);
        }
    }

    /// The interface took one notification.
    pub(crate) fn taken(&self) {
        self.pending.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Whether a peer may connect: the person's account, or the shell's own.
fn allowed(peer: u32, own: u32, person: Option<u32>) -> bool {
    peer == own || person == Some(peer)
}

/// Starts the link at `CROWBAR_NOTIFY_SOCKET`, if the shell was given one.
pub(crate) fn start_from_env(tx: Sender<Event>) -> Option<Link> {
    let path = PathBuf::from(std::env::var_os(SOCKET_ENV)?);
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
pub(crate) fn start(path: &Path, person: Option<u32>, tx: Sender<Event>) -> std::io::Result<Link> {
    start_within(path, person, tx, DEADLINE)
}

fn start_within(path: &Path, person: Option<u32>, tx: Sender<Event>, patience: Duration) -> std::io::Result<Link> {
    let _ = fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o660))?;
    let own = crowbar_ipc::peer::current_euid();
    let current: Current = Arc::new(Mutex::new(None));
    let pending = Arc::new(AtomicUsize::new(0));
    let (answers, waiting) = sync_channel(MAX_ANSWERS);
    let link = Link {
        answers,
        budget: Arc::new(Mutex::new(ShowBudget::new(Instant::now()))),
        pending,
        live: Arc::new(AtomicU64::new(0)),
        ending: Arc::new(AtomicBool::new(false)),
    };
    {
        let current = current.clone();
        std::thread::spawn(move || write_answers(&waiting, &current));
    }
    {
        let link = link.clone();
        std::thread::spawn(move || accept(&listener, own, person, &current, &link, &tx, patience));
    }
    Ok(link)
}

fn write_answers(waiting: &Receiver<(u64, ToService)>, current: &Current) {
    for (number, answer) in waiting {
        let stream = current.lock().ok().and_then(|c| {
            c.as_ref()
                .filter(|(n, _)| *n == number)
                .and_then(|(_, s)| s.try_clone().ok())
        });
        if let Some(mut stream) = stream {
            let _ = stream.set_write_timeout(Some(DEADLINE));
            let _ = write_frame(&mut stream, &answer);
        }
    }
}

fn accept(
    listener: &UnixListener,
    own: u32,
    person: Option<u32>,
    current: &Current,
    link: &Link,
    tx: &Sender<Event>,
    patience: Duration,
) {
    let handshakes = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming().flatten() {
        let Ok(peer) = crowbar_ipc::peer_uid(&stream) else {
            continue;
        };
        if !allowed(peer, own, person) {
            log::warn!("SHELL notifications refused uid={peer}");
            continue;
        }
        if handshakes.fetch_add(1, Ordering::AcqRel) >= MAX_HANDSHAKES {
            handshakes.fetch_sub(1, Ordering::AcqRel);
            continue;
        }
        let (handshakes, current, link, tx) = (handshakes.clone(), current.clone(), link.clone(), tx.clone());
        std::thread::spawn(move || {
            let stated = connect(stream, peer, &current, &link, &tx, patience);
            handshakes.fetch_sub(1, Ordering::AcqRel);
            if let Some((reading, number)) = stated {
                read_service(reading, number, &current, &link, &tx);
            }
        });
    }
}

/// Takes a peer that states version 1 as the connected service, in the
/// place of the last, and returns its reading end and its number.
fn connect(
    mut stream: UnixStream,
    peer: u32,
    current: &Current,
    link: &Link,
    tx: &Sender<Event>,
    patience: Duration,
) -> Option<(UnixStream, u64)> {
    static CONNECTIONS: AtomicU64 = AtomicU64::new(0);
    if handshake(&mut stream, patience).is_err() {
        log::warn!("SHELL notifications refused a peer that did not state version 1");
        return None;
    }
    let reading = stream.try_clone().ok()?;
    let number = CONNECTIONS.fetch_add(1, Ordering::Relaxed) + 1;
    {
        // Emit end while holding lock so it precedes any frames from a newer connection.
        let mut current = current.lock().ok()?;
        link.live.store(number, Ordering::SeqCst);
        if let Some((_, old)) = current.replace((number, stream)) {
            // Drop the prior service's cards and in-flight frames before accepting the new connection's.
            let _ = old.shutdown(std::net::Shutdown::Both);
            link.end(tx);
        }
    }
    log::info!("SHELL notifications connected uid={peer}");
    Some((reading, number))
}

fn handshake(stream: &mut UnixStream, patience: Duration) -> Result<(), FrameError> {
    stream.set_read_timeout(Some(patience))?;
    stream.set_write_timeout(Some(DEADLINE))?;
    let hello = read_frame_bytes(stream, 64)?;
    if !states_version(&hello, VERSION_1) {
        return Err(FrameError::VersionMismatch { expected: VERSION_1 });
    }
    stream.write_all(&version_frame(VERSION_1))?;
    stream.set_read_timeout(None)?;
    Ok(())
}

/// Reads the service's frames until it goes, or sends one the shell does
/// not take, and passes each to the interface while few enough wait.
fn read_service(mut stream: UnixStream, number: u64, current: &Current, link: &Link, tx: &Sender<Event>) {
    while let Ok(message) = read_frame::<ToShell>(&mut stream, MAX_FRAME) {
        // A flood is bounded here too, whatever is on the other end.
        if let ToShell::Show { id, .. } = message
            && !link.budget.lock().is_ok_and(|mut b| b.take(Instant::now()))
        {
            link.closed(number, id, CloseReason::Undefined);
            continue;
        }
        if link.pending.fetch_add(1, Ordering::AcqRel) >= MAX_PENDING {
            link.taken();
            if let ToShell::Show { id, .. } = message {
                link.closed(number, id, CloseReason::Undefined);
            }
            continue;
        }
        if tx.send(Event::Notification(number, message)).is_err() {
            return;
        }
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
    // Only emit end if still the active connection, while locked so no next connection races ahead.
    if let Ok(mut c) = current.lock()
        && c.as_ref().is_some_and(|(n, _)| *n == number)
    {
        c.take();
        link.live.store(0, Ordering::SeqCst);
        log::info!("SHELL notifications connected=false");
        link.end(tx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channel::{Receiver, channel};
    use crowbar_ipc::frames::FramedStream;
    use crowbar_protocol::notifications::Urgency;
    use std::time::Instant;

    const PATIENCE: Duration = Duration::from_secs(20);

    fn temp_sock(label: &str) -> PathBuf {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "crowbaros-shell-notify-{}-{label}-{id}.sock",
            std::process::id()
        ))
    }

    fn connect(path: &Path) -> FramedStream {
        let deadline = Instant::now() + PATIENCE;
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
            actions: Vec::new(),
        }
    }

    fn closed(service: &mut FramedStream) -> (u32, CloseReason) {
        match service.read_frame().unwrap() {
            ToService::Closed { id, reason } => (id, reason),
            other @ ToService::Pressed { .. } => panic!("unexpected {other:?}"),
        }
    }

    fn next(rx: &mut Receiver<Event>) -> Event {
        let deadline = Instant::now() + PATIENCE;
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
        let (tx, mut rx) = channel();
        let link = start(&path, None, tx).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o660);
        let mut service = connect(&path);
        service.write_frame(&show(5)).unwrap();
        let number = match next(&mut rx) {
            Event::Notification(number, message) => {
                assert!(link.is_live(number));
                assert_eq!(message, show(5));
                number
            }
            other @ Event::NotificationsEnded => panic!("unexpected {other:?}"),
        };
        link.taken();
        link.closed(number, 5, CloseReason::Dismissed);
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
        let (tx, _rx) = channel();
        let _link = start(&path, None, tx).unwrap();
        let deadline = Instant::now() + PATIENCE;
        let mut peer = FramedStream::connect_before(&path, MAX_FRAME, deadline).unwrap();
        assert!(peer.handshake_before(2, deadline).is_err());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn a_flood_is_held_to_what_the_interface_can_take_and_the_rest_answered() {
        let path = temp_sock("flood");
        let (tx, rx) = channel();
        let _link = start(&path, None, tx).unwrap();
        let mut service = connect(&path);
        for id in 0..(MAX_PENDING as u32 + 4) {
            service.write_frame(&show(id)).unwrap();
        }
        let mut dropped = Vec::new();
        for _ in 0..4 {
            let (id, reason) = closed(&mut service);
            assert_eq!(reason, CloseReason::Undefined);
            dropped.push(id);
        }
        assert_eq!(
            dropped,
            (MAX_PENDING as u32..MAX_PENDING as u32 + 4).collect::<Vec<_>>()
        );
        let mut passed = 0;
        while let Ok(Event::Notification(..)) = rx.try_recv() {
            passed += 1;
        }
        assert_eq!(passed, MAX_PENDING);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn a_connection_may_show_a_burst_and_then_four_a_second() {
        let start = Instant::now();
        let mut budget = ShowBudget::new(start);
        for _ in 0..SHOW_BURST {
            assert!(budget.take(start));
        }
        assert!(!budget.take(start));
        assert!(!budget.take(start + Duration::from_millis(249)));
        assert!(budget.take(start + Duration::from_millis(250)));
        assert!(!budget.take(start + Duration::from_millis(250)));
    }

    #[test]
    fn a_peer_that_floods_the_shell_is_answered_past_its_burst() {
        let path = temp_sock("burst");
        let (tx, mut rx) = channel();
        let link = start(&path, None, tx).unwrap();
        // Pin refill an hour ahead so only the 1 remaining burst slot is usable.
        {
            let mut budget = link.budget.lock().unwrap();
            budget.held = 1000;
            budget.at = Instant::now() + Duration::from_secs(3600);
        }
        let mut peer = connect(&path);
        peer.write_frame(&show(1)).unwrap();
        assert!(matches!(next(&mut rx), Event::Notification(..)));
        link.taken();
        peer.write_frame(&show(2)).unwrap();
        let (id, reason) = closed(&mut peer);
        assert_eq!((id, reason), (2, CloseReason::Undefined));
        assert!(rx.try_recv().is_err());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn an_answer_for_a_replaced_service_does_not_reach_the_one_that_took_its_place() {
        let path = temp_sock("stale-answer");
        let (tx, mut rx) = channel();
        let link = start(&path, None, tx).unwrap();
        let mut first = connect(&path);
        first.write_frame(&show(1)).unwrap();
        let Event::Notification(old, _) = next(&mut rx) else {
            panic!("no card from the first service");
        };
        link.taken();
        let mut second = connect(&path);
        assert!(matches!(next(&mut rx), Event::NotificationsEnded));
        second.write_frame(&show(1)).unwrap();
        let Event::Notification(new, _) = next(&mut rx) else {
            panic!("no card from the second service");
        };
        link.taken();
        link.closed(old, 1, CloseReason::Dismissed);
        link.closed(new, 2, CloseReason::Expired);
        let answer: ToService = second.read_frame().unwrap();
        assert_eq!(
            answer,
            ToService::Closed {
                id: 2,
                reason: CloseReason::Expired
            }
        );
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn connecting_again_earns_no_new_burst() {
        let path = temp_sock("burst-again");
        let (tx, mut rx) = channel();
        let link = start(&path, None, tx).unwrap();
        let first = connect(&path);
        // Exhaust burst and pin refill an hour ahead so the test is clock-independent.
        {
            let mut budget = link.budget.lock().unwrap();
            budget.held = 0;
            budget.at = Instant::now() + Duration::from_secs(3600);
        }
        drop(first);
        assert!(matches!(next(&mut rx), Event::NotificationsEnded));
        let mut again = connect(&path);
        again.write_frame(&show(7)).unwrap();
        let (id, _) = closed(&mut again);
        assert_eq!(id, 7);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn a_peer_that_connects_again_and_again_queues_one_end_at_most() {
        let path = temp_sock("ends");
        let (tx, mut rx) = channel();
        let link = start(&path, None, tx).unwrap();
        let wait_until = |what: &dyn Fn() -> bool| {
            let deadline = Instant::now() + PATIENCE;
            while !what() {
                assert!(Instant::now() < deadline, "the shell did not get there");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        // Wait for each peer to become active and disconnect so earlier peers cannot race ahead.
        for _ in 0..10 {
            let before = link.live.load(Ordering::Acquire);
            let peer = connect(&path);
            wait_until(&|| {
                let live = link.live.load(Ordering::Acquire);
                live != 0 && live != before
            });
            drop(peer);
            wait_until(&|| link.live.load(Ordering::Acquire) == 0);
        }
        let mut last = connect(&path);
        last.write_frame(&show(1)).unwrap();
        let mut ends = 0;
        while let Event::NotificationsEnded = next(&mut rx) {
            ends += 1;
        }
        assert_eq!(ends, 1);
        link.taken();
        link.end_taken();
        drop(last);
        assert!(matches!(next(&mut rx), Event::NotificationsEnded));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn a_new_service_takes_the_place_of_the_last_and_the_last_is_no_longer_live() {
        let path = temp_sock("replace");
        let (tx, mut rx) = channel();
        let link = start(&path, None, tx).unwrap();
        let mut first = connect(&path);
        first.write_frame(&show(1)).unwrap();
        let Event::Notification(old, _) = next(&mut rx) else {
            panic!("no card from the first service");
        };
        let mut second = connect(&path);
        assert!(matches!(next(&mut rx), Event::NotificationsEnded));
        assert!(!link.is_live(old), "a replaced service's cards would still be drawn");
        second.write_frame(&show(1)).unwrap();
        let Event::Notification(new, _) = next(&mut rx) else {
            panic!("no card from the second service");
        };
        assert!(link.is_live(new));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn a_silent_peer_holds_up_no_other() {
        let path = temp_sock("silent");
        let (tx, mut rx) = channel();
        let _link = start_within(&path, None, tx, Duration::from_secs(3600)).unwrap();
        let _silent = UnixStream::connect(&path).unwrap();
        let mut service = connect(&path);
        service.write_frame(&show(9)).unwrap();
        assert!(matches!(next(&mut rx), Event::Notification(..)));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn a_frame_too_long_ends_the_connection() {
        let path = temp_sock("long");
        let (tx, mut rx) = channel();
        let _link = start(&path, None, tx).unwrap();
        let service = connect(&path);
        let mut raw = service.into_inner();
        use std::io::Write;
        raw.write_all(&((MAX_FRAME as u32) + 1).to_be_bytes()).unwrap();
        assert!(matches!(next(&mut rx), Event::NotificationsEnded));
        let _ = fs::remove_file(&path);
    }
}
