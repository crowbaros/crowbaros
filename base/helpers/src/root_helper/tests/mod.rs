mod auth;
mod clean_up;
mod commands;
mod cores;
mod files;
mod fulcrum_batch;
mod fulcrum_contract;
mod password;
mod requests;
mod restore;
mod results;
mod services;
mod system_files;
mod time_zone;
mod update;
mod words;
mod yolo;

use super::acts::{ResolvedAct, ServiceAct, SnapshotAct};
use super::clean_up::Leftovers;
use super::files::Files;
use super::fulcrum::{AskOutcome, ask_fulcrum_on_socket};
use super::installed::Installed;
use super::system_files::SystemFiles;
use super::{AuditEvent, Backend};
use crate::snapshots::Pruned;
use crowbar_ipc::cgroup::{CgroupCaller, DEFAULT_LEVER_CGROUP_PATH, caller_from_proc_cgroup_under};
use crowbar_ipc::frames::{self, FrameError, FramedStream};
use crowbar_ipc::peer::PeerCred;
use crowbar_ipc::root_helper::{
    AskAct, CallerIdentity, CleanedUp, FULCRUM_ASK_VERSION, FulcrumAskDecision, FulcrumAskReply, FulcrumAskRequest,
    MAX_REPLY_FRAME, MAX_REQUEST_FRAME, OutputStream, PROTOCOL_VERSION, RestartReason, RootAct, RootErrorCode,
    RootReply, RootRequest, Snapshot, SnapshotInventory,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

pub(super) const SHELL_UID: u32 = 1001;
pub(super) const PERSON_UID: u32 = crate::PERSON_UID;
pub(super) const OTHER_UID: u32 = 1002;
pub(super) const PERSON_HOME: &str = "/home/crowbar";
/// The person's password in these tests alone.
pub(super) const TEST_PASSWORD: &[u8] = b"test-only-pw";

pub(super) const NOW: u64 = 1_798_211_100;

pub(super) struct FakeBackend {
    pub(super) cgroup_proc_text: String,
    pub(super) threads_dir_exists: bool,
    pub(super) snapshots_reply: Result<SnapshotInventory, (RootErrorCode, String)>,
    pub(super) events: Mutex<Vec<AuditEvent>>,
    pub(super) snapshots_calls: AtomicUsize,
    pub(super) fulcrum_socket: Option<PathBuf>,
    pub(super) ask_outcome: AskOutcome,
    /// Whether the answer to an ask comes only once its caller has gone.
    pub(super) answers_once_gone: bool,
    pub(super) needs_index: bool,
    pub(super) xbps_on_hold: bool,
    pub(super) installed: Installed,
    pub(super) installed_reads: AtomicUsize,
    pub(super) executed: Mutex<Vec<ResolvedAct>>,
    pub(super) fail_on_act: Option<usize>,
    /// How long each act takes to run.
    pub(super) act_takes: Duration,
    pub(super) holds: Option<Mutex<Receiver<()>>>,
    /// Who each ask to Fulcrum was marked as, in order.
    pub(super) asked_as: Mutex<Vec<CallerIdentity>>,
    /// Each act's exact text as Fulcrum was asked it.
    pub(super) asked_acts: Mutex<Vec<AskAct>>,
    pub(super) thread_acts: AtomicUsize,
    /// The services enabled in the stand-in's `/var/service`.
    pub(super) services: Vec<&'static str>,
    pub(super) services_off: Vec<&'static str>,
    /// Whether the caller came from a login: off the desktop.
    pub(super) logged_in: bool,
    /// The person's password hash, as `/etc/shadow` would hold it.
    pub(super) stored_hash: Vec<u8>,
    /// How many wrong passwords were paused after.
    pub(super) password_pauses: AtomicUsize,
    /// Whether YOLO mode's record says it is on.
    pub(super) yolo_on: bool,
    /// The cores in the stand-in's cores directory, with their sizes.
    pub(super) cores: Vec<(&'static str, u64)>,
    pub(super) restore_waits: AtomicBool,
    pub(super) restore_comes_at_the_ask: bool,
    pub(super) restore_comes_with_act: Option<usize>,
    pub(super) update_snapshots: Result<Vec<String>, (RootErrorCode, String)>,
    pub(super) snapshot_fails: Option<(RootErrorCode, String)>,
    pub(super) made_for_updates: Mutex<Vec<(String, Vec<String>)>>,
    pub(super) restart: Vec<RestartReason>,
    pub(super) system: Option<clean_up::StandIn>,
    /// A stand-in for `/etc` and the records of what was changed there.
    pub(super) files: Files,
    pub(super) system_files: SystemFiles,
}

impl FakeBackend {
    pub(super) fn new(cgroup_proc_text: &str) -> Self {
        Self {
            cgroup_proc_text: cgroup_proc_text.to_string(),
            threads_dir_exists: true,
            snapshots_reply: Ok(SnapshotInventory {
                snapshots: vec![Snapshot {
                    label: "before-upgrade".into(),
                    created: "2026-12-04 10:00:00 +0000".into(),
                    exclusive_bytes: Some(4096),
                }],
                pending: None,
            }),
            events: Mutex::new(Vec::new()),
            snapshots_calls: AtomicUsize::new(0),
            fulcrum_socket: None,
            ask_outcome: AskOutcome::Refused,
            answers_once_gone: false,
            needs_index: false,
            xbps_on_hold: false,
            installed: Installed::default(),
            installed_reads: AtomicUsize::new(0),
            executed: Mutex::new(Vec::new()),
            fail_on_act: None,
            act_takes: Duration::ZERO,
            holds: None,
            asked_as: Mutex::new(Vec::new()),
            asked_acts: Mutex::new(Vec::new()),
            thread_acts: AtomicUsize::new(0),
            services: crowbar_ipc::root_helper::KEPT_UP_SERVICES
                .iter()
                .map(|(name, _)| *name)
                .chain(["crowbar-pipewire", "sshd", "dhcpcd"])
                .collect(),
            services_off: vec!["tor"],
            logged_in: false,
            stored_hash: crate::crypt::hash(TEST_PASSWORD).unwrap(),
            password_pauses: AtomicUsize::new(0),
            yolo_on: false,
            cores: vec![("core.crowbar-lever.812.1765300000", 3 << 20)],
            restore_waits: AtomicBool::new(false),
            restore_comes_at_the_ask: false,
            restore_comes_with_act: None,
            update_snapshots: Ok(Vec::new()),
            snapshot_fails: None,
            made_for_updates: Mutex::new(Vec::new()),
            restart: Vec::new(),
            system: None,
            files: Files::under("/nonexistent".as_ref()),
            system_files: SystemFiles::under("/nonexistent".as_ref()),
        }
    }

    pub(super) fn asked_as(&self) -> Vec<CallerIdentity> {
        self.asked_as.lock().unwrap().clone()
    }

    pub(super) fn events(&self) -> Vec<AuditEvent> {
        self.events.lock().unwrap().clone()
    }

    pub(super) fn executed(&self) -> Vec<ResolvedAct> {
        self.executed.lock().unwrap().clone()
    }
}

impl Backend for FakeBackend {
    fn peer_cgroup(&self, _socket: &UnixStream, _pid: u32) -> io::Result<CgroupCaller> {
        // Exercise #555's real `/proc/<pid>/cgroup` parser on the simulated cgroup text.
        Ok(caller_from_proc_cgroup_under(
            &self.cgroup_proc_text,
            DEFAULT_LEVER_CGROUP_PATH,
        ))
    }

    fn peer_logged_in(&self, _socket: &UnixStream, _pid: u32) -> io::Result<bool> {
        Ok(self.logged_in)
    }

    fn person_account(&self) -> String {
        "crowbar".into()
    }

    fn person_password_matches(&self, password: &[u8]) -> bool {
        crate::crypt::password_matches(password, Some(&self.stored_hash))
    }

    fn wrong_password_pause(&self) {
        self.password_pauses.fetch_add(1, Ordering::Relaxed);
    }

    fn yolo_on(&self) -> bool {
        self.yolo_on
    }

    fn threads_dir_exists(&self) -> bool {
        self.threads_dir_exists
    }

    fn list_snapshots(&self) -> Result<SnapshotInventory, (RootErrorCode, String)> {
        self.snapshots_calls.fetch_add(1, Ordering::Relaxed);
        self.snapshots_reply.clone()
    }

    fn needs_xbps_index(&self) -> bool {
        self.needs_index
    }

    fn xbps_on_hold(&self) -> bool {
        self.xbps_on_hold
    }

    fn installed(&self) -> Result<Installed, String> {
        self.installed_reads.fetch_add(1, Ordering::Relaxed);
        Ok(self.installed.clone())
    }

    fn check_service(&self, verb: ServiceAct, name: &str) -> Result<(), String> {
        let there = match verb {
            ServiceAct::Enable => &self.services_off,
            _ => &self.services,
        };
        let is_there = there.contains(&name);
        is_there.then_some(()).ok_or_else(|| format!("no service {name}"))
    }

    fn core_bytes(&self, name: &str) -> Option<u64> {
        self.cores
            .iter()
            .find(|(core, _)| *core == name)
            .map(|(_, bytes)| *bytes)
    }

    fn time_zone_exists(&self, name: &str) -> bool {
        ["UTC", "Europe/Paris"].contains(&name)
    }

    fn person_home(&self) -> PathBuf {
        PathBuf::from(PERSON_HOME)
    }

    fn ask_fulcrum(&self, caller_closed: &dyn Fn() -> bool, act: &AskAct, caller: &CallerIdentity) -> AskOutcome {
        self.asked_as.lock().unwrap().push(caller.clone());
        self.asked_acts.lock().unwrap().push(act.clone());
        self.restore_waits
            .fetch_or(self.restore_comes_at_the_ask, Ordering::Relaxed);
        if self.answers_once_gone {
            wait_until(caller_closed);
        }
        if let Some(socket) = &self.fulcrum_socket {
            ask_fulcrum_on_socket(socket, caller_closed, act, caller)
        } else {
            self.ask_outcome.clone()
        }
    }

    fn run_resolved_act(
        &self,
        act: &ResolvedAct,
        _caller_gone: &dyn Fn() -> bool,
        on_output: &mut dyn FnMut(OutputStream, &str),
    ) -> Result<Value, (RootErrorCode, String)> {
        let idx = {
            let mut list = self.executed.lock().unwrap();
            list.push(act.clone());
            list.len() - 1
        };
        on_output(OutputStream::Stdout, &format!("running {}\n", act.audit_label()));
        if let ResolvedAct::SystemFiles(act) = act {
            let mut said = |text: String| on_output(OutputStream::Stdout, &text);
            return self.system_files.run(act, &mut said).map(|change| json!(change));
        }
        std::thread::sleep(self.act_takes);
        if let Some(gate) = &self.holds {
            let _ = gate.lock().unwrap().recv_timeout(Duration::from_secs(20));
        }
        if self.fail_on_act == Some(idx) {
            on_output(OutputStream::Stderr, "ERROR: simulated failure\n");
            return Err((RootErrorCode::IoError, "simulated failure".into()));
        }
        let goes_back = matches!(act, ResolvedAct::Snapshots(SnapshotAct::Restore { .. }));
        if goes_back || self.restore_comes_with_act == Some(idx) {
            self.restore_waits.store(true, Ordering::Relaxed);
        }
        Ok(json!({ "ok": true, "step": idx }))
    }

    fn files(&self) -> &Files {
        &self.files
    }

    fn system_files(&self) -> &SystemFiles {
        &self.system_files
    }

    fn restore_waits(&self) -> bool {
        self.restore_waits.load(Ordering::Relaxed)
    }

    fn update_snapshots(&self) -> Result<Vec<String>, (RootErrorCode, String)> {
        self.update_snapshots.clone()
    }

    fn snapshot_for_update(
        &self,
        label: &str,
        then_removes: &[String],
        made: &mut dyn FnMut(&str),
    ) -> Result<Pruned, (RootErrorCode, String)> {
        if let Some(gate) = &self.holds {
            let _ = gate.lock().unwrap().recv_timeout(Duration::from_secs(20));
        }
        if let Some(failure) = &self.snapshot_fails {
            return Err(failure.clone());
        }
        self.made_for_updates
            .lock()
            .unwrap()
            .push((label.to_string(), then_removes.to_vec()));
        made(label);
        Ok(Pruned {
            removed: then_removes.to_vec(),
            problems: Vec::new(),
        })
    }

    fn leftovers(&self, keep: &BTreeSet<String>, asked: Option<&Leftovers>) -> Leftovers {
        self.system
            .as_ref()
            .map_or_default(|system| system.clean_up().leftovers(keep, asked))
    }

    fn clear_leftovers(&self, goes: &Leftovers, on_output: &mut dyn FnMut(OutputStream, &str)) -> CleanedUp {
        self.system
            .as_ref()
            .map_or_default(|system| system.clean_up().clear(goes, on_output))
    }

    fn restart_reasons(&self) -> Vec<RestartReason> {
        self.restart.clone()
    }

    fn unix_now(&self) -> u64 {
        NOW
    }

    fn record(&self, event: AuditEvent) {
        self.events.lock().unwrap().push(event);
    }

    fn thread_acts(&self) -> &AtomicUsize {
        &self.thread_acts
    }
}

pub(super) fn patience() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

#[track_caller]
pub(super) fn wait_until(ready: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(20);
    while !ready() {
        assert!(Instant::now() < until, "timed out waiting for the condition");
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(super) struct TempSocket(pub(super) PathBuf);

impl TempSocket {
    pub(super) fn new(label: &str) -> Self {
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

pub(super) fn exchange_pair(
    cred: PeerCred,
    expected_uid: u32,
    backend: &FakeBackend,
    req: RootRequest,
) -> Result<RootReply, FrameError> {
    let (client_stream, server_stream) = UnixStream::pair().unwrap();
    let client_handle = std::thread::spawn(move || {
        let deadline = patience();
        let mut client = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
        client.handshake_before(PROTOCOL_VERSION, deadline)?;
        client.write_frame_before(&req, deadline)?;
        client.read_frame_before::<RootReply>(deadline)
    });
    super::session::serve_connection(server_stream, cred, expected_uid, backend);
    client_handle.join().unwrap()
}

pub(super) fn exchange_stream(
    cred: PeerCred,
    expected_uid: u32,
    backend: &FakeBackend,
    req: RootRequest,
) -> Result<(Vec<(OutputStream, String)>, RootReply), FrameError> {
    let (client_stream, server_stream) = UnixStream::pair().unwrap();
    let client_handle = std::thread::spawn(move || {
        let deadline = patience();
        let mut client = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
        client.handshake_before(PROTOCOL_VERSION, deadline)?;
        client.write_frame_before(&req, deadline)?;
        let mut outputs = Vec::new();
        loop {
            match client.read_frame_before::<RootReply>(deadline)? {
                RootReply::Output { stream, text } => outputs.push((stream, text)),
                RootReply::Running => {}
                terminal => return Ok((outputs, terminal)),
            }
        }
    });
    super::session::serve_connection(server_stream, cred, expected_uid, backend);
    client_handle.join().unwrap()
}

pub(super) fn spawn_mock_fulcrum<F>(handler: F) -> (TempSocket, std::thread::JoinHandle<()>)
where
    F: FnOnce(FramedStream, FulcrumAskRequest) + Send + 'static,
{
    let sock = TempSocket::new("fulcrum");
    let listener = UnixListener::bind(&sock.0).unwrap();
    let handle = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let deadline = patience();
        let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
        let hello = framed.read_frame_bytes_before(deadline).unwrap();
        assert!(frames::states_version(&hello, FULCRUM_ASK_VERSION));
        framed
            .write_frame_before(&json!({ "version": FULCRUM_ASK_VERSION }), deadline)
            .unwrap();
        let req: FulcrumAskRequest = framed.read_frame_before(deadline).unwrap();
        handler(framed, req);
    });
    (sock, handle)
}

pub(super) fn thread_cred() -> PeerCred {
    PeerCred {
        pid: 7001,
        uid: PERSON_UID,
        gid: PERSON_UID,
    }
}

pub(super) fn person_cred() -> PeerCred {
    PeerCred {
        pid: 7002,
        uid: PERSON_UID,
        gid: PERSON_UID,
    }
}

pub(super) fn install_request(package: &str, tag: Option<&str>) -> RootRequest {
    RootRequest::Act {
        act: RootAct::Action {
            thing: "software".into(),
            act: "install".into(),
            args: json!({ "packages": [package] }),
        },
        thread_id: tag.map(str::to_string),
    }
}

pub(super) fn service_request(act: &str, args: Value) -> RootRequest {
    RootRequest::Act {
        act: RootAct::Action {
            thing: "services".into(),
            act: act.into(),
            args,
        },
        thread_id: None,
    }
}

/// Answers one ask on `listener` with yes, after checking it is marked
/// as `thread`'s; returns the act it was shown.
pub(super) fn answer_yes_as_fulcrum(listener: &UnixListener, thread: &str) -> AskAct {
    let (stream, _) = listener.accept().unwrap();
    let deadline = patience();
    let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
    let hello = framed.read_frame_bytes_before(deadline).unwrap();
    assert!(frames::states_version(&hello, FULCRUM_ASK_VERSION));
    framed
        .write_frame_before(&json!({ "version": FULCRUM_ASK_VERSION }), deadline)
        .unwrap();
    let req: FulcrumAskRequest = framed.read_frame_before(deadline).unwrap();
    let FulcrumAskRequest::Ask {
        id,
        caller,
        thread: asked_thread,
        act,
    } = req
    else {
        panic!("expected an ask, got {req:?}");
    };
    assert_eq!(caller, "thread");
    assert_eq!(asked_thread.as_deref(), Some(thread));
    framed
        .write_frame(&FulcrumAskReply::Ask {
            id,
            decision: FulcrumAskDecision::Yes,
            reason: None,
            act: act.clone(),
        })
        .unwrap();
    act
}
