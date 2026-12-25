//! A release on GitHub, from GitHub's API. Each file in it carries GitHub's
//! own digest of it.

use serde::Deserialize;

use super::{Asset, Release};
use crate::fetch;
use crowbar_actions::vendor_apps::recipe::Origin;

pub(crate) const API: &str = "https://api.github.com";
const FILE_HOSTS: [&str; 2] = ["release-assets.githubusercontent.com", "objects.githubusercontent.com"];

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    assets: Vec<ApiAsset>,
}

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
    size: Option<u64>,
}

/// The release of `repository` with the tag `origin` names, or its latest.
pub(crate) fn release(from: &Origin, repository: &str) -> Result<Release, String> {
    let api = from.api.as_deref().unwrap_or(API).trim_end_matches('/');
    let url = match from.tag.as_deref() {
        Some(tag) => {
            if tag.is_empty() || !tag.chars().all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c)) {
                return Err(format!("`origin.tag` {tag:?} is not a tag's name"));
            }
            format!("{api}/repos/{repository}/releases/tags/{tag}")
        }
        None => format!("{api}/repos/{repository}/releases/latest"),
    };
    let text = fetch::text(&url, "application/vnd.github+json", &from.redirects)?;
    let origin = if api == API {
        format!("https://github.com/{repository}")
    } else {
        format!("{api}/repos/{repository}")
    };
    let mut redirects = from.redirects.clone();
    if api == API {
        redirects.extend(FILE_HOSTS.map(String::from));
    }
    parse(&text, origin, redirects).map_err(|e| format!("cannot read the release from {url}: {e}"))
}

fn parse(text: &str, origin: String, redirects: Vec<String>) -> Result<Release, String> {
    let release: ApiRelease = serde_json::from_str(text).map_err(|e| e.to_string())?;
    Ok(Release {
        tag: release.tag_name,
        origin,
        assets: release
            .assets
            .into_iter()
            .map(|a| Asset {
                name: a.name,
                key: None,
                url: a.browser_download_url,
                digest: a.digest,
                size: a.size,
            })
            .collect(),
        redirects,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_as_github_describes_it() {
        let text = r#"{"tag_name":"rust-v0.172.0","name":"0.172.0","assets":[
            {"name":"codex-x86_64-unknown-linux-musl.tar.gz","size":3,
             "browser_download_url":"https://github.com/openai/codex/releases/download/rust-v0.172.0/codex-x86_64-unknown-linux-musl.tar.gz",
             "digest":"sha256:a2342a8f7f68f088be30620ccfe9cb84162c93a6b56177855961cda3ed6be392"},
            {"name":"old","browser_download_url":"https://example.org/old","digest":null}]}"#;
        let release = parse(text, "https://github.com/openai/codex".into(), Vec::new()).unwrap();
        assert_eq!(release.tag, "rust-v0.172.0");
        let asset = release.asset("codex-x86_64-unknown-linux-musl.tar.gz").unwrap();
        assert!(asset.digest.as_deref().unwrap().starts_with("sha256:a2342a8f"));
        assert_eq!(asset.size, Some(3));
        assert_eq!(release.asset("old").unwrap().digest, None);
        assert_eq!(release.asset("old").unwrap().size, None);
        assert!(release.asset("missing").unwrap_err().contains("has no file missing"));
    }

    fn pinned(tag: &str) -> Origin {
        let recipe = include_str!("../../../crowbar-actions/recipes/codex.toml");
        let entry = crowbar_actions::vendor_apps::recipe::Entry::parse("codex", recipe).unwrap();
        let mut origin = entry.download().unwrap().origin.clone();
        origin.api = Some("http://127.0.0.1:9".into());
        origin.tag = Some(tag.into());
        origin
    }

    #[test]
    fn a_tag_cannot_change_the_address_asked() {
        for tag in ["../../x", "a/b", "v1?x=1", ""] {
            assert!(release(&pinned(tag), "o/r").unwrap_err().contains("not a tag"));
        }
    }
}
