// SPDX-License-Identifier: MIT
use crowbar_actions::software::InstalledSizes;
pub use crowbar_actions::software::{SoftwarePackage, SoftwareSearchHit as SearchHit, TransactionPreview as Preview};
pub use crowbar_actions::vendor_apps::{
    PACKAGES_VENDOR_APPS_LINK, VendorAppCheckItem, VendorAppCheckResult, VendorAppCheckStatus, VendorAppDetails,
    VendorAppList, VendorAppSummary, VendorAppUpdateItem,
};
use crowbar_actions::{ErrorKind, root_helper, software};
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    Install(String),
    Remove(String),
}

impl Operation {
    fn dry_run(&self) -> software::DryRun<'_> {
        match self {
            Self::Install(name) => software::DryRun::Install(name),
            Self::Remove(name) => software::DryRun::Remove(name),
        }
    }

    fn validate(&self) -> Result<(), String> {
        self.dry_run().validate().map_err(|e| e.message)
    }

    #[cfg(test)]
    fn dry_run_command(&self) -> Result<(&'static str, Vec<&str>), String> {
        self.dry_run().command(false).map_err(|e| e.message)
    }

    pub fn title(&self) -> String {
        match self {
            Self::Install(name) => format!("Install {name}"),
            Self::Remove(name) => format!("Remove {name}"),
        }
    }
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
    if !out.status.success() || software::has_xbps_stderr_error(&err) {
        let diagnostic = if err.trim().is_empty() {
            String::from_utf8_lossy(&out.stdout)
        } else {
            err
        };
        return Err(format!("{program} ({})\n{}", out.status, diagnostic.trim()));
    }
    String::from_utf8(out.stdout).map_err(|_| format!("{program} returned invalid text"))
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

fn exact_version(hit: &SearchHit) -> String {
    format!("{}-{}", hit.name, hit.version)
}

pub fn details(hit: &SearchHit) -> Result<SoftwarePackage, String> {
    software::show(&exact_version(hit)).map_err(|e| e.message)
}

#[cfg(test)]
fn details_with(xbps_query: &Path, hit: &SearchHit) -> Result<SoftwarePackage, String> {
    software::show_with(xbps_query, &exact_version(hit)).map_err(|e| e.message)
}

pub fn format_details(pkg: &SoftwarePackage) -> String {
    format!(
        "Installed size {}   ·   License {}",
        pkg.installed_size.as_deref().unwrap_or("Unavailable"),
        pkg.license.as_deref().unwrap_or("Unavailable"),
    )
}

fn parse_database(db: &str) -> Result<roxmltree::Document<'_>, String> {
    roxmltree::Document::parse_with_options(
        db,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        },
    )
    .map_err(|e| format!("Reading XBPS database: {e}"))
}

fn package_dictionary<'a, 'input>(xml: &'a roxmltree::Document<'input>) -> Result<roxmltree::Node<'a, 'input>, String> {
    xml.root_element()
        .first_element_child()
        .filter(|n| n.has_tag_name("dict"))
        .ok_or_else(|| "Missing XBPS database dictionary".into())
}

fn installed_sizes(db: &str) -> Result<InstalledSizes, String> {
    let xml = parse_database(db)?;
    let dict = package_dictionary(&xml)?;
    let mut sizes = InstalledSizes::new();
    for item in dict.children().filter(|n| n.has_tag_name("dict")) {
        let get = |key: &str| {
            item.children()
                .find(|n| n.has_tag_name("key") && n.text() == Some(key))?
                .next_sibling_element()?
                .text()
        };
        if let (Some(id), Some(size)) = (get("pkgver"), get("installed_size")) {
            sizes.insert(
                software::split_preview_package_identifier(id)
                    .map_err(|e| e.message)?
                    .0
                    .to_owned(),
                (id.to_owned(), size.parse().map_err(|_| "Invalid installed size")?),
            );
        }
    }
    Ok(sizes)
}

pub fn preview(op: &Operation) -> Result<Preview, String> {
    let dry_run = op.dry_run();
    dry_run.validate().map_err(|e| e.message)?;
    let index_missing = dry_run.reads_indexes_from_disk() && software::needs_index().map_err(|e| e.message)?;
    let (tool, args) = dry_run.command(index_missing).map_err(|e| e.message)?;
    let text = output(tool, &args)?;
    let database = Path::new(software::PACKAGE_DATABASE);
    let db = fs::read_to_string(database).map_err(|e| format!("Reading installed sizes: {e}"))?;
    software::summarize_dry_run(&text, &installed_sizes(&db)?).map_err(|e| e.message)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VendorOperation {
    Install(String),
    Update(String),
    Remove(String),
}

impl VendorOperation {
    /// What the operation is called, with the app's own name from `title_of`.
    pub fn title(&self, title_of: impl Fn(&str) -> String) -> String {
        match self {
            Self::Install(name) => format!("Install {}", title_of(name)),
            Self::Update(name) => format!("Update {}", title_of(name)),
            Self::Remove(name) => format!("Remove {}", title_of(name)),
        }
    }
}

pub fn vendor_list() -> Result<VendorAppList, String> {
    crowbar_vendor_apps::list().map_err(|e| e.message)
}

/// Looks up which installed vendor apps have a newer release, installing nothing.
pub fn vendor_check() -> Result<VendorAppCheckResult, String> {
    crowbar_vendor_apps::check(&[]).map_err(|e| e.message)
}

pub fn vendor_show(name: &str) -> Result<VendorAppDetails, String> {
    crowbar_vendor_apps::show(name).map_err(|e| e.message)
}

/// Carries out a vendor-app install, update, or remove through `crowbar-vendor-apps`,
/// streaming live progress (and any root-helper output for `[root]` recipes)
/// into `progress`.
/// Carries out `op` on a vendor app, and answers how an update went for each
/// app it was of.
pub fn vendor_execute(
    op: &VendorOperation,
    progress: impl FnMut(&str) + Send,
) -> Result<Vec<VendorAppUpdateItem>, String> {
    vendor_execute_at(&root_helper::default_socket_path(), op, progress)
}

/// Same as [`vendor_execute`] targeting an explicit root helper socket path (for tests).
pub fn vendor_execute_at(
    socket: &Path,
    op: &VendorOperation,
    mut progress: impl FnMut(&str) + Send,
) -> Result<Vec<VendorAppUpdateItem>, String> {
    let went = match op {
        VendorOperation::Install(name) => {
            crowbar_vendor_apps::install_at(socket, name, |_, chunk| progress(chunk)).map(|_| Vec::new())
        }
        VendorOperation::Update(name) => {
            crowbar_vendor_apps::update_at(socket, std::slice::from_ref(name), |_, chunk| progress(chunk))
                .map(|went| went.results)
        }
        VendorOperation::Remove(name) => {
            crowbar_vendor_apps::remove_at(socket, name, |_, chunk| progress(chunk)).map(|_| Vec::new())
        }
    };
    went.map_err(|e| match e.kind {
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
        Operation::Install(name) => software::install_at(
            socket,
            &crowbar_vendor_apps::Engine,
            std::slice::from_ref(name),
            None,
            |_, chunk| {
                progress(chunk);
            },
        ),
        Operation::Remove(name) => software::remove_at(
            socket,
            &crowbar_vendor_apps::Engine,
            std::slice::from_ref(name),
            |_, chunk| {
                progress(chunk);
            },
        ),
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
    use crowbar_ipc::frames::FramedStream;
    use crowbar_ipc::root_helper::{
        MAX_REQUEST_FRAME, OutputStream, PROTOCOL_VERSION, RootAct, RootReply, RootRequest,
    };
    use serde_json::{Value, json};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    fn summarize(text: &str, installed: &InstalledSizes) -> Result<Preview, String> {
        software::summarize_dry_run(text, installed).map_err(|e| e.message)
    }

    fn write_program(path: &Path, text: &str) {
        fs::write(path, text).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        let until = Instant::now() + Duration::from_secs(20);
        while let Err(e) = Command::new(path).stdout(Stdio::null()).status() {
            let is_held_by_a_fork = e.kind() == std::io::ErrorKind::ExecutableFileBusy;
            assert!(is_held_by_a_fork && Instant::now() < until, "{}: {e}", path.display());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn search_and_details_use_crowbar_actions_for_results_older_versions_empty_and_missing() {
        let dir = tempfile::Builder::new().prefix("cb-sw-tx-").tempdir().unwrap();
        let script = dir.path().join("fake-xbps-query.sh");
        write_program(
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
        echo "[-] a-lib-3_1    New library"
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
      a-lib|a-lib-2_1)
        echo "pkgname: a-lib"
        echo "pkgver: a-lib-2_1"
        echo "short_desc: My library"
        echo "installed_size: 200KB"
        echo "license: MIT"
        ;;
      a-lib-3_1)
        echo "pkgname: a-lib"
        echo "pkgver: a-lib-3_1"
        echo "short_desc: New library"
        ;;
      unp-2.0~pre9_1)
        echo "pkgname: unp"
        echo "pkgver: unp-2.0~pre9_1"
        echo "short_desc: Unpack almost anything"
        echo "installed_size: 44KB"
        echo "license: GPL-2.0-only"
        ;;
      halfrem-1_1)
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
        );

        let rows = search_with(&script, "a-lib").unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].name, "a-lib");
        assert_eq!(rows[0].installed_version.as_deref(), Some("1_1"));
        assert_eq!(rows[2].description, "Tool");

        assert!(search_with(&script, "nothing").unwrap().is_empty());

        let pkg = details_with(&script, &rows[0]).unwrap();
        assert_eq!(pkg.version, "2_1");
        assert_eq!(pkg.installed_version.as_deref(), Some("1_1"));
        assert_eq!(format_details(&pkg), "Installed size 200KB   ·   License MIT");

        let newer = details_with(&script, &rows[1]).unwrap();
        assert_eq!(newer.version, "3_1");
        assert_eq!(newer.description, "New library");
        assert_eq!(newer.installed_version.as_deref(), Some("1_1"));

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
            app: None,
            other_apps: Vec::new(),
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
            app: None,
            other_apps: Vec::new(),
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
    fn the_database_gives_each_package_with_a_size_and_refuses_what_it_cannot_read() {
        let sizes = installed_sizes(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple Computer//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>tool</key>
	<dict>
		<key>installed_size</key>
		<integer>100</integer>
		<key>pkgver</key>
		<string>tool-1_1</string>
	</dict>
	<key>font-util</key>
	<dict>
		<key>pkgver</key>
		<string>font-util-1.4.1_1</string>
		<key>installed_size</key>
		<integer>7</integer>
	</dict>
	<key>meta</key>
	<dict>
		<key>pkgver</key>
		<string>meta-1_1</string>
	</dict>
</dict>
</plist>"#,
        )
        .unwrap();
        assert_eq!(
            sizes,
            InstalledSizes::from([
                ("tool".to_owned(), ("tool-1_1".to_owned(), 100)),
                ("font-util".to_owned(), ("font-util-1.4.1_1".to_owned(), 7)),
            ])
        );
        for (db, message) in [
            ("<plist><array/></plist>", "Missing XBPS database dictionary"),
            ("<plist/>", "Missing XBPS database dictionary"),
            (
                "<plist><dict><key>a</key><dict><key>pkgver</key><string>a-1</string><key>installed_size</key><integer>big</integer></dict></dict></plist>",
                "Invalid installed size",
            ),
            (
                "<plist><dict><key>a</key><dict><key>pkgver</key><string>a</string><key>installed_size</key><integer>1</integer></dict></dict></plist>",
                "Invalid XBPS package identifier: a",
            ),
        ] {
            assert_eq!(installed_sizes(db).unwrap_err(), message, "{db:?}");
        }
        let unreadable = installed_sizes("not xml").unwrap_err();
        assert!(unreadable.starts_with("Reading XBPS database: "), "{unreadable}");
    }

    #[test]
    fn check_output_treats_xbps_stderr_error_markers_as_failures() {
        use std::os::unix::process::ExitStatusExt;
        for (stderr, is_err) in [
            ("", false),
            ("warning: benign notice\n", false),
            ("ERROR: failed to open repository: Input/output error", true),
            ("ERROR:", true),
            ("  ERROR: indented\n", false),
            ("prefix ERROR: mid-line\n", false),
            ("ok line\nERROR: second line\n", true),
            ("[*] Updating repository\nmirror failed to fetch index\n", true),
            ("Failed to fetch (capitalized)\n", false),
        ] {
            let out = std::process::Output {
                status: std::process::ExitStatus::from_raw(0),
                stdout: b"ok".to_vec(),
                stderr: stderr.as_bytes().to_vec(),
            };
            let res = check_output("xbps-install", out);
            assert_eq!(res.is_err(), is_err, "stderr={stderr:?}, res={res:?}");
            if let Err(message) = res {
                assert!(message.contains(stderr.trim()), "{message}");
            }
        }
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
            Operation::Remove("test-thing".into()).dry_run_command().unwrap(),
            ("/usr/bin/xbps-remove", vec!["-n", "--", "test-thing"])
        );
        assert_eq!(
            Operation::Install("libc++".into()).dry_run_command().unwrap(),
            ("/usr/bin/xbps-install", vec!["-n", "--", "libc++"])
        );
    }

    fn answers_one_act(sock: &Path, act: &'static str, name: &'static str, says: &'static str) -> JoinHandle<()> {
        let _ = fs::remove_file(sock);
        let listener = UnixListener::bind(sock).unwrap();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
            framed.handshake_before(PROTOCOL_VERSION, deadline).unwrap();
            let req: RootRequest = framed.read_frame_before(deadline).unwrap();
            assert_eq!(
                req,
                RootRequest::Act {
                    act: RootAct::Action {
                        thing: "software".into(),
                        act: act.into(),
                        args: json!({ "packages": [name] }),
                    },
                    thread_id: None,
                }
            );
            let said = RootReply::Output {
                stream: OutputStream::Stdout,
                text: says.into(),
            };
            let result = json!({ "action": act, "packages": [name], "exit_code": 0 });
            framed.write_frame_before(&said, deadline).unwrap();
            framed.write_frame_before(&RootReply::Ok { result }, deadline).unwrap();
        })
    }

    const ACTS_AT: &str = "SOFTWARE_ACTS_ON_NSS_AT";
    const ACTS: &str = "SOFTWARE_ACTS_ON_NSS";

    #[test]
    fn a_process_that_acts_on_nss() {
        let Some(sock) = std::env::var_os(ACTS_AT) else {
            return;
        };
        let act = match std::env::var(ACTS).unwrap().as_str() {
            "install" => Operation::Install,
            _ => Operation::Remove,
        };
        let mut log = String::new();
        execute_at(Path::new(&sock), &act("nss".into()), |chunk| log.push_str(chunk)).unwrap();
        assert_eq!(log, "XBPS says so\n");
    }

    #[test]
    fn a_package_installed_or_removed_here_is_no_longer_noted_as_an_app_s() {
        for (act, installed) in [
            ("install", "ii nspr-4_1 Runtime\nii nss-3_1 Keys"),
            ("remove", "ii nspr-4_1 Runtime"),
        ] {
            leaves_the_note_of_an_app(act, installed);
        }
    }

    fn leaves_the_note_of_an_app(act: &'static str, installed: &str) {
        let dir = tempfile::Builder::new().prefix("cb-sw-rm-").tempdir().unwrap();
        let apps = dir.path().join(".local/share/crowbaros/apps");
        fs::create_dir_all(&apps).unwrap();
        fs::write(apps.join(".packages.json"), r#"{"needy": ["nspr", "nss"]}"#).unwrap();
        let query = dir.path().join("xbps-query");
        write_program(&query, &format!("#!/bin/sh\necho '{installed}'\n"));
        let sock = dir.path().join("rh");
        let server = answers_one_act(&sock, act, "nss", "XBPS says so\n");
        let acted = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "transactions::tests::a_process_that_acts_on_nss"])
            .env_clear()
            .env("HOME", dir.path())
            .env("PATH", format!("{}:/usr/bin:/bin", dir.path().display()))
            .env("CROWBAR_XBPS_QUERY", &query)
            .env(ACTS_AT, &sock)
            .env(ACTS, act)
            .status()
            .unwrap();
        assert!(acted.success());
        server.join().unwrap();
        let noted: Value = serde_json::from_slice(&fs::read(apps.join(".packages.json")).unwrap()).unwrap();
        assert_eq!(noted, json!({ "needy": ["nspr"] }));
    }

    #[test]
    fn vendor_operation_titles_and_delegation_work() {
        let title = |name: &str| format!("<{name}>");
        for (operation, said) in [
            (VendorOperation::Install("claude-code".into()), "Install <claude-code>"),
            (VendorOperation::Update("codex".into()), "Update <codex>"),
            (VendorOperation::Remove("t3-code".into()), "Remove <t3-code>"),
        ] {
            assert_eq!(operation.title(title), said);
        }

        let sock = PathBuf::from("/tmp/cb-sw-va-unused.sock");
        let err = vendor_execute_at(&sock, &VendorOperation::Install("../bad".into()), |_| {}).unwrap_err();
        assert!(err.contains("is not an app's name"), "{err}");
    }
}
