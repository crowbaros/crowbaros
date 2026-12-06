//! The SHA-256 a download must match, from the source the recipe names.
//! Each source is published by the origin the recipe pins.

pub mod github;
pub mod manifest;
pub mod sums;

use crate::vendor_apps::origin::{Asset, Release};
use crate::vendor_apps::recipe::{Checksum, with_version};

/// The SHA-256 a file must have, and where it was read.
pub struct Expected {
    pub sha256: String,
    pub source: String,
}

/// The SHA-256 `asset`, this machine's file, must have. `machine` is the
/// key the recipe's `assets` names it by.
pub fn expected(checksum: &Checksum, release: &Release, asset: &Asset, machine: &str) -> Result<Expected, String> {
    match checksum {
        Checksum::GithubDigest {} => github::expected(asset),
        Checksum::Sums { file } => {
            // A file of checksums names each file without the folder a
            // vendor's site keeps it in.
            let name = asset.name.rsplit('/').next().unwrap_or(&asset.name);
            sums::expected(release, &with_version(file, &release.tag), name)
        }
        Checksum::Manifest { file, field } => {
            manifest::expected(release, &with_version(file, &release.tag), field.for_machine(machine)?)
        }
        Checksum::Apt {} => apt(asset),
    }
}

/// The SHA-256 an apt repository's index gives the package, which the
/// origin read with the rest of its entry.
fn apt(asset: &Asset) -> Result<Expected, String> {
    let sha256 = asset
        .digest
        .as_deref()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .and_then(sha256_hex)
        .ok_or_else(|| format!("the repository's index gives no SHA-256 for {}", asset.name))?;
    Ok(Expected {
        sha256,
        source: "the SHA256 the repository's index gives the package".into(),
    })
}

/// A SHA-256 as 64 hex digits, in lowercase, or None.
pub fn sha256_hex(text: &str) -> Option<String> {
    (text.len() == 64 && text.chars().all(|c| c.is_ascii_hexdigit())).then(|| text.to_ascii_lowercase())
}
