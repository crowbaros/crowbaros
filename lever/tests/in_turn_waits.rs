//! End-to-end integration tests for in-turn event waits against
//! `crowbar-stub-harness` (ADR 0052, #590).

mod common;

use common::*;
use fulcrum_wire::protocol::crowbar_agent_v1::{
    crowbar_agent_context_v1, crowbar_agent_manager_v1, crowbar_thread_socket_v1,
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
                            let tlistener = UnixListener::bind(&sock_path).unwrap();
                            tlistener.set_nonblocking(true).unwrap();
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
                            wl_send(&mut conn, callback.0, wl_callback::Event::Done { callback_data: 1 });
                        }
                        wl_display::Request::GetRegistry { registry } => {
                            registry_id = Some(registry.0);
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
                    }
                }
            } else if registry_id == Some(obj) {
                if let Ok(wl_registry::Request::Bind {
                    id: DynamicNewId { interface, id, .. },
                    ..
                }) = wl_registry::Request::decode(msg.header.opcode, &mut reader)
                    && interface == crowbar_agent_context_v1::NAME
                {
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
            }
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
    assert!(
        acts.iter()
            .any(|a| a["state"] == "failed" && a["detail"].as_str().unwrap_or("").contains("stopped")),
        "expected stopped wait act in record, got: {acts:?}"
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
