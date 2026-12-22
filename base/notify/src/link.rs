//! The service's link to the shell. The shell listens on a socket
//! that only the person's account and the shell's own may reach; the service connects, states
//! version 1, and sends each notification as a frame. The shell answers when
//! a card goes away. When the shell is not there, the service tries again,
//! from 200 ms up to every 5 s, and what apps send meanwhile is dropped: there
//! is no history. A close for a card the service passed on and has not heard
//! go always reaches the shell, once; any other close goes only while a small
//! bucket of its own has tokens. When the shell goes, so did every card it
//! had, and each app is told.

use crate::limits::Bucket;
use crowbar_ipc::frames::{FramedStream, VERSION_1};
use crowbar_protocol::notifications::{CloseReason, MAX_FRAME, ToService, ToShell};
use std::collections::VecDeque;
use std::io;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The most notifications waiting to be written to the shell.
const QUEUE: usize = 16;
/// How long a handshake, or a write, may take.
const DEADLINE: Duration = Duration::from_secs(2);
/// The first and the longest pause between tries to reach the shell.
const FIRST_RETRY: Duration = Duration::from_millis(200);
const LAST_RETRY: Duration = Duration::from_secs(5);
/// The most cards kept as open. The shell shows a few and says when each
/// goes, so any beyond these are cards whose end was not heard.
const MAX_OPEN: usize = 64;
/// Closes for cards not known to be open may go this many at once, and then
/// one a second, for all apps together.
const STRAY_BURST: u64 = 4;
const STRAY_PER_SECOND: u64 = 1;

/// Called when a notification goes away: the shell said so, or it never
/// reached the shell.
pub(crate) type OnClosed = Arc<dyn Fn(u32, CloseReason) + Send + Sync>;

/// Called with a button's key when the person presses it.
pub(crate) type OnPressed = Arc<dyn Fn(u32, String) + Send + Sync>;

/// The cards passed to the shell that have not gone, oldest last shown
/// first. A close for one of these always goes; any other close takes a
/// token from a small bucket of its own. Closes then never outnumber the
/// notifications the flood limits let through by more than that bucket.
#[derive(Debug)]
struct Open {
    ids: VecDeque<u32>,
    strays: Bucket,
}

impl Open {
    fn new(now: Instant) -> Self {
        Self {
            ids: VecDeque::new(),
            strays: Bucket::full(STRAY_BURST, now),
        }
    }

    fn shown(&mut self, id: u32) {
        self.take(id);
        if self.ids.len() >= MAX_OPEN {
            self.ids.pop_front();
        }
        self.ids.push_back(id);
    }

    fn contains(&self, id: u32) -> bool {
        self.ids.contains(&id)
    }

    fn clear(&mut self) -> VecDeque<u32> {
        std::mem::take(&mut self.ids)
    }

    /// Whether `id` was open. It is not any more.
    fn take(&mut self, id: u32) -> bool {
        let Some(at) = self.ids.iter().position(|open| *open == id) else {
            return false;
        };
        self.ids.remove(at);
        true
    }

    /// Whether a close for a card not known to be open may go now.
    fn stray_ready(&mut self, now: Instant) -> bool {
        self.strays.fill(STRAY_BURST, STRAY_PER_SECOND, now);
        self.strays.ready()
    }
}

/// The service's end of the link.
#[derive(Clone)]
pub(crate) struct Link {
    queue: SyncSender<ToShell>,
    connected: Arc<AtomicBool>,
    open: Arc<Mutex<Open>>,
    /// Tells the app.
    notify: OnClosed,
    /// Tells the app, and forgets the card.
    on_closed: OnClosed,
}

impl Link {
    /// Starts the link to the shell's socket at `path` on a thread of its own.
    pub(crate) fn start(path: PathBuf, on_closed: OnClosed, on_pressed: OnPressed) -> io::Result<Self> {
        let (queue, waiting) = sync_channel(QUEUE);
        let link = Self::new(queue, on_closed);
        let connected = link.connected.clone();
        let open = link.open.clone();
        let on_closed = link.on_closed.clone();
        std::thread::Builder::new()
            .name("shell-link".into())
            .spawn(move || run(&path, &waiting, &connected, &open, &on_closed, &on_pressed))?;
        Ok(link)
    }

    fn new(queue: SyncSender<ToShell>, on_closed: OnClosed) -> Self {
        let open = Arc::new(Mutex::new(Open::new(Instant::now())));
        let gone = open.clone();
        Self {
            queue,
            connected: Arc::new(AtomicBool::new(false)),
            open,
            notify: on_closed.clone(),
            on_closed: Arc::new(move |id, reason| {
                gone.lock().unwrap_or_else(PoisonError::into_inner).take(id);
                on_closed(id, reason);
            }),
        }
    }

    /// Waits until the shell is connected, for at most `limit`, and returns
    /// whether it is. The bus holds an app's first call until the service
    /// takes its name, so a service that waits here before taking it passes
    /// that first notification on rather than dropping it.
    pub(crate) fn wait_connected(&self, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        while !self.connected.load(Ordering::Acquire) {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        true
    }

    /// Passes a message to the shell. A new notification that cannot go, as
    /// the shell is not connected or too many wait, is closed at once; an
    /// update that cannot go leaves its card as it was. A close for a card
    /// not known to be open goes only while the bucket for those has tokens.
    /// Returns whether the message went.
    pub(crate) fn send(&self, message: ToShell) -> bool {
        self.send_at(message, Instant::now())
    }

    /// Whether the shell has this card, as far as the service has heard.
    pub(crate) fn is_open(&self, id: u32) -> bool {
        self.open.lock().unwrap_or_else(PoisonError::into_inner).contains(id)
    }

    fn send_at(&self, message: ToShell, now: Instant) -> bool {
        let (ToShell::Show { id, .. } | ToShell::Close { id }) = message;
        let show = matches!(message, ToShell::Show { .. });
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        let was_open = open.contains(id);
        let stray = !show && !was_open;
        if stray && !open.stray_ready(now) {
            return false;
        }
        let sent = self.connected.load(Ordering::Acquire) && self.queue.try_send(message).is_ok();
        match (show, sent) {
            (true, true) => open.shown(id),
            (false, true) if stray => {
                open.strays.take();
            }
            (false, true) => {
                open.take(id);
            }
            (true, false) if !was_open => {
                drop(open);
                (self.notify)(id, CloseReason::Undefined);
            }
            _ => {}
        }
        sent
    }
}

fn closed_unsent(message: &ToShell, on_closed: &OnClosed) {
    if let ToShell::Show { id, .. } = message {
        on_closed(*id, CloseReason::Undefined);
    }
}

/// Closes what waits to be written: it never reaches the shell.
fn drop_waiting(waiting: &Receiver<ToShell>, on_closed: &OnClosed) {
    while let Ok(message) = waiting.try_recv() {
        closed_unsent(&message, on_closed);
    }
}

/// The pause before the next try, after `last`.
fn next_retry(last: Duration) -> Duration {
    (last * 2).clamp(FIRST_RETRY, LAST_RETRY)
}

fn run(
    path: &Path,
    waiting: &Receiver<ToShell>,
    connected: &AtomicBool,
    open: &Mutex<Open>,
    on_closed: &OnClosed,
    on_pressed: &OnPressed,
) {
    let mut retry = FIRST_RETRY;
    let mut said_waiting = false;
    loop {
        match connect(path) {
            Ok(stream) => {
                log::info!("NOTIFY shell connected={}", path.display());
                // What was queued as the last connection ended is stale.
                drop_waiting(waiting, on_closed);
                said_waiting = false;
                retry = FIRST_RETRY;
                connected.store(true, Ordering::Release);
                serve(stream, waiting, on_closed, on_pressed);
                let mut lost = {
                    let mut open = open.lock().unwrap_or_else(PoisonError::into_inner);
                    connected.store(false, Ordering::Release);
                    open.clear()
                };
                while let Ok(message) = waiting.try_recv() {
                    if let ToShell::Show { id, .. } = message
                        && !lost.contains(&id)
                    {
                        lost.push_back(id);
                    }
                }
                for id in lost {
                    on_closed(id, CloseReason::Undefined);
                }
                log::info!("NOTIFY shell connected=false");
            }
            Err(error) => {
                if !said_waiting {
                    log::info!("NOTIFY waiting for the shell at {}: {error}", path.display());
                    said_waiting = true;
                }
                std::thread::sleep(retry);
                retry = next_retry(retry);
            }
        }
    }
}

fn connect(path: &Path) -> Result<UnixStream, crowbar_ipc::frames::FrameError> {
    let deadline = Instant::now() + DEADLINE;
    let mut framed = FramedStream::connect_before(path, MAX_FRAME, deadline)?;
    framed.handshake_before(VERSION_1, deadline)?;
    let stream = framed.into_inner();
    // Clear the read timeout left by handshake_before so an idle shell does not disconnect.
    stream.set_read_timeout(None)?;
    Ok(stream)
}

/// Writes what waits to the shell, and reads what the shell answers, until
/// either end fails.
fn serve(stream: UnixStream, waiting: &Receiver<ToShell>, on_closed: &OnClosed, on_pressed: &OnPressed) {
    let Ok(reading) = stream.try_clone() else {
        return;
    };
    let open = Arc::new(AtomicBool::new(true));
    let reader = {
        let open = open.clone();
        let on_closed = on_closed.clone();
        let on_pressed = on_pressed.clone();
        std::thread::spawn(move || {
            let mut framed = FramedStream::from_stream(reading, MAX_FRAME);
            while let Ok(message) = framed.read_frame::<ToService>() {
                match message {
                    ToService::Pressed { id, key } => on_pressed(id, key),
                    ToService::Closed { id, reason } => on_closed(id, reason),
                }
            }
            open.store(false, Ordering::Release);
            let _ = framed.into_inner().shutdown(std::net::Shutdown::Both);
        })
    };
    let mut framed = FramedStream::from_stream(stream, MAX_FRAME);
    while open.load(Ordering::Acquire) {
        match waiting.recv_timeout(Duration::from_millis(250)) {
            Ok(message) => {
                if framed.write_frame_before(&message, Instant::now() + DEADLINE).is_err() {
                    closed_unsent(&message, on_closed);
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let _ = framed.into_inner().shutdown(std::net::Shutdown::Both);
    let _ = reader.join();
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crowbar_ipc::frames::{read_frame, read_frame_bytes, states_version, write_frame};
    use crowbar_protocol::notifications::Urgency;
    use serde_json::json;
    use std::os::unix::net::UnixListener;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;

    fn temp_sock(label: &str) -> PathBuf {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("crowbar-notify-{}-{label}-{id}.sock", std::process::id()))
    }

    fn show(id: u32) -> ToShell {
        ToShell::Show {
            id,
            app: "app".into(),
            summary: "hello".into(),
            body: String::new(),
            urgency: Urgency::Normal,
            timeout_ms: Some(8000),
            actions: Vec::new(),
        }
    }

    pub(crate) type Seen = Arc<Mutex<Vec<(u32, CloseReason)>>>;

    fn recorder() -> (OnClosed, Seen) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let record = seen.clone();
        (
            Arc::new(move |id, reason| record.lock().unwrap().push((id, reason))),
            seen,
        )
    }

    fn unpressed() -> OnPressed {
        Arc::new(|id, key| panic!("card {id} has no button {key:?}"))
    }

    fn wait_for(what: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !what() {
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn retries_back_off_from_200_ms_to_5_s() {
        let mut retry = FIRST_RETRY;
        let mut seen = vec![retry];
        for _ in 0..8 {
            retry = next_retry(retry);
            seen.push(retry);
        }
        let ms: Vec<u128> = seen.iter().map(Duration::as_millis).collect();
        assert_eq!(ms, [200, 400, 800, 1600, 3200, 5000, 5000, 5000, 5000]);
    }

    #[test]
    fn with_no_shell_a_notification_is_dropped_and_closed() {
        let (on_closed, seen) = recorder();
        let link = Link::start(temp_sock("absent"), on_closed, unpressed()).unwrap();
        link.send(show(3));
        link.send(ToShell::Close { id: 3 });
        assert_eq!(*seen.lock().unwrap(), [(3, CloseReason::Undefined)]);
    }

    #[test]
    fn a_service_that_waits_for_the_shell_passes_on_its_first_notification() {
        let path = temp_sock("first");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let shell = std::thread::spawn(move || {
            let (mut peer, _) = listener.accept().unwrap();
            let _ = read_frame_bytes(&mut peer, 64).unwrap();
            write_frame(&mut peer, &json!({ "version": VERSION_1 })).unwrap();
            let first = read_frame::<ToShell>(&mut peer, MAX_FRAME).unwrap();
            (peer, first)
        });
        let (on_closed, seen) = recorder();
        let link = Link::start(path.clone(), on_closed, unpressed()).unwrap();
        assert!(link.wait_connected(Duration::from_secs(5)));
        link.send(show(1));
        let (_peer, first) = shell.join().unwrap();
        assert_eq!(first, show(1));
        assert!(seen.lock().unwrap().is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn with_no_shell_waiting_for_it_ends_at_its_limit() {
        let (on_closed, _) = recorder();
        let link = Link::start(temp_sock("never"), on_closed, unpressed()).unwrap();
        let started = Instant::now();
        assert!(!link.wait_connected(Duration::from_millis(300)));
        assert!(started.elapsed() >= Duration::from_millis(300));
    }

    #[test]
    fn the_link_states_its_version_sends_frames_hears_closes_and_comes_back() {
        let path = temp_sock("shell");
        let (on_closed, seen) = recorder();
        let link = Link::start(path.clone(), on_closed, unpressed()).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        for round in 0..2u32 {
            let _ = std::fs::remove_file(&path);
            let listener = UnixListener::bind(&path).unwrap();
            let (mut peer, _) = listener.accept().unwrap();
            let hello = read_frame_bytes(&mut peer, 64).unwrap();
            assert!(states_version(&hello, VERSION_1));
            write_frame(&mut peer, &json!({ "version": VERSION_1 })).unwrap();
            wait_for(|| link.connected.load(Ordering::Acquire));
            link.send(show(10 + round));
            let got: ToShell = read_frame(&mut peer, MAX_FRAME).unwrap();
            assert_eq!(got, show(10 + round));
            write_frame(
                &mut peer,
                &ToService::Closed {
                    id: 10 + round,
                    reason: CloseReason::Dismissed,
                },
            )
            .unwrap();
            wait_for(|| seen.lock().unwrap().len() as u32 == round + 1);
            assert!(!link.open.lock().unwrap().contains(10 + round));
            drop(peer);
            drop(listener);
            wait_for(|| !link.connected.load(Ordering::Acquire));
        }
        assert_eq!(
            *seen.lock().unwrap(),
            [(10, CloseReason::Dismissed), (11, CloseReason::Dismissed)]
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn every_card_the_shell_had_is_closed_once_when_it_goes() {
        let path = temp_sock("lost");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let (on_closed, seen) = recorder();
        let link = Link::start(path.clone(), on_closed, unpressed()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        let _ = read_frame_bytes(&mut peer, 64).unwrap();
        write_frame(&mut peer, &json!({ "version": VERSION_1 })).unwrap();
        assert!(link.wait_connected(Duration::from_secs(5)));
        for id in 1..=3 {
            link.send(show(id));
            assert_eq!(read_frame::<ToShell>(&mut peer, MAX_FRAME).unwrap(), show(id));
        }
        let reason = CloseReason::Dismissed;
        write_frame(&mut peer, &ToService::Closed { id: 2, reason }).unwrap();
        wait_for(|| seen.lock().unwrap().len() == 1);
        drop(listener);
        drop(peer);
        wait_for(|| seen.lock().unwrap().len() == 3);
        link.send(show(4));
        assert_eq!(
            *seen.lock().unwrap(),
            [
                (2, CloseReason::Dismissed),
                (1, CloseReason::Undefined),
                (3, CloseReason::Undefined),
                (4, CloseReason::Undefined)
            ]
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_pressed_button_is_told_by_its_key_before_the_card_goes() {
        let path = temp_sock("pressed");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let told = Arc::new(Mutex::new(Vec::new()));
        let (closing, pressing) = (told.clone(), told.clone());
        let link = Link::start(
            path.clone(),
            Arc::new(move |id, reason| closing.lock().unwrap().push((id, format!("{reason:?}")))),
            Arc::new(move |id, key| pressing.lock().unwrap().push((id, key))),
        )
        .unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        let _ = read_frame_bytes(&mut peer, 64).unwrap();
        write_frame(&mut peer, &json!({ "version": VERSION_1 })).unwrap();
        assert!(link.wait_connected(Duration::from_secs(5)));
        let key = "switch".to_string();
        write_frame(&mut peer, &ToService::Pressed { id: 4, key }).unwrap();
        let reason = CloseReason::Dismissed;
        write_frame(&mut peer, &ToService::Closed { id: 4, reason }).unwrap();
        wait_for(|| told.lock().unwrap().len() == 2);
        assert_eq!(
            *told.lock().unwrap(),
            [(4, "switch".to_string()), (4, "Dismissed".to_string())]
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_quiet_shell_keeps_the_link() {
        let path = temp_sock("quiet");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let (on_closed, seen) = recorder();
        let link = Link::start(path.clone(), on_closed, unpressed()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        let _ = read_frame_bytes(&mut peer, 64).unwrap();
        write_frame(&mut peer, &json!({ "version": VERSION_1 })).unwrap();
        wait_for(|| link.connected.load(Ordering::Acquire));
        std::thread::sleep(DEADLINE + Duration::from_millis(500));
        assert!(
            link.connected.load(Ordering::Acquire),
            "the link went when the shell was quiet"
        );
        link.send(show(1));
        let got: ToShell = read_frame(&mut peer, MAX_FRAME).unwrap();
        assert_eq!(got, show(1));
        assert!(seen.lock().unwrap().is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_shell_that_answers_with_another_version_is_not_used() {
        let path = temp_sock("version");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let (on_closed, _) = recorder();
        let link = Link::start(path.clone(), on_closed, unpressed()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        let _ = read_frame_bytes(&mut peer, 64).unwrap();
        write_frame(&mut peer, &json!({ "version": 2 })).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(!link.connected.load(Ordering::Acquire));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_full_queue_drops_and_closes_what_is_over() {
        let (queue, _waiting) = sync_channel(QUEUE);
        let (on_closed, seen) = recorder();
        let link = Link::new(queue, on_closed);
        link.connected.store(true, Ordering::Release);
        for id in 0..(QUEUE as u32 + 5) {
            link.send(show(id));
        }
        let dropped: Vec<u32> = seen.lock().unwrap().iter().map(|(id, _)| *id).collect();
        assert_eq!(dropped, (QUEUE as u32..QUEUE as u32 + 5).collect::<Vec<_>>());
    }

    #[test]
    fn only_an_open_card_is_closed_and_only_once() {
        let (queue, waiting) = sync_channel(QUEUE);
        let (on_closed, _) = recorder();
        let link = Link::new(queue, on_closed);
        link.connected.store(true, Ordering::Release);
        let now = Instant::now();
        for _ in 0..1000 {
            link.send_at(ToShell::Close { id: 7 }, now);
        }
        link.send_at(show(1), now);
        link.send_at(show(2), now);
        (link.on_closed)(2, CloseReason::Expired);
        for _ in 0..1000 {
            link.send_at(ToShell::Close { id: 1 }, now);
            link.send_at(ToShell::Close { id: 2 }, now);
        }
        let sent: Vec<ToShell> = waiting.try_iter().collect();
        let mut expected = vec![ToShell::Close { id: 7 }; STRAY_BURST as usize];
        expected.extend([show(1), show(2), ToShell::Close { id: 1 }]);
        assert_eq!(sent, expected);
        let later = now + Duration::from_secs(1);
        for _ in 0..1000 {
            link.send_at(ToShell::Close { id: 7 }, later);
        }
        assert_eq!(waiting.try_iter().collect::<Vec<_>>(), [ToShell::Close { id: 7 }]);
    }

    #[test]
    fn a_stray_close_that_cannot_go_spends_no_token() {
        let (queue, waiting) = sync_channel(QUEUE);
        let (on_closed, _) = recorder();
        let link = Link::new(queue, on_closed);
        let now = Instant::now();
        for _ in 0..10 {
            link.send_at(ToShell::Close { id: 7 }, now);
        }
        link.connected.store(true, Ordering::Release);
        for _ in 0..10 {
            link.send_at(ToShell::Close { id: 7 }, now);
        }
        assert_eq!(waiting.try_iter().count(), STRAY_BURST as usize);
    }

    #[test]
    fn a_card_never_sent_is_not_kept_as_open() {
        let (on_closed, _) = recorder();
        let link = Link::start(temp_sock("unsent"), on_closed, unpressed()).unwrap();
        link.send(show(4));
        assert!(!link.open.lock().unwrap().contains(4));
    }

    #[test]
    fn a_close_after_an_earlier_showing_was_heard_to_end_goes_as_a_stray() {
        let (queue, waiting) = sync_channel(QUEUE);
        let (on_closed, _) = recorder();
        let link = Link::new(queue, on_closed);
        link.connected.store(true, Ordering::Release);
        link.send(show(1));
        link.send(show(1));
        (link.on_closed)(1, CloseReason::Undefined);
        link.send(ToShell::Close { id: 1 });
        let sent: Vec<ToShell> = waiting.try_iter().collect();
        assert_eq!(sent, [show(1), show(1), ToShell::Close { id: 1 }]);
    }

    #[test]
    fn the_open_cards_kept_are_bounded_and_the_oldest_go_first() {
        let mut open = Open::new(Instant::now());
        for id in 0..(MAX_OPEN as u32 + 10) {
            open.shown(id);
        }
        open.shown(10);
        open.shown(MAX_OPEN as u32 + 10);
        assert_eq!(open.ids.len(), MAX_OPEN);
        assert!(!open.take(9));
        assert!(!open.take(11));
        assert!(open.take(10));
        assert!(open.take(12));
    }

    /// A link that counts as connected, and what it would write to the shell.
    pub(crate) fn connected_link(queue: usize) -> (Link, Receiver<ToShell>, Seen) {
        let (queue, waiting) = sync_channel(queue);
        let (on_closed, seen) = recorder();
        let link = Link::new(queue, on_closed);
        link.connected.store(true, Ordering::Release);
        (link, waiting, seen)
    }

    fn full_link() -> (Link, Receiver<ToShell>, Seen) {
        let (link, waiting, seen) = connected_link(1);
        link.send(show(1));
        link.send(show(2));
        (link, waiting, seen)
    }

    #[test]
    fn an_update_that_cannot_go_leaves_its_card_open_and_closable() {
        let (link, waiting, seen) = full_link();
        link.send(show(1));
        assert!(link.open.lock().unwrap().contains(1));
        assert_eq!(*seen.lock().unwrap(), [(2, CloseReason::Undefined)]);
        assert_eq!(waiting.try_recv().unwrap(), show(1));
        link.send(ToShell::Close { id: 1 });
        assert_eq!(waiting.try_recv().unwrap(), ToShell::Close { id: 1 });
    }

    #[test]
    fn a_close_that_cannot_go_may_be_asked_again() {
        let (link, waiting, _) = full_link();
        link.send(ToShell::Close { id: 1 });
        assert!(link.open.lock().unwrap().contains(1));
        assert_eq!(waiting.try_recv().unwrap(), show(1));
        link.send(ToShell::Close { id: 1 });
        assert_eq!(waiting.try_recv().unwrap(), ToShell::Close { id: 1 });
    }

    #[test]
    fn the_cards_a_shell_went_away_with_are_not_open() {
        let path = temp_sock("gone");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let (on_closed, _) = recorder();
        let link = Link::start(path.clone(), on_closed, unpressed()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        let _ = read_frame_bytes(&mut peer, 64).unwrap();
        write_frame(&mut peer, &json!({ "version": VERSION_1 })).unwrap();
        wait_for(|| link.connected.load(Ordering::Acquire));
        link.send(show(1));
        assert_eq!(read_frame::<ToShell>(&mut peer, MAX_FRAME).unwrap(), show(1));
        assert!(link.open.lock().unwrap().contains(1));
        drop(peer);
        drop(listener);
        wait_for(|| !link.connected.load(Ordering::Acquire));
        assert!(!link.open.lock().unwrap().contains(1));
        let _ = std::fs::remove_file(&path);
    }
}
