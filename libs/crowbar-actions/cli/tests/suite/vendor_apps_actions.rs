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
const CODEX: &str = include_str!("../../../recipes/codex.toml");
const ARCH: &str = std::env::consts::ARCH;

const ANSWER_LIMIT: usize = 24_000;

static SEQ: AtomicU64 = AtomicU64::new(0);

pub(super) struct TempDir(pub(super) PathBuf);

pub(super) fn is_launcher_cache(home: &Path, path: &Path) -> bool {
    matches!(
        path.strip_prefix(home).ok().and_then(Path::to_str),
        Some(".local/share/applications/mimeinfo.cache" | ".local/share/applications/intent.cache")
    )
}

impl TempDir {
    pub(super) fn new(label: &str) -> Self {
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

pub(super) fn tarball(bin_name: &str, script: &[u8]) -> Vec<u8> {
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

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}

pub(super) struct StandIn {
    port: u16,
    pub(super) routes: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    pub(super) asked: Arc<Mutex<Vec<String>>>,
    downloads: Arc<AtomicU32>,
}

impl StandIn {
    pub(super) fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let routes: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
        let downloads = Arc::new(AtomicU32::new(0));
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let served = routes.clone();
        let asked_here = asked.clone();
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
                asked_here.lock().unwrap().push(path.clone());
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
            asked,
            downloads,
        }
    }

    pub(super) fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub(super) fn publish_github(&self, repo: &str, tag: &str, asset: &str, payload: Vec<u8>) {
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
        .env("CROWBAR_ROOT_HELPER_SOCKET", root_sock)
        .env("CROWBAR_TEST_SYSTEM", home.join("no-system"))
        .env("CROWBAR_TEST_XBPS_INSTALL", "/bin/true");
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

pub(super) fn spawn_fake_root_helper(
    sock: &Path,
    replies: Vec<RootReply>,
) -> std::thread::JoinHandle<Vec<RootRequest>> {
    let _ = fs::remove_file(sock);
    let listener = UnixListener::bind(sock).unwrap();
    std::thread::spawn(move || {
        let mut seen = Vec::new();
        let mut replies = replies.into_iter().peekable();
        while replies.peek().is_some() {
            let (stream, _) = listener.accept().unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
            let hello = framed.read_frame_bytes_before(deadline).unwrap();
            assert!(frames::states_version(&hello, PROTOCOL_VERSION));
            framed
                .write_frame_before(&json!({ "version": PROTOCOL_VERSION }), deadline)
                .unwrap();
            let req: RootRequest = framed.read_frame_before(deadline).unwrap();
            if matches!(&req, RootRequest::Act { act, .. } if *act == RootAct::snapshots_list()) {
                let result = json!({ "snapshots": [], "pending": null });
                framed.write_frame_before(&RootReply::Ok { result }, deadline).unwrap();
                continue;
            }
            let reply = replies.next().unwrap();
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
    let left: Vec<_> = fs::read_dir(home.join(".local/share/crowbaros/apps"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(left, [".lock"], "must keep nothing on a no");
    assert!(!home.join(".local/bin/rooted").exists());
    assert_eq!(seen.len(), 1, "must raise exactly one ask");
    assert_eq!(
        seen[0],
        RootRequest::Batch {
            acts: vec![
                RootAct::Action {
                    thing: "software".into(),
                    act: "install".into(),
                    args: json!({ "packages": ["libfoo", "libbar"], "sync": true }),
                },
                RootAct::Command {
                    argv: vec!["/usr/bin/install".into(), "-d".into(), "/etc/rooted-v3.1.0".into()],
                    cwd: "/".into(),
                },
            ],
            thread_id: Some("t-thread-99".into()),
        }
    );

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

#[test]
fn a_recipe_of_the_person_s_own_that_runs_a_command_as_root_is_refused_and_its_installed_app_can_still_go() {
    let dir = TempDir::new("own-root");
    let (home, shipped) = (dir.0.join("home"), dir.0.join("shipped"));
    let missing_sock = dir.0.join("must-never-connect.sock");
    let sock = PathBuf::from("/tmp").join(format!(
        "cb-va-own-{}-{}.sock",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let own = home.join(".config/crowbaros/recipes");
    fs::create_dir_all(&own).unwrap();
    fs::create_dir_all(&shipped).unwrap();
    let server = StandIn::new();
    let asset = format!("rooted-{ARCH}.tar.gz");
    let release = |version: &str| {
        let script = format!("#!/bin/sh\necho 'rooted {version}'\n");
        let tag = format!("v{version}");
        server.publish_github("example/rooted", &tag, &asset, tarball("rooted", script.as_bytes()));
    };
    release("1.0.0");
    let recipe = format!(
        r#"description = "A tool that undoes something as root"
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

[[root.remove]]
argv = ["/usr/bin/true"]
"#,
        server.base()
    );
    let why = "runs no other command as root";
    let refused = |args: &[&str], input: Option<&str>| {
        let out = run_crowbar(&home, &shipped, &missing_sock, None, args, input);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(said.contains(why), "{args:?}: {said}");
    };
    let ok = |sock: &Path, args: &[&str]| -> Value {
        let out = run_crowbar(&home, &shipped, sock, None, args, None);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    };

    let save = json!({ "name": "rooted", "toml": recipe }).to_string();
    refused(&["vendor-apps", "save", "--json", "--input", "-"], Some(&save));
    assert!(!own.join("rooted.toml").exists());

    fs::write(own.join("rooted.toml"), &recipe).unwrap();
    refused(&["vendor-apps", "show", "rooted"], None);
    refused(&["vendor-apps", "install", "rooted"], None);
    assert_eq!(server.downloads.load(Ordering::SeqCst), 0);

    fs::rename(own.join("rooted.toml"), shipped.join("rooted.toml")).unwrap();
    ok(&missing_sock, &["vendor-apps", "install", "rooted", "--json"]);
    fs::rename(shipped.join("rooted.toml"), own.join("rooted.toml")).unwrap();
    release("2.0.0");
    refused(&["vendor-apps", "update", "rooted"], None);

    let listed = ok(&missing_sock, &["vendor-apps", "list", "--json"]);
    assert!(listed["warnings"][0].as_str().unwrap().contains(why), "{listed}");
    let shown = ok(&missing_sock, &["vendor-apps", "show", "rooted", "--json"]);
    for app in [&listed["apps"][0], &shown] {
        assert_eq!(app["installed"], true);
        assert_eq!(app["title"], "Rooted");
        assert_eq!(app["version"], "rooted 1.0.0");
        assert_eq!(app["needs_root"], true);
    }

    let packages = recipe.replace(
        "[[root.remove]]\nargv = [\"/usr/bin/true\"]",
        "[root]\npackages = [\"libfoo\"]",
    );
    fs::write(own.join("rooted.toml"), packages).unwrap();
    let shown = ok(&missing_sock, &["vendor-apps", "show", "rooted", "--json"]);
    assert_eq!(shown["root_packages"], json!(["libfoo"]));
    assert_eq!(shown["root_remove"], json!([{ "argv": ["/usr/bin/true"], "cwd": "/" }]));

    let reply = RootReply::Ok {
        result: json!({ "exit_code": 0 }),
    };
    let helper = spawn_fake_root_helper(&sock, vec![reply]);
    let removed = ok(&sock, &["vendor-apps", "remove", "rooted", "--json"]);
    let act = RootAct::Command {
        argv: vec!["/usr/bin/true".into()],
        cwd: "/".into(),
    };
    assert_eq!(helper.join().unwrap(), [RootRequest::Act { act, thread_id: None }]);
    let _ = fs::remove_file(&sock);
    assert_eq!(removed["root_acts_ran"], 1);
    assert!(!home.join(".local/bin/rooted").exists());
}

#[test]
fn an_installed_app_whose_recipe_is_refused_says_why_and_one_with_none_says_missing() {
    let dir = TempDir::new("refused-recipe");
    let (home, shipped) = (dir.0.join("home"), dir.0.join("shipped"));
    let sock = dir.0.join("no-root-helper.sock");
    let own = home.join(".config/crowbaros/recipes");
    fs::create_dir_all(&own).unwrap();
    fs::create_dir_all(&shipped).unwrap();
    let server = StandIn::new();
    let asset = format!("tool-{ARCH}.tar.gz");
    server.publish_github(
        "example/tool",
        "v1.0.0",
        &asset,
        tarball("tool", b"#!/bin/sh\necho 'tool 1.0.0'\n"),
    );
    let recipe = format!(
        r#"description = "A tool"
format = "tarball"
updates_itself = false
version = ["tool", "--version"]

[origin]
github = "example/tool"
api = "{}"

[assets]
{ARCH} = "{asset}"

[checksum]
source = "github-digest"

[links]
tool = "bin/tool"
"#,
        server.base()
    );
    let run = |args: &[&str]| {
        let out = run_crowbar(&home, &shipped, &sock, None, args, None);
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {said}");
        String::from_utf8(out.stdout).unwrap()
    };
    let answers = || {
        let list: Value = serde_json::from_str(&run(&["vendor-apps", "list", "--json"])).unwrap();
        let show: Value = serde_json::from_str(&run(&["vendor-apps", "show", "tool", "--json"])).unwrap();
        (list, show)
    };
    fs::write(shipped.join("tool.toml"), &recipe).unwrap();
    run(&["vendor-apps", "install", "tool"]);
    let (_, show) = answers();
    assert_eq!(show["source"], "shipped");
    assert_eq!(show["recipe_error"], Value::Null);

    let path = own.join("tool.toml");
    let spoil = |from: &str, to: &str| fs::write(&path, recipe.replace(from, to)).unwrap();
    let long = format!("description = \"{}\"", "a".repeat(81));
    for (from, to, why) in [
        ("\"tarball\"", "\"tarbal\"", "unknown variant `tarbal`"),
        ("description = \"A tool\"", long.as_str(), "`description`"),
        (
            "[links]",
            "[[root.remove]]\nargv = [\"/usr/bin/true\"]\n\n[links]",
            "runs no other command as root",
        ),
        ("", "", "cannot read the recipe"),
    ] {
        if from.is_empty() {
            fs::remove_file(&path).unwrap();
            std::os::unix::fs::symlink(dir.0.join("gone.toml"), &path).unwrap();
        } else {
            spoil(from, to);
        }
        let (list, show) = answers();
        assert!(list["warnings"][0].as_str().unwrap().contains(why), "{list}");
        for app in [&list["apps"][0], &show] {
            assert_eq!(app["installed"], true);
            assert_eq!(app["version"], "tool 1.0.0");
            assert_eq!(app["source"], "refused");
            assert_eq!(app["replaces_shipped"], true);
            assert_eq!(app["recipe_path"], path.display().to_string());
        }
        assert!(show["recipe_error"].as_str().unwrap().contains(why), "{show}");
        assert_eq!(show["toml"], Value::Null);
        let page = run(&["vendor-apps", "show", "tool"]);
        assert!(
            page.lines()
                .any(|line| line.starts_with("recipe-error: ") && line.contains(why)),
            "{page}"
        );
    }

    fs::remove_file(&path).unwrap();
    fs::remove_file(shipped.join("tool.toml")).unwrap();
    let (list, show) = answers();
    for app in [&list["apps"][0], &show] {
        assert_eq!(app["source"], "missing");
        assert_eq!(app["recipe_path"], Value::Null);
    }
    assert_eq!(show["recipe_error"], Value::Null);
    run(&["vendor-apps", "remove", "tool"]);
}

#[test]
fn a_list_of_sixty_apps_is_short_enough_for_every_harness_to_pass_it_on_whole() {
    let dir = TempDir::new("sixty");
    let (home, shipped) = (dir.0.join("home"), dir.0.join("shipped"));
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&shipped).unwrap();
    let recipes = fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../recipes")).unwrap();
    let mut recipes: Vec<PathBuf> = recipes.map(|entry| entry.unwrap().path()).collect();
    recipes.retain(|path| path.extension().is_some_and(|extension| extension == "toml"));
    recipes.sort();
    for (at, recipe) in recipes.iter().cycle().take(60).enumerate() {
        let name = recipe.file_stem().unwrap().to_str().unwrap();
        let text = fs::read_to_string(recipe).unwrap();
        let text = text.replace(&format!("files = \"{name}\""), &format!("files = \"{name}-{at}\""));
        fs::write(shipped.join(format!("{name}-{at}.toml")), text).unwrap();
    }
    let list = ["vendor-apps", "list", "--json"];
    let out = run_crowbar(&home, &shipped, &dir.0.join("no-root-helper.sock"), None, &list, None);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let listed: Value = serde_json::from_slice(&out.stdout).unwrap();
    let apps = listed["apps"].as_array().unwrap();
    assert_eq!(apps.len(), 60);
    for app in apps {
        assert!(app.as_object().unwrap().values().all(|value| !value.is_null()), "{app}");
    }
    assert_eq!(listed.get("warnings"), None);
    let text = String::from_utf8(out.stdout).unwrap();
    let on_base = text.replace(shipped.to_str().unwrap(), "/usr/share/crowbaros/recipes");
    assert!(on_base.len() < ANSWER_LIMIT, "{} bytes", on_base.len());
}

#[test]
fn a_saved_app_table_is_kept_and_answers_name_the_app_for_people() {
    let dir = TempDir::new("app-table");
    let home = dir.0.join("home");
    fs::create_dir_all(&home).unwrap();
    let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("../recipes");
    let sock = dir.0.join("no-root-helper.sock");
    let run = |args: &[&str], input: Option<&str>| {
        let out = run_crowbar(&home, &shipped, &sock, None, args, input);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let app = json!({
        "name": "LocalSend",
        "group": "services",
        "maker": "LocalSend",
        "about": "Both devices\nneed it.\n\nThey have to be on one network.",
        "notes": ["A firewall can hide a device."],
        "words": ["transfer"],
        "homepage": "https://localsend.example.org/",
    });
    let save = json!({
        "name": "localsend",
        "recipe": {
            "description": "Send files to nearby devices",
            "app": app,
            "format": "appimage",
            "updates_itself": false,
            "origin": { "github": "example/localsend" },
            "assets": { ARCH: "LocalSend.AppImage" },
            "checksum": { "source": "github-digest" },
            "remove": { "keeps": [".local/share/localsend"], "holds": "settings and history" }
        }
    });
    run(
        &["vendor-apps", "save", "--json", "--input", "-"],
        Some(&save.to_string()),
    );

    let shown: Value = serde_json::from_str(&run(&["vendor-apps", "show", "localsend", "--json"], None)).unwrap();
    assert_eq!(shown["title"], "LocalSend");
    assert_eq!(shown["description"], "Send files to nearby devices");
    for key in ["group", "maker", "about", "notes", "homepage"] {
        assert_eq!(shown[key], app[key], "{key}");
    }
    assert_eq!(shown["entry"], "localsend.desktop");
    assert_eq!(
        shown["keeps"],
        json!([{"path": ".local/share/localsend", "bytes": null}])
    );
    assert_eq!(shown["holds"], "settings and history");

    let text = run(&["vendor-apps", "list", "--json"], None);
    let listed: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(listed.get("warnings"), None);
    let titled = |name: &str| {
        let apps = listed["apps"].as_array().unwrap();
        apps.iter().find(|app| app["name"] == name).unwrap().clone()
    };
    let chrome = titled("google-chrome");
    assert_eq!(chrome["title"], "Google Chrome");
    assert_eq!(chrome["group"], "browsers");
    assert_eq!(chrome["maker"], "Google");
    assert_eq!(chrome["entry"], "google-chrome.desktop");
    assert_eq!(titled("localsend")["title"], "LocalSend");
    assert_eq!(titled("codex")["entry"], Value::Null);

    let mut answers = vec![text, run(&["describe", "vendor-apps", "save"], None)];
    for app in listed["apps"].as_array().unwrap() {
        answers.push(run(
            &["vendor-apps", "show", app["name"].as_str().unwrap(), "--json"],
            None,
        ));
    }
    for answer in answers {
        let start: String = answer.chars().take(80).collect();
        assert!(
            answer.len() < ANSWER_LIMIT,
            "a harness may cut {} bytes short: {start}",
            answer.len()
        );
    }

    let table = run(&["vendor-apps", "list"], None);
    let row = table.lines().find(|line| line.starts_with("google-chrome ")).unwrap();
    assert!(row.ends_with("  Google Chrome: Google's web browser"), "{row}");
    let page = run(&["vendor-apps", "show", "localsend"], None);
    for line in [
        "title: LocalSend",
        "group: Services",
        "maker: LocalSend",
        "about: Both devices need it.",
        "about: They have to be on one network.",
        "note: A firewall can hide a device.",
        "keeps: ~/.local/share/localsend",
        "holds: settings and history",
    ] {
        assert!(page.lines().any(|said| said == line), "{line}, in:\n{page}");
    }
}
