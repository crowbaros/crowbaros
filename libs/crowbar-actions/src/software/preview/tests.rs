// SPDX-License-Identifier: MIT
use super::*;
use crate::error::ErrorKind;
use crowbar_ipc::root_helper::is_valid_xbps_package_name;
use proptest::prelude::*;
use std::collections::BTreeMap;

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
fn the_installed_packages_are_read_where_void_keeps_them() {
    assert_eq!(PACKAGE_DATABASE, "/var/db/xbps/pkgdb-0.38.plist");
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

#[test]
fn only_an_update_of_xbps_itself_holds_the_others_back() {
    for (rows, held_back) in [
        ("", false),
        (
            "libxbps-2_1 update noarch repo 1 1\nxbps-triggers-2_1 update noarch repo 1 1",
            false,
        ),
        (
            "libxbps-2_1 update noarch repo 1 1\nxbps-2_1 update noarch repo 1 1",
            true,
        ),
        (
            "[*] Updating repository `https://example.org/x86_64-repodata' ...\nxbps-2_1 update noarch repo 1 1",
            true,
        ),
    ] {
        assert_eq!(holds_updates_back(rows).unwrap(), held_back, "{rows:?}");
    }
}

#[test]
fn an_update_of_xbps_on_hold_is_refused_with_how_to_release_it() {
    let refused = holds_updates_back("base-2_1 update noarch repo 1 1\nxbps-2_1 hold noarch repo 1 1").unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Unavailable);
    assert!(
        refused.message.contains("`sudo xbps-pkgdb -m unhold xbps`"),
        "{}",
        refused.message
    );
}

#[test]
fn a_shown_packages_lists_are_read_and_its_other_lines_passed_over() {
    let shown = "architecture: noarch\nconf_files:\n\t/etc/tool.conf\nprovides:\n\tcmd:tool-2_1\npkgver: tool-2_1\n\tstray\nrun_depends:\n\tlib>=1_1\n\tother<3_1\nshort_desc: run_depends:\n";
    assert_eq!(
        parse_package_lists(shown),
        BTreeMap::from([
            ("provides", vec!["cmd:tool-2_1"]),
            ("run_depends", vec!["lib>=1_1", "other<3_1"]),
        ])
    );
}

#[test]
fn the_packages_a_dry_run_changes_leave_out_what_it_holds_or_only_configures() {
    let rows = "[*] Updating repository `https://example.org/x86_64-repodata' ...\na-2_1 update noarch repo 1 1\nb-1_1 install noarch repo 1 1\nc-1_1 remove noarch repo 1 1\nd-2_1 hold noarch repo 1 1\ne-1_1 configure noarch repo 1 1\n";
    assert_eq!(
        changed_packages(rows),
        BTreeMap::from([("a", Some("a-2_1")), ("b", Some("b-1_1")), ("c", None)])
    );
}

#[test]
fn a_package_updated_and_then_removed_is_shown_as_it_is_installed_now() {
    let installed = InstalledSizes::from([("tool".to_owned(), ("tool-1_1".to_owned(), 10))]);
    let joined = join_update_dry_runs("tool-2_1 update noarch repo 12 5", "tool-2_1 remove noarch repo 10 5");
    let plan = summarize_dry_run(&joined, &installed).unwrap();
    assert_eq!(plan.rows, ["remove   tool-1_1"]);
    assert_eq!((plan.download, plan.disk_change), (0, -10));
}

#[test]
fn a_package_removed_and_then_installed_again_is_shown_as_an_update() {
    let installed = InstalledSizes::from([("old".to_owned(), ("old-1_1".to_owned(), 10))]);
    let joined = join_update_dry_runs(
        "old-1_1 remove noarch repo 10 5",
        "old-2_1 install noarch https://example.org 12 5",
    );
    let plan = summarize_dry_run(&joined, &installed).unwrap();
    assert_eq!(plan.rows, ["update   old-1_1 → old-2_1"]);
    assert_eq!((plan.download, plan.disk_change), (5, 2));
}

#[test]
fn an_unreadable_row_of_either_dry_run_is_still_refused() {
    let row = "tool-2_1 install noarch repo 1 1";
    for (first, rest) in [("malformed", row), (row, "malformed")] {
        let refused = summarize_dry_run(&join_update_dry_runs(first, rest), &InstalledSizes::new()).unwrap_err();
        assert_eq!(refused.message, "Unexpected XBPS transaction row: malformed");
    }
}

fn dry_run_rows() -> impl Strategy<Value = BTreeMap<String, &'static str>> {
    prop::collection::btree_map(
        "[a-e]",
        prop::sample::select(vec!["install", "update", "remove", "hold"]),
        0..5,
    )
}

fn written(rows: &BTreeMap<String, &str>, size: u32) -> String {
    rows.iter()
        .map(|(name, action)| format!("{name}-1_1 {action} noarch repo {size} 1\n"))
        .collect()
}

proptest! {
    #[test]
    fn a_joined_update_has_each_package_of_either_dry_run_once(first in dry_run_rows(), rest in dry_run_rows()) {
        let joined = join_update_dry_runs(&written(&first, 1), &written(&rest, 2));
        let mut seen = BTreeMap::new();
        for row in joined.lines() {
            let (name, action) = row_package_and_action(row).unwrap();
            prop_assert_eq!(seen.insert(name.to_owned(), action), None, "{} twice", name);
        }
        let mut expected = rest.clone();
        for (name, action) in &first {
            match (*action, rest.get(name)) {
                ("install", Some(&"remove")) => {
                    expected.remove(name);
                }
                (_, Some(&"remove")) => (),
                ("remove", Some(&"install")) => {
                    expected.insert(name.clone(), "update");
                }
                _ => {
                    expected.insert(name.clone(), action);
                }
            }
        }
        prop_assert_eq!(seen, expected);
    }
}
