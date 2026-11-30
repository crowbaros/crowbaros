//! The SHA-256 a download must match, from the source the recipe names.
//! Each source is published by the origin the recipe pins.

pub mod github;
pub mod sums;

use crate::origin::{Asset, Release};
use crate::recipe::Checksum;

/// The SHA-256 a file must have, and where it was read.
pub struct Expected {
    pub sha256: String,
    pub source: String,
}

pub fn expected(checksum: &Checksum, release: &Release, asset: &Asset) -> Result<Expected, String> {
    match checksum {
        Checksum::GithubDigest {} => github::expected(asset),
        Checksum::Sums { file } => sums::expected(release, file, &asset.name),
        Checksum::Manifest { .. } => {
            Err("a checksum from a JSON manifest (`checksum.source = \"manifest\"`) is not supported yet".into())
        }
    }
}

/// A SHA-256 as 64 hex digits, in lowercase, or None.
pub fn sha256_hex(text: &str) -> Option<String> {
    (text.len() == 64 && text.chars().all(|c| c.is_ascii_hexdigit())).then(|| text.to_ascii_lowercase())
}
