// SPDX-License-Identifier: MIT
//! End-to-end tests for the `crowbar vendor-apps` OS actions:
//! - `crowbar describe` catalog entries
//! - `vendor-apps list`, `vendor-apps show`, `vendor-apps save` (including live `check_release`)
//! - `vendor-apps install`, `vendor-apps update`, `vendor-apps remove` as the person
//! - Recipes with `[root]` acts raising ONE ask with the whole ordered list via
//!   the root helper, and running NOTHING on a refusal.

use crowbar_ipc::frames::{self, FramedStream};
use crowbar_ipc::root_helper::{
    MAX_REQUEST_FRAME, OutputStream, PROTOCOL_VERSION, RootAct, RootErrorCode, RootReply, RootRequest,
};
use flate2::Compression;
use flate2::write::GzEncoder;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const CROWBAR: &str = env!("CARGO_BIN_EXE_crowbar");
const CODEX: &str = include_str!("../../recipes/codex.toml");
const ARCH: &str = std::env::consts::ARCH;

static SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("cb-va-actions-{label}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn tarball(bin_name: &str, script: &[u8]) -> Vec<u8> {
    let mut builder = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    let mut header = tar::Header::new_gnu();
    header.set_size(script.len() as u64);
    header.set_mode(0o755);
    header.set_entry_type(tar::EntryType::Regular);
    builder
        .append_data(&mut header, format!("bin/{bin_name}"), script)
        .unwrap();
    builder.into_inner().unwrap().finish().unwrap()
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}

struct StandIn {
    port: u16,
    routes: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    downloads: Arc<AtomicU32>,
}

impl StandIn {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let routes: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
        let downloads = Arc::new(AtomicU32::new(0));
        let served = routes.clone();
        let dl = downloads.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() {
                    continue;
                }
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                }
                let path = first.split_whitespace().nth(1).unwrap_or("").to_string();
                if path.starts_with("/download/") {
                    dl.fetch_add(1, Ordering::SeqCst);
                }
                let body = served.lock().unwrap().get(&path).cloned();
                let (status, body) = match body {
                    Some(b) => ("200 OK", b),
                    None => ("404 Not Found", b"not found".to_vec()),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        Self {
            port,
            routes,
            downloads,
        }
    }

    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn publish_github(&self, repo: &str, tag: &str, asset: &str, payload: Vec<u8>) {
        let digest = sha256_hex(&payload);
        let dl_path = format!("/download/{tag}/{asset}");
        let release_json = json!({
            "tag_name": tag,
            "assets": [{
                "name": asset,
                "browser_download_url": format!("{}{dl_path}", self.base()),
                "digest": format!("sha256:{digest}")
            }]
        });
        let mut map = self.routes.lock().unwrap();
        map.insert(dl_path, payload);
        map.insert(
            format!("/repos/{repo}/releases/latest"),
            serde_json::to_vec(&release_json).unwrap(),
        );
    }
}

fn run_crowbar(
    home: &Path,
    shipped: &Path,
    root_sock: &Path,
    thread_id: Option<&str>,
    args: &[&str],
    stdin_json: Option<&str>,
) -> Output {
    let mut cmd = Command::new(CROWBAR);
    cmd.args(args)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env("CROWBAR_INSTALL_SHIPPED_RECIPES", shipped)
        .env("CROWBAR_ROOT_HELPER_SOCKET", root_sock);
    if let Some(tid) = thread_id {
        cmd.env("CROWBAR_THREAD_ID", tid);
    }
    if stdin_json.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    if let Some(input) = stdin_json {
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    }
    child.wait_with_output().unwrap()
}

fn spawn_fake_root_helper(sock: &Path, replies: Vec<RootReply>) -> std::thread::JoinHandle<Vec<RootRequest>> {
    let _ = fs::remove_file(sock);
    let listener = UnixListener::bind(sock).unwrap();
    std::thread::spawn(move || {
        let mut seen = Vec::new();
        for reply in replies {
            let (stream, _) = listener.accept().unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
            let hello = framed.read_frame_bytes_before(deadline).unwrap();
            assert!(frames::states_version(&hello, PROTOCOL_VERSION));
            framed
                .write_frame_before(&json!({ "version": PROTOCOL_VERSION }), deadline)
                .unwrap();
            let req: RootRequest = framed.read_frame_before(deadline).unwrap();
            seen.push(req);
            if matches!(reply, RootReply::Ok { .. }) {
                framed
                    .write_frame_before(
                        &RootReply::Output {
                            stream: OutputStream::Stdout,
                            text: "root-step ok\n".into(),
                        },
                        deadline,
                    )
                    .unwrap();
            }
            framed.write_frame_before(&reply, deadline).unwrap();
        }
        seen
    })
}

#[test]
fn save_list_show_install_update_remove_round_trip_without_root() {
    let dir = TempDir::new("person-only");
    let home = dir.0.join("home");
    let shipped = dir.0.join("shipped");
    let missing_sock = dir.0.join("no-root-helper.sock");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&shipped).unwrap();
    fs::write(shipped.join("codex.toml"), CODEX).unwrap();

    let server = StandIn::new();
    let asset = format!("demo-{ARCH}.tar.gz");
    server.publish_github(
        "example/demo",
        "v1.0.0",
        &asset,
        tarball("demo", b"#!/bin/sh\necho 'demo 1.0.0'\n"),
    );

    // 1. Create a new recipe via `vendor-apps save --json --input -` with `check_release: true`
    // (the exact path Lever uses when asked to install an app without a shipped recipe).
    let save_input = json!({
        "name": "demo-tool",
        "check_release": true,
        "recipe": {
            "description": "Demo tool from a stand-in GitHub release",
            "format": "tarball",
            "updates_itself": false,
            "version": ["demo", "--version"],
            "origin": {
                "github": "example/demo",
                "api": server.base()
            },
            "assets": {
                ARCH: asset
            },
            "checksum": {
                "source": "github-digest"
            },
            "links": {
                "demo": "bin/demo"
            }
        }
    });
    let out = run_crowbar(
        &home,
        &shipped,
        &missing_sock,
        None,
        &["vendor-apps", "save", "--json", "--input", "-"],
        Some(&save_input.to_string()),
    );
    assert!(
        out.status.success(),
        "save failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let saved: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(saved["name"], "demo-tool");
    assert_eq!(saved["replaces_shipped"], false);
    assert_eq!(saved["needs_root"], false);
    assert_eq!(saved["checked_release"]["release"], "v1.0.0");
    assert!(home.join(".config/crowbaros/recipes/demo-tool.toml").is_file());

    // 2. `vendor-apps list --json` returns both the shipped recipe and the newly saved recipe.
    let out = run_crowbar(
        &home,
        &shipped,
        &missing_sock,
        None,
        &["vendor-apps", "list", "--json"],
        None,
    );
    assert!(out.status.success());
    let listed: Value = serde_json::from_slice(&out.stdout).unwrap();
    let apps = listed["apps"].as_array().unwrap();
    let names: Vec<&str> = apps.iter().map(|a| a["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["codex", "demo-tool"]);
    assert_eq!(apps[0]["source"], "shipped");
    assert_eq!(apps[1]["source"], "person");
    assert_eq!(apps[1]["installed"], false);

    // 3. `vendor-apps install --json` installs cleanly without touching any root helper socket.
    let out = run_crowbar(
        &home,
        &shipped,
        &missing_sock,
        None,
        &["vendor-apps", "install", "demo-tool", "--json"],
        None,
    );
    assert!(
        out.status.success(),
        "install failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let installed: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(installed["name"], "demo-tool");
    assert_eq!(installed["release"], "v1.0.0");
    assert_eq!(installed["version"], "demo 1.0.0");
    assert_eq!(installed["root_acts_ran"], 0);

    // 4. `vendor-apps show --json` reports installed version and recipe TOML.
    let out = run_crowbar(
        &home,
        &shipped,
        &missing_sock,
        None,
        &["vendor-apps", "show", "demo-tool", "--json"],
        None,
    );
    assert!(out.status.success());
    let shown: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(shown["installed"], true);
    assert_eq!(shown["version"], "demo 1.0.0");
    assert!(shown["toml"].as_str().unwrap().contains("github = \"example/demo\""));

    // 5. Publish v2.0.0 and run `vendor-apps update --json`.
    server.publish_github(
        "example/demo",
        "v2.0.0",
        &asset,
        tarball("demo", b"#!/bin/sh\necho 'demo 2.0.0'\n"),
    );
    let out = run_crowbar(
        &home,
        &shipped,
        &missing_sock,
        None,
        &["vendor-apps", "update", "demo-tool", "--json"],
        None,
    );
    assert!(out.status.success());
    let updated: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(updated["results"][0]["status"], "updated");
    assert_eq!(updated["results"][0]["version"], "demo 2.0.0");

    // 6. `vendor-apps remove --json` removes the app cleanly.
    let out = run_crowbar(
        &home,
        &shipped,
        &missing_sock,
        None,
        &["vendor-apps", "remove", "demo-tool", "--json"],
        None,
    );
    assert!(out.status.success());
    let removed: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(removed["name"], "demo-tool");
    assert_eq!(removed["root_acts_ran"], 0);
    assert!(!home.join(".local/bin/demo").exists());
}

#[test]
fn recipe_needing_root_raises_one_ask_with_whole_list_and_runs_nothing_on_no() {
    let dir = TempDir::new("root-batch");
    let home = dir.0.join("home");
    let shipped = dir.0.join("shipped");
    let sock = PathBuf::from("/tmp").join(format!(
        "cb-va-root-{}-{}.sock",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&shipped).unwrap();

    let server = StandIn::new();
    let asset = format!("rooted-{ARCH}.tar.gz");
    server.publish_github(
        "example/rooted",
        "v3.1.0",
        &asset,
        tarball("rooted", b"#!/bin/sh\necho 'rooted 3.1.0'\n"),
    );

    let recipe_toml = format!(
        "description = \"Rooted vendor app\"\n\
         format = \"tarball\"\n\
         updates_itself = false\n\
         version = [\"rooted\", \"--version\"]\n\n\
         [origin]\n\
         github = \"example/rooted\"\n\
         api = \"{}\"\n\n\
         [assets]\n\
         {ARCH} = \"{asset}\"\n\n\
         [checksum]\n\
         source = \"github-digest\"\n\n\
         [links]\n\
         rooted = \"bin/rooted\"\n\n\
         [root]\n\
         packages = [\"libfoo\", \"libbar\"]\n\n\
         [[root.install]]\n\
         argv = [\"/usr/bin/install\", \"-d\", \"/etc/rooted-{{version}}\"]\n\
         cwd = \"/\"\n\n\
         [[root.remove]]\n\
         argv = [\"/usr/bin/rm\", \"-rf\", \"/etc/rooted-{{version}}\"]\n",
        server.base()
    );
    fs::write(shipped.join("rooted.toml"), recipe_toml).unwrap();

    // 1. Refuse on install -> ONE batch ask sent, exit 5 (permission-denied),
    // NOTHING downloaded, NOTHING installed in home!
    let helper = spawn_fake_root_helper(
        &sock,
        vec![RootReply::Error {
            code: RootErrorCode::PermissionDenied,
            message: "Refused by person at Fulcrum ask.".into(),
        }],
    );
    let out = run_crowbar(
        &home,
        &shipped,
        &sock,
        Some("t-thread-99"),
        &["vendor-apps", "install", "rooted", "--json"],
        None,
    );
    let seen = helper.join().unwrap();
    assert_eq!(out.status.code(), Some(5), "expected exit 5 on refusal");
    assert_eq!(
        server.downloads.load(Ordering::SeqCst),
        0,
        "must download nothing on a no"
    );
    assert!(!home.join(".local/share/crowbaros/apps/rooted").exists());
    assert!(!home.join(".local/bin/rooted").exists());
    assert_eq!(seen.len(), 1, "must raise exactly one ask");
    assert_eq!(
        seen[0],
        RootRequest::Batch {
            acts: vec![
                RootAct::Action {
                    thing: "software".into(),
                    act: "install".into(),
                    args: json!({ "packages": ["libfoo", "libbar"] }),
                },
                RootAct::Command {
                    argv: vec!["/usr/bin/install".into(), "-d".into(), "/etc/rooted-v3.1.0".into()],
                    cwd: "/".into(),
                },
            ],
            thread_id: Some("t-thread-99".into()),
        }
    );

    // 2. Approve on install -> ONE batch ask sent, app installed, root_acts_ran == 2.
    let helper = spawn_fake_root_helper(
        &sock,
        vec![RootReply::Ok {
            result: json!({ "results": [{ "exit_code": 0 }, { "exit_code": 0 }] }),
        }],
    );
    let out = run_crowbar(
        &home,
        &shipped,
        &sock,
        None,
        &["vendor-apps", "install", "rooted", "--json"],
        None,
    );
    let seen = helper.join().unwrap();
    assert!(
        out.status.success(),
        "approved install failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let installed: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(installed["root_acts_ran"], 2);
    assert_eq!(installed["version"], "rooted 3.1.0");
    assert_eq!(seen.len(), 1);
    assert!(home.join(".local/bin/rooted").is_symlink());

    // 3. Refuse on remove -> ONE ask sent for recorded root_remove, nothing removed in home!
    let helper = spawn_fake_root_helper(
        &sock,
        vec![RootReply::Error {
            code: RootErrorCode::PermissionDenied,
            message: "Refused by person.".into(),
        }],
    );
    let out = run_crowbar(
        &home,
        &shipped,
        &sock,
        None,
        &["vendor-apps", "remove", "rooted", "--json"],
        None,
    );
    let seen = helper.join().unwrap();
    assert_eq!(out.status.code(), Some(5));
    assert_eq!(seen.len(), 1);
    assert_eq!(
        seen[0],
        RootRequest::Act {
            act: RootAct::Command {
                argv: vec!["/usr/bin/rm".into(), "-rf".into(), "/etc/rooted-v3.1.0".into()],
                cwd: "/".into(),
            },
            thread_id: None,
        }
    );
    assert!(
        home.join(".local/bin/rooted").is_symlink(),
        "must remove nothing on a no"
    );

    // 4. Approve on remove -> ONE ask sent, app removed cleanly!
    let helper = spawn_fake_root_helper(
        &sock,
        vec![RootReply::Ok {
            result: json!({ "exit_code": 0 }),
        }],
    );
    let out = run_crowbar(
        &home,
        &shipped,
        &sock,
        None,
        &["vendor-apps", "remove", "rooted", "--json"],
        None,
    );
    let seen = helper.join().unwrap();
    let _ = fs::remove_file(&sock);
    assert!(out.status.success());
    let removed: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(removed["root_acts_ran"], 1);
    assert_eq!(seen.len(), 1);
    assert!(!home.join(".local/bin/rooted").exists());
}

#[test]
fn save_rejects_bad_recipe_and_writes_nothing() {
    let dir = TempDir::new("save-bad");
    let home = dir.0.join("home");
    let shipped = dir.0.join("shipped");
    let sock = dir.0.join("none.sock");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&shipped).unwrap();

    let bad = json!({
        "name": "bad-app",
        "toml": "description = \"Bad\"\nformat = \"tarball\"\nupdates_itself = false\n"
    });
    let out = run_crowbar(
        &home,
        &shipped,
        &sock,
        None,
        &["vendor-apps", "save", "--json", "--input", "-"],
        Some(&bad.to_string()),
    );
    assert_eq!(out.status.code(), Some(2));
    assert!(!home.join(".config/crowbaros/recipes/bad-app.toml").exists());
}

#[test]
fn root_recipe_preflight_conflict_refuses_before_raising_root_ask() {
    let dir = TempDir::new("root-preflight");
    let home = dir.0.join("home");
    let shipped = dir.0.join("shipped");
    let missing_sock = dir.0.join("must-never-connect.sock");
    fs::create_dir_all(home.join(".local/bin")).unwrap();
    fs::create_dir_all(&shipped).unwrap();
    // Place the person's own file where the recipe wants to link `rooted`.
    fs::write(home.join(".local/bin/rooted"), b"#!/bin/sh\necho mine\n").unwrap();

    let server = StandIn::new();
    let asset = format!("rooted-{ARCH}.tar.gz");
    server.publish_github(
        "example/rooted",
        "v1.0.0",
        &asset,
        tarball("rooted", b"#!/bin/sh\necho 'rooted 1.0.0'\n"),
    );

    let recipe = format!(
        r#"description = "App with root acts and a conflicting link"
format = "tarball"
updates_itself = false
version = ["rooted", "--version"]

[origin]
github = "example/rooted"
api = "{}"

[assets]
{ARCH} = "{asset}"

[checksum]
source = "github-digest"

[links]
rooted = "bin/rooted"

[root]
packages = ["libfoo"]
"#,
        server.base()
    );
    fs::write(shipped.join("rooted.toml"), recipe).unwrap();

    // If preflight failed to catch the link conflict first, crowbar would try to
    // connect to `missing_sock` and fail with unavailable instead of conflict.
    let out = run_crowbar(
        &home,
        &shipped,
        &missing_sock,
        None,
        &["vendor-apps", "install", "rooted", "--json"],
        None,
    );
    assert_eq!(
        out.status.code(),
        Some(3),
        "expected conflict exit 3 before touching root helper; stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let err: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(err["error"]["kind"], "conflict");
    assert_eq!(
        server.downloads.load(Ordering::SeqCst),
        0,
        "must not download on preflight conflict"
    );
}

#[test]
fn hostile_upstream_release_tag_is_refused_before_root_expansion_or_ask() {
    let dir = TempDir::new("hostile-tag");
    let home = dir.0.join("home");
    let shipped = dir.0.join("shipped");
    let missing_sock = dir.0.join("must-never-connect.sock");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&shipped).unwrap();

    let server = StandIn::new();
    let asset = format!("rooted-{ARCH}.tar.gz");
    server.publish_github(
        "example/rooted",
        "../etc/passwd",
        &asset,
        tarball("rooted", b"#!/bin/sh\necho 'rooted'\n"),
    );

    let recipe = format!(
        r#"description = "App with root version placeholder"
format = "tarball"
updates_itself = false
version = ["rooted", "--version"]

[origin]
github = "example/rooted"
api = "{}"

[assets]
{ARCH} = "{asset}"

[checksum]
source = "github-digest"

[links]
rooted = "bin/rooted"

[[root.install]]
argv = ["/usr/bin/install", "-d", "/etc/rooted-{{version}}"]

[[root.remove]]
argv = ["/usr/bin/rm", "-rf", "/etc/rooted-{{version}}"]
"#,
        server.base()
    );
    fs::write(shipped.join("rooted.toml"), recipe).unwrap();

    let out = run_crowbar(
        &home,
        &shipped,
        &missing_sock,
        None,
        &["vendor-apps", "install", "rooted", "--json"],
        None,
    );
    assert_eq!(
        out.status.code(),
        Some(2),
        "expected invalid-input exit 2 on hostile tag; stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let err: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(err["error"]["kind"], "invalid-input");
    assert_eq!(
        server.downloads.load(Ordering::SeqCst),
        0,
        "must not download or touch root helper on hostile tag"
    );
}
