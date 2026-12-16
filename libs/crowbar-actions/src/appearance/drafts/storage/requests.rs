// SPDX-License-Identifier: MIT

use super::{ActionError, AppearancePaths, Draft, DraftInfo, MAX_MANIFEST, Record, directory, revision};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

const PREFIX: &str = ".warmer-";
const LIMIT: usize = 3 * MAX_MANIFEST;

fn valid(key: &str) -> bool {
    key.len() == 24 && key.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn draft_id(key: &str, index: usize) -> String {
    format!("warm-{key}-{}", index + 1)
}

fn read(root: &Path, key: &str) -> Result<[Record; 3], ActionError> {
    if !valid(key) {
        return Err(ActionError::invalid_input("Invalid suggestion ID."));
    }
    let path = root.join(format!("{PREFIX}{key}"));
    let invalid = || ActionError::corrupt_state("This set of suggestions is damaged.");
    let bytes = crowbar_fs::read_regular_bounded(&path, LIMIT as u64).map_err(|err| match err {
        crowbar_fs::ReadError::NotFound(_) => ActionError::unavailable("These suggestions are no longer available."),
        _ => invalid(),
    })?;
    let records: [Record; 3] = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    for (i, row) in records.iter().enumerate() {
        if !row.valid(&draft_id(key, i))
            || row.design.revision != 1
            || row.design.suggestion.as_deref() != Some(key)
            || !row.assets.is_empty()
        {
            return Err(invalid());
        }
    }
    Ok(records)
}

fn temporary(root: &Path, id: &str) -> bool {
    root.join(id)
        .symlink_metadata()
        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

pub(super) fn find(root: &Path, id: &str) -> Option<Result<Record, ActionError>> {
    let (key, index) = id.strip_prefix("warm-")?.split_once('-')?;
    if !valid(key) || !matches!(index, "1" | "2" | "3") || !temporary(root, id) {
        return None;
    }
    Some(read(root, key).and_then(|rows| {
        rows.into_iter()
            .find(|r| r.design.id == id)
            .ok_or_else(|| ActionError::unavailable("Draft not found."))
    }))
}

pub(super) fn list(root: &Path, file: &str) -> Option<Vec<Record>> {
    let key = file.strip_prefix(PREFIX)?;
    Some(
        read(root, key)
            .into_iter()
            .flatten()
            .filter(|r| temporary(root, &r.design.id))
            .collect(),
    )
}

/// Dismiss one set of alternatives. Independently saved edits remain ordinary drafts.
pub fn cancel_suggestions(paths: &AppearancePaths, request: &str) -> Result<usize, ActionError> {
    let root = directory(paths)?;
    let _lock = revision::lock(paths)?;
    let rows = read(&root, request)?;
    let count = rows.iter().filter(|r| temporary(&root, &r.design.id)).count();
    let path = root.join(format!("{PREFIX}{request}"));
    fs::remove_file(&path).map_err(revision::store_error)?;
    let _ = crowbar_fs::sync_parent_dir(&path);
    Ok(count)
}

pub(in crate::appearance::drafts) fn publish(
    paths: &AppearancePaths,
    drafts: &[Draft; 3],
) -> Result<(String, [DraftInfo; 3]), ActionError> {
    let root = directory(paths)?;
    crowbar_fs::ensure_dir(&root, 0o700).map_err(revision::store_error)?;
    let mut file = tempfile::Builder::new()
        .prefix(".writing-")
        .rand_bytes(24)
        .tempfile_in(&root)
        .map_err(revision::store_error)?;
    let random = file.path().file_name().unwrap_or_default().as_encoded_bytes();
    let key = format!("{:x}", Sha256::digest(random))[..24].to_owned();
    let records: [_; 3] = std::array::from_fn(|i| {
        let info = DraftInfo::new(&drafts[i], draft_id(&key, i), 1, Some(key.clone()));
        Record::new(&drafts[i], info, Vec::new())
    });
    if records.iter().any(|r| !temporary(&root, &r.design.id)) {
        return Err(ActionError::conflict("Please request another set of suggestions."));
    }
    let bytes =
        serde_json::to_vec(&records).map_err(|_| ActionError::internal("Could not store these suggestions."))?;
    if bytes.len() > LIMIT {
        return Err(ActionError::invalid_input("These suggestions are too large."));
    }
    file.write_all(&bytes)
        .and_then(|()| file.as_file().sync_all())
        .map_err(revision::store_error)?;
    let path = root.join(format!("{PREFIX}{key}"));
    file.persist_noclobber(&path)
        .map_err(|e| revision::store_error(e.error))?;
    let _ = crowbar_fs::sync_parent_dir(&path);
    Ok((key, records.map(|r| r.design)))
}
