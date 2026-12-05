// SPDX-License-Identifier: MIT
//! The `crowbar` command's actions on windows against a scripted Fulcrum: a
//! Unix-socket peer that speaks `crowbar_windows_v1` with fulcrum-wire's own
//! codec, as Fulcrum does.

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

/// One listed window: ID, app ID, title, workspace, display, and focus.
type ScriptedWindow = (
    &'static str,
    &'static str,
    &'static str,
    u32,
    Option<&'static str>,
    bool,
);

/// What the scripted Fulcrum answers.
#[derive(Clone)]
enum Script {
    /// Offers the global and answers every request done, listing these
    /// windows on workspace 2.
    Done(Vec<ScriptedWindow>),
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
            serve(Connection::new(stream).unwrap(), script, deadline)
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
    while Instant::now() < deadline {
        let msg = match conn.next_message().unwrap() {
            Some(msg) => msg,
            None => match conn.fill() {
                Ok(0) => {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Ok(_) => continue,
                Err(ConnectionError::Closed) => break,
                Err(e) => panic!("peer read failed: {e}"),
            },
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
                                version: 1,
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
            assert_eq!(id.version, 1);
            windows = id.id;
        } else if msg.header.object == windows {
            let request = crowbar_windows_v1::Request::decode(msg.header.opcode, &mut reader).unwrap();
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
                crowbar_windows_v1::Request::CloseWindow { id, window } => {
                    (format!("close_window {window}"), id.0, false)
                }
                crowbar_windows_v1::Request::Destroy => {
                    seen.push("destroy".to_string());
                    continue;
                }
            };
            seen.push(line);
            match (&script, is_list) {
                (Script::Done(list), true) => {
                    for (id, app_id, title, workspace, display, focused) in list {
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
                    }
                    send(
                        &mut conn,
                        answer_id,
                        crowbar_windows_list_v1::Event::Done { workspace: 2 },
                    );
                }
                (Script::Done(_), false) => send(&mut conn, answer_id, crowbar_windows_op_v1::Event::Done),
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
            ("0x2", "foot", "~/src", 2, Some("HDMI-A-1"), true),
            ("0x1f", "", "Notes", 4, None, false),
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
                {"id": "0x2", "app_id": "foot", "title": "~/src", "workspace": 2, "display": "HDMI-A-1", "focused": true},
                {"id": "0x1f", "app_id": "", "title": "Notes", "workspace": 4, "display": null, "focused": false}
            ]
        })
    );
    assert_eq!(peer.requests(), ["list", "destroy"]);

    let peer = Peer::start(
        &sock,
        Script::Done(vec![("0x2", "foot", "~/src", 2, Some("HDMI-A-1"), true)]),
    );
    let out = crowbar(&["windows", "list"], &env, None);
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.starts_with("Workspace 2 shows.\n"), "{text}");
    assert!(text.contains("* 0x2"), "{text}");
    drop(peer);

    let cases: [(&[&str], Option<&str>, &str, Value); 6] = [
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
            &["windows", "close", "--json", "--input", "-"],
            Some(r#"{"window":"0xabc"}"#),
            "close_window 0xabc",
            json!({"window": "0xabc", "asked_to_close": true}),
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
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "Asked 0x2 to close.");
    drop(peer);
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

    // A person at a terminal reads the kind and Fulcrum's message.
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
    // Nothing reached Fulcrum: the peer saw no connection at all.
    assert!(peer.requests().is_empty());
}

#[test]
fn the_door_is_the_threads_own_socket_and_never_the_persons() {
    let dir = TempDir::new("door");
    let person = dir.0.join("actions");
    let thread = dir.0.join("wayland-t1");

    // A thread's call goes to its WAYLAND_DISPLAY, here relative to
    // XDG_RUNTIME_DIR, even with the person's socket set.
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

    // A thread with no Wayland socket is unavailable, and never falls back.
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

    // An explicit empty CROWBAR_ACTIONS_SOCKET means the person's door is not here.
    let out = crowbar(
        &["windows", "list", "--json"],
        &[("CROWBAR_ACTIONS_SOCKET", Path::new(""))],
        None,
    );
    assert_eq!(out.status.code(), Some(4));
    assert_eq!(json_error(&out).0, "unavailable");

    // A socket with nobody listening is unavailable.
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
    let started = Instant::now();
    let out = crowbar(&["windows", "focus", "0x2", "--json"], &env, None);
    let took = started.elapsed();
    assert_eq!(out.status.code(), Some(4));
    let (kind, message) = json_error(&out);
    assert_eq!(kind, "unavailable");
    assert!(message.contains("did not answer"), "{message}");
    assert!(took < Duration::from_secs(8), "took {took:?}");
    assert_eq!(peer.requests(), ["focus_window 0x2"]);
}
