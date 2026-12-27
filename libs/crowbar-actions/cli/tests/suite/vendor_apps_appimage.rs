//! `crowbar vendor-apps install t3-code` as a person runs it, against a
//! stand-in for T3 Code's release on GitHub served on the loopback address.
//! Its AppImage is a small one built here: a stand-in for the runtime's ELF
//! header, then a squashfs with a launcher entry and icons, as the real one
//! holds them. Nothing is downloaded from a vendor, and nothing in the
//! AppImage runs.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Cursor, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use backhand::compression::Compressor;
use backhand::{FilesystemCompressor, FilesystemWriter, NodeHeader};
use sha2::{Digest, Sha256};

const T3_CODE: &str = include_str!("../../../recipes/t3-code.toml");
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

fn asset() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "T3-Code-arm64.AppImage",
        _ => "T3-Code-x86_64.AppImage",
    }
}

/// The launcher entry T3 Code's AppImage carries, as seen in its release
/// v0.1.13, with the version it is given.
fn vendor_entry(version: &str) -> String {
    format!(
        "[Desktop Entry]\nName=T3 Code (Beta)\nExec=AppRun %U\nTerminal=false\nType=Application\nIcon=t3code\n\
         StartupWMClass=com.t3tools.T3Code\nX-AppImage-Version={version}\n\
         MimeType=x-scheme-handler/t3code;x-scheme-handler/t3code-dev;\nCategories=Development;\n"
    )
}

fn png(edge: u32) -> Vec<u8> {
    let mut bytes = PNG.to_vec();
    bytes.extend([0, 0, 0, 13]);
    bytes.extend(b"IHDR");
    bytes.extend(edge.to_be_bytes());
    bytes.extend(edge.to_be_bytes());
    bytes.extend([8, 6, 0, 0, 0]);
    bytes
}

/// A small AppImage: 64 bytes of ELF header with the AppImage's mark, which
/// say the squashfs starts just past them, then the squashfs.
fn appimage(version: &str) -> Vec<u8> {
    appimage_with(version, &[64, 512])
}

/// A small AppImage, as `appimage`, with its icon at these sizes alone.
fn appimage_with(version: &str, sizes: &[u32]) -> Vec<u8> {
    image_with_entry(&vendor_entry(version), sizes)
}

fn image_with_entry(entry: &str, sizes: &[u32]) -> Vec<u8> {
    let icons: Vec<(String, Vec<u8>)> = sizes
        .iter()
        .map(|&edge| (format!("{edge}x{edge}"), png(edge)))
        .collect();
    let mut writer = FilesystemWriter::default();
    writer.set_compressor(FilesystemCompressor::new(Compressor::Gzip, None).unwrap());
    let header = NodeHeader::new(0o755, 0, 0, 0);
    writer
        .push_file(Cursor::new(entry.as_bytes()), "t3code.desktop", header)
        .unwrap();
    writer.push_file(Cursor::new(b"#!/bin/sh\n"), "AppRun", header).unwrap();
    for (size, bytes) in &icons {
        let folder = format!("usr/share/icons/hicolor/{size}/apps");
        writer.push_dir_all(&folder, header).unwrap();
        writer
            .push_file(Cursor::new(bytes), format!("{folder}/t3code.png"), header)
            .unwrap();
    }
    writer
        .push_symlink("usr/share/icons/hicolor/512x512/apps/t3code.png", ".DirIcon", header)
        .unwrap();
    let mut squashfs = Cursor::new(Vec::new());
    writer.write(&mut squashfs).unwrap();
    image_with_payload(&squashfs.into_inner())
}

fn image_with_payload(payload: &[u8]) -> Vec<u8> {
    let mut file = vec![0; 64];
    file[..4].copy_from_slice(b"\x7fELF");
    file[4..7].copy_from_slice(&[2, 1, 1]);
    file[8..11].copy_from_slice(b"AI\x02");
    file[0x28..0x30].copy_from_slice(&64u64.to_le_bytes());
    file.extend_from_slice(payload);
    file
}

/// A stand-in for T3 Code's releases on GitHub, on 127.0.0.1, which counts
/// the downloads asked of it.
struct StandIn {
    port: u16,
    routes: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    downloads: Arc<AtomicU32>,
}

impl StandIn {
    fn new() -> StandIn {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let routes: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
        let downloads: Arc<AtomicU32> = Arc::default();
        let (served, counted) = (routes.clone(), downloads.clone());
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
                    counted.fetch_add(1, Ordering::Relaxed);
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
            downloads,
        }
    }

    fn api(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Publishes this AppImage as the latest release. With `digest`,
    /// GitHub's digest says that in place of the file's own.
    fn publish(&self, file: Vec<u8>, digest: Option<&str>) {
        self.publish_asset("pingdotgg/t3code", asset(), file, digest);
    }

    fn publish_asset(&self, repo: &str, asset: &str, file: Vec<u8>, digest: Option<&str>) {
        let sha: String = Sha256::digest(&file).iter().map(|b| format!("{b:02x}")).collect();
        let release = serde_json::json!({
            "tag_name": "v0.1.13",
            "assets": [{
                "name": asset,
                "browser_download_url": format!("{}/download/v0.1.13/{}", self.api(), asset),
                "digest": format!("sha256:{}", digest.unwrap_or(&sha)),
            }],
        });
        let mut routes = self.routes.lock().unwrap();
        routes.insert(format!("/download/v0.1.13/{asset}"), file);
        routes.insert(
            format!("/repos/{repo}/releases/latest"),
            serde_json::to_vec(&release).unwrap(),
        );
    }
}

/// A person whose home is at `home` under a folder of the test's own, with
/// the shipped T3 Code recipe, pointed at the stand-in.
struct Person {
    root: PathBuf,
    home: PathBuf,
    stand_in: StandIn,
}

impl Person {
    fn new() -> Person {
        Person::with_home("home")
    }

    fn with_home(home: &str) -> Person {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("crowbar-install-appimage-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join(home);
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(root.join("shipped")).unwrap();
        let stand_in = StandIn::new();
        let recipe = T3_CODE.replace(
            "github = \"pingdotgg/t3code\"",
            &format!("github = \"pingdotgg/t3code\"\napi = \"{}\"", stand_in.api()),
        );
        std::fs::write(root.join("shipped/t3-code.toml"), recipe).unwrap();
        Person { root, home, stand_in }
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_crowbar"))
            .args(args)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .env("CROWBAR_INSTALL_SHIPPED_RECIPES", self.root.join("shipped"))
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn said(out: &Output) -> String {
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        let text = Person::said(&out);
        assert!(out.status.success(), "{args:?} failed:\n{text}");
        text
    }

    fn fails(&self, args: &[&str]) -> String {
        let out = self.run(args);
        let text = Person::said(&out);
        assert!(!out.status.success(), "{args:?} should have failed:\n{text}");
        text
    }

    fn at(&self, relative: &str) -> PathBuf {
        self.home.join(relative)
    }

    fn files_in_local(&self) -> Vec<String> {
        let mut found = Vec::new();
        walk(&self.at(".local"), &mut found);
        let mut files: Vec<String> = found
            .iter()
            .filter(|p| !super::vendor_apps_actions::is_launcher_cache(&self.home, p))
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

fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            walk(&path, found);
        } else {
            found.push(path);
        }
    }
}

const KEPT: &str = ".local/share/crowbaros/apps/t3-code/t3-code.AppImage";
const ENTRY: &str = ".local/share/applications/t3-code.desktop";
const CACHE: &str = ".local/share/applications/mimeinfo.cache";
const ICON_64: &str = ".local/share/icons/hicolor/64x64/apps/t3-code.png";
const ICON_512: &str = ".local/share/icons/hicolor/512x512/apps/t3-code.png";

#[test]
fn the_appimage_is_kept_at_a_fixed_name_and_its_entry_and_icons_put_it_in_the_launcher() {
    let person = Person::new();
    let file = appimage("0.1.13");
    person.stand_in.publish(file.clone(), None);
    let out = person.ok(&["vendor-apps", "install", "t3-code"]);
    let sha: String = Sha256::digest(&file).iter().map(|b| format!("{b:02x}")).collect();
    assert!(out.contains("Using CrowbarOS's recipe"), "{out}");
    assert!(
        out.contains("Origin:") && out.contains(&format!("SHA-256: {sha} (the checksum its release gives")),
        "{out}"
    );
    assert!(out.contains("The download matches its SHA-256."), "{out}");
    assert!(out.contains("No signature was checked"), "{out}");
    assert!(
        out.contains("Wrote its launcher entry ~/.local/share/applications/t3-code.desktop, and 2 icons"),
        "{out}"
    );

    let kept = person.at(KEPT);
    assert_eq!(std::fs::read(&kept).unwrap(), file);
    assert_eq!(std::fs::metadata(&kept).unwrap().permissions().mode() & 0o7777, 0o755);
    let entry = std::fs::read_to_string(person.at(ENTRY)).unwrap();
    let kept = kept.to_str().unwrap();
    assert!(entry.contains(&format!("\nExec={kept} %U\n")), "{entry}");
    assert!(entry.contains(&format!("\nTryExec={kept}\n")), "{entry}");
    assert!(entry.contains("\nIcon=t3-code\n"), "{entry}");
    assert!(entry.contains("\nStartupWMClass=com.t3tools.T3Code\n"), "{entry}");
    assert!(!entry.contains("AppRun"), "{entry}");
    let cache = std::fs::read_to_string(person.at(CACHE)).unwrap();
    for scheme in ["t3code", "t3code-dev"] {
        assert!(
            cache.contains(&format!("x-scheme-handler/{scheme}=t3-code.desktop;")),
            "{cache}"
        );
    }
    assert_eq!(std::fs::read(person.at(ICON_64)).unwrap(), png(64));
    assert_eq!(std::fs::read(person.at(ICON_512)).unwrap(), png(512));
    assert_eq!(
        person.files_in_local(),
        [
            ".local/share/applications/t3-code.desktop",
            ".local/share/crowbaros/apps/t3-code/.crowbar-install.json",
            KEPT,
            ".local/share/icons/hicolor/512x512/apps/t3-code.png",
            ".local/share/icons/hicolor/64x64/apps/t3-code.png",
        ]
    );

    assert!(
        person
            .ok(&["vendor-apps", "list"])
            .contains("t3-code  installed (0.1.13)")
    );
    std::fs::write(person.at(KEPT), appimage("0.1.14")).unwrap();
    assert!(
        person
            .ok(&["vendor-apps", "list"])
            .contains("t3-code  installed (0.1.14)")
    );
    assert!(
        person
            .ok(&["vendor-apps", "update"])
            .contains("t3-code updates itself, so it is left to.")
    );
}

#[test]
fn zen_starts_through_base_for_the_entry_and_every_action_and_keeps_the_image_for_its_version() {
    let person = Person::with_home("my home");
    let recipe = include_str!("../../../recipes/zen.toml")
        .replace("[origin]", &format!("[origin]\napi = \"{}\"", person.stand_in.api()));
    let action = "\n[[start.actions]]\nid = \"extra\"\nname = \"Extra\"\nargument = \"--extra\"\n";
    std::fs::write(person.root.join("shipped/zen.toml"), recipe + action).unwrap();
    let file = image_with_entry(
        "[Desktop Entry]\nType=Application\nName=Zen\nExec=zen %u\nX-AppImage-Version=0.1.13\n\
         Actions=private;\n[Desktop Action private]\nName=Private\nExec=zen --private-window %u\n",
        &[512],
    );
    let asset = format!("zen-{}.AppImage", std::env::consts::ARCH);
    person.stand_in.publish_asset("zen-browser/desktop", &asset, file, None);
    person.ok(&["vendor-apps", "install", "zen"]);
    let folder = person.at(".local/share/crowbaros/apps/zen");
    let image = folder.join("zen.AppImage");
    let script = folder.join("crowbar-start");
    let entry = std::fs::read_to_string(person.at(".local/share/applications/zen.desktop")).unwrap();
    for args in ["%u", "--private-window %u", "--extra"] {
        assert!(
            entry.contains(&format!("\nExec=\"{}\" {args}\n", script.display())),
            "{entry}"
        );
    }
    assert!(entry.contains(&format!("\nTryExec={}\n", script.display())), "{entry}");
    assert!(entry.contains("\nActions=private;extra;\n"), "{entry}");
    assert!(!person.at(".local/bin/zen").exists());
    let shown = person.run(&["vendor-apps", "show", "zen", "--json"]);
    assert!(shown.status.success(), "{}", Person::said(&shown));
    let app: serde_json::Value = serde_json::from_slice(&shown.stdout).unwrap();
    assert_eq!(app["installed"], true);
    assert_eq!(app["version"], "0.1.13");

    let start = person.root.join("zen-start");
    let text = std::fs::read_to_string(&script).unwrap();
    std::fs::write(
        &script,
        text.replace("/usr/local/lib/crowbaros/start/zen", start.to_str().unwrap()),
    )
    .unwrap();
    let run = || {
        Command::new(&script)
            .env_clear()
            .env("CROWBAR_THREAD_ID", "t-example")
            .arg("https://example.org/a b")
            .output()
            .unwrap()
    };
    assert_eq!(run().status.code(), Some(64));
    std::fs::write(&start, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n").unwrap();
    std::fs::set_permissions(&start, std::fs::Permissions::from_mode(0o755)).unwrap();
    let started = run();
    assert!(started.status.success(), "{}", Person::said(&started));
    assert_eq!(
        Person::said(&started),
        format!("{}\nhttps://example.org/a b\n", image.display())
    );
    person.ok(&["vendor-apps", "remove", "zen"]);
    assert!(!script.exists() && !image.exists());
}

#[test]
fn removing_the_app_takes_the_appimage_its_entry_and_icons_and_keeps_its_data() {
    let person = Person::new();
    person.stand_in.publish(appimage("0.1.13"), None);
    person.ok(&["vendor-apps", "install", "t3-code"]);
    for data in [".t3/userdata/state.sqlite", ".config/t3code-v2/Preferences"] {
        std::fs::create_dir_all(person.at(data).parent().unwrap()).unwrap();
        std::fs::write(person.at(data), "the person's").unwrap();
    }
    let out = person.ok(&["vendor-apps", "remove", "t3-code"]);
    assert!(out.contains("Removed its launcher entry and icons, 3 files."), "{out}");
    assert!(
        !std::fs::read_to_string(person.at(CACHE))
            .unwrap()
            .contains("t3-code.desktop")
    );
    assert!(
        out.contains(
            "They can hold settings, sign-in, themes, workflows, website data, and threads with their pictures and other files.\n\
             To delete them: rm -r ~/.config/t3code-v2 ~/.t3/userdata\n"
        ),
        "{out}"
    );
    assert_eq!(person.files_in_local(), Vec::<String>::new());
    for data in [".t3/userdata/state.sqlite", ".config/t3code-v2/Preferences"] {
        assert_eq!(std::fs::read_to_string(person.at(data)).unwrap(), "the person's");
    }
    assert!(person.ok(&["vendor-apps", "list"]).contains("t3-code  available"));
}

#[test]
fn retrying_removal_refreshes_the_launcher_cache_even_when_the_entry_is_gone() {
    let person = Person::new();
    person.stand_in.publish(appimage("0.1.13"), None);
    person.ok(&["vendor-apps", "install", "t3-code"]);
    std::fs::remove_file(person.at(ENTRY)).unwrap();
    let registered = || {
        std::fs::read_to_string(person.at(CACHE))
            .unwrap()
            .contains("t3-code.desktop")
    };
    assert!(registered());
    let out = person.ok(&["vendor-apps", "remove", "t3-code"]);
    assert!(out.contains("Removed its launcher entry and icons, 2 files."), "{out}");
    assert!(!registered());
}

#[test]
fn removing_the_app_never_offers_to_delete_or_stop_what_is_in_the_person_s_worktrees() {
    let person = Person::new();
    person.stand_in.publish(appimage("0.1.13"), None);
    person.ok(&["vendor-apps", "install", "t3-code"]);
    let work = person.at(".t3/worktrees/site/server");
    for file in [person.at(".t3/userdata/state.sqlite"), work.clone()] {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "the person's").unwrap();
    }
    let shown = person.ok(&["vendor-apps", "show", "t3-code"]);
    assert!(shown.contains("your-work: ~/.t3/worktrees"), "{shown}");
    let out = person.ok(&["vendor-apps", "remove", "t3-code"]);
    let delete: Vec<&str> = out
        .lines()
        .filter_map(|line| line.split_once("rm -r "))
        .flat_map(|(_, paths)| paths.split(' '))
        .collect();
    assert_eq!(delete, ["~/.t3/userdata"], "{out}");
    assert!(
        out.contains("Your own work can be in ~/.t3/worktrees. It stays, and is not the app's to delete."),
        "{out}"
    );
    assert_eq!(std::fs::read_to_string(work).unwrap(), "the person's");
}

#[test]
fn a_home_whose_path_the_exec_line_cannot_hold_is_refused_before_anything_is_written() {
    for home in ["ho%me", "ho\"me", "ho$me", "ho\\me", "ho`me", "ho\nme"] {
        let person = Person::with_home(home);
        person.stand_in.publish(appimage("0.1.13"), None);
        let out = person.fails(&["vendor-apps", "install", "t3-code"]);
        assert!(
            out.contains("cannot hold that path safely, so nothing is installed"),
            "{home:?}: {out}"
        );
        assert!(!out.contains("Downloading"), "{out}");
        assert_eq!(person.stand_in.downloads.load(Ordering::Relaxed), 0);
        assert!(!person.at(".local").exists(), "{home:?}: something was written");
    }
}

#[test]
fn a_home_with_a_space_is_quoted_on_the_exec_line() {
    let person = Person::with_home("my home");
    person.stand_in.publish(appimage("0.1.13"), None);
    person.ok(&["vendor-apps", "install", "t3-code"]);
    let entry = std::fs::read_to_string(person.at(ENTRY)).unwrap();
    let kept = person.at(KEPT);
    assert!(
        entry.contains(&format!("\nExec=\"{}\" %U\n", kept.display())),
        "{entry}"
    );
    assert!(entry.contains(&format!("\nTryExec={}\n", kept.display())), "{entry}");
}

#[test]
fn an_appimage_that_does_not_match_its_digest_leaves_nothing_behind() {
    let person = Person::new();
    person.stand_in.publish(appimage("0.1.13"), Some(&"0".repeat(64)));
    let out = person.fails(&["vendor-apps", "install", "t3-code"]);
    assert!(
        out.contains("does not match its SHA-256, so it is refused and deleted"),
        "{out}"
    );
    assert_eq!(person.files_in_local(), Vec::<String>::new());
}

#[test]
fn an_entry_or_icon_of_the_person_s_own_is_left_alone_and_nothing_installed() {
    let person = Person::new();
    person.stand_in.publish(appimage("0.1.13"), None);
    std::fs::create_dir_all(person.at(ENTRY).parent().unwrap()).unwrap();
    std::fs::write(person.at(ENTRY), "mine").unwrap();
    let out = person.fails(&["vendor-apps", "install", "t3-code"]);
    assert!(
        out.contains("t3-code.desktop is there already and is not this app's"),
        "{out}"
    );
    assert_eq!(std::fs::read_to_string(person.at(ENTRY)).unwrap(), "mine");
    assert_eq!(person.files_in_local(), [ENTRY]);
}

#[test]
fn installing_again_replaces_the_app_s_own_entry_and_icons() {
    let person = Person::new();
    person.stand_in.publish(appimage("0.1.13"), None);
    person.ok(&["vendor-apps", "install", "t3-code"]);
    let out = person.ok(&["vendor-apps", "install", "t3-code"]);
    assert!(out.contains("t3-code is installed already"), "{out}");
    assert_eq!(person.files_in_local().len(), 5);
}

#[test]
fn a_file_that_is_not_an_appimage_is_refused_and_nothing_left() {
    let person = Person::new();
    person
        .stand_in
        .publish(b"#!/bin/sh\necho not an AppImage\n".to_vec(), None);
    let out = person.fails(&["vendor-apps", "install", "t3-code"]);
    assert!(out.contains("not an AppImage"), "{out}");
    assert_eq!(person.files_in_local(), Vec::<String>::new());
}

#[test]
fn an_app_that_links_no_program_says_nothing_of_path() {
    let person = Person::new();
    person.stand_in.publish(appimage("0.1.13"), None);
    let out = person.ok(&["vendor-apps", "install", "t3-code"]);
    assert!(!out.contains("PATH"), "{out}");
}

#[test]
fn a_launcher_cache_that_cannot_be_written_warns_once_and_the_install_stands() {
    let person = Person::new();
    person.stand_in.publish(appimage("0.1.13"), None);
    std::fs::create_dir_all(person.at(CACHE)).unwrap();
    let out = person.ok(&["vendor-apps", "install", "t3-code"]);
    assert_eq!(out.matches("could not refresh app links").count(), 1, "{out}");
    assert!(
        out.contains("run update-desktop-database ~/.local/share/applications"),
        "{out}"
    );
    assert!(person.at(ENTRY).is_file());
    assert!(person.at(KEPT).is_file());
}

#[test]
fn an_icon_that_cannot_be_written_puts_back_the_entry_and_the_appimage_before() {
    let person = Person::new();
    person.stand_in.publish(appimage("0.1.13"), None);
    person.ok(&["vendor-apps", "install", "t3-code"]);
    let entry_before = std::fs::read_to_string(person.at(ENTRY)).unwrap();
    // Block the icon temp path with a directory so writing the icon fails after the entry is written.
    std::fs::create_dir_all(
        person
            .at(ICON_64)
            .with_file_name(".t3-code.png.crowbar-install")
            .join("in-the-way"),
    )
    .unwrap();
    std::fs::remove_file(person.at(CACHE)).unwrap();
    person.stand_in.publish(appimage("0.1.14"), None);
    let out = person.fails(&["vendor-apps", "install", "t3-code"]);
    assert!(out.contains("cannot write"), "{out}");
    let cache = std::fs::read_to_string(person.at(CACHE)).unwrap();
    assert!(cache.contains("x-scheme-handler/t3code=t3-code.desktop;"), "{cache}");
    assert_eq!(std::fs::read_to_string(person.at(ENTRY)).unwrap(), entry_before);
    assert!(entry_before.contains("X-AppImage-Version=0.1.13"));
    assert_eq!(std::fs::read(person.at(ICON_64)).unwrap(), png(64));
    assert!(
        person
            .ok(&["vendor-apps", "list"])
            .contains("t3-code  installed (0.1.13)")
    );
    let left: Vec<_> = person
        .files_in_local()
        .into_iter()
        .filter(|p| p.contains("crowbar-install-backup") || p.contains(".journal-"))
        .collect();
    assert_eq!(left, Vec::<String>::new());
}

#[cfg(feature = "test-support")]
#[test]
fn a_first_install_stopped_after_its_launcher_files_leaves_none_and_installs_next_time() {
    let person = Person::new();
    person.stand_in.publish(appimage("0.1.13"), None);
    let out = Command::new(env!("CARGO_BIN_EXE_crowbar"))
        .args(["vendor-apps", "install", "t3-code"])
        .env_clear()
        .env("HOME", &person.home)
        .env("PATH", "/usr/bin:/bin")
        .env("CROWBAR_INSTALL_SHIPPED_RECIPES", person.root.join("shipped"))
        .env("CROWBAR_INSTALL_TEST_STOP_AT", "before-record")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(137));
    assert!(person.at(ENTRY).exists(), "stopped after the entry was written");
    assert!(person.ok(&["vendor-apps", "list"]).contains("t3-code  available"));
    assert!(
        !std::fs::read_to_string(person.at(CACHE))
            .unwrap()
            .contains("t3-code.desktop")
    );
    assert_eq!(person.files_in_local(), Vec::<String>::new());
    person.ok(&["vendor-apps", "install", "t3-code"]);
    assert!(person.at(ENTRY).exists());
}

#[test]
fn a_folder_put_where_an_icon_was_is_left_when_a_release_drops_that_icon() {
    let person = Person::new();
    person.stand_in.publish(appimage("0.1.13"), None);
    person.ok(&["vendor-apps", "install", "t3-code"]);
    std::fs::remove_file(person.at(ICON_512)).unwrap();
    std::fs::create_dir_all(person.at(ICON_512)).unwrap();
    std::fs::write(person.at(ICON_512).join("unrelated"), "someone's").unwrap();
    person.stand_in.publish(appimage_with("0.1.14", &[64]), None);
    let out = person.ok(&["vendor-apps", "install", "t3-code"]);
    assert!(out.contains("t3-code.png is not the file the app put there"), "{out}");
    assert_eq!(
        std::fs::read_to_string(person.at(ICON_512).join("unrelated")).unwrap(),
        "someone's"
    );
    assert!(
        person
            .ok(&["vendor-apps", "list"])
            .contains("t3-code  installed (0.1.14)")
    );
}

/// Puts something of the person's at the 64 icon's place: a link to a file
/// of theirs, or a folder holding one.
fn persons_own_at_icon(person: &Person, as_link: bool) -> PathBuf {
    let theirs = person.root.join("theirs.png");
    std::fs::write(&theirs, "the person's").unwrap();
    std::fs::remove_file(person.at(ICON_64)).unwrap();
    if as_link {
        std::os::unix::fs::symlink(&theirs, person.at(ICON_64)).unwrap();
    } else {
        std::fs::create_dir_all(person.at(ICON_64)).unwrap();
        std::fs::write(person.at(ICON_64).join("inside"), "the person's").unwrap();
    }
    theirs
}

#[test]
fn a_link_or_a_folder_where_a_kept_icon_goes_refuses_the_reinstall_and_both_stay() {
    for as_link in [true, false] {
        let person = Person::new();
        person.stand_in.publish(appimage("0.1.13"), None);
        person.ok(&["vendor-apps", "install", "t3-code"]);
        let entry_before = std::fs::read_to_string(person.at(ENTRY)).unwrap();
        let theirs = persons_own_at_icon(&person, as_link);
        person.stand_in.publish(appimage("0.1.14"), None);
        let out = person.fails(&["vendor-apps", "install", "t3-code"]);
        let now = if as_link { "a link" } else { "a folder" };
        assert!(
            out.contains(&format!("t3-code.png is {now} now, not the file this app put there")),
            "{as_link}: {out}"
        );
        if as_link {
            assert_eq!(std::fs::read_link(person.at(ICON_64)).unwrap(), theirs);
        } else {
            assert_eq!(
                std::fs::read_to_string(person.at(ICON_64).join("inside")).unwrap(),
                "the person's"
            );
        }
        assert_eq!(std::fs::read_to_string(&theirs).unwrap(), "the person's");
        assert_eq!(std::fs::read_to_string(person.at(ENTRY)).unwrap(), entry_before);
        assert!(
            person
                .ok(&["vendor-apps", "list"])
                .contains("t3-code  installed (0.1.13)"),
            "{as_link}"
        );
    }
}

#[test]
fn remove_leaves_a_link_of_the_person_s_at_a_launcher_place() {
    let person = Person::new();
    person.stand_in.publish(appimage("0.1.13"), None);
    person.ok(&["vendor-apps", "install", "t3-code"]);
    let theirs = persons_own_at_icon(&person, true);
    person.ok(&["vendor-apps", "remove", "t3-code"]);
    assert_eq!(std::fs::read_link(person.at(ICON_64)).unwrap(), theirs);
    assert_eq!(std::fs::read_to_string(&theirs).unwrap(), "the person's");
    assert!(!person.at(ENTRY).exists());
}

#[test]
fn ghostty_installs_as_a_terminal_without_running_the_image_or_reading_its_filesystem() {
    let person = Person::new();
    let recipe = include_str!("../../../recipes/ghostty.toml")
        .replace("[origin]", &format!("[origin]\napi = \"{}\"", person.stand_in.api()));
    std::fs::write(person.root.join("shipped/ghostty.toml"), recipe).unwrap();
    let asset = format!("Ghostty-0.1.13-{}.AppImage", std::env::consts::ARCH);
    let publish = |payload: &[u8]| {
        person.stand_in.publish_asset(
            "pkgforge-dev/ghostty-appimage",
            &asset,
            image_with_payload(payload),
            None,
        );
    };
    let kept = person.at(".local/share/crowbaros/apps/ghostty/ghostty.AppImage");
    let launcher = person.at(".local/share/applications/ghostty.desktop");
    let install = ["vendor-apps", "install", "ghostty"];
    let png = include_bytes!("../../../recipes/ghostty.png");
    let source = person.root.join("shipped/ghostty.png");
    let icon = person.at(".local/share/icons/hicolor/256x256/apps/ghostty.png");
    std::fs::write(&source, png).unwrap();
    publish(b"invalid");
    assert!(!person.run(&install).status.success());
    assert!(!kept.exists() && !launcher.exists());
    publish(b"DWARFS\x02\x05");
    std::fs::write(&source, b"invalid").unwrap();
    assert!(Person::said(&person.run(&install)).contains("square PNG"));
    assert!(!kept.exists() && !launcher.exists() && !icon.exists());
    std::fs::write(&source, png).unwrap();
    assert!(person.ok(&install).contains("and 1 icon in"));
    assert_eq!(std::fs::read(&icon).unwrap(), png);
    let entry = std::fs::read_to_string(&launcher).unwrap();
    assert!(entry.contains("\nIcon=ghostty\n"));
    assert!(entry.contains("\nStartupWMClass=com.mitchellh.ghostty\n"));
    assert!(entry.contains("Name=Ghostty\n"));
    assert!(entry.contains("Categories=System;TerminalEmulator;\n"));
    assert!(entry.contains(&format!("\nExec={}\n", kept.display())));
    assert!(
        person
            .ok(&["vendor-apps", "list"])
            .contains("ghostty  installed (v0.1.13)")
    );
    assert!(person.ok(&["vendor-apps", "update"]).contains("ghostty is up to date"));
    person.ok(&["vendor-apps", "remove", "ghostty"]);
    assert!(!icon.exists());
    assert!(source.is_file());
    assert!(!kept.exists() && !launcher.exists());
}
