//! End-to-end integration tests for in-turn event waits against
//! `crowbar-stub-harness` (ADR 0052, #590).

mod common;

use common::*;
use fulcrum_wire::protocol::crowbar_agent_v1::{
    crowbar_agent_context_v1, crowbar_agent_manager_v1, crowbar_agent_op_v1, crowbar_agent_ops_v1,
    crowbar_thread_socket_v1,
};
use fulcrum_wire::protocol::wayland::{wl_callback, wl_display, wl_registry};
use fulcrum_wire::{ArgReader, ArgWriter, Connection, ConnectionError, DynamicNewId, Encode, NewId};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const DISPLAY_ID: u32 = 1;

#[derive(Clone, Debug)]
struct FakeWindow {
    id: String,
    app_id: String,
    title: String,
    workspace: u32,
}

#[derive(Default)]
struct FakeFulcrumState {
    /// Windows visible on every watcher unless filtered by `visible_threads`.
    windows: Vec<(FakeWindow, Option<HashSet<String>>)>,
    /// Generation bumped on every mutation so connected watchers push diffs.
    version: u64,
    /// Thread IDs whose per-thread `crowbar_agent_context_v1` watcher has bound
    /// and completed its initial snapshot.
    bound_thread_watchers: HashSet<String>,
    /// Whether the manager connection bound `crowbar_agent_context_v1`.
    manager_context_bound: bool,
    /// When true, thread sockets omit `crowbar_agent_context_v1` to simulate a
    /// scoped watcher setup failure.
    omit_thread_context: bool,
    /// Count of `crowbar_agent_ops_v1.wait` requests received on thread sockets.
    draw_waits_started: usize,
    /// Count of `crowbar_agent_op_v1.destroy` requests received while a draw wait was parked.
    draw_waits_destroyed: usize,
    /// When true, thread socket connections accept and stall before answering
    /// `wl_display.sync` to simulate a stalled Wayland handshake.
    stall_thread_handshake: bool,
    /// Count of thread socket connections that received `wl_display.sync` while stalled.
    stalled_handshakes: usize,
    /// When true, thread sockets are bound with backlog=1 and `serve_thread_socket`
    /// stops calling `accept()` while `pause_thread_accept` is set.
    small_thread_backlog: bool,
    pause_thread_accept: bool,
    /// When true, a thread socket's accept queue is full before Lever is told
    /// the socket's path, so Lever's first connection to it finds no room.
    fill_new_thread_queues: bool,
    thread_socket_paths: HashMap<String, PathBuf>,
    stop: bool,
}

impl FakeFulcrumState {
    fn open_window(&mut self, win: FakeWindow, visible_threads: Option<HashSet<String>>) {
        self.windows.push((win, visible_threads));
        self.version += 1;
    }

    fn close_window(&mut self, id: &str) {
        self.windows.retain(|(w, _)| w.id != id);
        self.version += 1;
    }

    fn windows_for(&self, thread_id: Option<&str>) -> Vec<FakeWindow> {
        self.windows
            .iter()
            .filter(|(_, allowed)| match (allowed, thread_id) {
                (None, _) => true,
                // Manager socket sees everything; per-thread socket sees only
                // windows visible in that thread's desktop context.
                (Some(_), None) => true,
                (Some(set), Some(tid)) => set.contains(tid),
            })
            .map(|(w, _)| w.clone())
            .collect()
    }
}

struct FakeFulcrum {
    socket: PathBuf,
    state: Arc<Mutex<FakeFulcrumState>>,
    handle: Option<JoinHandle<()>>,
}

impl FakeFulcrum {
    fn start(dir: &Path, initial_windows: Vec<FakeWindow>) -> Self {
        let socket = dir.join("fulcrum-wl");
        let thread_dir = dir.join("threads");
        std::fs::create_dir_all(&thread_dir).unwrap();
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();

        let state = Arc::new(Mutex::new(FakeFulcrumState {
            windows: initial_windows.into_iter().map(|w| (w, None)).collect(),
            version: 1,
            bound_thread_watchers: HashSet::new(),
            manager_context_bound: false,
            omit_thread_context: false,
            draw_waits_started: 0,
            draw_waits_destroyed: 0,
            stall_thread_handshake: false,
            stalled_handshakes: 0,
            small_thread_backlog: false,
            fill_new_thread_queues: false,
            pause_thread_accept: false,
            thread_socket_paths: HashMap::new(),
            stop: false,
        }));
        let state_bg = Arc::clone(&state);
        let handle = std::thread::spawn(move || {
            let mut workers: Vec<JoinHandle<()>> = Vec::new();
            while !state_bg.lock().unwrap().stop {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let st = Arc::clone(&state_bg);
                        let tdir = thread_dir.clone();
                        workers.push(std::thread::spawn(move || serve_manager_conn(stream, tdir, st)));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
            for w in workers {
                let _ = w.join();
            }
        });
        Self {
            socket,
            state,
            handle: Some(handle),
        }
    }

    fn wait_thread_watcher_bound(&self, thread_id: &str) {
        wait_until(&format!("thread context watcher for {thread_id}"), || {
            self.state.lock().unwrap().bound_thread_watchers.contains(thread_id)
        });
    }

    fn open_window(&self, id: &str, app_id: &str, title: &str, workspace: u32) {
        self.state.lock().unwrap().open_window(
            FakeWindow {
                id: id.to_string(),
                app_id: app_id.to_string(),
                title: title.to_string(),
                workspace,
            },
            None,
        );
    }

    fn open_window_for_threads(&self, id: &str, app_id: &str, title: &str, workspace: u32, threads: &[&str]) {
        let set: HashSet<String> = threads.iter().map(|s| (*s).to_string()).collect();
        self.state.lock().unwrap().open_window(
            FakeWindow {
                id: id.to_string(),
                app_id: app_id.to_string(),
                title: title.to_string(),
                workspace,
            },
            Some(set),
        );
    }

    fn close_window(&self, id: &str) {
        self.state.lock().unwrap().close_window(id);
    }

    fn set_omit_thread_context(&self, omit: bool) {
        self.state.lock().unwrap().omit_thread_context = omit;
    }

    fn wait_draw_waits_started(&self, expected: usize) {
        wait_until(&format!("{expected} draw wait(s) started"), || {
            self.state.lock().unwrap().draw_waits_started >= expected
        });
    }

    fn draw_waits_destroyed(&self) -> usize {
        self.state.lock().unwrap().draw_waits_destroyed
    }

    fn set_stall_thread_handshake(&self, stall: bool) {
        self.state.lock().unwrap().stall_thread_handshake = stall;
    }

    fn wait_stalled_handshake(&self) {
        wait_until("stalled thread handshake", || {
            self.state.lock().unwrap().stalled_handshakes >= 1
        });
    }

    fn set_small_thread_backlog(&self, enabled: bool) {
        self.state.lock().unwrap().small_thread_backlog = enabled;
    }

    fn set_pause_thread_accept(&self, paused: bool) {
        self.state.lock().unwrap().pause_thread_accept = paused;
    }

    /// Every thread socket made from now on takes no connection: it has a
    /// backlog of one, nothing accepts on it, and its queue is already full.
    fn set_new_thread_sockets_take_no_connection(&self) {
        let mut state = self.state.lock().unwrap();
        state.small_thread_backlog = true;
        state.pause_thread_accept = true;
        state.fill_new_thread_queues = true;
    }

    fn thread_socket_path(&self, thread_id: &str) -> PathBuf {
        wait_until(&format!("thread socket path for {thread_id}"), || {
            self.state.lock().unwrap().thread_socket_paths.contains_key(thread_id)
        });
        self.state.lock().unwrap().thread_socket_paths[thread_id].clone()
    }
}

fn bind_unix_listener(path: &Path, backlog: i32) -> UnixListener {
    use std::os::fd::FromRawFd;
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (dst, &src) in addr.sun_path.iter_mut().zip(bytes.iter()) {
        *dst = src as libc::c_char;
    }
    let fd = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            0,
        )
    };
    assert!(fd >= 0, "socket failed");
    let addr_len = (std::mem::offset_of!(libc::sockaddr_un, sun_path) + bytes.len() + 1) as libc::socklen_t;
    let rc = unsafe { libc::bind(fd, (&addr as *const libc::sockaddr_un).cast(), addr_len) };
    assert_eq!(rc, 0, "bind failed: {}", std::io::Error::last_os_error());
    let rc = unsafe { libc::listen(fd, backlog) };
    assert_eq!(rc, 0, "listen failed: {}", std::io::Error::last_os_error());
    unsafe { UnixListener::from_raw_fd(fd) }
}

fn fill_unix_accept_queue(path: &Path) -> Vec<std::os::fd::OwnedFd> {
    use std::os::fd::FromRawFd;
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (dst, &src) in addr.sun_path.iter_mut().zip(bytes.iter()) {
        *dst = src as libc::c_char;
    }
    let addr_len = (std::mem::offset_of!(libc::sockaddr_un, sun_path) + bytes.len() + 1) as libc::socklen_t;
    let mut held = Vec::new();
    for _ in 0..64 {
        let fd = unsafe {
            libc::socket(
                libc::AF_UNIX,
                libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                0,
            )
        };
        assert!(fd >= 0);
        let rc = unsafe { libc::connect(fd, (&addr as *const libc::sockaddr_un).cast(), addr_len) };
        if rc == 0 {
            held.push(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) });
        } else {
            let err = std::io::Error::last_os_error();
            unsafe { libc::close(fd) };
            assert_eq!(
                err.kind(),
                std::io::ErrorKind::WouldBlock,
                "expected WouldBlock once accept queue is full, got {err}"
            );
            break;
        }
    }
    assert!(!held.is_empty(), "must have filled at least one queued connection");
    held
}

impl Drop for FakeFulcrum {
    fn drop(&mut self) {
        self.state.lock().unwrap().stop = true;
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn wl_send(conn: &mut Connection, object: u32, msg: impl Encode) {
    let mut writer = ArgWriter::default();
    let op = msg.opcode();
    msg.encode(&mut writer);
    let (bytes, fds) = writer.finish(object, op).unwrap();
    let _ = conn.queue(bytes, fds);
    let _ = conn.flush();
}

fn emit_context_batch(conn: &mut Connection, ctx_id: u32, sent: &mut HashMap<String, FakeWindow>, curr: &[FakeWindow]) {
    let curr_map: HashMap<String, FakeWindow> = curr.iter().cloned().map(|w| (w.id.clone(), w)).collect();
    let removed: Vec<String> = sent.keys().filter(|id| !curr_map.contains_key(*id)).cloned().collect();
    for id in removed {
        sent.remove(&id);
        wl_send(conn, ctx_id, crowbar_agent_context_v1::Event::WindowClosed { id });
    }
    for (id, w) in &curr_map {
        let changed = sent
            .get(id)
            .is_none_or(|old| old.app_id != w.app_id || old.title != w.title || old.workspace != w.workspace);
        if changed {
            sent.insert(id.clone(), w.clone());
            wl_send(
                conn,
                ctx_id,
                crowbar_agent_context_v1::Event::Window {
                    id: w.id.clone(),
                    app_id: w.app_id.clone(),
                    title: w.title.clone(),
                    workspace: w.workspace,
                    display: Some("DP-1".to_string()),
                    mode: crowbar_agent_context_v1::window_mode::FLOATING,
                    x: 0,
                    y: 0,
                    width: 800,
                    height: 600,
                    attention: 0,
                },
            );
        }
    }
    wl_send(conn, ctx_id, crowbar_agent_context_v1::Event::Done);
}

fn serve_manager_conn(stream: UnixStream, thread_dir: PathBuf, state: Arc<Mutex<FakeFulcrumState>>) {
    let _ = stream.set_nonblocking(true);
    let mut conn = Connection::new(stream).unwrap();
    let mut registry_id: Option<u32> = None;
    let mut manager_id: Option<u32> = None;
    let mut context_id: Option<u32> = None;
    let mut last_ver: u64 = 0;
    let mut sent_windows: HashMap<String, FakeWindow> = HashMap::new();
    let mut thread_workers: Vec<JoinHandle<()>> = Vec::new();
    let mut next_sock_num: u64 = 1;
    // Held open so a thread socket's accept queue stays full.
    let mut filled_queues: Vec<std::os::fd::OwnedFd> = Vec::new();

    while !state.lock().unwrap().stop {
        match conn.fill() {
            Ok(_) => {}
            Err(ConnectionError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(_) => break,
        }
        while let Ok(Some(msg)) = conn.next_message() {
            let obj = msg.header.object;
            let mut reader = ArgReader::new(&msg.body, conn.fds());
            if obj == DISPLAY_ID {
                if let Ok(req) = wl_display::Request::decode(msg.header.opcode, &mut reader) {
                    match req {
                        wl_display::Request::Sync { callback } => {
                            wl_send(&mut conn, callback.0, wl_callback::Event::Done { callback_data: 1 });
                        }
                        wl_display::Request::GetRegistry { registry } => {
                            registry_id = Some(registry.0);
                            wl_send(
                                &mut conn,
                                registry.0,
                                wl_registry::Event::Global {
                                    name: 1,
                                    interface: crowbar_agent_manager_v1::NAME.into(),
                                    version: 1,
                                },
                            );
                            wl_send(
                                &mut conn,
                                registry.0,
                                wl_registry::Event::Global {
                                    name: 2,
                                    interface: crowbar_agent_context_v1::NAME.into(),
                                    version: 1,
                                },
                            );
                        }
                    }
                }
            } else if registry_id == Some(obj) {
                if let Ok(wl_registry::Request::Bind {
                    id: DynamicNewId { interface, id, .. },
                    ..
                }) = wl_registry::Request::decode(msg.header.opcode, &mut reader)
                {
                    if interface == crowbar_agent_manager_v1::NAME {
                        manager_id = Some(id);
                    } else if interface == crowbar_agent_context_v1::NAME {
                        context_id = Some(id);
                        let (ver, wins) = {
                            let mut st = state.lock().unwrap();
                            st.manager_context_bound = true;
                            (st.version, st.windows_for(None))
                        };
                        wl_send(
                            &mut conn,
                            id,
                            crowbar_agent_context_v1::Event::State {
                                workspace: 1,
                                active_window: wins.first().map(|w| w.id.clone()),
                                locked: 0,
                                pointer_display: Some("DP-1".into()),
                            },
                        );
                        emit_context_batch(&mut conn, id, &mut sent_windows, &wins);
                        last_ver = ver;
                    }
                }
            } else if manager_id == Some(obj) {
                if let Ok(req) = crowbar_agent_manager_v1::Request::decode(msg.header.opcode, &mut reader) {
                    match req {
                        crowbar_agent_manager_v1::Request::CreateThreadSocket {
                            id: NewId(sock_obj),
                            thread_id,
                        } => {
                            let sock_path = thread_dir.join(format!("t-{next_sock_num}"));
                            next_sock_num += 1;
                            let _ = std::fs::remove_file(&sock_path);
                            let tlistener = if state.lock().unwrap().small_thread_backlog {
                                bind_unix_listener(&sock_path, 1)
                            } else {
                                let l = UnixListener::bind(&sock_path).unwrap();
                                l.set_nonblocking(true).unwrap();
                                l
                            };
                            if state.lock().unwrap().fill_new_thread_queues {
                                filled_queues.extend(fill_unix_accept_queue(&sock_path));
                            }
                            state
                                .lock()
                                .unwrap()
                                .thread_socket_paths
                                .insert(thread_id.clone(), sock_path.clone());
                            let st = Arc::clone(&state);
                            let tid = thread_id.clone();
                            thread_workers.push(std::thread::spawn(move || serve_thread_socket(tlistener, tid, st)));
                            wl_send(
                                &mut conn,
                                sock_obj,
                                crowbar_thread_socket_v1::Event::Ready {
                                    path: sock_path.display().to_string(),
                                },
                            );
                        }
                        crowbar_agent_manager_v1::Request::EndTurn { .. }
                        | crowbar_agent_manager_v1::Request::RevokeThreadShares { .. }
                        | crowbar_agent_manager_v1::Request::Destroy => {}
                    }
                }
            } else if context_id == Some(obj)
                && let Ok(crowbar_agent_context_v1::Request::Refresh) =
                    crowbar_agent_context_v1::Request::decode(msg.header.opcode, &mut reader)
            {
                let (ver, wins) = {
                    let st = state.lock().unwrap();
                    (st.version, st.windows_for(None))
                };
                emit_context_batch(&mut conn, obj, &mut sent_windows, &wins);
                last_ver = ver;
            }
        }
        if let Some(ctx_id) = context_id {
            let (ver, wins) = {
                let st = state.lock().unwrap();
                (st.version, st.windows_for(None))
            };
            if ver != last_ver {
                emit_context_batch(&mut conn, ctx_id, &mut sent_windows, &wins);
                last_ver = ver;
            }
        }
        let _ = conn.flush();
        std::thread::sleep(Duration::from_millis(5));
    }
    for w in thread_workers {
        let _ = w.join();
    }
}

fn serve_thread_socket(listener: UnixListener, thread_id: String, state: Arc<Mutex<FakeFulcrumState>>) {
    let mut conns: Vec<JoinHandle<()>> = Vec::new();
    while !state.lock().unwrap().stop {
        if state.lock().unwrap().pause_thread_accept {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        match listener.accept() {
            Ok((stream, _)) => {
                let st = Arc::clone(&state);
                let tid = thread_id.clone();
                conns.push(std::thread::spawn(move || serve_thread_conn(stream, tid, st)));
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => break,
        }
    }
    for c in conns {
        let _ = c.join();
    }
}

fn serve_thread_conn(stream: UnixStream, thread_id: String, state: Arc<Mutex<FakeFulcrumState>>) {
    let _ = stream.set_nonblocking(true);
    let mut conn = Connection::new(stream).unwrap();
    let mut registry_id: Option<u32> = None;
    let mut context_id: Option<u32> = None;
    let mut ops_id: Option<u32> = None;
    let mut pending_draw_op: Option<(u32, Instant)> = None;
    let mut last_ver: u64 = 0;
    let mut sent_windows: HashMap<String, FakeWindow> = HashMap::new();

    while !state.lock().unwrap().stop {
        match conn.fill() {
            Ok(_) => {}
            Err(ConnectionError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(_) => break,
        }
        while let Ok(Some(msg)) = conn.next_message() {
            let obj = msg.header.object;
            let mut reader = ArgReader::new(&msg.body, conn.fds());
            if obj == DISPLAY_ID {
                if let Ok(req) = wl_display::Request::decode(msg.header.opcode, &mut reader) {
                    match req {
                        wl_display::Request::Sync { callback } => {
                            let stalled = {
                                let mut st = state.lock().unwrap();
                                if st.stall_thread_handshake {
                                    st.stalled_handshakes += 1;
                                    true
                                } else {
                                    false
                                }
                            };
                            if !stalled {
                                wl_send(&mut conn, callback.0, wl_callback::Event::Done { callback_data: 1 });
                            }
                        }
                        wl_display::Request::GetRegistry { registry } => {
                            registry_id = Some(registry.0);
                            let omit_ctx = state.lock().unwrap().omit_thread_context;
                            if !omit_ctx {
                                wl_send(
                                    &mut conn,
                                    registry.0,
                                    wl_registry::Event::Global {
                                        name: 1,
                                        interface: crowbar_agent_context_v1::NAME.into(),
                                        version: 1,
                                    },
                                );
                            }
                            wl_send(
                                &mut conn,
                                registry.0,
                                wl_registry::Event::Global {
                                    name: 2,
                                    interface: crowbar_agent_ops_v1::NAME.into(),
                                    version: 1,
                                },
                            );
                        }
                    }
                }
            } else if registry_id == Some(obj) {
                if let Ok(wl_registry::Request::Bind {
                    id: DynamicNewId { interface, id, .. },
                    ..
                }) = wl_registry::Request::decode(msg.header.opcode, &mut reader)
                {
                    if interface == crowbar_agent_context_v1::NAME {
                        context_id = Some(id);
                        let (ver, wins) = {
                            let mut st = state.lock().unwrap();
                            let ver = st.version;
                            let wins = st.windows_for(Some(&thread_id));
                            st.bound_thread_watchers.insert(thread_id.clone());
                            (ver, wins)
                        };
                        wl_send(
                            &mut conn,
                            id,
                            crowbar_agent_context_v1::Event::State {
                                workspace: 1,
                                active_window: wins.first().map(|w| w.id.clone()),
                                locked: 0,
                                pointer_display: Some("DP-1".into()),
                            },
                        );
                        emit_context_batch(&mut conn, id, &mut sent_windows, &wins);
                        last_ver = ver;
                    } else if interface == crowbar_agent_ops_v1::NAME {
                        ops_id = Some(id);
                    }
                }
            } else if context_id == Some(obj)
                && let Ok(crowbar_agent_context_v1::Request::Refresh) =
                    crowbar_agent_context_v1::Request::decode(msg.header.opcode, &mut reader)
            {
                let (ver, wins) = {
                    let st = state.lock().unwrap();
                    (st.version, st.windows_for(Some(&thread_id)))
                };
                emit_context_batch(&mut conn, obj, &mut sent_windows, &wins);
                last_ver = ver;
            } else if ops_id == Some(obj)
                && let Ok(crowbar_agent_ops_v1::Request::Wait {
                    id: NewId(op_id),
                    wait_ms,
                    ..
                }) = crowbar_agent_ops_v1::Request::decode(msg.header.opcode, &mut reader)
            {
                state.lock().unwrap().draw_waits_started += 1;
                pending_draw_op = Some((op_id, Instant::now() + Duration::from_millis(u64::from(wait_ms))));
            } else if pending_draw_op.is_some_and(|(op_id, _)| op_id == obj)
                && let Ok(crowbar_agent_op_v1::Request::Destroy) =
                    crowbar_agent_op_v1::Request::decode(msg.header.opcode, &mut reader)
            {
                pending_draw_op = None;
                state.lock().unwrap().draw_waits_destroyed += 1;
            }
        }
        if let Some((op_id, deadline)) = pending_draw_op
            && Instant::now() >= deadline
        {
            pending_draw_op = None;
            wl_send(&mut conn, op_id, crowbar_agent_op_v1::Event::Done { drawn: 0 });
        }
        if let Some(ctx_id) = context_id {
            let (ver, wins) = {
                let st = state.lock().unwrap();
                (st.version, st.windows_for(Some(&thread_id)))
            };
            if ver != last_ver {
                emit_context_batch(&mut conn, ctx_id, &mut sent_windows, &wins);
                last_ver = ver;
            }
        }
        let _ = conn.flush();
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn start_lever_with_fulcrum(dir: &Path, script: &Path, fulcrum_socket: Option<&Path>) -> RunningLever {
    let mut extra: Vec<String> = vec![
        "--harness".into(),
        STUB_BIN.into(),
        "--harness-name".into(),
        "OpenCode".into(),
        "--harness-arg".into(),
        "--script".into(),
        "--harness-arg".into(),
        script.to_str().unwrap().into(),
    ];
    if let Some(sock) = fulcrum_socket {
        extra.push("--fulcrum-wayland-socket".into());
        extra.push(sock.to_str().unwrap().into());
    }
    RunningLever::start_with_extra(dir, my_uid(), my_uid(), &extra)
}

#[test]
fn wait_returns_on_window_opened_and_closed_in_ask_first_mode() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(
        &dir.0,
        vec![FakeWindow {
            id: "0x1".into(),
            app_id: "existing".into(),
            title: "already open".into(),
            workspace: 1,
        }],
    );
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "wait-open",
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call-open",
                            "tool": "wait",
                            "arguments": {
                                "on": "window_opened",
                                "app_id": "foot",
                                "title": "build",
                                "timeout_ms": 5000
                            },
                            "reply": "OPEN={mcp_result}"
                        }
                    ]
                },
                {
                    "match": "wait-close",
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call-close",
                            "tool": "wait",
                            "arguments": {
                                "on": "window_closed",
                                "app_id": "foot",
                                "timeout_ms": 5000
                            },
                            "reply": "CLOSE={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, Some(&fulcrum.socket));
    let mut peer = handshake(&lever.person);

    // Turn 1: wait for a `foot` window with "build" in its title to open.
    // Runs in default `ask-first` mode and must NOT raise a permission request.
    let (tid, turn1) = send(&mut peer, None, "wait-open");
    fulcrum.wait_thread_watcher_bound(&tid);
    // An unrelated window opens first — must not match.
    fulcrum.open_window("0x2", "com.crowbaros.Editor", "notes.md", 1);
    std::thread::sleep(Duration::from_millis(60));
    // Now the matching window opens.
    fulcrum.open_window("0x4", "foot", "cargo build", 2);

    let events1 = turn_events(&mut peer, &tid, turn1);
    assert!(
        !events1.iter().any(|e| e["event"] == "request"),
        "wait must be allowed by default in ask-first mode without a permission request: {events1:?}"
    );
    assert_eq!(events1.last().unwrap()["event"], "done");
    let open_text = text_of(&events1);
    let open_json: Value = serde_json::from_str(open_text.strip_prefix("OPEN=").expect(&open_text)).unwrap();
    assert_eq!(open_json["matched"], true);
    assert_eq!(open_json["event"], "window_opened");
    assert_eq!(
        open_json["window"],
        json!({
            "id": "0x4",
            "app_id": "foot",
            "title": "cargo build",
            "workspace": 2
        })
    );
    // Only desktop-context metadata is present (no contents or extra keys).
    assert_eq!(open_json["window"].as_object().unwrap().len(), 4);

    // Turn 2: wait for the `foot` window to close.
    let (_, turn2) = send(&mut peer, Some(&tid), "wait-close");
    std::thread::sleep(Duration::from_millis(80));
    fulcrum.close_window("0x4");

    let events2 = turn_events(&mut peer, &tid, turn2);
    assert_eq!(events2.last().unwrap()["event"], "done");
    let close_text = text_of(&events2);
    let close_json: Value = serde_json::from_str(close_text.strip_prefix("CLOSE=").expect(&close_text)).unwrap();
    assert_eq!(close_json["matched"], true);
    assert_eq!(close_json["event"], "window_closed");
    assert_eq!(
        close_json["window"],
        json!({
            "id": "0x4",
            "app_id": "foot",
            "title": "cargo build",
            "workspace": 2
        })
    );

    lever.kill_and_wait();
}

#[test]
fn wait_returns_on_thread_process_exited_with_status_and_blocks_other_threads() {
    let dir = TempDir::new();
    let pid_exit = dir.0.join("exit.pid");
    let pid_sig = dir.0.join("sig.pid");
    let pid_other = dir.0.join("other.pid");

    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "wait-exit-code",
                    "steps": [
                        {
                            "kind": "spawn",
                            "pid_file": pid_exit.to_str().unwrap(),
                            "detach": true,
                            "command": "sleep 0.12; exit 42"
                        },
                        {
                            "kind": "mcp_call",
                            "id": "call-proc-exit",
                            "tool": "wait",
                            "pid_from_file": pid_exit.to_str().unwrap(),
                            "arguments": {
                                "on": "process_exited",
                                "timeout_ms": 5000
                            },
                            "reply": "PROC_EXIT={mcp_result}"
                        }
                    ]
                },
                {
                    "match": "wait-signal",
                    "steps": [
                        {
                            "kind": "spawn",
                            "pid_file": pid_sig.to_str().unwrap(),
                            "detach": false,
                            "command": "exec sleep 30"
                        },
                        {
                            "kind": "mcp_call",
                            "id": "call-proc-sig",
                            "tool": "wait",
                            "pid_from_file": pid_sig.to_str().unwrap(),
                            "arguments": {
                                "on": "process_exited",
                                "timeout_ms": 5000
                            },
                            "reply": "PROC_SIG={mcp_result}"
                        }
                    ]
                },
                {
                    "match": "spawn-for-a",
                    "steps": [
                        {
                            "kind": "spawn",
                            "pid_file": pid_other.to_str().unwrap(),
                            "detach": false,
                            "command": "exec sleep 30"
                        },
                        { "kind": "text", "text": "spawned" }
                    ],
                    "stall": true
                },
                {
                    "match": "peek-other-thread",
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call-peek",
                            "tool": "wait",
                            "pid_from_file": pid_other.to_str().unwrap(),
                            "arguments": {
                                "on": "process_exited",
                                "timeout_ms": 2000
                            },
                            "reply": "PEEK={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, None);
    let mut peer = handshake(&lever.person);

    // 1. Detached process exits with exit code 42.
    let (tid, turn1) = send(&mut peer, None, "wait-exit-code");
    let events1 = turn_events(&mut peer, &tid, turn1);
    assert_eq!(events1.last().unwrap()["event"], "done");
    let text1 = text_of(&events1);
    let res1: Value = serde_json::from_str(text1.strip_prefix("PROC_EXIT=").expect(&text1))
        .unwrap_or_else(|e| panic!("bad json ({e}): {text1}"));
    let expected_pid1: u64 = std::fs::read_to_string(&pid_exit).unwrap().trim().parse().unwrap();
    assert_eq!(res1["matched"], true);
    assert_eq!(res1["event"], "process_exited");
    assert_eq!(res1["process"]["pid"], expected_pid1);
    assert_eq!(res1["process"]["exit_code"], 42);
    assert!(res1["process"]["signal"].is_null());

    // 2. Direct child killed by SIGTERM reports signal 15 / SIGTERM.
    let (_, turn2) = send(&mut peer, Some(&tid), "wait-signal");
    wait_until("sig.pid written", || {
        std::fs::read_to_string(&pid_sig)
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .is_some()
    });
    let sig_pid: u32 = std::fs::read_to_string(&pid_sig).unwrap().trim().parse().unwrap();
    // Give the stub a moment to enter the wait call, then send SIGTERM.
    std::thread::sleep(Duration::from_millis(120));
    // SAFETY: sending SIGTERM to our test's spawned child process.
    unsafe {
        libc::kill(sig_pid as libc::pid_t, libc::SIGTERM);
    }
    let events2 = turn_events(&mut peer, &tid, turn2);
    assert_eq!(events2.last().unwrap()["event"], "done");
    let text2 = text_of(&events2);
    let res2: Value = serde_json::from_str(text2.strip_prefix("PROC_SIG=").expect(&text2)).unwrap();
    assert_eq!(res2["matched"], true);
    assert_eq!(res2["event"], "process_exited");
    assert_eq!(res2["process"]["pid"], sig_pid);
    assert!(res2["process"]["exit_code"].is_null());
    assert_eq!(res2["process"]["signal"], libc::SIGTERM);
    assert_eq!(res2["process"]["signal_name"], "SIGTERM");

    // 3. Another thread cannot wait on Thread A's process.
    let mut peer_a = handshake(&lever.person);
    let mut peer_b = handshake(&lever.person);
    let (tid_a, _) = send(&mut peer_a, None, "spawn-for-a");
    read_until(&mut peer_a, |f| f["event"] == "text" && f["thread"] == tid_a);
    wait_until("other.pid written", || {
        std::fs::read_to_string(&pid_other)
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .is_some()
    });

    let (tid_b, turn_b) = send(&mut peer_b, None, "peek-other-thread");
    let events_b = turn_events(&mut peer_b, &tid_b, turn_b);
    assert_eq!(events_b.last().unwrap()["event"], "done");
    let peek_text = text_of(&events_b);
    assert!(
        peek_text.contains("not running in this thread's control group"),
        "expected cross-thread process wait to be refused, got: {peek_text}"
    );

    lever.kill_and_wait();
}

#[test]
fn wait_returns_timed_out_and_rejects_above_cap() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "timeout-test",
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call-timeout",
                            "tool": "wait",
                            "arguments": {
                                "on": "window_opened",
                                "app_id": "never-opens",
                                "timeout_ms": 150
                            },
                            "reply": "TIMEOUT={mcp_result}"
                        }
                    ]
                },
                {
                    "match": "over-cap",
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call-cap",
                            "tool": "wait",
                            "arguments": {
                                "on": "window_opened",
                                "timeout_ms": 180001
                            },
                            "reply": "CAP={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, Some(&fulcrum.socket));
    let mut peer = handshake(&lever.person);

    let (tid, turn1) = send(&mut peer, None, "timeout-test");
    let events1 = turn_events(&mut peer, &tid, turn1);
    assert_eq!(events1.last().unwrap()["event"], "done");
    let text1 = text_of(&events1);
    let res1: Value = serde_json::from_str(text1.strip_prefix("TIMEOUT=").expect(&text1)).unwrap();
    assert_eq!(res1["matched"], false);
    assert_eq!(res1["timed_out"], true);
    assert_eq!(res1["event"], "window_opened");
    assert!(res1["waited_ms"].as_u64().unwrap_or(0) >= 130);

    let (_, turn2) = send(&mut peer, Some(&tid), "over-cap");
    let events2 = turn_events(&mut peer, &tid, turn2);
    assert_eq!(events2.last().unwrap()["event"], "done");
    let text2 = text_of(&events2);
    assert!(
        text2.contains("between 0 and 180000"),
        "expected cap refusal, got: {text2}"
    );

    lever.kill_and_wait();
}

#[test]
fn window_event_does_not_reach_thread_that_cannot_see_that_window() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "wait-secret",
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call-secret",
                            "tool": "wait",
                            "arguments": {
                                "on": "window_opened",
                                "id": "0x9",
                                "timeout_ms": 450
                            },
                            "reply": "RES={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, Some(&fulcrum.socket));
    let mut peer_a = handshake(&lever.person);
    let mut peer_b = handshake(&lever.person);

    // Both Thread A and Thread B wait for window `0x9` to open.
    let (tid_a, turn_a) = send(&mut peer_a, None, "wait-secret");
    let (tid_b, turn_b) = send(&mut peer_b, None, "wait-secret");
    fulcrum.wait_thread_watcher_bound(&tid_a);
    fulcrum.wait_thread_watcher_bound(&tid_b);

    // Window `0x9` is visible ONLY in Thread A's desktop context (and hidden from Thread B).
    fulcrum.open_window_for_threads("0x9", "private-app", "only-for-a", 3, &[&tid_a]);

    let events_a = turn_events(&mut peer_a, &tid_a, turn_a);
    assert_eq!(events_a.last().unwrap()["event"], "done");
    let text_a = text_of(&events_a);
    let res_a: Value = serde_json::from_str(text_a.strip_prefix("RES=").expect(&text_a)).unwrap();
    assert_eq!(res_a["matched"], true);
    assert_eq!(res_a["event"], "window_opened");
    assert_eq!(res_a["window"]["id"], "0x9");

    let events_b = turn_events(&mut peer_b, &tid_b, turn_b);
    assert_eq!(events_b.last().unwrap()["event"], "done");
    let text_b = text_of(&events_b);
    let res_b: Value = serde_json::from_str(text_b.strip_prefix("RES=").expect(&text_b)).unwrap();
    assert_eq!(
        res_b["matched"], false,
        "thread B must never receive a window event it cannot see in its desktop context: {res_b}"
    );
    assert_eq!(res_b["timed_out"], true);

    lever.kill_and_wait();
}

#[test]
fn stop_ends_an_in_progress_wait_immediately() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "long-wait",
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call-long",
                            "tool": "wait",
                            "arguments": {
                                "on": "window_opened",
                                "app_id": "never-opens",
                                "timeout_ms": 30000
                            },
                            "reply": "LONG={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, Some(&fulcrum.socket));
    let mut peer = handshake(&lever.person);
    let mut admin = handshake(&lever.person);

    let (tid, turn) = send(&mut peer, None, "long-wait");
    // Wait until the thread's context watcher is bound, proving Lever has
    // received and parked the 30-second wait call.
    fulcrum.wait_thread_watcher_bound(&tid);
    std::thread::sleep(Duration::from_millis(50));

    // While the wait is in progress the thread's record shows it, so the
    // person can see what the thread waits for before it ends.
    let waiting = resume(&mut admin, &tid);
    let waits_in_progress: Vec<Value> = waiting["turns"][0]["acts"]
        .as_array()
        .expect("acts array")
        .iter()
        .filter(|a| a["kind"] == "wait")
        .cloned()
        .collect();
    assert_eq!(
        waits_in_progress.len(),
        1,
        "a wait in progress must show as one act: {waiting}"
    );
    assert_eq!(waits_in_progress[0]["state"], "working", "{waiting}");
    assert!(
        waits_in_progress[0]["title"]
            .as_str()
            .unwrap_or("")
            .starts_with("Waiting for window to open"),
        "{waiting}"
    );

    let stop_started = Instant::now();
    assert_eq!(
        ask_lever(&mut admin, json!({ "op": "stop", "thread": tid })),
        json!({ "reply": "ok" })
    );

    let events = turn_events(&mut peer, &tid, turn);
    assert_eq!(events.last().unwrap()["event"], "stopped");
    assert!(
        stop_started.elapsed() < Duration::from_secs(3),
        "Stop must end a 30s wait immediately, took {:?}",
        stop_started.elapsed()
    );

    let rec = resume(&mut peer, &tid);
    assert_eq!(rec["turns"][0]["state"], "stopped");
    let acts = rec["turns"][0]["acts"].as_array().expect("acts array");
    let waits: Vec<&Value> = acts.iter().filter(|a| a["kind"] == "wait").collect();
    assert_eq!(
        waits.len(),
        1,
        "the wait's act ends with it, and no second act is made: {acts:?}"
    );
    assert_eq!(waits[0]["id"], waits_in_progress[0]["id"], "{acts:?}");
    assert_eq!(waits[0]["state"], "failed", "{acts:?}");
    assert!(
        waits[0]["detail"].as_str().unwrap_or("").contains("stopped"),
        "expected stopped wait act in record, got: {acts:?}"
    );
    assert!(
        waits[0]["title"]
            .as_str()
            .unwrap_or("")
            .starts_with("Waited for window to open"),
        "{acts:?}"
    );

    lever.kill_and_wait();
}

#[test]
fn wait_catches_fast_exiting_process_and_unfiltered_process_exit_and_stop_all() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    let pid_fast = dir.0.join("fast.pid");
    let pid_unfiltered = dir.0.join("unfiltered.pid");
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "fast-exit",
                    "steps": [
                        {
                            "kind": "spawn",
                            "pid_file": pid_fast.to_str().unwrap(),
                            "detach": true,
                            "command": "sleep 0.03; exit 7"
                        },
                        { "kind": "pause_ms", "ms": 120 },
                        {
                            "kind": "mcp_call",
                            "id": "call-fast",
                            "tool": "wait",
                            "pid_from_file": pid_fast.to_str().unwrap(),
                            "arguments": {
                                "on": "process_exited",
                                "timeout_ms": 3000
                            },
                            "reply": "FAST={mcp_result}"
                        }
                    ]
                },
                {
                    "match": "unfiltered-exit",
                    "steps": [
                        {
                            "kind": "spawn",
                            "pid_file": pid_unfiltered.to_str().unwrap(),
                            "detach": true,
                            "command": "sleep 0.12; exit 9"
                        },
                        {
                            "kind": "mcp_call",
                            "id": "call-unfiltered",
                            "tool": "wait",
                            "arguments": {
                                "on": "process_exited",
                                "command": "sh",
                                "timeout_ms": 5000
                            },
                            "reply": "ANY={mcp_result}"
                        }
                    ]
                },
                {
                    "match": "stop-all-wait",
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call-stop-all",
                            "tool": "wait",
                            "arguments": {
                                "on": "window_opened",
                                "app_id": "never",
                                "timeout_ms": 30000
                            },
                            "reply": "STOPALL={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, Some(&fulcrum.socket));
    let mut peer = handshake(&lever.person);
    let mut admin = handshake(&lever.person);

    // 1. Process exits BEFORE `wait(on="process_exited", pid=...)` is called ->
    //    subreaper buffer still delivers exit code 7 cleanly with no race.
    let (tid, turn1) = send(&mut peer, None, "fast-exit");
    let events1 = turn_events(&mut peer, &tid, turn1);
    assert_eq!(events1.last().unwrap()["event"], "done");
    let text1 = text_of(&events1);
    let res1: Value = serde_json::from_str(text1.strip_prefix("FAST=").expect(&text1))
        .unwrap_or_else(|e| panic!("bad json ({e}): {text1}"));
    let fast_pid: u64 = std::fs::read_to_string(&pid_fast).unwrap().trim().parse().unwrap();
    assert_eq!(res1["matched"], true);
    assert_eq!(res1["process"]["pid"], fast_pid);
    assert_eq!(res1["process"]["exit_code"], 7);

    // 2. Unfiltered `wait(on="process_exited")` (no PID) matches the thread's
    //    child process exiting with code 9.
    let (_, turn2) = send(&mut peer, Some(&tid), "unfiltered-exit");
    let events2 = turn_events(&mut peer, &tid, turn2);
    assert_eq!(events2.last().unwrap()["event"], "done");
    let text2 = text_of(&events2);
    let res2: Value = serde_json::from_str(text2.strip_prefix("ANY=").expect(&text2))
        .unwrap_or_else(|e| panic!("bad json ({e}): {text2}"));
    assert_eq!(res2["matched"], true);
    assert_eq!(res2["process"]["exit_code"], 9);

    // 3. `stop-all` ends an in-progress wait immediately too.
    let (_, turn3) = send(&mut peer, Some(&tid), "stop-all-wait");
    fulcrum.wait_thread_watcher_bound(&tid);
    std::thread::sleep(Duration::from_millis(50));
    let started = Instant::now();
    let stop_reply = ask_lever(&mut admin, json!({ "op": "stop-all" }));
    assert_eq!(stop_reply["reply"], "ok");
    let events3 = turn_events(&mut peer, &tid, turn3);
    assert_eq!(events3.last().unwrap()["event"], "stopped");
    assert!(started.elapsed() < Duration::from_secs(3));

    lever.kill_and_wait();
}

#[test]
fn stop_ends_an_in_progress_window_drawn_wait_immediately() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(
        &dir.0,
        vec![FakeWindow {
            id: "0x1".into(),
            app_id: "foot".into(),
            title: "shared".into(),
            workspace: 1,
        }],
    );
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "draw-legacy",
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call-draw-legacy",
                            "tool": "wait",
                            "arguments": {
                                "id": "0x1",
                                "wait_ms": 5000
                            },
                            "reply": "LEGACY={mcp_result}"
                        }
                    ]
                },
                {
                    "match": "draw-explicit",
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call-draw-explicit",
                            "tool": "wait",
                            "arguments": {
                                "on": "window_drawn",
                                "id": "0x1",
                                "timeout_ms": 5000
                            },
                            "reply": "EXPLICIT={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, Some(&fulcrum.socket));
    let mut peer = handshake(&lever.person);
    let mut admin = handshake(&lever.person);

    // 1. Legacy shorthand `wait(id, wait_ms=5000)` must not block Lever's loop
    //    and must cancel immediately when Stop arrives.
    let (tid, turn1) = send(&mut peer, None, "draw-legacy");
    fulcrum.wait_draw_waits_started(1);
    let stop1 = Instant::now();
    assert_eq!(
        ask_lever(&mut admin, json!({ "op": "stop", "thread": tid })),
        json!({ "reply": "ok" })
    );
    let events1 = turn_events(&mut peer, &tid, turn1);
    assert_eq!(events1.last().unwrap()["event"], "stopped");
    assert!(
        stop1.elapsed() < Duration::from_secs(2),
        "Stop must preempt a 5s legacy draw wait immediately, took {:?}",
        stop1.elapsed()
    );
    wait_until("first draw wait destroyed in Fulcrum", || {
        fulcrum.draw_waits_destroyed() >= 1
    });

    // 2. Explicit `wait(on="window_drawn", id, timeout_ms=5000)` must also
    //    cancel immediately when Stop arrives.
    let (_, turn2) = send(&mut peer, Some(&tid), "draw-explicit");
    fulcrum.wait_draw_waits_started(2);
    let stop2 = Instant::now();
    assert_eq!(
        ask_lever(&mut admin, json!({ "op": "stop", "thread": tid })),
        json!({ "reply": "ok" })
    );
    let events2 = turn_events(&mut peer, &tid, turn2);
    assert_eq!(events2.last().unwrap()["event"], "stopped");
    assert!(
        stop2.elapsed() < Duration::from_secs(2),
        "Stop must preempt a 5s explicit window_drawn wait immediately, took {:?}",
        stop2.elapsed()
    );
    wait_until("second draw wait destroyed in Fulcrum", || {
        fulcrum.draw_waits_destroyed() >= 2
    });

    // 3. Even if the thread Wayland socket stalls BEFORE answering the
    //    `wl_display.sync` handshake, `PendingDrawWait` parks off the request
    //    loop so Stop still ends the wait immediately.
    fulcrum.set_stall_thread_handshake(true);
    let (_, turn3) = send(&mut peer, Some(&tid), "draw-explicit");
    fulcrum.wait_stalled_handshake();
    let stop3 = Instant::now();
    assert_eq!(
        ask_lever(&mut admin, json!({ "op": "stop", "thread": tid })),
        json!({ "reply": "ok" })
    );
    let events3 = turn_events(&mut peer, &tid, turn3);
    assert_eq!(events3.last().unwrap()["event"], "stopped");
    assert!(
        stop3.elapsed() < Duration::from_secs(2),
        "Stop must preempt a draw wait stalled in Wayland handshake immediately, took {:?}",
        stop3.elapsed()
    );

    lever.kill_and_wait();
}

#[test]
fn watcher_failure_fails_closed_and_never_delivers_manager_only_window_event() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    // Simulate a thread socket that fails scoped context watcher setup while
    // the manager context connection still sees all windows.
    fulcrum.set_omit_thread_context(true);

    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "fail-closed",
                    "steps": [
                        { "kind": "pause_ms", "ms": 80 },
                        {
                            "kind": "mcp_call",
                            "id": "call-fail-closed",
                            "tool": "wait",
                            "arguments": {
                                "on": "window_opened",
                                "id": "0x88",
                                "timeout_ms": 1500
                            },
                            "reply": "RES={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, Some(&fulcrum.socket));
    let mut peer = handshake(&lever.person);

    let (tid, turn) = send(&mut peer, None, "fail-closed");
    // Open a manager-only window (visible to no thread) while the turn runs.
    fulcrum.open_window_for_threads("0x88", "private-app", "manager-only", 1, &[]);

    let events = turn_events(&mut peer, &tid, turn);
    assert_eq!(events.last().unwrap()["event"], "done");
    let text = text_of(&events);
    assert!(
        text.contains("Window events are not available right now"),
        "expected fail-closed error when scoped thread watcher cannot be established, got: {text}"
    );
    assert!(
        !text.contains("manager-only") && !text.contains("\"matched\":true"),
        "must never deliver manager-only window event on watcher failure: {text}"
    );

    lever.kill_and_wait();
}

#[test]
fn window_opened_before_first_wait_call_in_turn_still_matches() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "open-then-wait",
                    "steps": [
                        { "kind": "pause_ms", "ms": 180 },
                        {
                            "kind": "mcp_call",
                            "id": "call-late-wait",
                            "tool": "wait",
                            "arguments": {
                                "on": "window_opened",
                                "id": "0x55",
                                "timeout_ms": 500
                            },
                            "reply": "EARLY={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, Some(&fulcrum.socket));
    let mut peer = handshake(&lever.person);

    let (tid, turn) = send(&mut peer, None, "open-then-wait");
    // Lever primes the thread's scoped context watcher right before dispatching
    // the turn's prompt, so it is already bound while the turn sleeps in
    // `pause_ms` before its first `wait` call.
    fulcrum.wait_thread_watcher_bound(&tid);
    fulcrum.open_window("0x55", "foot", "launched early in turn", 1);

    let events = turn_events(&mut peer, &tid, turn);
    assert_eq!(events.last().unwrap()["event"], "done");
    let text = text_of(&events);
    let res: Value = serde_json::from_str(text.strip_prefix("EARLY=").expect(&text))
        .unwrap_or_else(|e| panic!("bad json ({e}): {text}"));
    assert_eq!(
        res["matched"], true,
        "window opened earlier in the turn before first wait must still match: {res}"
    );
    assert_eq!(res["event"], "window_opened");
    assert_eq!(res["window"]["id"], "0x55");

    lever.kill_and_wait();
}

#[test]
fn wait_observes_child_reaped_by_its_own_parent_and_respects_command_filter_on_immediate_exit() {
    let dir = TempDir::new();
    let pid_reaped = dir.0.join("reaped.pid");
    let pid_zombie = dir.0.join("zombie.pid");

    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "parent-reaped",
                    "steps": [
                        {
                            "kind": "spawn",
                            "pid_file": dir.0.join("parent.pid").to_str().unwrap(),
                            "detach": false,
                            // Parent shell spawns a child, records its PID, and
                            // actively calls `wait $c` to reap it itself (so it
                            // never becomes an orphan for Lever's subreaper).
                            "command": format!(
                                "(sleep 0.45; exit 33) & c=$!; echo $c > '{}'; wait $c; sleep 0.5",
                                pid_reaped.display()
                            )
                        },
                        { "kind": "pause_ms", "ms": 40 },
                        {
                            "kind": "mcp_call",
                            "id": "call-parent-reaped",
                            "tool": "wait",
                            "pid_from_file": pid_reaped.to_str().unwrap(),
                            "arguments": {
                                "on": "process_exited",
                                "timeout_ms": 5000
                            },
                            "reply": "REAPED={mcp_result}"
                        }
                    ]
                },
                {
                    "match": "mismatch-immediate",
                    "steps": [
                        {
                            "kind": "spawn",
                            "pid_file": pid_zombie.to_str().unwrap(),
                            "detach": false,
                            "command": "exit 5"
                        },
                        { "kind": "pause_ms", "ms": 120 },
                        {
                            "kind": "mcp_call",
                            "id": "call-mismatch",
                            "tool": "wait",
                            "pid_from_file": pid_zombie.to_str().unwrap(),
                            "arguments": {
                                "on": "process_exited",
                                "command": "cargo-does-not-match",
                                "timeout_ms": 80
                            },
                            "reply": "MISMATCH={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, None);
    let mut peer = handshake(&lever.person);

    // 1. A child actively reaped by its own parent wakes `wait(on="process_exited")`
    //    with exact exit code 33 via `pidfd` + `PIDFD_GET_INFO`.
    let (tid, turn1) = send(&mut peer, None, "parent-reaped");
    let events1 = turn_events(&mut peer, &tid, turn1);
    assert_eq!(events1.last().unwrap()["event"], "done");
    let text1 = text_of(&events1);
    let res1: Value = serde_json::from_str(text1.strip_prefix("REAPED=").expect(&text1))
        .unwrap_or_else(|e| panic!("bad json ({e}): {text1}"));
    let expected_pid: u64 = std::fs::read_to_string(&pid_reaped).unwrap().trim().parse().unwrap();
    assert_eq!(res1["matched"], true);
    assert_eq!(res1["process"]["pid"], expected_pid);
    assert_eq!(res1["process"]["exit_code"], 33);

    // 2. An already-exited zombie PID whose command does not match `command`
    //    must NOT fabricate a match; it must time out cleanly.
    let (_, turn2) = send(&mut peer, Some(&tid), "mismatch-immediate");
    let events2 = turn_events(&mut peer, &tid, turn2);
    assert_eq!(events2.last().unwrap()["event"], "done");
    let text2 = text_of(&events2);
    let res2: Value = serde_json::from_str(text2.strip_prefix("MISMATCH=").expect(&text2))
        .unwrap_or_else(|e| panic!("bad json ({e}): {text2}"));
    assert_eq!(
        res2["matched"], false,
        "immediate exit with non-matching command filter must not fabricate a match: {res2}"
    );
    assert_eq!(res2["timed_out"], true);

    lever.kill_and_wait();
}

#[test]
fn stop_preempts_draw_wait_while_thread_socket_accept_queue_is_full() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(
        &dir.0,
        vec![FakeWindow {
            id: "0x1".into(),
            app_id: "foot".into(),
            title: "shared".into(),
            workspace: 1,
        }],
    );
    fulcrum.set_small_thread_backlog(true);

    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "prime-thread",
                    "steps": [{ "kind": "text", "text": "ready" }]
                },
                {
                    "match": "draw-full-queue",
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call-draw-full",
                            "tool": "wait",
                            "arguments": {
                                "id": "0x1",
                                "wait_ms": 5000
                            },
                            "reply": "DRAW={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, Some(&fulcrum.socket));
    let mut peer = handshake(&lever.person);
    let mut admin = handshake(&lever.person);

    // Turn 1 establishes the thread's Wayland socket and context watcher.
    let (tid, turn1) = send(&mut peer, None, "prime-thread");
    let events1 = turn_events(&mut peer, &tid, turn1);
    assert_eq!(events1.last().unwrap()["event"], "done");
    let sock_path = fulcrum.thread_socket_path(&tid);

    // Pause accepting on the thread socket and completely fill its accept queue
    // so any blocking `UnixStream::connect` would hang indefinitely.
    fulcrum.set_pause_thread_accept(true);
    std::thread::sleep(Duration::from_millis(20));
    let _filled = fill_unix_accept_queue(&sock_path);

    let (_, turn2) = send(&mut peer, Some(&tid), "draw-full-queue");
    std::thread::sleep(Duration::from_millis(80));

    let stop_started = Instant::now();
    assert_eq!(
        ask_lever(&mut admin, json!({ "op": "stop", "thread": tid })),
        json!({ "reply": "ok" })
    );
    let events2 = turn_events(&mut peer, &tid, turn2);
    assert_eq!(events2.last().unwrap()["event"], "stopped");
    assert!(
        stop_started.elapsed() < Duration::from_secs(2),
        "Stop must preempt a draw wait even when the thread socket accept queue is full, took {:?}",
        stop_started.elapsed()
    );

    lever.kill_and_wait();
}

#[test]
fn a_turn_starts_while_the_threads_socket_takes_no_connection() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    // Lever connects its context watcher to the thread's socket before it
    // dispatches the turn. A connection that waited for room in the socket's
    // accept queue would hold Lever's loop, and every thread with it.
    fulcrum.set_new_thread_sockets_take_no_connection();

    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "no-room",
                    "steps": [{ "kind": "text", "text": "ready" }]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, Some(&fulcrum.socket));
    let mut peer = handshake(&lever.person);

    let started = Instant::now();
    let (tid, turn) = send(&mut peer, None, "no-room");
    let events = turn_events(&mut peer, &tid, turn);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert_eq!(text_of(&events), "ready");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "the turn must not wait on the thread's socket, took {:?}",
        started.elapsed()
    );

    lever.kill_and_wait();
}

#[test]
fn window_wait_reports_baseline_incomplete_when_turn_priming_failed() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    // Fail scoped watcher priming when the turn is dispatched, while keeping
    // prompt dispatch available.
    fulcrum.set_omit_thread_context(true);

    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "late-bind",
                    "steps": [
                        { "kind": "pause_ms", "ms": 200 },
                        {
                            "kind": "mcp_call",
                            "id": "call-late-bind",
                            "tool": "wait",
                            "arguments": {
                                "on": "window_opened",
                                "id": "0x66",
                                "timeout_ms": 120
                            },
                            "reply": "LATE={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, Some(&fulcrum.socket));
    let mut peer = handshake(&lever.person);

    let (tid, turn) = send(&mut peer, None, "late-bind");
    // Open window 0x66 early in the turn while priming failed, then restore
    // thread context availability before the stub's `wait` call runs.
    std::thread::sleep(Duration::from_millis(60));
    fulcrum.open_window("0x66", "foot", "opened-before-late-bind", 1);
    fulcrum.set_omit_thread_context(false);

    let events = turn_events(&mut peer, &tid, turn);
    assert_eq!(events.last().unwrap()["event"], "done");
    let text = text_of(&events);
    let res: Value = serde_json::from_str(text.strip_prefix("LATE=").expect(&text))
        .unwrap_or_else(|e| panic!("bad json ({e}): {text}"));
    assert_eq!(res["matched"], false);
    assert_eq!(res["timed_out"], true);
    assert_eq!(
        res["baseline_incomplete"], true,
        "timeout after failed pre-turn priming must report baseline_incomplete: {res}"
    );
    assert!(
        res["note"]
            .as_str()
            .unwrap_or("")
            .contains("not active when this turn started"),
        "expected history-gap note on late-bound timeout: {res}"
    );

    lever.kill_and_wait();
}

/// Whether the kernel sends this account its process events: Linux 6.6 and
/// later do, outside a container.
fn kernel_sends_process_events() -> bool {
    let Ok(events) = crowbar_lever::sys::ProcEvents::open() else {
        return false;
    };
    let Ok(mut child) = std::process::Command::new("true").spawn() else {
        return false;
    };
    let pid = child.id();
    let _ = child.wait();
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        let batch = events.read();
        if batch
            .events
            .iter()
            .any(|ev| matches!(ev, crowbar_lever::sys::ProcEvent::Exit { pid: ended, .. } if *ended == pid))
        {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
fn wait_returns_a_process_that_starts_and_ends_between_two_looks_at_the_thread() {
    if !kernel_sends_process_events() {
        eprintln!("skipped: the kernel does not send this account its process events");
        return;
    }
    let dir = TempDir::new();
    let go = dir.0.join("go.fifo");
    let short_pid = dir.0.join("short.pid");
    let go_c = std::ffi::CString::new(go.to_str().unwrap()).unwrap();
    // SAFETY: `go_c` is a valid path.
    assert_eq!(unsafe { libc::mkfifo(go_c.as_ptr(), 0o600) }, 0);

    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "short-lived",
                    "steps": [
                        {
                            "kind": "spawn",
                            "pid_file": dir.0.join("parent.pid").to_str().unwrap(),
                            "detach": false,
                            // The parent starts nothing until it is told to.
                            // Then it runs a child that ends at once, waits
                            // for it itself, and stays, so the child is never
                            // Lever's to wait for.
                            "command": format!(
                                "read go < '{}'; sh -c 'echo $$ > \"$1\"; exit 7' sh '{}'; sleep 3",
                                go.display(),
                                short_pid.display()
                            )
                        },
                        {
                            "kind": "mcp_call",
                            "id": "call-short",
                            "tool": "wait",
                            "arguments": {
                                "on": "process_exited",
                                "timeout_ms": 1500
                            },
                            "reply": "SHORT={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, None);
    let mut peer = handshake(&lever.person);

    let (tid, turn) = send(&mut peer, None, "short-lived");
    // Give the wait time to reach Lever, then tell the parent to go. The
    // FIFO opens for writing once the parent has it open for reading.
    std::thread::sleep(Duration::from_millis(700));
    let mut fifo = None;
    wait_until("the parent to read its FIFO", || {
        use std::os::unix::fs::OpenOptionsExt;
        fifo = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&go)
            .ok();
        fifo.is_some()
    });
    std::io::Write::write_all(&mut fifo.unwrap(), b"go\n").unwrap();

    let events = turn_events(&mut peer, &tid, turn);
    assert_eq!(events.last().unwrap()["event"], "done");
    let text = text_of(&events);
    let res: Value = serde_json::from_str(text.strip_prefix("SHORT=").expect(&text))
        .unwrap_or_else(|e| panic!("bad json ({e}): {text}"));
    let expected_pid: u64 = std::fs::read_to_string(&short_pid).unwrap().trim().parse().unwrap();
    assert_eq!(res["matched"], true, "{res}");
    assert_eq!(res["process"]["pid"], expected_pid, "{res}");
    assert_eq!(res["process"]["exit_code"], 7, "{res}");

    lever.kill_and_wait();
}
