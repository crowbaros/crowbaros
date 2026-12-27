//! A fake Fulcrum for Lever's tests: its manager socket, each thread's
//! socket, and the windows each thread's desktop context shows.

use super::wait_until;
use fulcrum_wire::protocol::crowbar_agent_v1::{
    crowbar_agent_clipboard_read_v1, crowbar_agent_context_v1, crowbar_agent_manager_v1, crowbar_agent_op_v1,
    crowbar_agent_ops_v1, crowbar_thread_socket_v1,
};
use fulcrum_wire::protocol::wayland::{wl_callback, wl_display, wl_registry};
use fulcrum_wire::{ArgReader, ArgWriter, Connection, ConnectionError, DynamicNewId, Encode, NewId};
use std::collections::{HashMap, HashSet};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub(crate) const DISPLAY_ID: u32 = 1;

#[derive(Clone, Debug)]
pub(crate) struct FakeWindow {
    pub id: String,
    pub app_id: String,
    pub title: String,
    pub workspace: u32,
}

#[derive(Default)]
pub(crate) struct FakeFulcrumState {
    pub manager_version: u32,
    pub thread_allowances: Option<bool>,
    /// Windows visible on every watcher unless filtered by `visible_threads`.
    pub windows: Vec<(FakeWindow, Option<HashSet<String>>)>,
    /// Generation bumped on every mutation so connected watchers push diffs.
    pub version: u64,
    thread_told_version: HashMap<String, u64>,
    /// Whether the manager connection bound `crowbar_agent_context_v1`.
    pub manager_context_bound: bool,
    /// When true, thread sockets omit `crowbar_agent_context_v1` to simulate a
    /// scoped watcher setup failure.
    pub omit_thread_context: bool,
    /// Count of `crowbar_agent_ops_v1.wait` requests received on thread sockets.
    pub draw_waits_started: usize,
    /// Count of `crowbar_agent_op_v1.destroy` requests received while a draw wait was parked.
    pub draw_waits_destroyed: usize,
    /// When true, thread socket connections accept and stall before answering
    /// `wl_display.sync` to simulate a stalled Wayland handshake.
    pub stall_thread_handshake: bool,
    /// Count of thread socket connections that received `wl_display.sync` while stalled.
    pub stalled_handshakes: usize,
    /// When true, Lever's manager connection is neither read nor answered,
    /// as when Fulcrum hangs, and no change is pushed on it.
    pub stall_manager: bool,
    pub disconnect_manager: bool,
    pub disconnect_opening_socket: Option<String>,
    pub visiting: Option<String>,
    /// The `version` Lever's manager connection was last told.
    pub manager_told_version: u64,
    manager_refreshes: usize,
    pub manager_connections: usize,
    thread_socket_refusal: Option<&'static str>,
    /// When true, a thread socket's accept queue is full before Lever is told
    /// the socket's path, so Lever's first connection to it finds no room.
    pub fill_new_thread_queues: bool,
    pub thread_socket_paths: HashMap<String, PathBuf>,
    pub window_owners: HashMap<String, String>,
    pub shares: Option<HashSet<(String, String)>>,
    pub clipboard_and_selection: Option<(String, String)>,
    pub locked: bool,
    pub disconnect_thread: Option<String>,
    pub simulated_cgroups: Option<PathBuf>,
    pub input: Vec<(String, String)>,
    pub step_in_after: Option<usize>,
    pub stop: bool,
}

impl FakeFulcrumState {
    pub(crate) fn open_window(&mut self, win: FakeWindow, visible_threads: Option<HashSet<String>>) {
        self.windows.push((win, visible_threads));
        self.version += 1;
    }

    pub(crate) fn close_window(&mut self, id: &str) {
        self.windows.retain(|(w, _)| w.id != id);
        self.version += 1;
    }

    fn may_use(&self, thread: &str, target: &str) -> bool {
        self.window_owners.get(target).is_some_and(|owner| owner == thread)
            || self
                .shares
                .as_ref()
                .is_none_or(|shares| shares.contains(&(thread.to_owned(), target.to_owned())))
    }

    pub(crate) fn windows_for(&self, thread_id: Option<&str>) -> Vec<FakeWindow> {
        self.windows
            .iter()
            .filter(|(_, allowed)| match (allowed, thread_id) {
                (None, _) => true,
                // Manager socket (None) sees all windows; per-thread sockets filter by visible_threads.
                (Some(_), None) => true,
                (Some(set), Some(tid)) => set.contains(tid),
            })
            .map(|(w, _)| w.clone())
            .collect()
    }
}

pub(crate) struct FakeFulcrum {
    pub socket: PathBuf,
    pub state: Arc<Mutex<FakeFulcrumState>>,
    pub handle: Option<JoinHandle<()>>,
}

impl FakeFulcrum {
    pub(crate) fn start(dir: &Path, initial_windows: Vec<FakeWindow>) -> Self {
        let socket = dir.join("fulcrum-wl");
        let thread_dir = dir.join("threads");
        std::fs::create_dir_all(&thread_dir).unwrap();
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();

        let state = Arc::new(Mutex::new(FakeFulcrumState {
            manager_version: 1,
            windows: initial_windows.into_iter().map(|w| (w, None)).collect(),
            version: 1,
            ..FakeFulcrumState::default()
        }));
        let state_bg = Arc::clone(&state);
        let handle = std::thread::spawn(move || {
            let mut workers: Vec<JoinHandle<()>> = Vec::new();
            while !state_bg.lock().unwrap().stop {
                match listener.accept() {
                    Ok((stream, _)) => {
                        state_bg.lock().unwrap().manager_connections += 1;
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

    pub(crate) fn wait_thread_told(&self, thread_id: &str) {
        wait_until(&format!("the desktop snapshot for {thread_id}"), || {
            let st = self.state.lock().unwrap();
            st.thread_told_version.get(thread_id).is_some_and(|v| *v >= st.version)
        });
    }

    pub(crate) fn open_window(&self, id: &str, app_id: &str, title: &str, workspace: u32) {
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

    pub(crate) fn open_window_for_threads(
        &self,
        id: &str,
        app_id: &str,
        title: &str,
        workspace: u32,
        threads: &[&str],
    ) {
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

    pub(crate) fn close_window(&self, id: &str) {
        self.state.lock().unwrap().close_window(id);
    }

    pub(crate) fn set_omit_thread_context(&self, omit: bool) {
        self.state.lock().unwrap().omit_thread_context = omit;
    }

    pub(crate) fn wait_draw_waits_started(&self, expected: usize) {
        wait_until(&format!("{expected} draw wait(s) started"), || {
            self.state.lock().unwrap().draw_waits_started >= expected
        });
    }

    pub(crate) fn draw_waits_destroyed(&self) -> usize {
        self.state.lock().unwrap().draw_waits_destroyed
    }

    pub(crate) fn set_stall_thread_handshake(&self, stall: bool) {
        self.state.lock().unwrap().stall_thread_handshake = stall;
    }

    pub(crate) fn wait_stalled_handshake(&self) {
        wait_until("stalled thread handshake", || {
            self.state.lock().unwrap().stalled_handshakes >= 1
        });
    }

    pub(crate) fn wait_manager_told(&self) {
        wait_until("the change pushed to Lever", || {
            let st = self.state.lock().unwrap();
            st.manager_told_version >= st.version
        });
    }

    pub(crate) fn set_stall_manager(&self, stall: bool) {
        self.state.lock().unwrap().stall_manager = stall;
    }

    pub(crate) fn refuse_thread_sockets(&self, reason: &'static str) {
        self.state.lock().unwrap().thread_socket_refusal = Some(reason);
    }

    pub(crate) fn set_new_thread_sockets_take_no_connection(&self) {
        self.state.lock().unwrap().fill_new_thread_queues = true;
    }

    pub(crate) fn thread_socket_path(&self, thread_id: &str) -> PathBuf {
        wait_until(&format!("thread socket path for {thread_id}"), || {
            self.state.lock().unwrap().thread_socket_paths.contains_key(thread_id)
        });
        self.state.lock().unwrap().thread_socket_paths[thread_id].clone()
    }
}

impl Drop for FakeFulcrum {
    fn drop(&mut self) {
        self.state.lock().unwrap().stop = true;
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

pub(crate) fn wl_send(conn: &mut Connection, object: u32, msg: impl Encode) {
    let mut writer = ArgWriter::default();
    let op = msg.opcode();
    msg.encode(&mut writer);
    let (bytes, fds) = writer.finish(object, op).unwrap();
    let _ = conn.queue(bytes, fds);
    let _ = conn.flush();
}

pub(crate) fn emit_context_batch(
    conn: &mut Connection,
    ctx_id: u32,
    sent: &mut HashMap<String, FakeWindow>,
    curr: &[FakeWindow],
    state: &Mutex<FakeFulcrumState>,
) {
    let curr_map: HashMap<String, FakeWindow> = curr.iter().cloned().map(|w| (w.id.clone(), w)).collect();
    let removed: Vec<String> = sent.keys().filter(|id| !curr_map.contains_key(*id)).cloned().collect();
    for id in removed {
        sent.remove(&id);
        wl_send(conn, ctx_id, crowbar_agent_context_v1::Event::WindowClosed { id });
    }
    let visiting = state.lock().unwrap().visiting.clone();
    for (id, w) in &curr_map {
        let changed = w.workspace == 0
            || sent
                .get(id)
                .is_none_or(|old| old.app_id != w.app_id || old.title != w.title || old.workspace != w.workspace);
        if changed {
            sent.insert(id.clone(), w.clone());
            let thread = state.lock().unwrap().window_owners.get(&w.id).cloned();
            let shown = w.workspace != 0 || (visiting.is_some() && visiting == thread);
            wl_send(
                conn,
                ctx_id,
                crowbar_agent_context_v1::Event::Window {
                    id: w.id.clone(),
                    app_id: w.app_id.clone(),
                    title: w.title.clone(),
                    workspace: w.workspace,
                    display: shown.then(|| "DP-1".to_string()),
                    mode: crowbar_agent_context_v1::window_mode::FLOATING,
                    x: 0,
                    y: 0,
                    width: 800,
                    height: 600,
                    attention: 0,
                    thread,
                },
            );
            wl_send(
                conn,
                ctx_id,
                crowbar_agent_context_v1::Event::WindowMinimized {
                    id: w.id.clone(),
                    minimized: 0,
                },
            );
        }
    }
    wl_send(
        conn,
        ctx_id,
        crowbar_agent_context_v1::Event::Visiting { thread: visiting },
    );
    wl_send(conn, ctx_id, crowbar_agent_context_v1::Event::Done);
}

pub(crate) fn serve_manager_conn(stream: UnixStream, thread_dir: PathBuf, state: Arc<Mutex<FakeFulcrumState>>) {
    let _ = stream.set_nonblocking(true);
    let mut conn = Connection::new(stream).unwrap();
    let mut registry_id: Option<u32> = None;
    let mut manager_id: Option<u32> = None;
    let mut context_id: Option<u32> = None;
    let mut last_ver: u64 = 0;
    let mut sent_windows: HashMap<String, FakeWindow> = HashMap::new();
    let mut thread_workers: Vec<JoinHandle<()>> = Vec::new();
    let mut next_sock_num: u64 = 1;
    let mut filled_queues = Vec::new();

    'manager: while !state.lock().unwrap().stop {
        if std::mem::take(&mut state.lock().unwrap().disconnect_manager) {
            break;
        }
        if state.lock().unwrap().stall_manager {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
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
                                    version: state.lock().unwrap().manager_version,
                                },
                            );
                            wl_send(
                                &mut conn,
                                registry.0,
                                wl_registry::Event::Global {
                                    name: 2,
                                    interface: crowbar_agent_context_v1::NAME.into(),
                                    version: crowbar_agent_context_v1::VERSION,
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
                                workspace: wins.first().map_or(1, |w| w.workspace.max(1)),
                                active_window: wins.first().map(|w| w.id.clone()),
                                locked: u32::from(state.lock().unwrap().locked),
                                pointer_display: Some("DP-1".into()),
                            },
                        );
                        wl_send(
                            &mut conn,
                            id,
                            crowbar_agent_context_v1::Event::Display {
                                name: "DP-1".into(),
                                width: 1280,
                                height: 960,
                                x: 0,
                                y: 0,
                                scale: 120,
                            },
                        );
                        emit_context_batch(&mut conn, id, &mut sent_windows, &wins, &state);
                        last_ver = ver;
                        state.lock().unwrap().manager_told_version = ver;
                    }
                }
            } else if manager_id == Some(obj) {
                if let Ok(req) = crowbar_agent_manager_v1::Request::decode(msg.header.opcode, &mut reader) {
                    match req {
                        crowbar_agent_manager_v1::Request::CreateThreadSocket {
                            id: NewId(sock_obj),
                            thread_id,
                        } => {
                            if state
                                .lock()
                                .unwrap()
                                .disconnect_opening_socket
                                .take_if(|id| id == &thread_id)
                                .is_some()
                            {
                                break 'manager;
                            }
                            if let Some(reason) = state.lock().unwrap().thread_socket_refusal {
                                wl_send(
                                    &mut conn,
                                    sock_obj,
                                    crowbar_thread_socket_v1::Event::Failed { reason: reason.into() },
                                );
                                continue;
                            }
                            let sock_path = thread_dir.join(format!("t-{next_sock_num}"));
                            if let Some(root) = &state.lock().unwrap().simulated_cgroups {
                                let dir = root.join("threads").join(&thread_id);
                                std::fs::create_dir_all(&dir).unwrap();
                                if !dir.join("cgroup.procs").exists() {
                                    std::fs::write(dir.join("cgroup.procs"), "").unwrap();
                                }
                                std::fs::write(dir.join("cgroup.kill"), "").unwrap();
                                std::fs::write(dir.join("cgroup.events"), "populated 0\n").unwrap();
                            }
                            next_sock_num += 1;
                            let _ = std::fs::remove_file(&sock_path);
                            if state.lock().unwrap().fill_new_thread_queues {
                                filled_queues.push(super::full_socket::bind(&sock_path));
                            } else {
                                let listener = UnixListener::bind(&sock_path).unwrap();
                                listener.set_nonblocking(true).unwrap();
                                let st = Arc::clone(&state);
                                let tid = thread_id.clone();
                                thread_workers.push(std::thread::spawn(move || serve_thread_socket(listener, tid, st)));
                            }
                            state
                                .lock()
                                .unwrap()
                                .thread_socket_paths
                                .insert(thread_id, sock_path.clone());
                            wl_send(
                                &mut conn,
                                sock_obj,
                                crowbar_thread_socket_v1::Event::Ready {
                                    path: sock_path.display().to_string(),
                                },
                            );
                        }
                        crowbar_agent_manager_v1::Request::CheckThreadAllowances { serial, .. } => {
                            let allowed = state.lock().unwrap().thread_allowances.expect("version 3 manager");
                            wl_send(
                                &mut conn,
                                obj,
                                crowbar_agent_manager_v1::Event::ThreadAllowances {
                                    serial,
                                    allowed: u32::from(allowed),
                                },
                            );
                        }
                        crowbar_agent_manager_v1::Request::EndTurn { .. }
                        | crowbar_agent_manager_v1::Request::CloseUnseenWindows { .. }
                        | crowbar_agent_manager_v1::Request::CloseWindows { .. }
                        | crowbar_agent_manager_v1::Request::RevokeThreadShares { .. }
                        | crowbar_agent_manager_v1::Request::Destroy => {}
                    }
                }
            } else if context_id == Some(obj)
                && let Ok(crowbar_agent_context_v1::Request::Refresh) =
                    crowbar_agent_context_v1::Request::decode(msg.header.opcode, &mut reader)
            {
                let (ver, wins) = {
                    let mut st = state.lock().unwrap();
                    st.manager_refreshes += 1;
                    (st.version, st.windows_for(None))
                };
                emit_context_batch(&mut conn, obj, &mut sent_windows, &wins, &state);
                last_ver = ver;
                state.lock().unwrap().manager_told_version = ver;
            }
        }
        if let Some(ctx_id) = context_id {
            let (ver, wins) = {
                let st = state.lock().unwrap();
                (st.version, st.windows_for(None))
            };
            if ver != last_ver {
                emit_context_batch(&mut conn, ctx_id, &mut sent_windows, &wins, &state);
                last_ver = ver;
                state.lock().unwrap().manager_told_version = ver;
            }
        }
        let _ = conn.flush();
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(conn);
    for w in thread_workers {
        let _ = w.join();
    }
}

pub(crate) fn serve_thread_socket(listener: UnixListener, thread_id: String, state: Arc<Mutex<FakeFulcrumState>>) {
    let mut conns: Vec<JoinHandle<()>> = Vec::new();
    while !state.lock().unwrap().stop {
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

pub(crate) fn serve_thread_conn(stream: UnixStream, thread_id: String, state: Arc<Mutex<FakeFulcrumState>>) {
    let _ = stream.set_nonblocking(true);
    let mut conn = Connection::new(stream).unwrap();
    let mut registry_id: Option<u32> = None;
    let mut context_id: Option<u32> = None;
    let mut ops_id: Option<u32> = None;
    let mut pending_draw_op: Option<(u32, Instant)> = None;
    let mut flushed_version = 0;
    let mut last_ver: u64 = 0;
    let mut sent_windows: HashMap<String, FakeWindow> = HashMap::new();

    while !state.lock().unwrap().stop {
        if state.lock().unwrap().disconnect_thread.as_deref() == Some(&thread_id) {
            break;
        }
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
                                        version: crowbar_agent_context_v1::VERSION,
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
                            let st = state.lock().unwrap();
                            (st.version, st.windows_for(Some(&thread_id)))
                        };
                        wl_send(
                            &mut conn,
                            id,
                            crowbar_agent_context_v1::Event::State {
                                workspace: 1,
                                active_window: wins.first().map(|w| w.id.clone()),
                                locked: u32::from(state.lock().unwrap().locked),
                                pointer_display: Some("DP-1".into()),
                            },
                        );
                        emit_context_batch(&mut conn, id, &mut sent_windows, &wins, &state);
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
                emit_context_batch(&mut conn, obj, &mut sent_windows, &wins, &state);
                last_ver = ver;
            } else if ops_id == Some(obj)
                && let Ok(request) = crowbar_agent_ops_v1::Request::decode(msg.header.opcode, &mut reader)
            {
                use crowbar_agent_ops_v1::Request;
                match request {
                    Request::Wait {
                        id: NewId(op_id),
                        wait_ms,
                        ..
                    } => {
                        state.lock().unwrap().draw_waits_started += 1;
                        pending_draw_op = Some((op_id, Instant::now() + Duration::from_millis(u64::from(wait_ms))));
                    }
                    Request::Key { id, window_id, .. }
                    | Request::Text { id, window_id, .. }
                    | Request::Click { id, window_id, .. } => {
                        let mut st = state.lock().unwrap();
                        if !st.may_use(&thread_id, &window_id) {
                            wl_send(
                                &mut conn,
                                id.0,
                                crowbar_agent_op_v1::Event::Refused {
                                    reason: crowbar_agent_op_v1::reason::NOT_SHARED,
                                    message: "Not shared.".into(),
                                },
                            );
                            continue;
                        }
                        let stepped_in = st.step_in_after == Some(st.input.len());
                        st.input.push((thread_id.clone(), window_id));
                        let reply = if stepped_in {
                            crowbar_agent_op_v1::Event::Refused {
                                reason: crowbar_agent_op_v1::reason::STEPPED_IN,
                                message: "The person took input.".into(),
                            }
                        } else {
                            crowbar_agent_op_v1::Event::Done { drawn: 1 }
                        };
                        wl_send(&mut conn, id.0, reply);
                    }
                    Request::ReadClipboard { id, .. } if !state.lock().unwrap().may_use(&thread_id, "clipboard") => {
                        wl_send(
                            &mut conn,
                            id.0,
                            crowbar_agent_clipboard_read_v1::Event::Refused {
                                reason: crowbar_agent_clipboard_read_v1::reason::NOT_SHARED,
                                message: "Not shared.".into(),
                            },
                        );
                    }
                    Request::ReadClipboard { id, kind, .. }
                        if kind == crowbar_agent_ops_v1::clipboard_kind::CLIPBOARD_AND_SELECTION =>
                    {
                        use crowbar_agent_clipboard_read_v1::Event;
                        use std::io::Write;
                        if let Some((clip, selected)) = state.lock().unwrap().clipboard_and_selection.take() {
                            let text = |s: String| {
                                let (read, mut write) = std::io::pipe().unwrap();
                                write.write_all(s.as_bytes()).unwrap();
                                read.into()
                            };
                            wl_send(
                                &mut conn,
                                id.0,
                                Event::Clipboard {
                                    mime_type: "text/plain".into(),
                                    fd: text(clip),
                                },
                            );
                            wl_send(
                                &mut conn,
                                id.0,
                                Event::Selection {
                                    mime_type: "text/plain".into(),
                                    fd: text(selected),
                                },
                            );
                            wl_send(&mut conn, id.0, Event::Done);
                        }
                    }
                    _ => {}
                }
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
                emit_context_batch(&mut conn, ctx_id, &mut sent_windows, &wins, &state);
                last_ver = ver;
            }
        }
        if matches!(conn.flush(), Ok(true)) && last_ver > flushed_version {
            state
                .lock()
                .unwrap()
                .thread_told_version
                .insert(thread_id.clone(), last_ver);
            flushed_version = last_ver;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}
