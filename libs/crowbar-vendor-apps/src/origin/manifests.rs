//! A release named by a vendor's release manifests: a folder of JSON
//! files, one for each machine, each naming the latest version, the
//! address of its file, and the file's checksum, as Google publishes the
//! Antigravity CLI:
//!
//! ```json
//! { "version": "1.5.25", "url": "https://…/cli_linux_x64.tar.gz", "sha512": "…" }
//! ```

use super::{Asset, Release};
use crate::digest::{sha256_hex, sha512_hex};
use crate::fetch;
use crowbar_actions::vendor_apps::recipe::Recipe;

/// The release the machine's manifest names. `machine` is the key the
/// recipe's `assets` names this machine by, whose value is the manifest's
/// path under `folder`.
pub(crate) fn release(recipe: &Recipe, folder: &str, machine: &str) -> Result<Release, String> {
    let folder = folder.trim_end_matches('/');
    let manifest = recipe.asset(machine)?;
    let address = format!("{folder}/{manifest}");
    // Pin fetch beneath the recipe's folder so redirects cannot swap in another vendor's manifest.
    let text = fetch::text_under(&address, "application/json", folder, &recipe.origin.redirects)?;
    let named = read(&text).map_err(|e| format!("the release manifest {address}: {e}"))?;
    Ok(Release {
        tag: named.version,
        origin: folder.to_string(),
        assets: vec![Asset {
            name: named.file,
            key: Some(manifest.to_string()),
            url: named.url,
            digest: Some(named.digest),
            size: None,
        }],
        redirects: recipe.origin.redirects.clone(),
    })
}

/// What a manifest names.
#[derive(Debug, PartialEq, Eq)]
struct Named {
    version: String,
    url: String,
    /// The file's name: the last part of its address.
    file: String,
    /// `sha512:<hex>`, or `sha256:<hex>` where the manifest gives only that.
    digest: String,
}

fn read(text: &str) -> Result<Named, String> {
    let manifest: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("it is not JSON: {e}"))?;
    let object = manifest.as_object().ok_or("it is not a JSON object")?;
    let field = |key: &str| object.get(key).and_then(serde_json::Value::as_str);
    let version = field("version").ok_or("it names no `version`")?;
    let version = super::url::check_version(version).map_err(|e| format!("its `version`: {e}"))?;
    let url = field("url").ok_or("it names no `url`")?;
    let file = check_file_url(url)?;
    let digest = match (field("sha512"), field("sha256")) {
        (Some(hex), _) => format!("sha512:{}", sha512_hex(hex).ok_or("its `sha512` is not a SHA-512")?),
        (None, Some(hex)) => format!("sha256:{}", sha256_hex(hex).ok_or("its `sha256` is not a SHA-256")?),
        (None, None) => return Err("it gives no `sha512` or `sha256`".into()),
    };
    Ok(Named {
        version,
        url: url.to_string(),
        file,
        digest,
    })
}

/// The file's name, from an address the command may fetch: `https`, with
/// no query or fragment, ending in a plain file name.
fn check_file_url(url: &str) -> Result<String, String> {
    fetch::check_url(url).map_err(|e| format!("its `url`: {e}"))?;
    let refused = || format!("its `url` {url:?} is not the address of a file");
    let rest = url.split_once("://").map(|(_, rest)| rest).ok_or_else(refused)?;
    if rest
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || "?#\\".contains(c))
    {
        return Err(refused());
    }
    let (_, path) = rest.split_once('/').ok_or_else(refused)?;
    let file = path.rsplit('/').next().unwrap_or_default();
    let plain = file.chars().all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c));
    if file.is_empty() || file.starts_with('.') || !plain {
        return Err(refused());
    }
    Ok(file.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(url: &str, checksums: &str) -> String {
        format!(r#"{{"version": "1.5.25", "url": "{url}", {checksums}}}"#)
    }

    const URL: &str = "https://storage.example.org/cli/1.5.25-4542227695927296/linux-x64/cli_linux_x64.tar.gz";

    #[test]
    fn a_manifest_names_the_version_the_file_s_address_and_its_sha512() {
        let sha512 = "B".repeat(128);
        let named = read(&manifest(URL, &format!(r#""sha512": "{sha512}""#))).unwrap();
        assert_eq!(
            named,
            Named {
                version: "1.5.25".into(),
                url: URL.into(),
                file: "cli_linux_x64.tar.gz".into(),
                digest: format!("sha512:{}", "b".repeat(128)),
            }
        );
    }

    #[test]
    fn a_manifest_with_both_is_checked_by_its_sha512_and_with_only_a_sha256_by_that() {
        let both = format!(r#""sha256": "{}", "sha512": "{}""#, "a".repeat(64), "c".repeat(128));
        assert_eq!(
            read(&manifest(URL, &both)).unwrap().digest,
            format!("sha512:{}", "c".repeat(128))
        );
        let only = format!(r#""sha256": "{}""#, "a".repeat(64));
        assert_eq!(
            read(&manifest(URL, &only)).unwrap().digest,
            format!("sha256:{}", "a".repeat(64))
        );
    }

    #[test]
    fn a_manifest_with_no_checksum_or_a_bad_one_is_refused() {
        for checksums in [
            r#""md5": "abc""#.to_string(),
            format!(r#""sha512": "{}""#, "a".repeat(64)),
            format!(r#""sha256": "{}""#, "z".repeat(64)),
        ] {
            assert!(read(&manifest(URL, &checksums)).is_err(), "{checksums}");
        }
    }

    #[test]
    fn a_file_s_address_that_is_not_https_or_not_a_plain_file_is_refused() {
        let sha512 = format!(r#""sha512": "{}""#, "a".repeat(128));
        for url in [
            "http://storage.example.org/cli_linux_x64.tar.gz",
            "ftp://storage.example.org/cli_linux_x64.tar.gz",
            "https://storage.example.org/",
            "https://storage.example.org",
            "https://storage.example.org/cli.tar.gz?token=1",
            "https://storage.example.org/cli.tar.gz#part",
            "https://storage.example.org/.hidden",
            "https://storage.example.org/a b.tar.gz",
        ] {
            let error = read(&manifest(url, &sha512)).unwrap_err();
            assert!(error.contains("`url`"), "{url}: {error}");
        }
        // The test's stand-in on this machine is fetched over http.
        assert!(read(&manifest("http://127.0.0.1:9/cli.tar.gz", &sha512)).is_ok());
    }

    #[test]
    fn a_manifest_that_is_not_one_or_names_no_version_is_refused() {
        let sha512 = format!(r#""sha512": "{}""#, "a".repeat(128));
        assert!(read("<html>down</html>").is_err());
        assert!(read("[]").is_err());
        assert!(read(&format!(r#"{{"url": "{URL}", {sha512}}}"#)).is_err());
        let error = read(&format!(r#"{{"version": "1.5/../2", "url": "{URL}", {sha512}}}"#)).unwrap_err();
        assert!(error.contains("`version`"), "{error}");
    }
}
