use super::super::TIME_LIMIT;
use super::{CHANGED, DIRECTORY, File, Path, Result, UNCHECKED, failure, inspect, inventory, stage, under};
use crate::project::entries::unchanged;
use crowbar_protocol::lever::CopyStorage;
use rustix::fs::{AtFlags, Dir, FileType, statat};
use std::collections::HashSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::time::Instant;

struct Walk {
    total: CopyStorage,
    links: HashSet<(u64, u64)>,
    until: Instant,
    remaining: usize,
}

impl Walk {
    fn folder(&mut self, dir: &File, at: &Path, depth: usize) -> Result<()> {
        if depth > inspect::DEPTH {
            return Err(failure(UNCHECKED));
        }
        let before = dir.metadata()?;
        for entry in Dir::read_from(dir)? {
            let entry = entry?;
            let name = OsStr::from_bytes(entry.file_name().to_bytes());
            if name == "." || name == ".." {
                continue;
            }
            if self.remaining == 0 || Instant::now() >= self.until {
                return Err(failure(UNCHECKED));
            }
            self.remaining -= 1;
            let Ok(stat) = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) else {
                self.total.incomplete = true;
                continue;
            };
            if stat.st_dev != before.dev() {
                self.total.incomplete = true;
                continue;
            }
            if stat.st_nlink <= 1 || self.links.insert((stat.st_dev, stat.st_ino)) {
                self.total.bytes = self
                    .total
                    .bytes
                    .saturating_add((stat.st_blocks as u64).saturating_mul(512));
            }
            if depth == 2 && at.ends_with(".git") && name == "lever-update" {
                self.total.review_updates += 1;
            }
            if FileType::from_raw_mode(stat.st_mode) != FileType::Directory {
                continue;
            }
            if depth == 0 {
                let bytes = name.as_bytes();
                if bytes.starts_with(b"c-") {
                    self.total.copies += 1;
                } else if bytes.starts_with(b".preparing-") {
                    self.total.prepared += 1;
                } else if [b".removing-".as_slice(), b".review-", b".discard-"]
                    .iter()
                    .any(|prefix| bytes.starts_with(prefix))
                {
                    self.total.removing += 1;
                }
            }
            let child = under(dir, Path::new(name), DIRECTORY)
                .map_err(Into::into)
                .and_then(|sub| {
                    let meta = sub.metadata()?;
                    if meta.ino() != stat.st_ino || meta.dev() != stat.st_dev {
                        return Err(failure(CHANGED));
                    }
                    self.folder(&sub, &at.join(name), depth + 1)
                });
            self.total.incomplete |= child.is_err();
        }
        unchanged(dir, &before)
    }
}

pub(crate) fn storage(copies: &Path) -> CopyStorage {
    let mut walk = Walk {
        total: CopyStorage::default(),
        links: HashSet::new(),
        until: Instant::now() + TIME_LIMIT,
        remaining: inventory::MAX_FILES,
    };
    let scanned = stage::copies_folder(copies).and_then(|root| {
        if let Some(dir) = root {
            walk.folder(&dir, Path::new(""), 0)?;
        }
        Ok(())
    });
    walk.total.incomplete |= scanned.is_err();
    walk.total
}
