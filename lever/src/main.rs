//! Lever (`crowbar-lever`): the CrowbarOS service that runs from boot as the
//! person, answers the shell on its surface socket and the person's clients on
//! its person socket, drives harnesses over ACP or Claude Code stream-json, and
//! keeps the record of every thread in the person's home.

#![deny(unsafe_code)]

use crowbar_lever::cgroup::{CgroupManager, DEFAULT_CGROUP_DIR};
use crowbar_lever::channel::{Broadcast, Channel, Effects, EventFrame, Peer, PeerReply};
use crowbar_lever::factory::ProductionHarnessFactory;
use crowbar_lever::keyring::{Keyring, KeyringSignal, SecretServiceKeyring};
use crowbar_lever::log::{Event, Log};
use crowbar_lever::mcp;
use crowbar_lever::probe::SystemInstanceProber;
use crowbar_lever::service::{
    self, DEFAULT_DISCOVERY_DEBOUNCE, DEFAULT_IDLE_TIMEOUT, DEFAULT_STOP_TIMEOUT, DEFAULT_WAKE_QUIET, HarnessKey,
    Service, unix_now,
};
use crowbar_lever::settings::{self, SettingsManager};
use crowbar_lever::store::Store;
use crowbar_lever::sys::{self, SignalPipe};
use crowbar_lever::version::LEVER_VERSION;
use crowbar_protocol::lever::Event as WireEvent;
use crowbar_protocol::lever::SubagentState;
use std::fs::OpenOptions;
use std::io::{ErrorKind, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

/// Most connections Lever keeps open on one socket. Each socket has its own
/// count, so the person's clients cannot use up the shell's.
const MAX_PEERS: usize = 64;
/// Most connections Lever takes from one socket in one wake, so a peer that
/// never stops connecting cannot hold the others and a stop signal back.
const MAX_ACCEPTS: usize = 32;

const USAGE: &str = "usage: crowbar-lever \
  --state <dir> \
  --surface-socket <path> --shell-uid <uid> \
  --person-socket <path> --person-uid <uid> \
  [--settings <path>] \
  [--fulcrum-wayland-socket <path>] \
  [--cgroup-dir <path>] [--services-report <path>] [--thread-files <dir>] \
  [--idle-timeout-ms <ms>] [--stop-timeout-ms <ms>] [--wake-quiet-ms <ms>] [--discovery-debounce-ms <ms>] [--discovery-timeout-ms <ms>]";

struct Options {
    state: PathBuf,
    surface_socket: PathBuf,
    shell_uid: u32,
    person_socket: PathBuf,
    person_uid: u32,
    settings: Option<PathBuf>,
    fulcrum_wayland_socket: Option<PathBuf>,
    cgroup_dir: PathBuf,
    services_report: Option<PathBuf>,
    thread_files: Option<PathBuf>,
    idle_timeout: Duration,
    stop_timeout: Duration,
    wake_quiet: Duration,
    discovery_debounce: Duration,
    discovery_timeout: Option<Duration>,
}

fn parse_options(args: &[String]) -> Option<Options> {
    let mut state = None;
    let mut surface_socket = None;
    let mut shell_uid = None;
    let mut person_socket = None;
    let mut person_uid = None;
    let mut settings = None;
    let mut fulcrum_wayland_socket = None;
    let mut cgroup_dir = None;
    let mut services_report = None;
    let mut thread_files = None;
    let mut idle_timeout = None;
    let mut stop_timeout = None;
    let mut wake_quiet = None;
    let mut discovery_debounce = None;
    let mut discovery_timeout = None;

    let mut iter = args.iter();
    while let Some(flag) = iter.next() {
        let value = iter.next()?;
        if value.is_empty() {
            return None;
        }
        match flag.as_str() {
            "--state" if state.is_none() => state = Some(PathBuf::from(value)),
            "--surface-socket" if surface_socket.is_none() => surface_socket = Some(PathBuf::from(value)),
            "--shell-uid" if shell_uid.is_none() => shell_uid = Some(value.parse::<u32>().ok()?),
            "--person-socket" if person_socket.is_none() => person_socket = Some(PathBuf::from(value)),
            "--person-uid" if person_uid.is_none() => person_uid = Some(value.parse::<u32>().ok()?),
            "--settings" if settings.is_none() => settings = Some(PathBuf::from(value)),
            "--fulcrum-wayland-socket" if fulcrum_wayland_socket.is_none() => {
                fulcrum_wayland_socket = Some(PathBuf::from(value));
            }
            "--cgroup-dir" if cgroup_dir.is_none() => cgroup_dir = Some(PathBuf::from(value)),
            "--services-report" if services_report.is_none() => services_report = Some(PathBuf::from(value)),
            "--thread-files" if thread_files.is_none() => thread_files = Some(PathBuf::from(value)),
            "--stop-timeout-ms" if stop_timeout.is_none() => {
                stop_timeout = Some(Duration::from_millis(value.parse::<u64>().ok()?));
            }
            "--idle-timeout-ms" if idle_timeout.is_none() => {
                idle_timeout = Some(Duration::from_millis(value.parse::<u64>().ok()?));
            }
            "--wake-quiet-ms" if wake_quiet.is_none() => {
                wake_quiet = Some(Duration::from_millis(value.parse::<u64>().ok()?));
            }
            "--discovery-debounce-ms" if discovery_debounce.is_none() => {
                discovery_debounce = Some(Duration::from_millis(value.parse::<u64>().ok()?));
            }
            "--discovery-timeout-ms" if discovery_timeout.is_none() => {
                discovery_timeout = Some(Duration::from_millis(value.parse::<u64>().ok()?));
            }
            _ => return None,
        }
    }

    Some(Options {
        state: state?,
        surface_socket: surface_socket?,
        shell_uid: shell_uid?,
        person_socket: person_socket?,
        person_uid: person_uid?,
        settings,
        fulcrum_wayland_socket,
        cgroup_dir: cgroup_dir.unwrap_or_else(|| PathBuf::from(DEFAULT_CGROUP_DIR)),
        services_report,
        thread_files,
        idle_timeout: idle_timeout.unwrap_or(DEFAULT_IDLE_TIMEOUT),
        stop_timeout: stop_timeout.unwrap_or(DEFAULT_STOP_TIMEOUT),
        wake_quiet: wake_quiet.unwrap_or(DEFAULT_WAKE_QUIET),
        discovery_debounce: discovery_debounce.unwrap_or(DEFAULT_DISCOVERY_DEBOUNCE),
        discovery_timeout,
    })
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
    let mut open = peers.iter().filter(|peer| peer.is_on(channel)).count();
    for _ in 0..MAX_ACCEPTS {
        match listener.accept() {
            Ok((stream, _)) => match sys::peer_uid(&stream) {
                Ok(uid) if uid == channel.uid => {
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

fn deliver_replies(replies: &[PeerReply], peers: &mut [Peer], keep: &[bool], log: &mut Log) {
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
            event,
            WireEvent::Request { .. }
                | WireEvent::ShareRequest { .. }
                | WireEvent::Message { .. }
                | WireEvent::ThreadUpdated { .. }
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
        EventFrame::Event(
            WireEvent::Done { .. }
            | WireEvent::Stopped { .. }
            | WireEvent::Failed { .. }
            | WireEvent::Interrupted { .. },
        ) => true,
        EventFrame::Event(WireEvent::Subagent { subagent, .. }) => {
            matches!(
                subagent.state,
                SubagentState::Done | SubagentState::Stopped | SubagentState::Failed | SubagentState::Interrupted
            )
        }
        _ => false,
    }
}

fn deliver_broadcasts(broadcasts: &[Broadcast], peers: &mut [Peer], keep: &[bool], log: &mut Log, service: &Service) {
    if broadcasts.is_empty() {
        return;
    }
    let list_changed = broadcasts.iter().any(|b| changes_thread_list(&b.message));
    let snapshot = if list_changed && peers.iter().any(|p| p.is_subscribed(service::THREAD_LIST_SUBSCRIPTION)) {
        service.thread_list_event().map(|mut snapshot| {
            if let EventFrame::Event(WireEvent::Threads { finished, .. }) = &mut snapshot {
                *finished = broadcasts.iter().any(|b| finishes_work(&b.message));
            }
            snapshot
        })
    } else {
        None
    };
    for (idx, peer) in peers.iter_mut().enumerate() {
        if !keep[idx] {
            continue;
        }
        let mut queued = false;
        for b in broadcasts {
            if peer.is_subscribed(&b.thread_id) {
                match &b.message {
                    EventFrame::Event(WireEvent::Instances(instances)) if !peer.is_person() => {
                        peer.queue_event(&Service::instances_event_for_surface(instances));
                    }
                    message => peer.queue_event(message),
                }
                queued = true;
            }
        }
        if peer.is_subscribed(service::THREAD_LIST_SUBSCRIPTION)
            && let Some(snapshot) = &snapshot
        {
            peer.queue_event(snapshot);
            queued = true;
        }
        // Defer dropping unwriteable peers to the next loop turn so queued incoming requests run first.
        if queued && !(peer.on_writable() && peer.keeps_up(log)) {
            peer.on_gone(log);
            peer.lose();
        }
    }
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

fn run(options: Options) -> Result<(), String> {
    let started = Instant::now();
    ensure_private_dir(&options.state)?;
    let mut log = Log::open(options.state.join("lever.log")).map_err(|e| format!("could not open log: {e}"))?;

    let result = run_service(options, started, &mut log);
    if let Err(ref err) = result {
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

fn run_service(options: Options, started: Instant, log: &mut Log) -> Result<(), String> {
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

    let store = Store::open(&options.state.join("lever.sqlite"), unix_now())?;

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

    crowbar_lever::service::sweep_stale_captures_dir();
    crowbar_lever::claude::sweep_stale_mcp_configs();
    let cgroups = CgroupManager::init(options.cgroup_dir, log);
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
        options.discovery_debounce,
    );
    if let Some(keyring_signal) = KeyringSignal::spawn_dbus_watcher() {
        service.set_keyring_signal(keyring_signal);
    }
    service.set_cgroups(cgroups);
    if let Some(path) = options.services_report {
        service.set_services_report(path);
    }
    if let Some(dir) = options.thread_files {
        service.set_thread_files(dir);
    }
    // Lazily connect the accessibility-bus tree bridge on Fulcrum's first tree request (#530).
    service.set_tree_bus(Box::new(|events| {
        crowbar_lever::tree::dbus::connect(events)
            .map(|bus| Box::new(bus) as Box<dyn crowbar_lever::tree::bridge::Bus + Send>)
    }));
    if let Some(timeout) = options.discovery_timeout {
        service.set_live_list_timeout(timeout);
    }

    let mut peers: Vec<Peer> = Vec::new();
    let mut next_peer_id: u64 = 1;
    let stop_sig = loop {
        if let Some(sig) = signals.take_signal() {
            break sig;
        }
        let woke = service.frames_on_wake(log);
        let everyone = vec![true; peers.len()];
        deliver_replies(&woke.replies, &mut peers, &everyone, log);
        deliver_broadcasts(&woke.broadcasts, &mut peers, &everyone, log, &service);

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
        // Poll Fulcrum's manager fd (POLLIN | POLLRDHUP) so idle Lever wakes on events or compositor restart.
        let fulcrum_wayland_idx = service.fulcrum_wayland_fd().map(|fd| {
            let i = pollfds.len();
            pollfds.push(libc::pollfd {
                fd,
                events: libc::POLLIN | libc::POLLRDHUP,
                revents: 0,
            });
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
            service.poll_timeout_ms()
        };
        sys::poll(&mut pollfds, timeout_ms).map_err(|e| format!("poll failed: {e}"))?;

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
        let mut effects = Effects::default();
        for (key, i) in harness_stdout {
            let revents = pollfds[i].revents;
            if revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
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
            && pollfds[i].revents & (libc::POLLIN | libc::POLLRDHUP | libc::POLLHUP | libc::POLLERR) != 0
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
        deliver_replies(&effects.replies, &mut peers, &keep, log);
        deliver_broadcasts(&effects.broadcasts, &mut peers, &keep, log, &service);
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
            if !alive {
                broadcasts.extend(peer.finish_requests(&mut service, log));
                service.on_peer_gone(peer.id());
                peer.on_gone(log);
            }
            keep[idx] = alive;
            let extra_replies = service.take_reply_frames();
            deliver_replies(&extra_replies, &mut peers, &keep, log);
            deliver_broadcasts(&broadcasts, &mut peers, &keep, log, &service);
        }

        let mut iter = keep.into_iter();
        peers.retain(|_| iter.next().unwrap_or(true));
    };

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

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("mcp-bridge") && args.len() == 1 {
        if let Err(err) = mcp::run_stdio_bridge() {
            eprintln!("crowbar-lever mcp-bridge: {err}");
            return ExitCode::from(1);
        }
        return ExitCode::SUCCESS;
    }
    if args.first().map(String::as_str) == Some("foot-pipe") {
        let Some(scope) = (args.len() == 2).then(|| args[1].as_str()) else {
            eprintln!("usage: crowbar-lever foot-pipe <visible|scrollback>");
            return ExitCode::from(2);
        };
        if let Err(err) = crowbar_lever::terminal_pipe::run_foot_pipe(scope) {
            eprintln!("crowbar-lever foot-pipe: {err}");
            return ExitCode::from(1);
        }
        return ExitCode::SUCCESS;
    }
    if args.first().map(String::as_str) == Some("tree-driver") {
        let [_, manager, listen] = args.as_slice() else {
            eprintln!("usage: crowbar-lever tree-driver <fulcrum-agent-socket> <listen-socket>");
            return ExitCode::from(2);
        };
        if let Err(err) = crowbar_lever::tree::driver::run(PathBuf::from(manager), Path::new(listen)) {
            eprintln!("crowbar-lever tree-driver: {err}");
            return ExitCode::from(1);
        }
        return ExitCode::SUCCESS;
    }
    let Some(options) = parse_options(&args) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    if let Err(err) = run(options) {
        eprintln!("crowbar-lever: {err}");
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::lever::{TurnOrigin, WaitMessage};
    use serde_json::{Value, json};

    #[test]
    fn the_thread_list_goes_out_again_after_the_events_that_change_it_and_says_when_work_finished() {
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
        let from_a_wait = EventFrame::WaitMessage(WaitMessage {
            thread: "t-1".to_string(),
            turn: 1,
            text: "hello".to_string(),
            context: None,
            origin: TurnOrigin::Wait,
            wait: "w-1".to_string(),
        });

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
            (event(json!({ "event": "instances" })), false, false),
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
    fn parse_options_handles_settings_flag_and_rejects_harness_flags() {
        let base = |extra: &[&str]| -> Vec<String> {
            let mut args: Vec<String> = [
                "--state",
                "/tmp/s",
                "--surface-socket",
                "/tmp/surf",
                "--shell-uid",
                "1000",
                "--person-socket",
                "/tmp/pers",
                "--person-uid",
                "1001",
            ]
            .into_iter()
            .map(String::from)
            .collect();
            args.extend(extra.iter().map(|s| (*s).to_string()));
            args
        };

        let default_opts = parse_options(&base(&[])).unwrap();
        assert_eq!(default_opts.settings, None);

        let custom = parse_options(&base(&["--settings", "/tmp/lever.json"])).unwrap();
        assert_eq!(custom.settings, Some(PathBuf::from("/tmp/lever.json")));
        assert!(parse_options(&base(&["--settings", "/tmp/a.json", "--settings", "/tmp/b.json"])).is_none());

        assert!(parse_options(&base(&["--harness", "/bin/agent"])).is_none());
        assert!(parse_options(&base(&["--harness-name", "OpenCode"])).is_none());
        assert!(parse_options(&base(&["--harness-dialect", "opencode-acp"])).is_none());
        assert!(parse_options(&base(&["--harness-arg", "acp"])).is_none());
        assert!(parse_options(&base(&["--harness-env", "FOO=1"])).is_none());
        assert!(parse_options(&base(&["--harness-watch", "/tmp/w"])).is_none());
    }

    #[test]
    fn parse_options_handles_cgroup_dir_flag() {
        let base = |extra: &[&str]| -> Vec<String> {
            let mut args: Vec<String> = [
                "--state",
                "/tmp/s",
                "--surface-socket",
                "/tmp/surf",
                "--shell-uid",
                "1000",
                "--person-socket",
                "/tmp/pers",
                "--person-uid",
                "1001",
            ]
            .into_iter()
            .map(String::from)
            .collect();
            args.extend(extra.iter().map(|s| (*s).to_string()));
            args
        };

        let default_opts = parse_options(&base(&[])).unwrap();
        assert_eq!(
            default_opts.cgroup_dir,
            PathBuf::from(crowbar_lever::cgroup::DEFAULT_CGROUP_DIR)
        );

        let custom = parse_options(&base(&["--cgroup-dir", "/tmp/my-cg"])).unwrap();
        assert_eq!(custom.cgroup_dir, PathBuf::from("/tmp/my-cg"));

        assert!(parse_options(&base(&["--cgroup-dir", "/tmp/a", "--cgroup-dir", "/tmp/b"])).is_none());

        let wl = parse_options(&base(&[
            "--fulcrum-wayland-socket",
            "/run/crowbar-trusted/agent/wayland",
        ]))
        .unwrap();
        assert_eq!(
            wl.fulcrum_wayland_socket,
            Some(PathBuf::from("/run/crowbar-trusted/agent/wayland"))
        );
        assert!(
            parse_options(&base(&[
                "--fulcrum-wayland-socket",
                "/tmp/a",
                "--fulcrum-wayland-socket",
                "/tmp/b",
            ]))
            .is_none()
        );
    }

    #[test]
    fn sized_unique_socket_name_fits_every_valid_budget() {
        for avail in 2..=64 {
            let name = sized_unique_socket_name(123_456, "deadbeef", avail);
            assert!(name.len() <= avail, "avail={avail}, name={name}");
        }
    }
}
