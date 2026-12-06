//! GitHub's own digest of a release file: `sha256:<hex>`.

use super::{Expected, sha256_hex};
use crate::vendor_apps::origin::Asset;

pub fn expected(asset: &Asset) -> Result<Expected, String> {
    let digest = asset
        .digest
        .as_deref()
        .ok_or_else(|| format!("GitHub gives no digest for {}, so it cannot be checked", asset.name))?;
    let sha256 = digest
        .strip_prefix("sha256:")
        .and_then(sha256_hex)
        .ok_or_else(|| format!("GitHub's digest for {} is not a SHA-256: {digest:?}", asset.name))?;
    Ok(Expected {
        sha256,
        source: "GitHub's digest of the file".into(),
    })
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
        }
    }

    #[test]
    fn a_sha256_digest_is_taken() {
        let hex = "A".repeat(64);
        assert_eq!(
            expected(&asset(Some(&format!("sha256:{hex}")))).unwrap().sha256,
            "a".repeat(64)
        );
    }

    #[test]
    fn no_digest_or_another_kind_is_refused() {
        assert!(expected(&asset(None)).is_err());
        assert!(expected(&asset(Some(&format!("sha512:{}", "a".repeat(128))))).is_err());
        assert!(expected(&asset(Some("sha256:abc"))).is_err());
    }
}
