//! The checksum a download must match, from the source the recipe names:
//! a SHA-256, or a SHA-512 where that is all the origin publishes. Each
//! source is published by the origin the recipe pins.

pub(crate) mod github;
pub(crate) mod manifest;
pub(crate) mod sums;

use crate::vendor_apps::origin::{Asset, Release};
use crate::vendor_apps::recipe::{Checksum, with_version};

/// The kind of hash a checksum is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Algorithm {
    Sha256,
    Sha512,
}

impl Algorithm {
    /// Its name, as the command shows it.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Sha256 => "SHA-256",
            Self::Sha512 => "SHA-512",
        }
    }
}

/// The checksum a file must have, in lowercase hex, and where it was read.
pub(crate) struct Expected {
    pub(crate) algorithm: Algorithm,
    pub(crate) hex: String,
    pub(crate) source: String,
}

impl Expected {
    /// A SHA-256 read from `source`.
    pub(crate) fn sha256(hex: String, source: String) -> Expected {
        Expected {
            algorithm: Algorithm::Sha256,
            hex,
            source,
        }
    }

    /// Whether a file of these hashes is the one expected.
    pub(crate) fn matches(&self, hashes: &Hashes) -> bool {
        hashes.of(self.algorithm) == self.hex
    }
}

/// Both hashes of a file, in lowercase hex.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Hashes {
    pub(crate) sha256: String,
    pub(crate) sha512: String,
}

impl Hashes {
    pub(crate) fn of(&self, algorithm: Algorithm) -> &str {
        match algorithm {
            Algorithm::Sha256 => &self.sha256,
            Algorithm::Sha512 => &self.sha512,
        }
    }
}

/// The checksum `asset`, this machine's file, must have. `machine` is the
/// key the recipe's `assets` names it by.
pub(crate) fn expected(
    checksum: &Checksum,
    release: &Release,
    asset: &Asset,
    machine: &str,
) -> Result<Expected, String> {
    match checksum {
        Checksum::GithubDigest {} => github::expected(asset),
        Checksum::Sums { file } => {
            // Checksum files list basenames without the vendor site's directory prefix.
            let name = asset.name.rsplit('/').next().unwrap_or(&asset.name);
            sums::expected(release, &with_version(file, &release.tag), name)
        }
        Checksum::Manifest { file, field } => {
            manifest::expected(release, &with_version(file, &release.tag), field.for_machine(machine)?)
        }
        Checksum::Apt {} => apt(asset),
        Checksum::Manifests {} => from_manifest(asset),
    }
}

/// The checksum the machine's manifest gives the file, which the origin
/// read with the file's address.
fn from_manifest(asset: &Asset) -> Result<Expected, String> {
    let digest = asset.digest.as_deref().unwrap_or_default();
    let (algorithm, hex) = if let Some(hex) = digest.strip_prefix("sha512:") {
        (Algorithm::Sha512, sha512_hex(hex))
    } else if let Some(hex) = digest.strip_prefix("sha256:") {
        (Algorithm::Sha256, sha256_hex(hex))
    } else {
        (Algorithm::Sha256, None)
    };
    let hex = hex.ok_or_else(|| format!("the manifest gives no SHA-512 or SHA-256 for {}", asset.name))?;
    Ok(Expected {
        algorithm,
        hex,
        source: format!("the {} the manifest gives the file", algorithm.name()),
    })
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
    Ok(Expected::sha256(
        sha256,
        "the SHA256 the repository's index gives the package".into(),
    ))
}

/// A SHA-256 as 64 hex digits, in lowercase, or None.
pub(crate) fn sha256_hex(text: &str) -> Option<String> {
    hex_of_length(text, 64)
}

/// A SHA-512 as 128 hex digits, in lowercase, or None.
pub(crate) fn sha512_hex(text: &str) -> Option<String> {
    hex_of_length(text, 128)
}

fn hex_of_length(text: &str, length: usize) -> Option<String> {
    (text.len() == length && text.chars().all(|c| c.is_ascii_hexdigit())).then(|| text.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(digest: Option<&str>) -> Asset {
        Asset {
            name: "cli_linux_x64.tar.gz".into(),
            key: Some("linux_amd64.json".into()),
            url: "https://example.org/cli_linux_x64.tar.gz".into(),
            digest: digest.map(String::from),
        }
    }

    #[test]
    fn a_manifest_s_sha512_or_sha256_is_taken_with_its_kind() {
        let got = from_manifest(&asset(Some(&format!("sha512:{}", "A".repeat(128))))).unwrap();
        assert_eq!((got.algorithm, got.hex), (Algorithm::Sha512, "a".repeat(128)));
        assert_eq!(got.source, "the SHA-512 the manifest gives the file");
        let got = from_manifest(&asset(Some(&format!("sha256:{}", "b".repeat(64))))).unwrap();
        assert_eq!((got.algorithm, got.hex), (Algorithm::Sha256, "b".repeat(64)));
    }

    #[test]
    fn a_manifest_s_checksum_of_the_wrong_length_or_none_is_refused() {
        for digest in [
            None,
            Some(format!("sha512:{}", "a".repeat(64))),
            Some(format!("sha256:{}", "a".repeat(128))),
            Some(format!("md5:{}", "a".repeat(32))),
            Some(format!("sha512:{}", "g".repeat(128))),
        ] {
            assert!(from_manifest(&asset(digest.as_deref())).is_err(), "{digest:?}");
        }
    }

    #[test]
    fn a_file_matches_only_by_the_hash_of_the_kind_expected() {
        let hashes = Hashes {
            sha256: "1".repeat(64),
            sha512: "2".repeat(128),
        };
        assert!(Expected::sha256("1".repeat(64), String::new()).matches(&hashes));
        let sha512 = Expected {
            algorithm: Algorithm::Sha512,
            hex: "2".repeat(128),
            source: String::new(),
        };
        assert!(sha512.matches(&hashes));
        let wrong = Expected {
            algorithm: Algorithm::Sha512,
            hex: "1".repeat(64),
            source: String::new(),
        };
        assert!(!wrong.matches(&hashes));
    }
}
