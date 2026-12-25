// SPDX-License-Identifier: MIT
use super::*;
use crate::error::ErrorKind;
use crate::software::parse_installed;
use std::collections::HashMap;

fn fully_installed(list: &str) -> Result<HashMap<String, String>, ActionError> {
    Ok(parse_inventory(list, "")?
        .into_iter()
        .filter(|row| row.state == PackageState::Installed)
        .map(|row| (row.name, row.version))
        .collect())
}

#[test]
fn rows_keep_versions_descriptions_reasons_and_partial_states() {
    let rows = parse_inventory(
        "ii base-minimal-0.3_3   Base system\nuu zip-3.0_6\nhr old-1_1 Old tool\n?? test-2_1 Test\n",
        "base-minimal-0.3_3\n",
    )
    .unwrap();
    assert_eq!(
        rows,
        [
            InventoryPackage {
                name: "base-minimal".into(),
                version: "0.3_3".into(),
                description: "Base system".into(),
                state: PackageState::Installed,
                manual: true,
            },
            InventoryPackage {
                name: "zip".into(),
                version: "3.0_6".into(),
                description: String::new(),
                state: PackageState::Unconfigured,
                manual: false,
            },
            InventoryPackage {
                name: "old".into(),
                version: "1_1".into(),
                description: "Old tool".into(),
                state: PackageState::HalfRemoved,
                manual: false,
            },
            InventoryPackage {
                name: "test".into(),
                version: "2_1".into(),
                description: "Test".into(),
                state: PackageState::Unknown,
                manual: false,
            },
        ]
    );
}

#[test]
fn an_empty_list_is_no_rows_and_each_unreadable_row_is_refused_in_its_own_words() {
    assert!(parse_inventory("", "").unwrap().is_empty());
    assert!(parse_inventory(" \n\t\n", "anything-1_1").unwrap().is_empty());
    for (bad, message) in [
        ("unexpected", "Missing XBPS package identifier"),
        ("ii", "Missing XBPS package identifier"),
        ("ii no_version", "Invalid XBPS package identifier"),
        ("ii -1_1", "Invalid XBPS package identifier"),
        ("ii name-", "Invalid XBPS package identifier"),
        ("XX no_version", "Invalid XBPS package identifier"),
        ("XX base-1_1", "Unexpected XBPS package state XX"),
        ("II base-1_1", "Unexpected XBPS package state II"),
    ] {
        let error = parse_inventory(bad, "").unwrap_err();
        assert_eq!(error.kind, ErrorKind::CorruptState, "{bad:?}");
        assert_eq!(error.message, message, "{bad:?}");
    }
}

#[test]
fn a_row_is_installed_by_hand_when_its_whole_identifier_is_named() {
    let rows = parse_inventory(
        "ii tool-1_1 A tool\nii tool-extra-1_1 More\nii other-2_1\n",
        "tool-extra-1_1\tother-2_1\ntool-1_2\ntool\n",
    )
    .unwrap();
    assert_eq!(
        rows.iter().map(|row| row.manual).collect::<Vec<_>>(),
        [false, true, true]
    );
}

#[test]
fn where_every_name_is_one_the_root_helper_takes_both_readers_of_the_list_find_the_same_installed_packages() {
    for list in [
        "",
        "\n \n",
        "ii base-minimal-0.3_3   Base system\nuu zip-3.0_6\nhr old-1_1 Old tool\n?? test-2_1 Test\n",
        "ii a-lib-1_1 My library\nii bin-1_1 Tool\nhr halfrem-1_1 Half-removed tool\n",
        "ii\tfoo-1_1\tA description\twith tabs\n",
        "   ii   foo-1.0-rc1    spaced   out   \r\n",
        "ii gtk+3-3.24.43_1 GTK\nii libstdc++-14.2_1\nii font-util-1.4.1_1 Fonts\n",
        "ii a-1_1 first\nii a-2_1 second\n",
        "ii a-2_1 second\nuu a-1_1 first\n",
        "ii a--1\nii 0-0\n",
        "ii\u{a0}nbsp-1_1\u{a0}desc\n",
        "ii unp-2.0~pre9_1 Unpack almost anything\n",
    ] {
        assert_eq!(
            parse_installed(list).unwrap(),
            fully_installed(list).unwrap(),
            "{list:?}"
        );
    }
    let longest = format!("ii {}-1.0_1 long\n", "a".repeat(128));
    assert_eq!(parse_installed(&longest).unwrap(), fully_installed(&longest).unwrap());
}

#[test]
fn the_inventory_takes_names_the_reader_of_installed_versions_refuses() {
    let long = format!("{}-1.0_1", "a".repeat(129));
    for id in [
        "rip/grep-1.0",
        "ripgr\u{e9}p-1.0",
        ".hidden-1_1",
        "+plus-1_1",
        "-ripgrep-1.0",
        "a~b-1_1",
        "a:b-1_1",
        long.as_str(),
    ] {
        for code in ["ii", "uu", "hr", "??"] {
            let list = format!("{code} {id} A description\n");
            let rows = parse_inventory(&list, "").unwrap();
            assert_eq!(rows.len(), 1, "{list:?}");
            assert_eq!(format!("{}-{}", rows[0].name, rows[0].version), id);
            let refused = parse_installed(&list).unwrap_err();
            assert_eq!(refused.kind, ErrorKind::CorruptState, "{list:?}");
            assert_eq!(refused.message, format!("Invalid XBPS package identifier: '{id}'."));
        }
    }
}

#[test]
fn the_two_readers_of_the_list_refuse_the_same_rows_in_different_words() {
    for (bad, inventory, installed) in [
        (
            "unexpected",
            "Missing XBPS package identifier",
            "Incomplete XBPS inventory row: 'unexpected'.",
        ),
        (
            "ii no_version",
            "Invalid XBPS package identifier",
            "Invalid XBPS package identifier: 'no_version'.",
        ),
        (
            "ii -1_1",
            "Invalid XBPS package identifier",
            "Invalid XBPS package identifier: '-1_1'.",
        ),
        (
            "XX base-1_1",
            "Unexpected XBPS package state XX",
            "Unexpected XBPS package state 'XX'.",
        ),
        (
            "XX no_version",
            "Invalid XBPS package identifier",
            "Unexpected XBPS package state 'XX'.",
        ),
    ] {
        assert_eq!(parse_inventory(bad, "").unwrap_err().message, inventory, "{bad:?}");
        let refused = parse_installed(bad).unwrap_err();
        assert_eq!(refused.kind, ErrorKind::CorruptState, "{bad:?}");
        assert_eq!(refused.message, installed, "{bad:?}");
    }
}

#[test]
fn each_query_is_xbps_query_from_the_path_with_its_one_option_in_the_c_locale() {
    for (query, option, typed) in [
        (InventoryQuery::Installed, "-l", "xbps-query -l"),
        (InventoryQuery::InstalledByHand, "-m", "xbps-query -m"),
    ] {
        let command = query.command();
        assert_eq!(command.get_program(), "xbps-query");
        assert_eq!(command.get_args().collect::<Vec<_>>(), [option]);
        assert_eq!(
            command.get_envs().collect::<Vec<_>>(),
            [(std::ffi::OsStr::new("LC_ALL"), Some(std::ffi::OsStr::new("C")))]
        );
        assert_eq!(command.get_current_dir(), None);
        assert_eq!(query.to_string(), typed);
    }
}
