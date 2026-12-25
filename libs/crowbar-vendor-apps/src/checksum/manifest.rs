//! A JSON manifest in the release, which holds each file's SHA-256 in a
//! field the recipe names: keys joined by `.`, such as
//! `platforms.linux-x64.checksum`.

use crate::digest::{Expected, sha256_hex};
use crate::fetch;
use crate::origin::Release;

pub(crate) fn expected(release: &Release, manifest: &str, field: &str) -> Result<Expected, String> {
    let asset = release.asset(manifest)?;
    let text = fetch::text(&asset.url, "application/json", &release.redirects)?;
    let sha256 = find(&text, field).map_err(|e| format!("the manifest {manifest}: {e}"))?;
    Ok(Expected::sha256(
        sha256,
        format!("the field {field} of the manifest {manifest}"),
    ))
}

/// The SHA-256 the field holds.
fn find(text: &str, field: &str) -> Result<String, String> {
    let manifest: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("it is not JSON: {e}"))?;
    let mut value = &manifest;
    for key in field.split('.') {
        value = value
            .as_object()
            .and_then(|object| object.get(key))
            .ok_or_else(|| format!("it has no field {field}"))?;
    }
    value
        .as_str()
        .and_then(sha256_hex)
        .ok_or_else(|| format!("its field {field} holds no SHA-256"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"{"version":"2.1.332","platforms":{
        "linux-x64":{"binary":"claude.zst","checksum":"E9F53728E093FB9BEA7E9C75094B6CFD7E6A82EE3791EFBBF22238D6695F6220","size":144349900},
        "linux-x64-musl":{"checksum":"81f466623d672aed9504ad29b8bb2f240b24f3cc05c255054649250720a1900f"},
        "linux-arm64":{"checksum":12}}}"#;

    #[test]
    fn the_named_field_is_found() {
        assert_eq!(
            find(MANIFEST, "platforms.linux-x64.checksum").unwrap(),
            "e9f53728e093fb9bea7e9c75094b6cfd7e6a82ee3791efbbf22238d6695f6220"
        );
        assert!(
            find(MANIFEST, "platforms.linux-x64-musl.checksum")
                .unwrap()
                .starts_with("81f4")
        );
    }

    #[test]
    fn a_missing_field_or_one_that_holds_no_sha256_is_refused() {
        let error = find(MANIFEST, "platforms.win32-x64.checksum").unwrap_err();
        assert!(error.contains("no field platforms.win32-x64.checksum"), "{error}");
        for field in [
            "platforms.linux-arm64.checksum",
            "platforms.linux-x64.size",
            "version",
            "platforms",
        ] {
            assert!(
                find(MANIFEST, field).unwrap_err().contains("holds no SHA-256"),
                "{field}"
            );
        }
        assert!(find(MANIFEST, "version.checksum").unwrap_err().contains("no field"));
        assert!(find("<html>", "version").unwrap_err().contains("not JSON"));
    }
}
