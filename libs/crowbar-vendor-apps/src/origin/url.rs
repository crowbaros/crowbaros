//! A release on a vendor's own site. The site has a file that holds the
//! latest version, and the release's files are paths under the site, in
//! which `{version}` stands for the version.

use super::{Asset, Told};
use crate::fetch::Place;
use crowbar_actions::vendor_apps::recipe::{Checksum, Recipe, TakenFrom, with_version};

/// The release the recipe names: the version `origin.tag` gives, or the
/// one the site's `origin.latest` file holds.
pub(super) fn release(recipe: &Recipe, url: &str, machine: &str, place: &Place) -> Result<Told, String> {
    let url = url.trim_end_matches('/');
    let version = match (&recipe.origin.tag, &recipe.origin.latest) {
        (Some(tag), _) => check_version(tag).map_err(|e| format!("`origin.tag`: {e}"))?,
        (None, Some(latest)) => {
            let address = format!("{url}/{latest}");
            let text = place.text(&address, "text/plain")?;
            check_version(&text).map_err(|e| format!("{address}: {e}"))?
        }
        (None, None) => return Err("`origin.url` needs `origin.latest` or `origin.tag`".into()),
    };
    // Include both asset and checksum files so Release.assets mirrors GitHub releases.
    let mut names: Vec<String> = recipe
        .assets
        .keys()
        .map(|machine| recipe.asset_of(machine, &version))
        .collect::<Result<_, _>>()?;
    match &recipe.checksum {
        Checksum::Sums { file } | Checksum::Manifest { file, .. } => names.push(with_version(file, &version)),
        Checksum::GithubDigest {} | Checksum::Apt {} | Checksum::Manifests {} => {}
    }
    Ok(Told {
        origin: TakenFrom::of(recipe, machine, Some(&version))?.address,
        assets: names
            .into_iter()
            .map(|name| Asset {
                url: format!("{url}/{name}"),
                name,
                key: None,
                digest: None,
                size: None,
            })
            .collect(),
        tag: version,
    })
}

/// A version the site names: digits, dots, and what may follow them, such
/// as `2.1.30` or `2.1.30-beta.1`. Anything else, such as a page of HTML
/// from a site that is down, is refused.
pub(super) fn check_version(text: &str) -> Result<String, String> {
    let version = text.trim();
    let mut parts = version.splitn(3, '.');
    let numbers = parts.next().is_some_and(all_digits)
        && parts.next().is_some_and(all_digits)
        && parts
            .next()
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
    let plain = version.chars().all(|c| c.is_ascii_alphanumeric() || ".+-".contains(c));
    if numbers && plain && version.len() <= 64 {
        Ok(version.to_string())
    } else {
        let shown: String = version.chars().take(40).collect();
        Err(format!("{shown:?} is not a version"))
    }
}

fn all_digits(part: &str) -> bool {
    !part.is_empty() && part.chars().all(|c| c.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_is_numbers_and_dots_and_nothing_that_changes_an_address() {
        assert_eq!(check_version("2.1.332\n").unwrap(), "2.1.332");
        assert_eq!(check_version("2.1.30-beta.1").unwrap(), "2.1.30-beta.1");
        for bad in [
            "",
            "2.1",
            "v2.1.3",
            "2.1.x",
            "<html>",
            "2.1.3/../x",
            "2.1.3?x",
            "1.2.3 4",
        ] {
            assert!(check_version(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_pinned_version_names_the_release_s_files_under_the_site() {
        let entry = crowbar_actions::vendor_apps::recipe::Entry::parse(
            "tool",
            r#"description = "Tool"
format = "binary"
updates_itself = false
version = ["tool", "--version"]
[origin]
url = "https://example.org/releases/"
tag = "1.2.3"
[assets]
x86_64 = "{version}/linux-x64/tool"
aarch64 = "tool-{version-no-v}-arm64"
[checksum]
source = "manifest"
file = "{version}/manifest.json"
field = "platforms.linux-x64.checksum"
[links]
tool = "tool"
"#,
        )
        .unwrap();
        let recipe = entry.download().unwrap();
        let site = recipe.origin.url.as_deref().unwrap();
        let release = release(recipe, site, "x86_64", &Place::new(site, &[])).unwrap();
        let url = |name: &str| {
            let asset = release.assets.iter().find(|asset| asset.name == name);
            asset.unwrap().url.clone()
        };
        let asset = recipe.asset_of("aarch64", &release.tag).unwrap();
        assert_eq!(url(&asset), "https://example.org/releases/tool-1.2.3-arm64");
        assert_eq!(release.tag, "1.2.3");
        assert_eq!(release.origin, "https://example.org/releases/1.2.3/linux-x64");
        assert_eq!(
            url("1.2.3/linux-x64/tool"),
            "https://example.org/releases/1.2.3/linux-x64/tool"
        );
        assert_eq!(
            url("1.2.3/manifest.json"),
            "https://example.org/releases/1.2.3/manifest.json"
        );
    }
}
