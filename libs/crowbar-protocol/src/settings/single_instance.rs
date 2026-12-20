// SPDX-License-Identifier: MIT
//! Per-user single-instance control socket for Settings apps, verified with
//! `SO_PEERCRED` and framed with [`crowbar_ipc::line`].

use super::{ControlReply, ControlRequest, MAX_CONTROL_REPLY_BYTES, MAX_CONTROL_REQUEST_BYTES};
use crowbar_ipc::line::{LineError, line_exchange_stream, read_bounded_line, write_json_line};
use crowbar_ipc::{current_euid, peer_uid};
use std::fmt;
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions, TryLockError};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(2);
const ACQUIRE_RETRY_DELAY: Duration = Duration::from_millis(15);
const CLIENT_READ_TIMEOUT: Duration = Duration::from_secs(4);
const CLIENT_WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const SERVER_READ_TIMEOUT: Duration = Duration::from_secs(2);
const SERVER_WRITE_TIMEOUT: Duration = Duration::from_secs(2);

/// Errors returned while acquiring or forwarding to a Settings single-instance socket.
#[derive(Debug)]
pub enum SingleInstanceError {
    Io(io::Error),
    Line(LineError),
    PeerUidMismatch { expected: u32, actual: u32 },
    InvalidPath(String),
    TimedOut,
}

impl fmt::Display for SingleInstanceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "single-instance I/O failed: {err}"),
            Self::Line(err) => write!(f, "single-instance exchange failed: {err}"),
            Self::PeerUidMismatch { expected, actual } => {
                write!(f, "peer UID mismatch: expected {expected}, got {actual}")
            }
            Self::InvalidPath(message) => f.write_str(message),
            Self::TimedOut => f.write_str("timed out waiting for running settings instance"),
        }
    }
}

impl std::error::Error for SingleInstanceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::Line(err) => Some(err),
            Self::PeerUidMismatch { .. } | Self::InvalidPath(_) | Self::TimedOut => None,
        }
    }
}

/// Result of attempting to become the primary instance or forward to an existing one.
#[derive(Debug)]
pub enum AcquireOutcome {
    /// This process holds the instance lock and owns the bound control socket.
    Primary(SingleInstanceListener),
    /// A running instance for the same user handled the forwarded request.
    Forwarded(ControlReply),
}

/// Bound single-instance control socket owned by the primary process.
#[derive(Debug)]
pub struct SingleInstanceListener {
    listener: UnixListener,
    socket_path: PathBuf,
    lock_file: File,
    expected_uid: u32,
}

/// Keeps the background accept loop, socket file, and instance lock alive until dropped.
pub struct SingleInstanceGuard {
    socket_path: PathBuf,
    stopped: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    _lock_file: File,
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        let _ = UnixStream::connect(&self.socket_path);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        remove_socket_if_socket(&self.socket_path);
    }
}

enum ForwardError {
    NotListening,
    Other(SingleInstanceError),
}

fn lock_path_for(socket_path: &Path) -> PathBuf {
    socket_path.with_extension("lock")
}

fn remove_socket_if_socket(path: &Path) {
    if let Ok(meta) = fs::symlink_metadata(path)
        && meta.file_type().is_socket()
    {
        let _ = fs::remove_file(path);
    }
}

fn ensure_private_dir(dir: &Path, expected_uid: u32) -> Result<(), SingleInstanceError> {
    if !dir.exists() {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(SingleInstanceError::Io)?;
    }
    let meta = fs::symlink_metadata(dir).map_err(SingleInstanceError::Io)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(SingleInstanceError::InvalidPath(format!(
            "control socket directory is not a directory: {}",
            dir.display()
        )));
    }
    if meta.uid() != expected_uid {
        return Err(SingleInstanceError::PeerUidMismatch {
            expected: expected_uid,
            actual: meta.uid(),
        });
    }
    if meta.mode() & 0o777 != 0o700 {
        fs::set_permissions(dir, Permissions::from_mode(0o700)).map_err(SingleInstanceError::Io)?;
    }
    Ok(())
}

fn open_lock_file(path: &Path, expected_uid: u32) -> Result<File, SingleInstanceError> {
    if let Ok(meta) = fs::symlink_metadata(path)
        && (meta.file_type().is_symlink() || !meta.is_file())
    {
        return Err(SingleInstanceError::InvalidPath(format!(
            "instance lock path is not a regular file: {}",
            path.display()
        )));
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
        .map_err(SingleInstanceError::Io)?;
    let meta = file.metadata().map_err(SingleInstanceError::Io)?;
    if !meta.is_file() {
        return Err(SingleInstanceError::InvalidPath(format!(
            "instance lock path is not a regular file: {}",
            path.display()
        )));
    }
    if meta.uid() != expected_uid {
        return Err(SingleInstanceError::PeerUidMismatch {
            expected: expected_uid,
            actual: meta.uid(),
        });
    }
    Ok(file)
}

fn forward_once(socket_path: &Path, request: &ControlRequest, expected_uid: u32) -> Result<ControlReply, ForwardError> {
    let mut stream = match UnixStream::connect(socket_path) {
        Ok(stream) => stream,
        Err(err) if matches!(err.kind(), ErrorKind::ConnectionRefused | ErrorKind::NotFound) => {
            return Err(ForwardError::NotListening);
        }
        Err(err) => return Err(ForwardError::Other(SingleInstanceError::Io(err))),
    };
    let actual_uid = peer_uid(&stream).map_err(|err| ForwardError::Other(SingleInstanceError::Io(err)))?;
    if actual_uid != expected_uid {
        return Err(ForwardError::Other(SingleInstanceError::PeerUidMismatch {
            expected: expected_uid,
            actual: actual_uid,
        }));
    }
    line_exchange_stream(
        &mut stream,
        request,
        MAX_CONTROL_REPLY_BYTES,
        CLIENT_READ_TIMEOUT,
        CLIENT_WRITE_TIMEOUT,
    )
    .map_err(|err| ForwardError::Other(SingleInstanceError::Line(err)))
}

/// Acquires single-instance ownership at `socket_path` or forwards `request`
/// to an already-running instance owned by the same user ID.
///
/// Racing starts are serialized with an advisory lock beside `socket_path` so
/// exactly one instance binds and all concurrent invocations forward cleanly.
/// Stale sockets left behind after a crash (`ECONNREFUSED`) are verified to be
/// Unix sockets and unlinked before binding.
pub fn acquire_or_forward(socket_path: &Path, request: &ControlRequest) -> Result<AcquireOutcome, SingleInstanceError> {
    acquire_or_forward_with_timeout(socket_path, request, ACQUIRE_TIMEOUT)
}

fn acquire_or_forward_with_timeout(
    socket_path: &Path,
    request: &ControlRequest,
    timeout: Duration,
) -> Result<AcquireOutcome, SingleInstanceError> {
    let expected_uid = current_euid();
    let parent = socket_path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .ok_or_else(|| SingleInstanceError::InvalidPath("control socket path has no parent directory".into()))?;
    ensure_private_dir(parent, expected_uid)?;

    let lock_path = lock_path_for(socket_path);
    let lock_file = open_lock_file(&lock_path, expected_uid)?;
    let deadline = Instant::now() + timeout;

    loop {
        match lock_file.try_lock() {
            Ok(()) => {
                if let Ok(meta) = fs::symlink_metadata(socket_path) {
                    if !meta.file_type().is_socket() {
                        return Err(SingleInstanceError::InvalidPath(format!(
                            "control socket path exists and is not a Unix socket: {}",
                            socket_path.display()
                        )));
                    }
                    match forward_once(socket_path, request, expected_uid) {
                        Ok(reply) => return Ok(AcquireOutcome::Forwarded(reply)),
                        Err(ForwardError::NotListening) => {
                            fs::remove_file(socket_path).map_err(SingleInstanceError::Io)?;
                        }
                        Err(ForwardError::Other(err)) => return Err(err),
                    }
                }
                let listener = UnixListener::bind(socket_path).map_err(SingleInstanceError::Io)?;
                fs::set_permissions(socket_path, Permissions::from_mode(0o600)).map_err(SingleInstanceError::Io)?;
                return Ok(AcquireOutcome::Primary(SingleInstanceListener {
                    listener,
                    socket_path: socket_path.to_path_buf(),
                    lock_file,
                    expected_uid,
                }));
            }
            Err(TryLockError::WouldBlock) => match forward_once(socket_path, request, expected_uid) {
                Ok(reply) => return Ok(AcquireOutcome::Forwarded(reply)),
                Err(ForwardError::NotListening) => {
                    if Instant::now() >= deadline {
                        return Err(SingleInstanceError::TimedOut);
                    }
                    thread::sleep(ACQUIRE_RETRY_DELAY);
                }
                Err(ForwardError::Other(err)) => return Err(err),
            },
            Err(TryLockError::Error(err)) => return Err(SingleInstanceError::Io(err)),
        }
    }
}

fn serve_stream(
    mut stream: UnixStream,
    expected_uid: u32,
    handler: impl FnOnce(ControlRequest) -> ControlReply,
) -> bool {
    let Ok(actual_uid) = peer_uid(&stream) else {
        return false;
    };
    if actual_uid != expected_uid {
        return false;
    }
    if stream.set_read_timeout(Some(SERVER_READ_TIMEOUT)).is_err()
        || stream.set_write_timeout(Some(SERVER_WRITE_TIMEOUT)).is_err()
    {
        return false;
    }
    let reply = match read_bounded_line(&stream, MAX_CONTROL_REQUEST_BYTES) {
        Ok(line) => match serde_json::from_str::<ControlRequest>(&line) {
            Ok(request) => handler(request),
            Err(err) => ControlReply::Error {
                message: format!("invalid navigation request: {err}"),
            },
        },
        Err(err) => ControlReply::Error {
            message: format!("could not read navigation request: {err}"),
        },
    };
    write_json_line(&mut stream, &reply).is_ok()
}

impl SingleInstanceListener {
    /// Path where this listener is bound.
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Accepts and handles a single client connection, verifying `SO_PEERCRED`
    /// UID ownership before decoding and dispatching the request.
    pub fn accept_one(&self, handler: impl FnOnce(ControlRequest) -> ControlReply) -> io::Result<bool> {
        let (stream, _) = self.listener.accept()?;
        Ok(serve_stream(stream, self.expected_uid, handler))
    }

    /// Spawns a background thread accepting control requests until the returned
    /// [`SingleInstanceGuard`] is dropped.
    pub fn spawn(self, handler: impl Fn(ControlRequest) -> ControlReply + Send + 'static) -> SingleInstanceGuard {
        let stopped = Arc::new(AtomicBool::new(false));
        let stopped_for_thread = Arc::clone(&stopped);
        let listener = self.listener;
        let expected_uid = self.expected_uid;
        let socket_path = self.socket_path;
        let lock_file = self.lock_file;

        let thread = thread::spawn(move || {
            for incoming in listener.incoming() {
                if stopped_for_thread.load(Ordering::Acquire) {
                    break;
                }
                if let Ok(stream) = incoming {
                    let _ = serve_stream(stream, expected_uid, &handler);
                }
            }
            drop(listener);
        });

        SingleInstanceGuard {
            socket_path,
            stopped,
            thread: Some(thread),
            _lock_file: lock_file,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::NavigateOutcome;
    use std::io::Write;
    use std::sync::atomic::AtomicUsize;
    use std::sync::{Barrier, Mutex};

    fn temp_socket(label: &str) -> (PathBuf, PathBuf) {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from("/tmp").join(format!("cb-settings-si-{}-{label}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let sock = dir.join("socket");
        (dir, sock)
    }

    fn nav(target: Option<&str>) -> ControlRequest {
        ControlRequest::Navigate {
            target: target.map(str::to_owned),
            trial_invitation: None,
        }
    }

    #[test]
    fn primary_accepts_forwarded_navigation_and_cleans_up_on_drop() {
        let (dir, sock) = temp_socket("roundtrip");
        let AcquireOutcome::Primary(listener) = acquire_or_forward(&sock, &nav(None)).unwrap() else {
            panic!("expected primary");
        };
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_in_handler = Arc::clone(&seen);
        let guard = listener.spawn(move |req| {
            seen_in_handler.lock().unwrap().push(req);
            ControlReply::Ok {
                outcome: NavigateOutcome::Navigated,
            }
        });

        let forwarded = acquire_or_forward(&sock, &nav(Some("crowbar-studio-settings://displays"))).unwrap();
        assert!(
            matches!(
                forwarded,
                AcquireOutcome::Forwarded(ControlReply::Ok {
                    outcome: NavigateOutcome::Navigated,
                })
            ),
            "{forwarded:?}"
        );
        assert_eq!(
            *seen.lock().unwrap(),
            vec![nav(Some("crowbar-studio-settings://displays"))]
        );

        drop(guard);
        assert!(!sock.exists(), "socket should be removed when guard drops");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_socket_after_crash_is_detected_unlinked_and_rebound() {
        let (dir, sock) = temp_socket("stale");
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(&dir, Permissions::from_mode(0o700)).unwrap();
        let stale_listener = UnixListener::bind(&sock).unwrap();
        drop(stale_listener);
        assert!(sock.exists());

        let outcome = acquire_or_forward(&sock, &nav(Some("crowbar-studio-settings://sound"))).unwrap();
        let AcquireOutcome::Primary(listener) = outcome else {
            panic!("expected stale socket to be replaced and bound as primary");
        };
        let guard = listener.spawn(|_| ControlReply::Ok {
            outcome: NavigateOutcome::Navigated,
        });
        assert!(sock.exists());
        drop(guard);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn racing_starts_elect_exactly_one_primary_and_forward_every_peer() {
        let (dir, sock) = temp_socket("race");
        let workers = 6usize;
        let barrier = Arc::new(Barrier::new(workers));
        let received = Arc::new(Mutex::new(Vec::new()));
        let primaries = Arc::new(AtomicUsize::new(0));
        let forwarded_count = Arc::new(AtomicUsize::new(0));
        let primary_done = Arc::new(Barrier::new(2));

        let mut handles = Vec::new();
        for idx in 0..workers {
            let sock = sock.clone();
            let barrier = Arc::clone(&barrier);
            let received = Arc::clone(&received);
            let primaries = Arc::clone(&primaries);
            let forwarded_count = Arc::clone(&forwarded_count);
            let primary_done = Arc::clone(&primary_done);
            handles.push(thread::spawn(move || {
                let target = format!("crowbar-studio-settings://page-{idx}");
                barrier.wait();
                match acquire_or_forward(&sock, &nav(Some(&target))).unwrap() {
                    AcquireOutcome::Primary(listener) => {
                        primaries.fetch_add(1, Ordering::SeqCst);
                        let rec = Arc::clone(&received);
                        let guard = listener.spawn(move |req| {
                            rec.lock().unwrap().push(req);
                            ControlReply::Ok {
                                outcome: NavigateOutcome::Navigated,
                            }
                        });
                        primary_done.wait();
                        drop(guard);
                    }
                    AcquireOutcome::Forwarded(reply) => {
                        assert_eq!(
                            reply,
                            ControlReply::Ok {
                                outcome: NavigateOutcome::Navigated,
                            }
                        );
                        forwarded_count.fetch_add(1, Ordering::SeqCst);
                    }
                }
            }));
        }

        let start = Instant::now();
        while forwarded_count.load(Ordering::SeqCst) < workers - 1 && start.elapsed() < Duration::from_secs(3) {
            thread::sleep(Duration::from_millis(10));
        }
        primary_done.wait();
        for handle in handles {
            handle.join().unwrap();
        }

        assert_eq!(primaries.load(Ordering::SeqCst), 1);
        assert_eq!(forwarded_count.load(Ordering::SeqCst), workers - 1);
        assert_eq!(received.lock().unwrap().len(), workers - 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_socket_file_at_socket_path_is_refused_without_unlinking() {
        let (dir, sock) = temp_socket("nonsocket");
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(&dir, Permissions::from_mode(0o700)).unwrap();
        fs::write(&sock, "keep me").unwrap();

        let err = acquire_or_forward(&sock, &nav(None)).unwrap_err();
        assert!(matches!(err, SingleInstanceError::InvalidPath(_)), "{err:?}");
        assert_eq!(fs::read_to_string(&sock).unwrap(), "keep me");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn malformed_and_oversized_requests_return_error_reply_without_crashing_server() {
        let (dir, sock) = temp_socket("malformed");
        let AcquireOutcome::Primary(listener) = acquire_or_forward(&sock, &nav(None)).unwrap() else {
            panic!("expected primary");
        };
        let guard = listener.spawn(|_| ControlReply::Ok {
            outcome: NavigateOutcome::BlockedByDraft,
        });

        let mut bad = UnixStream::connect(&sock).unwrap();
        bad.write_all(b"{\"op\":\"unknown\"}\n").unwrap();
        let line = read_bounded_line(&bad, MAX_CONTROL_REPLY_BYTES).unwrap();
        let reply: ControlReply = serde_json::from_str(&line).unwrap();
        assert!(matches!(reply, ControlReply::Error { .. }), "{reply:?}");

        let mut huge = UnixStream::connect(&sock).unwrap();
        let payload = vec![b'a'; MAX_CONTROL_REQUEST_BYTES + 64];
        let _ = huge.write_all(&payload);
        let line = read_bounded_line(&huge, MAX_CONTROL_REPLY_BYTES).unwrap();
        let reply: ControlReply = serde_json::from_str(&line).unwrap();
        assert!(matches!(reply, ControlReply::Error { .. }), "{reply:?}");

        let valid = acquire_or_forward(&sock, &nav(Some("crowbar-studio-settings://sound"))).unwrap();
        assert!(
            matches!(
                valid,
                AcquireOutcome::Forwarded(ControlReply::Ok {
                    outcome: NavigateOutcome::BlockedByDraft,
                })
            ),
            "{valid:?}"
        );

        drop(guard);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn trial_invitation_forwards_over_single_instance_socket() {
        let (dir, sock) = temp_socket("trial");
        let AcquireOutcome::Primary(listener) = acquire_or_forward(&sock, &nav(None)).unwrap() else {
            panic!("expected primary");
        };
        let seen = Arc::new(Mutex::new(None));
        let seen_clone = Arc::clone(&seen);
        let guard = listener.spawn(move |req| {
            *seen_clone.lock().unwrap() = Some(req);
            ControlReply::Ok {
                outcome: NavigateOutcome::Navigated,
            }
        });

        let req = ControlRequest::Navigate {
            target: Some("crowbar-studio-settings://appearance".into()),
            trial_invitation: Some("a".repeat(32)),
        };
        let outcome = acquire_or_forward(&sock, &req).unwrap();
        assert!(
            matches!(
                outcome,
                AcquireOutcome::Forwarded(ControlReply::Ok {
                    outcome: NavigateOutcome::Navigated,
                })
            ),
            "{outcome:?}"
        );
        assert_eq!(seen.lock().unwrap().as_ref(), Some(&req));

        drop(guard);
        let _ = fs::remove_dir_all(&dir);
    }
}
