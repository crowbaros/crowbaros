// SPDX-License-Identifier: MIT
//! The `crowbar` command's actions on windows against a scripted Fulcrum: a
//! Unix-socket peer that speaks `crowbar_windows_v1` with fulcrum-wire's own
//! codec, as Fulcrum does. A thread's `apps start` is here too: it tells
//! Fulcrum on the thread's own socket before it starts anything (#612).

use fulcrum_wire::protocol::crowbar_windows_v1::{crowbar_windows_list_v1, crowbar_windows_op_v1, crowbar_windows_v1};
use fulcrum_wire::protocol::wayland::{wl_callback, wl_display, wl_registry};
use fulcrum_wire::{ArgReader, ArgWriter, Connection, ConnectionError, Encode};
use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static SEQ: AtomicU64 = AtomicU64::new(0);

/// One listed window: ID, app ID, title, workspace, display, focus, and minimized.
type ScriptedWindow = (
    &'static str,
    &'static str,
    &'static str,
    u32,
    Option<&'static str>,
    bool,
    bool,
);

/// What the scripted Fulcrum answers.
#[derive(Clone)]
enum Script {
    Done(Vec<ScriptedWindow>),
    Owned(u32, Vec<ScriptedWindow>, Vec<&'static str>),
    /// Offers the global at v3 (legacy, no `window_minimized` or minimize ops)
    /// and answers list/close/etc. done.
    DoneV3(Vec<ScriptedWindow>),
    /// Offers the global and refuses every request.
    Refuse(u32, &'static str),
    /// Offers no `crowbar_windows_v1`.
    NoGlobal,
    /// Offers the global and never answers a request.
    Silent,
}

struct Peer {
    path: PathBuf,
    handle: Option<JoinHandle<Vec<String>>>,
}

impl Peer {
    /// Listens at `path` and serves one connection by `script`, if one comes
    /// within five seconds.
    fn start(path: &Path, script: Script) -> Self {
        let listener = UnixListener::bind(path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let handle = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
                    Err(_) => return Vec::new(),
                }
            };
            serve(
                Connection::new(stream).unwrap(),
                script,
                Instant::now() + Duration::from_secs(30),
            )
        });
        Self {
            path: path.to_path_buf(),
            handle: Some(handle),
        }
    }

    /// What the client asked, one line per request on `crowbar_windows_v1`.
    fn requests(mut self) -> Vec<String> {
        self.handle.take().unwrap().join().unwrap()
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn send(conn: &mut Connection, object: u32, event: impl Encode) {
    let mut writer = ArgWriter::default();
    let opcode = event.opcode();
    event.encode(&mut writer);
    let (bytes, fds) = writer.finish(object, opcode).unwrap();
    conn.queue(bytes, fds).unwrap();
    while !conn.flush().unwrap() {
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn serve(mut conn: Connection, script: Script, deadline: Instant) -> Vec<String> {
    const GLOBAL_NAME: u32 = 7;
    let mut seen = Vec::new();
    let mut registry = 0;
    let mut windows = 0;
    let offered_version = match script {
        Script::DoneV3(_) => 3,
        Script::Owned(version, ..) => version,
        _ => crowbar_windows_v1::VERSION,
    };
    while Instant::now() < deadline {
        let Some(msg) = conn.next_message().unwrap() else {
            match conn.fill() {
                Ok(0) => {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Ok(_) => continue,
                Err(ConnectionError::Closed) => break,
                Err(e) => panic!("peer read failed: {e}"),
            }
        };
        let mut reader = ArgReader::new(&msg.body, conn.fds());
        if msg.header.object == 1 {
            match wl_display::Request::decode(msg.header.opcode, &mut reader).unwrap() {
                wl_display::Request::GetRegistry { registry: id } => {
                    registry = id.0;
                    send(
                        &mut conn,
                        registry,
                        wl_registry::Event::Global {
                            name: 1,
                            interface: "wl_compositor".into(),
                            version: 6,
                        },
                    );
                    if !matches!(script, Script::NoGlobal) {
                        send(
                            &mut conn,
                            registry,
                            wl_registry::Event::Global {
                                name: GLOBAL_NAME,
                                interface: crowbar_windows_v1::NAME.into(),
                                version: offered_version,
                            },
                        );
                    }
                }
                wl_display::Request::Sync { callback } => {
                    send(&mut conn, callback.0, wl_callback::Event::Done { callback_data: 0 });
                }
            }
        } else if msg.header.object == registry {
            let wl_registry::Request::Bind { name, id } =
                wl_registry::Request::decode(msg.header.opcode, &mut reader).unwrap();
            assert_eq!(name, GLOBAL_NAME);
            assert_eq!(id.interface, crowbar_windows_v1::NAME);
            assert_eq!(id.version, offered_version);
            windows = id.id;
        } else if msg.header.object == windows {
            let request = crowbar_windows_v1::Request::decode(msg.header.opcode, &mut reader).unwrap();
            let is_close = matches!(request, crowbar_windows_v1::Request::CloseWindow { .. });
            let (line, answer_id, is_list) = match request {
                crowbar_windows_v1::Request::List { id } => ("list".to_string(), id.0, true),
                crowbar_windows_v1::Request::ShowWorkspace { id, workspace } => {
                    (format!("show_workspace {workspace}"), id.0, false)
                }
                crowbar_windows_v1::Request::MoveWindow { id, window, workspace } => {
                    (format!("move_window {window} {workspace}"), id.0, false)
                }
                crowbar_windows_v1::Request::FocusWindow { id, window } => {
                    (format!("focus_window {window}"), id.0, false)
                }
                crowbar_windows_v1::Request::ArrangeAgentWorkspace {
                    id,
                    action,
                    thread,
                    window,
                    workspace,
                    visiting,
                } => {
                    let op = match action {
                        crowbar_windows_v1::workspace_action::VISIT => "visit",
                        crowbar_windows_v1::workspace_action::RETURN => "return",
                        crowbar_windows_v1::workspace_action::BRING_HERE => "bring_here",
                        _ => panic!("unknown arrangement {action}"),
                    };
                    (
                        format!(
                            "{op} {thread} {} {workspace} {}",
                            window.as_deref().unwrap_or("-"),
                            visiting.as_deref().unwrap_or("-")
                        ),
                        id.0,
                        false,
                    )
                }
                crowbar_windows_v1::Request::ActivateWindow { id, window, token } => {
                    (format!("activate_window {window} {token}"), id.0, false)
                }
                crowbar_windows_v1::Request::CloseWindow { id, window } => {
                    (format!("close_window {window}"), id.0, false)
                }
                crowbar_windows_v1::Request::MinimizeWindow { id, window } => {
                    (format!("minimize_window {window}"), id.0, false)
                }
                crowbar_windows_v1::Request::UnminimizeWindow { id, window } => {
                    (format!("unminimize_window {window}"), id.0, false)
                }
                crowbar_windows_v1::Request::StartingApp { id } => ("starting_app".to_string(), id.0, false),
                crowbar_windows_v1::Request::InhibitIdle { .. } => panic!("the CLI must not request idle inhibition"),
                crowbar_windows_v1::Request::Destroy => {
                    seen.push("destroy".to_string());
                    continue;
                }
            };
            seen.push(line);
            match (&script, is_list) {
                (Script::Done(list) | Script::DoneV3(list) | Script::Owned(_, list, _), true) => {
                    for (id, app_id, title, workspace, display, focused, minimized) in list {
                        send(
                            &mut conn,
                            answer_id,
                            crowbar_windows_list_v1::Event::Window {
                                id: id.to_string(),
                                app_id: app_id.to_string(),
                                title: title.to_string(),
                                workspace: *workspace,
                                display: display.map(str::to_string),
                                focused: u32::from(*focused),
                            },
                        );
                        if let Script::Owned(_, _, owned) = &script
                            && owned.contains(id)
                        {
                            send(
                                &mut conn,
                                answer_id,
                                crowbar_windows_list_v1::Event::WindowOwned { id: id.to_string() },
                            );
                        }
                        if offered_version >= 4 {
                            send(
                                &mut conn,
                                answer_id,
                                crowbar_windows_list_v1::Event::WindowMinimized {
                                    id: id.to_string(),
                                    minimized: u32::from(*minimized),
                                },
                            );
                        }
                    }
                    send(
                        &mut conn,
                        answer_id,
                        crowbar_windows_list_v1::Event::Done { workspace: 2 },
                    );
                }
                (Script::Done(_) | Script::DoneV3(_) | Script::Owned(..), false) if is_close => {
                    send(&mut conn, answer_id, crowbar_windows_op_v1::Event::Closed);
                }
                (Script::Done(_) | Script::DoneV3(_) | Script::Owned(..), false) => {
                    send(&mut conn, answer_id, crowbar_windows_op_v1::Event::Done);
                }
                (Script::Refuse(reason, message), true) => send(
                    &mut conn,
                    answer_id,
                    crowbar_windows_list_v1::Event::Refused {
                        reason: *reason,
                        message: message.to_string(),
                    },
                ),
                (Script::Refuse(reason, message), false) => send(
                    &mut conn,
                    answer_id,
                    crowbar_windows_op_v1::Event::Refused {
                        reason: *reason,
                        message: message.to_string(),
                    },
                ),
                (Script::Silent | Script::NoGlobal, _) => {}
            }
        }
    }
    seen
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        // Short, so a socket path inside stays under the 108-byte limit.
        let dir = PathBuf::from("/tmp").join(format!("cbw-{label}-{}-{}-{id}", std::process::id(), stamp % 1_000_000));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn crowbar(args: &[&str], env: &[(&str, &Path)], stdin: Option<&str>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_crowbar"));
    cmd.args(args)
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() });
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap();
    if let Some(input) = stdin {
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    }
    child.wait_with_output().unwrap()
}

fn json_error(out: &Output) -> (String, String) {
    let value: Value = serde_json::from_slice(&out.stderr)
        .unwrap_or_else(|e| panic!("stderr is not JSON ({e}): {}", String::from_utf8_lossy(&out.stderr)));
    (
        value["error"]["kind"].as_str().unwrap().to_string(),
        value["error"]["message"].as_str().unwrap().to_string(),
    )
}

#[test]
fn the_person_lists_and_arranges_windows_through_the_actions_socket() {
    let dir = TempDir::new("person");
    let sock = dir.0.join("actions");
    let env = [("CROWBAR_ACTIONS_SOCKET", sock.as_path())];

    let peer = Peer::start(
        &sock,
        Script::Done(vec![
            ("0x2", "foot", "~/src", 2, Some("HDMI-A-1"), true, false),
            ("0x1f", "", "Notes", 4, None, false, true),
        ]),
    );
    let out = crowbar(&["windows", "list", "--json"], &env, None);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        value,
        json!({
            "workspace": 2,
            "windows": [
                {"id": "0x2", "app_id": "foot", "title": "~/src", "workspace": 2, "display": "HDMI-A-1", "focused": true, "minimized": false},
                {"id": "0x1f", "app_id": "", "title": "Notes", "workspace": 4, "display": null, "focused": false, "minimized": true}
            ]
        })
    );
    assert_eq!(peer.requests(), ["list", "destroy"]);

    let peer = Peer::start(
        &sock,
        Script::Done(vec![
            ("0x2", "foot", "~/src", 2, Some("HDMI-A-1"), true, false),
            ("0x1f", "", "Notes", 4, None, false, true),
        ]),
    );
    let out = crowbar(&["windows", "list"], &env, None);
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.starts_with("Workspace 2 shows.\n"), "{text}");
    assert!(text.contains("* 0x2"), "{text}");
    assert!(text.contains("minimized"), "{text}");
    drop(peer);

    let cases: [(&[&str], Option<&str>, &str, Value); 10] = [
        (
            &["workspaces", "show", "--workspace", "3", "--json"],
            None,
            "show_workspace 3",
            json!({"workspace": 3, "shown": true}),
        ),
        (
            &["workspaces", "show", "4", "--json"],
            None,
            "show_workspace 4",
            json!({"workspace": 4, "shown": true}),
        ),
        (
            &["windows", "move", "--window", "0x2", "--workspace=5", "--json"],
            None,
            "move_window 0x2 5",
            json!({"window": "0x2", "workspace": 5, "moved": true}),
        ),
        (
            &["windows", "focus", "0x1f", "--json"],
            None,
            "focus_window 0x1f",
            json!({"window": "0x1f", "focused": true}),
        ),
        (
            &["windows", "minimize", "0x2", "--json"],
            None,
            "minimize_window 0x2",
            json!({"window": "0x2", "minimized": true}),
        ),
        (
            &["windows", "minimize", "--window", "0x1f", "--json"],
            None,
            "minimize_window 0x1f",
            json!({"window": "0x1f", "minimized": true}),
        ),
        (
            &["windows", "unminimize", "0x1f", "--json"],
            None,
            "unminimize_window 0x1f",
            json!({"window": "0x1f", "unminimized": true}),
        ),
        (
            &["windows", "unminimize", "--json", "--input", "-"],
            Some(r#"{"window":"0x2"}"#),
            "unminimize_window 0x2",
            json!({"window": "0x2", "unminimized": true}),
        ),
        (
            &["windows", "close", "--json", "--input", "-"],
            Some(r#"{"window":"0xabc"}"#),
            "close_window 0xabc",
            json!({"window": "0xabc", "closed": true}),
        ),
        (
            &["windows", "move", "0x2", "9", "--json"],
            None,
            "move_window 0x2 9",
            json!({"window": "0x2", "workspace": 9, "moved": true}),
        ),
    ];
    for (args, stdin, request, expected) in cases {
        let peer = Peer::start(&sock, Script::Done(Vec::new()));
        let out = crowbar(args, &env, stdin);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let value: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(value, expected, "{args:?}");
        assert_eq!(peer.requests(), [request, "destroy"], "{args:?}");
    }

    let peer = Peer::start(&sock, Script::Done(Vec::new()));
    let out = crowbar(&["windows", "close", "0x2"], &env, None);
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "0x2 closed.");
    drop(peer);

    let peer = Peer::start(&sock, Script::Done(Vec::new()));
    let out = crowbar(&["windows", "minimize", "0x2"], &env, None);
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "0x2 minimized.");
    drop(peer);

    let peer = Peer::start(&sock, Script::Done(Vec::new()));
    let out = crowbar(&["windows", "unminimize", "0x2"], &env, None);
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "0x2 unminimized.");
    drop(peer);
}

#[test]
fn windows_list_works_on_v3_fulcrum_while_minimize_and_unminimize_require_v4() {
    let dir = TempDir::new("legacy-v3");
    let sock = dir.0.join("actions");
    let env = [("CROWBAR_ACTIONS_SOCKET", sock.as_path())];

    let peer = Peer::start(
        &sock,
        Script::DoneV3(vec![("0x2", "foot", "~/src", 2, Some("HDMI-A-1"), true, true)]),
    );
    let out = crowbar(&["windows", "list", "--json"], &env, None);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        value,
        json!({
            "workspace": 2,
            "windows": [
                {"id": "0x2", "app_id": "foot", "title": "~/src", "workspace": 2, "display": "HDMI-A-1", "focused": true, "minimized": false}
            ]
        })
    );
    assert_eq!(peer.requests(), ["list", "destroy"]);

    for act in ["minimize", "unminimize"] {
        let peer = Peer::start(&sock, Script::DoneV3(Vec::new()));
        let out = crowbar(&["windows", act, "0x2", "--json"], &env, None);
        assert_eq!(out.status.code(), Some(4), "{act}");
        assert_eq!(json_error(&out).0, "unavailable", "{act}");
        assert!(peer.requests().is_empty(), "{act}");
    }
}

#[test]
fn fulcrums_refusals_become_error_kinds_and_exit_codes() {
    let dir = TempDir::new("refuse");
    let sock = dir.0.join("actions");
    let env = [("CROWBAR_ACTIONS_SOCKET", sock.as_path())];
    let cases = [
        (0, "The desktop is locked.", "unavailable", 4),
        (1, "The person is typing.", "conflict", 3),
        (2, "No window 0x2.", "invalid-input", 2),
        (3, "Malformed.", "invalid-input", 2),
    ];
    for (reason, message, kind, code) in cases {
        let peer = Peer::start(&sock, Script::Refuse(reason, message));
        let out = crowbar(&["windows", "focus", "0x2", "--json"], &env, None);
        assert_eq!(out.status.code(), Some(code), "reason {reason}");
        assert_eq!(json_error(&out), (kind.to_string(), message.to_string()));
        assert_eq!(peer.requests(), ["focus_window 0x2", "destroy"]);
    }

    let peer = Peer::start(&sock, Script::Refuse(0, "The desktop is locked."));
    let out = crowbar(&["windows", "list", "--json"], &env, None);
    assert_eq!(out.status.code(), Some(4));
    assert_eq!(json_error(&out).0, "unavailable");
    drop(peer);

    let peer = Peer::start(&sock, Script::Refuse(1, "The person is typing."));
    let out = crowbar(&["windows", "minimize", "0x2", "--json"], &env, None);
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(
        json_error(&out),
        ("conflict".to_string(), "The person is typing.".to_string())
    );
    assert_eq!(peer.requests(), ["minimize_window 0x2", "destroy"]);

    let peer = Peer::start(&sock, Script::Refuse(1, "The person is typing."));
    let out = crowbar(&["workspaces", "show", "2"], &env, None);
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap().trim(),
        "crowbar: conflict: The person is typing."
    );
    drop(peer);
}

#[test]
fn bad_input_is_refused_before_connecting() {
    let dir = TempDir::new("bad");
    let sock = dir.0.join("actions");
    let env = [("CROWBAR_ACTIONS_SOCKET", sock.as_path())];
    let peer = Peer::start(&sock, Script::Done(Vec::new()));
    let cases: [(&[&str], Option<&str>); 10] = [
        (&["workspaces", "show", "0", "--json"], None),
        (&["workspaces", "show", "--workspace", "10", "--json"], None),
        (&["workspaces", "show", "two", "--json"], None),
        (&["workspaces", "show", "--json"], None),
        (&["windows", "move", "0x2", "--json"], None),
        (&["windows", "focus", "0X2", "--json"], None),
        (&["windows", "close", "--window", "0x2", "0x3", "--json"], None),
        (&["windows", "focus", "--workspace", "2", "--json"], None),
        (&["windows", "list", "--json", "--input", "-"], Some(r#"{"all":true}"#)),
        (
            &["windows", "move", "--json", "--input", "-"],
            Some(r#"{"window":"0x2","workspace":2,"raise":true}"#),
        ),
    ];
    for (args, stdin) in cases {
        let out = crowbar(args, &env, stdin);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert_eq!(json_error(&out).0, "invalid-input", "{args:?}");
    }
    assert!(peer.requests().is_empty());
}

#[test]
fn the_door_is_the_threads_own_socket_and_never_the_persons() {
    let dir = TempDir::new("door");
    let person = dir.0.join("actions");
    let thread = dir.0.join("wayland-t1");

    let person_peer = Peer::start(&person, Script::Done(Vec::new()));
    let thread_peer = Peer::start(&thread, Script::Done(Vec::new()));
    let out = crowbar(
        &["workspaces", "show", "6", "--json"],
        &[
            ("CROWBAR_THREAD_ID", Path::new("t-1")),
            ("WAYLAND_DISPLAY", Path::new("wayland-t1")),
            ("XDG_RUNTIME_DIR", dir.0.as_path()),
            ("CROWBAR_ACTIONS_SOCKET", person.as_path()),
        ],
        None,
    );
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(thread_peer.requests(), ["show_workspace 6", "destroy"]);

    let out = crowbar(
        &["workspaces", "show", "6", "--json"],
        &[
            ("CROWBAR_THREAD_ID", Path::new("t-1")),
            ("CROWBAR_ACTIONS_SOCKET", person.as_path()),
        ],
        None,
    );
    assert_eq!(out.status.code(), Some(4));
    let (kind, message) = json_error(&out);
    assert_eq!(kind, "unavailable");
    assert!(message.contains("WAYLAND_DISPLAY"), "{message}");
    assert!(
        person_peer.requests().is_empty(),
        "a thread's call reached the person's door"
    );

    let out = crowbar(
        &["windows", "list", "--json"],
        &[("CROWBAR_ACTIONS_SOCKET", Path::new(""))],
        None,
    );
    assert_eq!(out.status.code(), Some(4));
    assert_eq!(json_error(&out).0, "unavailable");

    let out = crowbar(
        &["windows", "list", "--json"],
        &[("CROWBAR_ACTIONS_SOCKET", dir.0.join("missing").as_path())],
        None,
    );
    assert_eq!(out.status.code(), Some(4));
    assert_eq!(json_error(&out).0, "unavailable");
}

#[test]
fn a_fulcrum_without_the_protocol_or_an_answer_is_unavailable() {
    let dir = TempDir::new("missing");
    let sock = dir.0.join("actions");
    let env = [("CROWBAR_ACTIONS_SOCKET", sock.as_path())];

    let peer = Peer::start(&sock, Script::NoGlobal);
    let out = crowbar(&["windows", "list", "--json"], &env, None);
    assert_eq!(out.status.code(), Some(4));
    let (kind, message) = json_error(&out);
    assert_eq!(kind, "unavailable");
    assert!(message.contains("crowbar_windows_v1"), "{message}");
    assert!(peer.requests().is_empty());

    let peer = Peer::start(&sock, Script::Silent);
    let out = crowbar(&["windows", "focus", "0x2", "--json"], &env, None);
    assert_eq!(out.status.code(), Some(4));
    let (kind, message) = json_error(&out);
    assert_eq!(kind, "unavailable");
    assert!(message.contains("did not answer"), "{message}");
    assert_eq!(peer.requests(), ["focus_window 0x2"]);
}

/// A desktop and a launcher for a thread's `apps start`: one app, a `gio`
/// that writes down how it was run, and Base's launcher service, which
/// answers every launch ok and counts them.
struct AppsDesktop {
    dir: TempDir,
    desktop: PathBuf,
    gio_out: PathBuf,
    launcher: PathBuf,
    launches: std::sync::Arc<std::sync::Mutex<Vec<Value>>>,
}

impl AppsDesktop {
    fn new(label: &str) -> Self {
        let dir = TempDir::new(label);
        let apps = dir.0.join("data/applications");
        fs::create_dir_all(&apps).unwrap();
        let desktop = apps.join("com.example.Calc.desktop");
        fs::write(&desktop, "[Desktop Entry]\nType=Application\nName=Calc\nExec=calc %u\n").unwrap();
        let bin = dir.0.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let gio_out = dir.0.join("gio.out");
        let gio = bin.join("gio");
        super::cli::write_script(
            &gio,
            format!(
                "#!/bin/sh\n\
                 {{ echo \"args=$*\"; echo \"cwd=$PWD\"; echo \"display=$WAYLAND_DISPLAY\"; echo \"thread=$CROWBAR_THREAD_ID\"; \
                 echo \"pid=$$\"; echo \"pgid=$(cut -d' ' -f5 /proc/$$/stat)\"; }} > {}\n",
                gio_out.display()
            ),
        );

        let launcher = dir.0.join("launcher");
        let listener = UnixListener::bind(&launcher).unwrap();
        listener.set_nonblocking(true).unwrap();
        let launches = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = launches.clone();
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                let Ok((stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                let mut line = String::new();
                std::io::BufRead::read_line(&mut std::io::BufReader::new(&stream), &mut line).unwrap();
                seen.lock().unwrap().push(serde_json::from_str::<Value>(&line).unwrap());
                (&stream).write_all(b"{\"ok\":true}\n").unwrap();
            }
        });
        Self {
            dir,
            desktop,
            gio_out,
            launcher,
            launches,
        }
    }

    /// `crowbar apps start` with these arguments, as the person.
    fn command(&self, args: &[&str]) -> Command {
        self.app_action("start", args)
    }

    fn app_action(&self, act: &str, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_crowbar"));
        cmd.arg("apps")
            .arg(act)
            .args(args)
            .env_clear()
            .env("HOME", &self.dir.0)
            .env("XDG_DATA_DIRS", self.dir.0.join("data"))
            .env("PATH", format!("{}:/usr/bin:/bin", self.dir.0.join("bin").display()))
            .env("CROWBAR_LAUNCH_SOCKET", &self.launcher)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    fn start(&self, args: &[&str], thread_socket: Option<&Path>) -> Output {
        let mut cmd = self.command(args);
        if let Some(socket) = thread_socket {
            cmd.env("CROWBAR_THREAD_ID", "t-1").env("WAYLAND_DISPLAY", socket);
        }
        cmd.output().unwrap()
    }

    /// What `gio` was run with, once it has run.
    fn gio_run(&self) -> Option<String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Ok(text) = fs::read_to_string(&self.gio_out)
                && text.contains("pgid=")
            {
                return Some(text);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }

    fn launches(&self) -> Vec<Value> {
        // The launcher answers before the action returns; nothing is late.
        self.launches.lock().unwrap().clone()
    }
}

fn line<'a>(text: &'a str, key: &str) -> &'a str {
    text.lines()
        .find_map(|line| line.strip_prefix(&format!("{key}=")))
        .unwrap_or_else(|| panic!("no {key} in {text}"))
}

#[test]
fn a_threads_apps_start_opens_the_app_on_its_own_socket_and_never_reaches_the_launcher() {
    let desktop = AppsDesktop::new("thread-app");
    let socket = desktop.dir.0.join("thread");
    let peer = Peer::start(&socket, Script::Done(Vec::new()));

    let out = desktop.start(&["com.example.Calc.desktop", "--json"], Some(&socket));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        value,
        json!({"id": "com.example.Calc.desktop", "name": "Calc", "started": true, "for": "agent"})
    );
    assert_eq!(peer.requests(), ["starting_app", "destroy"]);
    let ran = desktop.gio_run().expect("gio ran");
    assert_eq!(line(&ran, "args"), format!("launch {}", desktop.desktop.display()));
    assert_eq!(line(&ran, "display"), socket.display().to_string());
    assert_eq!(line(&ran, "thread"), "t-1");
    // Launched app needs its own process group so Lever ending crowbar's group does not kill it.
    assert_eq!(line(&ran, "pgid"), line(&ran, "pid"));
    assert!(
        desktop.launches().is_empty(),
        "a thread's app went to the person's launcher"
    );
}

#[test]
fn a_threads_apps_start_for_the_person_tells_fulcrum_and_then_goes_through_the_launcher() {
    let desktop = AppsDesktop::new("thread-person");
    let socket = desktop.dir.0.join("thread");
    let peer = Peer::start(&socket, Script::Done(Vec::new()));

    let out = desktop.start(
        &["com.example.Calc.desktop", "--for", "person", "--json"],
        Some(&socket),
    );
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["for"], "person");
    assert_eq!(peer.requests(), ["starting_app", "destroy"]);
    assert_eq!(
        desktop.launches(),
        [json!({"op": "launch", "desktop": desktop.desktop.to_str().unwrap()})]
    );
    assert!(
        !desktop.gio_out.exists(),
        "the person's app was started on the thread's socket"
    );
}

#[test]
fn a_thread_starts_no_app_when_fulcrum_cannot_hold_the_persons_keyboard() {
    let desktop = AppsDesktop::new("thread-refused");
    for args in [
        &["com.example.Calc.desktop", "--json"][..],
        &["com.example.Calc.desktop", "--for", "person", "--json"],
    ] {
        let socket = desktop.dir.0.join("silent");
        let _ = fs::remove_file(&socket);
        let out = desktop.start(args, Some(&socket));
        assert_eq!(json_error(&out).0, "unavailable", "{args:?}");
        let out = desktop.command(args).env("CROWBAR_THREAD_ID", "t-1").output().unwrap();
        assert_eq!(json_error(&out).0, "unavailable", "{args:?}");
    }
    assert!(!desktop.gio_out.exists());
    assert!(desktop.launches().is_empty());
}

#[test]
fn the_persons_apps_start_goes_through_the_launcher_and_has_no_agents_workspace() {
    let desktop = AppsDesktop::new("person-app");
    let out = desktop.start(&["com.example.Calc.desktop", "--json"], None);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["for"], "person");
    assert_eq!(desktop.launches().len(), 1);

    let out = desktop.start(&["com.example.Calc.desktop", "--for", "agent", "--json"], None);
    let (kind, message) = json_error(&out);
    assert_eq!(kind, "invalid-input");
    assert!(message.contains("thread"), "{message}");
    assert_eq!(desktop.launches().len(), 1);
    assert!(!desktop.gio_out.exists());
}

#[test]
fn folder_actions_keep_a_threads_windows_on_its_socket_and_use_its_chosen_folder() {
    for app in ["files", "terminal"] {
        let desktop = AppsDesktop::new(app);
        let folder = desktop.dir.0.join("Notes & sources");
        fs::create_dir(&folder).unwrap();
        let name = if app == "files" {
            "com.crowbaros.Files.desktop"
        } else {
            "foot.desktop"
        };
        let entry = desktop.desktop.with_file_name(name);
        fs::copy(&desktop.desktop, &entry).unwrap();
        let socket = desktop.dir.0.join("thread");
        let peer = Peer::start(&socket, Script::Done(Vec::new()));
        let out = desktop
            .app_action("open-folder", &[app, folder.to_str().unwrap(), "--json"])
            .env("CROWBAR_THREAD_ID", "t-7")
            .env("WAYLAND_DISPLAY", &socket)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(
            serde_json::from_slice::<Value>(&out.stdout).unwrap(),
            json!({"app":app, "path":folder, "for":"agent"})
        );
        assert_eq!(peer.requests(), ["starting_app", "destroy"]);
        let ran = desktop.gio_run().unwrap();
        assert_eq!(line(&ran, "display"), socket.to_str().unwrap());
        assert_eq!(line(&ran, "thread"), "t-7");
        if app == "terminal" {
            assert_eq!(line(&ran, "cwd"), folder.to_str().unwrap());
            assert_eq!(line(&ran, "args"), format!("launch {}", entry.display()));
        } else {
            assert_eq!(
                line(&ran, "args"),
                format!("launch -- {} {}", entry.display(), folder.display())
            );
        }
        assert!(desktop.launches().is_empty());
    }
}

#[test]
fn only_an_explicit_person_launch_reaches_the_persons_socket_from_a_thread() {
    let desktop = AppsDesktop::new("folder-person");
    let folder = desktop.dir.0.join("Book");
    fs::create_dir(&folder).unwrap();
    let socket = desktop.dir.0.join("thread");
    let peer = Peer::start(&socket, Script::Done(Vec::new()));
    let input = json!({"app":"terminal","path":folder,"for":"person"}).to_string();
    let command = || {
        let mut cmd = desktop.app_action("open-folder", &["--input", &input, "--json"]);
        cmd.env("CROWBAR_THREAD_ID", "t-4");
        cmd
    };
    let no_socket = command().output().unwrap();
    assert_eq!(json_error(&no_socket).0, "unavailable");
    assert!(desktop.launches().is_empty());
    let out = command().env("WAYLAND_DISPLAY", &socket).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(peer.requests(), ["starting_app", "destroy"]);
    let launches = desktop.launches();
    assert_eq!(launches.len(), 1);
    assert_eq!(launches[0]["op"], "open_folder");
    assert_eq!(launches[0]["folder"]["app"], "terminal");
    assert_eq!(launches[0]["folder"]["path"], folder.to_str().unwrap());
    assert!(launches[0]["folder"]["identity"].is_string());
    assert!(!desktop.gio_out.exists());
    let ordinary = desktop
        .app_action("open-folder", &["files", folder.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(ordinary.status.success());
    assert_eq!(desktop.launches()[1]["folder"]["app"], "files");
    for args in [
        vec!["files", folder.to_str().unwrap(), "--for", "agent"],
        vec!["files", "relative"],
        vec!["editor", folder.to_str().unwrap()],
        vec!["terminal", desktop.desktop.to_str().unwrap()],
        vec!["terminal", folder.to_str().unwrap(), "--command", "pwd"],
    ] {
        let failed = desktop.app_action("open-folder", &args).output().unwrap();
        assert!(!failed.status.success());
    }
    assert_eq!(desktop.launches().len(), 2);
}

#[test]
fn viewer_launches_follow_the_caller_and_a_person_offer_never_reaches_either_display() {
    let desktop = AppsDesktop::new("viewer");
    let bin = desktop.dir.0.join("bin");
    fs::copy(bin.join("gio"), bin.join(crowbar_protocol::viewer::VIEWER_PROGRAM)).unwrap();
    let input = desktop.dir.0.join("a draft.png");
    fs::write(&input, b"draft").unwrap();
    let path = input.to_str().unwrap();
    let socket = desktop.dir.0.join("thread");
    let _viewer =
        UnixListener::bind(crowbar_actions::viewer::jump_socket(&desktop.dir.0, None, "0x77").unwrap()).unwrap();
    let command = |args: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_crowbar"));
        cmd.arg("viewer")
            .args(args)
            .arg("--json")
            .env_clear()
            .env("PATH", &bin)
            .env("XDG_RUNTIME_DIR", &desktop.dir.0)
            .env("CROWBAR_LAUNCH_SOCKET", &desktop.launcher);
        cmd
    };
    let agent = |args: &[&str]| {
        command(args)
            .env("CROWBAR_THREAD_ID", "t-7")
            .env("WAYLAND_DISPLAY", &socket)
            .output()
            .unwrap()
    };
    let result = |o: Output| {
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        serde_json::from_slice::<Value>(&o.stdout).unwrap()
    };
    let offer = result(agent(&["compare", path, path, "--mode=swipe", "--for", "person"]));
    assert_eq!(
        offer,
        json!({"status":"offered","inspect":{"compare":{"paths":[input,input],"mode":"swipe","thread":"t-7","for":"person"}}})
    );
    assert_eq!(
        json_error(&agent(&["compare", path, path, "--thread", "t-8"])).0,
        "permission-denied"
    );
    assert_eq!(
        json_error(&agent(&[
            "open",
            "--input",
            &json!({"paths":[input],"requested":true}).to_string()
        ]))
        .0,
        "invalid-input"
    );
    assert!(!desktop.gio_out.exists());
    assert!(desktop.launches().is_empty());
    let peer = Peer::start(&socket, Script::Done(Vec::new()));
    assert_eq!(
        result(agent(&["compare", path, path, "--mode", "onion"]))["target"],
        "agent"
    );
    assert_eq!(peer.requests(), ["starting_app", "destroy"]);
    let ran = desktop.gio_run().unwrap();
    assert_eq!(line(&ran, "display"), socket.to_str().unwrap());
    assert_eq!(line(&ran, "thread"), "t-7");
    assert_eq!(
        line(&ran, "args"),
        format!("compare {path} {path} --mode onion --thread t-7")
    );
    assert!(desktop.launches().is_empty());
    assert_eq!(
        result(command(&["open", path, "--page", "2"]).output().unwrap())["target"],
        "person"
    );
    assert_eq!(desktop.launches()[0]["presentation"]["open"]["page"], 2);
    let peer = Peer::start(
        &socket,
        Script::Done(vec![("0x77", "com.crowbaros.Viewer", "", 2, None, false, false)]),
    );
    let jump = result(agent(&["jump", "0x77", "--page", "4", "--highlight", "text"]));
    assert_eq!(jump["status"], "offered");
    assert_eq!(jump["inspect"]["jump"]["citation"]["highlight"], "text");
    assert_eq!(jump["inspect"]["jump"]["instance"].as_array().unwrap().len(), 32);
    assert_eq!(desktop.launches().len(), 1);
    assert!(!peer.requests().iter().any(|op| op.contains("focus")));
}

#[test]
fn viewer_help_and_bad_inputs_are_available_without_a_display_or_reader() {
    for name in ["info", "page", "text", "frame", "open", "compare", "jump"] {
        let help = crowbar(&["viewer", name, "--help"], &[], None);
        assert!(help.status.success());
        assert!(
            String::from_utf8(help.stdout)
                .unwrap()
                .contains(&format!("crowbar viewer {name}"))
        );
    }
    for input in [
        vec!["page", "a", "--page", "0", "-o", "out.png"],
        vec!["page", "a", "--page", "1", "--region", "1,1,2", "-o", "out.png"],
        vec!["page", "a", "--page", "1", "--page", "2", "-o", "out.png"],
        vec!["text", "a", "--page", "1", "--search", "word"],
        vec!["frame", "a", "--at", "NaN", "-o", "out.png"],
        vec!["frame", "a", "--at", "1", "-o", "out.jpg"],
        vec!["jump", "0x2", "--highlight", "1,1,2,2"],
        vec!["open", "a", "--at", "1", "--page", "1"],
        vec!["compare", "a", "b", "--mode", "bad"],
        vec!["info", "--input", r#"{"path":"relative"}"#],
    ] {
        let mut args = vec!["viewer", "--json"];
        args.extend(input);
        assert_eq!(json_error(&crowbar(&args, &[], None)).0, "invalid-input", "{args:?}");
    }
}

#[test]
fn a_launchs_token_reaches_fulcrum_with_its_window_and_an_older_fulcrum_is_asked_nothing() {
    use crowbar_actions::windows::{Answer, SocketWindows, WindowOp, WindowsPort};
    if let Some(answer) = std::env::var_os("ACTIVATE_WINDOW_TEST") {
        let sent = SocketWindows::from_env().perform(&WindowOp::ActivateWindow {
            window: "0x1".into(),
            token: "0123abcd".into(),
        });
        match answer.to_str().unwrap() {
            "done" => assert_eq!(sent.unwrap(), Answer::Done(())),
            "refused" => assert!(matches!(sent.unwrap(), Answer::Refused(_))),
            "too_old" => assert_eq!(sent.unwrap_err().kind, crowbar_actions::ErrorKind::Unavailable),
            _ => panic!(),
        }
        return;
    }
    let root = TempDir::new("activate");
    let socket = root.0.join("actions");
    let refuse = Script::Refuse(crowbar_windows_op_v1::reason::INVALID_REQUEST, "no");
    let asked: &[&str] = &["activate_window 0x1 0123abcd", "destroy"];
    for (script, answer, seen) in [
        (Script::Done(Vec::new()), "done", asked),
        (refuse, "refused", asked),
        (Script::Owned(7, Vec::new(), Vec::new()), "too_old", &[]),
    ] {
        let peer = Peer::start(&socket, script);
        let result = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "windows::a_launchs_token_reaches_fulcrum_with_its_window_and_an_older_fulcrum_is_asked_nothing",
            ])
            .env_remove("CROWBAR_THREAD_ID")
            .env("CROWBAR_ACTIONS_SOCKET", &socket)
            .env("ACTIVATE_WINDOW_TEST", answer)
            .output()
            .unwrap();
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stdout));
        assert_eq!(peer.requests(), seen, "{answer}");
    }
}

#[test]
fn viewer_binds_only_the_fulcrum_id_of_its_own_window() {
    use crowbar_actions::viewer::{JumpServer, jump_socket};
    if let Some(mode) = std::env::var_os("VIEWER_WINDOW_TEST") {
        let root = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap());
        let server = JumpServer::from_env(|_| panic!());
        match mode.to_str().unwrap() {
            "own" => {
                let _server = server.unwrap().unwrap();
                assert!(jump_socket(&root, None, "0x2").unwrap().exists());
                assert!(!jump_socket(&root, None, "0x1").unwrap().exists());
            }
            "missing" | "locked" => assert!(server.unwrap().is_none()),
            "legacy" => assert_eq!(server.err().unwrap().kind, crowbar_actions::ErrorKind::Unavailable),
            "ambiguous" => assert_eq!(server.err().unwrap().kind, crowbar_actions::ErrorKind::Conflict),
            _ => panic!(),
        }
        return;
    }
    let root = TempDir::new("jump");
    let socket = root.0.join("actions");
    let windows = vec![
        ("0x1", "com.crowbaros.Viewer", "same", 1, None, true, false),
        ("0x2", "com.crowbaros.Viewer", "same", 2, None, false, true),
    ];
    for (mode, script) in [
        ("own", Script::Owned(6, windows.clone(), vec!["0x2"])),
        ("missing", Script::Owned(6, windows.clone(), vec![])),
        ("ambiguous", Script::Owned(6, windows.clone(), vec!["0x1", "0x2"])),
        ("legacy", Script::Owned(5, windows, vec!["0x2"])),
        (
            "locked",
            Script::Refuse(crowbar_windows_op_v1::reason::LOCKED, "Locked"),
        ),
    ] {
        let peer = Peer::start(&socket, script);
        let result = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "windows::viewer_binds_only_the_fulcrum_id_of_its_own_window"])
            .env_remove("CROWBAR_THREAD_ID")
            .env("CROWBAR_ACTIONS_SOCKET", &socket)
            .env("XDG_RUNTIME_DIR", &root.0)
            .env("VIEWER_WINDOW_TEST", mode)
            .output()
            .unwrap();
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stdout));
        if mode == "legacy" {
            assert!(peer.requests().is_empty());
        } else {
            assert_eq!(peer.requests(), ["list", "destroy"]);
        }
        assert!(!jump_socket(&root.0, None, "0x2").unwrap().exists());
    }
}

#[test]
fn arranging_one_threads_workspace_reaches_fulcrum_in_one_checked_request_or_fails_closed() {
    let dir = TempDir::new("arrange");
    let sock = dir.0.join("wayland");
    let env = [
        ("CROWBAR_THREAD_ID", Path::new("parent")),
        ("WAYLAND_DISPLAY", sock.as_path()),
    ];
    for (thing, act, mut args, visiting, request, expected) in [
        (
            "windows",
            "focus",
            json!({"window":"0x2"}),
            None,
            "visit two 0x2 4 -",
            json!({"window":"0x2","focused":true}),
        ),
        (
            "workspaces",
            "show",
            json!({"workspace":4}),
            Some("two"),
            "return two - 4 two",
            json!({"workspace":4,"shown":true}),
        ),
        (
            "windows",
            "move",
            json!({"window":"0x2","workspace":4}),
            Some("one"),
            "bring_here two 0x2 4 one",
            json!({"window":"0x2","workspace":4,"moved":true}),
        ),
    ] {
        args["expected"] = json!({"thread":"two","workspace":4});
        if let Some(thread) = visiting {
            args["expected"]["visiting"] = json!(thread);
        }
        let call = || crowbar(&[thing, act, "--json", "--input", "-"], &env, Some(&args.to_string()));
        let peer = Peer::start(&sock, Script::Done(Vec::new()));
        let out = call();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(serde_json::from_slice::<Value>(&out.stdout).unwrap(), expected);
        assert_eq!(peer.requests(), [request, "destroy"]);
        let old = Peer::start(&sock, Script::Owned(8, Vec::new(), Vec::new()));
        let out = call();
        assert!(!out.status.success());
        assert_eq!(json_error(&out).0, "unavailable");
        assert!(old.requests().is_empty());
    }
}
