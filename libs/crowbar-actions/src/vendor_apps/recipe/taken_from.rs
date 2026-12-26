// SPDX-License-Identifier: MIT

use super::model::{Checksum, GITHUB_API, GITHUB_SITE, Recipe, with_either_version, with_version};
use serde::{Deserialize, Serialize};

/// Where an app's files are taken from, each place whole and as it is asked
/// for. In a place read from a recipe alone, `{version}` stands for the
/// release's version.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TakenFrom {
    /// The address of the GitHub repository, of the folder on a site that holds
    /// the file, of the apt repository, or of the release manifest.
    pub address: String,
    /// What is taken from an apt repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<AptPackage>,
    /// The folder that holds the file's checksum: on a site, where it is
    /// another one than the file's, and in a release, once that is known and
    /// names one that is not under `address`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checksum: Option<String>,
    /// The folder of the site where the latest version is read, where it is
    /// another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<String>,
    /// The address of the file itself, once the release is known and names one
    /// that is not under `address`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// The other hosts that may be led to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redirects: Vec<String>,
}

/// A package of an apt repository.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AptPackage {
    pub name: String,
    pub suite: String,
    pub component: String,
}

impl TakenFrom {
    /// Where `recipe` takes the files for `machine`, a key of its `assets`, from:
    /// those of this version, or of whichever is the latest.
    pub fn of(recipe: &Recipe, machine: &str, version: Option<&str>) -> Result<Self, String> {
        let origin = &recipe.origin;
        let from = Self {
            redirects: origin.redirects.clone(),
            ..Self::default()
        };
        let plain = |address: &str| address.trim_end_matches('/').to_owned();
        if let Some(repository) = &origin.github {
            let address = if origin.is_github_s_own() {
                format!("{GITHUB_SITE}{repository}")
            } else {
                let api = origin.api.as_deref().unwrap_or(GITHUB_API);
                format!("{}/repos/{repository}", plain(api))
            };
            return Ok(Self { address, ..from });
        }
        if let Some(repository) = &origin.apt {
            let named = |part: &Option<String>| part.clone().unwrap_or_default();
            return Ok(Self {
                address: plain(repository),
                package: Some(AptPackage {
                    name: origin.every_package().join(", "),
                    suite: named(&origin.suite),
                    component: named(&origin.component),
                }),
                ..from
            });
        }
        let file = recipe.asset(machine)?;
        if let Some(folder) = &origin.manifests {
            return Ok(Self {
                address: format!("{}/{file}", plain(folder)),
                ..from
            });
        }
        let file = version.map_or_else(|| file.to_owned(), |version| with_either_version(file, version));
        let site = plain(origin.url.as_deref().ok_or("the recipe names no origin")?);
        let folder = |file: &str| match file.rsplit_once('/') {
            Some((folder, _)) => format!("{site}/{folder}"),
            None => site.clone(),
        };
        let address = folder(&file);
        let another = |file: Option<String>| file.map(|file| folder(&file)).filter(|other| *other != address);
        let checksum = match &recipe.checksum {
            Checksum::Sums { file } | Checksum::Manifest { file, .. } => {
                Some(version.map_or_else(|| file.clone(), |version| with_version(file, version)))
            }
            Checksum::GithubDigest {} | Checksum::Apt {} | Checksum::Manifests {} => None,
        };
        let latest = origin.latest.clone().filter(|_| origin.tag.is_none());
        Ok(Self {
            checksum: another(checksum),
            latest: another(latest),
            address,
            ..from
        })
    }

    /// These places for a release that has the app's file at this address.
    pub fn with_file(self, address: &str) -> Self {
        Self {
            file: self.is_elsewhere(address).then(|| address.to_owned()),
            ..self
        }
    }

    /// These places for a release that has the file of the checksum at this
    /// address.
    pub fn with_checksum(self, address: &str) -> Self {
        let folder = address.rsplit_once('/').map_or(address, |(folder, _)| folder);
        let another = self.is_elsewhere(address).then(|| folder.to_owned());
        Self {
            checksum: self.checksum.clone().or(another),
            ..self
        }
    }

    fn is_elsewhere(&self, address: &str) -> bool {
        let beneath = address.strip_prefix(&self.address);
        !beneath.is_some_and(|rest| rest.starts_with('/'))
    }
}
