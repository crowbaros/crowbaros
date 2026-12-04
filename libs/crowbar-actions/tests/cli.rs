// SPDX-License-Identifier: MIT
//! Integration tests running the real `crowbar` command against isolated XDG folders.

use crowbar_actions::{ActionId, CatalogDescription, DESCRIPTION_SCHEMA_VERSION, ErrorKind};
use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static SEQ: AtomicU64 = AtomicU64::new(0);

struct TempHome {
    root: PathBuf,
    xdg_config: PathBuf,
}

impl TempHome {
    fn new(label: &str) -> Self {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("cb-cli-test-{label}-{}-{stamp}-{id}", std::process::id()));
        let xdg_config = root.join("config");
        fs::create_dir_all(&root).unwrap();
        Self { root, xdg_config }
    }

    fn run(&self, args: &[&str], stdin_data: Option<&str>) -> Output {
        self.run_with_env(args, stdin_data, &[])
    }

    fn run_with_env(&self, args: &[&str], stdin_data: Option<&str>, extra_env: &[(&str, &str)]) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_crowbar"));
        cmd.args(args)
            .env_clear()
            .env("HOME", &self.root)
            .env("XDG_CONFIG_HOME", &self.xdg_config)
            .env("PATH", "/usr/local/bin:/usr/bin:/bin")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        if stdin_data.is_some() {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }
        let mut child = cmd.spawn().expect("spawn crowbar binary");
        if let Some(input) = stdin_data {
            child.stdin.as_mut().unwrap().write_all(input.as_bytes()).unwrap();
        }
        child.wait_with_output().expect("wait for crowbar binary")
    }

    fn appearance_json(&self) -> PathBuf {
        self.xdg_config.join("crowbaros/appearance.json")
    }

    fn current_theme_json(&self) -> PathBuf {
        self.xdg_config.join("crowbaros/current-theme.json")
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn describe_prints_valid_catalog_covering_every_action_id() {
    let home = TempHome::new("describe");
    let out = home.run(&["describe"], None);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let catalog: CatalogDescription = serde_json::from_slice(&out.stdout).expect("valid catalog JSON");
    assert_eq!(catalog.schema_version, DESCRIPTION_SCHEMA_VERSION);
    assert_eq!(catalog.actions.len(), ActionId::ALL.len());
    for id in ActionId::ALL {
        assert!(
            catalog
                .actions
                .iter()
                .any(|a| a.thing == id.thing() && a.act == id.act()),
            "missing {} {} from crowbar describe",
            id.thing(),
            id.act()
        );
    }
}

#[test]
fn appearance_get_and_set_work_for_person_and_json_and_stdin() {
    let home = TempHome::new("get-set");

    // Default human output.
    let get_human = home.run(&["appearance", "get"], None);
    assert!(get_human.status.success());
    let text = String::from_utf8(get_human.stdout).unwrap();
    assert!(text.contains("theme: dark"), "{text}");
    assert!(text.contains("wallpaper: signal-feather"), "{text}");
    assert!(text.contains("studio: false"), "{text}");
    assert!(text.contains("reduced-motion: true"), "{text}");

    // Set with CLI flags + --json.
    let set_out = home.run(
        &[
            "appearance",
            "set",
            "--theme",
            "light",
            "--wallpaper",
            "nightwatch",
            "--studio",
            "false",
            "--reduced-motion",
            "false",
            "--json",
        ],
        None,
    );
    assert!(
        set_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&set_out.stderr)
    );
    let val: Value = serde_json::from_slice(&set_out.stdout).unwrap();
    assert_eq!(val["theme"], "light");
    assert_eq!(val["wallpaper"], "nightwatch");
    assert_eq!(val["studio"], false);
    assert_eq!(val["reduced_motion"], false);
    assert_eq!(val["custom_wallpaper"], false);

    assert!(home.appearance_json().is_file());
    assert!(home.current_theme_json().is_file());
    assert!(home.xdg_config.join("foot/theme.ini").is_file());
    assert!(home.xdg_config.join("gtk-3.0/colors.css").is_file());
    assert!(home.xdg_config.join("gtk-4.0/colors.css").is_file());

    // Set via --input - (the path Lever uses generically for all OS actions).
    let stdin_out = home.run(
        &["appearance", "set", "--json", "--input", "-"],
        Some(r#"{"theme":"warm-paper","studio":true}"#),
    );
    assert!(
        stdin_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&stdin_out.stderr)
    );
    let val2: Value = serde_json::from_slice(&stdin_out.stdout).unwrap();
    assert_eq!(val2["theme"], "warm-paper");
    assert_eq!(val2["wallpaper"], "nightwatch");
    assert_eq!(val2["studio"], true);
    assert_eq!(val2["reduced_motion"], false);

    // Get with --json matches what was set.
    let get_json = home.run(&["appearance", "get", "--json"], None);
    assert!(get_json.status.success());
    let val3: Value = serde_json::from_slice(&get_json.stdout).unwrap();
    assert_eq!(val3, val2);
}

#[test]
fn bad_values_and_corrupt_state_report_error_kind_exit_status_and_change_nothing() {
    let home = TempHome::new("errors");

    // Seed valid state first.
    let ok = home.run(&["appearance", "set", "--theme", "light", "--json"], None);
    assert!(ok.status.success());
    let before = fs::read(home.appearance_json()).unwrap();

    // Bad enum value -> exit 2 (invalid-input), JSON error on stderr, file untouched.
    let bad_theme = home.run(&["appearance", "set", "--theme", "neon", "--json"], None);
    assert_eq!(
        bad_theme.status.code(),
        Some(i32::from(ErrorKind::InvalidInput.exit_code()))
    );
    assert!(bad_theme.stdout.is_empty());
    let err_json: Value = serde_json::from_slice(&bad_theme.stderr).unwrap();
    assert_eq!(err_json["error"]["kind"], "invalid-input");
    assert_eq!(fs::read(home.appearance_json()).unwrap(), before);

    // Action flag placed before `<thing> <act>` must not misparse its value as an action name.
    let misplaced = home.run(&["--theme", "light", "appearance", "set", "--json"], None);
    assert_eq!(
        misplaced.status.code(),
        Some(i32::from(ErrorKind::InvalidInput.exit_code()))
    );
    let err_json: Value = serde_json::from_slice(&misplaced.stderr).unwrap();
    assert_eq!(err_json["error"]["kind"], "invalid-input");
    assert!(
        err_json["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("Expected '<thing> <act>'"),
        "unexpected error: {err_json}"
    );
    assert_eq!(fs::read(home.appearance_json()).unwrap(), before);

    // Unknown action -> exit 2 (invalid-input).
    let unknown = home.run(&["appearance", "explode", "--json"], None);
    assert_eq!(
        unknown.status.code(),
        Some(i32::from(ErrorKind::InvalidInput.exit_code()))
    );
    let err_json: Value = serde_json::from_slice(&unknown.stderr).unwrap();
    assert_eq!(err_json["error"]["kind"], "invalid-input");

    // Empty set -> exit 2 (invalid-input), file untouched.
    let empty = home.run(&["appearance", "set", "--json", "--input", "{}"], None);
    assert_eq!(
        empty.status.code(),
        Some(i32::from(ErrorKind::InvalidInput.exit_code()))
    );
    assert_eq!(fs::read(home.appearance_json()).unwrap(), before);

    // Corrupt appearance.json -> exit 6 (corrupt-state), file left unchanged.
    fs::write(home.appearance_json(), b"{broken").unwrap();
    let corrupt = home.run(&["appearance", "get", "--json"], None);
    assert_eq!(
        corrupt.status.code(),
        Some(i32::from(ErrorKind::CorruptState.exit_code()))
    );
    let err_json: Value = serde_json::from_slice(&corrupt.stderr).unwrap();
    assert_eq!(err_json["error"]["kind"], "corrupt-state");
    assert_eq!(fs::read(home.appearance_json()).unwrap(), b"{broken");

    // Human error output includes kind and message.
    let human_err = home.run(&["appearance", "get"], None);
    assert_eq!(
        human_err.status.code(),
        Some(i32::from(ErrorKind::CorruptState.exit_code()))
    );
    let stderr_text = String::from_utf8(human_err.stderr).unwrap();
    assert!(stderr_text.contains("corrupt-state"), "{stderr_text}");
    assert!(Path::new(&home.appearance_json()).is_file());
}

#[test]
fn snapshots_list_calls_root_helper_forwards_thread_id_and_maps_errors() {
    use crowbar_ipc::frames::{self, FramedStream};
    use crowbar_ipc::root_helper::{
        ENV_SOCKET_PATH, MAX_REQUEST_FRAME, PROTOCOL_VERSION, RootAct, RootReply, RootRequest,
    };
    use serde_json::json;
    use std::os::unix::net::UnixListener;
    use std::time::{Duration, Instant};

    let home = TempHome::new("snapshots");
    let sock_path = PathBuf::from("/tmp").join(format!(
        "cb-cli-snap-{}-{}.sock",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_file(&sock_path);
    let listener = UnixListener::bind(&sock_path).unwrap();

    // Serve three requests: person (human), thread (json + stdin), empty thread id (treated as unset).
    let server = std::thread::spawn(move || {
        let mut seen = Vec::new();
        for _ in 0..3 {
            let (stream, _) = listener.accept().unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
            let hello = framed.read_frame_bytes_before(deadline).unwrap();
            assert!(frames::states_version(&hello, PROTOCOL_VERSION));
            framed
                .write_frame_before(&json!({ "version": PROTOCOL_VERSION }), deadline)
                .unwrap();
            let req: RootRequest = framed.read_frame_before(deadline).unwrap();
            seen.push(req);
            framed
                .write_frame_before(
                    &RootReply::Ok {
                        result: json!({
                            "snapshots": [
                                {
                                    "label": "before-upgrade",
                                    "created": "2026-12-04 10:00:00 +0000",
                                    "exclusive_bytes": 2048
                                }
                            ],
                            "pending": null
                        }),
                    },
                    deadline,
                )
                .unwrap();
        }
        seen
    });

    let sock_str = sock_path.to_str().unwrap();

    // 1. Human output as the person (no CROWBAR_THREAD_ID).
    let human = home.run_with_env(&["snapshots", "list"], None, &[(ENV_SOCKET_PATH, sock_str)]);
    assert!(
        human.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&human.stderr)
    );
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains("before-upgrade"), "{text}");
    assert!(text.contains("2048 bytes exclusive"), "{text}");

    // 2. JSON output via --input - with CROWBAR_THREAD_ID set (as Lever runs it).
    let thread_json = home.run_with_env(
        &["snapshots", "list", "--json", "--input", "-"],
        Some("{}"),
        &[(ENV_SOCKET_PATH, sock_str), ("CROWBAR_THREAD_ID", "t-0123456789ab")],
    );
    assert!(
        thread_json.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&thread_json.stderr)
    );
    let val: Value = serde_json::from_slice(&thread_json.stdout).unwrap();
    assert_eq!(val["pending"], Value::Null);
    assert_eq!(val["snapshots"][0]["label"], "before-upgrade");

    // 3. Empty CROWBAR_THREAD_ID is treated as unset (None).
    let empty_tid = home.run_with_env(
        &["snapshots", "list", "--json"],
        None,
        &[(ENV_SOCKET_PATH, sock_str), ("CROWBAR_THREAD_ID", "")],
    );
    assert!(empty_tid.status.success());

    let seen = server.join().unwrap();
    assert_eq!(
        seen,
        vec![
            RootRequest::Act {
                act: RootAct::Action {
                    thing: "snapshots".into(),
                    act: "list".into(),
                    args: json!({}),
                },
                thread_id: None,
            },
            RootRequest::Act {
                act: RootAct::Action {
                    thing: "snapshots".into(),
                    act: "list".into(),
                    args: json!({}),
                },
                thread_id: Some("t-0123456789ab".into()),
            },
            RootRequest::Act {
                act: RootAct::Action {
                    thing: "snapshots".into(),
                    act: "list".into(),
                    args: json!({}),
                },
                thread_id: None,
            },
        ]
    );

    let _ = fs::remove_file(&sock_path);

    // 4. Missing root helper socket exits 4 (unavailable).
    let missing = home.run_with_env(&["snapshots", "list", "--json"], None, &[(ENV_SOCKET_PATH, sock_str)]);
    assert_eq!(
        missing.status.code(),
        Some(i32::from(ErrorKind::Unavailable.exit_code()))
    );
    let err_json: Value = serde_json::from_slice(&missing.stderr).unwrap();
    assert_eq!(err_json["error"]["kind"], "unavailable");

    // 5. Unexpected argument exits 2 (invalid-input).
    let extra = home.run_with_env(
        &["snapshots", "list", "extra", "--json"],
        None,
        &[(ENV_SOCKET_PATH, sock_str)],
    );
    assert_eq!(
        extra.status.code(),
        Some(i32::from(ErrorKind::InvalidInput.exit_code()))
    );
}
