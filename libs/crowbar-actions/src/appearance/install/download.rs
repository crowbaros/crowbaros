// SPDX-License-Identifier: MIT

use super::{AppearancePaths, MAX_ARCHIVE_BYTES, Publication, Staging, ThemePackagesPort, archive, verify_digest};
use crate::{ActionError, appearance::hex};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, io::Read, os::unix::fs::MetadataExt, path::PathBuf};

const RECEIPT: &str = "source.json";
const DATA: &str = "theme.tar.gz";
const CANCELLED: &str = "Download cancelled.";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeDownloadArgs {
    pub repository: String,
    pub revision: String,
    pub sha256: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct DownloadReport {
    pub download: String,
    pub bytes: usize,
}

impl ThemeDownloadArgs {
    pub fn archive_url(&self) -> Result<String, ActionError> {
        let invalid =
            || ActionError::invalid_input("Use https://github.com/OWNER/REPO, a full commit ID and a SHA-256 digest.");
        let path = super::Remote::project(&self.repository, &self.revision).ok_or_else(invalid)?;
        if !hex(&self.sha256, 64) {
            return Err(invalid());
        }
        Ok(format!("https://codeload.github.com/{path}/tar.gz/{}", self.revision))
    }

    fn receipt(&self) -> Result<(String, Vec<u8>), ActionError> {
        self.archive_url()?;
        let bytes = serde_json::to_vec(self).map_err(|_| ActionError::internal("Cannot record the source."))?;
        Ok((format!("{:x}", Sha256::digest(&bytes)), bytes))
    }
}

fn downloads(paths: &AppearancePaths) -> PathBuf {
    paths.config_dir().join("theme-downloads")
}

pub(super) fn cached(paths: &AppearancePaths, key: &str) -> Result<(ThemeDownloadArgs, Vec<u8>), ActionError> {
    let changed = || ActionError::conflict("This download is missing or changed. Check the pinned source.");
    if !hex(key, 64) {
        return Err(ActionError::invalid_input("Choose an ID from theme download."));
    }
    let root = downloads(paths).join(key);
    crowbar_fs::refuse_symlink_ancestors(&root).map_err(|_| changed())?;
    let (file, meta) =
        crowbar_fs::open_regular_beneath_nofollow(&root, RECEIPT.as_ref(), Some(1024)).map_err(|_| changed())?;
    if meta.nlink() != 1 || meta.mode() & 0o7111 != 0 {
        return Err(changed());
    }
    let mut bytes = Vec::new();
    file.take(1025).read_to_end(&mut bytes).map_err(|_| changed())?;
    let args: ThemeDownloadArgs = serde_json::from_slice(&bytes).map_err(|_| changed())?;
    let (digest, expected) = args.receipt().map_err(|_| changed())?;
    if digest != key || bytes != expected {
        return Err(changed());
    }
    let (data, _) = archive::read_archive(&root.join(DATA), Some(&args.sha256)).map_err(|_| changed())?;
    Ok((args, data))
}

/// Save one pinned archive privately for a separate offline install.
pub fn download(
    paths: &AppearancePaths,
    args: &ThemeDownloadArgs,
    port: Option<&dyn ThemePackagesPort>,
    cancelled: &dyn Fn() -> bool,
) -> Result<DownloadReport, ActionError> {
    let (download, receipt) = args.receipt()?;
    let parent = downloads(paths);
    if parent.join(&download).symlink_metadata().is_ok() {
        let (_, data) = cached(paths, &download)?;
        return Ok(DownloadReport {
            download,
            bytes: data.len(),
        });
    }
    if cancelled() {
        return Err(ActionError::conflict(CANCELLED));
    }
    let port = port.ok_or_else(|| ActionError::unavailable("Downloads are unavailable."))?;
    let data = receive(port.fetch(args)?, cancelled)?;
    let bytes = data.len();
    verify_digest(Some(&args.sha256), &format!("{:x}", Sha256::digest(&data)))?;
    let files = BTreeMap::from([(DATA.into(), data), (RECEIPT.into(), receipt)]);
    if let Publication::Taken = Staging::prepare(&parent, files)?.publish(&download, cancelled)? {
        cached(paths, &download)?;
    }
    Ok(DownloadReport { download, bytes })
}

fn receive(mut reader: impl Read, cancelled: &dyn Fn() -> bool) -> Result<Vec<u8>, ActionError> {
    let mut data = Vec::new();
    let mut buffer = [0; 32768];
    loop {
        if cancelled() {
            return Err(ActionError::conflict(CANCELLED));
        }
        let n = reader
            .read(&mut buffer)
            .map_err(|_| ActionError::unavailable("The theme download was interrupted."))?;
        if n == 0 {
            break;
        }
        let size = data.len() + n;
        if size > MAX_ARCHIVE_BYTES as usize {
            return Err(ActionError::invalid_input("The theme archive exceeds 136 MiB."));
        }
        if size > data.capacity() {
            let capacity = size.next_power_of_two().min(MAX_ARCHIVE_BYTES as usize);
            data.try_reserve_exact(capacity - data.len())
                .map_err(|_| ActionError::unavailable("Not enough memory to download the theme."))?;
        }
        data.extend_from_slice(&buffer[..n]);
    }
    Ok(data)
}

#[test]
fn a_small_theme_download_only_reserves_space_for_a_small_read() {
    let data = receive(b"archive".as_slice(), &|| false).unwrap();
    assert_eq!(data, b"archive");
    assert!(data.capacity() <= 32768, "reserved {} bytes", data.capacity());
}
