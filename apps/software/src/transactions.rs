// SPDX-License-Identifier: MIT
pub use crowbar_actions::software::{SoftwarePackage, SoftwareSearchHit as SearchHit};
pub use crowbar_actions::vendor_apps::{VendorAppDetails, VendorAppList, VendorAppSummary};
use crowbar_actions::{ErrorKind, root_helper, software};
use std::{
    collections::HashMap,
    fs,
    path::Path,
    process::{Command, Stdio},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    Install(String),
    Remove(String),
    Updates,
}

impl Operation {
    fn validate(&self) -> Result<(), String> {
        match self {
            Self::Install(name) | Self::Remove(name) if !valid_name(name) => Err("Invalid package name".into()),
            _ => Ok(()),
        }
    }

    fn dry_run_command(&self) -> Result<(&'static str, Vec<&str>), String> {
        self.validate()?;
        Ok(match self {
            Self::Install(name) => ("/usr/bin/xbps-install", vec!["-n", "--", name.as_str()]),
            Self::Remove(name) => ("/usr/bin/xbps-remove", vec!["-R", "-n", "--", name.as_str()]),
            // -M fetches indexes in memory so unprivileged dry runs work with a read-only system index.
            Self::Updates => ("/usr/bin/xbps-install", vec!["-M", "-u", "-n"]),
        })
    }

    pub fn title(&self) -> String {
        match self {
            Self::Install(name) => format!("Install {name}"),
            Self::Remove(name) => format!("Remove {name}"),
            Self::Updates => "System updates".into(),
        }
    }
}

fn valid_name(name: &str) -> bool {
    name.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

fn output(program: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    check_output(program, out)
}

fn check_output(program: &str, out: std::process::Output) -> Result<String, String> {
    let err = String::from_utf8_lossy(&out.stderr);
    // Some XBPS operations return success after reporting an unusable mirror.
    if !out.status.success()
        || err
            .lines()
            .any(|l| l.starts_with("ERROR:") || l.contains("failed to fetch"))
    {
        let diagnostic = if err.trim().is_empty() {
            String::from_utf8_lossy(&out.stdout)
        } else {
            err
        };
        return Err(format!("{program} ({})\n{}", out.status, diagnostic.trim()));
    }
    String::from_utf8(out.stdout).map_err(|_| format!("{program} returned invalid text"))
}

fn split_id(id: &str) -> Result<(&str, &str), String> {
    software::split_package_identifier(id, valid_name).ok_or_else(|| format!("Invalid XBPS package identifier: {id}"))
}

pub fn search(query: &str) -> Result<Vec<SearchHit>, String> {
    software::search(query, None)
        .map(|res| res.packages)
        .map_err(|e| e.message)
}

#[cfg(test)]
fn search_with(xbps_query: &Path, query: &str) -> Result<Vec<SearchHit>, String> {
    software::search_with(xbps_query, query, None)
        .map(|res| res.packages)
        .map_err(|e| e.message)
}

pub fn details(hit: &SearchHit) -> Result<SoftwarePackage, String> {
    software::show(&hit.name).map_err(|e| e.message)
}

#[cfg(test)]
fn details_with(xbps_query: &Path, hit: &SearchHit) -> Result<SoftwarePackage, String> {
    software::show_with(xbps_query, &hit.name).map_err(|e| e.message)
}

pub fn format_details(pkg: &SoftwarePackage) -> String {
    format!(
        "Installed size {}   ·   License {}",
        pkg.installed_size.as_deref().unwrap_or("Unavailable"),
        pkg.license.as_deref().unwrap_or("Unavailable"),
    )
}

#[derive(Debug, PartialEq)]
pub struct Preview {
    pub rows: Vec<String>,
    pub download: u128,
    pub disk_change: i128,
}

fn installed_sizes(db: &str) -> Result<HashMap<String, (String, u64)>, String> {
    let xml = roxmltree::Document::parse_with_options(
        db,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        },
    )
    .map_err(|e| format!("Reading XBPS database: {e}"))?;
    let dict = xml
        .root_element()
        .first_element_child()
        .filter(|n| n.has_tag_name("dict"))
        .ok_or("Missing XBPS database dictionary")?;
    let mut sizes = HashMap::new();
    for item in dict.children().filter(|n| n.has_tag_name("dict")) {
        let get = |key: &str| {
            item.children()
                .find(|n| n.has_tag_name("key") && n.text() == Some(key))?
                .next_sibling_element()?
                .text()
        };
        if let (Some(id), Some(size)) = (get("pkgver"), get("installed_size")) {
            sizes.insert(
                split_id(id)?.0.to_owned(),
                (id.to_owned(), size.parse().map_err(|_| "Invalid installed size")?),
            );
        }
    }
    Ok(sizes)
}

fn summarize(text: &str, installed: &HashMap<String, (String, u64)>) -> Result<Preview, String> {
    let mut plan = Preview {
        rows: Vec::new(),
        download: 0,
        disk_change: 0,
    };
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        // -M announces remote index downloads on stdout before the dry run.
        if line.starts_with("[*] Updating repository ") {
            continue;
        }
        let columns: Vec<_> = line.split_whitespace().collect();
        let [id, action, _arch, repo, size, archive] = columns.as_slice() else {
            return Err(format!("Unexpected XBPS transaction row: {line}"));
        };
        let size = size.parse::<u64>().map_err(|_| "Invalid installed size")?;
        let archive = archive.parse::<u64>().map_err(|_| "Invalid download size")?;
        // A local repository supplies its archive without a network transfer.
        let remote_bytes = if repo.contains("://") { u128::from(archive) } else { 0 };
        let (name, _) = split_id(id)?;
        let mut label = format!("{action}   {id}");
        match *action {
            "install" => {
                plan.disk_change += i128::from(size);
                plan.download += remote_bytes;
            }
            "update" | "reinstall" | "downgrade" => {
                let (old_id, old_size) = installed
                    .get(name)
                    .ok_or_else(|| format!("Installed size unavailable for {name}. Refresh the preview."))?;
                plan.disk_change += i128::from(size) - i128::from(*old_size);
                plan.download += remote_bytes;
                label = format!("{action}   {old_id} → {id}");
            }
            "remove" => plan.disk_change -= i128::from(size),
            "configure" | "hold" => (),
            other => return Err(format!("Unknown XBPS transaction action: {other}")),
        }
        plan.rows.push(label);
    }
    Ok(plan)
}

pub fn preview(op: &Operation) -> Result<Preview, String> {
    let (tool, mut args) = op.dry_run_command()?;
    if matches!(op, Operation::Install(_)) && software::needs_index().map_err(|e| e.message)? {
        args.insert(0, "-M");
    }
    let text = output(tool, &args)?;
    let db =
        fs::read_to_string("/var/db/xbps/pkgdb-0.38.plist").map_err(|e| format!("Reading installed sizes: {e}"))?;
    summarize(&text, &installed_sizes(&db)?)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VendorOperation {
    Install(String),
    Update(String),
    UpdateAll,
    Remove(String),
}

impl VendorOperation {
    pub fn title(&self) -> String {
        match self {
            Self::Install(name) => format!("Install {name}"),
            Self::Update(name) => format!("Update {name}"),
            Self::UpdateAll => "Update vendor apps".into(),
            Self::Remove(name) => format!("Remove {name}"),
        }
    }
}

pub fn vendor_list() -> Result<VendorAppList, String> {
    crowbar_vendor_apps::list().map_err(|e| e.message)
}

pub fn vendor_show(name: &str) -> Result<VendorAppDetails, String> {
    crowbar_vendor_apps::show(name).map_err(|e| e.message)
}

/// Carries out a vendor-app install, update, or remove through `crowbar-vendor-apps`,
/// streaming live progress (and any root-helper output for `[root]` recipes)
/// into `progress`.
pub fn vendor_execute(op: &VendorOperation, progress: impl FnMut(&str)) -> Result<(), String> {
    vendor_execute_at(&root_helper::default_socket_path(), op, progress)
}

/// Same as [`vendor_execute`] targeting an explicit root helper socket path (for tests).
pub fn vendor_execute_at(socket: &Path, op: &VendorOperation, mut progress: impl FnMut(&str)) -> Result<(), String> {
    let err = match op {
        VendorOperation::Install(name) => {
            crowbar_vendor_apps::install_at(socket, name, |_, chunk| progress(chunk)).map(|_| ())
        }
        VendorOperation::Update(name) => {
            crowbar_vendor_apps::update_at(socket, std::slice::from_ref(name), |_, chunk| progress(chunk)).map(|_| ())
        }
        VendorOperation::UpdateAll => {
            crowbar_vendor_apps::update_at(socket, &[], |_, chunk| progress(chunk)).map(|_| ())
        }
        VendorOperation::Remove(name) => {
            crowbar_vendor_apps::remove_at(socket, name, |_, chunk| progress(chunk)).map(|_| ())
        }
    };
    err.map_err(|e| match e.kind {
        ErrorKind::PermissionDenied => e.message,
        ErrorKind::Unavailable => format!("Vendor app action unavailable: {}", e.message),
        _ => e.message,
    })
}

/// Executes a package transaction through `crowbar-actions` and Base's root
/// helper behind Fulcrum's ask (no password, no terminal), streaming
/// live XBPS output directly into `progress`.
pub fn execute(op: &Operation, progress: impl FnMut(&str)) -> Result<(), String> {
    execute_at(&root_helper::default_socket_path(), op, progress)
}

/// Same as [`execute`] targeting an explicit root helper socket path (for tests).
pub fn execute_at(socket: &Path, op: &Operation, mut progress: impl FnMut(&str)) -> Result<(), String> {
    op.validate()?;
    let res = match op {
        Operation::Install(name) => software::install_at(socket, std::slice::from_ref(name), None, |_, chunk| {
            progress(chunk);
        }),
        Operation::Remove(name) => software::remove_at(socket, std::slice::from_ref(name), |_, chunk| {
            progress(chunk);
        }),
        Operation::Updates => software::update_at(socket, |_, chunk| {
            progress(chunk);
        }),
    };
    res.map(|_| ()).map_err(|err| match err.kind {
        ErrorKind::PermissionDenied => err.message,
        ErrorKind::Unavailable => format!("Root helper unavailable: {}", err.message),
        _ => err.message,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("cb-sw-tx-{}-{label}-{id}", std::process::id()));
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

    #[test]
    fn an_identifier_splits_at_its_last_hyphen_into_a_name_of_any_length_and_a_version() {
        let long = format!("{}-1.0_1", "a".repeat(129));
        for (id, split) in [
            ("ripgrep-14.1.1_1", Some(("ripgrep", "14.1.1_1"))),
            ("font-util-1.4.1_1", Some(("font-util", "1.4.1_1"))),
            ("foo-1.0-rc1", Some(("foo-1.0", "rc1"))),
            ("gtk+3-3.24.43_1", Some(("gtk+3", "3.24.43_1"))),
            (long.as_str(), Some((&long[..129], "1.0_1"))),
            ("ripgrep", None),
            ("", None),
            ("-1.0", None),
            ("ripgrep-", None),
            ("-", None),
            ("-ripgrep-1.0", None),
            ("rip grep-1.0", None),
            ("rip/grep-1.0", None),
            ("ripgr\u{e9}p-1.0", None),
        ] {
            assert_eq!(
                split_id(id),
                split.ok_or(format!("Invalid XBPS package identifier: {id}")),
                "{id:?}"
            );
        }
    }

    #[test]
    fn search_and_details_use_crowbar_actions_for_results_older_versions_empty_and_missing() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new("search-details");
        let script = dir.0.join("fake-xbps-query.sh");
        fs::write(
            &script,
            r#"#!/bin/sh
set -eu
case "${1:-}" in
  -L) echo "14809 https://repo.example.org/current (RSA signed)" ;;
  -Rs)
    [ "${2:-}" = "--" ] || exit 1
    case "${3:-}" in
      a-lib)
        echo "[-] a-lib-2_1    My library"
        echo "[*] bin-1_1      Tool"
        ;;
      unp)
        echo "[-] unp-2.0~pre9_1 Unpack almost anything"
        ;;
      halfrem)
        echo "[*] halfrem-1_1    Half-removed tool"
        ;;
      nothing) ;;
    esac
    ;;
  -l)
    echo "ii a-lib-1_1 My library"
    echo "ii bin-1_1 Tool"
    echo "hr halfrem-1_1 Half-removed tool"
    ;;
  -R)
    [ "${2:-}" = "--" ] || exit 1
    case "${3:-}" in
      a-lib)
        echo "pkgname: a-lib"
        echo "pkgver: a-lib-2_1"
        echo "short_desc: My library"
        echo "installed_size: 200KB"
        echo "license: MIT"
        ;;
      unp)
        echo "pkgname: unp"
        echo "pkgver: unp-2.0~pre9_1"
        echo "short_desc: Unpack almost anything"
        echo "installed_size: 44KB"
        echo "license: GPL-2.0-only"
        ;;
      halfrem)
        echo "pkgname: halfrem"
        echo "pkgver: halfrem-1_1"
        echo "short_desc: Half-removed tool"
        echo "installed_size: 12KB"
        echo "license: MIT"
        ;;
      *) exit 2 ;;
    esac
    ;;
  --)
    case "${2:-}" in
      a-lib)
        echo "pkgname: a-lib"
        echo "pkgver: a-lib-1_1"
        echo "state: installed"
        ;;
      halfrem)
        echo "pkgname: halfrem"
        echo "pkgver: halfrem-1_1"
        echo "state: half-removed"
        ;;
      *) exit 2 ;;
    esac
    ;;
  *) exit 1 ;;
esac
"#,
        )
        .unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();

        let rows = search_with(&script, "a-lib").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "a-lib");
        assert_eq!(rows[0].installed_version.as_deref(), Some("1_1"));
        assert_eq!(rows[1].description, "Tool");

        assert!(search_with(&script, "nothing").unwrap().is_empty());

        let pkg = details_with(&script, &rows[0]).unwrap();
        assert_eq!(pkg.installed_version.as_deref(), Some("1_1"));
        assert_eq!(format_details(&pkg), "Installed size 200KB   ·   License MIT");

        let unp_rows = search_with(&script, "unp").unwrap();
        assert_eq!(unp_rows.len(), 1);
        assert_eq!(unp_rows[0].version, "2.0~pre9_1");
        let unp_pkg = details_with(&script, &unp_rows[0]).unwrap();
        assert_eq!(unp_pkg.version, "2.0~pre9_1");
        assert_eq!(
            format_details(&unp_pkg),
            "Installed size 44KB   ·   License GPL-2.0-only"
        );

        let halfrem_rows = search_with(&script, "halfrem").unwrap();
        assert_eq!(halfrem_rows.len(), 1);
        assert!(!halfrem_rows[0].installed);
        assert_eq!(halfrem_rows[0].installed_version, None);
        let halfrem_pkg = details_with(&script, &halfrem_rows[0]).unwrap();
        assert!(!halfrem_pkg.installed);
        assert_eq!(halfrem_pkg.installed_version, None);

        let missing_hit = SearchHit {
            name: "missing".into(),
            version: "1_1".into(),
            description: String::new(),
            installed: false,
            installed_version: None,
        };
        assert!(details_with(&script, &missing_hit).is_err());

        let missing_meta = SoftwarePackage {
            name: "x".into(),
            version: "1_1".into(),
            description: String::new(),
            installed: false,
            installed_version: None,
            installed_size: None,
            download_size: None,
            license: None,
            homepage: None,
            repository: None,
            architecture: None,
        };
        assert_eq!(
            format_details(&missing_meta),
            "Installed size Unavailable   ·   License Unavailable"
        );
    }
    #[test]
    fn preview_accounts_for_the_prior_version_and_excludes_removed_archives() {
        let db = r#"<plist><dict><key>tool</key><dict><key>pkgver</key><string>tool-1_1</string><key>installed_size</key><integer>100</integer></dict></dict></plist>"#;
        let sizes = installed_sizes(db).unwrap();
        let plan = summarize(
            "tool-2_1 update x86_64 https://example.org 120 80\nlib-1_1 install noarch /local 12 4\nold-1_1 remove noarch repo 40 8",
            &sizes,
        )
        .unwrap();
        assert_eq!((plan.download, plan.disk_change), (80, -8));
        assert!(plan.rows[0].contains("tool-1_1 → tool-2_1"));
        for row in [
            "malformed",
            "tool-2_1 surprise x86_64 repo 4 1",
            "other-1_1 update noarch repo 12 4",
        ] {
            assert!(summarize(row, &sizes).is_err());
        }
    }
    #[test]
    fn unreachable_repository_with_zero_exit_is_an_error() {
        use std::os::unix::process::ExitStatusExt;
        let out = std::process::Output {
            status: std::process::ExitStatus::from_raw(0),
            stdout: vec![],
            stderr: b"ERROR: failed to open repository: Input/output error".to_vec(),
        };
        assert!(
            check_output("xbps-install", out)
                .unwrap_err()
                .contains("failed to open repository")
        );
    }

    #[test]
    fn only_valid_package_names_reach_a_dry_run_or_the_root_helper() {
        let sock = PathBuf::from("/tmp/cb-sw-invalid-name-unused.sock");
        for name in ["--repository", "./tool", "-y", "a b", ""] {
            for op in [Operation::Install(name.into()), Operation::Remove(name.into())] {
                assert_eq!(op.dry_run_command().unwrap_err(), "Invalid package name");
                assert_eq!(execute_at(&sock, &op, |_| {}).unwrap_err(), "Invalid package name");
            }
        }
    }

    #[test]
    fn each_operation_builds_its_dry_run_command() {
        assert_eq!(
            Operation::Updates.dry_run_command().unwrap(),
            ("/usr/bin/xbps-install", vec!["-M", "-u", "-n"])
        );
        assert_eq!(
            Operation::Remove("test-thing".into()).dry_run_command().unwrap(),
            ("/usr/bin/xbps-remove", vec!["-R", "-n", "--", "test-thing"])
        );
        assert_eq!(
            Operation::Install("libc++".into()).dry_run_command().unwrap(),
            ("/usr/bin/xbps-install", vec!["-n", "--", "libc++"])
        );
    }

    #[test]
    fn execute_at_calls_root_helper_and_streams_output_without_terminal() {
        use crowbar_ipc::frames::{self, FramedStream};
        use crowbar_ipc::root_helper::{
            MAX_REQUEST_FRAME, OutputStream, PROTOCOL_VERSION, RootAct, RootReply, RootRequest,
        };
        use std::os::unix::net::UnixListener;
        use std::path::PathBuf;
        use std::time::{Duration, Instant};

        let sock = PathBuf::from("/tmp").join(format!("cb-sw-exec-{}.sock", std::process::id()));
        let _ = fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();

        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
            let hello = framed.read_frame_bytes_before(deadline).unwrap();
            assert!(frames::states_version(&hello, PROTOCOL_VERSION));
            framed
                .write_frame_before(&serde_json::json!({ "version": PROTOCOL_VERSION }), deadline)
                .unwrap();
            let req: RootRequest = framed.read_frame_before(deadline).unwrap();
            assert_eq!(
                req,
                RootRequest::Act {
                    act: RootAct::Action {
                        thing: "software".into(),
                        act: "install".into(),
                        args: serde_json::json!({ "packages": ["tree"] }),
                    },
                    thread_id: None,
                }
            );
            framed
                .write_frame_before(
                    &RootReply::Output {
                        stream: OutputStream::Stdout,
                        text: "Unpacking tree...\n".into(),
                    },
                    deadline,
                )
                .unwrap();
            framed
                .write_frame_before(
                    &RootReply::Ok {
                        result: serde_json::json!({
                            "action": "install",
                            "packages": ["tree"],
                            "exit_code": 0
                        }),
                    },
                    deadline,
                )
                .unwrap();
        });

        let mut log = String::new();
        execute_at(&sock, &Operation::Install("tree".into()), |chunk| log.push_str(chunk)).unwrap();
        server.join().unwrap();
        let _ = fs::remove_file(&sock);
        assert_eq!(log, "Unpacking tree...\n");
    }

    #[test]
    fn vendor_operation_titles_and_delegation_work() {
        assert_eq!(
            VendorOperation::Install("claude-code".into()).title(),
            "Install claude-code"
        );
        assert_eq!(VendorOperation::Update("codex".into()).title(), "Update codex");
        assert_eq!(VendorOperation::UpdateAll.title(), "Update vendor apps");
        assert_eq!(VendorOperation::Remove("t3-code".into()).title(), "Remove t3-code");

        let sock = PathBuf::from("/tmp/cb-sw-va-unused.sock");
        let err = vendor_execute_at(&sock, &VendorOperation::Install("../bad".into()), |_| {}).unwrap_err();
        assert!(err.contains("is not an app's name"), "{err}");
    }
}
