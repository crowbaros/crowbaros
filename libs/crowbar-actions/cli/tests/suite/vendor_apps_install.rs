//! `crowbar vendor-apps` as a person runs it, against a stand-in for Codex's
//! release on GitHub, and for Claude Code's own site, served on the
//! loopback address. Nothing is downloaded
//! from a vendor. Each test has a home of its own, and the command gets a
//! clean environment: no XDG variable reaches it.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use crowbar_actions::vendor_apps::recipe::{Entry, Source};
use flate2::Compression;
use flate2::write::GzEncoder;
use sha2::{Digest, Sha256, Sha512};

const CODEX: &str = include_str!("../../../recipes/codex.toml");
const CLAUDE_CODE: &str = include_str!("../../../recipes/claude-code.toml");
const ANTIGRAVITY_CLI: &str = include_str!("../../../recipes/antigravity-cli.toml");
const ARCH: &str = std::env::consts::ARCH;

/// The program, in Codex's package, that `codex` is linked to.
fn program() -> String {
    "bin/codex".to_string()
}

fn asset() -> String {
    format!("codex-package-{ARCH}-unknown-linux-musl.tar.gz")
}

/// A stand-in for Codex's package, laid out as the real one is, at its
/// root: its description, its programs in bin/, the `rg` it puts on its
/// PATH, and resources, some read-only, as its voice libraries are.
fn package(script: &[u8]) -> Vec<u8> {
    let manifest = br#"{"entrypoint":"bin/codex","pathDir":"codex-path","resourcesDir":"codex-resources"}"#;
    let files: [(&str, u32, &[u8]); 6] = [
        ("./codex-package.json", 0o644, manifest),
        ("./bin/codex", 0o755, script),
        ("./bin/codex-exec-server", 0o755, b"#!/bin/sh\n"),
        ("./codex-path/rg", 0o755, b"#!/bin/sh\n"),
        ("./codex-resources/bwrap", 0o755, b"#!/bin/sh\n"),
        ("./codex-resources/voice/libvoice.so", 0o555, b"\x7fELF"),
    ];
    let mut builder = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    for (path, mode, contents) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(contents.len() as u64);
        header.set_mode(mode);
        header.set_entry_type(tar::EntryType::Regular);
        builder.append_data(&mut header, path, contents).unwrap();
    }
    builder.into_inner().unwrap().finish().unwrap()
}

/// A stand-in for a GitHub release, on 127.0.0.1.
struct StandIn {
    port: u16,
    routes: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    /// While set, a request for the latest release waits; `waiting` says
    /// one does.
    held: Arc<std::sync::atomic::AtomicBool>,
    waiting: Arc<std::sync::atomic::AtomicBool>,
    /// Every path asked for, in order.
    asked: Arc<Mutex<Vec<String>>>,
}

impl StandIn {
    fn new() -> StandIn {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let routes: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
        let served = routes.clone();
        let held: Arc<std::sync::atomic::AtomicBool> = Arc::default();
        let waiting: Arc<std::sync::atomic::AtomicBool> = Arc::default();
        let (held_here, waiting_here) = (held.clone(), waiting.clone());
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let asked_here = asked.clone();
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
                asked_here.lock().unwrap().push(path.clone());
                if path.ends_with("/releases/latest") {
                    while held_here.load(Ordering::SeqCst) {
                        waiting_here.store(true, Ordering::SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                }
                let body = served.lock().unwrap().get(&path).cloned();
                let (status, body) = match body {
                    Some(body) => ("200 OK", body),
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
        StandIn {
            port,
            routes,
            held,
            waiting,
            asked,
        }
    }

    fn api(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Publishes a release of a Codex that reports this version, as the
    /// latest. With `digest`, GitHub's digest says that in place of the
    /// file's own; with `sums`, the release has a file of checksums, which
    /// says that if given.
    fn publish(&self, version: &str, digest: Option<&str>, sums: Option<Option<&str>>) {
        let script = format!("#!/bin/sh\necho 'codex-cli {version}'\n");
        self.publish_package(version, &script, digest, sums);
    }

    /// Publishes a release of Codex's package whose `bin/codex` is `script`.
    fn publish_package(&self, version: &str, script: &str, digest: Option<&str>, sums: Option<Option<&str>>) {
        let tag = format!("rust-v{version}");
        let tarball = package(script.as_bytes());
        let sha = hex(&Sha256::digest(&tarball));
        let base = format!("{}/download/{tag}", self.api());
        let mut assets = vec![serde_json::json!({
            "name": asset(),
            "browser_download_url": format!("{base}/{}", asset()),
            "digest": format!("sha256:{}", digest.unwrap_or(&sha)),
        })];
        let mut routes = self.routes.lock().unwrap();
        if let Some(said) = sums {
            let text = format!(
                "{}  {}\n{}  other.tar.gz\n",
                said.unwrap_or(&sha),
                asset(),
                "0".repeat(64)
            );
            assets.push(serde_json::json!({
                "name": "codex_SHA256SUMS",
                "browser_download_url": format!("{base}/codex_SHA256SUMS"),
                "digest": null,
            }));
            routes.insert(format!("/download/{tag}/codex_SHA256SUMS"), text.into_bytes());
        }
        let release = serde_json::json!({ "tag_name": tag, "assets": assets });
        routes.insert(format!("/download/{tag}/{}", asset()), tarball);
        let body = serde_json::to_vec(&release).unwrap();
        routes.insert(format!("/repos/openai/codex/releases/tags/{tag}"), body.clone());
        routes.insert("/repos/openai/codex/releases/latest".into(), body);
    }
}

impl StandIn {
    /// Publishes a release of a Codex that reports this version, whose
    /// tarball holds its program under `name`.
    #[cfg(feature = "test-support")]
    fn publish_named(&self, version: &str, name: &str) {
        let tag = format!("rust-v{version}");
        let script = format!("#!/bin/sh\necho 'codex-cli {version}'\n");
        let tarball = tarball(name, script.as_bytes());
        let sha = hex(&Sha256::digest(&tarball));
        let release = serde_json::json!({ "tag_name": tag, "assets": [{
            "name": asset(),
            "browser_download_url": format!("{}/download/{tag}/{}", self.api(), asset()),
            "digest": format!("sha256:{sha}"),
        }]});
        let mut routes = self.routes.lock().unwrap();
        routes.insert(format!("/download/{tag}/{}", asset()), tarball);
        routes.insert(
            "/repos/openai/codex/releases/latest".into(),
            serde_json::to_vec(&release).unwrap(),
        );
    }
}

fn tarball(name: &str, contents: &[u8]) -> Vec<u8> {
    let mut builder = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    let mut header = tar::Header::new_gnu();
    header.set_size(contents.len() as u64);
    header.set_mode(0o755);
    builder.append_data(&mut header, name, contents).unwrap();
    builder.into_inner().unwrap().finish().unwrap()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A person's home, a folder standing for /usr/share/crowbaros/recipes, and
/// a folder of stand-in commands put first on PATH.
struct Person {
    root: PathBuf,
    stand_in: StandIn,
}

impl Person {
    fn new() -> Person {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("crowbar-install-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["home", "shipped", "commands"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        Person {
            root,
            stand_in: StandIn::new(),
        }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn shipped(&self) -> PathBuf {
        self.root.join("shipped")
    }

    fn recipe_at(&self, tag: Option<&str>) -> String {
        let mut entry = Entry::parse("codex", CODEX).unwrap();
        let Source::Download(recipe) = &mut entry.source else {
            panic!("Codex is a download");
        };
        assert_eq!(recipe.origin.tag, None);
        recipe.origin.api = Some(self.stand_in.api());
        recipe.origin.tag = tag.map(str::to_owned);
        entry.to_toml()
    }

    fn recipe(&self) -> String {
        self.recipe_at(None)
    }

    fn write_recipe(&self, folder: &Path, text: &str) {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("codex.toml"), text).unwrap();
    }

    fn person_recipes(&self) -> PathBuf {
        self.home().join(".config/crowbaros/recipes")
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_with(args, &[])
    }

    /// Runs the command with these variables besides.
    fn run_with(&self, args: &[&str], env: &[(&str, &Path)]) -> Output {
        let path = format!("{}:/usr/bin:/bin", self.root.join("commands").display());
        Command::new(env!("CARGO_BIN_EXE_crowbar"))
            .args(args)
            .env_clear()
            .env("HOME", self.home())
            .env("PATH", path)
            .env("CROWBAR_INSTALL_SHIPPED_RECIPES", self.shipped())
            .env("CROWBAR_TEST_SYSTEM", self.root.join("system"))
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    /// Runs the command and returns what it printed, failing if it failed.
    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success(), "{args:?} failed:\n{text}");
        text
    }

    /// Runs the command, which must fail, and returns what it printed.
    fn fails(&self, args: &[&str]) -> String {
        let out = self.run(args);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!out.status.success(), "{args:?} passed:\n{text}");
        text
    }

    /// What the next run that speaks says of an install stopped partway.
    /// `vendor-apps list` puts one right and says nothing of it, so this
    /// removes an app that is not installed: it takes the installer's lock,
    /// prints what the lock put right, and changes nothing else.
    fn next_run_says(&self) -> String {
        let out = self.fails(&["vendor-apps", "remove", "never-installed"]);
        assert!(out.contains("never-installed is not installed"), "{out}");
        out
    }

    fn link(&self) -> PathBuf {
        self.home().join(".local/bin/codex")
    }

    fn app(&self) -> PathBuf {
        self.home().join(".local/share/crowbaros/apps/codex")
    }

    /// Every file under `~/.local`, as paths from the home.
    fn files_in_local(&self) -> Vec<String> {
        fn walk(dir: &Path, home: &Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if entry.file_type().unwrap().is_dir() {
                    walk(&path, home, found);
                } else if path.file_name().unwrap() != ".lock" {
                    found.push(path.strip_prefix(home).unwrap().display().to_string());
                }
            }
        }
        let mut found = Vec::new();
        walk(&self.home().join(".local"), &self.home(), &mut found);
        found
    }

    fn codex_says(&self) -> String {
        let out = Command::new(self.link()).arg("--version").output().unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }
}

impl Drop for Person {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn the_shipped_codex_recipe_follows_the_latest_release_and_a_tag_keeps_one() {
    for (tag, after) in [(None, "9.0.0"), (Some("rust-v0.1.0"), "0.1.0")] {
        let person = Person::new();
        person.write_recipe(&person.shipped(), &person.recipe_at(tag));
        person.stand_in.publish("0.1.0", None, None);
        person.ok(&["vendor-apps", "install", "codex"]);
        assert_eq!(person.codex_says(), "codex-cli 0.1.0");
        person.stand_in.publish("9.0.0", None, None);
        person.ok(&["vendor-apps", "update"]);
        assert_eq!(person.codex_says(), format!("codex-cli {after}"));
    }
}

#[test]
fn installing_shows_the_origin_and_the_hash_checks_it_and_links_codex() {
    let person = Person::new();
    person.write_recipe(&person.shipped(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    let out = person.ok(&["vendor-apps", "install", "codex"]);
    let sha = {
        let routes = person.stand_in.routes.lock().unwrap();
        hex(&Sha256::digest(&routes[&format!("/download/rust-v0.1.0/{}", asset())]))
    };
    assert!(
        out.contains(&format!(
            "Using CrowbarOS's recipe {}/codex.toml.",
            person.shipped().display()
        )),
        "{out}"
    );
    assert!(
        out.contains(&format!(
            "Origin:  {}/repos/openai/codex, release rust-v0.1.0",
            person.stand_in.api()
        )),
        "{out}"
    );
    assert!(out.contains(&format!("File:    {}", asset())), "{out}");
    assert!(
        out.contains(&format!("SHA-256: {sha} (the checksum its release gives the file)")),
        "{out}"
    );
    assert!(out.contains("The download matches its SHA-256."), "{out}");
    assert!(out.contains("No signature was checked"), "{out}");
    assert!(out.contains("Linked ~/.local/bin/codex."), "{out}");
    assert!(out.find("SHA-256:").unwrap() < out.find("Downloading").unwrap());

    assert_eq!(std::fs::read_link(person.link()).unwrap(), person.app().join(program()));
    assert_eq!(person.codex_says(), "codex-cli 0.1.0");
    let mut files = person.files_in_local();
    files.sort();
    let app = ".local/share/crowbaros/apps/codex";
    let mut expected: Vec<String> = [
        "bin/codex",
        "bin/codex-exec-server",
        "codex-package.json",
        "codex-path/rg",
        "codex-resources/bwrap",
        "codex-resources/voice/libvoice.so",
        ".crowbar-install.json",
    ]
    .iter()
    .map(|f| format!("{app}/{f}"))
    .collect();
    expected.push(".local/bin/codex".into());
    expected.sort();
    assert_eq!(files, expected);
}

#[test]
fn a_person_s_recipe_takes_the_place_of_the_shipped_one_and_the_command_says_so() {
    let person = Person::new();
    // Shipped CODEX points to live GitHub, so reading it would fail offline.
    person.write_recipe(&person.shipped(), CODEX);
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    let out = person.ok(&["vendor-apps", "install", "codex"]);
    assert!(
        out.contains(&format!(
            "Using your recipe {}/codex.toml, which takes the place of CrowbarOS's {}/codex.toml.",
            person.person_recipes().display(),
            person.shipped().display()
        )),
        "{out}"
    );
    assert_eq!(person.codex_says(), "codex-cli 0.1.0");
}

#[test]
fn a_download_that_does_not_match_is_refused_and_nothing_of_it_is_left() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", Some(&"ab".repeat(32)), None);
    let out = person.fails(&["vendor-apps", "install", "codex"]);
    assert!(out.contains("does not match its SHA-256, so it is refused"), "{out}");
    assert!(out.contains(&format!("Expected: {}", "ab".repeat(32))), "{out}");
    assert_eq!(person.files_in_local(), Vec::<String>::new());
    assert!(std::fs::symlink_metadata(person.link()).is_err());
}

#[test]
fn a_file_of_checksums_in_the_release_checks_the_download() {
    let person = Person::new();
    let recipe = person.recipe().replace(
        "source = \"github-digest\"",
        "source = \"sums\"\nfile = \"codex_SHA256SUMS\"",
    );
    person.write_recipe(&person.person_recipes(), &recipe);
    // GitHub's digest is wrong, so only the file of checksums can pass it.
    person.stand_in.publish("0.1.0", Some(&"ab".repeat(32)), Some(None));
    let out = person.ok(&["vendor-apps", "install", "codex"]);
    assert!(
        out.contains("(the release's file of checksums, codex_SHA256SUMS)"),
        "{out}"
    );
    assert_eq!(person.codex_says(), "codex-cli 0.1.0");

    person.ok(&["vendor-apps", "remove", "codex"]);
    person.stand_in.publish("0.1.0", None, Some(Some(&"cd".repeat(32))));
    let out = person.fails(&["vendor-apps", "install", "codex"]);
    assert!(out.contains("does not match its SHA-256"), "{out}");
    assert_eq!(person.files_in_local(), Vec::<String>::new());
}

#[test]
fn list_shows_the_version_the_app_reports_and_update_installs_a_newer_release() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    assert!(person.ok(&["vendor-apps", "list"]).contains("codex  available"));
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    assert!(
        person
            .ok(&["vendor-apps", "list"])
            .contains("codex  installed (codex-cli 0.1.0)")
    );

    let out = person.ok(&["vendor-apps", "update"]);
    assert!(out.contains("codex is up to date: codex-cli 0.1.0"), "{out}");
    assert!(!out.contains("Downloading"), "{out}");

    person.stand_in.publish("0.2.0", None, None);
    let out = person.ok(&["vendor-apps", "update"]);
    assert!(
        out.contains("codex reports codex-cli 0.1.0; the latest release is rust-v0.2.0."),
        "{out}"
    );
    assert!(out.contains("No signature was checked"), "{out}");
    assert_eq!(person.codex_says(), "codex-cli 0.2.0");
    assert!(
        person
            .ok(&["vendor-apps", "list"])
            .contains("codex  installed (codex-cli 0.2.0)")
    );
    let apps: Vec<_> = std::fs::read_dir(person.app().parent().unwrap())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(apps.iter().filter(|n| !n.starts_with(".lock")).count(), 1, "{apps:?}");
}

#[test]
fn update_does_not_install_again_the_file_installed_when_the_tag_has_no_version() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    {
        let mut routes = person.stand_in.routes.lock().unwrap();
        let latest = "/repos/openai/codex/releases/latest".to_string();
        let text = String::from_utf8(routes[&latest].clone()).unwrap();
        routes.insert(latest, text.replace("\"rust-v0.1.0\"", "\"nightly\"").into_bytes());
    }
    let out = person.ok(&["vendor-apps", "update"]);
    assert!(
        out.contains("codex is up to date: the release nightly is the one installed."),
        "{out}"
    );
    assert!(!out.contains("Downloading"), "{out}");
}

#[test]
fn update_leaves_an_app_that_updates_itself() {
    let person = Person::new();
    let recipe = person
        .recipe()
        .replace("updates_itself = false", "updates_itself = true");
    person.write_recipe(&person.person_recipes(), &recipe);
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    person.stand_in.publish("0.2.0", None, None);
    let out = person.ok(&["vendor-apps", "update"]);
    assert!(out.contains("codex updates itself, so it is left to."), "{out}");
    assert_eq!(person.codex_says(), "codex-cli 0.1.0");
}

#[test]
fn check_says_a_newer_release_is_available_and_downloads_and_installs_nothing() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);

    let out = person.ok(&["vendor-apps", "check"]);
    assert_eq!(out.trim(), "codex is up to date.", "{out}");

    person.stand_in.publish("0.2.0", None, None);
    person.stand_in.asked.lock().unwrap().clear();
    let out = person.ok(&["vendor-apps", "check", "--json"]);
    let answer: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        answer,
        serde_json::json!({"results": [{
            "name": "codex",
            "label": "Codex (codex)",
            "status": "available",
            "release": "rust-v0.2.0",
            "version": "codex-cli 0.1.0",
        }]})
    );
    assert_eq!(
        *person.stand_in.asked.lock().unwrap(),
        ["/repos/openai/codex/releases/latest"],
        "a check reads the release's metadata alone"
    );
    assert_eq!(person.codex_says(), "codex-cli 0.1.0");

    let out = person.ok(&["vendor-apps", "check"]);
    assert_eq!(
        out.trim(),
        "codex: rust-v0.2.0 is available; codex-cli 0.1.0 is installed.",
        "{out}"
    );
    let out = person.ok(&["vendor-apps", "update"]);
    assert!(out.contains("the latest release is rust-v0.2.0."), "{out}");
    assert_eq!(person.codex_says(), "codex-cli 0.2.0");
    let out = person.ok(&["vendor-apps", "check"]);
    assert_eq!(out.trim(), "codex is up to date.", "{out}");
}

/// Starts `program`, just copied, sleeping 30 seconds, while another test's
/// fork may still hold the copy open for writing.
fn spawn_copied(program: &Path) -> std::process::Child {
    const TEXT_FILE_BUSY: i32 = 26;
    for _ in 0..100 {
        match Command::new(program).arg("30").spawn() {
            Err(error) if error.raw_os_error() == Some(TEXT_FILE_BUSY) => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            started => return started.unwrap(),
        }
    }
    Command::new(program).arg("30").spawn().unwrap()
}

#[test]
fn check_says_a_running_app_runs_and_leaves_an_app_that_updates_itself_unasked() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    person.stand_in.publish("0.2.0", None, None);
    let sleeper = person.app().join("bin/sleeper");
    std::fs::copy("/bin/sleep", &sleeper).unwrap();
    let mut running = spawn_copied(&sleeper);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let answer = loop {
        let out = person.ok(&["vendor-apps", "check", "--json"]);
        let answer: serde_json::Value = serde_json::from_str(&out).unwrap();
        if answer["results"][0]["running"].is_array() || std::time::Instant::now() > deadline {
            break answer;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let _ = running.kill();
    let _ = running.wait();
    assert_eq!(answer["results"][0]["status"], "available", "{answer}");
    assert_eq!(answer["results"][0]["running"][0]["pid"], running.id(), "{answer}");

    let kept = person.home().join(".codex/packages/server");
    std::fs::create_dir_all(&kept).unwrap();
    let server = kept.join("codex-server");
    std::fs::copy("/bin/sleep", &server).unwrap();
    let mut serving = spawn_copied(&server);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let answer = loop {
        let out = person.ok(&["vendor-apps", "check", "--json"]);
        let answer: serde_json::Value = serde_json::from_str(&out).unwrap();
        if answer["results"][0]["running"].is_array() || std::time::Instant::now() > deadline {
            break answer;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let _ = serving.kill();
    let _ = serving.wait();
    assert_eq!(
        answer["results"][0]["running"][0]["pid"],
        serving.id(),
        "a program the app runs from what it keeps is its own: {answer}"
    );

    let recipe = person
        .recipe()
        .replace("updates_itself = false", "updates_itself = true");
    person.write_recipe(&person.person_recipes(), &recipe);
    person.ok(&["vendor-apps", "install", "codex"]);
    person.stand_in.asked.lock().unwrap().clear();
    let out = person.ok(&["vendor-apps", "check"]);
    assert_eq!(out.trim(), "codex updates itself.", "{out}");
    assert!(
        person.stand_in.asked.lock().unwrap().is_empty(),
        "an app that updates itself is not looked up"
    );
}

#[test]
fn check_says_a_lookup_failed_and_ends_well_for_the_rest() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    person.stand_in.routes.lock().unwrap().clear();
    let out = person.ok(&["vendor-apps", "check", "--json"]);
    let answer: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(answer["results"][0]["name"], "codex", "{answer}");
    assert_eq!(answer["results"][0]["status"], "unreachable", "{answer}");
    assert!(answer["results"][0]["message"].is_string(), "{answer}");
    let out = person.fails(&["vendor-apps", "check", "nothing-here"]);
    assert!(out.contains("nothing-here is not installed"), "{out}");

    std::fs::remove_file(person.person_recipes().join("codex.toml")).unwrap();
    let out = person.ok(&["vendor-apps", "check", "--json"]);
    let answer: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        answer["results"][0]["status"], "held",
        "a recipe gone is no unreachable vendor: {answer}"
    );
    assert_eq!(
        answer["results"][0]["message"],
        "Its recipe is gone. It still works, and CrowbarOS doesn't update it."
    );
}

fn installed_with_a_launcher_step() -> Person {
    let person = Person::new();
    let recipe = person.recipe()
        + "\n[install]\nrun = [\"bin/codex\", \"install\"]\ncreates = [\".local/share/applications/codex.desktop\"]\n";
    person.write_recipe(&person.person_recipes(), &recipe);
    let script = r#"#!/bin/sh
set -e
if [ "$1" = install ]; then
    mkdir -p "$HOME/.local/share/applications"
    cat > "$HOME/.local/share/applications/codex.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Codex
Exec=codex %u
MimeType=x-scheme-handler/codex;
EOF
fi
echo 'codex-cli 0.1.0'
"#;
    person.stand_in.publish_package("0.1.0", script, None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    person
}

#[test]
fn the_launcher_cache_tracks_an_entry_an_install_step_makes_then_retires() {
    let person = installed_with_a_launcher_step();
    let cache = person.home().join(".local/share/applications/mimeinfo.cache");
    let registered = || {
        std::fs::read_to_string(&cache)
            .unwrap()
            .contains("x-scheme-handler/codex=codex.desktop;")
    };
    assert!(registered());
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.2.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    assert!(!registered());
}

#[test]
fn removing_an_install_steps_entry_clears_it_from_the_launcher_cache() {
    let person = installed_with_a_launcher_step();
    let entries = person.home().join(".local/share/applications");
    let cache = entries.join("mimeinfo.cache");
    std::fs::write(&cache, "[MIME Cache]\nx-scheme-handler/codex=codex.desktop;\n").unwrap();
    person.ok(&["vendor-apps", "remove", "codex"]);
    assert!(!entries.join("codex.desktop").exists());
    assert!(!std::fs::read_to_string(cache).unwrap().contains("codex.desktop"));
}

#[test]
fn remove_deletes_the_files_and_the_link_and_keeps_the_app_s_own_data() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    let data = person.home().join(".codex");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("auth.json"), "{\"signed-in\":true}").unwrap();
    let out = person.ok(&["vendor-apps", "remove", "codex"]);
    assert!(out.contains("Removed the link ~/.local/bin/codex."), "{out}");
    assert!(out.contains("Removed ~/.local/share/crowbaros/apps/codex."), "{out}");
    assert_eq!(person.files_in_local(), Vec::<String>::new());
    assert!(std::fs::symlink_metadata(person.link()).is_err());
    assert_eq!(
        std::fs::read_to_string(data.join("auth.json")).unwrap(),
        "{\"signed-in\":true}"
    );
    assert!(
        person
            .fails(&["vendor-apps", "remove", "codex"])
            .contains("codex is not installed")
    );
    assert!(person.ok(&["vendor-apps", "list"]).contains("codex  available"));
}

/// A stand-in for the background server Codex starts from its own copy of
/// itself in `~/.codex`: a program there that runs until it is stopped,
/// reaped as soon as it ends, and its process id in `~/.codex/daemon.pid`.
pub(super) struct Daemon {
    pub(super) pid: u32,
    ended: Arc<std::sync::atomic::AtomicBool>,
}

impl Daemon {
    fn start(person: &Person) -> Daemon {
        Daemon::start_in(person, ".codex")
    }

    /// The same, with the copy and the process id under `kept`, a path
    /// from the home.
    fn start_in(person: &Person, kept: &str) -> Daemon {
        Daemon::start_under(&person.home().join(kept))
    }

    pub(super) fn start_under(folder: &Path) -> Daemon {
        let bin = folder.join("packages/app-server-daemon/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let sleep = ["/usr/bin/sleep", "/bin/sleep"]
            .into_iter()
            .find(|path| Path::new(path).exists())
            .unwrap();
        std::fs::copy(sleep, bin.join("codex")).unwrap();
        let mut child = (0..50)
            .find_map(|_| match Command::new(bin.join("codex")).arg("300").spawn() {
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    None
                }
                started => Some(started.unwrap()),
            })
            .unwrap();
        let pid = child.id();
        std::fs::write(folder.join("daemon.pid"), pid.to_string()).unwrap();
        let ended: Arc<std::sync::atomic::AtomicBool> = Arc::default();
        let reaped = ended.clone();
        std::thread::spawn(move || {
            let _ = child.wait();
            reaped.store(true, Ordering::SeqCst);
        });
        Daemon { pid, ended }
    }

    fn has_ended(&self) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !self.ended.load(Ordering::SeqCst) {
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        true
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if self.ended.load(Ordering::SeqCst) {
            return;
        }
        let _ = Command::new("kill")
            .arg(self.pid.to_string())
            .stderr(Stdio::null())
            .status();
    }
}

/// A Codex whose `app-server daemon stop` does what `stop` says.
fn codex_that_stops_its_daemon(version: &str) -> String {
    format!(
        "#!/bin/sh\n\
         if [ \"$*\" = 'app-server daemon stop' ]; then\n\
           pid=$(cat \"$HOME/.codex/daemon.pid\")\n\
           kill \"$pid\"\n\
           while kill -0 \"$pid\" 2>/dev/null; do sleep 0.05; done\n\
           exit 0\n\
         fi\n\
         echo 'codex-cli {version}'\n"
    )
}

#[test]
fn removing_codex_stops_its_own_server_first_and_says_what_it_keeps_and_how_to_delete_it() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person
        .stand_in
        .publish_package("0.1.0", &codex_that_stops_its_daemon("0.1.0"), None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    let daemon = Daemon::start(&person);
    std::fs::write(person.home().join(".codex/auth.json"), [b'x'; 1200]).unwrap();
    let out = person.ok(&["vendor-apps", "remove", "codex"]);
    assert!(
        out.contains("Running codex's own step before removal: codex app-server daemon stop"),
        "{out}"
    );
    assert!(daemon.has_ended(), "{out}");
    assert!(!out.contains("still run"), "{out}");
    assert!(
        out.contains("codex's own settings and data in your home are kept:\n  ~/.codex/auth.json  1.2 KB\n")
            && out.contains("To delete them: rm -r ~/.codex/auth.json ~/.codex/packages\n"),
        "{out}"
    );
    assert!(person.home().join(".codex/auth.json").is_file());
    assert_eq!(person.files_in_local(), Vec::<String>::new());
}

#[test]
fn codex_installed_before_its_recipe_named_a_removal_still_has_its_server_stopped_and_its_data_named() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person
        .stand_in
        .publish_package("0.1.0", &codex_that_stops_its_daemon("0.1.0"), None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    let record_path = person.app().join(".crowbar-install.json");
    let mut record: serde_json::Value = serde_json::from_slice(&std::fs::read(&record_path).unwrap()).unwrap();
    assert!(record.as_object_mut().unwrap().remove("removal").is_some());
    std::fs::write(&record_path, serde_json::to_vec(&record).unwrap()).unwrap();
    let daemon = Daemon::start(&person);
    let out = person.ok(&["vendor-apps", "remove", "codex"]);
    assert!(daemon.has_ended(), "{out}");
    assert!(out.contains("To delete them: rm -r ~/.codex/packages\n"), "{out}");
}

#[test]
fn a_server_is_found_through_a_home_reached_by_a_link_and_after_its_folder_is_deleted() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    let daemon = Daemon::start(&person);
    std::fs::remove_dir_all(person.home().join(".codex")).unwrap();
    let linked_home = person.root.join("linked-home");
    std::os::unix::fs::symlink(person.home(), &linked_home).unwrap();
    let out = person.run_with(&["vendor-apps", "remove", "codex"], &[("HOME", &linked_home)]);
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{said}");
    assert!(said.contains(&format!("To stop them: kill {}", daemon.pid)), "{said}");
    assert!(!said.contains("rm -r"), "{said}");
}

#[test]
fn a_server_is_found_after_its_folder_under_a_linked_config_is_deleted() {
    let person = Person::new();
    let recipe = person.recipe().replace("\".codex/packages\"", "\".config/codex\"");
    person.write_recipe(&person.person_recipes(), &recipe);
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    let config = person.home().join(".config");
    let elsewhere = person.root.join("config-elsewhere");
    std::fs::rename(&config, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &config).unwrap();
    let daemon = Daemon::start_in(&person, ".config/codex");
    std::fs::remove_dir_all(elsewhere.join("codex")).unwrap();
    let out = person.ok(&["vendor-apps", "remove", "codex"]);
    assert!(out.contains(&format!("To stop them: kill {}", daemon.pid)), "{out}");
}

#[test]
fn an_app_installed_before_its_recipe_named_the_person_s_work_offers_none_of_it_for_deletion() {
    let person = Person::new();
    let recipe = person.recipe().replace(
        "keeps = [\".codex/packages\"]",
        "keeps = [\".codex/packages\"]\nwork = [\".codex/worktrees\"]",
    );
    assert!(recipe.contains("worktrees"));
    person.write_recipe(&person.person_recipes(), &recipe);
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    let record_path = person.app().join(".crowbar-install.json");
    let mut record: serde_json::Value = serde_json::from_slice(&std::fs::read(&record_path).unwrap()).unwrap();
    record["removal"] = serde_json::json!({ "keeps": [".codex"] });
    std::fs::write(&record_path, serde_json::to_vec(&record).unwrap()).unwrap();
    for folder in [".codex/packages/standalone", ".codex/worktrees/site"] {
        std::fs::create_dir_all(person.home().join(folder)).unwrap();
        std::fs::write(person.home().join(folder).join("file"), "text").unwrap();
    }
    let shown = person.ok(&["vendor-apps", "show", "codex"]);
    assert!(shown.contains("your-work: ~/.codex/worktrees"), "{shown}");
    let out = person.ok(&["vendor-apps", "remove", "codex"]);
    assert!(out.contains("To delete them: rm -r ~/.codex/packages\n"), "{out}");
    assert!(out.contains("Your own work can be in ~/.codex/worktrees"), "{out}");
}

#[test]
fn a_record_that_keeps_more_than_the_app_s_own_is_not_followed_on_remove() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    let record_path = person.app().join(".crowbar-install.json");
    let mut record: serde_json::Value = serde_json::from_slice(&std::fs::read(&record_path).unwrap()).unwrap();
    record["removal"]["keeps"] = serde_json::json!([".ssh"]);
    std::fs::write(&record_path, serde_json::to_vec(&record).unwrap()).unwrap();
    std::fs::create_dir_all(person.home().join(".ssh")).unwrap();
    std::fs::remove_file(person.person_recipes().join("codex.toml")).unwrap();
    let out = person.ok(&["vendor-apps", "remove", "codex"]);
    assert!(
        out.contains("record is not followed here, and the path is left"),
        "{out}"
    );
    assert!(!out.contains("rm -r"), "{out}");
    assert!(person.home().join(".ssh").is_dir());
}

#[test]
fn a_record_whose_link_points_out_of_the_app_s_folder_runs_no_step_before_removal() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person
        .stand_in
        .publish_package("0.1.0", &codex_that_stops_its_daemon("0.1.0"), None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    let record_path = person.app().join(".crowbar-install.json");
    let mut record: serde_json::Value = serde_json::from_slice(&std::fs::read(&record_path).unwrap()).unwrap();
    record["links"]["codex"] = serde_json::json!("/bin/sh");
    std::fs::write(&record_path, serde_json::to_vec(&record).unwrap()).unwrap();
    let daemon = Daemon::start(&person);
    let out = person.ok(&["vendor-apps", "remove", "codex"]);
    assert!(
        out.contains("step before removal, codex app-server daemon stop, is not run: its link codex points at \"/bin/sh\", outside the app's folder"),
        "{out}"
    );
    assert!(out.contains(&format!("To stop them: kill {}", daemon.pid)), "{out}");
}

#[test]
fn a_program_in_the_app_s_folder_that_links_elsewhere_is_not_run_before_removal() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person
        .stand_in
        .publish_package("0.1.0", &codex_that_stops_its_daemon("0.1.0"), None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    let program = person.app().join("bin/codex");
    std::fs::remove_file(&program).unwrap();
    std::os::unix::fs::symlink("/bin/sh", &program).unwrap();
    let daemon = Daemon::start(&person);
    let out = person.ok(&["vendor-apps", "remove", "codex"]);
    assert!(
        out.contains("is not run: bin/codex points outside the app's folder"),
        "{out}"
    );
    assert!(out.contains(&format!("To stop them: kill {}", daemon.pid)), "{out}");
}

#[test]
fn a_record_whose_step_before_removal_names_a_path_runs_nothing() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    let record_path = person.app().join(".crowbar-install.json");
    let mut record: serde_json::Value = serde_json::from_slice(&std::fs::read(&record_path).unwrap()).unwrap();
    record["removal"]["before"] = serde_json::json!(["../../../bin/sh", "-c", "exit 0"]);
    record["creates"] = serde_json::json!([".local/bin/../../../bin/sh"]);
    std::fs::write(&record_path, serde_json::to_vec(&record).unwrap()).unwrap();
    let out = person.ok(&["vendor-apps", "remove", "codex"]);
    assert!(out.contains("is not run:"), "{out}");
    assert!(!out.contains("Running codex's own step before removal"), "{out}");
}

#[test]
fn a_server_codex_does_not_stop_is_named_with_how_to_stop_it_and_codex_is_removed_all_the_same() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    let script = "#!/bin/sh\n\
                  if [ \"$1\" = app-server ]; then echo 'no daemon is running' >&2; exit 1; fi\n\
                  echo 'codex-cli 0.1.0'\n";
    person.stand_in.publish_package("0.1.0", script, None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    let daemon = Daemon::start(&person);
    let out = person.ok(&["vendor-apps", "remove", "codex"]);
    assert!(
        out.contains("codex's step before removal, codex app-server daemon stop: it failed (exit status: 1): no daemon is running. codex is removed all the same."),
        "{out}"
    );
    let program = person.home().join(".codex/packages/app-server-daemon/bin/codex");
    assert!(out.contains("codex's own processes still run:"), "{out}");
    assert!(
        out.contains(&format!("  {}  {} 300", daemon.pid, program.display())),
        "{out}"
    );
    assert!(out.contains(&format!("To stop them: kill {}", daemon.pid)), "{out}");
    assert!(Path::new(&format!("/proc/{}", daemon.pid)).exists());
    assert_eq!(person.files_in_local(), Vec::<String>::new());
}

#[test]
fn the_result_of_removing_codex_names_what_still_runs_and_what_it_keeps() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    let daemon = Daemon::start(&person);
    let show = || -> serde_json::Value {
        serde_json::from_str(&person.ok(&["vendor-apps", "show", "codex", "--json"])).unwrap()
    };
    let recipe = person.person_recipes().join("codex.toml");
    let aside = recipe.with_extension("aside");
    for has_a_recipe in [true, false] {
        let shown = show();
        assert_eq!(shown["running"][0]["pid"], daemon.pid, "{has_a_recipe}: {shown}");
        assert_eq!(shown.get("trash_waits_for"), None, "its own step stops it: {shown}");
        if has_a_recipe {
            std::fs::rename(&recipe, &aside).unwrap();
        }
    }
    std::fs::rename(&aside, &recipe).unwrap();
    let printed = person.ok(&["vendor-apps", "remove", "codex", "--json"]);
    let result: serde_json::Value = serde_json::from_str(&printed).unwrap();
    let program = person.home().join(".codex/packages/app-server-daemon/bin/codex");
    assert_eq!(
        result["still_running"],
        serde_json::json!([{ "pid": daemon.pid, "command": format!("{} 300", program.display()) }])
    );
    let bytes = std::fs::metadata(&program).unwrap().len();
    assert_eq!(
        result["kept"],
        serde_json::json!([{ "path": ".codex/packages", "bytes": bytes }])
    );
    assert_eq!(
        result["holds"],
        "settings, keys, sign-in, plugins, memories, automations, past sessions, attachments, and what you wrote for it, such as agents and skills. The ChatGPT app uses them too"
    );
    assert_eq!(result["work"], serde_json::json!([]));
}

#[test]
fn a_program_run_from_a_worktree_is_not_the_app_s_to_stop_nor_the_worktree_to_delete() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    let server = Daemon::start_in(&person, ".codex/worktrees/site");
    std::fs::create_dir_all(person.home().join(".codex/generated_images")).unwrap();
    let printed = person.ok(&["vendor-apps", "remove", "codex", "--json"]);
    let result: serde_json::Value = serde_json::from_str(&printed).unwrap();
    assert_eq!(result["still_running"], serde_json::json!([]));
    assert_eq!(result["kept"], serde_json::json!([]));
    assert_eq!(result["holds"], serde_json::Value::Null);
    assert_eq!(result["work"], serde_json::json!([".codex/worktrees"]));
    assert!(Path::new(&format!("/proc/{}", server.pid)).exists());
}

#[test]
fn a_program_in_the_person_s_folder_that_a_kept_path_links_to_is_not_the_app_s_to_stop() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    let server = Daemon::start_in(&person, "dotfiles/skills");
    std::fs::create_dir_all(person.home().join(".codex")).unwrap();
    std::os::unix::fs::symlink(
        person.home().join("dotfiles/skills"),
        person.home().join(".codex/skills"),
    )
    .unwrap();
    person.stand_in.publish("0.2.0", None, None);
    let checked: serde_json::Value =
        serde_json::from_str(&person.ok(&["vendor-apps", "check", "codex", "--json"])).unwrap();
    assert_eq!(checked["results"][0]["status"], "available", "{checked}");
    assert_eq!(checked["results"][0].get("running"), None, "{checked}");
    let printed = person.ok(&["vendor-apps", "remove", "codex", "--json"]);
    let result: serde_json::Value = serde_json::from_str(&printed).unwrap();
    assert_eq!(result["still_running"], serde_json::json!([]));
    assert_eq!(result["kept"][0]["path"], ".codex/skills");
    assert!(Path::new(&format!("/proc/{}", server.pid)).exists());
}

#[test]
fn a_program_of_the_person_s_own_in_the_link_s_place_is_left_and_nothing_installed() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    std::fs::create_dir_all(person.link().parent().unwrap()).unwrap();
    std::fs::write(person.link(), "#!/bin/sh\necho mine\n").unwrap();
    let out = person.fails(&["vendor-apps", "install", "codex"]);
    assert!(
        out.contains("~/.local/bin/codex is there already and is not codex's link"),
        "{out}"
    );
    assert_eq!(
        std::fs::read_to_string(person.link()).unwrap(),
        "#!/bin/sh\necho mine\n"
    );
    assert_eq!(person.files_in_local(), [".local/bin/codex"]);
}

#[test]
fn a_name_with_no_recipe_says_whether_void_carries_it() {
    let person = Person::new();
    let query = person.root.join("commands/xbps-query");
    std::fs::write(
        &query,
        "#!/bin/sh\n[ \"$1\" = -R ] || exit 1\ncase \"$2\" in ripgrep) echo ripgrep-15.1.0_1;; *) exit 2;; esac\n",
    )
    .unwrap();
    std::fs::set_permissions(&query, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

    let out = person.fails(&["vendor-apps", "install", "ripgrep"]);
    assert!(
        out.contains("there is no recipe for ripgrep in ~/.config/crowbaros/recipes or"),
        "{out}"
    );
    assert!(
        out.contains("Void's repositories carry ripgrep: install it with `sudo xbps-install ripgrep`."),
        "{out}"
    );
    let out = person.fails(&["vendor-apps", "install", "nothing-like-it"]);
    assert!(
        out.contains("Void's repositories do not carry nothing-like-it either."),
        "{out}"
    );

    // Overwrite rather than delete the stand-in so PATH does not fall through to Void's real xbps-query.
    std::fs::write(&query, "#!/bin/sh\necho 'no repository index' >&2\nexit 1\n").unwrap();
    let out = person.fails(&["vendor-apps", "install", "ripgrep"]);
    assert!(out.contains("no repository index"), "{out}");
    assert!(
        out.contains("Whether Void's repositories carry ripgrep is not known"),
        "{out}"
    );
}

#[test]
fn a_recipe_with_an_unknown_or_missing_key_is_refused_by_the_key_s_name() {
    let person = Person::new();
    person.write_recipe(
        &person.person_recipes(),
        &format!("mirror = \"x\"\n{}", person.recipe()),
    );
    let out = person.fails(&["vendor-apps", "install", "codex"]);
    assert!(out.contains("is refused") && out.contains("`mirror`"), "{out}");
    person.write_recipe(
        &person.person_recipes(),
        &person.recipe().replace("updates_itself = false\n", ""),
    );
    let out = person.fails(&["vendor-apps", "install", "codex"]);
    assert!(out.contains("is refused") && out.contains("`updates_itself`"), "{out}");
    assert_eq!(person.files_in_local(), Vec::<String>::new());
}

#[test]
fn a_part_not_supported_yet_is_refused_before_anything_is_fetched() {
    let person = Person::new();
    person.write_recipe(
        &person.person_recipes(),
        &format!(
            "{}\n[desktop]\nentry = \"codex.desktop\"\n",
            person.recipe().replace("format = \"tarball\"", "format = \"binary\"")
        ),
    );
    let out = person.fails(&["vendor-apps", "install", "codex"]);
    assert!(out.contains("(`[desktop]`) is not supported yet"), "{out}");
    assert!(!out.contains("Origin:"), "{out}");
}

#[test]
fn an_origin_that_is_not_https_is_refused() {
    let person = Person::new();
    person.write_recipe(
        &person.person_recipes(),
        &person.recipe().replace(&person.stand_in.api(), "http://example.org"),
    );
    let out = person.fails(&["vendor-apps", "install", "codex"]);
    assert!(
        out.contains("http://example.org/repos/openai/codex/releases/latest is not an https address"),
        "{out}"
    );
}

#[test]
fn a_link_that_cannot_be_written_leaves_the_installed_release_whole() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    // Block the symlink temp path with a directory so linking fails.
    let blocker = person.home().join(".local/bin/.codex.crowbar-install");
    std::fs::create_dir_all(blocker.join("in-the-way")).unwrap();
    person.stand_in.publish("0.1.0", None, None);
    let out = person.fails(&["vendor-apps", "install", "codex"]);
    assert!(out.contains("cannot link"), "{out}");
    assert!(person.ok(&["vendor-apps", "list"]).contains("codex  available"));
    assert!(!person.app().exists());

    std::fs::remove_dir_all(&blocker).unwrap();
    person.ok(&["vendor-apps", "install", "codex"]);
    std::fs::create_dir_all(blocker.join("in-the-way")).unwrap();
    person.stand_in.publish("0.2.0", None, None);
    let out = person.fails(&["vendor-apps", "install", "codex"]);
    assert!(out.contains("cannot link"), "{out}");
    assert!(
        person
            .ok(&["vendor-apps", "list"])
            .contains("codex  installed (codex-cli 0.1.0)")
    );
    assert_eq!(person.codex_says(), "codex-cli 0.1.0");
}

#[test]
fn an_update_stopped_partway_is_put_right_by_the_next_run() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    let backup = person.app().with_file_name(".backup-codex");
    std::fs::rename(person.app(), &backup).unwrap();
    std::fs::create_dir_all(person.app().join("bin")).unwrap();
    std::fs::write(person.app().join(program()), "#!/bin/sh\necho half\n").unwrap();
    let out = person.next_run_says();
    assert!(out.contains("codex's last install was stopped partway"), "{out}");
    let out = person.ok(&["vendor-apps", "list"]);
    assert!(out.contains("codex  installed (codex-cli 0.1.0)"), "{out}");
    assert_eq!(person.codex_says(), "codex-cli 0.1.0");
    assert!(!backup.exists());
}

#[test]
fn remove_refuses_a_bin_that_is_a_link_to_storage_elsewhere() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    let bin = person.home().join(".local/bin");
    let shared = person.root.join("shared-bin");
    std::fs::rename(&bin, &shared).unwrap();
    std::os::unix::fs::symlink(&shared, &bin).unwrap();
    let out = person.fails(&["vendor-apps", "remove", "codex"]);
    assert!(out.contains("is a symbolic link"), "{out}");
    assert!(!out.contains("Running codex's own step before removal"), "{out}");
    assert!(std::fs::symlink_metadata(shared.join("codex")).is_ok());
    assert!(person.app().exists());
}

/// The vendor's name for this machine, as Claude Code's site has it.
fn platform() -> String {
    let arch = match ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => panic!("no stand-in for {other}"),
    };
    let musl = if cfg!(target_env = "musl") { "-musl" } else { "" };
    format!("linux-{arch}{musl}")
}

/// What the stand-in Claude Code does after its install step's own work:
/// nothing more, fail, or stop the `crowbar` command that ran it.
#[derive(Clone, Copy, PartialEq)]
enum Step {
    Ends,
    Fails,
    StopsTheCommand,
    /// Writes its process ID to `~/step-pid`, and waits.
    Hangs,
    /// Installs nothing and ends well, as a step with updates turned off does.
    DoesNothing,
    /// Leaves a process of its own that writes `late` in the step's folder
    /// two seconds on, writes its process ID to `~/step-pid`, and waits.
    WritesLate,
    /// Leaves two processes that write in the step's files a second on, one
    /// in a session of its own, and fails.
    FailsLeavingWorkers,
    /// Writes its process ID to `~/step-pid`, and waits for `~/go`.
    WaitsForGo,
}

/// A stand-in for Claude Code of this version. Its install step does what
/// the real one does, in the same places: it copies itself into
/// `versions`, links `~/.local/bin/claude`, and makes its state and cache
/// folders and its settings.
fn claude(version: &str, step: Step) -> Vec<u8> {
    let before = if step == Step::DoesNothing {
        "echo 'Updates are disabled; nothing is installed.'; exit 0"
    } else {
        ""
    };
    let after = match step {
        Step::Ends | Step::DoesNothing => "",
        Step::Fails => "echo 'cannot finish' >&2; exit 3",
        Step::StopsTheCommand => "exec >/dev/null 2>&1; kill -KILL $PPID",
        Step::Hangs => "exec >/dev/null 2>&1; sleep 60 & echo $! > \"$HOME/step-pid\"; wait",
        Step::FailsLeavingWorkers => {
            "exec >/dev/null 2>&1; (sleep 1; echo late > \"$HOME/.local/share/claude/late\") & \
             setsid sh -c 'sleep 1; echo late > \"$HOME/.cache/claude/late\"' & exit 3"
        }
        Step::WaitsForGo => "echo $$ > \"$HOME/step-pid\"; while [ ! -e \"$HOME/go\" ]; do sleep 0.05; done",
        Step::WritesLate => {
            "exec >/dev/null 2>&1; (sleep 2; mkdir -p \"$HOME/.local/share/claude\"; \
             echo late > \"$HOME/.local/share/claude/late\") & echo $! > \"$HOME/step-pid\"; wait"
        }
    };
    format!(
        r#"#!/bin/sh
set -e
case "$1" in
--version) echo '{version} (Claude Code)' ;;
install)
    [ "$2" = '{version}' ] || {{ echo "asked to install $2" >&2; exit 9; }}
    {before}
    d="${{XDG_DATA_HOME:-$HOME/.local/share}}/claude/versions"
    mkdir -p "$d" "$HOME/.local/bin" "$HOME/.claude"
    mkdir -p "${{XDG_STATE_HOME:-$HOME/.local/state}}/claude/locks" "${{XDG_CACHE_HOME:-$HOME/.cache}}/claude/staging"
    cp "$0" "$d/$2"
    ln -sf "$d/$2" "$HOME/.local/bin/claude"
    [ -f "$HOME/.claude.json" ] || echo '{{}}' > "$HOME/.claude.json"
    {after}
    echo 'Claude Code successfully installed!'
    ;;
*) exit 2 ;;
esac
"#
    )
    .into_bytes()
}

impl StandIn {
    /// Publishes Claude Code of this version on the stand-in site, as the
    /// latest, compressed with zstd and plain, with both manifests. With
    /// `said`, the manifests say that in place of the files' own SHA-256.
    fn publish_claude(&self, version: &str, step: Step, said: Option<&str>) {
        let program = claude(version, step);
        let compressed = ruzstd::encoding::compress_to_vec(&program[..], ruzstd::encoding::CompressionLevel::Fastest);
        let manifest = |file: &[u8]| {
            let sha = hex(&Sha256::digest(file));
            let mut platforms = serde_json::Map::new();
            platforms.insert(
                platform(),
                serde_json::json!({ "checksum": said.unwrap_or(&sha), "size": file.len() }),
            );
            platforms.insert(
                "win32-x64".into(),
                serde_json::json!({ "checksum": "0".repeat(64), "size": 1 }),
            );
            serde_json::to_vec(&serde_json::json!({ "version": version, "platforms": platforms })).unwrap()
        };
        let base = "/claude-code-releases";
        let mut routes = self.routes.lock().unwrap();
        routes.insert(format!("{base}/{version}/manifest.json"), manifest(&program));
        routes.insert(format!("{base}/{version}/manifest.zst.json"), manifest(&compressed));
        routes.insert(format!("{base}/{version}/{}/claude", platform()), program);
        routes.insert(format!("{base}/{version}/{}/claude.zst", platform()), compressed);
        routes.insert(format!("{base}/latest"), format!("{version}\n").into_bytes());
    }

    fn site(&self) -> String {
        format!("{}/claude-code-releases", self.api())
    }
}

impl Person {
    /// The shipped Claude Code recipe, pointed at the stand-in site.
    fn claude_recipe(&self) -> String {
        CLAUDE_CODE.replace(
            "https://downloads.claude.ai/claude-code-releases",
            &self.stand_in.site(),
        )
    }

    fn ship_claude_recipe(&self) {
        std::fs::write(self.shipped().join("claude-code.toml"), self.claude_recipe()).unwrap();
    }

    fn claude(&self) -> PathBuf {
        self.home().join(".local/bin/claude")
    }

    fn claude_says(&self) -> String {
        let out = Command::new(self.claude()).arg("--version").output().unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    /// Every file under `~/.local`, sorted.
    fn sorted_local(&self) -> Vec<String> {
        let mut files = self.files_in_local();
        files.sort();
        files
    }
}

#[test]
fn claude_code_compressed_with_zstd_is_checked_against_its_manifest_and_placed_by_its_own_install_step() {
    let person = Person::new();
    person.ship_claude_recipe();
    person.stand_in.publish_claude("2.1.0", Step::Ends, None);
    let out = person.ok(&["vendor-apps", "install", "claude-code"]);
    let zst_sha = {
        let routes = person.stand_in.routes.lock().unwrap();
        hex(&Sha256::digest(
            &routes[&format!("/claude-code-releases/2.1.0/{}/claude.zst", platform())],
        ))
    };
    assert!(out.contains("Using CrowbarOS's recipe"), "{out}");
    assert!(
        out.contains(&format!(
            "Origin:  {}/2.1.0/{}, release 2.1.0",
            person.stand_in.site(),
            platform()
        )),
        "{out}"
    );
    assert!(
        out.contains(&format!("File:    2.1.0/{}/claude.zst", platform())),
        "{out}"
    );
    assert!(
        out.contains(&format!(
            "SHA-256: {zst_sha} (the field platforms.{}.checksum of the manifest 2.1.0/manifest.zst.json)",
            platform()
        )),
        "{out}"
    );
    assert!(
        out.contains(
            "Then:    claude install 2.1.0, the vendor's own install step, which makes ~/.local/bin/claude, \
             ~/.local/share/claude, ~/.local/state/claude, ~/.cache/claude"
        ),
        "{out}"
    );
    assert!(out.find("Then:").unwrap() < out.find("Downloading").unwrap());
    assert!(out.contains("The download matches its SHA-256."), "{out}");
    assert!(
        out.contains("No signature was checked: the recipe names one, and crowbar vendor-apps checks none yet."),
        "{out}"
    );
    assert!(
        out.contains("Running claude-code's own install step: claude install 2.1.0"),
        "{out}"
    );
    assert!(out.contains("Claude Code successfully installed!"), "{out}");

    assert_eq!(person.claude_says(), "2.1.0 (Claude Code)");
    assert_eq!(
        std::fs::read(person.home().join(".local/share/claude/versions/2.1.0")).unwrap(),
        claude("2.1.0", Step::Ends)
    );
    assert_eq!(
        person.sorted_local(),
        [
            ".local/bin/claude",
            ".local/share/claude/versions/2.1.0",
            ".local/share/crowbaros/apps/claude-code/.crowbar-install.json",
        ]
    );
    assert!(person.home().join(".cache/claude/staging").is_dir());

    assert!(
        person
            .ok(&["vendor-apps", "list"])
            .contains("claude-code  installed (2.1.0 (Claude Code))"),
        "{}",
        person.ok(&["vendor-apps", "list"])
    );
    person.stand_in.publish_claude("2.2.0", Step::Ends, None);
    let out = person.ok(&["vendor-apps", "update"]);
    assert!(out.contains("claude-code updates itself, so it is left to."), "{out}");
    assert!(!out.contains("Downloading"), "{out}");
    assert_eq!(person.claude_says(), "2.1.0 (Claude Code)");
}

#[test]
fn a_plain_program_from_a_vendor_s_site_checked_by_its_manifest_is_linked_and_updated() {
    let person = Person::new();
    let recipe = format!(
        r#"description = "A tool from its vendor's site"
format = "binary"
updates_itself = false
version = ["claude", "--version"]

[origin]
url = "{}"
latest = "latest"

[assets]
{ARCH} = "{{version}}/{}/claude"

[checksum]
source = "manifest"
file = "{{version}}/manifest.json"
field = "platforms.{}.checksum"

[links]
claude = "claude"
"#,
        person.stand_in.site(),
        platform(),
        platform()
    );
    std::fs::create_dir_all(person.person_recipes()).unwrap();
    std::fs::write(person.person_recipes().join("tool.toml"), recipe).unwrap();
    person.stand_in.publish_claude("1.0.0", Step::Ends, None);
    let out = person.ok(&["vendor-apps", "install", "tool"]);
    assert!(
        out.contains(&format!(
            "(the field platforms.{}.checksum of the manifest 1.0.0/manifest.json)",
            platform()
        )),
        "{out}"
    );
    assert!(out.contains("Linked ~/.local/bin/claude."), "{out}");
    assert!(!out.contains("install step"), "{out}");
    assert_eq!(
        std::fs::read_link(person.claude()).unwrap(),
        person.home().join(".local/share/crowbaros/apps/tool/claude")
    );
    assert_eq!(person.claude_says(), "1.0.0 (Claude Code)");

    assert!(
        person
            .ok(&["vendor-apps", "update"])
            .contains("tool is up to date: 1.0.0 (Claude Code)")
    );
    person.stand_in.publish_claude("1.1.0", Step::Ends, None);
    let out = person.ok(&["vendor-apps", "update"]);
    assert!(
        out.contains("tool reports 1.0.0 (Claude Code); the latest release is 1.1.0."),
        "{out}"
    );
    assert_eq!(person.claude_says(), "1.1.0 (Claude Code)");
    person.ok(&["vendor-apps", "remove", "tool"]);
    assert_eq!(person.files_in_local(), Vec::<String>::new());
}

#[test]
fn a_download_that_does_not_match_its_manifest_is_refused_and_its_step_never_runs() {
    let person = Person::new();
    person.ship_claude_recipe();
    person
        .stand_in
        .publish_claude("2.1.0", Step::Ends, Some(&"ab".repeat(32)));
    let out = person.fails(&["vendor-apps", "install", "claude-code"]);
    assert!(out.contains("does not match its SHA-256, so it is refused"), "{out}");
    assert!(!out.contains("Running"), "{out}");
    assert_eq!(person.files_in_local(), Vec::<String>::new());
    assert!(!person.home().join(".claude.json").exists());
}

#[test]
fn an_install_step_that_fails_partway_leaves_nothing_it_made_and_the_app_not_installed() {
    let person = Person::new();
    person.ship_claude_recipe();
    person.stand_in.publish_claude("2.1.0", Step::Fails, None);
    let out = person.fails(&["vendor-apps", "install", "claude-code"]);
    assert!(out.contains("cannot finish"), "{out}");
    assert!(
        out.contains("claude-code 2.1.0's install step failed (exit status: 3), so claude-code is not installed"),
        "{out}"
    );
    assert!(
        out.contains("What was there before this install of claude-code began is put back."),
        "{out}"
    );
    assert!(
        !out.contains("so claude-code is not installed, and what was there"),
        "{out}"
    );
    assert_eq!(person.files_in_local(), Vec::<String>::new());
    assert!(!person.home().join(".cache/claude").exists());
    assert!(!person.home().join(".local/state/claude").exists());
    assert!(person.ok(&["vendor-apps", "list"]).contains("claude-code  available"));
    assert!(person.home().join(".claude.json").is_file());

    person.stand_in.publish_claude("2.1.1", Step::Ends, None);
    person.ok(&["vendor-apps", "install", "claude-code"]);
    assert_eq!(person.claude_says(), "2.1.1 (Claude Code)");
}

#[test]
fn a_run_stopped_while_its_install_step_ran_has_what_the_step_made_removed_by_the_next_run() {
    let person = Person::new();
    person.ship_claude_recipe();
    person.stand_in.publish_claude("2.0.0", Step::StopsTheCommand, None);
    let out = person.run(&["vendor-apps", "install", "claude-code"]);
    assert!(!out.status.success());
    assert!(person.home().join(".local/share/claude/versions/2.0.0").is_file());

    person.stand_in.publish_claude("2.1.0", Step::Ends, None);
    person.ok(&["vendor-apps", "install", "claude-code"]);
    assert_eq!(
        person.sorted_local(),
        [
            ".local/bin/claude",
            ".local/share/claude/versions/2.1.0",
            ".local/share/crowbaros/apps/claude-code/.crowbar-install.json",
        ]
    );
}

#[test]
fn removing_claude_code_deletes_what_its_step_made_and_keeps_its_settings_and_sign_in() {
    let person = Person::new();
    person.ship_claude_recipe();
    person.stand_in.publish_claude("2.1.0", Step::Ends, None);
    person.ok(&["vendor-apps", "install", "claude-code"]);
    std::fs::write(person.home().join(".claude/settings.json"), "{\"theme\":\"dark\"}").unwrap();
    std::fs::write(person.home().join(".claude.json"), "{\"signed-in\":true}").unwrap();
    let out = person.ok(&["vendor-apps", "remove", "claude-code"]);
    for path in [
        ".local/bin/claude",
        ".local/share/claude",
        ".local/state/claude",
        ".cache/claude",
    ] {
        assert!(
            out.contains(&format!("Removed ~/{path}, which claude-code's install step made.")),
            "{out}"
        );
    }
    assert!(
        out.contains("To delete them: rm -r ~/.claude.json ~/.claude/settings.json\n"),
        "{out}"
    );
    assert_eq!(person.files_in_local(), Vec::<String>::new());
    assert!(!person.home().join(".cache/claude").exists());
    assert_eq!(
        std::fs::read_to_string(person.home().join(".claude/settings.json")).unwrap(),
        "{\"theme\":\"dark\"}"
    );
    assert_eq!(
        std::fs::read_to_string(person.home().join(".claude.json")).unwrap(),
        "{\"signed-in\":true}"
    );
    assert!(person.ok(&["vendor-apps", "list"]).contains("claude-code  available"));
}

#[test]
fn a_claude_of_the_person_s_own_is_left_and_nothing_downloaded() {
    let person = Person::new();
    person.ship_claude_recipe();
    person.stand_in.publish_claude("2.1.0", Step::Ends, None);
    std::fs::create_dir_all(person.claude().parent().unwrap()).unwrap();
    std::fs::write(person.claude(), "#!/bin/sh\necho mine\n").unwrap();
    let out = person.fails(&["vendor-apps", "install", "claude-code"]);
    assert!(
        out.contains("~/.local/bin/claude is there already, and crowbar vendor-apps did not make it"),
        "{out}"
    );
    assert!(!out.contains("Downloading"), "{out}");
    assert_eq!(
        std::fs::read_to_string(person.claude()).unwrap(),
        "#!/bin/sh\necho mine\n"
    );
    assert_eq!(person.files_in_local(), [".local/bin/claude"]);
}

#[test]
fn the_install_step_makes_its_files_under_the_home_whatever_the_xdg_variables_say() {
    let person = Person::new();
    person.ship_claude_recipe();
    person.stand_in.publish_claude("2.1.0", Step::Ends, None);
    let elsewhere = person.root.join("elsewhere");
    let (data, state, cache) = (elsewhere.join("data"), elsewhere.join("state"), elsewhere.join("cache"));
    let out = person.run_with(
        &["vendor-apps", "install", "claude-code"],
        &[
            ("XDG_DATA_HOME", &data),
            ("XDG_STATE_HOME", &state),
            ("XDG_CACHE_HOME", &cache),
        ],
    );
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!elsewhere.exists());
    assert!(person.home().join(".local/share/claude/versions/2.1.0").is_file());
    assert!(person.home().join(".local/state/claude/locks").is_dir());
    assert!(person.home().join(".cache/claude/staging").is_dir());
}

#[test]
fn ctrl_c_while_the_install_step_runs_stops_it_with_what_it_started_and_the_next_run_undoes_it() {
    let person = Person::new();
    person.ship_claude_recipe();
    person.stand_in.publish_claude("2.0.0", Step::Hangs, None);
    let path = format!("{}:/usr/bin:/bin", person.root.join("commands").display());
    let mut child = Command::new(env!("CARGO_BIN_EXE_crowbar"))
        .args(["vendor-apps", "install", "claude-code"])
        .env_clear()
        .env("HOME", person.home())
        .env("PATH", path)
        .env("CROWBAR_INSTALL_SHIPPED_RECIPES", person.shipped())
        .env("CROWBAR_TEST_SYSTEM", person.root.join("system"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid_file = person.home().join("step-pid");
    let start = std::time::Instant::now();
    while !pid_file.is_file() || std::fs::read_to_string(&pid_file).unwrap().trim().is_empty() {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(30),
            "the step never ran"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let step_pid = std::fs::read_to_string(&pid_file).unwrap().trim().to_string();
    let killed = Command::new("kill")
        .arg("-INT")
        .arg(child.id().to_string())
        .status()
        .unwrap();
    assert!(killed.success());
    let status = child.wait().unwrap();
    assert!(!status.success());
    let stat = PathBuf::from("/proc").join(&step_pid).join("stat");
    let stopped = (0..250).any(|_| {
        let running = std::fs::read_to_string(&stat)
            .is_ok_and(|text| !text.rsplit(')').next().unwrap_or("").trim_start().starts_with('Z'));
        if running {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        !running
    });
    assert!(stopped, "what the step started, {step_pid}, still runs");
    assert!(person.home().join(".local/share/claude/versions/2.0.0").is_file());

    std::fs::remove_file(&pid_file).unwrap();
    person.stand_in.publish_claude("2.1.0", Step::Ends, None);
    person.ok(&["vendor-apps", "install", "claude-code"]);
    assert_eq!(
        person.sorted_local(),
        [
            ".local/bin/claude",
            ".local/share/claude/versions/2.1.0",
            ".local/share/crowbaros/apps/claude-code/.crowbar-install.json",
        ]
    );
}

#[test]
fn a_step_that_ends_well_but_installs_nothing_leaves_the_release_installed_before() {
    let person = Person::new();
    person.ship_claude_recipe();
    person.stand_in.publish_claude("2.1.0", Step::Ends, None);
    person.ok(&["vendor-apps", "install", "claude-code"]);
    let record = std::fs::read_to_string(
        person
            .home()
            .join(".local/share/crowbaros/apps/claude-code/.crowbar-install.json"),
    )
    .unwrap();
    person.stand_in.publish_claude("2.2.0", Step::DoesNothing, None);
    let out = person.fails(&["vendor-apps", "install", "claude-code"]);
    assert!(out.contains("so claude-code is not installed"), "{out}");
    assert_eq!(person.claude_says(), "2.1.0 (Claude Code)");
    assert!(
        person
            .ok(&["vendor-apps", "list"])
            .contains("claude-code  installed (2.1.0 (Claude Code))")
    );
    assert_eq!(
        std::fs::read_to_string(
            person
                .home()
                .join(".local/share/crowbaros/apps/claude-code/.crowbar-install.json")
        )
        .unwrap(),
        record
    );
}

#[test]
fn a_record_whose_paths_reach_past_what_a_step_may_make_is_not_followed_on_remove() {
    let person = Person::new();
    person.ship_claude_recipe();
    person.stand_in.publish_claude("2.1.0", Step::Ends, None);
    person.ok(&["vendor-apps", "install", "claude-code"]);
    std::fs::create_dir_all(person.home().join(".cache/other-app")).unwrap();
    std::fs::write(person.home().join(".local/bin/other"), "mine").unwrap();
    let path = person
        .home()
        .join(".local/share/crowbaros/apps/claude-code/.crowbar-install.json");
    let mut record: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    record["creates"] = serde_json::json!([
        ".local/bin/claude",
        ".local//bin",
        ".local/./bin",
        ".cache/.",
        ".local/."
    ]);
    std::fs::write(&path, record.to_string()).unwrap();
    let out = person.ok(&["vendor-apps", "remove", "claude-code"]);
    assert_eq!(out.matches("is not followed here").count(), 4, "{out}");
    assert!(!person.claude().exists());
    assert_eq!(
        std::fs::read_to_string(person.home().join(".local/bin/other")).unwrap(),
        "mine"
    );
    assert!(person.home().join(".cache/other-app").is_dir());
}

#[test]
fn remove_refuses_a_step_s_folder_reached_through_a_link() {
    let person = Person::new();
    person.ship_claude_recipe();
    person.stand_in.publish_claude("2.1.0", Step::Ends, None);
    person.ok(&["vendor-apps", "install", "claude-code"]);
    let shared = person.root.join("shared-cache");
    std::fs::rename(person.home().join(".cache"), &shared).unwrap();
    std::os::unix::fs::symlink(&shared, person.home().join(".cache")).unwrap();
    let out = person.fails(&["vendor-apps", "remove", "claude-code"]);
    assert!(out.contains("is a symbolic link"), "{out}");
    assert!(shared.join("claude/staging").is_dir());
}

#[test]
fn a_path_the_step_no_longer_makes_goes_when_it_is_installed_again() {
    let person = Person::new();
    let with_extra = person.claude_recipe().replace(
        "\".cache/claude\"]",
        "\".cache/claude\", \".local/share/claude-extra\"]",
    );
    std::fs::write(person.shipped().join("claude-code.toml"), &with_extra).unwrap();
    person.stand_in.publish_claude("2.1.0", Step::Ends, None);
    std::fs::create_dir_all(person.home().join(".local/share")).unwrap();
    person.ok(&["vendor-apps", "install", "claude-code"]);
    std::fs::create_dir_all(person.home().join(".local/share/claude-extra")).unwrap();
    person.ship_claude_recipe();
    person.stand_in.publish_claude("2.2.0", Step::Ends, None);
    let out = person.ok(&["vendor-apps", "install", "claude-code"]);
    assert!(
        out.contains(
            "Removed ~/.local/share/claude-extra, which claude-code's install step made before and no longer does."
        ),
        "{out}"
    );
    assert!(!person.home().join(".local/share/claude-extra").exists());
}

#[test]
fn an_app_whose_step_makes_its_program_in_local_bin_is_told_when_local_bin_is_not_on_path() {
    let person = Person::new();
    person.ship_claude_recipe();
    person.stand_in.publish_claude("2.1.0", Step::Ends, None);
    let out = person.ok(&["vendor-apps", "install", "claude-code"]);
    assert!(out.contains("~/.local/bin is not on this shell's PATH"), "{out}");
}

/// Runs the command, stopping it as a kill would at `point`.
#[cfg(feature = "test-support")]
fn run_stopped_at(person: &Person, args: &[&str], point: &str) -> Output {
    let path = format!("{}:/usr/bin:/bin", person.root.join("commands").display());
    Command::new(env!("CARGO_BIN_EXE_crowbar"))
        .args(args)
        .env_clear()
        .env("HOME", person.home())
        .env("PATH", path)
        .env("CROWBAR_INSTALL_SHIPPED_RECIPES", person.shipped())
        .env("CROWBAR_TEST_SYSTEM", person.root.join("system"))
        .env("CROWBAR_INSTALL_TEST_STOP_AT", point)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

#[cfg(feature = "test-support")]
#[test]
fn an_update_stopped_after_its_link_moved_to_a_renamed_program_is_put_back_by_the_next_run() {
    let person = Person::new();
    let recipe = |file: &str| {
        person
            .recipe()
            .replace("codex = \"bin/codex\"", &format!("codex = {file:?}"))
    };
    person.write_recipe(&person.person_recipes(), &recipe("codex-one"));
    person.stand_in.publish_named("1.0.0", "codex-one");
    person.ok(&["vendor-apps", "install", "codex"]);
    person.write_recipe(&person.person_recipes(), &recipe("codex-two"));
    person.stand_in.publish_named("2.0.0", "codex-two");
    let out = run_stopped_at(&person, &["vendor-apps", "install", "codex"], "before-record");
    assert_eq!(out.status.code(), Some(137));
    let out = person.next_run_says();
    assert!(out.contains("codex's last install was stopped partway"), "{out}");
    let out = person.ok(&["vendor-apps", "list"]);
    assert!(out.contains("codex  installed (codex-cli 1.0.0)"), "{out}");
    assert_eq!(person.codex_says(), "codex-cli 1.0.0");
    assert_eq!(
        std::fs::read_link(person.home().join(".local/bin/codex")).unwrap(),
        person.app().join("codex-one")
    );
}

#[cfg(feature = "test-support")]
#[test]
fn a_first_install_stopped_before_its_record_leaves_nothing_and_installs_next_time() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    let out = run_stopped_at(&person, &["vendor-apps", "install", "codex"], "before-record");
    assert_eq!(out.status.code(), Some(137));
    assert!(person.ok(&["vendor-apps", "list"]).contains("codex  available"));
    assert_eq!(person.files_in_local(), Vec::<String>::new());
    person.ok(&["vendor-apps", "install", "codex"]);
    assert_eq!(person.codex_says(), "codex-cli 0.1.0");
}

#[cfg(feature = "test-support")]
#[test]
fn a_put_back_that_cannot_finish_is_said_and_the_next_run_finishes_it() {
    let person = Person::new();
    let recipe = |file: &str| {
        person
            .recipe()
            .replace("codex = \"bin/codex\"", &format!("codex = {file:?}"))
    };
    person.write_recipe(&person.person_recipes(), &recipe("codex-one"));
    person.stand_in.publish_named("1.0.0", "codex-one");
    person.ok(&["vendor-apps", "install", "codex"]);
    person.write_recipe(&person.person_recipes(), &recipe("codex-two"));
    person.stand_in.publish_named("2.0.0", "codex-two");
    assert_eq!(
        run_stopped_at(&person, &["vendor-apps", "install", "codex"], "before-record")
            .status
            .code(),
        Some(137)
    );
    let bin = person.home().join(".local/bin");
    let away = person.root.join("bin-away");
    std::fs::rename(&bin, &away).unwrap();
    std::os::unix::fs::symlink(&away, &bin).unwrap();
    let out = person.next_run_says();
    assert!(out.contains("could not all be put back"), "{out}");
    assert!(out.contains("is a symbolic link"), "{out}");
    assert!(!out.contains("is back in place"), "{out}");
    person.ok(&["vendor-apps", "list"]);
    let out = person.fails(&["vendor-apps", "install", "codex"]);
    assert!(out.contains(".journal-codex.json, is kept until it can be"), "{out}");
    assert!(!out.contains("Downloading"), "{out}");
    let out = person.fails(&["vendor-apps", "update", "codex"]);
    assert!(out.contains("codex is not installed"), "{out}");
    assert!(!out.contains("Downloading"), "{out}");
    let out = person.fails(&["vendor-apps", "remove", "codex"]);
    assert!(out.contains("codex is not removed now"), "{out}");
    std::fs::remove_file(&bin).unwrap();
    std::fs::rename(&away, &bin).unwrap();
    let out = person.next_run_says();
    assert!(out.contains("codex's last install was stopped partway"), "{out}");
    let out = person.ok(&["vendor-apps", "list"]);
    assert!(out.contains("codex  installed (codex-cli 1.0.0)"), "{out}");
    assert_eq!(person.codex_says(), "codex-cli 1.0.0");
    assert!(!person.app().with_file_name(".journal-codex.json").exists());
}

#[test]
fn a_command_of_the_person_s_own_where_a_dropped_link_was_stays_on_reinstall() {
    let person = Person::new();
    let with_extra = person.recipe().replace(
        "codex = \"bin/codex\"\n",
        "codex = \"bin/codex\"\ncodex-extra = \"bin/codex\"\n",
    );
    person.write_recipe(&person.person_recipes(), &with_extra);
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    let extra = person.home().join(".local/bin/codex-extra");
    std::fs::remove_file(&extra).unwrap();
    std::fs::write(&extra, "#!/bin/sh\necho mine\n").unwrap();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.2.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    assert_eq!(std::fs::read_to_string(&extra).unwrap(), "#!/bin/sh\necho mine\n");
    assert_eq!(person.codex_says(), "codex-cli 0.2.0");
}

#[test]
fn an_update_finds_the_app_removed_while_its_release_was_looked_up_and_leaves_it() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    person.stand_in.publish("0.2.0", None, None);
    person.stand_in.held.store(true, Ordering::SeqCst);
    let path = format!("{}:/usr/bin:/bin", person.root.join("commands").display());
    let update = Command::new(env!("CARGO_BIN_EXE_crowbar"))
        .args(["vendor-apps", "update"])
        .env_clear()
        .env("HOME", person.home())
        .env("PATH", path)
        .env("CROWBAR_INSTALL_SHIPPED_RECIPES", person.shipped())
        .env("CROWBAR_TEST_SYSTEM", person.root.join("system"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = std::time::Instant::now();
    while !person.stand_in.waiting.load(Ordering::SeqCst) {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(30),
            "the update never asked"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    person.ok(&["vendor-apps", "remove", "codex"]);
    person.stand_in.held.store(false, Ordering::SeqCst);
    let out = update.wait_with_output().unwrap();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("codex was removed while its update was looked up"),
        "{said}"
    );
    assert!(!said.contains("Downloading"), "{said}");
    assert!(person.ok(&["vendor-apps", "list"]).contains("codex  available"));
    assert_eq!(person.files_in_local(), Vec::<String>::new());
}

#[test]
fn remove_leaves_an_app_whose_journal_is_kept() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    let bin = person.home().join(".local/bin");
    let away = person.root.join("bin-away");
    std::fs::rename(&bin, &away).unwrap();
    std::os::unix::fs::symlink(&away, &bin).unwrap();
    let journal = person.app().with_file_name(".journal-codex.json");
    std::fs::write(
        &journal,
        "{\"id\":\"kept\",\"entries\":[{\"path\":\".local/bin/codex\",\"had\":true}]}",
    )
    .unwrap();
    let out = person.fails(&["vendor-apps", "remove", "codex"]);
    assert!(out.contains("codex is not removed now"), "{out}");
    assert!(out.contains(".journal-codex.json, is kept until it can be"), "{out}");
    assert!(journal.exists());
    assert!(person.app().join(".crowbar-install.json").exists());
}

#[test]
fn an_update_whose_old_release_cannot_be_cleared_is_not_brought_back_by_remove() {
    use std::os::unix::fs::PermissionsExt;
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    let ro = person.app().join("runtime");
    std::fs::create_dir_all(ro.join("cache")).unwrap();
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
    person.stand_in.publish("0.2.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    let _ = person.run(&["vendor-apps", "remove", "codex"]);
    let out = person.ok(&["vendor-apps", "list"]);
    let backup = person.app().with_file_name(".backup-codex").join("runtime");
    let _ = std::fs::set_permissions(&backup, std::fs::Permissions::from_mode(0o755));
    let _ = std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755));
    assert!(!out.contains("codex-cli 0.1.0"), "the release before came back: {out}");
}

#[test]
fn codex_s_package_is_unpacked_whole_at_its_root_and_codex_is_its_bin_codex() {
    use std::os::unix::fs::PermissionsExt;
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    let resolved = std::fs::canonicalize(person.link()).unwrap();
    assert_eq!(resolved, std::fs::canonicalize(person.app().join("bin/codex")).unwrap());
    for beside in ["codex-package.json", "codex-path/rg", "codex-resources/bwrap"] {
        assert!(person.app().join(beside).is_file(), "{beside}");
    }
    let voice = person.app().join("codex-resources/voice/libvoice.so");
    assert_eq!(std::fs::metadata(&voice).unwrap().permissions().mode() & 0o777, 0o555);
    assert_eq!(person.codex_says(), "codex-cli 0.1.0");
    person.stand_in.publish("0.2.0", None, None);
    person.ok(&["vendor-apps", "update"]);
    assert_eq!(person.codex_says(), "codex-cli 0.2.0");
    person.ok(&["vendor-apps", "remove", "codex"]);
    assert_eq!(person.files_in_local(), Vec::<String>::new());
}

#[test]
fn a_reinstall_whose_step_overwrites_the_program_and_then_fails_puts_back_the_one_before() {
    let person = Person::new();
    person.ship_claude_recipe();
    person.stand_in.publish_claude("2.1.0", Step::Ends, None);
    person.ok(&["vendor-apps", "install", "claude-code"]);
    std::fs::write(person.home().join(".cache/claude/kept"), "the cache before").unwrap();
    person.stand_in.publish_claude("2.2.0", Step::Fails, None);
    let out = person.fails(&["vendor-apps", "install", "claude-code"]);
    assert!(out.contains("install step failed (exit status: 3)"), "{out}");
    assert_eq!(person.claude_says(), "2.1.0 (Claude Code)");
    assert!(
        person
            .ok(&["vendor-apps", "list"])
            .contains("claude-code  installed (2.1.0 (Claude Code))")
    );
    assert!(!person.home().join(".local/share/claude/versions/2.2.0").exists());
    assert_eq!(
        std::fs::read_to_string(person.home().join(".cache/claude/kept")).unwrap(),
        "the cache before"
    );
    let left: Vec<_> = person
        .sorted_local()
        .into_iter()
        .filter(|p| p.contains("crowbar-install-backup") || p.contains(".journal-"))
        .collect();
    assert_eq!(left, Vec::<String>::new());
}

#[cfg(feature = "test-support")]
#[test]
fn a_run_stopped_after_its_step_replaced_the_program_is_put_back_by_the_next_run() {
    let person = Person::new();
    person.ship_claude_recipe();
    person.stand_in.publish_claude("2.1.0", Step::Ends, None);
    person.ok(&["vendor-apps", "install", "claude-code"]);
    person.stand_in.publish_claude("2.2.0", Step::Ends, None);
    let out = run_stopped_at(&person, &["vendor-apps", "install", "claude-code"], "before-record");
    assert_eq!(out.status.code(), Some(137));
    assert!(
        person
            .ok(&["vendor-apps", "list"])
            .contains("claude-code  installed (2.1.0 (Claude Code))")
    );
    assert_eq!(person.claude_says(), "2.1.0 (Claude Code)");
}

#[test]
fn a_step_left_running_by_a_killed_run_is_stopped_before_what_it_made_is_put_back() {
    let person = Person::new();
    person.ship_claude_recipe();
    person.stand_in.publish_claude("2.1.0", Step::WritesLate, None);
    let path = format!("{}:/usr/bin:/bin", person.root.join("commands").display());
    let mut child = Command::new(env!("CARGO_BIN_EXE_crowbar"))
        .args(["vendor-apps", "install", "claude-code"])
        .env_clear()
        .env("HOME", person.home())
        .env("PATH", path)
        .env("CROWBAR_INSTALL_SHIPPED_RECIPES", person.shipped())
        .env("CROWBAR_TEST_SYSTEM", person.root.join("system"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid_file = person.home().join("step-pid");
    let start = std::time::Instant::now();
    while !pid_file.is_file() || std::fs::read_to_string(&pid_file).unwrap().trim().is_empty() {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(30),
            "the step never ran"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    let out = person.ok(&["vendor-apps", "list"]);
    assert!(out.contains("claude-code  available"), "{out}");
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert!(
        !person.home().join(".local/share/claude/late").exists(),
        "the step wrote after the run that started it was put right"
    );
    assert!(!person.claude().exists());
}

#[test]
fn a_failed_reinstall_stops_what_its_step_left_running_before_it_puts_back_the_one_before() {
    let person = Person::new();
    person.ship_claude_recipe();
    person.stand_in.publish_claude("2.1.0", Step::Ends, None);
    person.ok(&["vendor-apps", "install", "claude-code"]);
    person.stand_in.publish_claude("2.2.0", Step::FailsLeavingWorkers, None);
    let out = person.fails(&["vendor-apps", "install", "claude-code"]);
    assert!(out.contains("install step failed (exit status: 3)"), "{out}");
    assert_eq!(person.claude_says(), "2.1.0 (Claude Code)");
    std::thread::sleep(std::time::Duration::from_millis(2500));
    for late in [".local/share/claude/late", ".cache/claude/late"] {
        assert!(
            !person.home().join(late).exists(),
            "~/{late} was written after the put-back"
        );
    }
    assert_eq!(person.claude_says(), "2.1.0 (Claude Code)");
}

#[test]
#[expect(
    unsafe_code,
    reason = "test ignores SIGHUP in the child through pre_exec and sends it with libc::kill"
)]
fn an_install_started_to_ignore_a_hang_up_keeps_ignoring_it() {
    use std::os::unix::process::CommandExt;
    let person = Person::new();
    person.ship_claude_recipe();
    person.stand_in.publish_claude("2.1.0", Step::WaitsForGo, None);
    let path = format!("{}:/usr/bin:/bin", person.root.join("commands").display());
    let mut command = Command::new(env!("CARGO_BIN_EXE_crowbar"));
    command
        .args(["vendor-apps", "install", "claude-code"])
        .env_clear()
        .env("HOME", person.home())
        .env("PATH", path)
        .env("CROWBAR_INSTALL_SHIPPED_RECIPES", person.shipped())
        .env("CROWBAR_TEST_SYSTEM", person.root.join("system"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // As `nohup` starts it.
    // SAFETY: signal(2) may be called between fork and exec.
    unsafe {
        command.pre_exec(|| {
            libc::signal(libc::SIGHUP, libc::SIG_IGN);
            Ok(())
        });
    }
    let mut child = command.spawn().unwrap();
    let pid_file = person.home().join("step-pid");
    let start = std::time::Instant::now();
    while !pid_file.is_file() || std::fs::read_to_string(&pid_file).unwrap().trim().is_empty() {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(30),
            "the step never ran"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // SAFETY: kill(2) on the child this test started.
    unsafe { libc::kill(child.id() as i32, libc::SIGHUP) };
    std::thread::sleep(std::time::Duration::from_millis(300));
    std::fs::write(person.home().join("go"), "").unwrap();
    assert!(child.wait().unwrap().success());
    assert!(
        person
            .ok(&["vendor-apps", "list"])
            .contains("claude-code  installed (2.1.0 (Claude Code))")
    );
}

#[test]
fn update_reports_existing_app_up_to_date_even_if_the_current_release_dropped_its_asset() {
    let person = Person::new();
    person.write_recipe(&person.shipped(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["vendor-apps", "install", "codex"]);
    let release = serde_json::json!({
        "tag_name": "rust-v0.1.0",
        "assets": [],
    });
    person.stand_in.routes.lock().unwrap().insert(
        "/repos/openai/codex/releases/latest".into(),
        release.to_string().into_bytes(),
    );
    let out = person.ok(&["vendor-apps", "update"]);
    assert!(out.contains("codex is up to date: codex-cli 0.1.0"), "{out}");
}

/// The manifests Google names each machine's release by.
const AGY_MANIFESTS: [&str; 4] = [
    "linux_amd64.json",
    "linux_arm64.json",
    "linux_amd64_musl.json",
    "linux_arm64_musl.json",
];

impl StandIn {
    fn manifests(&self) -> String {
        format!("{}/manifests", self.api())
    }

    /// Publishes, as the latest, an Antigravity CLI that reports this
    /// version, with a release manifest for every machine. With `said`, each
    /// manifest gives that SHA-512 in place of the file's own; with `url`,
    /// that address in place of the file's.
    fn publish_agy(&self, version: &str, said: Option<&str>, url: Option<&str>) -> Vec<u8> {
        let tarball = tarball("antigravity", format!("#!/bin/sh\necho {version}\n").as_bytes());
        let sha512 = hex(&Sha512::digest(&tarball));
        let file = format!("/storage/cli/{version}-4542227695927296/cli_linux.tar.gz");
        let manifest = serde_json::json!({
            "version": version,
            "url": url.map_or_else(|| format!("{}{file}", self.api()), String::from),
            "sha512": said.unwrap_or(&sha512),
        });
        let mut routes = self.routes.lock().unwrap();
        for name in AGY_MANIFESTS {
            routes.insert(format!("/manifests/{name}"), serde_json::to_vec(&manifest).unwrap());
        }
        routes.insert(file, tarball.clone());
        tarball
    }
}

impl Person {
    /// The shipped Antigravity CLI recipe, pointed at the stand-in.
    fn ship_agy_recipe(&self) {
        let recipe = ANTIGRAVITY_CLI.replace(
            "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests",
            &self.stand_in.manifests(),
        );
        std::fs::write(self.shipped().join("antigravity-cli.toml"), recipe).unwrap();
    }

    fn agy(&self) -> PathBuf {
        self.home().join(".local/bin/agy")
    }
}

#[test]
fn the_antigravity_cli_is_found_by_its_release_manifest_checked_by_its_sha512_and_linked() {
    let person = Person::new();
    person.ship_agy_recipe();
    let tarball = person.stand_in.publish_agy("1.5.25", None, None);
    let sha256 = hex(&Sha256::digest(&tarball));
    let sha512 = hex(&Sha512::digest(&tarball));
    let out = person.ok(&["vendor-apps", "install", "antigravity-cli"]);
    assert!(
        out.contains(&format!("  Origin:  {}/linux_", person.stand_in.manifests()))
            && out.contains(".json, release 1.5.25\n"),
        "{out}"
    );
    assert!(out.contains("  File:    cli_linux.tar.gz"), "{out}");
    assert!(
        out.contains(&format!(
            "  SHA-512: {sha512} (the SHA-512 the manifest gives the file)"
        )),
        "{out}"
    );
    assert!(out.contains("The download matches its SHA-512."), "{out}");
    assert!(out.contains("Linked ~/.local/bin/agy."), "{out}");
    let says = Command::new(person.agy()).arg("--version").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&says.stdout).trim(), "1.5.25");

    let record: serde_json::Value = serde_json::from_slice(
        &std::fs::read(
            person
                .home()
                .join(".local/share/crowbaros/apps/antigravity-cli/.crowbar-install.json"),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(record["sha256"], sha256);
    assert_eq!(record["sha512"], sha512);
    assert_eq!(record["asset"], "cli_linux.tar.gz");

    assert!(
        person
            .ok(&["vendor-apps", "list"])
            .contains("antigravity-cli  installed (1.5.25)")
    );
    let out = person.ok(&["vendor-apps", "update"]);
    assert!(out.contains("antigravity-cli updates itself"), "{out}");
    person.ok(&["vendor-apps", "remove", "antigravity-cli"]);
    assert_eq!(person.files_in_local(), Vec::<String>::new());
}

#[test]
fn a_download_that_does_not_match_its_manifest_s_sha512_is_refused_and_nothing_of_it_is_left() {
    let person = Person::new();
    person.ship_agy_recipe();
    person.stand_in.publish_agy("1.5.25", Some(&"ab".repeat(64)), None);
    let out = person.fails(&["vendor-apps", "install", "antigravity-cli"]);
    assert!(out.contains("does not match its SHA-512, so it is refused"), "{out}");
    assert!(out.contains(&format!("Expected: {}", "ab".repeat(64))), "{out}");
    assert_eq!(person.files_in_local(), Vec::<String>::new());
    assert!(std::fs::symlink_metadata(person.agy()).is_err());
}

#[test]
fn a_manifest_that_names_a_file_not_over_https_is_refused_before_anything_is_downloaded() {
    let person = Person::new();
    person.ship_agy_recipe();
    person
        .stand_in
        .publish_agy("1.5.25", None, Some("http://storage.example.org/cli_linux.tar.gz"));
    let out = person.fails(&["vendor-apps", "install", "antigravity-cli"]);
    assert!(out.contains("is not an https address"), "{out}");
    assert!(!out.contains("Downloading"), "{out}");
    assert_eq!(person.files_in_local(), Vec::<String>::new());
}
