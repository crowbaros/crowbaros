//! The service's link to the shell (ADR 0041). The shell listens on a socket
//! that only the person's account and the shell's own may reach; the service connects, states
//! version 1, and sends each notification as a frame. The shell answers when
//! a card goes away. When the shell is not there, the service tries again,
//! from 200 ms up to every 5 s, and what apps send meanwhile is dropped: there
//! is no history.

use crowbar_ipc::frames::{FramedStream, VERSION_1};
use crowbar_ipc::notifications::{CloseReason, MAX_FRAME, ToService, ToShell};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::time::{Duration, Instant};

/// The most notifications waiting to be written to the shell.
pub const QUEUE: usize = 16;
/// How long a handshake, or a write, may take.
const DEADLINE: Duration = Duration::from_secs(2);
/// The first and the longest pause between tries to reach the shell.
const FIRST_RETRY: Duration = Duration::from_millis(200);
const LAST_RETRY: Duration = Duration::from_secs(5);

/// Called when a notification goes away: the shell said so, or it never
/// reached the shell.
pub type OnClosed = Arc<dyn Fn(u32, CloseReason) + Send + Sync>;

/// The service's end of the link.
#[derive(Clone)]
pub struct Link {
    queue: SyncSender<ToShell>,
    connected: Arc<AtomicBool>,
    on_closed: OnClosed,
}

impl Link {
    /// Starts the link to the shell's socket at `path` on a thread of its own.
    pub fn start(path: PathBuf, on_closed: OnClosed) -> Self {
        let (queue, waiting) = sync_channel(QUEUE);
        let connected = Arc::new(AtomicBool::new(false));
        let link = Self {
            queue,
            connected: connected.clone(),
            on_closed: on_closed.clone(),
        };
        std::thread::Builder::new()
            .name("shell-link".into())
            .spawn(move || run(&path, &waiting, &connected, &on_closed))
            .expect("the shell link's thread");
        link
    }

    /// Waits until the shell is connected, for at most `limit`, and returns
    /// whether it is. The bus holds an app's first call until the service
    /// takes its name, so a service that waits here before taking it passes
    /// that first notification on rather than dropping it.
    pub fn wait_connected(&self, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        while !self.connected.load(Ordering::Acquire) {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        true
    }

    /// Passes a message to the shell. A notification that cannot go, as the
    /// shell is not connected or too many wait, is closed at once.
    pub fn send(&self, message: ToShell) {
        if !self.connected.load(Ordering::Acquire) {
            closed_unsent(&message, &self.on_closed);
            return;
        }
        match self.queue.try_send(message) {
            Ok(()) => {}
            Err(TrySendError::Full(message) | TrySendError::Disconnected(message)) => {
                closed_unsent(&message, &self.on_closed);
            }
        }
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
pub fn next_retry(last: Duration) -> Duration {
    (last * 2).clamp(FIRST_RETRY, LAST_RETRY)
}

fn run(path: &Path, waiting: &Receiver<ToShell>, connected: &AtomicBool, on_closed: &OnClosed) {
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
                serve(stream, waiting, on_closed);
                connected.store(false, Ordering::Release);
                drop_waiting(waiting, on_closed);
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
    // The handshake left its deadline on the socket. The shell may send
    // nothing for a long time, and that is no reason to go.
    stream.set_read_timeout(None)?;
    Ok(stream)
}

/// Writes what waits to the shell, and reads what the shell answers, until
/// either end fails.
fn serve(stream: UnixStream, waiting: &Receiver<ToShell>, on_closed: &OnClosed) {
    let Ok(reading) = stream.try_clone() else {
        return;
    };
    let open = Arc::new(AtomicBool::new(true));
    let reader = {
        let open = open.clone();
        let on_closed = on_closed.clone();
        std::thread::spawn(move || {
            let mut framed = FramedStream::from_stream(reading, MAX_FRAME);
            while let Ok(ToService::Closed { id, reason }) = framed.read_frame::<ToService>() {
                on_closed(id, reason);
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
mod tests {
    use super::*;
    use crowbar_ipc::frames::{read_frame, read_frame_bytes, states_version, write_frame};
    use crowbar_ipc::notifications::Urgency;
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
        }
    }

    type Seen = Arc<Mutex<Vec<(u32, CloseReason)>>>;

    fn recorder() -> (OnClosed, Seen) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let record = seen.clone();
        (
            Arc::new(move |id, reason| record.lock().unwrap().push((id, reason))),
            seen,
        )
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
        let link = Link::start(temp_sock("absent"), on_closed);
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
            read_frame::<ToShell>(&mut peer, MAX_FRAME).unwrap()
        });
        let (on_closed, seen) = recorder();
        let link = Link::start(path.clone(), on_closed);
        assert!(link.wait_connected(Duration::from_secs(5)));
        link.send(show(1));
        assert_eq!(shell.join().unwrap(), show(1));
        assert!(seen.lock().unwrap().is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn with_no_shell_waiting_for_it_ends_at_its_limit() {
        let (on_closed, _) = recorder();
        let link = Link::start(temp_sock("never"), on_closed);
        let started = Instant::now();
        assert!(!link.wait_connected(Duration::from_millis(300)));
        assert!(started.elapsed() >= Duration::from_millis(300));
    }

    #[test]
    fn the_link_states_its_version_sends_frames_hears_closes_and_comes_back() {
        let path = temp_sock("shell");
        let (on_closed, seen) = recorder();
        let link = Link::start(path.clone(), on_closed);
        // The shell starts after the service, and then restarts.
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
    fn a_quiet_shell_keeps_the_link() {
        let path = temp_sock("quiet");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let (on_closed, seen) = recorder();
        let link = Link::start(path.clone(), on_closed);
        let (mut peer, _) = listener.accept().unwrap();
        let _ = read_frame_bytes(&mut peer, 64).unwrap();
        write_frame(&mut peer, &json!({ "version": VERSION_1 })).unwrap();
        wait_for(|| link.connected.load(Ordering::Acquire));
        // Longer than the handshake may take, with nothing from the shell.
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
        let link = Link::start(path.clone(), on_closed);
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
        let link = Link {
            queue,
            connected: Arc::new(AtomicBool::new(true)),
            on_closed,
        };
        for id in 0..(QUEUE as u32 + 5) {
            link.send(show(id));
        }
        let dropped: Vec<u32> = seen.lock().unwrap().iter().map(|(id, _)| *id).collect();
        assert_eq!(dropped, (QUEUE as u32..QUEUE as u32 + 5).collect::<Vec<_>>());
    }
}
