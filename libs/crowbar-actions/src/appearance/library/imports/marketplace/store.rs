// SPDX-License-Identifier: MIT

use super::{Catalog, MAX_CATALOG};
use crate::curl::is_etag;
use std::{
    io::{self, Read as _, Write as _},
    path::Path,
    time::SystemTime,
};

const FILE: &str = "catalog.json";
const HEAD: usize = 1024;

pub(super) fn load(folder: &Path) -> Option<Catalog> {
    let limit = MAX_CATALOG + HEAD as u64;
    let (file, meta) = crowbar_fs::open_regular_beneath_nofollow(folder, Path::new(FILE), Some(limit)).ok()?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(limit).read_to_end(&mut bytes).ok()?;
    let line = bytes.iter().take(HEAD).position(|&b| b == b'\n')?;
    let etag = std::str::from_utf8(&bytes[..line]).ok()?;
    let etag = is_etag(etag).then(|| etag.to_owned());
    Some(
        Catalog::read(&bytes[line + 1..], etag)
            .ok()?
            .confirmed_at(meta.modified().ok()?),
    )
}

pub(super) fn save(folder: &Path, body: &[u8], etag: Option<&str>) -> io::Result<()> {
    crowbar_fs::ensure_dir(folder, 0o700)?;
    let mut bytes = Vec::with_capacity(body.len() + HEAD);
    writeln!(bytes, "{}", etag.unwrap_or_default())?;
    bytes.extend_from_slice(body);
    crowbar_fs::write_private_atomic(&folder.join(FILE), &bytes)
}

pub(super) fn confirm(folder: &Path) {
    if let Ok((file, _)) = crowbar_fs::open_regular_beneath_nofollow(folder, Path::new(FILE), None) {
        let _ = file.set_modified(SystemTime::now());
    }
}
