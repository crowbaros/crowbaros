//! The root helper, `crowbar-root-helper` (ADR 0054).
//!
//! Runs as root under runit, listens on `/run/crowbar-root-helper/socket` in a
//! directory owned by `root:<person_group>` (`0750`), and checks every peer's
//! user ID with `SO_PEERCRED` against the person's account (`PERSON_UID`, 1003)
//! alone. `crowbar-shell` and every other account (including root) are refused
//! before any byte is read.
//!
//! For each accepted caller, the helper reads the peer's Linux control group
//! using `crowbar_ipc::cgroup` (preferring `SO_PEERPIDFD` verification) to
//! attribute the request to a Lever thread or the person's own program.
//!
//! In this first slice (#564), the helper carries out only read-only root
//! queries that change nothing (`snapshots list` and `status`), with no ask,
//! and refuses every system-changing action, explicit command, or batch with a
//! clear reason.

use crate::{snapshots, sys};
use crowbar_ipc::cgroup::{
    CgroupCaller, DEFAULT_LEVER_CGROUP_DIR, DEFAULT_LEVER_CGROUP_PATH, THREADS_DIR_NAME, caller_for_peer_under,
    cgroup_path_from_dir, is_valid_thread_cgroup_name,
};
use crowbar_ipc::frames::{self, FrameError, FramedStream};
use crowbar_ipc::peer::{PeerCred, peer_cred};
use crowbar_ipc::root_helper::{
    CallerIdentity, DEFAULT_SOCKET_PATH, MAX_REQUEST_FRAME, PROTOCOL_VERSION, RootAct, RootErrorCode, RootReply,
    RootRequest,
};
use serde_json::Value;
use std::io;
#[cfg(test)]
use std::os::unix::net::UnixListener;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONCURRENT_CONNECTIONS: usize = 16;

/// Parsed CLI configuration for `crowbar-root-helper`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub socket: PathBuf,
    pub person_uid: u32,
    pub cgroup_dir: PathBuf,
    pub lever_subtree: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            socket: PathBuf::from(DEFAULT_SOCKET_PATH),
            person_uid: crate::PERSON_UID,
            cgroup_dir: PathBuf::from(DEFAULT_LEVER_CGROUP_DIR),
            lever_subtree: DEFAULT_LEVER_CGROUP_PATH.to_string(),
        }
    }
}

/// Parses optional `--socket`, `--person-uid`, and `--cgroup-dir` flags.
pub fn parse_args(args: &[String]) -> Result<Config, String> {
    let mut cfg = Config::default();
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let next = |i: &mut usize| -> Result<&str, String> {
            *i += 1;
            args.get(*i)
                .map(String::as_str)
                .ok_or_else(|| format!("missing value for {flag}"))
        };
        match flag {
            "--socket" => {
                let val = next(&mut i)?;
                if val.is_empty() {
                    return Err("--socket path must not be empty".into());
                }
                cfg.socket = PathBuf::from(val);
            }
            "--person-uid" => {
                let val = next(&mut i)?;
                cfg.person_uid = val
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --person-uid '{val}'"))?;
            }
            "--cgroup-dir" => {
                let val = next(&mut i)?;
                let dir = PathBuf::from(val);
                let Some(subtree) = cgroup_path_from_dir(&dir) else {
                    return Err(format!(
                        "--cgroup-dir '{val}' must be a canonical directory under /sys/fs/cgroup"
                    ));
                };
                cfg.cgroup_dir = dir;
                cfg.lever_subtree = subtree;
            }
            other => {
                return Err(format!(
                    "unknown argument '{other}'; usage: crowbar-root-helper [--socket PATH] [--person-uid UID] [--cgroup-dir PATH]"
                ));
            }
        }
        i += 1;
    }
    Ok(cfg)
}

/// One structured audit record written for every connection or request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditEvent {
    pub uid: u32,
    pub pid: u32,
    pub caller: Option<CallerIdentity>,
    pub op: String,
    pub outcome: String,
}

/// System operations the root helper delegates so tests can stand in cleanly.
pub trait Backend: Send + Sync {
    /// Classifies the peer process's control group under Lever's subtree.
    fn peer_cgroup(&self, socket: &UnixStream, pid: u32) -> io::Result<CgroupCaller>;
    /// Whether `<cgroup-dir>/threads` exists on disk (thread cgroups active).
    fn threads_dir_exists(&self) -> bool;
    /// Lists read-only system snapshots as JSON.
    fn list_snapshots(&self) -> Result<Value, (RootErrorCode, String)>;
    /// Records an audit event.
    fn record(&self, event: AuditEvent);
}

struct SystemBackend {
    cgroup_dir: PathBuf,
    lever_subtree: String,
}

impl Backend for SystemBackend {
    fn peer_cgroup(&self, socket: &UnixStream, pid: u32) -> io::Result<CgroupCaller> {
        caller_for_peer_under(socket, pid, &self.lever_subtree)
    }

    fn threads_dir_exists(&self) -> bool {
        self.cgroup_dir.join(THREADS_DIR_NAME).is_dir()
    }

    fn list_snapshots(&self) -> Result<Value, (RootErrorCode, String)> {
        snapshots::list_inventory()
    }

    fn record(&self, event: AuditEvent) {
        let caller = event
            .caller
            .as_ref()
            .map(CallerIdentity::audit_label)
            .unwrap_or_else(|| "none".to_string());
        println!(
            "ROOT_HELPER caller={} uid={} pid={} op={} outcome={}",
            caller, event.uid, event.pid, event.op, event.outcome
        );
    }
}

/// Sanitizes an untrusted identifier into a safe single-line log token.
fn sanitize_token(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(64));
    for ch in raw.chars().take(64) {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | ':') {
            out.push(ch);
        } else {
            out.push('?');
        }
    }
    if out.is_empty() { "empty".to_string() } else { out }
}

/// Attributes a request to a Lever thread or the person's own program per
/// ADR 0050, ADR 0054, and `libs/crowbar-actions/README.md` §4:
///
/// 1. **Control group first:** a peer in `<cgroup-dir>/threads/<thread_id>` is
///    always attributed to that `<thread_id>`, even if `tagged_thread_id` is
///    absent or differs.
/// 2. **Fallback tag:** a non-empty `tagged_thread_id` is honored only when the
///    peer is in Lever's own `<cgroup-dir>/lever` leaf or when
///    `<cgroup-dir>/threads` does not exist (thread cgroups unavailable).
/// 3. **Person's own program:** any caller outside Lever's control groups while
///    `<cgroup-dir>/threads` exists, or with no thread cgroup and no tag, is
///    attributed to the person.
pub fn attribute_caller(
    cgroup: &CgroupCaller,
    threads_dir_exists: bool,
    tagged_thread_id: Option<&str>,
) -> Result<CallerIdentity, String> {
    let parse_tag = || -> Result<Option<&str>, String> {
        match tagged_thread_id {
            None | Some("") => Ok(None),
            Some(tid) if is_valid_thread_cgroup_name(tid) => Ok(Some(tid)),
            Some(_) => Err("Invalid thread_id in root helper request.".into()),
        }
    };

    match cgroup {
        // Control group always wins over any tag (even an invalid or disagreeing one).
        CgroupCaller::Thread(tid) => Ok(CallerIdentity::Thread { thread_id: tid.clone() }),
        CgroupCaller::Lever => Ok(match parse_tag()? {
            Some(tid) => CallerIdentity::Thread {
                thread_id: tid.to_string(),
            },
            None => CallerIdentity::Person,
        }),
        CgroupCaller::Other => {
            if !threads_dir_exists && let Some(tid) = parse_tag()? {
                return Ok(CallerIdentity::Thread {
                    thread_id: tid.to_string(),
                });
            }
            Ok(CallerIdentity::Person)
        }
    }
}

/// Handles one parsed, authenticated, and attributed request.
///
/// Returns `(reply, audit_op, audit_outcome)`.
pub fn handle_request(
    request: RootRequest,
    caller: CallerIdentity,
    backend: &dyn Backend,
) -> (RootReply, String, String) {
    match request {
        RootRequest::Status { .. } => (
            RootReply::Status {
                version: PROTOCOL_VERSION,
                caller,
            },
            "status".to_string(),
            "ok".to_string(),
        ),
        RootRequest::Act { act, .. } => match act {
            RootAct::Action { thing, act, args } if thing == "snapshots" && act == "list" => {
                let valid_args = match &args {
                    Value::Null => true,
                    Value::Object(map) => map.is_empty(),
                    _ => false,
                };
                if !valid_args {
                    return (
                        RootReply::Error {
                            code: RootErrorCode::InvalidInput,
                            message: "Action 'snapshots list' takes no arguments.".into(),
                        },
                        "act:snapshots.list".to_string(),
                        "error:invalid-input".to_string(),
                    );
                }
                match backend.list_snapshots() {
                    Ok(result) => (RootReply::Ok { result }, "act:snapshots.list".to_string(), "ok".to_string()),
                    Err((code, message)) => (
                        RootReply::Error { code, message },
                        "act:snapshots.list".to_string(),
                        format!("error:{}", code.as_str()),
                    ),
                }
            }
            RootAct::Action { thing, act, .. } => {
                let label = format!("act:{}.{}", sanitize_token(&thing), sanitize_token(&act));
                (
                    RootReply::Error {
                        code: RootErrorCode::PermissionDenied,
                        message: format!(
                            "The root helper does not carry out system-changing or unsupported action '{thing} {act}' yet; only read-only root queries are allowed."
                        ),
                    },
                    label,
                    "refused:mutating_or_unsupported".to_string(),
                )
            }
            RootAct::Command { .. } => (
                RootReply::Error {
                    code: RootErrorCode::PermissionDenied,
                    message: "The root helper does not carry out explicit root commands yet; only read-only root queries are allowed."
                        .into(),
                },
                "act:command".to_string(),
                "refused:command_not_allowed".to_string(),
            ),
        },
        RootRequest::Batch { acts, .. } => (
            RootReply::Error {
                code: RootErrorCode::PermissionDenied,
                message: "The root helper does not carry out batched or system-changing acts yet; only read-only root queries are allowed."
                    .into(),
            },
            format!("batch:{}", acts.len()),
            "refused:batch_not_allowed".to_string(),
        ),
    }
}

/// Serves one already-accepted connection using caller-supplied `PeerCred`
/// (allowing unit tests to verify UID refusal for arbitrary UIDs such as
/// `crowbar-shell` or another account without needing root).
pub fn serve_connection(stream: UnixStream, cred: PeerCred, expected_uid: u32, backend: &dyn Backend) {
    if cred.uid != expected_uid {
        backend.record(AuditEvent {
            uid: cred.uid,
            pid: cred.pid,
            caller: None,
            op: "connect".to_string(),
            outcome: "refused:wrong_uid".to_string(),
        });
        // Close immediately without reading or writing any bytes.
        return;
    }

    let cgroup = match backend.peer_cgroup(&stream, cred.pid) {
        Ok(cgroup) => cgroup,
        Err(_) => {
            backend.record(AuditEvent {
                uid: cred.uid,
                pid: cred.pid,
                caller: None,
                op: "connect".to_string(),
                outcome: "refused:cgroup_unreadable".to_string(),
            });
            return;
        }
    };

    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);

    // Expect exact version-1 handshake before echoing version 1.
    let hello = match framed.read_frame_bytes_before(deadline) {
        Ok(bytes) => bytes,
        Err(err) => {
            backend.record(AuditEvent {
                uid: cred.uid,
                pid: cred.pid,
                caller: None,
                op: "handshake".to_string(),
                outcome: format!("refused:{}", frame_err_label(&err)),
            });
            return;
        }
    };
    if !frames::states_version(&hello, PROTOCOL_VERSION) {
        backend.record(AuditEvent {
            uid: cred.uid,
            pid: cred.pid,
            caller: None,
            op: "handshake".to_string(),
            outcome: "refused:version_mismatch".to_string(),
        });
        return;
    }
    if framed
        .write_frame_before(&serde_json::json!({ "version": PROTOCOL_VERSION }), deadline)
        .is_err()
    {
        return;
    }

    let raw_request = match framed.read_frame_bytes_before(deadline) {
        Ok(bytes) => bytes,
        Err(err) => {
            backend.record(AuditEvent {
                uid: cred.uid,
                pid: cred.pid,
                caller: None,
                op: "read".to_string(),
                outcome: format!("error:{}", frame_err_label(&err)),
            });
            return;
        }
    };

    let request: RootRequest = match serde_json::from_slice(&raw_request) {
        Ok(req) => req,
        Err(err) => {
            let reply = RootReply::Error {
                code: RootErrorCode::InvalidInput,
                message: format!("Invalid root helper request: {err}"),
            };
            backend.record(AuditEvent {
                uid: cred.uid,
                pid: cred.pid,
                caller: None,
                op: "parse".to_string(),
                outcome: "error:invalid-input".to_string(),
            });
            let _ = framed.write_frame_before(&reply, Instant::now() + REPLY_TIMEOUT);
            return;
        }
    };

    let caller = match attribute_caller(&cgroup, backend.threads_dir_exists(), request.thread_id()) {
        Ok(caller) => caller,
        Err(message) => {
            let reply = RootReply::Error {
                code: RootErrorCode::InvalidInput,
                message,
            };
            backend.record(AuditEvent {
                uid: cred.uid,
                pid: cred.pid,
                caller: None,
                op: "attribute".to_string(),
                outcome: "error:invalid_thread_id".to_string(),
            });
            let _ = framed.write_frame_before(&reply, Instant::now() + REPLY_TIMEOUT);
            return;
        }
    };

    let (reply, op, outcome) = handle_request(request, caller.clone(), backend);
    backend.record(AuditEvent {
        uid: cred.uid,
        pid: cred.pid,
        caller: Some(caller),
        op,
        outcome,
    });
    let _ = framed.write_frame_before(&reply, Instant::now() + REPLY_TIMEOUT);
}

fn frame_err_label(err: &FrameError) -> &'static str {
    match err {
        FrameError::TooLong { .. } => "frame_too_long",
        FrameError::TimedOut => "timed_out",
        FrameError::Closed => "closed",
        FrameError::VersionMismatch { .. } => "version_mismatch",
        FrameError::Json(_) => "invalid_json",
        FrameError::Io(_) => "io_error",
    }
}

/// Accepts and serves one connection synchronously using real `SO_PEERCRED`.
#[cfg(test)]
pub fn serve_one(listener: &UnixListener, expected_uid: u32, backend: &dyn Backend) {
    let Ok((stream, _)) = listener.accept() else {
        return;
    };
    let cred = match peer_cred(&stream) {
        Ok(cred) => cred,
        Err(_) => {
            backend.record(AuditEvent {
                uid: u32::MAX,
                pid: 0,
                caller: None,
                op: "connect".to_string(),
                outcome: "refused:peercred_failed".to_string(),
            });
            return;
        }
    };
    serve_connection(stream, cred, expected_uid, backend);
}

struct ActiveSlot(Arc<AtomicUsize>);

impl Drop for ActiveSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn try_acquire_slot(active: &Arc<AtomicUsize>) -> Option<ActiveSlot> {
    let mut cur = active.load(Ordering::Acquire);
    loop {
        if cur >= MAX_CONCURRENT_CONNECTIONS {
            return None;
        }
        match active.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return Some(ActiveSlot(Arc::clone(active))),
            Err(next) => cur = next,
        }
    }
}

/// `crowbar-root-helper [--socket PATH] [--person-uid UID] [--cgroup-dir PATH]`.
pub fn main(args: &[String]) -> Result<(), String> {
    let cfg = parse_args(args)?;
    let person = sys::require(
        sys::account_by_uid(cfg.person_uid),
        &format!("for person UID {}", cfg.person_uid),
    )?;
    let listener = sys::listen_as(&cfg.socket, sys::uid(), person.gid).map_err(|e| e.to_string())?;
    let backend: Arc<dyn Backend> = Arc::new(SystemBackend {
        cgroup_dir: cfg.cgroup_dir,
        lever_subtree: cfg.lever_subtree,
    });
    let active = Arc::new(AtomicUsize::new(0));
    println!(
        "ROOT_HELPER listening socket={} person_uid={}",
        cfg.socket.display(),
        cfg.person_uid
    );
    loop {
        let Ok((stream, _)) = listener.accept() else {
            // Brief pause avoids spinning a core on persistent errors such as EMFILE.
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        let cred = match peer_cred(&stream) {
            Ok(cred) => cred,
            Err(_) => {
                backend.record(AuditEvent {
                    uid: u32::MAX,
                    pid: 0,
                    caller: None,
                    op: "connect".to_string(),
                    outcome: "refused:peercred_failed".to_string(),
                });
                continue;
            }
        };
        // Reject wrong UIDs immediately on the accept loop without spawning a thread.
        if cred.uid != cfg.person_uid {
            backend.record(AuditEvent {
                uid: cred.uid,
                pid: cred.pid,
                caller: None,
                op: "connect".to_string(),
                outcome: "refused:wrong_uid".to_string(),
            });
            continue;
        }
        let Some(slot) = try_acquire_slot(&active) else {
            backend.record(AuditEvent {
                uid: cred.uid,
                pid: cred.pid,
                caller: None,
                op: "connect".to_string(),
                outcome: "refused:busy".to_string(),
            });
            continue;
        };
        let conn_backend = Arc::clone(&backend);
        let person_uid = cfg.person_uid;
        if std::thread::Builder::new()
            .name("root-helper-conn".into())
            .spawn(move || {
                let _slot = slot;
                serve_connection(stream, cred, person_uid, conn_backend.as_ref());
            })
            .is_err()
        {
            backend.record(AuditEvent {
                uid: cred.uid,
                pid: cred.pid,
                caller: None,
                op: "connect".to_string(),
                outcome: "error:spawn_failed".to_string(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_ipc::cgroup::caller_from_proc_cgroup;
    use crowbar_ipc::root_helper::MAX_REPLY_FRAME;
    use serde_json::json;
    use std::sync::Mutex;

    const SHELL_UID: u32 = 1001;
    const PERSON_UID: u32 = crate::PERSON_UID;
    const OTHER_UID: u32 = 1002;

    struct FakeBackend {
        cgroup_proc_text: String,
        threads_dir_exists: bool,
        snapshots_reply: Result<Value, (RootErrorCode, String)>,
        events: Mutex<Vec<AuditEvent>>,
        snapshots_calls: AtomicUsize,
    }

    impl FakeBackend {
        fn new(cgroup_proc_text: &str) -> Self {
            Self {
                cgroup_proc_text: cgroup_proc_text.to_string(),
                threads_dir_exists: true,
                snapshots_reply: Ok(json!({
                    "snapshots": [
                        {
                            "label": "before-upgrade",
                            "created": "2026-12-04 10:00:00 +0000",
                            "exclusive_bytes": 4096
                        }
                    ],
                    "pending": null
                })),
                events: Mutex::new(Vec::new()),
                snapshots_calls: AtomicUsize::new(0),
            }
        }

        fn events(&self) -> Vec<AuditEvent> {
            self.events.lock().unwrap().clone()
        }
    }

    impl Backend for FakeBackend {
        fn peer_cgroup(&self, _socket: &UnixStream, _pid: u32) -> io::Result<CgroupCaller> {
            // Exercise #555's real `/proc/<pid>/cgroup` parser on the simulated cgroup text.
            Ok(caller_from_proc_cgroup(&self.cgroup_proc_text))
        }

        fn threads_dir_exists(&self) -> bool {
            self.threads_dir_exists
        }

        fn list_snapshots(&self) -> Result<Value, (RootErrorCode, String)> {
            self.snapshots_calls.fetch_add(1, Ordering::Relaxed);
            self.snapshots_reply.clone()
        }

        fn record(&self, event: AuditEvent) {
            self.events.lock().unwrap().push(event);
        }
    }

    fn exchange_pair(
        cred: PeerCred,
        expected_uid: u32,
        backend: &FakeBackend,
        req: RootRequest,
    ) -> Result<RootReply, FrameError> {
        let (client_stream, server_stream) = UnixStream::pair().unwrap();
        let client_handle = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut client = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
            client.handshake_before(PROTOCOL_VERSION, deadline)?;
            client.write_frame_before(&req, deadline)?;
            client.read_frame_before::<RootReply>(deadline)
        });
        serve_connection(server_stream, cred, expected_uid, backend);
        client_handle.join().unwrap()
    }

    struct TempSocket(PathBuf);

    impl TempSocket {
        fn new(label: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(0);
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let path = PathBuf::from("/tmp").join(format!("cb-rh-{}-{label}-{id}.sock", std::process::id()));
            let _ = std::fs::remove_file(&path);
            Self(path)
        }
    }

    impl Drop for TempSocket {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn refuses_crowbar_shell_root_and_other_accounts() {
        let backend = FakeBackend::new("0::/user.slice/user-1003.slice/session-1.scope\n");
        let list_req = RootRequest::Act {
            act: RootAct::Action {
                thing: "snapshots".into(),
                act: "list".into(),
                args: json!({}),
            },
            thread_id: None,
        };

        // crowbar-shell (UID 1001), root (UID 0), and another account (UID 1002, 2000)
        // are all refused immediately before completing the handshake.
        for wrong_uid in [SHELL_UID, 0, OTHER_UID, 2000] {
            let cred = PeerCred {
                pid: 4242,
                uid: wrong_uid,
                gid: wrong_uid,
            };
            let err = exchange_pair(cred, PERSON_UID, &backend, list_req.clone()).unwrap_err();
            assert!(
                matches!(err, FrameError::Closed | FrameError::Io(_)),
                "expected immediate refusal for uid {wrong_uid}, got {err:?}"
            );
        }
        assert_eq!(backend.snapshots_calls.load(Ordering::Relaxed), 0);
        let events = backend.events();
        assert_eq!(events.len(), 4);
        assert!(
            events
                .iter()
                .all(|e| e.outcome == "refused:wrong_uid" && e.caller.is_none())
        );

        // Over a real Unix socket with real SO_PEERCRED, a mismatched expected_uid
        // (simulating crowbar-shell or another account connecting to the person's socket)
        // is refused without touching the backend.
        let sock = TempSocket::new("refuse");
        let listener = UnixListener::bind(&sock.0).unwrap();
        let req_clone = list_req.clone();
        let path_clone = sock.0.clone();
        let client = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut framed = FramedStream::connect_before(&path_clone, MAX_REPLY_FRAME, deadline)?;
            framed.handshake_before(PROTOCOL_VERSION, deadline)?;
            framed.write_frame_before(&req_clone, deadline)?;
            framed.read_frame_before::<RootReply>(deadline)
        });
        serve_one(&listener, sys::uid() + 1, &backend);
        let err = client.join().unwrap().unwrap_err();
        assert!(matches!(err, FrameError::Closed | FrameError::Io(_)), "{err:?}");
        assert_eq!(backend.snapshots_calls.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn attributes_thread_cgroup_to_thread_and_non_thread_to_person() {
        let person_cred = PeerCred {
            pid: 1234,
            uid: PERSON_UID,
            gid: PERSON_UID,
        };

        // 1. Process inside a thread's control group -> attributed to that thread,
        //    even with no tag or a disagreeing tag (control group always wins).
        let thread_backend = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab/worker\n");
        let reply = exchange_pair(
            person_cred,
            PERSON_UID,
            &thread_backend,
            RootRequest::Status { thread_id: None },
        )
        .unwrap();
        assert_eq!(
            reply,
            RootReply::Status {
                version: PROTOCOL_VERSION,
                caller: CallerIdentity::Thread {
                    thread_id: "t-0123456789ab".into()
                },
            }
        );
        let reply_conflict_tag = exchange_pair(
            person_cred,
            PERSON_UID,
            &thread_backend,
            RootRequest::Status {
                thread_id: Some("t-ffffffffffff".into()),
            },
        )
        .unwrap();
        assert_eq!(
            reply_conflict_tag,
            RootReply::Status {
                version: PROTOCOL_VERSION,
                caller: CallerIdentity::Thread {
                    thread_id: "t-0123456789ab".into()
                },
            }
        );
        let recorded = thread_backend.events();
        assert_eq!(
            recorded[0].caller,
            Some(CallerIdentity::Thread {
                thread_id: "t-0123456789ab".into()
            })
        );
        assert_eq!(
            recorded[1].caller,
            Some(CallerIdentity::Thread {
                thread_id: "t-0123456789ab".into()
            })
        );

        // 2. Process outside Lever's control groups while threads/ exists -> always Person,
        //    even if a thread_id tag was supplied.
        let person_backend = FakeBackend::new("0::/user.slice/user-1003.slice/session-1.scope\n");
        let reply_person = exchange_pair(
            person_cred,
            PERSON_UID,
            &person_backend,
            RootRequest::Status {
                thread_id: Some("t-spoofed12345".into()),
            },
        )
        .unwrap();
        assert_eq!(
            reply_person,
            RootReply::Status {
                version: PROTOCOL_VERSION,
                caller: CallerIdentity::Person,
            }
        );
        assert_eq!(person_backend.events()[0].caller, Some(CallerIdentity::Person));

        // 3. Lever's own leaf honors a valid thread_id tag, and defaults to Person when untagged.
        let lever_backend = FakeBackend::new("0::/crowbar-lever/lever\n");
        let reply_lever_tagged = exchange_pair(
            person_cred,
            PERSON_UID,
            &lever_backend,
            RootRequest::Status {
                thread_id: Some("t-abcdef012345".into()),
            },
        )
        .unwrap();
        assert_eq!(
            reply_lever_tagged,
            RootReply::Status {
                version: PROTOCOL_VERSION,
                caller: CallerIdentity::Thread {
                    thread_id: "t-abcdef012345".into()
                },
            }
        );
        let reply_lever_untagged = exchange_pair(
            person_cred,
            PERSON_UID,
            &lever_backend,
            RootRequest::Status {
                thread_id: Some(String::new()),
            },
        )
        .unwrap();
        assert_eq!(
            reply_lever_untagged,
            RootReply::Status {
                version: PROTOCOL_VERSION,
                caller: CallerIdentity::Person,
            }
        );

        // 4. When thread control groups are unavailable (threads/ absent), a valid tag is honored.
        let mut fallback_backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        fallback_backend.threads_dir_exists = false;
        let reply_fallback = exchange_pair(
            person_cred,
            PERSON_UID,
            &fallback_backend,
            RootRequest::Status {
                thread_id: Some("t-fallback1234".into()),
            },
        )
        .unwrap();
        assert_eq!(
            reply_fallback,
            RootReply::Status {
                version: PROTOCOL_VERSION,
                caller: CallerIdentity::Thread {
                    thread_id: "t-fallback1234".into()
                },
            }
        );

        // 5. Invalid thread_id tags are rejected when consulted (Lever leaf or fallback),
        //    while ignored when cgroup attribution already decides (thread cgroup or person outside Lever).
        let bad_tag = exchange_pair(
            person_cred,
            PERSON_UID,
            &lever_backend,
            RootRequest::Status {
                thread_id: Some("../escape".into()),
            },
        )
        .unwrap();
        assert!(matches!(
            bad_tag,
            RootReply::Error {
                code: RootErrorCode::InvalidInput,
                ..
            }
        ));
        let bad_tag_in_thread = exchange_pair(
            person_cred,
            PERSON_UID,
            &thread_backend,
            RootRequest::Status {
                thread_id: Some("../escape".into()),
            },
        )
        .unwrap();
        assert_eq!(
            bad_tag_in_thread,
            RootReply::Status {
                version: PROTOCOL_VERSION,
                caller: CallerIdentity::Thread {
                    thread_id: "t-0123456789ab".into()
                },
            }
        );
        let bad_tag_as_person = exchange_pair(
            person_cred,
            PERSON_UID,
            &person_backend,
            RootRequest::Status {
                thread_id: Some("../escape".into()),
            },
        )
        .unwrap();
        assert_eq!(
            bad_tag_as_person,
            RootReply::Status {
                version: PROTOCOL_VERSION,
                caller: CallerIdentity::Person,
            }
        );
    }

    #[test]
    fn lists_snapshots_over_real_socket_and_records_caller() {
        let sock = TempSocket::new("list");
        let listener = UnixListener::bind(&sock.0).unwrap();
        let backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        let path_clone = sock.0.clone();

        let client = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut framed = FramedStream::connect_before(&path_clone, MAX_REPLY_FRAME, deadline).unwrap();
            framed.handshake_before(PROTOCOL_VERSION, deadline).unwrap();
            framed
                .write_frame_before(
                    &RootRequest::Act {
                        act: RootAct::Action {
                            thing: "snapshots".into(),
                            act: "list".into(),
                            args: json!({}),
                        },
                        thread_id: None,
                    },
                    deadline,
                )
                .unwrap();
            framed.read_frame_before::<RootReply>(deadline).unwrap()
        });

        serve_one(&listener, sys::uid(), &backend);
        let reply = client.join().unwrap();
        assert_eq!(
            reply,
            RootReply::Ok {
                result: json!({
                    "snapshots": [{
                        "label": "before-upgrade",
                        "created": "2026-12-04 10:00:00 +0000",
                        "exclusive_bytes": 4096
                    }],
                    "pending": null
                })
            }
        );
        assert_eq!(backend.snapshots_calls.load(Ordering::Relaxed), 1);
        let events = backend.events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].caller, Some(CallerIdentity::Person));
        assert_eq!(events[0].op, "act:snapshots.list");
        assert_eq!(events[0].outcome, "ok");
    }

    #[test]
    fn refuses_system_changing_actions_explicit_commands_and_batches_with_reasons() {
        let person_cred = PeerCred {
            pid: 5555,
            uid: PERSON_UID,
            gid: PERSON_UID,
        };
        let backend = FakeBackend::new("0::/crowbar-lever/threads/t-112233445566\n");

        let refused_requests = [
            RootRequest::Act {
                act: RootAct::Action {
                    thing: "snapshots".into(),
                    act: "create".into(),
                    args: json!({"label": "before"}),
                },
                thread_id: None,
            },
            RootRequest::Act {
                act: RootAct::Action {
                    thing: "snapshots".into(),
                    act: "rollback".into(),
                    args: json!({"label": "before"}),
                },
                thread_id: None,
            },
            RootRequest::Act {
                act: RootAct::Action {
                    thing: "software".into(),
                    act: "install".into(),
                    args: json!({"packages": ["ripgrep"]}),
                },
                thread_id: None,
            },
            RootRequest::Act {
                act: RootAct::Action {
                    thing: "power".into(),
                    act: "reboot".into(),
                    args: json!({}),
                },
                thread_id: None,
            },
            RootRequest::Act {
                act: RootAct::Command {
                    argv: vec!["/usr/bin/xbps-install".into(), "-Su".into()],
                    cwd: "/".into(),
                },
                thread_id: None,
            },
            RootRequest::Batch {
                acts: vec![
                    RootAct::Action {
                        thing: "snapshots".into(),
                        act: "list".into(),
                        args: json!({}),
                    },
                    RootAct::Command {
                        argv: vec!["/usr/bin/true".into()],
                        cwd: "/".into(),
                    },
                ],
                thread_id: None,
            },
        ];

        for req in refused_requests {
            let reply = exchange_pair(person_cred, PERSON_UID, &backend, req).unwrap();
            match reply {
                RootReply::Error { code, message } => {
                    assert_eq!(code, RootErrorCode::PermissionDenied);
                    assert!(
                        message.contains("only read-only root queries are allowed"),
                        "expected clear refusal reason, got: {message}"
                    );
                }
                other => panic!("expected PermissionDenied refusal, got {other:?}"),
            }
        }
        assert_eq!(backend.snapshots_calls.load(Ordering::Relaxed), 0);
        let events = backend.events();
        assert_eq!(events.len(), 6);
        assert!(events.iter().all(|e| {
            e.caller
                == Some(CallerIdentity::Thread {
                    thread_id: "t-112233445566".into(),
                })
                && e.outcome.starts_with("refused:")
        }));
    }

    #[test]
    fn rejects_extra_args_bad_json_and_wrong_protocol_version() {
        let person_cred = PeerCred {
            pid: 7777,
            uid: PERSON_UID,
            gid: PERSON_UID,
        };
        let backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");

        let extra_args = exchange_pair(
            person_cred,
            PERSON_UID,
            &backend,
            RootRequest::Act {
                act: RootAct::Action {
                    thing: "snapshots".into(),
                    act: "list".into(),
                    args: json!({"extra": true}),
                },
                thread_id: None,
            },
        )
        .unwrap();
        assert!(matches!(
            extra_args,
            RootReply::Error {
                code: RootErrorCode::InvalidInput,
                ..
            }
        ));

        // Wrong protocol version closes without answering.
        let (client_stream, server_stream) = UnixStream::pair().unwrap();
        let client = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(2);
            let mut framed = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
            framed.handshake_before(99, deadline)
        });
        serve_connection(server_stream, person_cred, PERSON_UID, &backend);
        assert!(client.join().unwrap().is_err());

        // Malformed request JSON returns InvalidInput error.
        let (client_stream, server_stream) = UnixStream::pair().unwrap();
        let client = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(2);
            let mut framed = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
            framed.handshake_before(PROTOCOL_VERSION, deadline).unwrap();
            framed
                .write_frame_before(&json!({"op": "unknown_op"}), deadline)
                .unwrap();
            framed.read_frame_before::<RootReply>(deadline).unwrap()
        });
        serve_connection(server_stream, person_cred, PERSON_UID, &backend);
        assert!(matches!(
            client.join().unwrap(),
            RootReply::Error {
                code: RootErrorCode::InvalidInput,
                ..
            }
        ));
    }

    #[test]
    fn cli_args_parse_defaults_and_overrides() {
        let def = parse_args(&[]).unwrap();
        assert_eq!(def.socket, PathBuf::from(DEFAULT_SOCKET_PATH));
        assert_eq!(def.person_uid, crate::PERSON_UID);
        assert_eq!(def.cgroup_dir, PathBuf::from(DEFAULT_LEVER_CGROUP_DIR));
        assert_eq!(def.lever_subtree, DEFAULT_LEVER_CGROUP_PATH);

        let args: Vec<String> = [
            "--socket",
            "/tmp/test-root.sock",
            "--person-uid",
            "1050",
            "--cgroup-dir",
            "/sys/fs/cgroup/test-lever",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let custom = parse_args(&args).unwrap();
        assert_eq!(custom.socket, PathBuf::from("/tmp/test-root.sock"));
        assert_eq!(custom.person_uid, 1050);
        assert_eq!(custom.cgroup_dir, PathBuf::from("/sys/fs/cgroup/test-lever"));
        assert_eq!(custom.lever_subtree, "/test-lever");

        assert!(parse_args(&["--bogus".into()]).is_err());
        assert!(parse_args(&["--cgroup-dir".into(), "/tmp/not-cgroup".into()]).is_err());
    }
}
