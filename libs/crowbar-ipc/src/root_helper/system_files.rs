// SPDX-License-Identifier: MIT
//! `system-files install` and `system-files remove`: the files of one release
//! of an app that root puts in a folder of its own under `/opt`.
//!
//! CrowbarOS ships a [`SystemFilesRule`] for each such app, and root owns it.
//! The rule holds one SHA-256 of the whole list of files, [`list_text`]. A
//! caller sends the list itself, and the root helper takes it only where it
//! has that SHA-256, so no path, permission, group or content is a caller's
//! to choose.

use super::is_valid_app_name;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read};
use std::path::Path;

/// Where CrowbarOS ships its rules, each `<name>.json`.
pub const SYSTEM_FILES_DIR: &str = "/usr/share/crowbaros/system-files";

/// The folder each app's own folder is in.
pub const SYSTEM_FILES_ROOT: &str = "/opt";

/// Most files one app has root put in place, so that its ask stays within the
/// acts Fulcrum draws in one.
pub const MAX_SYSTEM_FILES: usize = 256;

/// Most files that run in a group of their own, so that every group an update
/// adds and every one it removes fit the first part of the ask.
pub const MAX_GROUP_PROGRAMS: usize = 6;

/// Most other acts a list can hold beside `system-files install` or
/// `system-files remove`, so that its ask still shows every file of the app
/// that has the most.
pub const MAX_ACTS_BESIDE_SYSTEM_FILES: usize = 6;

const MAX_PATH_BYTES: usize = 160;
const MAX_RULE_BYTES: u64 = 64 << 10;
const MAX_TITLE_CHARS: usize = 40;
const MAX_VERSION_BYTES: usize = 64;
const ROOTS_GROUP: &str = "root";

/// The permissions a file can have. None of them runs a program as its owner,
/// so no file runs as root for whoever starts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SystemFileMode {
    /// Everyone reads it.
    #[serde(rename = "0644")]
    File,
    /// Everyone runs it.
    #[serde(rename = "0755")]
    Program,
    /// Everyone runs it, and it runs in its own group.
    #[serde(rename = "2755")]
    GroupProgram,
}

impl SystemFileMode {
    /// The permissions as the kernel has them.
    pub const fn bits(self) -> u32 {
        match self {
            Self::File => 0o644,
            Self::Program => 0o755,
            Self::GroupProgram => 0o2755,
        }
    }

    /// The permissions as a list of files writes them.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::File => "0644",
            Self::Program => "0755",
            Self::GroupProgram => "2755",
        }
    }
}

/// One file root puts in place.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemFile {
    /// Its path in the app's folder.
    pub path: String,
    pub mode: SystemFileMode,
    /// The group that owns it: root's, but for a [`SystemFileMode::GroupProgram`].
    pub group: String,
    /// The SHA-256 of what it holds, in lowercase hex.
    pub sha256: String,
}

impl SystemFile {
    /// A file as root's group owns it.
    pub fn of_root(path: String, is_program: bool, sha256: String) -> Self {
        Self {
            path,
            mode: if is_program {
                SystemFileMode::Program
            } else {
                SystemFileMode::File
            },
            group: ROOTS_GROUP.into(),
            sha256,
        }
    }
}

/// The text whose SHA-256 a rule holds: a line for each file, in the order
/// given.
pub fn list_text(files: &[SystemFile]) -> String {
    files
        .iter()
        .map(|file| {
            let SystemFile {
                path,
                mode,
                group,
                sha256,
            } = file;
            format!("{sha256}  {} {group} {path}\n", mode.as_str())
        })
        .collect()
}

/// A program that runs in a group of its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupProgram {
    pub mode: SystemFileMode,
    pub group: String,
}

/// One package of a release, as its vendor's repository keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListedPackage {
    /// Its version, as the vendor writes it.
    pub version: String,
    /// Its file, as a path under the repository.
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}

/// The one release a rule allows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListedRelease {
    pub version: String,
    /// The packages the files come from, by name. The root helper has no use
    /// for them.
    pub packages: BTreeMap<String, ListedPackage>,
    /// How many files there are.
    pub files: usize,
    /// How many bytes they hold together. Root copies no more than that.
    pub bytes: u64,
    /// The SHA-256 of the files' [`list_text`].
    pub list_sha256: String,
}

/// What CrowbarOS allows root to put in place for one app.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemFilesRule {
    /// The app's name as people know it.
    pub title: String,
    /// The folder the files go in, straight under [`SYSTEM_FILES_ROOT`].
    pub folder: String,
    /// The files that run in a group of their own, by path.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub special: BTreeMap<String, GroupProgram>,
    pub release: ListedRelease,
}

fn is_sha256(hex: &str) -> bool {
    hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_plain_part(part: &str) -> bool {
    !part.is_empty()
        && part != "."
        && part != ".."
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+@%=,-".contains(&b))
}

fn is_plain_path(path: &str) -> bool {
    path.len() <= MAX_PATH_BYTES && path.split('/').all(is_plain_part)
}

fn is_group_name(name: &str) -> bool {
    name != ROOTS_GROUP
        && name.len() <= 32
        && name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

impl SystemFilesRule {
    /// The rule for the app `name` in `folder`, checked, or `None` where there
    /// is none.
    pub fn read(folder: &Path, name: &str) -> io::Result<Option<Self>> {
        if !is_valid_app_name(name) {
            return Ok(None);
        }
        let path = folder.join(format!("{name}.json"));
        let unusable = |e: String| io::Error::other(format!("{}: {e}", path.display()));
        let file = match std::fs::File::open(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            file => file?,
        };
        let mut text = Vec::new();
        file.take(MAX_RULE_BYTES).read_to_end(&mut text)?;
        let rule: Self = serde_json::from_slice(&text).map_err(|e| unusable(e.to_string()))?;
        rule.check().map_err(unusable)?;
        Ok(Some(rule))
    }

    /// Refuses a rule that could reach outside its folder or name anything the
    /// ask cannot show as it is.
    pub fn check(&self) -> Result<(), String> {
        let is_title = !self.title.trim().is_empty()
            && self.title.chars().count() <= MAX_TITLE_CHARS
            && !self.title.chars().any(super::misleads);
        if !is_title {
            return Err("`title` is no app's name".into());
        }
        let own_folder = self
            .folder
            .strip_prefix(SYSTEM_FILES_ROOT)
            .and_then(|rest| rest.strip_prefix('/'));
        if !own_folder.is_some_and(|part| is_plain_part(part) && !part.starts_with('.')) {
            return Err(format!("`folder` must be a folder straight under {SYSTEM_FILES_ROOT}"));
        }
        if self.special.len() > MAX_GROUP_PROGRAMS {
            return Err(format!("`special` names more than {MAX_GROUP_PROGRAMS} files"));
        }
        for (path, GroupProgram { mode, group }) in &self.special {
            if !is_plain_path(path) || *mode != SystemFileMode::GroupProgram || !is_group_name(group) {
                return Err(format!(
                    "`special` allows a plain path the permissions 2755 and a group other than root's, not {path:?} {} {group:?}",
                    mode.as_str()
                ));
            }
        }
        let release = &self.release;
        let is_version = (1..=MAX_VERSION_BYTES).contains(&release.version.len()) && is_plain_part(&release.version);
        if !is_version {
            return Err("`release.version` is no version".into());
        }
        if !(1..=MAX_SYSTEM_FILES).contains(&release.files) {
            return Err(format!("`release.files` must be 1 to {MAX_SYSTEM_FILES}"));
        }
        if release.bytes == 0 {
            return Err("`release.bytes` must be more than 0".into());
        }
        if !is_sha256(&release.list_sha256) {
            return Err("`release.list_sha256` is no SHA-256".into());
        }
        let is_package = |package: &ListedPackage| {
            (1..=MAX_VERSION_BYTES).contains(&package.version.len())
                && package.version.bytes().all(|b| b.is_ascii_graphic())
                && package.path.split('/').all(is_plain_part)
                && is_sha256(&package.sha256)
                && package.bytes > 0
        };
        match release.packages.iter().find(|(_, package)| !is_package(package)) {
            Some((name, _)) => Err(format!("`release.packages.{name}` is no package's file")),
            None => Ok(()),
        }
    }

    /// The groups the app's programs run in.
    pub fn groups(&self) -> BTreeSet<&str> {
        self.special.values().map(|program| program.group.as_str()).collect()
    }

    /// Gives the files the permissions and groups this rule names, and puts
    /// them in the order their [`list_text`] has them in.
    pub fn arranged(&self, mut files: Vec<SystemFile>) -> Vec<SystemFile> {
        for file in &mut files {
            if let Some(program) = self.special.get(&file.path) {
                file.mode = program.mode;
                file.group.clone_from(&program.group);
            }
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        files
    }

    /// Refuses a list that is not the shape of this rule's own. Whether it is
    /// that very list, only the SHA-256 of its [`list_text`] says.
    pub fn check_list(&self, files: &[SystemFile]) -> Result<(), String> {
        if files.len() != self.release.files {
            return Err(format!("{} files are listed, not {}", self.release.files, files.len()));
        }
        if !files.is_sorted_by(|a, b| a.path < b.path) {
            return Err("the files must be in the order of their paths, each once".into());
        }
        let is_allowed = |file: &SystemFile| {
            let (is_special, group) = match self.special.get(&file.path) {
                Some(program) => (true, program.group.as_str()),
                None => (false, ROOTS_GROUP),
            };
            is_plain_path(&file.path)
                && is_sha256(&file.sha256)
                && file.group == group
                && (file.mode == SystemFileMode::GroupProgram) == is_special
        };
        match files.iter().find(|file| !is_allowed(file)) {
            Some(file) => Err(format!(
                "'{}' may not go there as {} of the group '{}'",
                file.path.escape_default(),
                file.mode.as_str(),
                file.group.escape_default()
            )),
            None => Ok(()),
        }
    }
}

/// The arguments of `system-files install`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemFilesRequest {
    /// The app, as its rule is named.
    pub name: String,
    pub version: String,
    /// The folder of the person's own that holds the files now.
    pub from: String,
    pub files: Vec<SystemFile>,
}

/// Answer after `system-files install` or `system-files remove`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemFilesChange {
    pub action: String,
    pub name: String,
    /// The version put in place, or the one that went.
    pub version: Option<String>,
    /// The groups that root made for the app, which no longer needs them, and
    /// that stay all the same.
    pub kept_groups: Vec<SystemFilesGroupKept>,
}

/// A group that stays although the app it was made for has no more use for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemFilesGroupKept {
    pub name: String,
    /// Why it stays, as a clause.
    pub why: String,
}

/// The release whose files are in an app's folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemFilesInPlace {
    pub version: String,
    /// The SHA-256 of the files' [`list_text`].
    pub list_sha256: String,
}

/// What the root helper knows of one app's files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemFilesOf {
    pub name: String,
    pub folder: String,
    /// `None` where the folder is not there.
    pub in_place: Option<SystemFilesInPlace>,
    /// Whether an act is changing them now, or was cut short and could not be
    /// settled.
    pub changing: bool,
}

/// Answer to `system-files installed`: what root has put in place for the one
/// app asked about.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemFilesInstalled {
    /// `None` where root has no record of the app.
    pub app: Option<SystemFilesOf>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn rule() -> SystemFilesRule {
        SystemFilesRule {
            title: "Example".into(),
            folder: "/opt/Example".into(),
            special: BTreeMap::from([(
                "helper".to_string(),
                GroupProgram {
                    mode: SystemFileMode::GroupProgram,
                    group: "example".into(),
                },
            )]),
            release: ListedRelease {
                version: "1.2".into(),
                packages: BTreeMap::from([(
                    "example".to_string(),
                    ListedPackage {
                        version: "1.2-1".into(),
                        path: "pool/example.deb".into(),
                        sha256: "a".repeat(64),
                        bytes: 1,
                    },
                )]),
                files: 3,
                bytes: 30,
                list_sha256: "b".repeat(64),
            },
        }
    }

    fn files() -> Vec<SystemFile> {
        let file = |path: &str, is_program| SystemFile::of_root(path.into(), is_program, "0".repeat(64));
        rule().arranged(vec![
            file("helper", true),
            file("example", true),
            file("a/icon.png", false),
        ])
    }

    #[test]
    fn a_list_is_written_as_its_rules_sha256_is_made_from() {
        let zeros = "0".repeat(64);
        assert_eq!(
            list_text(&files()),
            format!("{zeros}  0644 root a/icon.png\n{zeros}  0755 root example\n{zeros}  2755 example helper\n")
        );
        rule().check().unwrap();
        rule().check_list(&files()).unwrap();
    }

    #[test]
    fn a_rule_that_reaches_outside_its_folder_or_runs_a_file_as_root_is_refused() {
        let changed = |change: fn(&mut SystemFilesRule)| {
            let mut rule = rule();
            change(&mut rule);
            rule.check().unwrap_err()
        };
        for folder in [
            "/opt",
            "/opt/",
            "/usr/lib",
            "/opt/a/b",
            "/opt/..",
            "/opt/.a",
            "opt/a",
            "/optical/a",
        ] {
            let mut rule = rule();
            rule.folder = folder.into();
            assert!(rule.check().unwrap_err().contains("`folder`"), "{folder}");
        }
        let special = |change: fn(&mut GroupProgram)| {
            let mut rule = rule();
            change(rule.special.get_mut("helper").unwrap());
            rule.check().unwrap_err()
        };
        assert!(special(|helper| helper.mode = SystemFileMode::Program).contains("2755"));
        assert!(special(|helper| helper.group = "root".into()).contains("2755"));
        assert!(special(|helper| helper.group = "a:b".into()).contains("2755"));
        assert!(changed(|rule| rule.title = "a\u{202e}b".into()).contains("`title`"));
        assert!(changed(|rule| rule.release.version = "../1".into()).contains("version"));
        assert!(changed(|rule| rule.release.files = MAX_SYSTEM_FILES + 1).contains("files"));
        assert!(changed(|rule| rule.release.bytes = 0).contains("`release.bytes`"));
        for version in ["", "1 2", "1\n2"] {
            let mut rule = rule();
            rule.release.packages.get_mut("example").unwrap().version = version.into();
            assert!(
                rule.check().unwrap_err().contains("`release.packages.example`"),
                "{version:?}"
            );
        }
        assert!(changed(|rule| rule.release.list_sha256 = "B".repeat(64)).contains("SHA-256"));
        let written = serde_json::to_string(&rule()).unwrap();
        for mode in ["4755", "6755", "0777", "755"] {
            assert!(
                serde_json::from_str::<SystemFilesRule>(&written.replace("2755", mode)).is_err(),
                "{mode}"
            );
        }
    }

    fn any_file() -> impl Strategy<Value = SystemFile> {
        let path = prop_oneof![
            4 => "(helper|example|a/icon\\.png|b)",
            1 => "(/?[a.]{0,3}/){0,2}[a. ]{0,3}",
        ];
        let mode = prop_oneof![
            Just(SystemFileMode::File),
            Just(SystemFileMode::Program),
            Just(SystemFileMode::GroupProgram)
        ];
        let group = prop_oneof![4 => Just("root"), 2 => Just("example"), 1 => Just("wheel")];
        let sha256 = prop_oneof![4 => Just("0".repeat(64)), 1 => "[0-9A-F]{0,65}"];
        (path, mode, group, sha256).prop_map(|(path, mode, group, sha256)| SystemFile {
            path,
            mode,
            group: group.into(),
            sha256,
        })
    }

    proptest! {
        #[test]
        fn a_list_that_is_taken_stays_in_its_folder_and_gives_only_the_rules_own_programs_a_group(
            changes in prop::collection::vec((0_usize..3, any_file()), 0..3),
        ) {
            let mut listed = files();
            for (index, file) in changes {
                listed[index] = file;
            }
            if rule().check_list(&listed).is_ok() {
                let paths: BTreeSet<&str> = listed.iter().map(|file| file.path.as_str()).collect();
                prop_assert_eq!(paths.len(), listed.len());
                for file in &listed {
                    let parts = Path::new(&file.path).components();
                    prop_assert!(parts.clone().count() > 0);
                    prop_assert!(parts.into_iter().all(|part| matches!(part, std::path::Component::Normal(_))));
                    prop_assert_eq!(file.mode.bits() & 0o4002, 0);
                    prop_assert_eq!(file.path == "helper", file.mode.bits() & 0o2000 != 0);
                    prop_assert_eq!(file.path == "helper", file.group == "example");
                    prop_assert!(file.path == "helper" || file.group == "root");
                }
            }
        }
    }

    #[test]
    fn a_rule_is_found_by_an_apps_name_alone_and_one_that_cannot_be_used_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("rules");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("example.json"), serde_json::to_string(&rule()).unwrap()).unwrap();
        std::fs::write(dir.path().join("outside.json"), serde_json::to_string(&rule()).unwrap()).unwrap();
        assert_eq!(SystemFilesRule::read(&folder, "example").unwrap(), Some(rule()));
        for none in ["other", "../outside", ""] {
            assert_eq!(SystemFilesRule::read(&folder, none).unwrap(), None, "{none:?}");
        }
        std::fs::write(folder.join("broken.json"), "{}").unwrap();
        assert!(SystemFilesRule::read(&folder, "broken").is_err());
    }
}
