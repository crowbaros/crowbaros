mod erase;
mod inspect;
mod inventory;
mod storage;

pub(in crate::project) use inspect::{GitFiles, git_files};
pub(crate) use storage::storage;

use super::git::{CHECK_GIT, OTHER_GIT_WORK};
use super::stage::{self, DIRECTORY};
use super::{File, Path, ProjectCopy, ProjectError, Result, failure, identity};
use crowbar_protocol::lever::{CopyReview, CopyWork, ReviewedCopy};
#[cfg(test)]
pub(crate) use erase::remove;
pub(crate) use erase::{Outcome, remove_if_applied};
use rustix::fs::{Mode, OFlags, ResolveFlags, openat2};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::Instant;

pub(crate) const REMOVING: &str = "Lever is removing this copy. Start a new thread in the project to continue.";
pub(crate) const RESERVED: &str = "A launch or its setup is using this copy. Finish it first.";
pub(crate) const CHANGED: &str = "The copy or its work changed. Review it again before removing it.";
const REPLACED: &str = "The copy’s folder was replaced or is a link. Lever left it alone. Check its location.";
const UNCHECKED: &str = "Lever couldn’t check every file. Check access to both folders and try again.";
const IN_USE: &str = "A command is using a folder in this copy. Close it or wait for it to finish.";
const PREPARED: &str = "prepared-";
const REVIEW_BACKUP: &str =
    "This copy holds files from a review update. Keep the copy and check those files before removing it.";

pub(crate) struct Check {
    automatic: bool,
    occupied: std::io::Result<HashSet<(u64, u64)>>,
}

impl Check {
    pub(crate) fn new(automatic: bool, harnesses: &[(u32, u64)]) -> Self {
        Self {
            automatic,
            occupied: crate::sys::working_folders_except(harnesses),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Plan {
    pub(crate) review: CopyReview,
    pub(crate) users: Vec<Vec<String>>,
    pub(crate) parents: Vec<String>,
    pub(crate) used: Vec<bool>,
    pub(crate) prepared_only: BTreeSet<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct Inspection {
    pub(crate) review: CopyReview,
    pub(crate) seals: Vec<String>,
    git: BTreeMap<String, inspect::GitReview>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Removal {
    pub(crate) batch: String,
    pub(crate) nonce: String,
    pub(crate) seal: String,
    pub(crate) used: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) automatic: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Approved {
    pub(crate) copy: ProjectCopy,
    pub(crate) removal: Removal,
}

pub(crate) struct Recovery {
    pub(crate) pending: Vec<Approved>,
    pub(crate) held: bool,
}

#[derive(Default)]
pub(crate) struct Settled {
    pub(crate) threads: BTreeSet<String>,
    pub(crate) groups: BTreeSet<(String, String)>,
}

impl Inspection {
    pub(in crate::project) fn check_git(&mut self) {
        for row in &mut self.review.copies {
            let Some(inspect::GitReview {
                original,
                files,
                named_hooks,
            }) = self.git.remove(&row.copy.id)
            else {
                continue;
            };
            let mut changed = match original {
                Some(original) => files
                    .keys()
                    .chain(original.keys())
                    .filter(|name| original.get(*name) != files.get(*name))
                    .cloned()
                    .collect::<BTreeSet<_>>(),
                None => BTreeSet::from([".git".to_string()]),
            };
            if changed.is_empty() {
                continue;
            }
            let (edits, paths, commits, revisions) = match std::mem::take(&mut row.work) {
                CopyWork::Unique {
                    edits,
                    paths,
                    commits,
                    revisions,
                } => (edits, paths, commits, revisions),
                _ => Default::default(),
            };
            let edits = edits + changed.difference(&named_hooks).count() as u64;
            changed.extend(named_hooks);
            row.work = CopyWork::Unique {
                edits,
                paths: inspect::examples(&changed, &paths),
                commits,
                revisions,
            };
        }
    }

    pub(crate) fn clean(&self) -> bool {
        self.git.is_empty()
            && !self.review.discard
            && matches!(self.review.copies.as_slice(), [row] if row.blocked.is_none() && row.work == CopyWork::Clean)
    }
}

impl Plan {
    fn reserved(&self, row: &ReviewedCopy, seal: &str) -> bool {
        self.prepared_only.contains(&row.copy.id) && !seal.starts_with(PREPARED)
    }

    pub(in crate::project) fn inspect(
        &self,
        check: &Check,
        start: impl FnMut(&ProjectCopy) -> Option<GitFiles>,
    ) -> Inspection {
        let mut inspection = inspect(self.review.clone(), check, start);
        for (row, seal) in inspection.review.copies.iter_mut().zip(&inspection.seals) {
            if self.reserved(row, seal) {
                row.blocked.get_or_insert_with(|| RESERVED.into());
            }
        }
        inspection
    }

    pub(crate) fn approved(&self, seals: &[String]) -> Result<Vec<Approved>> {
        if matches!(
            self.review.target,
            crowbar_protocol::lever::ReviewCopies::Project { .. }
        ) || self.review.copies.len() != seals.len()
            || self.used.len() != seals.len()
            || seals.is_empty()
        {
            return Err(failure(CHANGED));
        }
        let batch = crate::sys::random_hex(16);
        self.review
            .copies
            .iter()
            .zip(&self.used)
            .zip(seals)
            .map(|((row, used), seal)| {
                if row.blocked.is_some() || seal.is_empty() || self.reserved(row, seal) {
                    return Err(failure(CHANGED));
                }
                Ok(Approved {
                    copy: row.copy.clone(),
                    removal: Removal {
                        batch: batch.clone(),
                        nonce: crate::sys::random_hex(16),
                        seal: seal.clone(),
                        used: *used,
                        automatic: false,
                    },
                })
            })
            .collect()
    }
}

fn under(dir: &File, name: &Path, flags: OFlags) -> rustix::io::Result<File> {
    let resolve = ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV;
    openat2(dir, name, flags, Mode::empty(), resolve).map(File::from)
}

fn root(parent: &File, name: &str, copy: &ProjectCopy) -> Result<Option<File>> {
    let directory = match under(parent, Path::new(name), DIRECTORY) {
        Ok(dir) => dir,
        Err(Errno::NOENT) => return Ok(None),
        Err(_) => return Err(failure(REPLACED)),
    };
    if identity(&directory)? != copy.working.identity {
        return Err(failure(REPLACED));
    }
    Ok(Some(directory))
}

fn parent(copy: &ProjectCopy) -> Result<Option<File>> {
    let path = Path::new(&copy.working.path);
    if !copy.id.starts_with("c-")
        || !copy.id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        || path.file_name().is_none_or(|id| id != copy.id.as_str())
        || copy.working.identity == copy.source.identity
    {
        return Err(failure(REPLACED));
    }
    let parent = path.parent().ok_or_else(|| failure(REPLACED))?;
    stage::copies_folder(parent).map_err(|_| failure(REPLACED))
}

fn prepared_name(copy: &ProjectCopy) -> String {
    format!(".preparing-{}", copy.id)
}

fn measure(
    row: &mut ReviewedCopy,
    until: Instant,
    check: &Check,
    git: &mut BTreeMap<String, inspect::GitReview>,
    start: &mut impl FnMut(&ProjectCopy) -> Option<GitFiles>,
) -> Result<String> {
    let copy = &row.copy;
    let opened = parent(copy)?;
    let dir = opened
        .as_ref()
        .map(|parent| root(parent, &copy.id, copy))
        .transpose()?
        .flatten();
    let mut path = Path::new(&copy.working.path).to_owned();
    let mut prefix = "";
    let dir = if let (None, Some(parent)) = (&dir, &opened) {
        let name = prepared_name(copy);
        let prepared = root(parent, &name, copy)?;
        if prepared.is_some() {
            if check.automatic || !matches!(copy.start, super::CopyStart::RecoveryPoint(_)) {
                return Err(failure("This copy is still being prepared. Wait for it to finish."));
            }
            path.set_file_name(name);
            prefix = PREPARED;
        }
        prepared
    } else {
        dir
    };
    let Some(dir) = dir else {
        row.bytes = Some(0);
        row.work = CopyWork::Missing;
        return Ok("missing".into());
    };
    let measured = inspect::measure(
        copy,
        &dir,
        &path,
        until,
        inventory::Inventory::default(),
        check,
        copy.git.as_ref().and_then(|_| start(copy)),
    )?;
    row.bytes = Some(measured.bytes);
    row.work = measured.work;
    if copy.git.is_some() {
        git.insert(copy.id.clone(), measured.git);
    }
    Ok(format!("{prefix}{}", measured.seal))
}

pub(super) fn inspect(
    mut review: CopyReview,
    check: &Check,
    mut start: impl FnMut(&ProjectCopy) -> Option<GitFiles>,
) -> Inspection {
    let until = Instant::now() + super::TIME_LIMIT;
    let mut git = BTreeMap::new();
    let seals = review
        .copies
        .iter_mut()
        .map(|row| {
            measure(row, until, check, &mut git, &mut start).unwrap_or_else(|error| {
                let message = match error.message() {
                    IN_USE => IN_USE,
                    REPLACED => REPLACED,
                    CHANGED => CHANGED,
                    CHECK_GIT => CHECK_GIT,
                    OTHER_GIT_WORK => OTHER_GIT_WORK,
                    REVIEW_BACKUP => REVIEW_BACKUP,
                    _ => UNCHECKED,
                };
                row.blocked.get_or_insert_with(|| message.to_owned());
                String::new()
            })
        })
        .collect();
    Inspection { review, seals, git }
}
