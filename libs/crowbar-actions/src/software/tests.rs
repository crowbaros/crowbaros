use super::*;
use crate::dispatch::tests::NoVendorApps;
use crate::error::ErrorKind;
use crate::test_scripts::write_script;
use crate::vendor_apps::catalog::void_apps;
use proptest::prelude::*;
use serde_json::json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

struct TempSocket(PathBuf);

impl TempSocket {
    fn new(label: &str) -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = PathBuf::from("/tmp").join(format!("cb-act-sw-{}-{label}-{id}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Self(path)
    }
}

impl Drop for TempSocket {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn an_identifier_splits_at_its_last_hyphen_when_the_rule_it_is_given_takes_the_name() {
    let long = format!("{}-1.0_1", "a".repeat(129));
    let longest = format!("{}-1.0_1", "a".repeat(128));
    for (id, split) in [
        ("ripgrep-14.1.1_1", Some(("ripgrep", "14.1.1_1"))),
        ("font-util-1.4.1_1", Some(("font-util", "1.4.1_1"))),
        ("foo-1.0-rc1", Some(("foo-1.0", "rc1"))),
        ("gtk+3-3.24.43_1", Some(("gtk+3", "3.24.43_1"))),
        (longest.as_str(), Some((&longest[..128], "1.0_1"))),
        (long.as_str(), None),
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
            split_package_identifier(id, is_valid_xbps_package_name),
            split,
            "{id:?}"
        );
        match (xbps::split_pkgver(id), split) {
            (Ok(parts), Some(expected)) => assert_eq!(parts, expected, "{id:?}"),
            (Err(error), None) => {
                assert_eq!(error.kind, ErrorKind::CorruptState, "{id:?}");
                assert_eq!(error.message, format!("Invalid XBPS package identifier: '{id}'."));
            }
            (got, expected) => panic!("{id:?}: {got:?}, expected {expected:?}"),
        }
    }
    assert_eq!(
        split_package_identifier(&long, |name| name.len() == 129),
        Some((&long[..129], "1.0_1"))
    );
    assert_eq!(split_package_identifier("a-", |_| true), None);
    assert_eq!(split_package_identifier("-1", |_| true), Some(("", "1")));
}

#[test]
fn rejects_invalid_package_names_locally() {
    let missing = TempSocket::new("invalid");
    let err = install_at(&missing.0, &NoVendorApps, &["--repository".into()], |_, _| {}).unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);
    let err = remove_at(&missing.0, &NoVendorApps, &[], |_, _| {}).unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);
}

fn write_fake_xbps_query(dir: &Path, script_body: &str) -> PathBuf {
    let script = dir.join(format!("fake-xbps-query-{}.sh", unique()));
    write_script(&script, &format!("#!/bin/sh\nset -eu\n{script_body}\n"));
    script
}

fn unique() -> usize {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    SEQ.fetch_add(1, Ordering::Relaxed)
}

#[test]
fn a_fake_script_runs_while_other_threads_start_programs() {
    let dir = temp_dir();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let spawners: Vec<_> = (0..4)
        .map(|_| {
            let stop = stop.clone();
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let _ = Command::new("/bin/true").status();
                }
            })
        })
        .collect();
    let failures: Vec<String> = (0..300)
        .filter_map(|_| {
            let script = write_fake_xbps_query(dir.path(), "exit 0");
            Command::new(&script).status().err().map(|e| e.to_string())
        })
        .collect();
    stop.store(true, Ordering::Relaxed);
    for spawner in spawners {
        spawner.join().unwrap();
    }
    assert!(
        failures.is_empty(),
        "{} of 300 runs failed: {:?}",
        failures.len(),
        failures.first()
    );
}

fn temp_dir() -> tempfile::TempDir {
    tempfile::Builder::new().prefix("cb-act-sw-dir-").tempdir().unwrap()
}

#[test]
fn parse_repos_need_index_detects_missing_indexes_and_empty_config() {
    assert!(!parse_repos_need_index("14809 https://repo-default.voidlinux.org/current (RSA signed)\n").unwrap());
    assert!(
        parse_repos_need_index(
            "14809 https://repo-default.voidlinux.org/current (RSA signed)\n\
             -1 https://repo-default.voidlinux.org/current/nonfree (RSA signed)\n"
        )
        .unwrap()
    );
    assert_eq!(
        parse_repos_need_index("   \n\t").unwrap_err().kind,
        ErrorKind::Unavailable
    );
}

#[test]
fn parse_search_handles_installed_available_empty_and_malformed_lines() {
    let installed = HashMap::from([("a-lib".into(), "1_1".into()), ("ripgrep".into(), "16.0.0_1".into())]);
    let hits = parse_search(
        "[*] Updating repository `https://repo-default.voidlinux.org/current/x86_64-repodata' ...\n\
         [*] ripgrep-16.0.0_1      Fast search tool\n\
         [-] a-lib-2_1             My library\n\
         [*] halfrem-1_1           Half-removed entry\n\
         [-] tree-2.3.2_1          Recursive directory listing\n",
        &installed,
    )
    .unwrap();
    assert_eq!(hits.len(), 4);
    assert_eq!(
        hits[0],
        SoftwareSearchHit {
            name: "ripgrep".into(),
            version: "16.0.0_1".into(),
            description: "Fast search tool".into(),
            installed: true,
            installed_version: Some("16.0.0_1".into()),
            app: None,
            other_apps: Vec::new(),
        }
    );
    assert_eq!(
        hits[1],
        SoftwareSearchHit {
            name: "a-lib".into(),
            version: "2_1".into(),
            description: "My library".into(),
            installed: true,
            installed_version: Some("1_1".into()),
            app: None,
            other_apps: Vec::new(),
        }
    );
    assert_eq!(
        hits[2],
        SoftwareSearchHit {
            name: "halfrem".into(),
            version: "1_1".into(),
            description: "Half-removed entry".into(),
            installed: false,
            installed_version: None,
            app: None,
            other_apps: Vec::new(),
        }
    );
    assert_eq!(
        hits[3],
        SoftwareSearchHit {
            name: "tree".into(),
            version: "2.3.2_1".into(),
            description: "Recursive directory listing".into(),
            installed: false,
            installed_version: None,
            app: None,
            other_apps: Vec::new(),
        }
    );

    assert!(parse_search("", &installed).unwrap().is_empty());
    assert!(
        parse_search(
            "[*] Updating repository `https://example.org/x86_64-repodata' ...\n",
            &installed
        )
        .unwrap()
        .is_empty()
    );
    for bad in ["incomplete", "[!] bad-1_1 desc", "[-] broken_pkgver desc"] {
        assert_eq!(
            parse_search(bad, &installed).unwrap_err().kind,
            ErrorKind::CorruptState,
            "bad search line: {bad:?}"
        );
    }
}

#[test]
fn parse_show_reads_metadata_skips_indented_lists_and_rejects_corrupt_output() {
    let full = "\
[*] Updating repository `https://repo-default.voidlinux.org/current/x86_64-repodata' ...
architecture: x86_64
changelog: https://codeberg.org/dnkl/foot/raw/branch/master/CHANGELOG.md
conf_files:
\t/etc/xdg/foot/foot.ini
filename-sha256: abc362
filename-size: 361KB
homepage: https://codeberg.org/dnkl/foot
installed_size: 975KB
license: MIT
maintainer: Andrew J. Hesford <ajh@sideband.org>
pkgname: foot
pkgver: foot-1.28.0_1
provides:
\tcmd:foot-1.28.0_1
\tcmd:footclient-1.28.0_1
repository: https://repo-default.voidlinux.org/current
run_depends:
\tfoot-terminfo>=1.28.0_1
\tfont:monospace>=0
short_desc: Fast terminal emulator: Wayland native
sourcepkg: foot
";
    let pkg = parse_show(full).unwrap();
    assert_eq!(
        pkg,
        SoftwarePackage {
            name: "foot".into(),
            version: "1.28.0_1".into(),
            description: "Fast terminal emulator: Wayland native".into(),
            installed: false,
            installed_version: None,
            installed_size: Some("975KB".into()),
            download_size: Some("361KB".into()),
            license: Some("MIT".into()),
            homepage: Some("https://codeberg.org/dnkl/foot".into()),
            repository: Some("https://repo-default.voidlinux.org/current".into()),
            architecture: Some("x86_64".into()),
            incomplete: false,
            app: None,
            other_apps: Vec::new(),
        }
    );

    let minimal = "pkgname: tiny\npkgver: tiny-1.0_1\n";
    let min_pkg = parse_show(minimal).unwrap();
    assert_eq!(min_pkg.name, "tiny");
    assert_eq!(min_pkg.version, "1.0_1");
    assert_eq!(min_pkg.description, "");
    assert_eq!(min_pkg.homepage, None);
    assert_eq!(min_pkg.installed_size, None);

    for bad in [
        "",
        "pkgname: foo\n",
        "pkgname: other\npkgver: foo-1_1\n",
        "pkgver: badpkgver\n",
        "pkgver: foo-1_1\ngarbage without colon\n",
    ] {
        assert_eq!(
            parse_show(bad).unwrap_err().kind,
            ErrorKind::CorruptState,
            "bad show output: {bad:?}"
        );
    }
}

#[test]
fn search_with_handles_indexes_limits_empty_results_and_errors() {
    let dir = temp_dir();
    let log = dir.path().join("calls.log");
    let script = write_fake_xbps_query(
        dir.path(),
        &format!(
            r#"
echo "$*" >> "{log}"
case "${{1:-}}" in
  -L)
echo "14809 https://repo.example.org/current (RSA signed)"
;;
  -Rs)
if [ "${{2:-}}" != "--" ]; then
  echo "ERROR: expected -- separator" >&2
  exit 1
fi
q="${{3:-}}"
case "$q" in
  ripgrep)
    echo "[*] ripgrep-16.0.0_1      Fast search tool"
    echo "[-] ripgrep-all-0.10.10_1 Search PDFs and archives"
    ;;
  halfrem)
    echo "[*] halfrem-1_1           Half-removed package"
    ;;
  -dash)
    echo "[-] dash-pkg-1.0_1        Handles leading dash"
    ;;
  many)
    echo "[*] alpha-1_1 First"
    echo "[-] beta-2_1  Second"
    echo "[-] gamma-3_1 Third"
    ;;
  nothing|é*)
    ;;
esac
;;
  -l)
echo "ii ripgrep-16.0.0_1 Fast search tool"
echo "ii alpha-0.9_1      First older"
echo "hr halfrem-1_1      Half-removed package"
;;
  *)
echo "unexpected args: $*" >&2
exit 1
;;
esac
"#,
            log = log.display()
        ),
    );

    let res = search_with(&script, "ripgrep", None).unwrap();
    assert_eq!(res.query, "ripgrep");
    assert_eq!(res.total, 2);
    assert!(!res.truncated);
    assert!(res.packages[0].installed);
    assert_eq!(res.packages[0].installed_version.as_deref(), Some("16.0.0_1"));
    assert!(!res.packages[1].installed);

    let halfrem = search_with(&script, "halfrem", None).unwrap();
    assert_eq!(halfrem.total, 1);
    assert!(!halfrem.packages[0].installed);
    assert_eq!(halfrem.packages[0].installed_version, None);

    let dash = search_with(&script, "-dash", None).unwrap();
    assert_eq!(dash.total, 1);
    assert_eq!(dash.packages[0].name, "dash-pkg");

    let empty = search_with(&script, "nothing", None).unwrap();
    assert!(empty.packages.is_empty());
    assert_eq!(empty.total, 0);
    assert!(!empty.truncated);

    assert!(search_with(&script, &"é".repeat(MAX_QUERY_CHARS), None).is_ok());

    let limited = search_with(&script, "many", Some(2)).unwrap();
    assert_eq!(limited.total, 3);
    assert!(limited.truncated);
    assert_eq!(limited.packages.len(), 2);
    assert_eq!(limited.packages[0].installed_version.as_deref(), Some("0.9_1"));

    let log_before = std::fs::read_to_string(&log).unwrap();
    assert_eq!(
        search_with(&script, "a\nb", None).unwrap_err().kind,
        ErrorKind::InvalidInput
    );
    assert_eq!(
        search_with(&script, &"é".repeat(MAX_QUERY_CHARS + 1), None)
            .unwrap_err()
            .kind,
        ErrorKind::InvalidInput
    );
    assert_eq!(
        search_with(&script, "ripgrep", Some(0)).unwrap_err().kind,
        ErrorKind::InvalidInput
    );
    assert_eq!(
        search_with(&script, "ripgrep", Some(MAX_SEARCH_LIMIT + 1))
            .unwrap_err()
            .kind,
        ErrorKind::InvalidInput
    );
    assert_eq!(std::fs::read_to_string(&log).unwrap(), log_before);

    assert_eq!(
        search_with(&dir.path().join("no-such-xbps-query"), "ripgrep", None)
            .unwrap_err()
            .kind,
        ErrorKind::Unavailable
    );
}

#[test]
fn a_package_is_found_by_the_name_of_an_app_in_it_and_comes_first() {
    let dir = temp_dir();
    let log = dir.path().join("calls.log");
    let script = write_fake_xbps_query(
        dir.path(),
        &format!(
            r#"
echo "$*" >> "{log}"
case "$1 ${{3:-}}" in
  "-L ") echo "14809 https://repo.example.org/current (RSA signed)" ;;
  "-l ") echo "ii calibre-9.1_1 Ebook management" ;;
  "-Rs viewer")
echo "[-] aview-1_1 ASCII art viewer"
echo "[-] zathura-1_1 Document viewer"
;;
  "-Rs Zathura") echo "[-] zathura-1_1 Document viewer" ;;
  "-Rs Fuse")
echo "[-] diffuse-1_1 Merging tool"
echo "[-] fuse-2.9.9_1 Filesystem in Userspace"
echo "[-] fuse-emulator-1_1 Spectrum emulator"
;;
  "-Rs ")
echo "[-] aview-1_1 ASCII art viewer"
echo "[*] calibre-9.1_1 Ebook management"
echo "[-] krita-6_1 Painting program"
echo "[-] zathura-1_1 Document viewer"
;;
  *) echo "unexpected args: $*" >&2; exit 1 ;;
esac
"#,
            log = log.display()
        ),
    );
    let row = |package: &str, entry: &str, name: &str| {
        json!({"package": package, "entry": format!("{entry}.desktop"), "name": name, "line": "A line",
               "categories": ["Office"], "icon": format!("{entry}.png")})
    };
    let list = |rows: &[serde_json::Value]| {
        std::fs::write(
            dir.path().join("apps.json"),
            json!({"schema": 1, "apps": rows}).to_string(),
        )
        .unwrap();
        void_apps::read(dir.path())
    };
    let zathura = row("zathura", "org.pwmt.zathura", "Zathura Viewer");
    let apps = list(&[
        row("calibre", "calibre-ebook-viewer", "E-book viewer"),
        row("calibre", "calibre-gui", "Calibre"),
        row("krita", "org.kde.krita", "Krita"),
        row("gone", "gone", "Gone Viewer"),
        zathura.clone(),
    ]);
    let names =
        |found: &SoftwareSearchResult| -> Vec<String> { found.packages.iter().map(|hit| hit.name.clone()).collect() };

    let found = xbps::search_among(&script, &apps, "viewer", None).unwrap();
    assert_eq!(names(&found), ["zathura", "calibre", "aview"]);
    assert_eq!((found.total, found.truncated), (3, false));
    let calibre = &found.packages[1];
    assert_eq!(calibre.installed_version.as_deref(), Some("9.1_1"));
    assert_eq!(calibre.app.as_ref().unwrap().name, "Calibre");
    assert_eq!(
        calibre.app.as_ref().unwrap().icon,
        Some(dir.path().join("icons/calibre-gui.png"))
    );
    assert_eq!(calibre.other_apps, ["E-book viewer"]);
    assert_eq!((&found.packages[2].app, found.packages[2].other_apps.len()), (&None, 0));

    let limited = xbps::search_among(&script, &apps, "viewer", Some(2)).unwrap();
    assert_eq!(names(&limited), ["zathura", "calibre"]);
    assert_eq!((limited.total, limited.truncated), (3, true));

    let every = xbps::search_among(&script, &apps, "", None).unwrap();
    assert_eq!(names(&every), ["aview", "calibre", "krita", "zathura"]);
    assert_eq!(every.packages[2].app.as_ref().unwrap().name, "Krita");

    let named_so = list(&[zathura.clone(), row("calibre", "calibre", "Viewer")]);
    let found = xbps::search_among(&script, &named_so, "viewer", None).unwrap();
    assert_eq!(names(&found), ["calibre", "zathura", "aview"]);
    let named_so = list(&[row("krita", "krita", "Zathura Painter")]);
    let found = xbps::search_among(&script, &named_so, "Zathura", None).unwrap();
    assert_eq!(names(&found), ["zathura", "krita"]);
    let named_so = list(&[
        row("diffuse", "diffuse", "Diffuse"),
        row("fuse-emulator", "fuse", "Fuse"),
    ]);
    let found = xbps::search_among(&script, &named_so, "Fuse", None).unwrap();
    assert_eq!(names(&found), ["fuse", "fuse-emulator", "diffuse"]);
    let found = xbps::search_among(&script, &named_so, "Fuse", Some(1)).unwrap();
    assert_eq!((names(&found), found.total), (vec!["fuse".to_string()], 3));

    let collection = list(&[
        row("krita", "one", "Viewer One"),
        row("krita", "another", "Another Viewer"),
    ]);
    let found = xbps::search_among(&script, &collection, "viewer", None).unwrap();
    assert_eq!((names(&found)[0].as_str(), &found.packages[0].app), ("krita", &None));
    assert_eq!(found.packages[0].other_apps, ["Viewer One", "Another Viewer"]);

    std::fs::write(&log, "").unwrap();
    let found = xbps::search_among(&script, &list(&[zathura]), "viewer", None).unwrap();
    assert_eq!(names(&found), ["zathura", "aview"]);
    let calls = std::fs::read_to_string(&log).unwrap();
    assert_eq!(calls.matches("-Rs").count(), 1, "{calls}");

    let unnamed = xbps::search_among(&script, &void_apps::VoidApps::default(), "viewer", None).unwrap();
    assert_eq!(names(&unnamed), ["aview", "zathura"]);
    assert!(unnamed.packages.iter().all(|hit| hit.app.is_none()));
}

#[test]
fn search_with_uses_memory_sync_for_unindexed_repo_and_flags_mirror_errors() {
    let dir = temp_dir();
    let script = write_fake_xbps_query(
        dir.path(),
        r#"
case "${1:-}" in
  -L) echo "-1 https://repo.example.org/current" ;;
  -MRs)
if [ "${3:-}" = "mirrorerr" ]; then
  echo "ERROR: failed to fetch repodata" >&2
  exit 0
fi
echo "[-] tree-2.3.2_1 Recursive directory listing"
;;
  -Rs)
echo "expected -MRs when -L reports -1" >&2
exit 1
;;
  -l) ;;
  *) exit 1 ;;
esac
"#,
    );
    let ok = search_with(&script, "tree", None).unwrap();
    assert_eq!(ok.total, 1);
    assert_eq!(ok.packages[0].name, "tree");

    let err = search_with(&script, "mirrorerr", None).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Unavailable);
    assert!(err.message.contains("failed to fetch"), "{}", err.message);
}

#[test]
fn a_missing_local_repository_can_be_silent() {
    let dir = temp_dir();
    let script = write_fake_xbps_query(
        dir.path(),
        r#"
case "$1" in
  -L) printf '%s\n' '-1 /media/repo (RSA maybe-signed)' '1 https://repo.example.org' ;;
  -l) ;;
  -MRs) echo '[-] tree-2_1 Recursive directory listing' ;;
  -MR) [ "$3" = tree ] || exit 2; echo 'pkgver: tree-2_1' ;;
  --) exit 2 ;;
  *) exit 1 ;;
esac
"#,
    );
    assert!(search_with(&script, "tree", None).unwrap().incomplete);
    assert!(show_with(&script, "tree").unwrap().incomplete);
    assert_eq!(show_with(&script, "absent").unwrap_err().kind, ErrorKind::Unavailable);
}

#[test]
fn an_unreachable_repository_does_not_hide_other_query_errors() {
    let dir = temp_dir();
    let script = write_fake_xbps_query(
        dir.path(),
        r#"
case "$1" in
  -L) printf '%s\n' '1 https://repo.example.org' '-1 https://away.example.org' ;;
  -l) ;;
  -MRs|-MR)
    echo 'ERROR: failed to open repository: https://away.example.org: I/O error' >&2
    case "$3" in
      down|offline) exit 95 ;;
      local)
        echo 'Certificate verification failed for /CN=away.example.org' >&2
        echo 'SSL_connect returned 1' >&2
        exit 2 ;;
      damaged) echo 'ERROR: database unreadable' >&2; exit 2 ;;
      broken) echo 'invalid data'; exit 0 ;;
      fetch) echo 'failed to fetch repodata' >&2 ;;
      other) echo 'ERROR: database unreadable' >&2 ;;
      failed) exit 1 ;;
    esac
    case "$1" in
      -MRs) echo '[-] tree-2_1 Recursive directory listing' ;;
      -MR) echo 'pkgver: tree-2_1' ;;
    esac ;;
  --)
    [ "$2" = down ] && exit 2
    printf 'pkgver: %s-1_1\nstate: installed\n' "$2" ;;
  *) exit 1 ;;
esac
"#,
    );
    for package in ["local", "offline"] {
        let installed = show_with(&script, package).unwrap();
        assert!(installed.installed && installed.incomplete);
    }
    for (query, expected) in [
        ("down", ErrorKind::Unavailable),
        ("damaged", ErrorKind::Unavailable),
        ("broken", ErrorKind::CorruptState),
        ("fetch", ErrorKind::Unavailable),
        ("other", ErrorKind::Unavailable),
        ("failed", ErrorKind::Unavailable),
    ] {
        assert_eq!(search_with(&script, query, None).unwrap_err().kind, expected, "{query}");
        assert_eq!(show_with(&script, query).unwrap_err().kind, expected, "{query}");
    }
}

#[test]
fn show_with_handles_installed_older_available_local_only_missing_and_errors() {
    let dir = temp_dir();
    let log = dir.path().join("show.log");
    let script = write_fake_xbps_query(
        dir.path(),
        &format!(
            r#"
echo "$*" >> "{log}"
case "${{1:-}}" in
  -L)
echo "14809 https://repo.example.org/current (RSA signed)"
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
  a-lib-2_1)
    echo "pkgname: a-lib"
    echo "pkgver: a-lib-2_1"
    echo "short_desc: Library"
    echo "installed_size: 200KB"
    echo "filename-size: 50KB"
    echo "license: BSD-2-Clause"
    ;;
  tree)
    echo "pkgname: tree"
    echo "pkgver: tree-2.3.2_1"
    echo "short_desc: Recursive directory listing"
    echo "installed_size: 114KB"
    echo "filename-size: 48KB"
    echo "license: GPL-2.0-or-later"
    ;;
  unp|unp-2.0~pre9_1)
    echo "pkgname: unp"
    echo "pkgver: unp-2.0~pre9_1"
    echo "short_desc: Unpack almost anything"
    echo "installed_size: 44KB"
    echo "filename-size: 16KB"
    echo "license: GPL-2.0-only"
    ;;
  halfrem-repo)
    echo "pkgname: halfrem-repo"
    echo "pkgver: halfrem-repo-1.0_1"
    echo "short_desc: Available after partial removal"
    ;;
  unpacked-repo)
    echo "pkgname: unpacked-repo"
    echo "pkgver: unpacked-repo-1.0_1"
    echo "short_desc: Unpacked but not configured"
    ;;
  broken-repo)
    echo "pkgname: broken-repo"
    echo "pkgver: broken-repo-1.0_1"
    echo "short_desc: Broken state in pkgdb"
    ;;
  notinst-repo)
    echo "pkgname: notinst-repo"
    echo "pkgver: notinst-repo-1.0_1"
    echo "short_desc: Not installed entry in pkgdb"
    ;;
  mirror-fail)
    echo "ERROR: failed to open repository: connection reset" >&2
    exit 2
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
  a-lib)
    echo "pkgname: a-lib"
    echo "pkgver: a-lib-1_1"
    echo "state: installed"
    ;;
  local-only)
    echo "pkgname: local-only"
    echo "pkgver: local-only-1.0_1"
    echo "short_desc: Locally built package"
    echo "installed_size: 10KB"
    echo "state: installed"
    ;;
  halfrem-repo)
    echo "pkgname: halfrem-repo"
    echo "pkgver: halfrem-repo-1.0_1"
    echo "state: half-removed"
    ;;
  unpacked-repo)
    echo "pkgname: unpacked-repo"
    echo "pkgver: unpacked-repo-1.0_1"
    echo "state: unpacked"
    ;;
  broken-repo)
    echo "pkgname: broken-repo"
    echo "pkgver: broken-repo-1.0_1"
    echo "state: broken"
    ;;
  notinst-repo)
    echo "pkgname: notinst-repo"
    echo "pkgver: notinst-repo-1.0_1"
    echo "state: not-installed"
    ;;
  halfrem-only)
    echo "pkgname: halfrem-only"
    echo "pkgver: halfrem-only-1.0_1"
    echo "state: half-removed"
    ;;
  notinst-only)
    echo "pkgname: notinst-only"
    echo "pkgver: notinst-only-1.0_1"
    echo "state: not-installed"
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
            log = log.display()
        ),
    );

    let rg = show_with(&script, "ripgrep").unwrap();
    assert!(rg.installed);
    assert_eq!(rg.version, "16.0.0_1");
    assert_eq!(rg.installed_version.as_deref(), Some("16.0.0_1"));
    assert_eq!(rg.installed_size.as_deref(), Some("5388KB"));
    assert_eq!(rg.download_size.as_deref(), Some("1692KB"));
    assert_eq!(rg.license.as_deref(), Some("MIT"));

    let alib = show_with(&script, "a-lib-2_1").unwrap();
    assert_eq!(alib.name, "a-lib");
    assert_eq!(alib.version, "2_1");
    assert!(alib.installed);
    assert_eq!(alib.installed_version.as_deref(), Some("1_1"));

    let unp = show_with(&script, "unp-2.0~pre9_1").unwrap();
    assert_eq!(unp.name, "unp");
    assert_eq!(unp.version, "2.0~pre9_1");
    assert!(!unp.installed);
    assert_eq!(unp.license.as_deref(), Some("GPL-2.0-only"));

    let tree = show_with(&script, "tree").unwrap();
    assert!(!tree.installed);
    assert_eq!(tree.installed_version, None);
    assert_eq!(tree.version, "2.3.2_1");

    let local = show_with(&script, "local-only").unwrap();
    assert!(local.installed);
    assert_eq!(local.installed_version.as_deref(), Some("1.0_1"));

    for name in ["halfrem-repo", "unpacked-repo", "broken-repo", "notinst-repo"] {
        let pkg = show_with(&script, name).unwrap();
        assert!(!pkg.installed, "{name} should not report installed");
        assert_eq!(pkg.installed_version, None, "{name}");
    }
    for name in ["halfrem-only", "notinst-only"] {
        assert_eq!(show_with(&script, name).unwrap_err().kind, ErrorKind::InvalidInput);
    }

    let missing = show_with(&script, "nonexistent").unwrap_err();
    assert_eq!(missing.kind, ErrorKind::InvalidInput);

    let mirror_err = show_with(&script, "mirror-fail").unwrap_err();
    assert_eq!(mirror_err.kind, ErrorKind::Unavailable);

    let log_before = std::fs::read_to_string(&log).unwrap();
    assert_eq!(
        show_with(&script, "--repository").unwrap_err().kind,
        ErrorKind::InvalidInput
    );
    assert_eq!(std::fs::read_to_string(&log).unwrap(), log_before);
}

#[test]
fn xbps_stderr_error_markers_fail_zero_exit_commands() {
    let dir = temp_dir();
    let script = write_fake_xbps_query(
        dir.path(),
        r#"
cat "$CROWBAR_TEST_STDERR_FILE" >&2
echo "14809 https://repo-default.voidlinux.org/current (RSA signed)"
"#,
    );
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
        ("ERROR: Package `tree' already installed.\n", false),
        ("ERROR: Package `tree' already installed.\nERROR: another\n", true),
    ] {
        let stderr_file = dir.path().join(format!("stderr-{}", unique()));
        std::fs::write(&stderr_file, stderr).unwrap();
        let wrapper = write_fake_xbps_query(
            dir.path(),
            &format!(
                "CROWBAR_TEST_STDERR_FILE='{}' exec '{}'",
                stderr_file.display(),
                script.display()
            ),
        );
        let res = needs_index_with(&wrapper);
        assert_eq!(has_xbps_stderr_error(stderr), is_err, "stderr={stderr:?}");
        assert_eq!(res.is_err(), is_err, "stderr={stderr:?}, res={res:?}");
    }
}

proptest! {
    #[test]
    fn an_answer_kept_within_a_size_has_as_many_of_the_first_packages_as_fit(
        descriptions in prop::collection::vec(".{0,40}", 0..12),
        beyond in 0_usize..3,
        incomplete in any::<bool>(),
        fits in any::<prop::sample::Index>(),
        spare in 0_usize..3,
    ) {
        let packages: Vec<SoftwareSearchHit> = descriptions
            .iter()
            .map(|description| SoftwareSearchHit {
                name: "tree".into(),
                version: "1_1".into(),
                description: description.clone(),
                installed: false,
                installed_version: None,
                app: None,
                other_apps: Vec::new(),
            })
            .collect();
        let total = packages.len() + beyond;
        let with = |count: usize| SoftwareSearchResult {
            query: "\"q\"".into(),
            packages: packages[..count].to_vec(),
            total,
            truncated: count < total,
            incomplete,
        };
        let bytes = |result: &SoftwareSearchResult| serde_json::to_string(result).unwrap().len();
        let most = bytes(&with(fits.index(packages.len() + 1))) + spare;
        let mut kept = with(packages.len());
        kept.keep_within(most).unwrap();
        let count = kept.packages.len();
        prop_assert_eq!(&kept, &with(count));
        prop_assert!(bytes(&kept) <= most);
        prop_assert!(count == packages.len() || bytes(&with(count + 1)) > most);
    }
}

#[test]
fn a_file_s_owner_is_the_package_xbps_names_beside_that_very_path() {
    let owner = |text: &str| xbps::parse_owner(text, Path::new("/usr/share/applications/foot.desktop"));
    for (text, name) in [
        (
            "foot-1.29.0_1: /usr/share/applications/foot.desktop (regular file)\n",
            Some("foot"),
        ),
        (
            "font-util-1.4.1_1: /usr/share/applications/foot.desktop -> /opt/foot.desktop (link)\n",
            Some("font-util"),
        ),
        (
            "foot-1.29.0_1: /usr/share/applications/foot.desktop.old (regular file)\n",
            None,
        ),
        ("", None),
    ] {
        assert_eq!(owner(text).unwrap().as_deref(), name, "{text:?}");
    }
    let unreadable = owner("foot: /usr/share/applications/foot.desktop (regular file)").unwrap_err();
    assert_eq!(unreadable.kind, ErrorKind::CorruptState);
}
