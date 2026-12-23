// SPDX-License-Identifier: MIT
//! What changed in a copy since it was made.
//!
//! A folder that was added, removed or replaced stands for all it holds. The
//! digest covers every change that could be applied and no other, in the order
//! of their paths. All the text it holds is bounded by [`MAX_TEXTS`].

use super::build::{MAX_DEPTH, identity};
use super::eligible::{self, MAX_TEXT, Reason};
use super::index::{Entry, FileEntry, Identity, Index};
use super::store::failed;
use super::{Watch, tree};
use crate::error::ActionError;
use crowbar_ipc::root_helper::AppliedFileRule;
pub use crowbar_ipc::root_helper::SystemCopyFile;
use rustix::fs::{AtFlags, FileType, readlinkat, statat};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::File;
use std::io::Read;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

pub(super) const MAX_TEXTS: usize = 8 << 20;

/// What happened to a path in a copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemCopyChangeKind {
    Added,
    Changed,
    Removed,
}

/// One path that differs from the system the copy was made from. It holds
/// both sides, or the reason it cannot be applied.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemCopyChange {
    pub path: String,
    pub change: SystemCopyChangeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<SystemCopyFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<SystemCopyFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// How many paths a folder that was added or removed holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holds: Option<u64>,
}

impl SystemCopyChange {
    pub fn can_be_applied(&self) -> bool {
        self.reason.is_none()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Now {
    Folder { mode: u32, attributes: bool },
    Closed,
    File { mode: u32, identity: Identity },
    Link { target: OsString },
    Special,
}

const NOT_COMPARED: &str = "The copy was not compared.";

pub(super) type Tree = BTreeMap<PathBuf, Now>;

pub(super) fn read_tree(root: &File, watch: &Watch<'_>) -> Result<Tree, ActionError> {
    let mut tree = Tree::new();
    let names = tree::names(root).map_err(|error| failed("read the copy", error))?;
    read_folder((root, names), Path::new(""), 0, watch, &mut tree)?;
    let mode = root.metadata().map_err(|error| failed("read the copy", error))?.mode() & 0o7777;
    let attributes = tree::has_attributes(root);
    tree.insert(PathBuf::new(), Now::Folder { mode, attributes });
    Ok(tree)
}

pub(super) fn read_folder(
    (folder, names): (&File, Vec<OsString>),
    path: &Path,
    depth: usize,
    watch: &Watch<'_>,
    tree: &mut Tree,
) -> Result<(), ActionError> {
    let failed = |path: &Path, error: Errno| failed(&format!("read /{} in the copy", path.display()), error);
    for name in names {
        watch.check(NOT_COMPARED)?;
        let path = path.join(&name);
        let stat = match statat(folder, &name, AtFlags::SYMLINK_NOFOLLOW) {
            Err(Errno::ACCESS) => {
                tree.insert(path, Now::Closed);
                continue;
            }
            other => other.map_err(|error| failed(&path, error))?,
        };
        let mode = stat.st_mode & 0o7777;
        let now = match FileType::from_raw_mode(stat.st_mode) {
            FileType::Directory if depth >= MAX_DEPTH => Now::Closed,
            FileType::Directory => {
                let opened =
                    tree::open_folder(folder, &name).and_then(|held| tree::names(&held).map(|names| (held, names)));
                match opened {
                    Err(Errno::ACCESS | Errno::PERM | Errno::XDEV) => Now::Closed,
                    other => {
                        let (held, names) = other.map_err(|error| failed(&path, error))?;
                        read_folder((&held, names), &path, depth + 1, watch, tree)?;
                        Now::Folder {
                            mode,
                            attributes: tree::has_attributes(&held),
                        }
                    }
                }
            }
            FileType::RegularFile => Now::File {
                mode,
                identity: Identity {
                    inode: stat.st_ino,
                    size: u64::try_from(stat.st_size).unwrap_or_default(),
                    changed: (stat.st_ctime, i64::try_from(stat.st_ctime_nsec).unwrap_or_default()),
                },
            },
            FileType::Symlink => {
                let target = readlinkat(folder, &name, Vec::new()).map_err(|error| failed(&path, error))?;
                Now::Link {
                    target: OsString::from_vec(target.into_bytes()),
                }
            }
            _ => Now::Special,
        };
        tree.insert(path, now);
    }
    Ok(())
}

pub(super) trait Contents {
    fn before(&self, file: &FileEntry) -> std::io::Result<Box<dyn Read>>;
    fn after(&self, path: &Path, identity: Identity) -> Result<Box<dyn Read>, Reason>;
}

pub(super) struct Files<'a> {
    pub(super) kept: &'a File,
    pub(super) root: &'a File,
}

impl Contents for Files<'_> {
    fn before(&self, file: &FileEntry) -> std::io::Result<Box<dyn Read>> {
        let number = file.kept.ok_or(std::io::ErrorKind::NotFound)?;
        Ok(Box::new(tree::open_file(self.kept, Path::new(&number.to_string()))?))
    }

    fn after(&self, path: &Path, expected: Identity) -> Result<Box<dyn Read>, Reason> {
        let file = tree::open_file(self.root, path).map_err(|_| Reason::Unreadable)?;
        if tree::has_attributes(&file) {
            Err(AppliedFileRule::Attributes.into())
        } else if identity(&file).is_ok_and(|now| now == expected) {
            Ok(Box::new(file))
        } else {
            Err(Reason::Unreadable)
        }
    }
}

fn same(mut one: impl Read, mut other: impl Read, watch: &Watch<'_>) -> std::io::Result<bool> {
    let (mut a, mut b) = (Vec::new(), Vec::new());
    loop {
        if watch.over().is_some() {
            return Ok(false);
        }
        a.clear();
        b.clear();
        one.by_ref().take(64 << 10).read_to_end(&mut a)?;
        other.by_ref().take(64 << 10).read_to_end(&mut b)?;
        if a != b {
            return Ok(false);
        }
        if a.is_empty() {
            return Ok(true);
        }
    }
}

fn side(mode: u32, bytes: impl Read) -> Result<SystemCopyFile, Reason> {
    eligible::mode(mode)?;
    let mut text = Vec::new();
    bytes
        .take(MAX_TEXT + 1)
        .read_to_end(&mut text)
        .map_err(|_| Reason::Unreadable)?;
    Ok(SystemCopyFile {
        mode: format!("{mode:04o}"),
        text: eligible::text(text)?,
    })
}

type Sides = (Option<SystemCopyFile>, Option<SystemCopyFile>);

fn sides(path: &Path, before: Option<&Entry>, after: Option<&Now>, contents: &impl Contents) -> Result<Sides, Reason> {
    match (before, after) {
        (Some(Entry::LeftOut), _) => return Err(Reason::LeftOut),
        (_, Some(Now::Closed)) => return Err(Reason::Unreadable),
        (Some(Entry::Folder { .. }), _) | (_, Some(Now::Folder { .. })) => return Err(Reason::Folder),
        (Some(Entry::Link { .. }), _) | (_, Some(Now::Link { .. })) => return Err(Reason::Link),
        (_, Some(Now::Special)) => return Err(Reason::Special),
        _ => {}
    }
    eligible::path(path)?;
    let before = match before {
        Some(Entry::File(file)) => {
            if let Some(rule) = file.fixed {
                return Err(rule.into());
            }
            let bytes = contents.before(file).map_err(|_| Reason::Unreadable)?;
            Some(side(file.mode, bytes)?)
        }
        _ => None,
    };
    let after = match after {
        Some(Now::File { mode, identity }) => {
            eligible::mode(*mode)?;
            Some(side(*mode, contents.after(path, *identity)?)?)
        }
        _ => None,
    };
    Ok((before, after))
}

fn unchanged(path: &Path, before: &Entry, after: &Now, contents: &impl Contents, watch: &Watch<'_>) -> bool {
    match (before, after) {
        (Entry::Folder { mode: before }, Now::Folder { mode, attributes }) => before == mode && !attributes,
        (Entry::Link { target: before }, Now::Link { target: after }) => before == after,
        (
            Entry::File(file),
            Now::File {
                mode,
                identity: current,
            },
        ) => {
            file.mode == *mode
                && (file.identity == *current
                    || file.kept.is_some()
                        && file.identity.size == current.size
                        && match (contents.before(file), contents.after(path, *current)) {
                            (Ok(before), Ok(after)) => same(before, after, watch).unwrap_or(false),
                            _ => false,
                        })
        }
        _ => false,
    }
}

pub(super) fn compare(
    index: &Index,
    tree: &Tree,
    contents: &impl Contents,
    watch: &Watch<'_>,
) -> Result<Vec<SystemCopyChange>, ActionError> {
    let mut room = MAX_TEXTS;
    let mut paths: Vec<&PathBuf> = index.keys().chain(tree.keys()).collect();
    paths.sort_unstable();
    paths.dedup();
    let mut changes = Vec::new();
    let mut paths = paths.into_iter().peekable();
    while let Some(path) = paths.next() {
        watch.check(NOT_COMPARED)?;
        let (before, after) = (index.get(path), tree.get(path));
        let change = match (before, after) {
            (Some(Entry::LeftOut), None) => continue,
            (Some(Entry::LeftOut) | None, _) => SystemCopyChangeKind::Added,
            (Some(before), Some(after)) if unchanged(path, before, after, contents, watch) => continue,
            (Some(_), Some(_)) => SystemCopyChangeKind::Changed,
            (Some(_), None) => SystemCopyChangeKind::Removed,
        };
        let was_folder = matches!(before, Some(Entry::Folder { .. }));
        let is_folder = matches!(after, Some(Now::Folder { .. }));
        let mut holds = None;
        if matches!(after, Some(Now::Closed)) {
            while paths.next_if(|below| below.starts_with(path)).is_some() {}
        } else if was_folder != is_folder {
            let mut beneath = 0;
            while let Some(below) = paths.next_if(|below| below.starts_with(path)) {
                beneath += u64::from(tree.contains_key(below) || index.get(below) != Some(&Entry::LeftOut));
            }
            holds = Some(beneath);
        }
        let outside = !path.as_os_str().is_empty() && !path.starts_with("etc");
        let fitting = |sides: Sides| {
            let size = [&sides.0, &sides.1]
                .into_iter()
                .flatten()
                .map(|side| side.text.len())
                .sum();
            room = room.checked_sub(size).ok_or(Reason::TooMuch)?;
            Ok(sides)
        };
        let (sides, reason) = match sides(path, before, after, contents).and_then(fitting) {
            Ok(sides) => (sides, None),
            Err(reason) => (
                (None, None),
                Some(if outside {
                    AppliedFileRule::OutsideEtc.into()
                } else {
                    reason
                }),
            ),
        };
        changes.push(SystemCopyChange {
            path: format!("/{}", path.to_string_lossy()),
            change,
            before: sides.0,
            after: sides.1,
            reason: reason.map(|reason| reason.text().to_owned()),
            holds,
        });
    }
    watch.check(NOT_COMPARED)?;
    Ok(changes)
}

#[derive(Serialize)]
struct Set<'a> {
    version: u32,
    changes: Vec<Applied<'a>>,
}

#[derive(Serialize)]
struct Applied<'a> {
    path: &'a str,
    before: Option<&'a SystemCopyFile>,
    after: Option<&'a SystemCopyFile>,
}

pub(super) fn digest(changes: &[SystemCopyChange]) -> Result<String, ActionError> {
    let mut applied: Vec<_> = changes
        .iter()
        .filter(|change| change.can_be_applied())
        .map(|change| Applied {
            path: &change.path,
            before: change.before.as_ref(),
            after: change.after.as_ref(),
        })
        .collect();
    applied.sort_unstable_by_key(|change| change.path);
    let set = serde_json::to_vec(&Set {
        version: 1,
        changes: applied,
    })
    .map_err(|error| ActionError::internal(error.to_string()))?;
    Ok(format!("{:x}", Sha256::digest(set)))
}
