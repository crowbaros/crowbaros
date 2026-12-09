// SPDX-License-Identifier: MIT
use super::*;
use crate::error::ErrorKind;
use crowbar_ipc::root_helper::is_valid_xbps_package_name;

fn split_id(id: &str) -> Result<(&str, &str), String> {
    split_preview_package_identifier(id).map_err(|error| error.message)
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
    assert_eq!(
        split_preview_package_identifier("ripgrep").unwrap_err().kind,
        ErrorKind::CorruptState
    );
}

#[test]
fn the_previews_rule_for_a_name_is_the_root_helpers_without_its_limit_of_128_bytes() {
    for name in [
        "ripgrep",
        "gtk+3",
        "libstdc++",
        "font-util",
        "a.b_c",
        "0ad",
        "",
        "-y",
        "--repository",
        "./tool",
        ".hidden",
        "+plus",
        "_under",
        "a b",
        "a/b",
        "a~b",
        "a:b",
        "ripgr\u{e9}p",
        "a\n",
    ] {
        assert_eq!(
            is_valid_preview_package_name(name),
            is_valid_xbps_package_name(name),
            "{name:?}"
        );
    }
    let longest = "a".repeat(128);
    assert!(is_valid_preview_package_name(&longest) && is_valid_xbps_package_name(&longest));
    for length in [129, 4096] {
        let long = "a".repeat(length);
        assert!(is_valid_preview_package_name(&long), "{length}");
        assert!(!is_valid_xbps_package_name(&long), "{length}");
    }
}

#[test]
fn only_valid_package_names_reach_a_dry_run() {
    for name in ["--repository", "./tool", "-y", "a b", ""] {
        for dry_run in [DryRun::Install(name), DryRun::Remove(name)] {
            for index_missing in [false, true] {
                let refused = dry_run.command(index_missing).unwrap_err();
                assert_eq!(refused.kind, ErrorKind::InvalidInput);
                assert_eq!(refused.message, "Invalid package name");
            }
            assert_eq!(dry_run.validate().unwrap_err().message, "Invalid package name");
        }
    }
    assert_eq!(DryRun::Updates.validate(), Ok(()));
}

#[test]
fn each_operation_builds_its_dry_run_command() {
    assert_eq!(
        DryRun::Updates.command(false).unwrap(),
        ("/usr/bin/xbps-install", vec!["-M", "-u", "-n"])
    );
    assert_eq!(
        DryRun::Remove("test-thing").command(false).unwrap(),
        ("/usr/bin/xbps-remove", vec!["-R", "-n", "--", "test-thing"])
    );
    assert_eq!(
        DryRun::Install("libc++").command(false).unwrap(),
        ("/usr/bin/xbps-install", vec!["-n", "--", "libc++"])
    );
}

#[test]
fn only_an_install_changes_with_a_missing_index_and_then_fetches_it_in_memory() {
    assert_eq!(
        DryRun::Install("libc++").command(true).unwrap(),
        ("/usr/bin/xbps-install", vec!["-M", "-n", "--", "libc++"])
    );
    for dry_run in [DryRun::Remove("test-thing"), DryRun::Updates] {
        assert_eq!(dry_run.command(true), dry_run.command(false));
        assert!(!dry_run.reads_indexes_from_disk());
    }
    assert!(DryRun::Install("libc++").reads_indexes_from_disk());
}

#[test]
fn the_programs_and_the_database_are_at_their_paths_on_void() {
    assert_eq!(XBPS_INSTALL, "/usr/bin/xbps-install");
    assert_eq!(XBPS_REMOVE, "/usr/bin/xbps-remove");
    assert_eq!(PACKAGE_DATABASE, "/var/db/xbps/pkgdb-0.38.plist");
}

#[cfg(feature = "package-database")]
#[test]
fn preview_accounts_for_the_prior_version_and_excludes_removed_archives() {
    let db = r#"<plist><dict><key>tool</key><dict><key>pkgver</key><string>tool-1_1</string><key>installed_size</key><integer>100</integer></dict></dict></plist>"#;
    let sizes = parse_installed_sizes(db).unwrap();
    let plan = summarize_dry_run(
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
        assert!(summarize_dry_run(row, &sizes).is_err());
    }
}

#[test]
fn a_dry_runs_rows_are_summed_and_each_unreadable_row_is_refused_in_its_own_words() {
    let sizes = InstalledSizes::from([("tool".to_owned(), ("tool-1_1".to_owned(), 100))]);
    let plan = summarize_dry_run(
        "[*] Updating repository `https://example.org/current/x86_64-repodata' ...\n\
         \n\
         tool-2_1 update x86_64 https://example.org 120 80\n\
         tool-2_1 reinstall x86_64 /local 100 80\n\
         tool-0_1 downgrade x86_64 https://example.org 90 70\n\
         lib-1_1 install noarch https://example.org 12 4\n\
         old-1_1 remove noarch https://example.org 40 8\n\
         set-1_1 configure noarch https://example.org 7 3\n\
         kept-1_1 hold noarch https://example.org 9 5\n",
        &sizes,
    )
    .unwrap();
    assert_eq!(
        plan,
        TransactionPreview {
            rows: vec![
                "update   tool-1_1 → tool-2_1".to_owned(),
                "reinstall   tool-1_1 → tool-2_1".to_owned(),
                "downgrade   tool-1_1 → tool-0_1".to_owned(),
                "install   lib-1_1".to_owned(),
                "remove   old-1_1".to_owned(),
                "configure   set-1_1".to_owned(),
                "hold   kept-1_1".to_owned(),
            ],
            download: 80 + 70 + 4,
            disk_change: 20 - 10 + 12 - 40,
        }
    );
    assert_eq!(
        summarize_dry_run("", &sizes).unwrap(),
        TransactionPreview {
            rows: Vec::new(),
            download: 0,
            disk_change: 0,
        }
    );
    for (row, message) in [
        ("malformed", "Unexpected XBPS transaction row: malformed"),
        (
            "tool-2_1 update x86_64 repo 4 1 extra",
            "Unexpected XBPS transaction row: tool-2_1 update x86_64 repo 4 1 extra",
        ),
        ("tool-2_1 update x86_64 repo big 1", "Invalid installed size"),
        ("tool-2_1 update x86_64 repo 4 -1", "Invalid download size"),
        ("tool update x86_64 repo 4 1", "Invalid XBPS package identifier: tool"),
        (
            "tool-2_1 surprise x86_64 repo 4 1",
            "Unknown XBPS transaction action: surprise",
        ),
        (
            "other-1_1 update noarch repo 12 4",
            "Installed size unavailable for other. Refresh the preview.",
        ),
    ] {
        let refused = summarize_dry_run(row, &sizes).unwrap_err();
        assert_eq!(refused.kind, ErrorKind::CorruptState, "{row:?}");
        assert_eq!(refused.message, message, "{row:?}");
    }
}

#[cfg(feature = "package-database")]
#[test]
fn the_database_gives_each_package_with_a_size_and_refuses_what_it_cannot_read() {
    let sizes = parse_installed_sizes(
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
        let refused = parse_installed_sizes(db).unwrap_err();
        assert_eq!(refused.kind, ErrorKind::CorruptState, "{db:?}");
        assert_eq!(refused.message, message, "{db:?}");
    }
    let unreadable = parse_installed_sizes("not xml").unwrap_err();
    assert_eq!(unreadable.kind, ErrorKind::CorruptState);
    assert!(
        unreadable.message.starts_with("Reading XBPS database: "),
        "{}",
        unreadable.message
    );
}
