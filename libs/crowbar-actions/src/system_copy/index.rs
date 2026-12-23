// SPDX-License-Identifier: MIT
//! What a copy held when it was made, kept beside it to compare with later.
//!
//! Root in the copy can set back every time of a file but when it was last
//! changed, so a file with the same [`Identity`] is the same file, unread. Of
//! each file under `/etc` a second, unchanged copy is kept, by its number. The
//! root folder itself is the empty path.

use crowbar_ipc::root_helper::AppliedFileRule;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Entry {
    Folder { mode: u32 },
    File(FileEntry),
    Link { target: OsString },
    LeftOut,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FileEntry {
    pub(super) mode: u32,
    pub(super) identity: Identity,
    pub(super) kept: Option<u64>,
    pub(super) fixed: Option<AppliedFileRule>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Identity {
    pub(super) inode: u64,
    pub(super) size: u64,
    pub(super) changed: (i64, i64),
}

pub(super) type Index = BTreeMap<PathBuf, Entry>;

const HEADER: &[u8] = b"crowbaros system copy 1\0";
const FIXED: [(&str, AppliedFileRule); 3] = [
    ("owner", AppliedFileRule::Owner),
    ("names", AppliedFileRule::Names),
    ("attributes", AppliedFileRule::Attributes),
];

pub(super) fn encode(index: &Index) -> Vec<u8> {
    let mut out = HEADER.to_vec();
    for (path, entry) in index {
        let (facts, target) = match entry {
            Entry::Folder { mode } => (format!("folder {mode}"), OsStr::new("")),
            Entry::Link { target } => ("link".to_owned(), target.as_os_str()),
            Entry::LeftOut => ("left-out".to_owned(), OsStr::new("")),
            Entry::File(file) => {
                let Identity { inode, size, changed } = file.identity;
                let kept = file.kept.map_or_else(|| "-".to_owned(), |kept| kept.to_string());
                let fixed = FIXED
                    .iter()
                    .find(|(_, rule)| Some(*rule) == file.fixed)
                    .map_or("-", |(word, _)| word);
                (
                    format!(
                        "file {} {inode} {size} {} {} {kept} {fixed}",
                        file.mode, changed.0, changed.1
                    ),
                    OsStr::new(""),
                )
            }
        };
        for part in [facts.as_bytes(), path.as_os_str().as_bytes(), target.as_bytes()] {
            out.extend_from_slice(part);
            out.push(0);
        }
    }
    out
}

fn entry(facts: &str, target: &[u8]) -> Option<Entry> {
    let mut words = facts.split(' ');
    let entry = match words.next()? {
        "folder" => Entry::Folder {
            mode: words.next()?.parse().ok()?,
        },
        "link" => Entry::Link {
            target: OsStr::from_bytes(target).to_owned(),
        },
        "left-out" => Entry::LeftOut,
        "file" => Entry::File(FileEntry {
            mode: words.next()?.parse().ok()?,
            identity: Identity {
                inode: words.next()?.parse().ok()?,
                size: words.next()?.parse().ok()?,
                changed: (words.next()?.parse().ok()?, words.next()?.parse().ok()?),
            },
            kept: match words.next()? {
                "-" => None,
                kept => Some(kept.parse().ok()?),
            },
            fixed: match words.next()? {
                "-" => None,
                fixed => Some(FIXED.iter().find(|(word, _)| *word == fixed)?.1),
            },
        }),
        _ => return None,
    };
    words.next().is_none().then_some(entry)
}

pub(super) fn decode(bytes: &[u8]) -> Option<Index> {
    let body = bytes.strip_prefix(HEADER)?;
    let mut index = Index::new();
    if body.is_empty() {
        return Some(index);
    }
    let mut parts = body.strip_suffix(b"\0")?.split(|byte| *byte == 0);
    while let Some(facts) = parts.next() {
        let path = Path::new(OsStr::from_bytes(parts.next()?)).to_owned();
        let entry = entry(std::str::from_utf8(facts).ok()?, parts.next()?)?;
        index.insert(path, entry);
    }
    Some(index)
}
