//! Lever's Unix-socket server loop: binds the person, surface, and private MCP
//! tool sockets, wires [`Service`] with its production ports, and drives peers,
//! harnesses, watchers, and signals over `poll(2)`.

pub use crate::cgroup::DEFAULT_CGROUP_DIR;
pub use crate::channel::Deadlines;
pub use crate::discovery::DiscoveryWaits;
pub use crate::service::{DEFAULT_DISCOVERY_DEBOUNCE, DEFAULT_IDLE_TIMEOUT, DEFAULT_STOP_TIMEOUT, DEFAULT_WAKE_QUIET};

use crate::cgroup::CgroupManager;
use crate::channel::{Broadcast, Channel, Effects, EventFrame, MissedList, Peer, PeerReply};
use crate::factory::{ALL_HARNESS_SPECS, ProductionHarnessFactory};
use crate::keyring::{Keyring, KeyringSignal, SecretServiceKeyring};
use crate::log::{Event, Log};
use crate::probe::SystemInstanceProber;
use crate::service::{self, HarnessKey, Service, unix_now};
use crate::settings::{self, SettingsManager};
use crate::store::{Store, database_in};
use crate::sys::{self, SignalPipe};
use crate::version::LEVER_VERSION;
use crowbar_protocol::lever::Event as WireEvent;
use crowbar_protocol::lever::{ClosedWhy, SubagentState};
use std::fs::OpenOptions;
use std::io::{ErrorKind, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Most connections Lever keeps open on one socket. Each socket has its own
/// count, so the person's clients cannot use up the shell's.
const MAX_PEERS: usize = 64;
/// Most connections Lever takes from one socket in one wake, so a peer that
/// never stops connecting cannot hold the others and a stop signal back.
const MAX_ACCEPTS: usize = 32;

/// Parsed configuration for starting Lever's socket server.
pub struct Options {
    pub state: PathBuf,
    pub surface_socket: PathBuf,
    pub shell_uid: u32,
    pub person_socket: PathBuf,
    pub person_uid: u32,
    pub settings: Option<PathBuf>,
    pub fulcrum_wayland_socket: Option<PathBuf>,
    pub cgroup_dir: PathBuf,
    pub services_report: Option<PathBuf>,
    pub thread_files: Option<PathBuf>,
    pub idle_timeout: Duration,
    pub stop_timeout: Duration,
    pub wake_quiet: Duration,
    pub discovery_waits: DiscoveryWaits,
    pub discovery_timeout: Option<Duration>,
    /// How long an assignment waits before its second start, or `None` for
    /// Lever's own.
    pub start_again_after: Option<Duration>,
    pub peer_deadlines: Deadlines,
}

fn ensure_private_dir(path: &Path) -> Result<(), String> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(|e| format!("could not create directory {}: {e}", path.display()))?;
    sys::chmod(path, 0o700).map_err(|e| format!("could not set mode on {}: {e}", path.display()))?;
    Ok(())
}

fn lock_state(state: &Path) -> Result<std::fs::File, String> {
    let deadline = Instant::now() + Duration::from_secs(1);
    lock_state_while(state, || {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
        true
    })
}

fn lock_state_while(state: &Path, mut wait: impl FnMut() -> bool) -> Result<std::fs::File, String> {
    let path = state.join("lock");
    loop {
        match sys::lock_exclusive(&path) {
            Ok(lock) => return Ok(lock),
            Err(sys::LockError::Held) if wait() => {}
            Err(sys::LockError::Held) => {
                return Err(format!(
                    "another Lever is running on {}, so this one leaves its sockets and state alone",
                    state.display()
                ));
            }
            Err(sys::LockError::Io(e)) => return Err(format!("could not lock {}: {e}", path.display())),
        }
    }
}

fn bind_socket(path: &Path, mode: u32) -> Result<UnixListener, String> {
    sys::remove_stale_socket(path).map_err(|e| format!("could not clear stale socket {}: {e}", path.display()))?;
    let listener = UnixListener::bind(path).map_err(|e| format!("could not bind socket {}: {e}", path.display()))?;
    sys::chmod(path, mode).map_err(|e| format!("could not set mode on socket {}: {e}", path.display()))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("could not set nonblocking on {}: {e}", path.display()))?;
    Ok(listener)
}

fn accept_pending(
    listener: &UnixListener,
    channel: Channel,
    peers: &mut Vec<Peer>,
    next_peer_id: &mut u64,
    log: &mut Log,
) {
    let mut open = peers
        .iter()
        .filter(|peer| peer.is_on(channel) && !peer.gave_way())
        .count();
    for _ in 0..MAX_ACCEPTS {
        match listener.accept() {
            Ok((stream, _)) => match sys::peer_uid(&stream) {
                Ok(uid) if uid == channel.uid => {
                    if open >= MAX_PEERS
                        && let Some(parting) = peers
                            .iter_mut()
                            .find(|peer| peer.is_on(channel) && peer.is_parting() && !peer.gave_way())
                    {
                        parting.give_way();
                        open -= 1;
                        let _ = log.write(
                            Event::Connection,
                            &format!(
                                "closed a {} that had not read why it was closed, to make room",
                                channel.peer
                            ),
                        );
                    }
                    if open >= MAX_PEERS {
                        let _ = log.write(
                            Event::Connection,
                            &format!(
                                "refused {}, which already has {MAX_PEERS} connections open",
                                channel.peer
                            ),
                        );
                        continue;
                    }
                    if stream.set_nonblocking(true).is_err() {
                        let _ = log.write(
                            Event::Error,
                            &format!("could not set {} socket nonblocking", channel.peer),
                        );
                        continue;
                    }
                    let _ = log.write(Event::Connection, &format!("{} connected", channel.peer));
                    let id = *next_peer_id;
                    *next_peer_id += 1;
                    peers.push(Peer::new(id, stream, channel));
                    open += 1;
                }
                Ok(uid) => {
                    let _ = log.write(
                        Event::Connection,
                        &format!("refused user ID {uid}, which is not {}", channel.whose),
                    );
                }
                Err(_) => {
                    let _ = log.write(
                        Event::Connection,
                        "refused a peer whose user ID the kernel did not give",
                    );
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => {
                let _ = log.write(Event::Error, &format!("accept failed: {e}"));
                break;
            }
        }
    }
}

/// Delivers a batch: its replies, then its events, then the replies to the
/// `resume` requests that waited on a thread's history, each read again
/// once the events are out. A peer subscribes as its `resume` reply comes,
/// so it is not sent the events that reply already holds.
fn deliver(
    replies: &[PeerReply],
    broadcasts: &[Broadcast],
    peers: &mut [Peer],
    keep: &[bool],
    log: &mut Log,
    service: &mut Service,
) {
    let (resumes, others): (Vec<&PeerReply>, Vec<&PeerReply>) =
        replies.iter().partition(|reply| Service::is_held_resume(reply));
    deliver_replies(others, peers, keep, log);
    deliver_broadcasts(broadcasts, peers, keep, log, service);
    let again: Vec<PeerReply> = resumes.into_iter().map(|reply| service.resume_again(reply)).collect();
    deliver_replies(&again, peers, keep, log);
}

fn deliver_replies<'a>(
    replies: impl IntoIterator<Item = &'a PeerReply>,
    peers: &mut [Peer],
    keep: &[bool],
    log: &mut Log,
) {
    for reply in replies {
        for (idx, peer) in peers.iter_mut().enumerate() {
            if !keep[idx] || peer.id() != reply.peer_id {
                continue;
            }
            peer.deliver_reply(&reply.message, reply.subscribe.clone());
            if !peer.on_writable() {
                peer.on_gone(log);
                peer.lose();
            }
            break;
        }
    }
}

fn changes_thread_list(message: &EventFrame) -> bool {
    match message {
        EventFrame::WaitMessage(_) => true,
        EventFrame::Event(event) => matches!(
            event.as_ref(),
            WireEvent::Projects { .. }
                | WireEvent::GoalsChanged { .. }
                | WireEvent::Instances(_)
                | WireEvent::Request { .. }
                | WireEvent::Queued { .. }
                | WireEvent::ShareRequest { .. }
                | WireEvent::Message { .. }
                | WireEvent::ThreadUpdated { .. }
                | WireEvent::Task { .. }
                | WireEvent::Subagent { .. }
                | WireEvent::Done { .. }
                | WireEvent::Stopped { .. }
                | WireEvent::Failed { .. }
                | WireEvent::Interrupted { .. }
                | WireEvent::Archived { .. }
                | WireEvent::Deleted { .. }
        ),
    }
}

fn finishes_work(message: &EventFrame) -> bool {
    match message {
        EventFrame::Event(event)
            if matches!(
                event.as_ref(),
                WireEvent::Done { .. }
                    | WireEvent::Stopped { .. }
                    | WireEvent::Failed { .. }
                    | WireEvent::Interrupted { .. },
            ) =>
        {
            true
        }
        EventFrame::Event(event) => {
            let WireEvent::Subagent { subagent, .. } = event.as_ref() else {
                return false;
            };
            matches!(
                subagent.state,
                SubagentState::Done | SubagentState::Stopped | SubagentState::Failed | SubagentState::Interrupted
            )
        }
        EventFrame::WaitMessage(_) => false,
    }
}

struct ListUpdates {
    changes: Result<Option<EventFrame>, String>,
    snapshot: Result<Option<EventFrame>, String>,
    drawer_changes: Option<EventFrame>,
    drawer_snapshot: Option<EventFrame>,
}

impl ListUpdates {
    fn for_watcher(
        &mut self,
        missed: Option<MissedList>,
        drawer: bool,
        add_pending: impl FnOnce(&mut [crowbar_protocol::lever::ThreadSummary]) -> Result<(), String>,
    ) -> Result<Option<&mut EventFrame>, String> {
        let (plain, enriched) = if missed.is_some() {
            (&mut self.snapshot, &mut self.drawer_snapshot)
        } else {
            (&mut self.changes, &mut self.drawer_changes)
        };
        let event = match plain {
            Ok(Some(event)) => event,
            Ok(None) => return Ok(None),
            Err(error) => return Err(error.clone()),
        };
        if !drawer {
            return Ok(Some(event));
        }
        if enriched.is_none() {
            let mut copy = event.clone();
            if let EventFrame::Event(event) = &mut copy
                && let WireEvent::Threads { threads, .. } | WireEvent::ThreadChanges { threads, .. } = event.as_mut()
            {
                add_pending(threads)?;
            }
            *enriched = Some(copy);
        }
        Ok(enriched.as_mut())
    }
}

fn deliver_broadcasts(
    broadcasts: &[Broadcast],
    peers: &mut [Peer],
    keep: &[bool],
    log: &mut Log,
    service: &mut Service,
) {
    if broadcasts.is_empty() {
        return;
    }
    let changes: Vec<_> = broadcasts.iter().filter(|b| changes_thread_list(&b.message)).collect();
    let watches = |peer: &Peer| {
        peer.is_subscribed(service::THREAD_LIST_SUBSCRIPTION) || peer.is_subscribed(service::DRAWER_LIST_SUBSCRIPTION)
    };
    let finished = changes.iter().any(|b| finishes_work(&b.message));
    let mut watchers = peers.iter().zip(keep).filter(|(peer, kept)| **kept && watches(peer));
    let watching = watchers.clone().any(|(peer, _)| peer.missed_list.is_none());
    let update = if changes.is_empty() {
        Ok(None)
    } else {
        service.thread_list_changes(&changes, finished, watching)
    };
    let catch_up = if !changes.is_empty() && watchers.any(|(peer, _)| peer.missed_list.is_some()) {
        service.thread_list_snapshot(false).map(Some)
    } else {
        Ok(None)
    };
    if watching && let Err(error) = &update {
        let _ = log.write(Event::Error, error);
    }
    let seqs: Vec<u64> = broadcasts.iter().map(|_| service.next_event_seq()).collect();
    let list_seq = if matches!(update, Ok(Some(_))) || matches!(catch_up, Ok(Some(_))) {
        service.next_event_seq()
    } else {
        0
    };
    let mut lists = ListUpdates {
        changes: update,
        snapshot: catch_up,
        drawer_changes: None,
        drawer_snapshot: None,
    };
    for (idx, peer) in peers.iter_mut().enumerate() {
        if !keep[idx] {
            continue;
        }
        let mut queued = false;
        for (b, &seq) in broadcasts.iter().zip(&seqs) {
            if peer.is_subscribed(&b.thread_id) || (b.thread_id == service::THREAD_LIST_SUBSCRIPTION && watches(peer)) {
                match &b.message {
                    EventFrame::Event(event)
                        if matches!(event.as_ref(), WireEvent::Instances(_)) && !peer.is_person() =>
                    {
                        let WireEvent::Instances(instances) = event.as_ref() else {
                            unreachable!()
                        };
                        peer.queue_event(&Service::instances_event_for_surface(instances), seq);
                    }
                    EventFrame::Event(event)
                        if matches!(event.as_ref(), WireEvent::CapabilityStatus(_)) && !peer.is_person() =>
                    {
                        continue;
                    }
                    message => {
                        peer.queue_event(message, seq);
                    }
                }
                queued = true;
            }
        }
        if watches(peer) {
            let finished = finished || peer.missed_list.is_some_and(|missed| missed.finished);
            let drawer = peer.is_subscribed(service::DRAWER_LIST_SUBSCRIPTION);
            match lists.for_watcher(peer.missed_list, drawer, |threads| {
                service.add_pending_requests(threads)
            }) {
                Ok(Some(event)) => {
                    if let EventFrame::Event(frame) = &mut *event
                        && let WireEvent::Threads { finished: flag, .. } = frame.as_mut()
                    {
                        *flag = finished;
                    }
                    peer.missed_list = (!peer.queue_event(event, list_seq)).then_some(MissedList { finished });
                    queued = true;
                }
                Err(_) => peer.missed_list = Some(MissedList { finished }),
                Ok(None) => {}
            }
        }
        // Defer dropping unwriteable peers to the next loop turn so queued incoming requests run first.
        if queued && !(peer.on_writable() && peer.keeps_up(log)) {
            peer.on_gone(log);
            peer.lose();
        }
    }
}

/// The last frame to a peer Lever closes for falling behind: it names the
/// threads the peer watched, which go on working.
fn closed_for_falling_behind(peer: &Peer) -> EventFrame {
    let mut threads: Vec<String> = peer
        .subscriptions()
        .filter(|subscription| service::names_a_thread(subscription))
        .map(str::to_string)
        .collect();
    threads.sort();
    EventFrame::from(WireEvent::Closed {
        why: ClosedWhy::FellBehind,
        threads,
    })
}

fn soonest_timeout_ms(service_ms: libc::c_int, deadline: Option<Instant>, now: Instant) -> libc::c_int {
    let Some(deadline) = deadline else {
        return service_ms;
    };
    let wait = deadline
        .saturating_duration_since(now)
        .as_nanos()
        .div_ceil(1_000_000)
        .min(i32::MAX as u128) as libc::c_int;
    if service_ms < 0 { wait } else { service_ms.min(wait) }
}

fn write_marker(marker: &Path, pid: u32) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(marker)
        .map_err(|e| format!("could not open running marker {}: {e}", marker.display()))?;
    sys::fchmod(&file, 0o600).map_err(|e| format!("could not set mode on {}: {e}", marker.display()))?;
    writeln!(file, "{pid}").map_err(|e| format!("could not write running marker {}: {e}", marker.display()))?;
    Ok(())
}

/// Runs Lever's socket server until a stop signal arrives or a fatal error occurs.
pub fn run(options: Options) -> Result<(), String> {
    let started = Instant::now();
    ensure_private_dir(&options.state)?;
    let _lock = lock_state(&options.state)?;
    let mut log = Log::open(options.state.join("lever.log")).map_err(|e| format!("could not open log: {e}"))?;

    let result = run_service(options, started, &mut log);
    if let Err(ref err) = result {
        crate::factory::finish_harness_cleanup();
        let _ = log.write(Event::Error, err);
    }
    result
}

/// Conservative maximum byte length for a Unix domain socket path, leaving
/// headroom below Linux's 108-byte `sockaddr_un.sun_path` (matching BSD/macOS).
const MAX_UNIX_SOCKET_PATH: usize = 104;
const _: () = assert!(MAX_UNIX_SOCKET_PATH < 108);

/// Canonicalizes `socket`'s parent directory (or joins with `current_dir` if
/// it does not exist yet) and reattaches `socket`'s file name so endpoint
/// comparisons work even when a caller passed relative paths or symlinks.
fn resolve_socket_endpoint(socket: &Path) -> Result<PathBuf, String> {
    let parent = match socket.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => std::env::current_dir().map_err(|e| format!("could not determine current directory: {e}"))?,
    };
    let abs_parent = match std::fs::canonicalize(&parent) {
        Ok(p) => p,
        Err(_) if parent.is_absolute() => parent,
        Err(_) => std::env::current_dir()
            .map_err(|e| format!("could not determine current directory: {e}"))?
            .join(parent),
    };
    Ok(match socket.file_name() {
        Some(name) => abs_parent.join(name),
        None => abs_parent,
    })
}

/// Binds a new Unix domain socket at `path` without ever unlinking an existing
/// entry. Cleans up the newly created socket if setting mode or nonblocking
/// fails.
fn bind_exclusive_socket(path: &Path, mode: u32) -> std::io::Result<UnixListener> {
    let listener = UnixListener::bind(path)?;
    if let Err(err) = sys::chmod(path, mode).and_then(|()| listener.set_nonblocking(true)) {
        drop(listener);
        let _ = std::fs::remove_file(path);
        return Err(err);
    }
    Ok(listener)
}

/// Builds a unique private filename that fits within `avail` bytes (`avail >= 2`).
fn sized_unique_socket_name(pid: u32, suffix: &str, avail: usize) -> String {
    debug_assert!(avail >= 2);
    let full = format!("lever-tools-{pid}-{suffix}.sock");
    if full.len() <= avail {
        return full;
    }
    let compact = format!("lt-{suffix}.sock");
    if compact.len() <= avail {
        return compact;
    }
    if avail >= 9 {
        let hex_len = (avail - 6).min(suffix.len());
        return format!("t{}.sock", &suffix[..hex_len]);
    }
    let hex_len = (avail - 1).min(suffix.len());
    format!("t{}", &suffix[..hex_len])
}

/// Attempts to bind a unique, unoccupied private MCP tool socket in `dir`
/// without ever unlinking or connecting to an existing entry.
fn try_bind_unique_tool_socket(
    dir: &Path,
    avoid: &[PathBuf],
    tried: &mut Vec<String>,
) -> Result<Option<(PathBuf, UnixListener)>, String> {
    let dir_len = dir.as_os_str().as_encoded_bytes().len();
    let avail = MAX_UNIX_SOCKET_PATH.saturating_sub(dir_len.saturating_add(1));
    if avail < 2 {
        tried.push(format!("{}/<no room in {MAX_UNIX_SOCKET_PATH} bytes>", dir.display()));
        return Ok(None);
    }

    let pid = std::process::id();
    let pid_name = format!("lever-tools-{pid}.sock");
    if pid_name.len() <= avail {
        let pid_candidate = dir.join(&pid_name);
        tried.push(pid_candidate.display().to_string());
        if !avoid.contains(&pid_candidate) {
            match bind_exclusive_socket(&pid_candidate, 0o600) {
                Ok(listener) => return Ok(Some((pid_candidate, listener))),
                Err(e) if matches!(e.kind(), ErrorKind::AddrInUse | ErrorKind::AlreadyExists) => {}
                Err(e) => {
                    return Err(format!(
                        "could not bind MCP tool socket {}: {e}",
                        pid_candidate.display()
                    ));
                }
            }
        }
    }

    for _ in 0..16 {
        let suffix = sys::random_hex(4);
        let candidate = dir.join(sized_unique_socket_name(pid, &suffix, avail));
        tried.push(candidate.display().to_string());
        if avoid.contains(&candidate) {
            continue;
        }
        match bind_exclusive_socket(&candidate, 0o600) {
            Ok(listener) => return Ok(Some((candidate, listener))),
            Err(e) if matches!(e.kind(), ErrorKind::AddrInUse | ErrorKind::AlreadyExists) => {}
            Err(e) => return Err(format!("could not bind MCP tool socket {}: {e}", candidate.display())),
        }
    }
    Ok(None)
}

/// Binds Lever's private MCP tool socket at an absolute, `SUN_LEN`-safe path
/// that never collides with configured endpoints (`person_socket`,
/// `surface_socket`, or `fulcrum_socket`) and never unlinks or probes any
/// existing entry. Prefers `<canonical state>/tools.sock` when unoccupied;
/// otherwise binds a unique private socket sized to the available pathname
/// budget in `<state>` or beside `person_socket`.
fn bind_tool_socket(
    state_dir: &Path,
    person_socket: &Path,
    surface_socket: &Path,
    fulcrum_socket: Option<&Path>,
) -> Result<(PathBuf, UnixListener), String> {
    let abs_state = std::fs::canonicalize(state_dir)
        .map_err(|e| format!("could not resolve state directory {}: {e}", state_dir.display()))?;
    let abs_person_socket = resolve_socket_endpoint(person_socket)?;
    let abs_surface_socket = resolve_socket_endpoint(surface_socket)?;
    let mut avoid = vec![abs_person_socket.clone(), abs_surface_socket];
    if let Some(fulcrum) = fulcrum_socket {
        avoid.push(resolve_socket_endpoint(fulcrum)?);
    }
    let abs_person_dir = abs_person_socket
        .parent()
        .ok_or_else(|| format!("person socket {} has no parent directory", person_socket.display()))?
        .to_path_buf();

    let mut tried = Vec::new();
    let state_tools = abs_state.join("tools.sock");
    tried.push(state_tools.display().to_string());
    if !avoid.contains(&state_tools) && state_tools.as_os_str().as_encoded_bytes().len() <= MAX_UNIX_SOCKET_PATH {
        match bind_exclusive_socket(&state_tools, 0o600) {
            Ok(listener) => return Ok((state_tools, listener)),
            Err(e) if matches!(e.kind(), ErrorKind::AddrInUse | ErrorKind::AlreadyExists) => {}
            Err(e) => {
                return Err(format!("could not bind MCP tool socket {}: {e}", state_tools.display()));
            }
        }
    }

    if let Some(bound) = try_bind_unique_tool_socket(&abs_state, &avoid, &mut tried)? {
        return Ok(bound);
    }

    if abs_person_dir != abs_state
        && let Some(bound) = try_bind_unique_tool_socket(&abs_person_dir, &avoid, &mut tried)?
    {
        return Ok(bound);
    }

    Err(format!(
        "could not bind a short, unoccupied, non-colliding MCP tool socket (tried {})",
        tried.join(", ")
    ))
}

pub(crate) fn poll_service(fds: &mut [libc::pollfd], timeout_ms: libc::c_int) -> Result<sys::CleanupPass, String> {
    sys::poll(fds, timeout_ms).map_err(|e| format!("poll failed: {e}"))?;
    Ok(sys::cleanup_pass())
}

pub(crate) fn read_harness_output(
    service: &mut Service,
    log: &mut Log,
    fds: &[libc::pollfd],
    stdout: impl IntoIterator<Item = (HarnessKey, usize)>,
    chld_fired: bool,
) -> Effects {
    let mut effects = Effects::default();
    for (key, i) in stdout {
        if fds[i].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
            let got = service.frames_on_harness_readable_for(&key, log);
            effects.broadcasts.extend(got.broadcasts);
            effects.replies.extend(got.replies);
        }
    }
    if chld_fired {
        let got = service.reap_exited_harnesses(log);
        effects.broadcasts.extend(got.broadcasts);
        effects.replies.extend(got.replies);
    }
    effects
}

fn recover_control_groups(store: &Store, root: PathBuf, log: &mut Log) -> Result<CgroupManager, String> {
    let mut cgroups = CgroupManager::init(root, log);
    let owners = store.project_action_owners()?;
    let mut inspection = None;
    let recovery = store.recover_groups(|saved| {
        let updates = cgroups.recover_work(&owners, saved);
        inspection = Some((saved.clone(), updates.clone()));
        updates
    });
    if let Err(err) = recovery {
        let Some((before, updates)) = inspection else {
            return Err(format!("Could not begin control group recovery: {err}"));
        };
        cgroups.retry_unsaved_vacancies(&before, &store.saved_groups()?, updates);
        let _ = log.write(Event::Error, &format!("control groups left by an earlier Lever: {err}"));
    }
    Ok(cgroups)
}

fn run_service(options: Options, started: Instant, log: &mut Log) -> Result<(), String> {
    sys::limit_allocator_arenas();
    let pid = std::process::id();
    log.write(Event::Start, &format!("process {pid}, Lever {LEVER_VERSION}"))
        .map_err(|e| format!("could not write start log: {e}"))?;

    let marker = options.state.join("running");
    if let Ok(before) = std::fs::read_to_string(&marker) {
        let before = before.trim();
        if !before.is_empty() {
            let _ = log.write(
                Event::Restart,
                &format!("the Lever before this one, process {before}, ended without stopping"),
            );
        }
    }

    let signals = SignalPipe::install().map_err(|e| format!("could not install signal pipe: {e}"))?;
    sys::become_subreaper().map_err(|e| format!("could not become the parent of what a harness leaves: {e}"))?;
    write_marker(&marker, pid)?;

    if let Some(parent) = options.person_socket.parent().filter(|p| !p.as_os_str().is_empty()) {
        ensure_private_dir(parent)?;
    }

    let mut store = Store::open(&database_in(&options.state), unix_now())?;
    if let Err(err) = store.start_checkpoints() {
        let _ = log.write(Event::Error, &err);
    }
    if store
        .reconcile_thread_pairings(|| crate::fleet::saved_pairs(&options.state))
        .is_err()
    {
        let _ = log.write(
            Event::Error,
            "could not reconcile paired thread lists and pending moves after a pairing was removed",
        );
    }
    if !store.has_lookups()? {
        let _ = log.write(
            Event::Error,
            "the disk is too full for the database's lookup indexes, so long threads are slower until Lever starts with more room",
        );
    }

    let cgroups = recover_control_groups(&store, options.cgroup_dir, log)?;
    let person_channel = Channel {
        peer: "the person",
        whose: "the person's",
        uid: options.person_uid,
        is_person: true,
        is_tool: false,
    };
    let surface_channel = Channel {
        peer: "the shell",
        whose: "the shell's",
        uid: options.shell_uid,
        is_person: false,
        is_tool: false,
    };
    let tool_channel = Channel {
        peer: "an MCP tool",
        whose: "the person's",
        uid: options.person_uid,
        is_person: true,
        is_tool: true,
    };

    let person_listener = bind_socket(&options.person_socket, 0o600)?;
    let _ = log.write(
        Event::Listening,
        &format!(
            "{}, for user ID {}, {} ms after the process started",
            options.person_socket.display(),
            person_channel.uid,
            started.elapsed().as_millis()
        ),
    );

    let surface_listener = match bind_socket(&options.surface_socket, 0o660) {
        Ok(listener) => listener,
        Err(err) => {
            drop(person_listener);
            let _ = std::fs::remove_file(&options.person_socket);
            return Err(err);
        }
    };
    let _ = log.write(
        Event::Listening,
        &format!(
            "{}, for user ID {}, {} ms after the process started",
            options.surface_socket.display(),
            surface_channel.uid,
            started.elapsed().as_millis()
        ),
    );

    let (tool_socket, tool_listener) = match bind_tool_socket(
        &options.state,
        &options.person_socket,
        &options.surface_socket,
        options.fulcrum_wayland_socket.as_deref(),
    ) {
        Ok(bound) => bound,
        Err(err) => {
            drop(surface_listener);
            drop(person_listener);
            let _ = std::fs::remove_file(&options.surface_socket);
            let _ = std::fs::remove_file(&options.person_socket);
            return Err(err);
        }
    };

    service::sweep_stale_captures_dir();
    service::sweep_stale_secrets();
    for sweep in ALL_HARNESS_SPECS.iter().filter_map(|spec| spec.sweep_at_start) {
        sweep();
    }
    let settings_path = options.settings.unwrap_or_else(settings::default_settings_path);
    let settings_mgr = SettingsManager::from_file(settings_path);
    if let Some(err) = settings_mgr.error() {
        let _ = log.write(Event::Error, &format!("harness settings: {err}"));
    }
    let keyring: std::sync::Arc<dyn Keyring> = std::sync::Arc::new(SecretServiceKeyring);
    let mut service = Service::with_settings(
        store,
        settings_mgr,
        Box::new(ProductionHarnessFactory),
        Box::new(SystemInstanceProber::new(std::sync::Arc::clone(&keyring))),
        keyring,
        options.fulcrum_wayland_socket,
        tool_socket.clone(),
        options.idle_timeout,
        options.stop_timeout,
        options.wake_quiet,
        options.discovery_waits,
    );
    if let Some(keyring_signal) = KeyringSignal::spawn_dbus_watcher() {
        service.set_keyring_signal(keyring_signal);
    }
    if let Some(home) = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
    {
        service.set_wait_home(&home);
        service.set_person_home(home);
    }
    if let Some(skills_sync) = crate::skills::SkillsSync::from_env() {
        service.set_skills_sync(skills_sync, log);
    }
    service.set_cgroups(cgroups);
    service.clear_unfinished_copies(log);
    service.resume_copy_removals(log);
    if let Some(path) = options.services_report {
        service.set_services_report(path);
    }
    if let Some(dir) = options.thread_files {
        service.set_thread_files(dir);
        service.clear_deleted_files(log);
        service.follow_up_recordings(log);
    }
    // Lazily connect the accessibility-bus tree bridge on Fulcrum's first tree request (#530).
    service.set_tree_bus(Box::new(|events| {
        crate::tree::dbus::connect(events).map(|bus| Box::new(bus) as Box<dyn crate::tree::bridge::Bus + Send>)
    }));
    if let Some(timeout) = options.discovery_timeout {
        service.set_live_list_timeout(timeout);
    }
    if let Some(wait) = options.start_again_after {
        service.set_start_again_after(wait);
    }

    let peer_deadlines = options.peer_deadlines;
    let mut peers: Vec<Peer> = Vec::new();
    let mut next_peer_id: u64 = 1;
    let mut cleanup = sys::cleanup_pass();
    let stop_sig = loop {
        if let Some(sig) = signals.take_signal() {
            break sig;
        }
        let woke = service.frames_on_wake(log);
        let everyone = vec![true; peers.len()];
        deliver(
            &woke.replies,
            &woke.broadcasts,
            &mut peers,
            &everyone,
            log,
            &mut service,
        );
        let searches = service.search_replies(&mut peers, log);
        deliver_replies(&searches, &mut peers, &everyone, log);

        let now = Instant::now();
        let next_peer_deadline = peers
            .iter_mut()
            .filter_map(|peer| peer.clock(now, peer_deadlines, log))
            .min();

        let harness_fds = service.harness_poll_fds();
        let watcher_fds = service.watcher_fds();
        let discovery_fds = service.discovery_fds();
        let settings_watcher_fd = service.settings_watcher_fd();
        let probe_fd = service.probe_fd();
        let keyring_fd = service.keyring_fd();
        let actions_watcher_fd = service.actions_watcher_fd();
        let capture_worker_fd = service.capture_worker_fd();
        let tree_bridge_fd = service.tree_bridge_fd();

        let mut pollfds =
            Vec::with_capacity(16 + peers.len() + harness_fds.len() * 2 + watcher_fds.len() + discovery_fds.len());
        pollfds.push(libc::pollfd {
            fd: signals.fd(),
            events: libc::POLLIN,
            revents: 0,
        });
        pollfds.push(libc::pollfd {
            fd: signals.chld_fd(),
            events: libc::POLLIN,
            revents: 0,
        });
        pollfds.push(libc::pollfd {
            fd: person_listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        });
        pollfds.push(libc::pollfd {
            fd: surface_listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        });
        pollfds.push(libc::pollfd {
            fd: tool_listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        });
        let peer_start = pollfds.len();
        for peer in &peers {
            let mut events = 0;
            if peer.wants_read() {
                events |= libc::POLLIN;
            }
            if peer.wants_write() {
                events |= libc::POLLOUT;
            }
            pollfds.push(libc::pollfd {
                fd: peer.fd(),
                events,
                revents: 0,
            });
        }
        let existing_len = peers.len();
        let mut harness_stdout: Vec<(HarnessKey, usize)> = Vec::new();
        let mut harness_stdin: Vec<(HarnessKey, usize)> = Vec::new();
        for hfd in harness_fds {
            if let Some(fd) = hfd.stdout_fd {
                let i = pollfds.len();
                pollfds.push(libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                });
                harness_stdout.push((hfd.key.clone(), i));
            }
            if let Some(fd) = hfd.stdin_fd {
                let i = pollfds.len();
                pollfds.push(libc::pollfd {
                    fd,
                    events: libc::POLLOUT,
                    revents: 0,
                });
                harness_stdin.push((hfd.key, i));
            }
        }
        let mut watcher_idxs: Vec<(String, usize)> = Vec::with_capacity(watcher_fds.len());
        for (inst_id, fd) in watcher_fds {
            let i = pollfds.len();
            pollfds.push(libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            });
            watcher_idxs.push((inst_id, i));
        }
        let mut discovery_idxs: Vec<(String, usize)> = Vec::with_capacity(discovery_fds.len());
        for (inst_id, fd) in discovery_fds {
            let i = pollfds.len();
            pollfds.push(libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            });
            discovery_idxs.push((inst_id, i));
        }
        let settings_watcher_idx = settings_watcher_fd.map(|fd| {
            let i = pollfds.len();
            pollfds.push(libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            });
            i
        });
        let probe_idx = probe_fd.map(|fd| {
            let i = pollfds.len();
            pollfds.push(libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            });
            i
        });
        let keyring_idx = keyring_fd.map(|fd| {
            let i = pollfds.len();
            pollfds.push(libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            });
            i
        });
        let actions_watcher_idx = actions_watcher_fd.map(|fd| {
            let i = pollfds.len();
            pollfds.push(libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            });
            i
        });
        let capture_worker_idx = capture_worker_fd.map(|fd| {
            let i = pollfds.len();
            pollfds.push(libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            });
            i
        });
        let tree_bridge_idx = tree_bridge_fd.map(|fd| {
            let i = pollfds.len();
            pollfds.push(libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            });
            i
        });
        let fulcrum_wayland_idx = service.fulcrum_wayland_fd().map(|fd| {
            let i = pollfds.len();
            let mut events = libc::POLLIN | libc::POLLRDHUP;
            if service.fulcrum_wayland_wants_write() {
                events |= libc::POLLOUT;
            }
            pollfds.push(libc::pollfd { fd, events, revents: 0 });
            i
        });
        let wait_fds = service.wait_poll_fds();
        let wait_fd_start = pollfds.len();
        for fd in &wait_fds {
            pollfds.push(libc::pollfd {
                fd: *fd,
                events: libc::POLLIN | libc::POLLRDHUP,
                revents: 0,
            });
        }
        let wait_fd_end = pollfds.len();

        // Use a zero poll timeout when any peer has held requests or a fatal write fault pending.
        let timeout_ms = if peers.iter().any(|peer| peer.is_held() || peer.is_lost()) {
            0
        } else {
            soonest_timeout_ms(service.poll_timeout_ms(), next_peer_deadline, now)
        };
        drop(cleanup);
        cleanup = poll_service(&mut pollfds, timeout_ms)?;

        if pollfds[0].revents & libc::POLLIN != 0
            && let Some(sig) = signals.take_signal()
        {
            break sig;
        }
        let chld_fired = pollfds[1].revents & libc::POLLIN != 0 && signals.drain_chld();

        if pollfds[2].revents & libc::POLLIN != 0 {
            accept_pending(&person_listener, person_channel, &mut peers, &mut next_peer_id, log);
        }
        if pollfds[3].revents & libc::POLLIN != 0 {
            accept_pending(&surface_listener, surface_channel, &mut peers, &mut next_peer_id, log);
        }
        if pollfds[4].revents & libc::POLLIN != 0 {
            accept_pending(&tool_listener, tool_channel, &mut peers, &mut next_peer_id, log);
        }

        let mut keep = vec![true; peers.len()];

        // Drain harness stdout before peer requests so updates commit to their current turn before peers resume/start turns.
        let mut effects = read_harness_output(&mut service, log, &pollfds, harness_stdout, chld_fired);
        // Flush harness stdin before polling peers, since peers below may spawn new harnesses whose fds were not polled.
        for (key, i) in harness_stdin {
            let revents = pollfds[i].revents;
            if revents & (libc::POLLOUT | libc::POLLERR | libc::POLLHUP) != 0 {
                let got = service.frames_on_harness_writable_for(&key, log);
                effects.broadcasts.extend(got.broadcasts);
                effects.replies.extend(got.replies);
            }
        }
        for (inst_id, i) in watcher_idxs {
            if pollfds[i].revents & libc::POLLIN != 0 {
                service.on_store_changed_for(&inst_id);
            }
        }
        for (inst_id, i) in discovery_idxs {
            if pollfds[i].revents & libc::POLLIN != 0 {
                let got = service.frames_on_discovery_ready_for(&inst_id, log);
                effects.broadcasts.extend(got.broadcasts);
                effects.replies.extend(got.replies);
            }
        }
        if let Some(i) = settings_watcher_idx
            && pollfds[i].revents & libc::POLLIN != 0
        {
            let got = service.frames_on_settings_changed(log);
            effects.broadcasts.extend(got.broadcasts);
            effects.replies.extend(got.replies);
        }
        if let Some(i) = probe_idx
            && pollfds[i].revents & libc::POLLIN != 0
        {
            let got = service.frames_on_probe_ready(log);
            effects.broadcasts.extend(got.broadcasts);
            effects.replies.extend(got.replies);
        }
        if let Some(i) = keyring_idx
            && pollfds[i].revents & libc::POLLIN != 0
        {
            let got = service.frames_on_keyring_changed(log);
            effects.broadcasts.extend(got.broadcasts);
            effects.replies.extend(got.replies);
        }
        if let Some(i) = actions_watcher_idx
            && pollfds[i].revents & libc::POLLIN != 0
        {
            service.on_actions_changed(log);
        }
        if let Some(i) = fulcrum_wayland_idx
            && pollfds[i].revents & (libc::POLLIN | libc::POLLOUT | libc::POLLRDHUP | libc::POLLHUP | libc::POLLERR)
                != 0
        {
            let got = service.frames_on_fulcrum_wayland_readable();
            effects.broadcasts.extend(got.broadcasts);
            effects.replies.extend(got.replies);
        }
        if pollfds[wait_fd_start..wait_fd_end]
            .iter()
            .any(|pfd| pfd.revents & (libc::POLLIN | libc::POLLRDHUP | libc::POLLHUP | libc::POLLERR) != 0)
        {
            let got = service.frames_on_wait_fds_ready();
            effects.broadcasts.extend(got.broadcasts);
            effects.replies.extend(got.replies);
        }
        if let Some(i) = tree_bridge_idx
            && pollfds[i].revents & libc::POLLIN != 0
        {
            service.on_tree_bridge_ready();
        }
        if let Some(i) = capture_worker_idx
            && pollfds[i].revents & libc::POLLIN != 0
        {
            let got = service.frames_on_capture_ready(log);
            effects.broadcasts.extend(got.broadcasts);
            effects.replies.extend(got.replies);
        }
        deliver(
            &effects.replies,
            &effects.broadcasts,
            &mut peers,
            &keep,
            log,
            &mut service,
        );
        let mut broadcasts: Vec<Broadcast> = Vec::new();

        // Flush broadcasts after each peer so subsequent peers resuming a thread do not see duplicate turn events.
        for (idx, pfd) in pollfds[peer_start..peer_start + existing_len].iter().enumerate() {
            let revents = pfd.revents;
            let peer = &mut peers[idx];
            if !keep[idx] || (revents == 0 && !peer.is_held() && !peer.is_lost()) {
                continue;
            }
            broadcasts.clear();
            let mut alive = !peer.is_lost();
            if alive && revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 && peer.wants_read() {
                let (still_alive, peer_broadcasts) = peer.on_readable(&mut service, log);
                alive = still_alive;
                broadcasts.extend(peer_broadcasts);
            }
            if alive && (revents & libc::POLLOUT != 0) && peer.wants_write() {
                alive = peer.on_writable();
            }
            // Defer held requests when broadcasts are queued so watchers receive them before the next dispatch.
            if alive && broadcasts.is_empty() && peer.is_held() {
                broadcasts.extend(peer.dispatch(&mut service, log));
                alive = peer.on_writable();
            }
            if revents & (libc::POLLERR | libc::POLLNVAL) != 0 {
                alive = false;
            }
            if revents & libc::POLLHUP != 0 && !peer.wants_read() {
                alive = false;
            }
            if !alive && !peer.is_parting() {
                broadcasts.extend(peer.finish_requests(&mut service, log));
                service.on_peer_gone(peer.id());
                peer.on_gone(log);
                alive = peer.will_part() && peer.part(&closed_for_falling_behind(peer), service.next_event_seq());
            }
            keep[idx] = alive;
            let extra_replies = service.take_reply_frames();
            deliver(&extra_replies, &broadcasts, &mut peers, &keep, log, &mut service);
        }

        let mut iter = keep.into_iter();
        peers.retain(|_| iter.next().unwrap_or(true));
    };

    drop(cleanup);
    service.cancel_integrations();
    peers.clear();
    drop(tool_listener);
    drop(surface_listener);
    drop(person_listener);
    let _ = std::fs::remove_file(&tool_socket);
    let _ = std::fs::remove_file(&options.surface_socket);
    let _ = std::fs::remove_file(&options.person_socket);
    service.shutdown(log)?;
    let _ = std::fs::remove_file(&marker);
    let _ = log.write(Event::Stop, sys::signal_name(stop_sig));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::lever::{TurnOrigin, WaitMessage};
    use serde_json::{Value, json};

    fn saved_worker_after_move(state: &Path, log: &mut Log) -> (Store, PathBuf, PathBuf) {
        use std::fs;

        let path = database_in(state);
        let store = Store::open(&path, 1).unwrap();
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(
            "INSERT INTO projects(id,name) VALUES ('book','Book'),('trip','Trip');
             INSERT INTO threads(id,harness_instance,harness_name,mode,project_id,project_state,title,cwd,created_at,updated_at)
             VALUES ('writer','fake','Example','ask-first','trip','chosen','Draft','/tmp',1,2);",
        ).unwrap();
        let root = state.join("groups");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("cgroup.procs"), "").unwrap();
        let mut before = CgroupManager::init(root.clone(), log);
        let leaf = before.prepare_work("writer", Some("book"), None).unwrap().unwrap();
        store
            .save_group("writer", before.saved_group("writer").as_ref())
            .unwrap();
        for dir in [leaf.as_path(), leaf.parent().unwrap()] {
            fs::write(dir.join("cgroup.events"), "populated 1\n").unwrap();
        }
        fs::write(leaf.join("cgroup.kill"), "").unwrap();
        let action = leaf.join("project-action");
        fs::create_dir(&action).unwrap();
        fs::write(action.join("cgroup.kill"), "").unwrap();
        fs::write(action.join("cgroup.events"), "populated 1\n").unwrap();
        drop(before);
        (store, root, leaf)
    }

    #[test]
    fn project_budgets_restart_recovers_existing_workers_when_the_placement_probe_fails() {
        let state = tempfile::tempdir().unwrap();
        let mut log = Log::open(state.path().join("lever.log")).unwrap();
        let (store, root, leaf) = saved_worker_after_move(state.path(), &mut log);
        let probe = root.join("threads").join(format!(".probe-{}", std::process::id()));
        std::fs::write(probe, "").unwrap();
        let mut groups = recover_control_groups(&store, root, &mut log).unwrap();
        assert!(groups.prepare_work("reader", Some("trip"), None).unwrap().is_none());
        assert!(groups.prepare_work("writer", Some("trip"), None).is_err());
        assert_eq!(groups.placed_project("writer"), Some("book"));
        assert_eq!(groups.thread_dir("writer").as_ref(), Some(&leaf));
        assert!(groups.retired("writer"));
        assert!(groups.project_action_running("writer"));
        assert_eq!(std::fs::read(leaf.join("project-action/cgroup.kill")).unwrap(), b"1\n");
    }

    #[test]
    fn project_budgets_restart_blocks_only_saved_owners_when_the_root_is_unavailable() {
        let state = tempfile::tempdir().unwrap();
        let mut log = Log::open(state.path().join("lever.log")).unwrap();
        let (store, root, leaf) = saved_worker_after_move(state.path(), &mut log);
        let mut groups = recover_control_groups(&store, root.join("missing"), &mut log).unwrap();
        assert!(groups.prepare_work("reader", Some("trip"), None).unwrap().is_none());
        assert!(groups.prepare_work("writer", Some("trip"), None).is_err());
        assert!(groups.thread_dir("writer").is_none());
        assert!(groups.project_action_running("writer"));
        assert!(!groups.project_action_idle("writer"));
        assert_eq!(std::fs::read(leaf.join("project-action/cgroup.kill")).unwrap(), b"");
        let mut recovered = recover_control_groups(&store, root, &mut log).unwrap();
        assert!(recovered.prepare_work("writer", Some("trip"), None).is_err());
        assert_eq!(recovered.thread_dir("writer"), Some(leaf));
    }

    #[test]
    fn project_budgets_restart_retries_a_vacancy_that_failed_to_commit() {
        for replaced in [false, true] {
            let state = tempfile::tempdir().unwrap();
            let mut log = Log::open(state.path().join("lever.log")).unwrap();
            let (store, root, leaf) = saved_worker_after_move(state.path(), &mut log);
            let project = leaf.parent().unwrap();
            std::fs::rename(&leaf, state.path().join("prior")).unwrap();
            let db = rusqlite::Connection::open(database_in(state.path())).unwrap();
            db.execute_batch(
                "CREATE TRIGGER refuse_vacancy BEFORE INSERT ON meta
                WHEN NEW.key='process_group:writer' BEGIN SELECT RAISE(ABORT,'full'); END;",
            )
            .unwrap();
            let mut groups = recover_control_groups(&store, root.clone(), &mut log).unwrap();
            assert!(groups.copy_in_use("writer", None, &[]));
            db.execute_batch("DROP TRIGGER refuse_vacancy").unwrap();
            groups.confirm_vacancies(|owner, group| store.save_vacant_group(owner, group));
            assert!(!groups.copy_in_use("writer", None, &[]));
            let restart = if replaced {
                std::fs::rename(project, state.path().join("prior-project")).unwrap();
                std::fs::create_dir(project).unwrap();
                root
            } else {
                root.join("missing")
            };
            let groups = recover_control_groups(&store, restart, &mut log).unwrap();
            assert!(!groups.copy_in_use("writer", None, &[]));
        }
    }

    #[test]
    fn recovery_commit_failure_keeps_a_standalone_copy_reserved_until_release() {
        let state = tempfile::tempdir().unwrap();
        let mut log = Log::open(state.path().join("lever.log")).unwrap();
        let (store, root, _leaf) = saved_worker_after_move(state.path(), &mut log);
        let mut before = CgroupManager::init(root.clone(), &mut log);
        let action = before.action_dir("trip", None, "a-run", Some("draft"), None).unwrap();
        store.save_group("a-run", before.saved_group("a-run").as_ref()).unwrap();
        drop(action);
        drop(before);
        let db = rusqlite::Connection::open(database_in(state.path())).unwrap();
        db.execute_batch(
            "CREATE TRIGGER refuse_delete BEFORE DELETE ON meta
            WHEN OLD.key='process_group:a-run' BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
        let mut groups = recover_control_groups(&store, root.clone(), &mut log).unwrap();
        let immediate = groups.action_uses_copy("trip", "draft");
        db.execute_batch("DROP TRIGGER refuse_delete").unwrap();
        groups.confirm_vacancies(|owner, group| store.save_vacant_group(owner, group));
        groups.release_drained_copies(|owner, copy, kind| store.release_group_copy(owner, copy, kind));
        let still_in_db = store.saved_groups().unwrap().contains_key("a-run");
        let after_restart_no_access = recover_control_groups(&store, root.join("missing"), &mut log)
            .unwrap()
            .action_uses_copy("trip", "draft");
        assert!(immediate);
        assert!(!still_in_db);
        assert!(!after_restart_no_access);
    }

    #[test]
    fn recovery_commit_failure_keeps_a_thread_copy_reserved_until_release() {
        for (interrupted, sibling) in [(false, false), (false, true), (true, false), (true, true)] {
            let state = tempfile::tempdir().unwrap();
            let mut log = Log::open(state.path().join("lever.log")).unwrap();
            let (store, root, leaf) = saved_worker_after_move(state.path(), &mut log);
            std::fs::remove_dir_all(leaf.join("project-action")).unwrap();
            if !sibling {
                std::fs::write(leaf.join("cgroup.events"), "populated 0\n").unwrap();
            }
            let db = rusqlite::Connection::open(database_in(state.path())).unwrap();
            if interrupted {
                db.execute(
                    "UPDATE meta SET value=json_set(value,'$.recovering',1) WHERE key='process_group:writer'",
                    [],
                )
                .unwrap();
            }
            db.execute_batch(
                "UPDATE meta SET value=json_set(value,'$.copy','draft') WHERE key='process_group:writer';
                 CREATE TRIGGER refuse_save BEFORE INSERT ON meta
                 WHEN NEW.key='process_group:writer' BEGIN SELECT RAISE(ABORT,'full'); END;",
            )
            .unwrap();
            let mut groups = recover_control_groups(&store, root.clone(), &mut log).unwrap();
            let immediate = groups.action_uses_copy("book", "draft");
            db.execute_batch("DROP TRIGGER refuse_save").unwrap();
            groups.confirm_vacancies(|owner, group| store.save_vacant_group(owner, group));
            groups.release_drained_copies(|owner, copy, kind| store.release_group_copy(owner, copy, kind));
            assert!(!groups.action_uses_copy("book", "draft"));
            let saved_json = serde_json::to_value(&store.saved_groups().unwrap()["writer"]).unwrap();
            let after_restart_no_access = recover_control_groups(&store, root.join("missing"), &mut log)
                .unwrap()
                .action_uses_copy("book", "draft");
            assert!(immediate, "interrupted={interrupted}, sibling={sibling}");
            assert!(saved_json["copy"].is_null(), "{saved_json}");
            if sibling {
                assert_eq!(saved_json["absent"], interrupted, "{saved_json}");
            }
            assert!(!after_restart_no_access);
        }
    }

    #[test]
    fn project_budgets_a_failed_recovery_marker_cannot_move_a_populated_thread_to_a_new_group() {
        use std::fs;

        let state = tempfile::tempdir().unwrap();
        let mut log = Log::open(state.path().join("lever.log")).unwrap();
        let (store, root, leaf) = saved_worker_after_move(state.path(), &mut log);
        let db = rusqlite::Connection::open(database_in(state.path())).unwrap();
        let action = leaf.join("project-action");
        db.execute_batch(
            "CREATE TRIGGER skip_marker BEFORE UPDATE ON meta WHEN NEW.key='process_group:writer'
             BEGIN SELECT RAISE(ABORT,'full'); END;
             CREATE TRIGGER skip_replacement BEFORE INSERT ON meta WHEN NEW.key='process_group:writer'
             BEGIN SELECT RAISE(IGNORE); END;",
        )
        .unwrap();
        assert!(recover_control_groups(&store, root.clone(), &mut log).is_err());
        assert_eq!(fs::read(action.join("cgroup.kill")).unwrap(), b"");
        db.execute_batch("DROP TRIGGER skip_replacement").unwrap();
        let mut groups = recover_control_groups(&store, root.clone(), &mut log).unwrap();
        assert!(groups.prepare_work("writer", Some("trip"), None).is_err());
        assert_eq!(groups.placed_project("writer"), Some("book"));
        assert_eq!(groups.thread_dir("writer").as_ref(), Some(&leaf));
        assert!(!groups.project_action_idle("writer"));
        assert!(groups.project_action_running("writer"));
        assert_eq!(fs::read(action.join("cgroup.kill")).unwrap(), b"1\n");
        assert!(groups.retired("writer"));
        assert!(!root.join("threads/.projects/trip/writer").exists());
        drop(groups);
        db.execute_batch("DROP TRIGGER skip_marker").unwrap();
        let mut recovered = recover_control_groups(&store, root.clone(), &mut log).unwrap();
        assert_eq!(recovered.placed_project("writer"), Some("book"));
        assert_eq!(recovered.thread_dir("writer").as_ref(), Some(&leaf));
        assert!(recovered.prepare_work("writer", Some("trip"), None).is_err());
        assert_eq!(fs::read(leaf.join("cgroup.kill")).unwrap(), b"");
        fs::write(action.join("cgroup.events"), "populated 0\n").unwrap();
        fs::write(leaf.join("cgroup.events"), "populated 0\n").unwrap();
        assert!(recovered.project_action_idle("writer"));
        assert!(!recovered.project_action_running("writer"));
        assert_eq!(
            recovered.prepare_work("writer", Some("trip"), None).unwrap(),
            Some(root.join("threads/.projects/trip/writer"))
        );
    }

    #[test]
    fn a_state_lock_let_go_while_lever_waits_is_taken() {
        let state = Path::new("/tmp").join(format!("lever-lock-freed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state);
        std::fs::create_dir_all(&state).unwrap();
        let held = sys::lock_exclusive(&state.join("lock")).unwrap();
        let mut waits = 0;
        let taken = lock_state_while(&state, || {
            waits += 1;
            held.unlock().unwrap();
            true
        });
        assert!(taken.is_ok(), "{taken:?}");
        assert_eq!(waits, 1);
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn a_state_lock_still_held_after_the_wait_is_refused() {
        let state = Path::new("/tmp").join(format!("lever-lock-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state);
        std::fs::create_dir_all(&state).unwrap();
        let _held = sys::lock_exclusive(&state.join("lock")).unwrap();
        let refused = lock_state_while(&state, || false).unwrap_err();
        assert_eq!(
            refused,
            format!(
                "another Lever is running on {}, so this one leaves its sockets and state alone",
                state.display()
            )
        );
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn a_peer_still_to_read_why_it_was_closed_makes_room_for_a_new_connection() {
        use std::os::unix::fs::MetadataExt;
        use std::os::unix::net::UnixStream;

        let base = Path::new("/tmp").join(format!("lever-parting-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let mut log = Log::open(base.join("lever.log")).unwrap();
        let channel = Channel {
            peer: "person",
            whose: "person",
            uid: std::fs::metadata(&base).unwrap().uid(),
            is_person: true,
            is_tool: false,
        };
        let listener = UnixListener::bind(base.join("person")).unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut clients = Vec::new();
        let mut peers: Vec<Peer> = (0..MAX_PEERS as u64)
            .map(|id| {
                let (server, client) = UnixStream::pair().unwrap();
                server.set_nonblocking(true).unwrap();
                clients.push(client);
                Peer::new(id, server, channel)
            })
            .collect();
        let mut next_peer_id = MAX_PEERS as u64;

        clients.push(UnixStream::connect(base.join("person")).unwrap());
        accept_pending(&listener, channel, &mut peers, &mut next_peer_id, &mut log);
        assert_eq!(peers.len(), MAX_PEERS, "no peer is parting, so the new one is refused");

        let event = EventFrame::from(WireEvent::Text {
            thread: "t-1".to_string(),
            turn: 1,
            text: "y".repeat(1024 * 1024),
        });
        let parting = &mut peers[0];
        while parting.keeps_up(&mut log) {
            parting.queue_event(&event, 1);
            assert!(parting.on_writable());
        }
        assert!(parting.part(&closed_for_falling_behind(parting), 2));

        clients.push(UnixStream::connect(base.join("person")).unwrap());
        accept_pending(&listener, channel, &mut peers, &mut next_peer_id, &mut log);
        assert_eq!(peers.len(), MAX_PEERS + 1, "the new peer is taken");
        assert!(peers[0].gave_way(), "the parting peer made room for it");
        assert!(peers[1..].iter().all(|peer| !peer.gave_way()));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_closed_frame_names_threads_and_no_other_subscription() {
        for other in [
            service::THREAD_LIST_SUBSCRIPTION,
            service::DRAWER_LIST_SUBSCRIPTION,
            "*activity",
            "*waits",
            "@projects",
        ] {
            assert!(!service::names_a_thread(other), "{other}");
        }
        assert!(service::names_a_thread("t-01a2b3c4d5e6"));
    }

    #[test]
    fn only_the_drawer_gets_request_links_when_watchers_catch_up() {
        let event = |kind, id| {
            let event: WireEvent = serde_json::from_value(json!({
                "event":kind, "threads":[{"thread":id,"waiting":true}]
            }))
            .unwrap();
            Ok(Some(event.into()))
        };
        let mut lists = ListUpdates {
            changes: event("thread-changes", "changed"),
            snapshot: event("threads", "all"),
            drawer_changes: None,
            drawer_snapshot: None,
        };
        let mut decorated = 0;
        for drawer in [false, true, false, true] {
            for (missed, id) in [(Some(MissedList { finished: true }), "all"), (None, "changed")] {
                let event = lists
                    .for_watcher(missed, drawer, |threads| {
                        decorated += 1;
                        threads[0].pending.push(
                            serde_json::from_value(json!({
                                "link":{"thread":id,"turn":1,"request":"ask"},"title":"Continue?"
                            }))
                            .unwrap(),
                        );
                        Ok(())
                    })
                    .unwrap()
                    .unwrap();
                let frame = json!(event);
                let row = &frame["threads"][0];
                assert_eq!(row["thread"], id);
                if drawer {
                    assert_eq!(row["pending"][0]["link"]["thread"], id);
                } else {
                    assert!(row.get("pending").is_none());
                }
            }
        }
        assert_eq!(decorated, 2);
    }

    #[test]
    fn the_thread_list_tracks_events_that_can_change_it_and_says_when_work_finished() {
        fn event(frame: Value) -> EventFrame {
            let event: WireEvent = serde_json::from_value(frame).unwrap();
            assert_ne!(event, WireEvent::Unknown, "the wire contract names this event");
            event.into()
        }
        fn of_turn(name: &str) -> EventFrame {
            event(json!({ "event": name, "thread": "t-1", "turn": 1 }))
        }
        fn subagent(state: &str) -> EventFrame {
            event(json!({ "event": "subagent", "thread": "t-1", "turn": 1, "subagent": "s-1", "state": state }))
        }
        let from_a_wait = EventFrame::WaitMessage(Box::new(WaitMessage {
            thread: "t-1".to_string(),
            turn: 1,
            text: "hello".to_string(),
            origin: TurnOrigin::Wait,
            wait: "w-1".to_string(),
        }));

        for (frame, changes, finishes) in [
            (of_turn("done"), true, true),
            (of_turn("stopped"), true, true),
            (of_turn("failed"), true, true),
            (of_turn("interrupted"), true, true),
            (subagent("done"), true, true),
            (subagent("stopped"), true, true),
            (subagent("failed"), true, true),
            (subagent("interrupted"), true, true),
            (subagent("working"), true, false),
            (
                event(json!({ "event": "message", "thread": "t-1", "turn": 1, "text": "hello" })),
                true,
                false,
            ),
            (from_a_wait, true, false),
            (
                event(json!({"event":"queued","thread":"t-1","turn":1,"queued":"q-1","text":"Soon","state":"queued"})),
                true,
                false,
            ),
            (event(json!({"event":"projects","projects":[]})), true, false),
            (
                event(json!({"event":"goals-changed","version":1,"project":"p-1","thread":"t-1"})),
                true,
                false,
            ),
            (
                event(json!({ "event": "request", "thread": "t-1", "turn": 1, "request": "r-1" })),
                true,
                false,
            ),
            (
                event(
                    json!({ "event": "share-request", "thread": "t-1", "turn": 1, "request": "r-1", "kind": "clipboard" }),
                ),
                true,
                false,
            ),
            (
                event(json!({ "event": "thread-updated", "thread": "t-1" })),
                true,
                false,
            ),
            (event(json!({ "event": "archived", "thread": "t-1" })), true, false),
            (event(json!({ "event": "deleted", "thread": "t-1" })), true, false),
            (
                event(json!({ "event": "text", "thread": "t-1", "turn": 1, "text": "hello" })),
                false,
                false,
            ),
            (event(json!({ "event": "instances" })), true, false),
            (event(json!({ "event": "activity" })), false, false),
        ] {
            assert_eq!(changes_thread_list(&frame), changes, "{frame:?}");
            assert_eq!(finishes_work(&frame), finishes, "{frame:?}");
        }
    }

    #[test]
    fn tool_socket_is_always_absolute_and_falls_back_when_state_path_is_long() {
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let base = Path::new("/tmp").join(format!("lever-toolsock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let _cleanup = Cleanup(base.clone());
        let short_state = base.join("s");
        let sock_dir = base.join("r");
        std::fs::create_dir_all(&short_state).unwrap();
        std::fs::create_dir_all(&sock_dir).unwrap();
        let person_sock = sock_dir.join("p.sock");
        let surface_sock = sock_dir.join("u.sock");

        let pid_name = format!("lever-tools-{}.sock", std::process::id());
        let canon_short = std::fs::canonicalize(&short_state).unwrap();
        let canon_sock = std::fs::canonicalize(&sock_dir).unwrap();

        let cwd = std::env::current_dir().unwrap();
        let rel = if let Ok(r) = short_state.strip_prefix(&cwd) {
            r.to_path_buf()
        } else {
            let mut back = PathBuf::new();
            for _ in cwd.components().skip(1) {
                back.push("..");
            }
            back.join(short_state.strip_prefix("/").unwrap())
        };
        assert!(rel.is_relative());
        let (resolved_rel, rel_listener) = bind_tool_socket(&rel, &person_sock, &surface_sock, None).unwrap();
        assert!(resolved_rel.is_absolute(), "{}", resolved_rel.display());
        assert_eq!(resolved_rel, canon_short.join("tools.sock"));

        let (resolved_live_state, live_state_listener) =
            bind_tool_socket(&short_state, &person_sock, &surface_sock, None).unwrap();
        assert_eq!(resolved_live_state, canon_short.join(&pid_name));
        assert!(std::os::unix::net::UnixStream::connect(&resolved_rel).is_ok());
        drop(live_state_listener);
        let _ = std::fs::remove_file(&resolved_live_state);

        drop(rel_listener);
        let (resolved_existing_sock, existing_sock_listener) =
            bind_tool_socket(&short_state, &person_sock, &surface_sock, None).unwrap();
        assert_eq!(resolved_existing_sock, canon_short.join(&pid_name));
        assert!(std::fs::symlink_metadata(&resolved_rel).is_ok());
        drop(existing_sock_listener);
        let _ = std::fs::remove_file(&resolved_existing_sock);
        let _ = std::fs::remove_file(&resolved_rel);

        let state_file = short_state.join("tools.sock");
        std::fs::write(&state_file, b"keep-me").unwrap();
        let (resolved_file_state, file_state_listener) =
            bind_tool_socket(&short_state, &person_sock, &surface_sock, None).unwrap();
        assert_eq!(resolved_file_state, canon_short.join(&pid_name));
        assert_eq!(std::fs::read(&state_file).unwrap(), b"keep-me");
        drop(file_state_listener);
        let _ = std::fs::remove_file(&resolved_file_state);
        let _ = std::fs::remove_file(&state_file);

        let colliding_surface = short_state.join("tools.sock");
        let (resolved_no_collide_surface, l1) =
            bind_tool_socket(&short_state, &person_sock, &colliding_surface, None).unwrap();
        assert_eq!(resolved_no_collide_surface, canon_short.join(&pid_name));
        drop(l1);
        let _ = std::fs::remove_file(&resolved_no_collide_surface);

        let (resolved_no_collide_fulcrum, l2) =
            bind_tool_socket(&short_state, &person_sock, &surface_sock, Some(&colliding_surface)).unwrap();
        assert_eq!(resolved_no_collide_fulcrum, canon_short.join(&pid_name));
        drop(l2);
        let _ = std::fs::remove_file(&resolved_no_collide_fulcrum);

        let long_state = base.join("a".repeat(40)).join("b".repeat(40)).join("c".repeat(40));
        std::fs::create_dir_all(&long_state).unwrap();
        let (resolved_long, long_listener) = bind_tool_socket(&long_state, &person_sock, &surface_sock, None).unwrap();
        assert!(resolved_long.is_absolute(), "{}", resolved_long.display());
        assert!(
            resolved_long.as_os_str().as_encoded_bytes().len() <= MAX_UNIX_SOCKET_PATH,
            "too long: {}",
            resolved_long.display()
        );
        assert_eq!(resolved_long, canon_sock.join(&pid_name));
        drop(long_listener);
        let _ = std::fs::remove_file(&resolved_long);

        let unrelated_path = sock_dir.join("tools.sock");
        let unrelated_listener = UnixListener::bind(&unrelated_path).unwrap();
        let pid_blocker = sock_dir.join(&pid_name);
        std::fs::write(&pid_blocker, b"do-not-remove").unwrap();
        let (resolved_occupied, occupied_listener) =
            bind_tool_socket(&long_state, &person_sock, &surface_sock, None).unwrap();
        assert_eq!(resolved_occupied.parent().unwrap(), canon_sock);
        assert_ne!(resolved_occupied, canon_sock.join("tools.sock"));
        assert_ne!(resolved_occupied, canon_sock.join(&pid_name));
        assert_ne!(resolved_occupied, canon_sock.join("p.sock"));
        assert!(std::os::unix::net::UnixStream::connect(&unrelated_path).is_ok());
        assert_eq!(std::fs::read(&pid_blocker).unwrap(), b"do-not-remove");
        drop(occupied_listener);
        drop(unrelated_listener);

        let canon_base = std::fs::canonicalize(&base).unwrap();
        let pad_len = 93usize.saturating_sub(canon_base.as_os_str().as_encoded_bytes().len() + 1);
        let tight_dir = canon_base.join("d".repeat(pad_len));
        std::fs::create_dir_all(&tight_dir).unwrap();
        assert_eq!(tight_dir.as_os_str().as_encoded_bytes().len(), 93);
        let tight_person = tight_dir.join("p");
        let tight_occupied = tight_dir.join("tools.sock");
        let tight_unrelated = UnixListener::bind(&tight_occupied).unwrap();
        let (resolved_tight, tight_listener) =
            bind_tool_socket(&long_state, &tight_person, &surface_sock, None).unwrap();
        assert_eq!(resolved_tight.parent().unwrap(), tight_dir);
        assert!(
            resolved_tight.as_os_str().as_encoded_bytes().len() <= MAX_UNIX_SOCKET_PATH,
            "too long: {}",
            resolved_tight.display()
        );
        assert_ne!(resolved_tight, tight_occupied);
        assert_ne!(resolved_tight, tight_person);
        assert!(std::os::unix::net::UnixStream::connect(&tight_occupied).is_ok());
        drop(tight_listener);
        drop(tight_unrelated);
    }

    #[test]
    fn sized_unique_socket_name_fits_every_valid_budget() {
        for avail in 2..=64 {
            let name = sized_unique_socket_name(123_456, "deadbeef", avail);
            assert!(name.len() <= avail, "avail={avail}, name={name}");
        }
    }

    #[test]
    fn recovered_sibling_keeps_its_verified_placement_after_copy_retry() {
        for (copy, refusal) in [(true, false), (false, true), (true, true)] {
            let state = tempfile::tempdir().unwrap();
            let mut log = Log::open(state.path().join("lever.log")).unwrap();
            let (store, root, leaf) = saved_worker_after_move(state.path(), &mut log);
            std::fs::write(leaf.join("project-action/cgroup.events"), "populated 0\n").unwrap();
            let db = rusqlite::Connection::open(database_in(state.path())).unwrap();
            db.execute("UPDATE threads SET project_id='book' WHERE id='writer'", [])
                .unwrap();
            if copy {
                db.execute(
                    "UPDATE meta SET value=json_set(value,'$.copy','draft') WHERE key='process_group:writer'",
                    [],
                )
                .unwrap();
            }
            if refusal {
                db.execute_batch("CREATE TRIGGER refuse_save BEFORE INSERT ON meta WHEN NEW.key='process_group:writer' BEGIN SELECT RAISE(ABORT,'full'); END;").unwrap();
            }
            let mut groups = recover_control_groups(&store, root.clone(), &mut log).unwrap();
            if refusal {
                db.execute_batch("DROP TRIGGER refuse_save").unwrap();
            }
            groups.confirm_vacancies(|owner, group| store.save_vacant_group(owner, group));
            groups.release_drained_copies(|owner, copy, kind| store.release_group_copy(owner, copy, kind));
            assert!(!groups.action_uses_copy("book", "draft"));
            assert!(groups.retired("writer"));
            assert!(groups.group_draining("writer"));
            if copy {
                let mut restarted = recover_control_groups(&store, root, &mut log).unwrap();
                assert_eq!(restarted.thread_dir("writer").as_ref(), Some(&leaf));
                assert_eq!(
                    restarted.prepare_work("writer", Some("book"), None).unwrap().as_ref(),
                    Some(&leaf)
                );
            }
            let action = groups.project_action_running("writer");
            let known = groups.thread_dir("writer").as_ref() == Some(&leaf);
            let ready = groups.prepare_work("writer", Some("book"), None);
            assert!(
                !action && known && ready.is_ok(),
                "copy={copy}, refusal={refusal}, action={action}, known={known}, ready={ready:?}"
            );
        }
    }
}
