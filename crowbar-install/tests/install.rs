//! `crowbar-install` as a person runs it, against a stand-in for Codex's
//! release on GitHub served on the loopback address. Nothing is downloaded
//! from a vendor. Each test has a home of its own, and the command gets a
//! clean environment: no XDG variable reaches it.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use flate2::Compression;
use flate2::write::GzEncoder;
use sha2::{Digest, Sha256};

const CODEX: &str = include_str!("../recipes/codex.toml");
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
        let tag = format!("rust-v{version}");
        let script = format!("#!/bin/sh\necho 'codex-cli {version}'\n");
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
        routes.insert(
            "/repos/openai/codex/releases/latest".into(),
            serde_json::to_vec(&release).unwrap(),
        );
    }
}

impl StandIn {
    /// Publishes a release of a Codex that reports this version, whose
    /// tarball holds its program under `name`.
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

    /// The shipped Codex recipe, pointed at the stand-in.
    fn recipe(&self) -> String {
        CODEX.replace(
            "github = \"openai/codex\"",
            &format!("github = \"openai/codex\"\napi = \"{}\"", self.stand_in.api()),
        )
    }

    fn write_recipe(&self, folder: &Path, text: &str) {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("codex.toml"), text).unwrap();
    }

    fn person_recipes(&self) -> PathBuf {
        self.home().join(".config/crowbaros/recipes")
    }

    fn run(&self, args: &[&str]) -> Output {
        let path = format!("{}:/usr/bin:/bin", self.root.join("commands").display());
        Command::new(env!("CARGO_BIN_EXE_crowbar-install"))
            .args(args)
            .env_clear()
            .env("HOME", self.home())
            .env("PATH", path)
            .env("CROWBAR_INSTALL_SHIPPED_RECIPES", self.shipped())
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
fn installing_shows_the_origin_and_the_hash_checks_it_and_links_codex() {
    let person = Person::new();
    person.write_recipe(&person.shipped(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    let out = person.ok(&["codex"]);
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
        out.contains(&format!("SHA-256: {sha} (GitHub's digest of the file)")),
        "{out}"
    );
    assert!(out.contains("The download matches its SHA-256."), "{out}");
    assert!(out.contains("No signature was checked"), "{out}");
    assert!(out.contains("Linked ~/.local/bin/codex."), "{out}");
    // The origin and the hash are shown before the download starts.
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
    // The shipped recipe points at GitHub itself; were it read, the test
    // would reach for the network and fail.
    person.write_recipe(&person.shipped(), CODEX);
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    let out = person.ok(&["codex"]);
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
    let out = person.fails(&["codex"]);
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
    let out = person.ok(&["codex"]);
    assert!(
        out.contains("(the release's file of checksums, codex_SHA256SUMS)"),
        "{out}"
    );
    assert_eq!(person.codex_says(), "codex-cli 0.1.0");

    person.ok(&["--remove", "codex"]);
    person.stand_in.publish("0.1.0", None, Some(Some(&"cd".repeat(32))));
    let out = person.fails(&["codex"]);
    assert!(out.contains("does not match its SHA-256"), "{out}");
    assert_eq!(person.files_in_local(), Vec::<String>::new());
}

#[test]
fn list_shows_the_version_the_app_reports_and_update_installs_a_newer_release() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    assert!(person.ok(&["--list"]).contains("No vendor apps are installed."));
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["codex"]);
    assert!(person.ok(&["--list"]).contains("codex  codex-cli 0.1.0"));

    let out = person.ok(&["--update"]);
    assert!(out.contains("codex is up to date: codex-cli 0.1.0"), "{out}");
    assert!(!out.contains("Downloading"), "{out}");

    person.stand_in.publish("0.2.0", None, None);
    let out = person.ok(&["--update"]);
    assert!(
        out.contains("codex reports codex-cli 0.1.0; the latest release is rust-v0.2.0."),
        "{out}"
    );
    assert!(out.contains("No signature was checked"), "{out}");
    assert_eq!(person.codex_says(), "codex-cli 0.2.0");
    assert!(person.ok(&["--list"]).contains("codex  codex-cli 0.2.0"));
    // The old release went with its staging folder.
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
    person.ok(&["codex"]);
    // The same file, under a tag with no version number in it.
    {
        let mut routes = person.stand_in.routes.lock().unwrap();
        let latest = "/repos/openai/codex/releases/latest".to_string();
        let text = String::from_utf8(routes[&latest].clone()).unwrap();
        routes.insert(latest, text.replace("\"rust-v0.1.0\"", "\"nightly\"").into_bytes());
    }
    let out = person.ok(&["--update"]);
    assert!(
        out.contains("codex is up to date: the release nightly is the one installed."),
        "{out}"
    );
    assert!(!out.contains("Downloading"), "{out}");
}

#[test]
fn update_leaves_an_app_that_updates_itself() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["codex"]);
    let recipe = person
        .recipe()
        .replace("updates_itself = false", "updates_itself = true");
    person.write_recipe(&person.person_recipes(), &recipe);
    person.stand_in.publish("0.2.0", None, None);
    let out = person.ok(&["--update"]);
    assert!(out.contains("codex updates itself, so it is left to."), "{out}");
    assert_eq!(person.codex_says(), "codex-cli 0.1.0");
}

#[test]
fn remove_deletes_the_files_and_the_link_and_keeps_the_app_s_own_data() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["codex"]);
    let data = person.home().join(".codex");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("auth.json"), "{\"signed-in\":true}").unwrap();
    let out = person.ok(&["--remove", "codex"]);
    assert!(out.contains("Removed the link ~/.local/bin/codex."), "{out}");
    assert!(out.contains("Removed ~/.local/share/crowbaros/apps/codex."), "{out}");
    assert_eq!(person.files_in_local(), Vec::<String>::new());
    assert!(std::fs::symlink_metadata(person.link()).is_err());
    assert_eq!(
        std::fs::read_to_string(data.join("auth.json")).unwrap(),
        "{\"signed-in\":true}"
    );
    assert!(person.fails(&["--remove", "codex"]).contains("codex is not installed"));
    assert!(person.ok(&["--list"]).contains("No vendor apps are installed."));
}

#[test]
fn a_program_of_the_person_s_own_in_the_link_s_place_is_left_and_nothing_installed() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    std::fs::create_dir_all(person.link().parent().unwrap()).unwrap();
    std::fs::write(person.link(), "#!/bin/sh\necho mine\n").unwrap();
    let out = person.fails(&["codex"]);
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

    let out = person.fails(&["ripgrep"]);
    assert!(
        out.contains("there is no recipe for ripgrep in ~/.config/crowbaros/recipes or"),
        "{out}"
    );
    assert!(
        out.contains("Void's repositories carry ripgrep: install it with `sudo xbps-install ripgrep`."),
        "{out}"
    );
    let out = person.fails(&["nothing-like-it"]);
    assert!(
        out.contains("Void's repositories do not carry nothing-like-it either."),
        "{out}"
    );

    // Void's build root has a real xbps-query after the stand-in on PATH, so
    // the stand-in fails, as xbps-query does with no repository index.
    std::fs::write(&query, "#!/bin/sh\necho 'no repository index' >&2\nexit 1\n").unwrap();
    let out = person.fails(&["ripgrep"]);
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
    let out = person.fails(&["codex"]);
    assert!(out.contains("is refused") && out.contains("`mirror`"), "{out}");
    person.write_recipe(
        &person.person_recipes(),
        &person.recipe().replace("updates_itself = false\n", ""),
    );
    let out = person.fails(&["codex"]);
    assert!(out.contains("is refused") && out.contains("`updates_itself`"), "{out}");
    assert_eq!(person.files_in_local(), Vec::<String>::new());
}

#[test]
fn a_format_not_supported_yet_is_refused_before_anything_is_fetched() {
    let person = Person::new();
    person.write_recipe(
        &person.person_recipes(),
        &person.recipe().replace("format = \"tarball\"", "format = \"appimage\""),
    );
    let out = person.fails(&["codex"]);
    assert!(out.contains("the format `appimage` is not supported yet"), "{out}");
    assert!(!out.contains("Origin:"), "{out}");
}

#[test]
fn an_origin_that_is_not_https_is_refused() {
    let person = Person::new();
    person.write_recipe(
        &person.person_recipes(),
        &CODEX.replace(
            "github = \"openai/codex\"",
            "github = \"openai/codex\"\napi = \"http://example.org\"",
        ),
    );
    let out = person.fails(&["codex"]);
    assert!(
        out.contains("http://example.org/repos/openai/codex/releases/latest is not an https address"),
        "{out}"
    );
}

#[test]
fn a_link_that_cannot_be_written_leaves_the_installed_release_whole() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    // A folder where the link's temporary name goes, so the link cannot be made.
    let blocker = person.home().join(".local/bin/.codex.crowbar-install");
    std::fs::create_dir_all(blocker.join("in-the-way")).unwrap();
    person.stand_in.publish("0.1.0", None, None);
    let out = person.fails(&["codex"]);
    assert!(out.contains("cannot link"), "{out}");
    assert!(person.ok(&["--list"]).contains("No vendor apps are installed."));
    assert!(!person.app().exists());

    std::fs::remove_dir_all(&blocker).unwrap();
    person.ok(&["codex"]);
    std::fs::create_dir_all(blocker.join("in-the-way")).unwrap();
    person.stand_in.publish("0.2.0", None, None);
    let out = person.fails(&["codex"]);
    assert!(out.contains("cannot link"), "{out}");
    // The release installed before is still the one listed, and still runs.
    assert!(person.ok(&["--list"]).contains("codex  codex-cli 0.1.0"));
    assert_eq!(person.codex_says(), "codex-cli 0.1.0");
}

#[test]
fn an_update_stopped_partway_is_put_right_by_the_next_run() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["codex"]);
    // As an update leaves it when stopped between its two renames: the
    // installed folder moved aside, and the new one in place with no record.
    let backup = person.app().with_file_name(".backup-codex");
    std::fs::rename(person.app(), &backup).unwrap();
    std::fs::create_dir_all(person.app().join("bin")).unwrap();
    std::fs::write(person.app().join(program()), "#!/bin/sh\necho half\n").unwrap();
    let out = person.ok(&["--list"]);
    assert!(out.contains("codex's last install was stopped partway"), "{out}");
    assert!(out.contains("codex  codex-cli 0.1.0"), "{out}");
    assert_eq!(person.codex_says(), "codex-cli 0.1.0");
    assert!(!backup.exists());
}

#[test]
fn remove_refuses_a_bin_that_is_a_link_to_storage_elsewhere() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["codex"]);
    // ~/.local/bin moved to shared storage after the install, a link in its place.
    let bin = person.home().join(".local/bin");
    let shared = person.root.join("shared-bin");
    std::fs::rename(&bin, &shared).unwrap();
    std::os::unix::fs::symlink(&shared, &bin).unwrap();
    let out = person.fails(&["--remove", "codex"]);
    assert!(out.contains("is a symbolic link"), "{out}");
    assert!(std::fs::symlink_metadata(shared.join("codex")).is_ok());
    assert!(person.app().exists());
}

/// Runs the command, stopping it as a kill would at `point`.
fn run_stopped_at(person: &Person, args: &[&str], point: &str) -> Output {
    let path = format!("{}:/usr/bin:/bin", person.root.join("commands").display());
    Command::new(env!("CARGO_BIN_EXE_crowbar-install"))
        .args(args)
        .env_clear()
        .env("HOME", person.home())
        .env("PATH", path)
        .env("CROWBAR_INSTALL_SHIPPED_RECIPES", person.shipped())
        .env("CROWBAR_INSTALL_TEST_STOP_AT", point)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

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
    person.ok(&["codex"]);
    // The next release renames its program; the run is stopped before its record.
    person.write_recipe(&person.person_recipes(), &recipe("codex-two"));
    person.stand_in.publish_named("2.0.0", "codex-two");
    let out = run_stopped_at(&person, &["codex"], "before-record");
    assert_eq!(out.status.code(), Some(137));
    let out = person.ok(&["--list"]);
    assert!(out.contains("codex's last install was stopped partway"), "{out}");
    assert!(out.contains("codex  codex-cli 1.0.0"), "{out}");
    assert_eq!(person.codex_says(), "codex-cli 1.0.0");
    assert_eq!(
        std::fs::read_link(person.home().join(".local/bin/codex")).unwrap(),
        person.app().join("codex-one")
    );
}

#[test]
fn a_first_install_stopped_before_its_record_leaves_nothing_and_installs_next_time() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    let out = run_stopped_at(&person, &["codex"], "before-record");
    assert_eq!(out.status.code(), Some(137));
    assert!(person.ok(&["--list"]).contains("No vendor apps are installed."));
    assert_eq!(person.files_in_local(), Vec::<String>::new());
    person.ok(&["codex"]);
    assert_eq!(person.codex_says(), "codex-cli 0.1.0");
}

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
    person.ok(&["codex"]);
    person.write_recipe(&person.person_recipes(), &recipe("codex-two"));
    person.stand_in.publish_named("2.0.0", "codex-two");
    assert_eq!(
        run_stopped_at(&person, &["codex"], "before-record").status.code(),
        Some(137)
    );
    // ~/.local/bin out of reach for now: moved, with a link in its place.
    let bin = person.home().join(".local/bin");
    let away = person.root.join("bin-away");
    std::fs::rename(&bin, &away).unwrap();
    std::os::unix::fs::symlink(&away, &bin).unwrap();
    let out = person.ok(&["--list"]);
    assert!(out.contains("could not all be put back"), "{out}");
    assert!(out.contains("is a symbolic link"), "{out}");
    assert!(!out.contains("is back in place"), "{out}");
    // Installing again meanwhile is refused, and keeps the journal.
    let out = person.fails(&["codex"]);
    assert!(out.contains(".journal-codex.json, is kept until it can be"), "{out}");
    assert!(!out.contains("Downloading"), "{out}");
    let out = person.fails(&["--update", "codex"]);
    assert!(out.contains("codex is not installed"), "{out}");
    assert!(!out.contains("Downloading"), "{out}");
    let out = person.fails(&["--remove", "codex"]);
    assert!(out.contains("codex is not removed now"), "{out}");
    // Back within reach, the next run finishes.
    std::fs::remove_file(&bin).unwrap();
    std::fs::rename(&away, &bin).unwrap();
    let out = person.ok(&["--list"]);
    assert!(out.contains("codex's last install was stopped partway"), "{out}");
    assert!(out.contains("codex  codex-cli 1.0.0"), "{out}");
    assert_eq!(person.codex_says(), "codex-cli 1.0.0");
    assert!(!person.app().with_file_name(".journal-codex.json").exists());
}

#[test]
fn a_command_of_the_person_s_own_where_a_dropped_link_was_stays_on_reinstall() {
    let person = Person::new();
    let with_extra = format!("{}codex-extra = \"bin/codex\"\n", person.recipe());
    person.write_recipe(&person.person_recipes(), &with_extra);
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["codex"]);
    // The person puts a command of their own where codex-extra was.
    let extra = person.home().join(".local/bin/codex-extra");
    std::fs::remove_file(&extra).unwrap();
    std::fs::write(&extra, "#!/bin/sh\necho mine\n").unwrap();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.2.0", None, None);
    person.ok(&["codex"]);
    assert_eq!(std::fs::read_to_string(&extra).unwrap(), "#!/bin/sh\necho mine\n");
    assert_eq!(person.codex_says(), "codex-cli 0.2.0");
}

#[test]
fn an_update_finds_the_app_removed_while_its_release_was_looked_up_and_leaves_it() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["codex"]);
    person.stand_in.publish("0.2.0", None, None);
    person.stand_in.held.store(true, Ordering::SeqCst);
    let path = format!("{}:/usr/bin:/bin", person.root.join("commands").display());
    let update = Command::new(env!("CARGO_BIN_EXE_crowbar-install"))
        .arg("--update")
        .env_clear()
        .env("HOME", person.home())
        .env("PATH", path)
        .env("CROWBAR_INSTALL_SHIPPED_RECIPES", person.shipped())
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
    // Removed from another terminal while the update waits on its release.
    person.ok(&["--remove", "codex"]);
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
    assert!(person.ok(&["--list"]).contains("No vendor apps are installed."));
    assert_eq!(person.files_in_local(), Vec::<String>::new());
}

#[test]
fn remove_leaves_an_app_whose_journal_is_kept() {
    let person = Person::new();
    person.write_recipe(&person.person_recipes(), &person.recipe());
    person.stand_in.publish("0.1.0", None, None);
    person.ok(&["codex"]);
    // A journal that cannot be finished yet: what it names is out of reach.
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
    let out = person.fails(&["--remove", "codex"]);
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
    person.ok(&["codex"]);
    // The first release made a read-only folder of its own as it ran.
    let ro = person.app().join("runtime");
    std::fs::create_dir_all(ro.join("cache")).unwrap();
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
    person.stand_in.publish("0.2.0", None, None);
    person.ok(&["codex"]);
    let _ = person.run(&["--remove", "codex"]);
    let out = person.ok(&["--list"]);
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
    person.ok(&["codex"]);
    // The link leads into the package, where the program finds what it needs.
    let resolved = std::fs::canonicalize(person.link()).unwrap();
    assert_eq!(resolved, std::fs::canonicalize(person.app().join("bin/codex")).unwrap());
    for beside in ["codex-package.json", "codex-path/rg", "codex-resources/bwrap"] {
        assert!(person.app().join(beside).is_file(), "{beside}");
    }
    let voice = person.app().join("codex-resources/voice/libvoice.so");
    assert_eq!(std::fs::metadata(&voice).unwrap().permissions().mode() & 0o777, 0o555);
    assert_eq!(person.codex_says(), "codex-cli 0.1.0");
    // Read-only files in it do not stand in the way of an update or removal.
    person.stand_in.publish("0.2.0", None, None);
    person.ok(&["--update"]);
    assert_eq!(person.codex_says(), "codex-cli 0.2.0");
    person.ok(&["--remove", "codex"]);
    assert_eq!(person.files_in_local(), Vec::<String>::new());
}
