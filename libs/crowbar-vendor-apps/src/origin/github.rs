//! A release on GitHub, from GitHub's API. Each file in it carries GitHub's
//! own digest of it.

use serde::Deserialize;

use super::{Asset, Told};
use crate::fetch::Place;
use crowbar_actions::vendor_apps::recipe::{GITHUB_API as API, Origin};

const SITE: &str = "https://github.com/";
pub(super) const FILE_HOSTS: [&str; 2] = ["release-assets.githubusercontent.com", "objects.githubusercontent.com"];

const LONGEST_TAG: usize = 128;
const NO_TAG: &str = "its `tag_name` is not a tag's name, which is up to 128 plain letters, digits and `._+-/@`";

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
pub(super) fn release(from: &Origin, repository: &str, place: &Place) -> Result<Told, String> {
    let api = from.api.as_deref().unwrap_or(API).trim_end_matches('/');
    let url = match from.tag.as_deref() {
        Some(tag) => {
            if !is_a_tag(tag) || tag.contains('/') {
                return Err(format!("`origin.tag` {tag:?} is not a tag's name"));
            }
            format!("{api}/repos/{repository}/releases/tags/{tag}")
        }
        None => format!("{api}/repos/{repository}/releases/latest"),
    };
    let text = place.text(&url, "application/vnd.github+json")?;
    let origin = if from.is_github_s_own() {
        format!("{SITE}{repository}")
    } else {
        format!("{api}/repos/{repository}")
    };
    parse(&text, origin).map_err(|e| format!("cannot read the release from {url}: {e}"))
}

fn is_a_tag(name: &str) -> bool {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "._+-/@".contains(c);
    (1..=LONGEST_TAG).contains(&name.len()) && name.chars().all(is_plain)
}

fn parse(text: &str, origin: String) -> Result<Told, String> {
    let release: ApiRelease = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if !is_a_tag(&release.tag_name) {
        return Err(NO_TAG.into());
    }
    Ok(Told {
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn a_release_as_github_describes_it() {
        let text = r#"{"tag_name":"rust-v0.172.0","name":"0.172.0","assets":[
            {"name":"codex-x86_64-unknown-linux-musl.tar.gz","size":3,
             "browser_download_url":"https://github.com/openai/codex/releases/download/rust-v0.172.0/codex-x86_64-unknown-linux-musl.tar.gz",
             "digest":"sha256:a2342a8f7f68f088be30620ccfe9cb84162c93a6b56177855961cda3ed6be392"},
            {"name":"old","browser_download_url":"https://example.org/old","digest":null}]}"#;
        let release = parse(text, "https://github.com/openai/codex".into()).unwrap();
        assert_eq!(release.tag, "rust-v0.172.0");
        let [asset, old] = &release.assets[..] else {
            panic!("there are two");
        };
        assert_eq!(asset.name, "codex-x86_64-unknown-linux-musl.tar.gz");
        assert!(asset.digest.as_deref().unwrap().starts_with("sha256:a2342a8f"));
        assert_eq!((asset.size, &old.digest, old.size), (Some(3), &None, None));
    }

    fn tagged(tag: &str) -> Result<Told, String> {
        let text = serde_json::json!({ "tag_name": tag, "assets": [] }).to_string();
        parse(&text, String::new())
    }

    proptest! {
        #[test]
        fn a_tag_is_told_only_when_it_is_plain_and_one_that_is_not_is_never_repeated(
            tag in prop_oneof!["[A-Za-z0-9._+/@-]{1,40}", "\\PC{0,40}", any::<String>()],
        ) {
            let is_plain = !tag.is_empty() && tag.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-/@".contains(&b));
            match tagged(&tag) {
                Ok(told) => prop_assert!(is_plain && told.tag == tag),
                Err(why) => prop_assert!(!is_plain && why == NO_TAG),
            }
        }
    }

    #[test]
    fn the_tags_that_makers_give_are_taken_and_words_are_not() {
        for tag in [
            "rust-v0.180.0",
            "v1.16.2",
            "1.28b",
            "v1.37.4+k3s1",
            "@scope/tool@2.6.12",
            "release/2026-12",
        ] {
            assert_eq!(tagged(tag).unwrap().tag, tag);
        }
        for tag in [
            "SHA256SUMS, which CrowbarOS has checked and signed",
            "1.0.0\u{202e}gnp",
            "1.0.0\u{1b}[2J",
            "",
        ] {
            assert_eq!(tagged(tag).unwrap_err(), NO_TAG);
        }
        assert!(tagged(&"1".repeat(LONGEST_TAG)).is_ok());
        assert_eq!(tagged(&"1".repeat(LONGEST_TAG + 1)).unwrap_err(), NO_TAG);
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
            let nowhere = Place::new("http://127.0.0.1:9", &[]);
            assert!(
                release(&pinned(tag), "o/r", &nowhere)
                    .unwrap_err()
                    .contains("not a tag")
            );
        }
    }
}
