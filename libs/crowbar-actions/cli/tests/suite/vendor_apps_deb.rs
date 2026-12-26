//! Google Chrome's shipped recipe, installed, listed, updated, and removed
//! from a stand-in for Google's apt repository on the loopback address,
//! which serves its index and a small Debian package these tests build.
//! Nothing is downloaded from Google.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};

const GOOGLE_CHROME: &str = include_str!("../../../recipes/google-chrome.toml");
const REPOSITORY: &str = "https://dl.google.com/linux/chrome/deb";
pub(super) const REDIRECT: &[u8] = b"redirect: ";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// This machine's Debian architecture, as the recipe names it.
pub(super) fn architecture() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "arm64",
        _ => "amd64",
    }
}

pub(super) fn png(edge: u32) -> Vec<u8> {
    let mut bytes = PNG.to_vec();
    bytes.extend_from_slice(b"\0\0\0\rIHDR");
    bytes.extend_from_slice(&edge.to_be_bytes());
    bytes.extend_from_slice(&edge.to_be_bytes());
    bytes
}

/// Chrome's launcher entry, as its package carries it.
const ENTRY: &str = "[Desktop Entry]
Version=1.0
Name=Google Chrome
Exec=/usr/bin/google-chrome-stable %U
StartupNotify=true
Terminal=false
Icon=google-chrome
Type=Application
Categories=Network;WebBrowser;
MimeType=text/html;x-scheme-handler/http;x-scheme-handler/https;
Actions=new-window;new-private-window;

[Desktop Action new-window]
Name=New Window
Exec=/usr/bin/google-chrome-stable

[Desktop Action new-private-window]
Name=New Incognito Window
Exec=/usr/bin/google-chrome-stable --incognito
";

/// A tar of `(path, mode, contents)`; a mode of 0 makes a symbolic link to
/// the contents. Emits leading `./` and parent directory entries, as
/// `dpkg-deb` does.
pub(super) fn tar(files: &[(&str, u32, &[u8])]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    let mut dirs = std::collections::BTreeSet::new();
    let mut root = tar::Header::new_gnu();
    root.set_size(0);
    root.set_mode(0o755);
    root.set_entry_type(tar::EntryType::Directory);
    builder.append_data(&mut root, "./", &[][..]).unwrap();
    for (path, mode, contents) in files {
        let mut prefix = PathBuf::new();
        if let Some(parent) = Path::new(path).parent() {
            for comp in parent.components() {
                prefix.push(comp);
                if prefix != Path::new(".") && dirs.insert(prefix.clone()) {
                    let mut dir = tar::Header::new_gnu();
                    dir.set_size(0);
                    dir.set_mode(0o755);
                    dir.set_entry_type(tar::EntryType::Directory);
                    builder.append_data(&mut dir, &prefix, &[][..]).unwrap();
                }
            }
        }
        let mut header = tar::Header::new_gnu();
        if *mode == 0 {
            header.set_size(0);
            header.set_mode(0o777);
            header.set_entry_type(tar::EntryType::Symlink);
            builder
                .append_link(&mut header, path, std::str::from_utf8(contents).unwrap())
                .unwrap();
        } else {
            header.set_size(contents.len() as u64);
            header.set_mode(*mode);
            header.set_entry_type(tar::EntryType::Regular);
            builder.append_data(&mut header, path, *contents).unwrap();
        }
    }
    builder.into_inner().unwrap()
}

fn xz(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = liblzma::write::XzEncoder::new(Vec::new(), 1);
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

/// An ar archive of these members, as dpkg writes one.
pub(super) fn ar(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = b"!<arch>\n".to_vec();
    for (name, body) in members {
        out.extend(format!("{name:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n", 0, 0, 0, 100644, body.len()).bytes());
        out.extend_from_slice(body);
        if body.len() % 2 == 1 {
            out.push(b'\n');
        }
    }
    out
}

/// A stand-in for Chrome's package, laid out as the real one is: the
/// program and its icons under opt/, a link to it in usr/bin, its two
/// launcher entries, a daily job in etc/, and scripts that would leave a
/// mark if they ran.
fn package(version: &str, mark: &Path) -> Vec<u8> {
    let program = format!("#!/bin/sh\necho 'Google Chrome {version} '\n");
    let script = format!("#!/bin/sh\ntouch {}\n", mark.display());
    let hidden = format!("{ENTRY}NoDisplay=true\n");
    let (logo_16, logo_48, logo_256) = (png(16), png(48), png(256));
    let data = tar(&[
        ("./opt/google/chrome/google-chrome", 0o755, program.as_bytes()),
        ("./opt/google/chrome/chrome-sandbox", 0o4755, b"\x7fELF"),
        ("./opt/google/chrome/product_logo_16.png", 0o644, &logo_16),
        ("./opt/google/chrome/product_logo_48.png", 0o644, &logo_48),
        ("./opt/google/chrome/product_logo_256.png", 0o644, &logo_256),
        ("./usr/bin/google-chrome-stable", 0, b"/opt/google/chrome/google-chrome"),
        (
            "./usr/share/applications/google-chrome.desktop",
            0o644,
            ENTRY.as_bytes(),
        ),
        (
            "./usr/share/applications/com.google.Chrome.desktop",
            0o644,
            hidden.as_bytes(),
        ),
        (
            "./etc/cron.daily/google-chrome",
            0,
            b"/opt/google/chrome/cron/google-chrome",
        ),
    ]);
    let control = tar(&[
        ("./control", 0o644, b"Package: google-chrome-stable\n"),
        ("./postinst", 0o755, script.as_bytes()),
        ("./preinst", 0o755, script.as_bytes()),
    ]);
    ar(&[
        ("debian-binary", b"2.0\n"),
        ("control.tar.xz", &xz(&control)),
        ("data.tar.xz", &xz(&data)),
    ])
}

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A stand-in for Google's apt repository, on 127.0.0.1.
pub(super) struct StandIn {
    pub(super) port: u16,
    pub(super) routes: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}

impl StandIn {
    fn new() -> StandIn {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let routes: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
        let served = routes.clone();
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
                let body = served.lock().unwrap().get(&path).cloned();
                if let Some(to) = body.as_deref().and_then(|body| body.strip_prefix(REDIRECT)) {
                    let _ =
                        stream.write_all(b"HTTP/1.1 302 Found\r\nContent-Length: 0\r\nConnection: close\r\nLocation: ");
                    let _ = stream.write_all(&[to, b"\r\n\r\n"].concat());
                    continue;
                }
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
        StandIn { port, routes }
    }

    fn repository(&self) -> String {
        format!("http://127.0.0.1:{}/linux/chrome/deb", self.port)
    }

    /// Publishes this package as the repository's only stable Chrome, with
    /// the beta beside it. With `said`, the index gives that SHA-256 in
    /// place of the package's own.
    fn publish(&self, version: &str, package: Vec<u8>, said: Option<&str>) {
        self.publish_deb_version(&format!("{version}-1"), package, said);
    }

    fn publish_deb_version(&self, deb_version: &str, package: Vec<u8>, said: Option<&str>) {
        let arch = architecture();
        let file = format!("pool/main/g/google-chrome-stable/google-chrome-stable_{deb_version}_{arch}.deb");
        let sha = hex(&Sha256::digest(&package));
        let index = format!(
            "Package: google-chrome-beta\nVersion: 999.0.0.0-1\nArchitecture: {arch}\n\
             Filename: pool/main/g/google-chrome-beta/beta.deb\nSHA256: {}\n\n\
             Package: google-chrome-stable\nVersion: {deb_version}\nArchitecture: {arch}\n\
             Depends: ca-certificates,\n libasound2 (>= 1.0.17)\n\
             Filename: {file}\nSize: {}\nSHA256: {}\n",
            "0".repeat(64),
            package.len(),
            said.unwrap_or(&sha),
        );
        let mut routes = self.routes.lock().unwrap();
        routes.insert(
            format!("/linux/chrome/deb/dists/stable/main/binary-{arch}/Packages"),
            index.into_bytes(),
        );
        routes.insert(format!("/linux/chrome/deb/{file}"), package);
    }
}

/// A person whose home is under a folder of the test's own, with the
/// shipped Chrome recipe, pointed at the stand-in.
pub(super) struct Person {
    pub(super) root: PathBuf,
    pub(super) home: PathBuf,
    pub(super) stand_in: StandIn,
}

impl Person {
    pub(super) fn new() -> Person {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("crowbar-install-deb-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(root.join("shipped")).unwrap();
        let stand_in = StandIn::new();
        assert!(GOOGLE_CHROME.contains(REPOSITORY));
        let recipe = GOOGLE_CHROME.replace(REPOSITORY, &stand_in.repository());
        std::fs::write(root.join("shipped/google-chrome.toml"), recipe).unwrap();
        Person { root, home, stand_in }
    }

    /// Where the package's scripts would leave their mark if they ran.
    fn mark(&self) -> PathBuf {
        self.root.join("a-script-ran")
    }

    fn publish(&self, version: &str) -> Vec<u8> {
        let package = package(version, &self.mark());
        self.stand_in.publish(version, package.clone(), None);
        package
    }

    pub(super) fn run(&self, args: &[&str]) -> Output {
        self.run_with(args, &[])
    }

    pub(super) fn run_with(&self, args: &[&str], env: &[(&str, &Path)]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_crowbar"))
            .args(args)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .env("CROWBAR_INSTALL_SHIPPED_RECIPES", self.root.join("shipped"))
            .env("CROWBAR_TEST_XBPS_INSTALL", "/bin/true")
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    pub(super) fn said(out: &Output) -> String {
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    }

    pub(super) fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        let text = Person::said(&out);
        assert!(out.status.success(), "{args:?} failed:\n{text}");
        text
    }

    pub(super) fn fails(&self, args: &[&str]) -> String {
        let out = self.run(args);
        let text = Person::said(&out);
        assert!(!out.status.success(), "{args:?} should have failed:\n{text}");
        text
    }

    pub(super) fn at(&self, relative: &str) -> PathBuf {
        self.home.join(relative)
    }

    /// Every file and link under `~/.local`, but the apps' lock, relative
    /// to the home.
    pub(super) fn files_in_local(&self) -> Vec<String> {
        fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
            let Ok(entries) = std::fs::read_dir(dir) else { return };
            for entry in entries.flatten() {
                if entry.file_type().unwrap().is_dir() {
                    walk(&entry.path(), found);
                } else {
                    found.push(entry.path());
                }
            }
        }
        let mut found = Vec::new();
        walk(&self.at(".local"), &mut found);
        let mut files: Vec<String> = found
            .iter()
            .map(|p| p.strip_prefix(&self.home).unwrap().display().to_string())
            .filter(|p| p != ".local/share/crowbaros/apps/.lock")
            .collect();
        files.sort();
        files
    }
}

impl Drop for Person {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

const APP: &str = ".local/share/crowbaros/apps/google-chrome";
const PROGRAM: &str = ".local/share/crowbaros/apps/google-chrome/opt/google/chrome/google-chrome";
const START: &str = ".local/share/crowbaros/apps/google-chrome/crowbar-start";
const LAUNCHER_ENTRY: &str = ".local/share/applications/google-chrome.desktop";

#[test]
fn chrome_s_package_is_checked_against_the_index_unpacked_without_its_scripts_and_put_in_the_launcher() {
    let person = Person::new();
    let package = person.publish("158.0.8127.88");
    let out = person.ok(&["vendor-apps", "install", "google-chrome"]);
    let sha = hex(&Sha256::digest(&package));
    assert!(out.contains("Using CrowbarOS's recipe"), "{out}");
    assert!(
        out.contains(&format!(
            "Origin:  {}, stable/main, package google-chrome-stable, release 158.0.8127.88-1",
            person.stand_in.repository()
        )),
        "{out}"
    );
    assert!(
        out.contains(&format!(
            "File:    google-chrome-stable_158.0.8127.88-1_{}.deb",
            architecture()
        )),
        "{out}"
    );
    assert!(
        out.contains(&format!(
            "SHA-256: {sha} (the SHA256 the repository's index gives the package)"
        )),
        "{out}"
    );
    assert!(out.contains("The download matches its SHA-256."), "{out}");
    assert!(out.contains("No signature was checked: the recipe names one"), "{out}");
    assert!(
        out.contains("Wrote its launcher entry ~/.local/share/applications/google-chrome.desktop, and 3 icons"),
        "{out}"
    );

    assert!(!person.mark().exists(), "none of the package's scripts ran");
    assert!(!person.at(&format!("{APP}/etc")).exists(), "nothing of /etc is kept");
    let sandbox = std::fs::metadata(person.at(&format!("{APP}/opt/google/chrome/chrome-sandbox"))).unwrap();
    assert_eq!(
        sandbox.permissions().mode() & 0o7000,
        0,
        "no setuid from a vendor's package"
    );

    let link = person.at(".local/bin/google-chrome");
    assert_eq!(std::fs::read_link(&link).unwrap(), person.at(START));
    let said = Command::new(&link).arg("--version").output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&said.stdout).trim(),
        "Google Chrome 158.0.8127.88"
    );

    let entry = std::fs::read_to_string(person.at(LAUNCHER_ENTRY)).unwrap();
    let start = std::fs::read_to_string(person.at(START)).unwrap();
    let vendors = person.at(PROGRAM);
    let vendors = vendors.to_str().unwrap();
    assert!(
        start.contains(&format!(
            "exec \"/usr/local/lib/crowbaros/start/google-chrome\" \"{vendors}\" \"$@\""
        )),
        "{start}"
    );
    assert!(start.ends_with(&format!("\nexec \"{vendors}\" \"$@\"\n")), "{start}");
    let program = person.at(START);
    let program = program.to_str().unwrap();
    assert!(
        entry.contains("\nActions=new-window;new-private-window;agent-sign-in;agent-clear;\n"),
        "{entry}"
    );
    assert!(
        entry.contains(&format!(
            "\n[Desktop Action agent-sign-in]\nName=Sign in for the Agent\nExec={program} --crowbar-agent-sign-in\n"
        )),
        "{entry}"
    );
    assert!(entry.contains(&format!("\nExec={program} %U\n")), "{entry}");
    assert!(entry.contains(&format!("\nExec={program} --incognito\n")), "{entry}");
    assert!(entry.contains(&format!("\nTryExec={program}\n")), "{entry}");
    assert!(entry.contains("\nIcon=google-chrome\n"), "{entry}");
    assert!(!entry.contains("/usr/bin"), "{entry}");
    assert!(
        !entry.contains("NoDisplay"),
        "the entry the recipe names, not the hidden one:\n{entry}"
    );
    for edge in [16, 48, 256] {
        let icon = format!(".local/share/icons/hicolor/{edge}x{edge}/apps/google-chrome.png");
        assert_eq!(std::fs::read(person.at(&icon)).unwrap(), png(edge), "{icon}");
    }

    assert!(
        person
            .ok(&["vendor-apps", "list"])
            .contains("google-chrome  installed (Google Chrome 158.0.8127.88)")
    );
    assert!(
        person
            .ok(&["vendor-apps", "update"])
            .contains("google-chrome is up to date: Google Chrome 158.0.8127.88")
    );
}

#[test]
fn update_installs_the_newer_version_the_index_names() {
    let person = Person::new();
    person.publish("158.0.8127.88");
    person.ok(&["vendor-apps", "install", "google-chrome"]);
    person.publish("158.0.8127.101");
    let out = person.ok(&["vendor-apps", "update"]);
    assert!(
        out.contains("google-chrome reports Google Chrome 158.0.8127.88; the latest release is 158.0.8127.101-1."),
        "{out}"
    );
    assert!(
        out.contains("google-chrome is installed already: this release takes its place."),
        "{out}"
    );
    assert!(
        person
            .ok(&["vendor-apps", "list"])
            .contains("google-chrome  installed (Google Chrome 158.0.8127.101)")
    );
    assert!(!person.mark().exists());
}

#[test]
fn an_update_of_a_chrome_installed_before_start_programs_puts_the_script_in_place() {
    let person = Person::new();
    let shipped = person.root.join("shipped/google-chrome.toml");
    let recipe = std::fs::read_to_string(&shipped).unwrap();
    let (before, rest) = recipe.split_once("[start]").unwrap();
    let (_, signature) = rest.split_once("[signature]").unwrap();
    std::fs::write(&shipped, format!("{before}[signature]{signature}")).unwrap();
    person.publish("158.0.8127.88");
    person.ok(&["vendor-apps", "install", "google-chrome"]);
    let link = person.at(".local/bin/google-chrome");
    assert_eq!(std::fs::read_link(&link).unwrap(), person.at(PROGRAM));
    assert!(!person.at(START).exists());

    std::fs::write(&shipped, recipe).unwrap();
    person.publish("158.0.8127.101");
    person.ok(&["vendor-apps", "update"]);
    assert_eq!(std::fs::read_link(&link).unwrap(), person.at(START));
    let entry = std::fs::read_to_string(person.at(LAUNCHER_ENTRY)).unwrap();
    assert!(entry.contains(" --crowbar-agent-sign-in\n"), "{entry}");
    assert!(
        entry.contains(&format!("\nExec={} %U\n", person.at(START).display())),
        "{entry}"
    );
}

#[test]
fn without_base_s_start_program_chrome_starts_itself_for_the_person_alone() {
    let person = Person::new();
    person.publish("158.0.8127.88");
    person.ok(&["vendor-apps", "install", "google-chrome"]);
    let program = "#!/bin/sh\nprintf '%s\\n' started \"$@\"\n";
    std::fs::write(person.at(PROGRAM), program).unwrap();
    let start = std::fs::read_to_string(person.at(START)).unwrap();
    let start = start.replace("/usr/local/lib/crowbaros/start/", "/nonexistent/");
    let script = person.root.join("start");
    std::fs::write(&script, start).unwrap();
    let run_as = |thread: &str, args: &[&str]| {
        Command::new("/bin/sh")
            .arg(&script)
            .args(args)
            .env_clear()
            .env("PATH", "/nonexistent")
            .env("CROWBAR_THREAD_ID", thread)
            .output()
            .unwrap()
    };
    let run = |args: &[&str]| run_as("", args);
    let ordinary = run(&["--incognito", "https://example.org/a b"]);
    assert!(ordinary.status.success());
    assert_eq!(
        String::from_utf8_lossy(&ordinary.stdout),
        "started\n--incognito\nhttps://example.org/a b\n"
    );
    for args in [&[][..], &["https://example.org"], &["--version", "https://example.org"]] {
        let refused = run_as("t-0123456789ab", args);
        assert_eq!(refused.status.code(), Some(64), "{args:?}");
        assert!(refused.stdout.is_empty(), "{args:?}");
        assert!(
            String::from_utf8_lossy(&refused.stderr).contains("google-chrome: a thread needs a newer CrowbarOS"),
            "{args:?}"
        );
    }
    assert!(run_as("t-0123456789ab", &["--version"]).status.success());
    for action in ["--crowbar-agent-sign-in", "--crowbar-agent-clear"] {
        let refused = run(&[action]);
        assert_eq!(refused.status.code(), Some(64), "{action}");
        assert!(refused.stdout.is_empty(), "{action}");
        assert!(
            String::from_utf8_lossy(&refused.stderr).contains("google-chrome: this action needs a newer CrowbarOS"),
            "{action}"
        );
    }
}

#[test]
fn update_installs_a_new_debian_revision_with_the_same_version_output_and_skips_an_older_feed() {
    let person = Person::new();
    person.publish("158.0.8127.88");
    person.ok(&["vendor-apps", "install", "google-chrome"]);

    // Revision -2 prints the exact same `--version` line, but carries a new file and SHA-256.
    let rev2_program = b"#!/bin/sh\n# rev2\necho 'Google Chrome 158.0.8127.88 '\n";
    let (logo_16, logo_48, logo_256) = (png(16), png(48), png(256));
    let data = tar(&[
        ("./opt/google/chrome/google-chrome", 0o755, rev2_program),
        ("./opt/google/chrome/product_logo_16.png", 0o644, &logo_16),
        ("./opt/google/chrome/product_logo_48.png", 0o644, &logo_48),
        ("./opt/google/chrome/product_logo_256.png", 0o644, &logo_256),
        (
            "./usr/share/applications/google-chrome.desktop",
            0o644,
            ENTRY.as_bytes(),
        ),
    ]);
    let rev2 = ar(&[("debian-binary", b"2.0\n"), ("data.tar.xz", &xz(&data))]);
    person.stand_in.publish_deb_version("158.0.8127.88-2", rev2, None);

    let out = person.ok(&["vendor-apps", "update"]);
    assert!(out.contains("the latest release is 158.0.8127.88-2."), "{out}");
    assert!(
        std::fs::read_to_string(person.at(PROGRAM)).unwrap().contains("# rev2"),
        "revision -2 should replace revision -1"
    );

    person.publish("158.0.8127.80");
    let out = person.ok(&["vendor-apps", "update"]);
    assert!(
        out.contains(
            "has 158.0.8127.88-2 installed, which is newer than the repository's 158.0.8127.80-1; leaving it."
        ),
        "{out}"
    );
    assert!(
        std::fs::read_to_string(person.at(PROGRAM)).unwrap().contains("# rev2"),
        "installed newer revision must stay in place"
    );
}

#[test]
fn removing_chrome_takes_its_files_its_link_its_entry_and_icons_and_keeps_its_profile() {
    let person = Person::new();
    person.publish("158.0.8127.88");
    person.ok(&["vendor-apps", "install", "google-chrome"]);
    let profile = person.at(".config/google-chrome/Default/Preferences");
    std::fs::create_dir_all(profile.parent().unwrap()).unwrap();
    std::fs::write(&profile, "the person's").unwrap();
    let sign_ins = ".local/state/crowbaros/agent-browser/google-chrome/saved/Default/Cookies";
    std::fs::create_dir_all(person.at(sign_ins).parent().unwrap()).unwrap();
    std::fs::write(person.at(sign_ins), "the Agent's").unwrap();
    let cache = person.at(".cache/google-chrome/Default/Cache");
    std::fs::create_dir_all(&cache).unwrap();
    let out = person.ok(&["vendor-apps", "remove", "google-chrome"]);
    assert!(out.contains("Removed its launcher entry and icons, 4 files."), "{out}");
    assert!(
        out.contains(
            "rm -r ~/.config/google-chrome ~/.cache/google-chrome ~/.local/state/crowbaros/agent-browser/google-chrome\n"
        ),
        "{out}"
    );
    assert!(cache.is_dir());
    assert_eq!(person.files_in_local(), [sign_ins]);
    assert_eq!(std::fs::read_to_string(&profile).unwrap(), "the person's");
}

#[test]
fn a_package_that_does_not_match_the_index_leaves_nothing_behind() {
    let person = Person::new();
    let package = package("158.0.8127.88", &person.mark());
    person.stand_in.publish("158.0.8127.88", package, Some(&"a".repeat(64)));
    let out = person.fails(&["vendor-apps", "install", "google-chrome"]);
    assert!(out.contains("does not match its SHA-256"), "{out}");
    assert_eq!(person.files_in_local(), Vec::<String>::new());
}

#[test]
fn a_repository_whose_index_lists_no_package_for_this_machine_installs_nothing() {
    let person = Person::new();
    let out = person.fails(&["vendor-apps", "install", "google-chrome"]);
    assert!(out.contains("answered with HTTP status 404"), "{out}");
    person.stand_in.routes.lock().unwrap().insert(
        format!("/linux/chrome/deb/dists/stable/main/binary-{}/Packages", architecture()),
        b"Package: google-chrome-beta\nVersion: 1.0-1\n".to_vec(),
    );
    let out = person.fails(&["vendor-apps", "install", "google-chrome"]);
    assert!(out.contains("lists no google-chrome-stable"), "{out}");
    assert_eq!(person.files_in_local(), Vec::<String>::new());
}

#[test]
fn cursor_installs_its_command_main_launcher_and_pixmap() {
    let person = Person::new();
    let shipped = include_str!("../../../recipes/cursor.toml");
    let origin = "https://downloads.cursor.com/aptrepo";
    assert!(shipped.contains(origin));
    let recipe = shipped.replace(origin, &format!("http://127.0.0.1:{}/aptrepo", person.stand_in.port));
    std::fs::write(person.root.join("shipped/cursor.toml"), recipe).unwrap();
    let icon = png(1024);
    let data = tar(&[
        ("./usr/share/cursor/bin/cursor", 0o755, b"#!/bin/sh\necho 3.34.14\n"),
        (
            "./usr/share/applications/cursor.desktop",
            0o644,
            b"[Desktop Entry]\nName=Cursor\nType=Application\nExec=/usr/share/cursor/cursor %F\nIcon=co.anysphere.cursor\n",
        ),
        ("./usr/share/applications/cursor-url-handler.desktop", 0o644, b"NoDisplay=true\n"),
        ("./usr/share/pixmaps/co.anysphere.cursor.png", 0o644, &icon),
    ]);
    let package = ar(&[("debian-binary", b"2.0\n"), ("data.tar.xz", &xz(&data))]);
    let arch = architecture();
    let file = format!("pool/stable/c/cu/cursor_3.34.14_{arch}.deb");
    let index = format!(
        "Package: cursor\nVersion: 3.34.14-1797029231\nArchitecture: {arch}\nFilename: {file}\nSHA256: {}\n",
        hex(&Sha256::digest(&package))
    );
    {
        let mut routes = person.stand_in.routes.lock().unwrap();
        routes.insert(
            format!("/aptrepo/dists/stable/main/binary-{arch}/Packages"),
            index.into_bytes(),
        );
        routes.insert(format!("/aptrepo/{file}"), package);
    }
    person.ok(&["vendor-apps", "install", "cursor"]);
    let program = person.at(".local/share/crowbaros/apps/cursor/usr/share/cursor/bin/cursor");
    assert_eq!(std::fs::read_link(person.at(".local/bin/cursor")).unwrap(), program);
    let entry = std::fs::read_to_string(person.at(".local/share/applications/cursor.desktop")).unwrap();
    assert!(entry.contains(&format!("Exec={} %F\n", program.display())));
    assert!(entry.contains("\nIcon=cursor\n"));
    assert_eq!(
        std::fs::read(person.at(".local/share/icons/hicolor/1024x1024/apps/cursor.png")).unwrap(),
        icon
    );
    person.ok(&["vendor-apps", "remove", "cursor"]);
    assert!(person.files_in_local().is_empty());
}
