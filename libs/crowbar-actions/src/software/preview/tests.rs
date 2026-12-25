// SPDX-License-Identifier: MIT
use super::*;
use crate::error::ErrorKind;
use proptest::prelude::*;
use std::collections::BTreeMap;

fn pending(rows: &str) -> Result<Vec<PendingPackage>, ActionError> {
    let installed = [("tool", "1_1"), ("old", "1_1")];
    let installed = installed.map(|(name, version)| (name.to_owned(), version.to_owned()));
    pending::pending_from(rows, &installed.into())
}

#[test]
fn an_identifier_splits_at_its_last_hyphen_into_a_name_the_root_helper_takes_and_a_version() {
    let longest = format!("{}-1.0_1", "a".repeat(128));
    let too_long = format!("a{longest}");
    for (id, split) in [
        ("ripgrep-14.1.1_1", Some(("ripgrep", "14.1.1_1"))),
        ("font-util-1.4.1_1", Some(("font-util", "1.4.1_1"))),
        ("foo-1.0-rc1", Some(("foo-1.0", "rc1"))),
        ("gtk+3-3.24.43_1", Some(("gtk+3", "3.24.43_1"))),
        (longest.as_str(), Some((&longest[..128], "1.0_1"))),
        (too_long.as_str(), None),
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
        let refused = || ActionError::corrupt_state(format!("Invalid XBPS package identifier: {id}"));
        assert_eq!(split_row_identifier(id), split.ok_or_else(refused), "{id:?}");
    }
}

#[test]
fn only_the_names_of_packages_reach_the_dry_run_of_an_install() {
    for name in ["--repository", "./tool", "-y", "a b", ""] {
        let refused = pending_install(&[name.to_owned()]).unwrap_err();
        assert_eq!(refused.kind, ErrorKind::InvalidInput, "{name:?}");
    }
    assert_eq!(pending_install(&[]).unwrap_err().kind, ErrorKind::InvalidInput);
}

#[test]
fn the_installed_packages_are_read_where_void_keeps_them() {
    assert_eq!(PACKAGE_DATABASE, "/var/db/xbps/pkgdb-0.38.plist");
}

#[test]
fn each_row_of_a_dry_run_is_one_change_and_an_unreadable_one_is_refused() {
    let found = pending(
        "[*] Updating repository `https://example.org/current/x86_64-repodata' ...\n\
         \n\
         tool-2_1 update x86_64 https://example.org 120 80\n\
         tool-2_1 reinstall x86_64 /local 100 80\n\
         lib-1_1 install noarch https://example.org 12 4\n\
         old-1_1 remove noarch https://example.org 40 8\n\
         set-1_1 configure noarch https://example.org 7 3\n\
         kept-1_1 hold noarch https://example.org 9 5\n",
    )
    .unwrap();
    let change = |name: &str, action: &str, from: Option<&str>, to: Option<&str>, download, size| PendingPackage {
        name: name.into(),
        action: action.into(),
        from: from.map(str::to_owned),
        to: to.map(str::to_owned),
        download,
        size,
    };
    assert_eq!(
        found,
        [
            change("tool", "update", Some("1_1"), Some("2_1"), 80, 120),
            change("tool", "reinstall", Some("1_1"), Some("2_1"), 0, 100),
            change("lib", "install", None, Some("1_1"), 4, 12),
            change("old", "remove", Some("1_1"), None, 0, 0),
        ]
    );
    assert_eq!(pending("").unwrap(), []);
    for row in [
        "malformed",
        "tool-2_1 update x86_64 repo 4 1 extra",
        "tool-2_1 update x86_64 repo big 1",
        "tool-2_1 update x86_64 repo 4 -1",
        "tool update x86_64 repo 4 1",
        "tool-2_1 surprise x86_64 repo 4 1",
    ] {
        assert_eq!(pending(row).unwrap_err().kind, ErrorKind::CorruptState, "{row:?}");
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
fn a_package_that_both_dry_runs_change_is_one_change_from_what_is_installed_now() {
    for (first, rest, action, to) in [
        (
            "tool-2_1 update noarch repo 12 5",
            "tool-2_1 remove noarch repo 10 5",
            "remove",
            None,
        ),
        (
            "old-1_1 remove noarch repo 10 5",
            "old-2_1 install noarch repo 12 5",
            "update",
            Some("2_1"),
        ),
    ] {
        let found = pending(&join_update_dry_runs(first, rest)).unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!((found[0].action.as_str(), found[0].to.as_deref()), (action, to));
        assert_eq!(found[0].from.as_deref(), Some("1_1"));
    }
}

#[test]
fn an_unreadable_row_of_either_dry_run_is_still_refused() {
    let row = "tool-2_1 install noarch repo 1 1";
    for (first, rest) in [("malformed", row), (row, "malformed")] {
        let refused = pending(&join_update_dry_runs(first, rest)).unwrap_err();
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
