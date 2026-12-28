// SPDX-License-Identifier: MIT
//! Integration tests running the real `crowbar` command against isolated XDG folders.

mod artwork;
mod bluetooth;
mod desktop;
mod git;
mod hidden_settings;
mod imports;
mod library;
mod lock_screen;
mod network;
mod placement;
mod record;
mod releases;
mod sound;
mod spelling;
mod system_copy;
mod theme;
mod time_format;
mod transfer;
mod trials;
mod zone_suggestions;

use crowbar_actions::{
    ActionId, CatalogDescription, DESCRIPTION_SCHEMA_VERSION, ErrorKind, appearance::AppearancePaths,
};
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
        Self::within(&std::env::temp_dir(), label)
    }

    fn within(folder: &Path, label: &str) -> Self {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let root = folder.join(format!("cb-cli-test-{label}-{}-{stamp}-{id}", std::process::id()));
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
            .env("CROWBAR_DISPLAY_SOCKET", "")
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

    fn appearance_paths(&self) -> AppearancePaths {
        AppearancePaths::in_dir(self.xdg_config.join("crowbaros"), self.root.join("system-themes"))
    }

    fn input_json(&self) -> PathBuf {
        self.xdg_config.join("crowbaros/input.json")
    }

    fn power_json(&self) -> PathBuf {
        self.xdg_config.join("crowbaros/power.json")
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
    assert!(
        out.stdout.len() <= crowbar_ipc::frames::DEFAULT_MAX_FRAME,
        "crowbar describe printed {} bytes",
        out.stdout.len()
    );
    let catalog: CatalogDescription = serde_json::from_slice(&out.stdout).expect("valid catalog JSON");
    assert_eq!(catalog, crowbar_actions::describe());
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
fn remote_commands_are_only_for_the_person_and_explain_their_arguments() {
    let home = TempHome::new("describe-remote");
    let output = home.run(&["describe", "remote"], None);
    assert!(output.status.success());
    let catalog: CatalogDescription = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(catalog.actions.len(), 7);
    assert_eq!(catalog.person_only.len(), 7);
    for action in catalog.actions {
        assert_eq!(action.thing, "remote");
        assert!(catalog.person_only.contains(&format!("remote {}", action.act)));
        assert_eq!(action.mutates, !matches!(action.act.as_str(), "status" | "devices"));
        assert!(!action.needs_root);
        let help = home.run(&["remote", &action.act, "--help"], None);
        assert!(help.status.success());
        let usage = String::from_utf8(help.stdout).unwrap();
        assert!(usage.starts_with(&format!("Usage: crowbar remote {}", action.act)));
        assert!(usage.contains(&action.description));
    }
}

#[test]
fn describe_prints_the_entries_it_is_asked_for_and_refuses_what_it_does_not_know() {
    let home = TempHome::new("describe-one");
    let full = crowbar_actions::describe();
    let described = |args: &[&str]| -> CatalogDescription {
        let out = home.run(args, None);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).expect("valid catalog JSON")
    };
    let entries = |thing: &str, act: &str| -> Vec<_> {
        full.actions
            .iter()
            .filter(|a| a.thing == thing && a.act.starts_with(act))
            .cloned()
            .collect()
    };
    for (args, expected) in [
        (vec!["describe", "theme", "edit"], entries("theme", "edit")),
        (vec!["describe", "theme", "edit", "--json"], entries("theme", "edit")),
        (vec!["describe", "theme"], entries("theme", "")),
        (
            vec!["describe", "windows", "placement"],
            entries("windows", "placement-"),
        ),
        (
            vec!["describe", "windows", "placement", "get"],
            entries("windows", "placement-get"),
        ),
    ] {
        assert!(!expected.is_empty());
        assert_eq!(described(&args).actions, expected, "{args:?}");
    }
    for (args, says) in [
        (vec!["describe", "theme", "paint"], "artwork"),
        (vec!["describe", "them"], "theme"),
        (vec!["describe", "theme", "edit", "more"], "artwork"),
        (vec!["theme", "paint"], "crowbar --help"),
        (vec!["describe", "theme", "--draft"], "describe [<thing> [<act>]]"),
        (vec!["describe", "--input", "{}", "theme"], "describe [<thing> [<act>]]"),
    ] {
        let out = home.run(&args, None);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(says), "{args:?}: {stderr}");
    }
    let help = home.run(&["--help"], None);
    assert!(String::from_utf8_lossy(&help.stdout).contains("crowbar describe [<thing> [<act>]]"));
}

#[test]
fn default_apps_explains_the_choices_and_refuses_a_masked_app_from_words_and_json() {
    let home = TempHome::new("default-apps");
    let personal = home.root.join(crowbar_actions::apps::PERSONAL_APPLICATIONS);
    let system = home.root.join("system");
    fs::create_dir_all(&personal).unwrap();
    fs::create_dir_all(system.join("applications")).unwrap();
    fs::write(personal.join("app.desktop"), "[Desktop Entry]\nHidden=true\n").unwrap();
    fs::write(
        system.join("applications/app.desktop"),
        "[Desktop Entry]\nName=Browser\nType=Application\nExec=browser %U\nMimeType=text/html;\n",
    )
    .unwrap();
    let run = |args: &[&str], input| home.run_with_env(args, input, &[("XDG_DATA_DIRS", system.to_str().unwrap())]);
    for act in ["get", "set"] {
        let out = run(&["default-apps", act, "--help"], None);
        assert!(out.status.success());
        assert!(
            String::from_utf8(out.stdout)
                .unwrap()
                .contains(&format!("crowbar default-apps {act}"))
        );
    }
    for out in [
        run(&["default-apps", "set", "browser", "app.desktop", "--json"], None),
        run(
            &["default-apps", "set", "--json", "--input", "-"],
            Some(r#"{"category":"browser","id":"app.desktop"}"#),
        ),
    ] {
        assert_eq!(out.status.code(), Some(i32::from(ErrorKind::Unavailable.exit_code())));
        assert!(String::from_utf8(out.stderr).unwrap().contains("app.desktop"));
    }
    for args in [
        &["default-apps", "get", "extra"][..],
        &["default-apps", "get", "--input", "null"],
        &["default-apps", "set", "text-editor"],
        &["default-apps", "set", "unknown", "app.desktop"],
    ] {
        assert_eq!(
            run(args, None).status.code(),
            Some(i32::from(ErrorKind::InvalidInput.exit_code()))
        );
    }
    assert!(!home.root.join(".config").exists());
    assert!(!home.xdg_config.exists());
}

#[test]
fn appearance_get_and_set_work_for_person_and_json_and_stdin() {
    let home = TempHome::new("get-set");

    let get_human = home.run(&["appearance", "get"], None);
    assert!(get_human.status.success());
    let text = String::from_utf8(get_human.stdout).unwrap();
    assert!(text.contains("theme: nullkeel-dark (Dark)"), "{text}");
    assert!(text.contains("wallpaper: signal-feather"), "{text}");
    assert!(text.contains("can-undo: false"), "{text}");
    assert!(text.contains("reduced-motion: true"), "{text}");
    assert!(!home.xdg_config.exists());

    let set_out = home.run(
        &[
            "appearance",
            "set",
            "--theme",
            "nullkeel-light",
            "--wallpaper",
            "nightwatch.png",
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
    assert_eq!(val["theme_id"], "nullkeel-light");
    assert_eq!(val["appearance"], "light");
    assert_eq!(val["selected_background"], "nightwatch.png");
    assert_eq!(val["wallpaper_origin"], "bundled");
    assert_eq!(val["reduced_motion"], false);

    let store = home.appearance_paths().theme_store();
    let saved = store.saved_appearance().unwrap().unwrap();
    assert_eq!(saved.revision(), 1);
    assert_eq!(saved.theme_id(), "nullkeel-light");
    assert_eq!(saved.background(), Some("nightwatch.png"));
    assert!(home.xdg_config.join("foot/theme.ini").is_file());
    assert!(home.xdg_config.join("gtk-3.0/colors.css").is_file());
    assert!(home.xdg_config.join("gtk-4.0/colors.css").is_file());

    let stdin_out = home.run(
        &["appearance", "set", "--json", "--input", "-"],
        Some(r#"{"theme":"warm-paper","text_size":15}"#),
    );
    assert!(
        stdin_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&stdin_out.stderr)
    );
    let mut val2: Value = serde_json::from_slice(&stdin_out.stdout).unwrap();
    assert_eq!(val2["theme_id"], "warm-paper");
    assert_eq!(val2["selected_background"], "signal-feather.png");
    assert_eq!(val2["text_size"], 15);
    assert_eq!(val2["reduced_motion"], false);
    let saved = store.saved_appearance().unwrap().unwrap();
    assert_eq!(saved.revision(), 2);
    assert_eq!(saved.theme_id(), "warm-paper");

    let get_json = home.run(&["appearance", "get", "--json"], None);
    assert!(get_json.status.success());
    let val3: Value = serde_json::from_slice(&get_json.stdout).unwrap();
    assert_eq!(
        val2.as_object_mut().unwrap().remove("applications").unwrap(),
        serde_json::json!({
            "revision": 2, "foot": "restart-required", "gtk3": "restart-required",
            "gtk4": "restart-required", "ghostty": "not-configured",
            "fontconfig": "unchanged"
        })
    );
    assert_eq!(val3, val2);
}

#[test]
fn a_cli_motion_edit_preserves_the_catalog_choice_and_personal_picture() {
    use crowbar_actions::appearance::{load_for_edit, set_personal_wallpaper};
    let home = TempHome::new("catalog-motion");
    let paths = home.appearance_paths();
    let store = paths.theme_store();
    assert!(home.run(&["theme", "apply", "nord"], None).status.success());
    let (shown, _) = load_for_edit(&paths).unwrap();
    set_personal_wallpaper(&paths, &shown, (1, 1), 1, 1, &[25, 50, 75, 255]).unwrap();
    let identity = store.load_identity().unwrap();
    let before = store.saved_appearance().unwrap().unwrap();
    let pixels = before.wallpaper_bytes(&store).unwrap().unwrap();
    let out = home.run(&["appearance", "set", "--reduced-motion", "false", "--json"], None);
    assert!(out.status.success(), "{out:?}");
    let answer: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        answer,
        serde_json::json!({
            "revision": before.revision() + 1, "theme_id": "nord", "theme_name": "Nord", "appearance": "dark",
            "theme_changed": false, "accent": "#c2dfe7", "contrast_adjusted": false,
            "background": identity.background, "background_revision": identity.background_revision,
            "selected_background": null, "wallpaper": "signal-feather", "wallpaper_origin": "personal",
            "wallpaper_revision": before.wallpaper_info().unwrap().revision, "wallpaper_pinned": true,
            "custom_wallpaper": true,
            "wallpaper_choice": null, "wallpaper_adjustments": {"fit":"fill","dim":0,"tint":false},
            "lock_screen": {
                "layout": "centered", "card_timeout": "30s", "card_reveal": "both", "clock_dim": 0, "hide_clock": false,
                "follows_desktop": true, "wallpaper": "signal-feather",
                "wallpaper_origin": "personal", "wallpaper_revision": before.wallpaper_info().unwrap().revision,
                "wallpaper_choice": null, "wallpaper_adjustments": {"fit":"fill","dim":0,"tint":false}
            },
            "visuals": {
                "style":"crowbar", "density":"comfortable", "corners":"inherit", "frame_border":"inherit",
                "bar_and_dock":"inherit"
            },
            "typography": {"interface":"Manrope","monospace":"IBM Plex Mono"},
            "text_size": 13,
            "icons": {"treatment":"outline","folder":"accent","apps":"own"},
            "cursor": {"family":"outline","size":24},
            "reduced_motion": false,
            "apps": {"foot":"new-window","ghostty":"not-configured"},
            "can_undo": true, "changed_by_agent": false, "automation_paused": false,
            "applications": {
                "revision": before.revision() + 1, "foot":"unchanged", "ghostty":"not-configured",
                "gtk3":"unchanged", "gtk4":"unchanged", "fontconfig":"unchanged"
            }
        })
    );
    let after = store.saved_appearance().unwrap().unwrap();
    assert_eq!(after.revision(), before.revision() + 1);
    assert_eq!(after.theme_id(), "nord");
    assert_eq!(after.wallpaper_bytes(&store).unwrap(), Some(pixels));
    assert_eq!(store.load_identity().unwrap(), identity);
}

#[test]
fn bad_values_and_corrupt_state_report_error_kind_exit_status_and_change_nothing() {
    let home = TempHome::new("errors");

    let ok = home.run(&["appearance", "set", "--theme", "nullkeel-light", "--json"], None);
    assert!(ok.status.success());
    let head = home.appearance_paths().theme_store().active_path();
    let before = fs::read(&head).unwrap();

    let bad_theme = home.run(&["appearance", "set", "--theme", "neon", "--json"], None);
    assert_eq!(
        bad_theme.status.code(),
        Some(i32::from(ErrorKind::InvalidInput.exit_code()))
    );
    assert!(bad_theme.stdout.is_empty());
    let err_json: Value = serde_json::from_slice(&bad_theme.stderr).unwrap();
    assert_eq!(err_json["error"]["kind"], "invalid-input");
    assert_eq!(fs::read(&head).unwrap(), before);

    let misplaced = home.run(&["--theme", "nord", "appearance", "set", "--json"], None);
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
    assert_eq!(fs::read(&head).unwrap(), before);

    let unknown = home.run(&["appearance", "explode", "--json"], None);
    assert_eq!(
        unknown.status.code(),
        Some(i32::from(ErrorKind::InvalidInput.exit_code()))
    );
    let err_json: Value = serde_json::from_slice(&unknown.stderr).unwrap();
    assert_eq!(err_json["error"]["kind"], "invalid-input");

    let empty = home.run(&["appearance", "set", "--json", "--input", "{}"], None);
    assert_eq!(
        empty.status.code(),
        Some(i32::from(ErrorKind::InvalidInput.exit_code()))
    );
    assert_eq!(fs::read(&head).unwrap(), before);

    fs::write(&head, b"{broken").unwrap();
    let corrupt = home.run(&["appearance", "get", "--json"], None);
    assert_eq!(
        corrupt.status.code(),
        Some(i32::from(ErrorKind::CorruptState.exit_code()))
    );
    let err_json: Value = serde_json::from_slice(&corrupt.stderr).unwrap();
    assert_eq!(err_json["error"]["kind"], "corrupt-state");
    assert_eq!(fs::read(&head).unwrap(), b"{broken");
    let refused = home.run(&["appearance", "set", "--theme", "nord", "--json"], None);
    assert_eq!(refused.status.code(), corrupt.status.code());
    assert_eq!(fs::read(&head).unwrap(), b"{broken");

    let human_err = home.run(&["appearance", "get"], None);
    assert_eq!(
        human_err.status.code(),
        Some(i32::from(ErrorKind::CorruptState.exit_code()))
    );
    let stderr_text = String::from_utf8(human_err.stderr).unwrap();
    assert!(stderr_text.contains("corrupt-state"), "{stderr_text}");
    assert_eq!(fs::read(&head).unwrap(), b"{broken");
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

    let server = std::thread::spawn(move || {
        let mut seen = Vec::new();
        for _ in 0..3 {
            let (stream, _) = listener.accept().unwrap();
            let deadline = Instant::now() + Duration::from_secs(20);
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

    let human = home.run_with_env(&["snapshots", "list"], None, &[(ENV_SOCKET_PATH, sock_str)]);
    assert!(
        human.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&human.stderr)
    );
    let text = String::from_utf8(human.stdout).unwrap();
    assert!(text.contains("before-upgrade"), "{text}");
    assert!(text.contains("2048 bytes exclusive"), "{text}");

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

    let missing = home.run_with_env(&["snapshots", "list", "--json"], None, &[(ENV_SOCKET_PATH, sock_str)]);
    assert_eq!(
        missing.status.code(),
        Some(i32::from(ErrorKind::Unavailable.exit_code()))
    );
    let err_json: Value = serde_json::from_slice(&missing.stderr).unwrap();
    assert_eq!(err_json["error"]["kind"], "unavailable");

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

#[test]
fn input_and_power_get_set_work_offline_reject_bad_values_and_preserve_files() {
    let home = TempHome::new("input-power-offline");

    let in_human = home.run(&["input", "get"], None);
    assert!(in_human.status.success());
    let in_text = String::from_utf8(in_human.stdout).unwrap();
    assert!(in_text.contains("layout: us"), "{in_text}");
    assert!(in_text.contains("repeat-rate: 25 keys/s"), "{in_text}");
    assert!(in_text.contains("repeat-delay: 200 ms"), "{in_text}");
    assert!(in_text.contains("natural-scroll: false"), "{in_text}");

    let pw_human = home.run(&["power", "get"], None);
    assert!(pw_human.status.success());
    let pw_text = String::from_utf8(pw_human.stdout).unwrap();
    assert!(pw_text.contains("lock-after: 5 minutes (300s)"), "{pw_text}");
    assert!(pw_text.contains("suspend-after: Never (0s)"), "{pw_text}");

    let set_in = home.run(
        &[
            "input",
            "set",
            "--layout",
            "de",
            "--repeat-rate",
            "50",
            "--repeat-delay",
            "300",
            "--pointer-speed",
            "-6",
            "--natural-scroll",
            "true",
            "--json",
        ],
        None,
    );
    assert!(
        set_in.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&set_in.stderr)
    );
    let in_val: Value = serde_json::from_slice(&set_in.stdout).unwrap();
    assert_eq!(in_val["layout"], "de");
    assert_eq!(in_val["repeat_rate"], 50);
    assert_eq!(in_val["repeat_delay"], 300);
    assert_eq!(in_val["pointer_speed"], -6);
    assert_eq!(in_val["natural_scroll"], true);
    assert_eq!(in_val["live"], false);
    assert!(home.input_json().is_file());

    let set_in_inline = home.run(&["input", "set", "--pointer-speed=-3", "--json"], None);
    assert!(set_in_inline.status.success());
    let in_val2: Value = serde_json::from_slice(&set_in_inline.stdout).unwrap();
    assert_eq!(in_val2["pointer_speed"], -3);
    assert_eq!(in_val2["layout"], "de");

    let set_pw = home.run(
        &["power", "set", "--json", "--input", "-"],
        Some(r#"{"lock_after_secs":900,"suspend_after_secs":3600}"#),
    );
    assert!(
        set_pw.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&set_pw.stderr)
    );
    let pw_val: Value = serde_json::from_slice(&set_pw.stdout).unwrap();
    assert_eq!(pw_val["lock_after_secs"], 900);
    assert_eq!(pw_val["suspend_after_secs"], 3600);
    assert_eq!(pw_val["live"], false);
    assert!(home.power_json().is_file());

    let before_input = fs::read(home.input_json()).unwrap();
    let before_power = fs::read(home.power_json()).unwrap();

    for args in [
        vec!["input", "set", "--layout", "BAD!", "--json"],
        vec!["input", "set", "--layout", "definitely-not-a-layout", "--json"],
        vec!["input", "set", "--repeat-rate", "5", "--json"],
        vec!["input", "set", "--repeat-delay", "2000", "--json"],
        vec!["input", "set", "--pointer-speed", "99", "--json"],
        vec!["input", "set", "--json", "--input", "{}"],
        vec![
            "input",
            "set",
            "--json",
            "--input",
            r#"{"repeat_rate":null,"pointer_speed":3}"#,
        ],
        vec!["power", "set", "--lock-after-secs", "99999", "--json"],
        vec!["power", "set", "--suspend-after-secs", "20000", "--json"],
        vec!["power", "set", "--lock-after-secs", "-5", "--json"],
        vec!["power", "set", "--json", "--input", "{}"],
        vec![
            "power",
            "set",
            "--json",
            "--input",
            r#"{"lock_after_secs":null,"suspend_after_secs":600}"#,
        ],
    ] {
        let out = home.run(&args, None);
        assert_eq!(
            out.status.code(),
            Some(i32::from(ErrorKind::InvalidInput.exit_code())),
            "args={args:?} stderr={}",
            String::from_utf8_lossy(&out.stderr)
        );
        let err_json: Value = serde_json::from_slice(&out.stderr).unwrap();
        assert_eq!(err_json["error"]["kind"], "invalid-input");
        assert_eq!(fs::read(home.input_json()).unwrap(), before_input);
        assert_eq!(fs::read(home.power_json()).unwrap(), before_power);
    }

    fs::write(home.input_json(), b"{bad").unwrap();
    let corrupt_in = home.run(&["input", "get", "--json"], None);
    assert_eq!(
        corrupt_in.status.code(),
        Some(i32::from(ErrorKind::CorruptState.exit_code()))
    );
    assert_eq!(fs::read(home.input_json()).unwrap(), b"{bad");

    fs::write(home.power_json(), b"{bad").unwrap();
    let corrupt_pw = home.run(&["power", "get", "--json"], None);
    assert_eq!(
        corrupt_pw.status.code(),
        Some(i32::from(ErrorKind::CorruptState.exit_code()))
    );
    assert_eq!(fs::read(home.power_json()).unwrap(), b"{bad");
}

#[test]
fn displays_are_listed_tried_and_kept_through_fulcrums_settings_bridge() {
    use crowbar_actions::fulcrum::SOCKET_ENV;
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixListener;

    let home = TempHome::new("displays-live");
    let path = PathBuf::from("/tmp").join(format!("cb-cli-displays-{}.sock", std::process::id()));
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    let outputs = r#"{"reply":"outputs","outputs":[{"name":"DP-1","identity":"CRB\u001b[2J Studio","width":2560,"height":1440,"refresh":59951,"x":0,"y":0,"scale":150,"modes":[{"width":2560,"height":1440,"refresh":59951},{"width":1920,"height":1080,"refresh":60000}]}]}"#;
    let server = std::thread::spawn(move || {
        [
            outputs,
            outputs,
            r#"{"reply":"output_trial","name":"DP-1","deadline_ns":9007199254740993}"#,
            r#"{"reply":"ok"}"#,
            r#"{"reply":"ok"}"#,
            outputs,
            r#"{"reply":"ok"}"#,
            outputs,
        ]
        .map(|reply| {
            let (mut stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            stream.write_all(format!("{reply}\n").as_bytes()).unwrap();
            serde_json::from_str::<Value>(&line).unwrap()
        })
    });
    let env = [(SOCKET_ENV, path.to_str().unwrap())];
    let run = |args: &[&str]| {
        let out = home.run_with_env(args, None, &env);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };

    let listed = run(&["displays", "list"]);
    assert!(listed.contains("mode: 2560x1440@59.951"), "{listed}");
    assert!(listed.contains("scale: 125%"), "{listed}");
    assert!(listed.contains("covering 2048x1152"), "{listed}");
    assert!(!listed.contains('\u{1b}'), "{listed:?}");
    let trying = run(&["displays", "configure", "DP-1", "--mode", "1920x1080@60"]);
    assert!(
        trying.contains("crowbar displays keep DP-1 9007199254740993"),
        "{trying}"
    );
    let kept: Value = serde_json::from_str(&run(&["displays", "keep", "DP-1", "9007199254740993", "--json"])).unwrap();
    assert_eq!(kept, serde_json::json!({"name":"DP-1","kept":true}));
    let ended = run(&["displays", "revert", "DP-1", "9007199254740993"]);
    assert_eq!(ended.trim(), "That trial on DP-1 has ended.");
    let moved = run(&[
        "displays",
        "configure",
        "DP-1",
        "--place",
        "-1920,40",
        "--scale=150%",
        "--json",
    ]);
    assert_eq!(
        serde_json::from_str::<Value>(&moved).unwrap(),
        serde_json::json!({"name":"DP-1","changed":true})
    );
    let bad = home.run_with_env(
        &["displays", "configure", "DP-1", "--mode", "800x600", "--json"],
        None,
        &env,
    );
    assert_eq!(bad.status.code(), Some(2));

    let seen = server.join().unwrap();
    assert_eq!(
        [&seen[2], &seen[3], &seen[4], &seen[6]],
        [
            &serde_json::json!({"op":"trial_output","name":"DP-1","width":1920,"height":1080,"refresh":60000}),
            &serde_json::json!({"op":"confirm_output","name":"DP-1","deadline_ns":9_007_199_254_740_993_i64}),
            &serde_json::json!({"op":"revert_output","name":"DP-1","deadline_ns":9_007_199_254_740_993_i64}),
            &serde_json::json!({"op":"configure_output","name":"DP-1","x":-1920,"y":40,"scale":180}),
        ]
    );
    let _ = fs::remove_file(&path);

    for args in [
        vec!["displays", "list"],
        vec!["displays", "configure", "DP-1", "--scale", "150"],
    ] {
        assert_eq!(home.run_with_env(&args, None, &env).status.code(), Some(4), "{args:?}");
    }
    for args in [
        vec!["displays", "configure", "--scale", "150"],
        vec!["displays", "configure", "DP-1", "--mode", "wide"],
        vec!["displays", "configure", "DP-1", "--mode", "0x0"],
        vec![
            "displays",
            "configure",
            "DP-1",
            "--mode",
            "2560x1440@60",
            "--mode",
            "1920x1080",
        ],
        vec!["displays", "configure", "DP-1", "--place", "5"],
        vec!["displays", "configure", "DP-1", "--colour", "blue"],
        vec!["displays", "keep", "DP-1"],
        vec!["displays", "revert", "--unknown", "123"],
    ] {
        assert_eq!(home.run_with_env(&args, None, &env).status.code(), Some(2), "{args:?}");
    }
}

#[test]
fn input_and_power_apply_live_through_fulcrum_settings_bridge() {
    use crowbar_actions::fulcrum::SOCKET_ENV;
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixListener;

    let home = TempHome::new("input-power-live");
    let sock_path = PathBuf::from("/tmp").join(format!(
        "cb-cli-bridge-{}-{}.sock",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_file(&sock_path);
    let listener = UnixListener::bind(&sock_path).unwrap();

    let server = std::thread::spawn(move || {
        let mut input_state = serde_json::json!({
            "reply": "input_config",
            "layout": "us",
            "repeat_rate": 25,
            "repeat_delay": 200,
            "pointer_speed": 0,
            "natural_scroll": false
        });
        let mut power_state = serde_json::json!({
            "reply": "power_config",
            "lock_after_secs": 300,
            "suspend_after_secs": 0
        });
        let mut ops = Vec::new();
        for _ in 0..8 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            let req: Value = serde_json::from_str(line.trim_end()).unwrap();
            let op = req["op"].as_str().unwrap_or("").to_string();
            ops.push(op.clone());
            let reply = match op.as_str() {
                "input_config" => input_state.clone(),
                "configure_input" => {
                    for k in [
                        "layout",
                        "repeat_rate",
                        "repeat_delay",
                        "pointer_speed",
                        "natural_scroll",
                    ] {
                        if let Some(v) = req.get(k) {
                            input_state[k] = v.clone();
                        }
                    }
                    serde_json::json!({ "reply": "ok" })
                }
                "power_config" => power_state.clone(),
                "configure_power" => {
                    for k in ["lock_after_secs", "suspend_after_secs"] {
                        if let Some(v) = req.get(k) {
                            power_state[k] = v.clone();
                        }
                    }
                    serde_json::json!({ "reply": "ok" })
                }
                "lock" if ops.len() == 7 => serde_json::json!({ "reply": "ok" }),
                _ => serde_json::json!({ "reply": "error", "message": "unknown op" }),
            };
            stream.write_all(format!("{reply}\n").as_bytes()).unwrap();
        }
        ops
    });

    let sock_str = sock_path.to_str().unwrap();

    let in_get = home.run_with_env(&["input", "get", "--json"], None, &[(SOCKET_ENV, sock_str)]);
    assert!(in_get.status.success());
    let val: Value = serde_json::from_slice(&in_get.stdout).unwrap();
    assert_eq!(val["live"], true);
    assert_eq!(val["layout"], "us");

    let in_set = home.run_with_env(
        &["input", "set", "--layout", "gb", "--natural-scroll", "true", "--json"],
        None,
        &[(SOCKET_ENV, sock_str)],
    );
    assert!(
        in_set.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&in_set.stderr)
    );
    let val: Value = serde_json::from_slice(&in_set.stdout).unwrap();
    assert_eq!(val["live"], true);
    assert_eq!(val["layout"], "gb");
    assert_eq!(val["natural_scroll"], true);

    let pw_get = home.run_with_env(&["power", "get", "--json"], None, &[(SOCKET_ENV, sock_str)]);
    assert!(pw_get.status.success());
    let val: Value = serde_json::from_slice(&pw_get.stdout).unwrap();
    assert_eq!(val["live"], true);
    assert_eq!(val["lock_after_secs"], 300);

    let pw_set = home.run_with_env(
        &[
            "power",
            "set",
            "--lock-after-secs",
            "600",
            "--suspend-after-secs",
            "1800",
            "--json",
        ],
        None,
        &[(SOCKET_ENV, sock_str)],
    );
    assert!(
        pw_set.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&pw_set.stderr)
    );
    let val: Value = serde_json::from_slice(&pw_set.stdout).unwrap();
    assert_eq!(val["live"], true);
    assert_eq!(val["lock_after_secs"], 600);
    assert_eq!(val["suspend_after_secs"], 1800);

    let locked = home.run_with_env(&["power", "lock"], None, &[(SOCKET_ENV, sock_str)]);
    assert!(locked.status.success());
    assert_eq!(String::from_utf8_lossy(&locked.stdout), "Locked.\n");
    let refused = home.run_with_env(&["power", "lock", "--json"], None, &[(SOCKET_ENV, sock_str)]);
    assert_eq!(
        refused.status.code(),
        Some(i32::from(ErrorKind::Unavailable.exit_code()))
    );

    let ops = server.join().unwrap();
    assert_eq!(
        ops,
        vec![
            "input_config",
            "input_config",
            "configure_input",
            "power_config",
            "power_config",
            "configure_power",
            "lock",
            "lock",
        ]
    );
    let _ = fs::remove_file(&sock_path);
}

#[test]
fn apps_list_and_start_work_for_cli_and_stdin_and_report_errors() {
    use crowbar_actions::apps::ENV_LAUNCH_SOCKET;
    use serde_json::json;
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixListener;

    let home = TempHome::new("apps");
    let sys_data = home.root.join("sys-share");
    let sys_apps = sys_data.join("applications");
    let person_apps = home.root.join(".local/share/applications");
    fs::create_dir_all(&sys_apps).unwrap();
    fs::create_dir_all(&person_apps).unwrap();

    let editor_desktop = sys_apps.join("com.crowbaros.Editor.desktop");
    fs::write(
        &editor_desktop,
        "[Desktop Entry]\nType=Application\nName=Editor\nComment=Edit files\n\
         Exec=crowbaros-editor %F\nMimeType=text/plain;text/markdown;\n",
    )
    .unwrap();
    fs::write(
        sys_apps.join("foot.desktop"),
        "[Desktop Entry]\nType=Application\nName=System Foot\nExec=foot\n",
    )
    .unwrap();
    let personal_foot = person_apps.join("foot.desktop");
    fs::write(
        &personal_foot,
        "[Desktop Entry]\nType=Application\nName=Personal Foot\nExec=foot\n",
    )
    .unwrap();
    let personal_browser = person_apps.join("browser.desktop");
    fs::write(
        &personal_browser,
        "[Desktop Entry]\nType=Application\nName=Web Browser\nExec=browser %U\n\
         MimeType=x-scheme-handler/https;\n",
    )
    .unwrap();

    let sock_path = PathBuf::from("/tmp").join(format!(
        "cb-cli-apps-{}-{}.sock",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_file(&sock_path);
    let listener = UnixListener::bind(&sock_path).unwrap();

    let server = std::thread::spawn(move || {
        let mut seen = Vec::new();
        for reply in [
            json!({"ok": true}),
            json!({"ok": true}),
            json!({"ok": true}),
            json!({"ok": false, "error": "The application failed to launch: gio: missing binary"}),
        ] {
            let (stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            seen.push(serde_json::from_str::<Value>(&line).unwrap());
            let mut out = serde_json::to_vec(&reply).unwrap();
            out.push(b'\n');
            (&stream).write_all(&out).unwrap();
        }
        seen
    });

    let sys_str = sys_data.to_str().unwrap();
    let sock_str = sock_path.to_str().unwrap();
    let env = [
        ("XDG_DATA_DIRS", sys_str),
        ("LANG", "en_US.UTF-8"),
        (ENV_LAUNCH_SOCKET, sock_str),
    ];

    let list_out = home.run_with_env(&["apps", "list", "--json"], None, &env);
    assert!(
        list_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&list_out.stderr)
    );
    let listed: Value = serde_json::from_slice(&list_out.stdout).unwrap();
    let apps = listed["apps"].as_array().unwrap();
    assert_eq!(apps.len(), 3);
    assert_eq!(apps[0]["id"], "com.crowbaros.Editor.desktop");
    assert_eq!(apps[0]["name"], "Editor");
    assert_eq!(apps[0]["mime_types"], json!(["text/plain", "text/markdown"]));
    assert_eq!(apps[1]["id"], "foot.desktop");
    assert_eq!(apps[1]["name"], "Personal Foot");
    assert_eq!(apps[2]["id"], "browser.desktop");
    assert_eq!(apps[2]["name"], "Web Browser");

    let list_human = home.run_with_env(&["apps", "list"], None, &env);
    assert!(list_human.status.success());
    let human_text = String::from_utf8(list_human.stdout).unwrap();
    assert!(
        human_text.contains("com.crowbaros.Editor.desktop\tEditor\ttext/plain, text/markdown"),
        "{human_text}"
    );
    assert!(human_text.contains("foot.desktop\tPersonal Foot"), "{human_text}");

    let start_link = home.run_with_env(&["apps", "start", "browser.desktop", "https://example.org"], None, &env);
    assert!(
        start_link.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&start_link.stderr)
    );
    let start_human = String::from_utf8(start_link.stdout).unwrap();
    assert!(
        start_human.contains("Started Web Browser (browser.desktop)."),
        "{start_human}"
    );

    for id in ["com.crowbaros.Editor.desktop", "foot.desktop"] {
        let bad = home.run_with_env(&["apps", "start", id, "https://example.org", "--json"], None, &env);
        assert_eq!(
            bad.status.code(),
            Some(i32::from(ErrorKind::InvalidInput.exit_code())),
            "{id}: stderr={}",
            String::from_utf8_lossy(&bad.stderr)
        );
        let bad_json: Value = serde_json::from_slice(&bad.stderr).unwrap();
        assert_eq!(bad_json["error"]["kind"], "invalid-input");
    }

    let start_stdin = home.run_with_env(
        &["apps", "start", "--json", "--input", "-"],
        Some(r#"{"id":"com.crowbaros.Editor.desktop","files":["/tmp/doc.md"]}"#),
        &env,
    );
    assert!(
        start_stdin.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&start_stdin.stderr)
    );
    let started: Value = serde_json::from_slice(&start_stdin.stdout).unwrap();
    assert_eq!(
        started,
        json!({"id": "com.crowbaros.Editor.desktop", "name": "Editor", "started": true, "for": "person"})
    );

    let start_dash = home.run_with_env(
        &["apps", "start", "com.crowbaros.Editor.desktop", "--", "/tmp/-weird.txt"],
        None,
        &env,
    );
    assert!(
        start_dash.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&start_dash.stderr)
    );

    let refused = home.run_with_env(&["apps", "start", "foot.desktop", "--json"], None, &env);
    assert!(!refused.status.success());
    let refused_json: Value = serde_json::from_slice(&refused.stderr).unwrap();
    assert!(
        refused_json["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("gio: missing binary"),
        "{refused_json}"
    );

    let seen = server.join().unwrap();
    assert_eq!(
        seen,
        vec![
            json!({
                "op": "launch",
                "desktop": personal_browser.to_str().unwrap(),
                "args": ["https://example.org"]
            }),
            json!({
                "op": "launch",
                "desktop": editor_desktop.to_str().unwrap(),
                "args": ["/tmp/doc.md"]
            }),
            json!({
                "op": "launch",
                "desktop": editor_desktop.to_str().unwrap(),
                "args": ["/tmp/-weird.txt"]
            }),
            json!({
                "op": "launch",
                "desktop": personal_foot.to_str().unwrap()
            }),
        ]
    );

    let _ = fs::remove_file(&sock_path);

    let unknown = home.run_with_env(&["apps", "start", "nope.desktop", "--json"], None, &env);
    assert_eq!(
        unknown.status.code(),
        Some(i32::from(ErrorKind::InvalidInput.exit_code()))
    );
    let err_json: Value = serde_json::from_slice(&unknown.stderr).unwrap();
    assert_eq!(err_json["error"]["kind"], "invalid-input");

    let missing = home.run_with_env(&["apps", "start", "foot.desktop", "--json"], None, &env);
    assert_eq!(
        missing.status.code(),
        Some(i32::from(ErrorKind::Unavailable.exit_code()))
    );
    let err_json: Value = serde_json::from_slice(&missing.stderr).unwrap();
    assert_eq!(err_json["error"]["kind"], "unavailable");
}

#[test]
fn software_install_and_remove_stream_output_and_support_json() {
    use crowbar_ipc::frames::{self, FramedStream};
    use crowbar_ipc::root_helper::{
        ENV_SOCKET_PATH, MAX_REQUEST_FRAME, OutputStream, PROTOCOL_VERSION, RootAct, RootErrorCode, RootReply,
        RootRequest,
    };
    use serde_json::json;
    use std::os::unix::net::UnixListener;
    use std::time::{Duration, Instant};

    let home = TempHome::new("software");
    let sock_path = PathBuf::from("/tmp").join(format!(
        "cb-cli-sw-{}-{}.sock",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_file(&sock_path);
    let listener = UnixListener::bind(&sock_path).unwrap();

    let server = std::thread::spawn(move || {
        let mut seen = Vec::new();
        for idx in 0..3 {
            let (stream, _) = listener.accept().unwrap();
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
            let hello = framed.read_frame_bytes_before(deadline).unwrap();
            assert!(frames::states_version(&hello, PROTOCOL_VERSION));
            framed
                .write_frame_before(&json!({ "version": PROTOCOL_VERSION }), deadline)
                .unwrap();
            let req: RootRequest = framed.read_frame_before(deadline).unwrap();
            seen.push(req);
            match idx {
                0 => {
                    framed
                        .write_frame_before(
                            &RootReply::Output {
                                stream: OutputStream::Stdout,
                                text: "Installing tree...\n".into(),
                            },
                            deadline,
                        )
                        .unwrap();
                    framed
                        .write_frame_before(
                            &RootReply::Ok {
                                result: json!({
                                    "action": "install",
                                    "packages": ["tree"],
                                    "exit_code": 0
                                }),
                            },
                            deadline,
                        )
                        .unwrap();
                }
                1 => {
                    framed
                        .write_frame_before(
                            &RootReply::Ok {
                                result: json!({
                                    "action": "remove",
                                    "packages": ["tree"],
                                    "exit_code": 0
                                }),
                            },
                            deadline,
                        )
                        .unwrap();
                }
                _ => {
                    framed
                        .write_frame_before(
                            &RootReply::Error {
                                code: RootErrorCode::PermissionDenied,
                                message: "Refused at Fulcrum's ask.".into(),
                            },
                            deadline,
                        )
                        .unwrap();
                }
            }
        }
        seen
    });

    let sock_str = sock_path.to_str().unwrap();
    let env = [(ENV_SOCKET_PATH, sock_str), ("CROWBAR_TEST_XBPS_INSTALL", "/bin/true")];

    let install = home.run_with_env(&["software", "install", "tree"], None, &env);
    assert!(
        install.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&install.stderr)
    );
    let out = String::from_utf8(install.stdout).unwrap();
    assert!(out.contains("Installing tree..."), "{out}");
    assert!(out.contains("Installed: tree"), "{out}");

    let remove = home.run_with_env(&["software", "remove", "tree", "--json"], None, &env);
    assert!(remove.status.success());
    let val: Value = serde_json::from_slice(&remove.stdout).unwrap();
    assert_eq!(val["action"], "remove");
    assert_eq!(val["packages"], json!(["tree"]));

    let refused = home.run_with_env(&["software", "install", "ripgrep", "--json"], None, &env);
    assert_eq!(
        refused.status.code(),
        Some(i32::from(ErrorKind::PermissionDenied.exit_code()))
    );

    let seen = server.join().unwrap();
    assert_eq!(
        seen[0],
        RootRequest::Act {
            act: RootAct::Action {
                thing: "software".into(),
                act: "install".into(),
                args: json!({ "packages": ["tree"], "sync": true }),
            },
            thread_id: None,
        }
    );
    assert_eq!(
        seen[1],
        RootRequest::Act {
            act: RootAct::Action {
                thing: "software".into(),
                act: "remove".into(),
                args: json!({ "packages": ["tree"] }),
            },
            thread_id: None,
        }
    );
    let _ = fs::remove_file(&sock_path);
}

/// `crowbar power restart|off|sleep` and `crowbar snapshots create|restore`
/// (#567): bad arguments are refused before the root helper is asked, and
/// each act goes to it by name with its label, in human and JSON modes.
#[test]
fn power_and_snapshot_changes_reach_the_root_helper_and_refuse_bad_arguments_first() {
    use crowbar_ipc::frames::{self, FramedStream};
    use crowbar_ipc::root_helper::{
        ENV_SOCKET_PATH, MAX_REQUEST_FRAME, PROTOCOL_VERSION, RootAct, RootErrorCode, RootReply, RootRequest,
    };
    use serde_json::json;
    use std::os::unix::net::UnixListener;
    use std::time::{Duration, Instant};

    let home = TempHome::new("power-snapshots");
    let sock_path = PathBuf::from("/tmp").join(format!(
        "cb-cli-ps-{}-{}.sock",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_file(&sock_path);
    let listener = UnixListener::bind(&sock_path).unwrap();
    let replies = vec![
        RootReply::Ok {
            result: json!({ "action": "create", "label": "before-update" }),
        },
        RootReply::Ok {
            result: json!({ "action": "restore", "label": "before-update" }),
        },
        RootReply::Ok {
            result: json!({ "action": "restart", "exit_code": 0 }),
        },
        RootReply::Ok {
            result: json!({ "action": "off", "exit_code": 0 }),
        },
        RootReply::Error {
            code: RootErrorCode::PermissionDenied,
            message: "Refused at Fulcrum's ask.".into(),
        },
    ];
    let server = std::thread::spawn(move || {
        let mut seen = Vec::new();
        for reply in replies {
            let (stream, _) = listener.accept().unwrap();
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
            let hello = framed.read_frame_bytes_before(deadline).unwrap();
            assert!(frames::states_version(&hello, PROTOCOL_VERSION));
            framed
                .write_frame_before(&json!({ "version": PROTOCOL_VERSION }), deadline)
                .unwrap();
            let req: RootRequest = framed.read_frame_before(deadline).unwrap();
            seen.push(req);
            framed.write_frame_before(&reply, deadline).unwrap();
        }
        seen
    });
    let sock_str = sock_path.to_str().unwrap();
    let env = [(ENV_SOCKET_PATH, sock_str)];

    for bad in [
        &["snapshots", "restore", "-r", "--json"][..],
        &["snapshots", "create", "a", "b", "--json"],
        &["snapshots", "create", "../home", "--json"],
        &["snapshots", "create", "--json"],
        &["power", "restart", "--now", "--json"],
        &["power", "off", "now", "--json"],
    ] {
        let out = home.run_with_env(bad, None, &env);
        assert_eq!(
            out.status.code(),
            Some(i32::from(ErrorKind::InvalidInput.exit_code())),
            "{bad:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let create = home.run_with_env(&["snapshots", "create", "before-update"], None, &env);
    assert!(create.status.success(), "{}", String::from_utf8_lossy(&create.stderr));
    assert_eq!(
        String::from_utf8(create.stdout).unwrap().trim(),
        "Created snapshot 'before-update'."
    );

    let restore = home.run_with_env(&["snapshots", "restore", "before-update", "--json"], None, &env);
    assert!(restore.status.success(), "{}", String::from_utf8_lossy(&restore.stderr));
    let val: Value = serde_json::from_slice(&restore.stdout).unwrap();
    assert_eq!(val, json!({ "action": "restore", "label": "before-update" }));

    let restart = home.run_with_env(&["power", "restart"], None, &env);
    assert!(restart.status.success(), "{}", String::from_utf8_lossy(&restart.stderr));
    assert_eq!(String::from_utf8(restart.stdout).unwrap().trim(), "Restarting.");

    let off = home.run_with_env(&["power", "off", "--json"], None, &env);
    assert!(off.status.success(), "{}", String::from_utf8_lossy(&off.stderr));
    let val: Value = serde_json::from_slice(&off.stdout).unwrap();
    assert_eq!(val, json!({ "action": "off", "exit_code": 0 }));

    let refused = home.run_with_env(&["power", "sleep", "--json"], None, &env);
    assert_eq!(
        refused.status.code(),
        Some(i32::from(ErrorKind::PermissionDenied.exit_code()))
    );

    let act = |thing: &str, act: &str, args: Value| RootRequest::Act {
        act: RootAct::Action {
            thing: thing.into(),
            act: act.into(),
            args,
        },
        thread_id: None,
    };
    assert_eq!(
        server.join().unwrap(),
        vec![
            act("snapshots", "create", json!({ "label": "before-update" })),
            act("snapshots", "restore", json!({ "label": "before-update" })),
            act("power", "restart", json!({})),
            act("power", "off", json!({})),
            act("power", "sleep", json!({})),
        ]
    );
    let _ = fs::remove_file(&sock_path);
}

/// `crowbar services list|show` read Base's report with no root, and
/// `crowbar services start|stop|restart` go to the root helper by name. A
/// service Base keeps up is refused before the root helper is asked (#587).
#[test]
fn services_read_the_report_and_change_one_through_the_root_helper() {
    use crowbar_actions::services::ENV_REPORT_PATH;
    use crowbar_ipc::frames::{self, FramedStream};
    use crowbar_ipc::root_helper::{
        ENV_SOCKET_PATH, MAX_REQUEST_FRAME, OutputStream, PROTOCOL_VERSION, RootAct, RootReply, RootRequest,
    };
    use serde_json::json;
    use std::os::unix::net::UnixListener;
    use std::time::{Duration, Instant};

    let home = TempHome::new("services");
    let report = home.root.join("services");
    fs::write(
        &report,
        "run: /var/service/crowbar-lever: (pid 700) 120s\n\
         down: /var/service/sshd: 3s, normally up\n\
         run: /var/service/crowbar-pipewire: (pid 812) 65s\n",
    )
    .unwrap();
    let sock_path = PathBuf::from("/tmp").join(format!(
        "cb-cli-sv-{}-{}.sock",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_file(&sock_path);
    let listener = UnixListener::bind(&sock_path).unwrap();
    let acts = ["start", "stop", "restart"];
    let server = std::thread::spawn(move || {
        let mut seen = Vec::new();
        for act in acts {
            let (stream, _) = listener.accept().unwrap();
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
            let hello = framed.read_frame_bytes_before(deadline).unwrap();
            assert!(frames::states_version(&hello, PROTOCOL_VERSION));
            framed
                .write_frame_before(&json!({ "version": PROTOCOL_VERSION }), deadline)
                .unwrap();
            let req: RootRequest = framed.read_frame_before(deadline).unwrap();
            seen.push(req);
            framed.write_frame_before(&RootReply::Running, deadline).unwrap();
            framed
                .write_frame_before(
                    &RootReply::Output {
                        stream: OutputStream::Stdout,
                        text: format!("ok: {act}\n"),
                    },
                    deadline,
                )
                .unwrap();
            framed
                .write_frame_before(
                    &RootReply::Ok {
                        result: json!({ "action": act, "service": "crowbar-pipewire", "exit_code": 0 }),
                    },
                    deadline,
                )
                .unwrap();
        }
        seen
    });
    let sock_str = sock_path.to_str().unwrap();
    let report_str = report.to_str().unwrap();
    let env = [(ENV_SOCKET_PATH, sock_str), (ENV_REPORT_PATH, report_str)];

    let list = home.run_with_env(&["services", "list", "--json"], None, &env);
    assert!(list.status.success(), "{}", String::from_utf8_lossy(&list.stderr));
    let val: Value = serde_json::from_slice(&list.stdout).unwrap();
    let names: Vec<&str> = val["services"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["crowbar-lever", "crowbar-pipewire", "sshd"]);
    assert_eq!(
        val["services"][0]["kept_up"],
        json!("Lever, which every thread runs in")
    );
    assert_eq!(val["services"][2]["state"], "down");

    let human = home.run_with_env(&["services", "list"], None, &env);
    let human = String::from_utf8(human.stdout).unwrap();
    assert!(
        human.contains(&format!("{:<16}\trunning 2m\tkept up", "crowbar-lever")),
        "{human}"
    );
    assert!(
        human.contains(&format!("{:<16}\tdown 3s, normally up", "sshd")),
        "{human}"
    );

    let show = home.run_with_env(&["services", "show", "crowbar-pipewire", "--json"], None, &env);
    assert!(show.status.success(), "{}", String::from_utf8_lossy(&show.stderr));
    let val: Value = serde_json::from_slice(&show.stdout).unwrap();
    assert_eq!((val["state"].as_str(), val["pid"].as_u64()), (Some("run"), Some(812)));

    for (bad, kind) in [
        (&["services", "show", "no-such", "--json"][..], ErrorKind::InvalidInput),
        (&["services", "stop", "../sshd", "--json"], ErrorKind::InvalidInput),
        (&["services", "stop", "--json"], ErrorKind::InvalidInput),
        (&["services", "start", "a", "b", "--json"], ErrorKind::InvalidInput),
        (
            &["services", "stop", "crowbar-lever", "--json"],
            ErrorKind::PermissionDenied,
        ),
        (
            &["services", "restart", "crowbar-compositor", "--json"],
            ErrorKind::PermissionDenied,
        ),
    ] {
        let out = home.run_with_env(bad, None, &env);
        assert_eq!(
            out.status.code(),
            Some(i32::from(kind.exit_code())),
            "{bad:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let refused = home.run_with_env(&["services", "stop", "crowbar-lever", "--json"], None, &env);
    let err: Value = serde_json::from_slice(&refused.stderr).unwrap();
    assert_eq!(err["error"]["kind"], "permission-denied");
    assert!(
        err["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Base keeps 'crowbar-lever' up")
    );

    let start = home.run_with_env(&["services", "start", "crowbar-pipewire"], None, &env);
    assert!(start.status.success(), "{}", String::from_utf8_lossy(&start.stderr));
    assert_eq!(
        String::from_utf8(start.stdout).unwrap(),
        "ok: start\nStarted crowbar-pipewire.\n"
    );
    let stop = home.run_with_env(&["services", "stop", "crowbar-pipewire", "--json"], None, &env);
    assert!(stop.status.success(), "{}", String::from_utf8_lossy(&stop.stderr));
    let val: Value = serde_json::from_slice(&stop.stdout).unwrap();
    assert_eq!(
        val,
        json!({ "action": "stop", "service": "crowbar-pipewire", "exit_code": 0 })
    );
    let restart = home.run_with_env(
        &["services", "restart", "--input", r#"{"name":"crowbar-pipewire"}"#],
        None,
        &env,
    );
    assert!(restart.status.success(), "{}", String::from_utf8_lossy(&restart.stderr));

    let act = |act: &str| RootRequest::Act {
        act: RootAct::Action {
            thing: "services".into(),
            act: act.into(),
            args: json!({ "name": "crowbar-pipewire" }),
        },
        thread_id: None,
    };
    assert_eq!(server.join().unwrap(), vec![act("start"), act("stop"), act("restart")]);
    let _ = fs::remove_file(&sock_path);
}

#[test]
fn software_search_and_show_work_for_cli_and_stdin_and_report_errors() {
    use crowbar_actions::software::ENV_XBPS_QUERY;
    use serde_json::json;

    let home = TempHome::new("software-query");
    let log_path = home.root.join("xbps-query.log");
    let script_path = home.root.join("fake-xbps-query.sh");
    write_script(
        &script_path,
        format!(
            r#"#!/bin/sh
set -eu
echo "$*" >> "{log}"
case "${{1:-}}" in
  -L)
    echo "14809 https://repo-default.voidlinux.org/current (RSA signed)"
    ;;
  -Rs)
    [ "${{2:-}}" = "--" ] || exit 1
    case "${{3:-}}" in
      ripgrep)
        echo "[*] ripgrep-16.0.0_1      Fast search tool"
        echo "[-] ripgrep-all-0.10.10_1 Search PDFs and archives"
        ;;
      -dash)
        echo "[-] dash-tool-1.0_1       Leading dash query"
        ;;
      --json)
        echo "[-] json-tool-1.0_1       Literal flag query"
        ;;
      nonexistent)
        ;;
    esac
    ;;
  -l)
    echo "ii ripgrep-16.0.0_1 Fast search tool"
    ;;
  -R)
    [ "${{2:-}}" = "--" ] || exit 1
    case "${{3:-}}" in
      ripgrep)
        echo "pkgname: ripgrep"
        echo "pkgver: ripgrep-16.0.0_1"
        echo "short_desc: Fast search tool"
        echo "installed_size: 5388KB"
        echo "filename-size: 1692KB"
        echo "license: MIT"
        ;;
      tree)
        echo "pkgname: tree"
        echo "pkgver: tree-2.3.2_1"
        echo "short_desc: Recursive directory listing"
        echo "installed_size: 114KB"
        echo "filename-size: 48KB"
        echo "license: GPL-2.0-or-later"
        ;;
      unp-2.0~pre9_1)
        echo "pkgname: unp"
        echo "pkgver: unp-2.0~pre9_1"
        echo "short_desc: Unpack almost anything"
        echo "installed_size: 44KB"
        echo "filename-size: 16KB"
        echo "license: GPL-2.0-only"
        ;;
      *)
        exit 2
        ;;
    esac
    ;;
  --)
    case "${{2:-}}" in
      ripgrep)
        echo "pkgname: ripgrep"
        echo "pkgver: ripgrep-16.0.0_1"
        echo "state: installed"
        ;;
      *)
        exit 2
        ;;
    esac
    ;;
  *)
    echo "unexpected args: $*" >&2
    exit 1
    ;;
esac
"#,
            log = log_path.display()
        ),
    );

    let env = [(ENV_XBPS_QUERY, script_path.to_str().unwrap())];

    let desc_out = home.run(&["describe"], None);
    assert!(desc_out.status.success());
    let catalog: CatalogDescription = serde_json::from_slice(&desc_out.stdout).unwrap();
    for act in ["search", "show"] {
        let entry = catalog
            .actions
            .iter()
            .find(|a| a.thing == "software" && a.act == act)
            .unwrap_or_else(|| panic!("missing software {act} in describe"));
        assert!(!entry.mutates, "software {act}");
        assert!(!entry.needs_root, "software {act}");
    }

    let search_human = home.run_with_env(&["software", "search", "ripgrep"], None, &env);
    assert!(
        search_human.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&search_human.stderr)
    );
    let human_text = String::from_utf8(search_human.stdout).unwrap();
    assert!(human_text.contains("ripgrep-16.0.0_1"), "{human_text}");
    assert!(human_text.contains("installed"), "{human_text}");
    assert!(human_text.contains("ripgrep-all-0.10.10_1"), "{human_text}");
    assert!(human_text.contains("available"), "{human_text}");

    let search_limit = home.run_with_env(&["software", "search", "ripgrep", "--limit", "1", "--json"], None, &env);
    assert!(search_limit.status.success());
    let val: Value = serde_json::from_slice(&search_limit.stdout).unwrap();
    assert_eq!(val["total"], 2);
    assert_eq!(val["truncated"], true);
    assert_eq!(val["packages"].as_array().unwrap().len(), 1);
    assert_eq!(val["packages"][0]["name"], "ripgrep");
    assert_eq!(val["packages"][0]["installed"], true);

    let search_stdin = home.run_with_env(
        &["software", "search", "--json", "--input", "-"],
        Some(r#"{"query":"ripgrep"}"#),
        &env,
    );
    assert!(search_stdin.status.success());
    let val: Value = serde_json::from_slice(&search_stdin.stdout).unwrap();
    assert_eq!(val["total"], 2);
    assert_eq!(val["truncated"], false);

    let search_dash = home.run_with_env(&["software", "search", "--json", "--", "-dash"], None, &env);
    assert!(
        search_dash.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&search_dash.stderr)
    );
    let val: Value = serde_json::from_slice(&search_dash.stdout).unwrap();
    assert_eq!(val["packages"][0]["name"], "dash-tool");

    let search_literal_json = home.run_with_env(&["software", "search", "--", "--json"], None, &env);
    assert!(
        search_literal_json.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&search_literal_json.stderr)
    );
    let literal_human = String::from_utf8(search_literal_json.stdout).unwrap();
    assert!(literal_human.contains("json-tool-1.0_1"), "{literal_human}");
    assert!(!literal_human.trim_start().starts_with('{'), "{literal_human}");

    let search_empty = home.run_with_env(&["software", "search", "nonexistent", "--json"], None, &env);
    assert!(search_empty.status.success());
    let val: Value = serde_json::from_slice(&search_empty.stdout).unwrap();
    assert_eq!(
        val,
        json!({ "query": "nonexistent", "packages": [], "total": 0, "truncated": false })
    );

    let show_rg = home.run_with_env(&["software", "show", "ripgrep", "--json"], None, &env);
    assert!(
        show_rg.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&show_rg.stderr)
    );
    let val: Value = serde_json::from_slice(&show_rg.stdout).unwrap();
    assert_eq!(val["name"], "ripgrep");
    assert_eq!(val["version"], "16.0.0_1");
    assert_eq!(val["installed"], true);
    assert_eq!(val["installed_version"], "16.0.0_1");
    assert_eq!(val["installed_size"], "5388KB");
    assert_eq!(val["download_size"], "1692KB");
    assert_eq!(val["license"], "MIT");

    let show_tree_human = home.run_with_env(&["software", "show", "tree"], None, &env);
    assert!(show_tree_human.status.success());
    let tree_text = String::from_utf8(show_tree_human.stdout).unwrap();
    assert!(tree_text.contains("name: tree"), "{tree_text}");
    assert!(tree_text.contains("installed: no"), "{tree_text}");
    assert!(tree_text.contains("installed-size: 114KB"), "{tree_text}");

    let show_tree_json = home.run_with_env(
        &["software", "show", "--json", "--input", "-"],
        Some(r#"{"package":"tree"}"#),
        &env,
    );
    assert!(show_tree_json.status.success());
    let val: Value = serde_json::from_slice(&show_tree_json.stdout).unwrap();
    assert_eq!(val["installed"], false);
    assert_eq!(val["installed_version"], Value::Null);

    let show_tilde = home.run_with_env(&["software", "show", "unp-2.0~pre9_1", "--json"], None, &env);
    assert!(
        show_tilde.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&show_tilde.stderr)
    );
    let val: Value = serde_json::from_slice(&show_tilde.stdout).unwrap();
    assert_eq!(val["name"], "unp");
    assert_eq!(val["version"], "2.0~pre9_1");
    assert_eq!(val["installed"], false);

    let show_missing = home.run_with_env(&["software", "show", "nonexistent", "--json"], None, &env);
    assert_eq!(
        show_missing.status.code(),
        Some(i32::from(ErrorKind::InvalidInput.exit_code()))
    );
    let err: Value = serde_json::from_slice(&show_missing.stderr).unwrap();
    assert_eq!(err["error"]["kind"], "invalid-input");

    let log_before = fs::read_to_string(&log_path).unwrap();
    let show_bad = home.run_with_env(&["software", "show", "--repository", "--json"], None, &env);
    assert_eq!(
        show_bad.status.code(),
        Some(i32::from(ErrorKind::InvalidInput.exit_code()))
    );
    assert_eq!(fs::read_to_string(&log_path).unwrap(), log_before);

    let help_search = home.run(&["software", "search", "--help"], None);
    assert!(help_search.status.success());
    assert!(
        String::from_utf8(help_search.stdout)
            .unwrap()
            .contains("crowbar software search")
    );
    let help_show = home.run(&["software", "show", "--help"], None);
    assert!(help_show.status.success());
    assert!(
        String::from_utf8(help_show.stdout)
            .unwrap()
            .contains("crowbar software show")
    );
}

#[test]
fn software_search_and_show_keep_the_packages_of_repositories_that_answered() {
    use crowbar_actions::software::ENV_XBPS_QUERY;

    let home = TempHome::new("software-incomplete");
    let script = home.root.join("xbps-query");
    write_script(
        &script,
        r#"#!/bin/sh
case "$1" in
  -L) printf '%s\n' '-1 https://away.example.org' '1 https://repo.example.org' ;;
  -l) echo 'ii tree-1_1 Recursive directory listing' ;;
  --) case "$2" in
    tree|local-only) printf 'pkgver: %s-1_1\nstate: installed\n' "$2" ;;
    *) exit 2 ;;
  esac ;;
  -MRs|-MR)
    echo 'ERROR: failed to open repository: https://away.example.org: I/O error' >&2
    case "$1 $3" in
      '-MRs tree') echo '[*] tree-2_1 Recursive directory listing' ;;
      '-MR tree') echo 'pkgver: tree-2_1' ;;
      '-MRs absent') ;;
      '-MR local-only'|'-MR absent') exit 2 ;;
      *) exit 2 ;;
    esac ;;
  *) exit 1 ;;
esac
"#
        .into(),
    );
    let env = [(ENV_XBPS_QUERY, script.to_str().unwrap())];
    let said = |args: &[&str]| {
        let out = home.run_with_env(args, None, &env);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    };
    for action in ["search", "show"] {
        let text = said(&["software", action, "tree"]);
        assert!(
            text.contains("tree") && text.contains("repository didn't answer"),
            "{text}"
        );
        let json: Value = serde_json::from_str(&said(&["software", action, "tree", "--json"])).unwrap();
        assert_eq!(json["incomplete"], true);
        let catalog = crowbar_actions::describe();
        let entry = catalog
            .actions
            .iter()
            .find(|a| a.thing == "software" && a.act == action)
            .unwrap();
        let fields = &entry.output_schema["properties"];
        assert_eq!(fields["incomplete"]["type"], "boolean");
        for key in json.as_object().unwrap().keys() {
            assert!(fields.get(key).is_some(), "{action} omits {key} from its schema");
        }
        let package = if action == "search" {
            assert_eq!(json["total"], 1);
            assert_eq!(json["truncated"], false);
            &json["packages"][0]
        } else {
            &json
        };
        assert_eq!(package["name"], "tree");
        assert_eq!(package["version"], "2_1");
        assert_eq!(package["installed_version"], "1_1");
    }
    let local: Value = serde_json::from_str(&said(&["software", "show", "local-only", "--json"])).unwrap();
    assert_eq!(local["incomplete"], true);
    assert_eq!(local["installed_version"], "1_1");
    let unknown = home.run_with_env(&["software", "show", "absent"], None, &env);
    assert_eq!(unknown.status.code(), Some(4));
    let empty = said(&["software", "search", "absent"]);
    assert!(empty.contains("repository didn't answer"), "{empty}");
}

#[test]
fn software_search_and_show_give_a_package_the_name_and_icon_of_its_app() {
    use crowbar_actions::software::ENV_XBPS_QUERY;
    use serde_json::json;

    let home = TempHome::new("software-names");
    let script_path = home.root.join("fake-xbps-query.sh");
    write_script(
        &script_path,
        r#"#!/bin/sh
case "$1 ${3:-}" in
  "-L ") echo "14809 https://repo.example.org/current (RSA signed)" ;;
  "-l ") ;;
  "-Rs app") seq -f '[-] an-app-of-voids-%03g-1.0.0_1 An app with a line of the length that they often have' 0 499 ;;
  "-Rs plain") seq -f '[-] a-plain-package-%03g-1.0_1 A program with no launcher entry' 0 249 ;;
  "-Rs nvidia") echo "[-] nvidia-580.105_1 NVIDIA drivers for linux" ;;
  "-R nvidia") printf 'pkgname: nvidia\npkgver: nvidia-580.105_1\nshort_desc: NVIDIA drivers for linux\n' ;;
  "-Rs notion") echo "[-] notion-4.0.4_1 Tabbed, tiling window manager" ;;
  "-Rs "*) echo "[-] krita-6.0.5.1_1 Painting and image editing program" ;;
  "-R krita") printf 'pkgname: krita\npkgver: krita-6.0.5.1_1\n' ;;
  *) exit 2 ;;
esac
"#
        .into(),
    );
    let row = |package: &str, entry: &str, name: &str| {
        json!({
            "package": package, "pkgver": format!("{package}-6.0.5.1_1"), "entry": entry, "name": name,
            "line": "Digital Painting and Illustration Studio", "icon": format!("{package}.png"),
            "categories": ["Qt", "KDE", "Graphics"],
        })
    };
    let mut rows = vec![
        row("krita", "org.kde.krita.desktop", "Krita"),
        row("nvidia", "nvidia-settings.desktop", "NVIDIA X Server Settings"),
    ];
    rows.extend((0..500).map(|n| {
        let package = format!("an-app-of-voids-{n:03}");
        row(&package, &format!("org.example.{package}.desktop"), "An App of Void's")
    }));
    let folder = home.root.join("void-apps");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("apps.json"), json!({"schema": 1, "apps": rows}).to_string()).unwrap();
    let env = [
        (ENV_XBPS_QUERY, script_path.to_str().unwrap()),
        ("CROWBAR_TEST_VOID_APPS", folder.to_str().unwrap()),
    ];
    let said = |args: &[&str]| {
        let out = home.run_with_env(args, None, &env);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    };
    let krita = json!({
        "entry": "org.kde.krita.desktop", "name": "Krita",
        "line": "Digital Painting and Illustration Studio",
        "categories": ["Qt", "KDE", "Graphics"],
        "icon": folder.join("icons/krita.png"),
    });

    let found: Value = serde_json::from_str(&said(&["software", "search", "krita", "--json"])).unwrap();
    assert_eq!(found["packages"][0]["app"], krita);
    let shown: Value = serde_json::from_str(&said(&["software", "show", "krita", "--json"])).unwrap();
    assert_eq!((&shown["app"], shown.get("other_apps")), (&krita, None));
    let found = said(&["software", "search", "krita"]);
    assert!(found.contains("Painting and image editing program · Krita"), "{found}");
    let shown = said(&["software", "show", "krita"]);
    assert!(
        shown.contains("\napp: Krita · Digital Painting and Illustration Studio · Qt, KDE, Graphics · "),
        "{shown}"
    );
    assert!(shown.contains("icons/krita.png"), "{shown}");
    let found = said(&["software", "search", "nvidia"]);
    assert_eq!(
        found.trim_end(),
        "nvidia-580.105_1\tavailable\tNVIDIA drivers for linux · NVIDIA X Server Settings"
    );
    let shown = said(&["software", "show", "nvidia"]);
    assert!(
        shown.starts_with("name: nvidia\nversion: 580.105_1\ndescription: NVIDIA drivers for linux\n"),
        "{shown}"
    );

    let found = said(&["software", "search", "notion"]);
    assert_eq!(
        found.trim_end(),
        "notion-4.0.4_1\tavailable\tTabbed, tiling window manager"
    );

    for (query, limit, matches, most) in [
        ("plain", None, 200..=200, 45_000),
        ("app", None, 50..=199, 45_000),
        ("app", Some("200"), 200..=200, 256 * 1024),
        ("app", Some("500"), 500..=500, 256 * 1024),
    ] {
        let mut args = vec!["software", "search", query, "--json"];
        args.extend(limit.into_iter().flat_map(|limit| ["--limit", limit]));
        let answer = said(&args);
        let found: Value = serde_json::from_str(&answer).unwrap();
        let count = found["packages"].as_array().unwrap().len();
        assert!(matches.contains(&count), "{query} {limit:?} gives {count}");
        assert_eq!(found["truncated"], json!(found["total"] != json!(count)));
        assert!(answer.trim_end().len() <= most, "{count} take {} bytes", answer.len());
    }

    let nowhere = home.root.join("nowhere");
    let env = [env[0], ("CROWBAR_TEST_VOID_APPS", nowhere.to_str().unwrap())];
    let plain = home.run_with_env(&["software", "search", "krita", "--json"], None, &env);
    let plain: Value = serde_json::from_slice(&plain.stdout).unwrap();
    assert_eq!(plain["packages"][0]["name"], "krita");
    assert_eq!(plain["packages"][0].get("app"), None);
}

/// Writes an executable script from a child `sh`, so the only descriptor open
/// for writing it lives in that child. Written from this process, another test
/// thread's fork could inherit the descriptor before its exec, and running the
/// script then fails with "Text file busy".
pub(super) fn write_script(path: &Path, content: String) {
    let mut child = Command::new("/bin/sh")
        .args(["-c", r#"cat > "$1" && chmod 755 "$1""#, "sh"])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(content.as_bytes()).unwrap();
    assert!(child.wait().unwrap().success(), "could not write {}", path.display());
}

#[test]
fn appearance_sync_repairs_only_the_latest_choice_and_never_creates_a_revision() {
    let home = TempHome::new("sync");
    let store = home.appearance_paths().theme_store();
    let sync = || {
        let out = home.run(&["appearance", "sync", "--json"], None);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    assert_eq!(sync()["revision"], 0);
    assert!(!home.xdg_config.exists());
    let css = home.xdg_config.join("gtk-4.0/colors.css");
    fs::create_dir_all(&css).unwrap();
    for (revision, theme) in [(1, "nullkeel-light"), (2, "warm-paper")] {
        let out = home.run(&["appearance", "set", "--theme", theme, "--json"], None);
        assert!(out.status.success());
        let result: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(result["applications"]["revision"], revision);
        assert_eq!(result["applications"]["gtk4"], "write-failed");
        assert_eq!(result["applications"]["foot"], "restart-required");
        let warning = result["warnings"][0].as_str().unwrap();
        assert!(warning.contains("GTK 4") && warning.contains("appearance sync") && !warning.contains('/'));
    }
    let before = store.active_fingerprint();
    let gtk3 = home.xdg_config.join("gtk-3.0/settings.ini");
    let current = fs::read_to_string(&gtk3).unwrap();
    let personal = format!("{current}gtk-font-name=Inter 15\n");
    fs::write(&gtk3, &personal).unwrap();
    fs::remove_dir(&css).unwrap();
    let result = sync();
    assert_eq!(result["revision"], 2);
    assert_eq!(result["gtk4"], "restart-required");
    assert_eq!(result["gtk3"], "unchanged");
    assert_eq!(fs::read_to_string(&gtk3).unwrap(), personal);
    assert!(fs::read_to_string(&css).unwrap().contains("warm-paper"));
    assert_eq!(sync()["gtk4"], "unchanged");
    assert_eq!(store.active_fingerprint(), before);
    let rejected = home.run(&["appearance", "sync", "--input", r#"{"revision":1}"#, "--json"], None);
    assert!(!rejected.status.success());
    assert_eq!(store.active_fingerprint(), before);
}

#[test]
fn mouse_wake_is_independent_of_the_timer_and_legacy_preferences_keep_it_on() {
    let home = TempHome::new("idle-art-wake");
    let call = |args: &[&str]| -> Value {
        let out = home.run(&[&["idle-art"][..], args, &["--json"]].concat(), None);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let off = call(&["get"]);
    assert_eq!(off["wake_on_mouse"], true);
    assert_eq!(off["enabled"], false);
    let manual = call(&["set", "--wake-on-mouse=false"]);
    assert_eq!(manual["wake_on_mouse"], false);
    assert_eq!(manual["enabled"], false);
    let timed = call(&["set", "--profile", "automatic"]);
    assert_eq!(timed["wake_on_mouse"], false);
    assert_eq!(timed["enabled"], true);
    assert_eq!(call(&["disable"]), manual);
    assert_eq!(call(&["set", "--wake-on-mouse", "true"]), off);
    let file = home.root.join(".config/murmuration/idle.json");
    assert!(!file.exists());
    std::fs::write(
        file,
        r#"{"profile":"eco","fixed":true,"gentle":false,"dim":false,"natural":true}"#,
    )
    .unwrap();
    let old = call(&["get"]);
    assert_eq!(old["enabled"], true);
    assert_eq!(old["wake_on_mouse"], true);
    assert_eq!(old["profile"], "eco");
    assert_eq!(call(&["set", "--wake-on-mouse", "false"])["enabled"], true);
    assert_eq!(call(&["disable"])["fixed"], true);
    assert_eq!(call(&["get"])["wake_on_mouse"], false);
}

#[test]
fn idle_art_preserves_choices_and_reports_installation() {
    let home = TempHome::new("idle-art");
    let file = home.root.join(".config/murmuration/idle.json");
    let json = |args: &[&str]| -> Value {
        let out = home.run(args, None);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let off = json(&["idle-art", "get", "--json"]);
    assert_eq!(off["enabled"], false);
    assert!(off["installed"].is_boolean());
    assert!(!file.exists());
    let on = json(&["idle-art", "set", "--profile=eco", "--fixed", "true", "--json"]);
    assert_eq!(on["enabled"], true);
    assert_eq!(on["installed"], off["installed"]);
    assert!(file.is_file());
    assert!(!home.xdg_config.join("murmuration/idle.json").exists());
    let next = json(&[
        "idle-art",
        "set",
        "--natural=true",
        "--gentle",
        "false",
        "--dim",
        "true",
        "--json",
    ]);
    assert_eq!(next["profile"], "eco");
    assert_eq!(next["fixed"], true);
    assert_eq!(next["natural"], true);
    assert_eq!(next["gentle"], false);
    assert_eq!(next["dim"], true);
    let human = home.run(&["idle-art", "get"], None);
    assert!(String::from_utf8_lossy(&human.stdout).contains("installed: "));
    for (args, diagnostic) in [
        (&["--unknown"][..], "Unknown option"),
        (&["--profile"][..], "Missing value"),
        (&["--profile", "fast"][..], "Invalid value"),
        (&["--gentle", "sometimes"][..], "--gentle"),
        (&["--wake-on-mouse", "maybe"][..], "--wake-on-mouse"),
        (&[][..], "at least one"),
    ] {
        let out = home.run(&[&["idle-art", "set"][..], args].concat(), None);
        assert_eq!(out.status.code(), Some(i32::from(ErrorKind::InvalidInput.exit_code())));
        let message = String::from_utf8_lossy(&out.stderr);
        assert!(message.contains(diagnostic), "{message}");
        assert_eq!(json(&["idle-art", "get", "--json"]), next);
    }
    let mut manual = next;
    manual["enabled"] = Value::Bool(false);
    assert_eq!(json(&["idle-art", "disable", "--json"]), manual);
    assert_eq!(json(&["idle-art", "get", "--json"]), manual);
}

#[test]
fn idle_art_uses_the_launchers_account_file_across_shells() {
    use crowbar_actions::idle_art::{self, IdleArtPaths, IdleArtSettings, Profile};
    let home = TempHome::new("idle-art-shells");
    let paths = IdleArtPaths::in_home(&home.root);
    let stray = home.xdg_config.join("murmuration/idle.json");
    fs::create_dir_all(stray.parent().unwrap()).unwrap();
    let unrelated = serde_json::to_vec(&IdleArtSettings::default()).unwrap();
    fs::write(&stray, &unrelated).unwrap();
    let run = |args: &[&str], config: &str| -> Value {
        let out = home.run_with_env(args, None, &[("XDG_CONFIG_HOME", config)]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let first = home.xdg_config.to_str().unwrap();
    let second = home.root.join("another config");
    let get = &["idle-art", "get", "--json"];
    assert_eq!(run(get, first)["enabled"], false);
    let original = IdleArtSettings {
        profile: Profile::Balanced,
        ..IdleArtSettings::default()
    };
    idle_art::set(&paths, &original).unwrap();
    for config in [first, second.to_str().unwrap(), "relative", ""] {
        assert_eq!(run(get, config)["profile"], "balanced");
        let update = run(&["idle-art", "set", "--dim=true", "--json"], config);
        assert_eq!(update["profile"], "balanced");
        assert!(idle_art::load_saved(&paths).unwrap().unwrap().dim);
        assert_eq!(run(get, first), update);
        run(&["idle-art", "set", "--dim=false", "--json"], first);
        assert_eq!(idle_art::load_saved(&paths).unwrap(), Some(original.clone()));
    }
    assert_eq!(run(&["idle-art", "disable", "--json"], first)["enabled"], false);
    assert_eq!(
        idle_art::load_saved(&paths).unwrap(),
        Some(IdleArtSettings {
            enabled: false,
            ..original
        })
    );
    assert_eq!(fs::read(stray).unwrap(), unrelated);
    assert!(!second.exists());
    for invalid in ["", "relative"] {
        let out = home.run_with_env(&["idle-art", "set", "--fixed=true"], None, &[("HOME", invalid)]);
        assert_eq!(out.status.code(), Some(i32::from(ErrorKind::Unavailable.exit_code())));
    }
}
