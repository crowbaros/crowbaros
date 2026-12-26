//! The digest GitHub's API gives a release file: `sha256:<hex>`.

use crate::digest::{Expected, sha256_hex};
use crate::origin::Asset;

pub(crate) fn expected(asset: &Asset, is_from_github: bool) -> Result<Expected, String> {
    let digest = asset
        .digest
        .as_deref()
        .ok_or_else(|| format!("GitHub gives no digest for {}, so it cannot be checked", asset.name))?;
    let sha256 = digest
        .strip_prefix("sha256:")
        .and_then(sha256_hex)
        .ok_or_else(|| format!("GitHub's digest for {} is not a SHA-256: {digest:?}", asset.name))?;
    let source = if is_from_github {
        "GitHub's checksum for the file"
    } else {
        "the checksum its release gives the file"
    };
    Ok(Expected::sha256(sha256, source.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(digest: Option<&str>) -> Asset {
        Asset {
            name: "codex.tar.gz".into(),
            key: None,
            url: "https://example.org/codex.tar.gz".into(),
            digest: digest.map(String::from),
            size: None,
        }
    }

    #[test]
    fn a_sha256_digest_is_taken() {
        let hex = "A".repeat(64);
        let digest = format!("sha256:{hex}");
        for (is_from_github, source) in [
            (true, "GitHub's checksum for the file"),
            (false, "the checksum its release gives the file"),
        ] {
            let expected = expected(&asset(Some(&digest)), is_from_github).unwrap();
            assert_eq!((expected.hex, expected.source.as_str()), ("a".repeat(64), source));
        }
    }

    #[test]
    fn no_digest_or_another_kind_is_refused() {
        assert!(expected(&asset(None), true).is_err());
        assert!(expected(&asset(Some(&format!("sha512:{}", "a".repeat(128)))), true).is_err());
        assert!(expected(&asset(Some("sha256:abc")), true).is_err());
    }
}
