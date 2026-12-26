// SPDX-License-Identifier: MIT

use crowbar_actions::software::updates::listed;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub const WHAT_THEY_ARE: &str = "What CrowbarOS and your apps are built from. Most people never need this page.";
pub const READING: &str = "Reading the packages…";

/// A count as a person reads it: `14,917`.
pub fn count_words(count: usize) -> String {
    let digits = count.to_string();
    let mut words = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            words.push(',');
        }
        words.push(digit);
    }
    words
}

const NAMED_AT_MOST: usize = 3;

pub(super) fn each_once<T: PartialEq>(names: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut once = Vec::new();
    for name in names {
        if !once.contains(&name) {
            once.push(name);
        }
    }
    once
}

pub(super) fn some_of(names: &[&str]) -> String {
    match names.split_at_checked(NAMED_AT_MOST) {
        Some((first, rest)) if !rest.is_empty() => {
            let others = if rest.len() == 1 { "other" } else { "others" };
            format!("{} and {} {others}", first.join(", "), rest.len())
        }
        _ => listed(names),
    }
}

/// An installed package, as System packages lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemRow {
    pub name: String,
    pub version: String,
    pub line: String,
    pub why: Why,
    /// The installed packages and apps that need it.
    pub needed_by: Vec<String>,
    /// What XBPS says is wrong with it, for a package it did not finish.
    pub unfinished: Option<&'static str>,
    pub bytes: Option<u64>,
}

/// Why a package is on this machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    PartOfCrowbar,
    NeededByOthers,
    Added,
    NotNeeded,
}

impl Why {
    pub const fn words(self) -> &'static str {
        match self {
            Self::PartOfCrowbar => "Part of CrowbarOS",
            Self::NeededByOthers => "Needed by others",
            Self::Added => "Added by you",
            Self::NotNeeded => "Nothing needs it",
        }
    }

    pub const fn can_be_removed(self) -> bool {
        matches!(self, Self::Added | Self::NotNeeded)
    }
}

/// An installed package, as XBPS keeps it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InstalledPackage {
    pub name: String,
    pub version: String,
    pub line: String,
    /// Whether it was asked for by name.
    pub by_hand: bool,
    pub unfinished: Option<&'static str>,
    pub bytes: Option<u64>,
    /// What it needs, as patterns such as `glibc>=2.41_1`.
    pub needs: Vec<String>,
    /// What it stands in for besides itself, such as `cmd:foot-1.29.0_1`.
    pub provides: Vec<String>,
}

/// Why each of `packages` is here, by name. `base` is what CrowbarOS is made
/// of, and `in_use` the packages that apps from elsewhere need, with those apps.
pub fn rows(
    packages: Vec<InstalledPackage>,
    base: &BTreeSet<String>,
    in_use: &BTreeMap<String, Vec<String>>,
) -> Vec<SystemRow> {
    let mut needed_by = needed_by(&packages);
    let row = |package: InstalledPackage| {
        let mut needed_by: Vec<String> = needed_by
            .remove(&package.name)
            .unwrap_or_default()
            .into_iter()
            .collect();
        needed_by.extend(in_use.get(&package.name).into_iter().flatten().cloned());
        SystemRow {
            why: if base.contains(&package.name) {
                Why::PartOfCrowbar
            } else if !needed_by.is_empty() {
                Why::NeededByOthers
            } else if package.by_hand {
                Why::Added
            } else {
                Why::NotNeeded
            },
            needed_by,
            name: package.name,
            version: package.version,
            line: package.line,
            unfinished: package.unfinished,
            bytes: package.bytes,
        }
    };
    let mut rows: Vec<SystemRow> = packages.into_iter().map(row).collect();
    rows.sort_by_cached_key(|row| (row.name.to_lowercase(), row.name.clone()));
    rows
}

fn needed_by(packages: &[InstalledPackage]) -> BTreeMap<String, BTreeSet<String>> {
    let mut supplied_by: HashMap<&str, Vec<&str>> = HashMap::new();
    for package in packages {
        let provided = package.provides.iter().map(|provided| name_in(provided));
        for name in provided.chain([package.name.as_str()]) {
            supplied_by.entry(name).or_default().push(&package.name);
        }
    }
    let mut needed_by: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for package in packages {
        let names = package.needs.iter().flat_map(|need| [need.as_str(), name_in(need)]);
        let suppliers = names.filter_map(|name| supplied_by.get(name)).flatten();
        for supplier in suppliers.filter(|supplier| **supplier != package.name) {
            let needs_it = needed_by.entry((*supplier).to_owned()).or_default();
            needs_it.insert(package.name.clone());
        }
    }
    needed_by
}

fn name_in(pattern: &str) -> &str {
    match pattern.find(['<', '>', '=', '*', '?', '[']) {
        Some(end) => pattern[..end].trim_end_matches('-'),
        None => pattern.rsplit_once('-').map_or(pattern, |(name, _)| name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn package(name: &str, by_hand: bool, needs: &[&str], provides: &[&str]) -> InstalledPackage {
        InstalledPackage {
            name: name.into(),
            by_hand,
            needs: needs.iter().map(|need| (*need).into()).collect(),
            provides: provides.iter().map(|provided| (*provided).into()).collect(),
            ..InstalledPackage::default()
        }
    }

    #[test]
    fn a_need_is_met_by_the_name_in_its_pattern_or_by_what_stands_in_for_it() {
        for (pattern, name) in [
            ("glibc>=2.41_1", "glibc"),
            ("font-util<2.0", "font-util"),
            ("foot-1.29.0_1", "foot"),
            ("foot-[0-9]*", "foot"),
            ("libstdc++>=4_1", "libstdc++"),
            ("cmd:foot-1.29.0_1", "cmd:foot"),
        ] {
            assert_eq!(name_in(pattern), name, "{pattern}");
        }
        let there = vec![
            package("awk", true, &[], &[]),
            package("gawk", false, &["readline"], &["virtual-awk-5.3_1"]),
            package("readline", false, &[], &[]),
            package("scripts", true, &["virtual-awk>=0", "scripts>=0"], &[]),
        ];
        let why: Vec<_> = rows(there, &BTreeSet::new(), &BTreeMap::new())
            .into_iter()
            .map(|row| (row.name, row.why, row.needed_by.join(" ")))
            .collect();
        assert_eq!(
            why,
            [
                ("awk".into(), Why::Added, String::new()),
                ("gawk".into(), Why::NeededByOthers, "scripts".into()),
                ("readline".into(), Why::NeededByOthers, "gawk".into()),
                ("scripts".into(), Why::Added, String::new()),
            ]
        );
    }

    fn names(most: usize) -> impl Strategy<Value = BTreeSet<String>> {
        prop::collection::btree_set("[a-h]", 0..most)
    }

    fn installed() -> impl Strategy<Value = Vec<InstalledPackage>> {
        let one = (
            any::<bool>(),
            names(4),
            names(3),
            prop::sample::select(vec!["", ">=1_1", "-1_1", "<9"]),
        );
        prop::collection::btree_map("[a-h]", one, 0..8).prop_map(|there| {
            there
                .into_iter()
                .map(|(name, (by_hand, needs, provides, version))| InstalledPackage {
                    name,
                    by_hand,
                    needs: needs.iter().map(|need| format!("{need}{version}")).collect(),
                    provides: provides.iter().map(|provided| format!("{provided}-1_1")).collect(),
                    ..InstalledPackage::default()
                })
                .collect()
        })
    }

    proptest! {
        #[test]
        fn nothing_is_offered_for_removal_that_crowbaros_an_app_or_another_package_needs(
            there in installed(),
            base in names(4),
            used in names(4),
        ) {
            let in_use: BTreeMap<String, Vec<String>> = used.iter().map(|name| (name.clone(), vec!["Player".into()])).collect();
            let rows = rows(there.clone(), &base, &in_use);
            prop_assert_eq!(rows.len(), there.len());
            for row in &rows {
                let itself = there.iter().find(|package| package.name == row.name).unwrap();
                let answers_to = |need: &String| {
                    let need = need.trim_end_matches(">=1_1").trim_end_matches("-1_1").trim_end_matches("<9");
                    need == row.name || itself.provides.contains(&format!("{need}-1_1"))
                };
                let needs_it: Vec<&str> = there
                    .iter()
                    .filter(|other| other.name != row.name && other.needs.iter().any(answers_to))
                    .map(|other| other.name.as_str())
                    .collect();
                let stays = base.contains(&row.name) || used.contains(&row.name) || !needs_it.is_empty();
                prop_assert_eq!(row.why.can_be_removed(), !stays, "{:?} is needed by {:?}", row, needs_it);
                if !stays {
                    prop_assert_eq!(row.why == Why::Added, itself.by_hand);
                }
            }
        }
    }
}
