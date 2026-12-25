// SPDX-License-Identifier: MIT
use crowbar_actions::software::InstalledSizes;
pub use crowbar_actions::software::{SoftwarePackage, SoftwareSearchHit as SearchHit, TransactionPreview as Preview};
pub use crowbar_actions::vendor_apps::{
    PACKAGES_VENDOR_APPS_LINK, VendorAppCheckItem, VendorAppCheckResult, VendorAppCheckStatus, VendorAppDetails,
    VendorAppList, VendorAppSummary,
};
use crowbar_actions::{ErrorKind, root_helper, software};
use std::{
    fs,
    os::unix::fs::symlink,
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
    fn dry_run(&self) -> software::DryRun<'_> {
        match self {
            Self::Install(name) => software::DryRun::Install(name),
            Self::Remove(name) => software::DryRun::Remove(name),
            Self::Updates => software::DryRun::Updates,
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
            Self::Updates => "System updates".into(),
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

fn without_package(db: &str, package: &str) -> Result<String, String> {
    let xml = parse_database(db)?;
    let entry = package_dictionary(&xml)?
        .children()
        .filter(|n| n.has_tag_name("key") && n.text() == Some(package))
        .find_map(|key| {
            let value = key.next_sibling_element()?;
            Some(key.range().start..value.range().end)
        })
        .ok_or_else(|| format!("Missing {package} in the XBPS database"))?;
    Ok([&db[..entry.start], &db[entry.end..]].concat())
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

const PREVIEW_ROOT_PARENT: &str = "/var/tmp";

fn root_with_database(parent: &Path, db: &str) -> std::io::Result<tempfile::TempDir> {
    let root = tempfile::Builder::new()
        .prefix("crowbaros-software-")
        .tempdir_in(parent)?;
    let inside = |path: &str| root.path().join(path.trim_start_matches('/'));
    let make_parent = |path: &Path| path.parent().map_or(Ok(()), fs::create_dir_all);
    let database = inside(software::PACKAGE_DATABASE);
    make_parent(&database)?;
    fs::write(database, db)?;
    for folder in software::XBPS_CONFIG_FOLDERS {
        let link = inside(folder);
        make_parent(&link)?;
        symlink(folder, link)?;
    }
    Ok(root)
}

pub fn preview(op: &Operation) -> Result<Preview, String> {
    preview_with(
        op,
        Path::new(software::PACKAGE_DATABASE),
        Path::new(PREVIEW_ROOT_PARENT),
        |(tool, args)| output(tool, &args),
    )
}

fn preview_with(
    op: &Operation,
    database: &Path,
    root_parent: &Path,
    run: impl Fn((&str, Vec<&str>)) -> Result<String, String>,
) -> Result<Preview, String> {
    let dry_run = op.dry_run();
    dry_run.validate().map_err(|e| e.message)?;
    let index_missing = dry_run.reads_indexes_from_disk() && software::needs_index().map_err(|e| e.message)?;
    let mut text = run(dry_run.command(index_missing).map_err(|e| e.message)?)?;
    let db = fs::read_to_string(database).map_err(|e| format!("Reading installed sizes: {e}"))?;
    if *op == Operation::Updates && software::holds_updates_back(&text) {
        let folder = root_with_database(root_parent, &without_package(&db, software::XBPS_PACKAGE)?)
            .map_err(|e| format!("Preparing the preview in {}: {e}", root_parent.display()))?;
        let root = folder.path().to_string_lossy();
        let rest = software::DryRun::UpdatesInRoot(&root)
            .command(false)
            .map_err(|e| e.message)?;
        text = software::join_update_dry_runs(&text, &run(rest)?);
    }
    software::summarize_dry_run(&text, &installed_sizes(&db)?).map_err(|e| e.message)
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

    fn summarize(text: &str, installed: &InstalledSizes) -> Result<Preview, String> {
        software::summarize_dry_run(text, installed).map_err(|e| e.message)
    }

    #[test]
    fn search_and_details_use_crowbar_actions_for_results_older_versions_empty_and_missing() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::Builder::new().prefix("cb-sw-tx-").tempdir().unwrap();
        let script = dir.path().join("fake-xbps-query.sh");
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
        )
        .unwrap();
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();

        let rows = search_with(&script, "a-lib").unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].name, "a-lib");
        assert_eq!(rows[0].installed_version.as_deref(), Some("1_1"));
        assert_eq!(rows[1].description, "Tool");

        assert!(search_with(&script, "nothing").unwrap().is_empty());

        let pkg = details_with(&script, &rows[0]).unwrap();
        assert_eq!(pkg.version, "2_1");
        assert_eq!(pkg.installed_version.as_deref(), Some("1_1"));
        assert_eq!(format_details(&pkg), "Installed size 200KB   ·   License MIT");

        let newer = details_with(&script, &rows[2]).unwrap();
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

    fn database_of(packages: &[(&str, &str)]) -> String {
        let entries: String = packages
            .iter()
            .map(|(name, version)| {
                format!(
                    "\t<key>{name}</key>\n\t<dict>\n\t\t<key>pkgver</key>\n\t\t<string>{name}-{version}</string>\n\t\t<key>installed_size</key>\n\t\t<integer>10</integer>\n\t</dict>\n"
                )
            })
            .collect();
        format!("<plist version=\"1.0\">\n<dict>\n{entries}</dict>\n</plist>\n")
    }

    struct StandInXbps {
        repository: &'static str,
        asked: std::cell::RefCell<Vec<Vec<String>>>,
    }

    impl StandInXbps {
        fn new(repository: &'static str) -> Self {
            Self {
                repository,
                asked: std::cell::RefCell::default(),
            }
        }

        fn updates(&self, database: &str) -> String {
            let installed = installed_sizes(database).unwrap();
            let rows = |wanted: &[&str]| -> String {
                self.repository
                    .lines()
                    .filter_map(|line| line.split_once(" : "))
                    .filter(|(with, row)| {
                        let id = row.split_whitespace().next().unwrap();
                        let (name, _) = software::split_preview_package_identifier(id).unwrap();
                        let changes = match installed.get(name) {
                            Some((now, _)) => now != id || row.ends_with(" remove"),
                            None => row.ends_with(" install"),
                        };
                        changes && wanted.contains(with)
                    })
                    .map(|(_, row)| format!("{row} noarch https://example.org 12 5\n"))
                    .collect()
            };
            if installed.get("xbps").is_some_and(|(id, _)| id == "xbps-1.0_1") {
                rows(&["xbps", "xbps and rest"])
            } else {
                rows(&["rest", "xbps and rest"])
            }
        }

        fn run(&self, system: &Path, tool: &str, args: &[&str]) -> Result<String, String> {
            assert_eq!(tool, "/usr/bin/xbps-install");
            self.asked
                .borrow_mut()
                .push(args.iter().map(ToString::to_string).collect());
            match args {
                ["-M", "-u", "-n"] => Ok(self.updates(&fs::read_to_string(system).unwrap())),
                ["-M", "-u", "-n", "-r", root] => {
                    let root = Path::new(root);
                    for folder in ["etc/xbps.d", "usr/share/xbps.d"] {
                        assert_eq!(fs::read_link(root.join(folder)).unwrap(), Path::new("/").join(folder));
                    }
                    Ok(self.updates(&fs::read_to_string(root.join("var/db/xbps/pkgdb-0.38.plist")).unwrap()))
                }
                _ => panic!("unexpected {args:?}"),
            }
        }
    }

    fn changed_packages(text: &str) -> std::collections::BTreeSet<String> {
        text.lines()
            .map(|row| row.split_whitespace().next().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn an_update_preview_names_every_package_xbps_holds_back_until_its_own_update() {
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("pkgdb.plist");
        let before = [
            ("base-thing", "1.0_1"),
            ("libxbps", "1.0_1"),
            ("old-name", "1.0_1"),
            ("renamer", "1.0_1"),
            ("tool", "1.0_1"),
            ("xbps", "1.0_1"),
        ];
        fs::write(&database, database_of(&before)).unwrap();
        let xbps = StandInXbps::new(
            "xbps and rest : libxbps-2.0_1 update\n\
             xbps and rest : xbps-dep-1.0_1 install\n\
             xbps : xbps-2.0_1 update\n\
             rest : xbps-2.0_1 install\n\
             xbps and rest : base-thing-2.0_1 update\n\
             rest : old-name-1.0_1 remove\n\
             rest : renamer-2.0_1 update\n\
             rest : brand-new-1.0_1 install\n\
             rest : tool-2.0_1 update\n",
        );
        let plan = preview_with(&Operation::Updates, &database, dir.path(), |(tool, args)| {
            xbps.run(&database, tool, &args)
        })
        .unwrap();
        assert_eq!(
            plan.rows,
            [
                "update   libxbps-1.0_1 → libxbps-2.0_1",
                "install   xbps-dep-1.0_1",
                "update   xbps-1.0_1 → xbps-2.0_1",
                "update   base-thing-1.0_1 → base-thing-2.0_1",
                "remove   old-name-1.0_1",
                "update   renamer-1.0_1 → renamer-2.0_1",
                "install   brand-new-1.0_1",
                "update   tool-1.0_1 → tool-2.0_1",
            ]
        );
        assert_eq!((plan.download, plan.disk_change), (7 * 5, 5 * 2 + 2 * 12 - 12));

        let first = xbps.updates(&database_of(&before));
        let after_first = [
            ("base-thing", "2.0_1"),
            ("libxbps", "2.0_1"),
            ("old-name", "1.0_1"),
            ("renamer", "1.0_1"),
            ("tool", "1.0_1"),
            ("xbps", "2.0_1"),
            ("xbps-dep", "1.0_1"),
        ];
        let second = xbps.updates(&database_of(&after_first));
        let result = &changed_packages(&first) | &changed_packages(&second);
        let previewed = plan
            .rows
            .iter()
            .map(|row| row.rsplit(' ').next().unwrap().to_owned())
            .collect();
        assert_eq!(result, previewed);

        assert_eq!(xbps.asked.borrow().len(), 2);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn an_update_preview_with_xbps_current_or_on_hold_asks_once() {
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("pkgdb.plist");
        fs::write(&database, database_of(&[("tool", "1.0_1"), ("xbps", "2.0_1")])).unwrap();
        for (repository, rows) in [
            ("rest : tool-2.0_1 update\n", vec!["update   tool-1.0_1 → tool-2.0_1"]),
            ("rest : xbps-3.0_1 hold\n", vec!["hold   xbps-3.0_1"]),
            ("", vec![]),
        ] {
            let xbps = StandInXbps::new(repository);
            let plan = preview_with(&Operation::Updates, &database, dir.path(), |(tool, args)| {
                xbps.run(&database, tool, &args)
            })
            .unwrap();
            assert_eq!(plan.rows, rows);
            assert_eq!(*xbps.asked.borrow(), [["-M", "-u", "-n"]]);
        }
    }

    #[test]
    fn a_database_loses_only_the_named_package() {
        let whole = [("libxbps", "1.0_1"), ("xbps", "1.0_1"), ("xbps-triggers", "1.0_1")];
        let left = without_package(&database_of(&whole), "xbps").unwrap();
        assert_eq!(
            installed_sizes(&left).unwrap(),
            installed_sizes(&database_of(&[whole[0], whole[2]])).unwrap()
        );
        assert_eq!(
            without_package(&left, "xbps").unwrap_err(),
            "Missing xbps in the XBPS database"
        );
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
