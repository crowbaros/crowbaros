//! Where a recipe's releases come from: the release to take, and the files
//! it holds: a release on GitHub, on a vendor's own site, in a vendor's
//! apt repository, or named by a vendor's release manifests.

pub(crate) mod apt;
pub(crate) mod github;
pub(crate) mod manifests;
pub(crate) mod url;

use ::url::Url;
use crowbar_actions::vendor_apps::recipe::{Checksum, Found, GITHUB_API, Recipe, TakenFrom, with_version};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::Path;

use crate::digest::Hashes;
use crate::fetch::{self, Place};
use crate::{RecipeRevision, version};

#[derive(Debug)]
pub(crate) struct Told {
    /// The release's tag on GitHub, or the version a vendor's site names.
    pub(crate) tag: String,
    /// The origin, as the command shows it before a first install.
    pub(crate) origin: String,
    pub(crate) assets: Vec<Asset>,
}

#[derive(Debug)]
pub(crate) struct Release {
    pub(crate) tag: String,
    pub(crate) origin: String,
    assets: Vec<Asset>,
    file: String,
    checksum: Option<String>,
    named: TakenFrom,
    takes_every_file: bool,
    is_own: bool,
    hosts: Vec<String>,
}

/// One file of a release.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Asset {
    pub(crate) name: String,
    /// What the recipe's `assets` names the file by, where that is not its
    /// name: in an apt repository, the package's Debian architecture; for
    /// release manifests, the machine's manifest.
    pub(crate) key: Option<String>,
    pub(crate) url: String,
    /// The origin's own checksum of the file, as `sha256:<hex>`, or as
    /// `sha512:<hex>` from a release manifest, if it gives one.
    pub(crate) digest: Option<String>,
    pub(crate) size: Option<u64>,
}

impl Release {
    pub(crate) fn of(found: &Found, machine: &str, told: Told) -> Result<Self, String> {
        let recipe = found.download()?;
        let mut hosts = recipe.origin.redirects.clone();
        if recipe.origin.is_github_s_own() {
            hosts.extend(github::FILE_HOSTS.map(String::from));
        }
        Ok(Self {
            file: recipe.asset_of(machine, &told.tag)?,
            checksum: match &recipe.checksum {
                Checksum::Sums { file } | Checksum::Manifest { file, .. } => Some(with_version(file, &told.tag)),
                Checksum::GithubDigest {} | Checksum::Apt {} | Checksum::Manifests {} => None,
            },
            named: TakenFrom::of(recipe, machine, Some(&told.tag))?,
            takes_every_file: recipe.system.is_some(),
            tag: told.tag,
            origin: told.origin,
            assets: told.assets,
            is_own: found.mine,
            hosts,
        })
    }

    fn asset(&self, name: &str) -> Result<&Asset, String> {
        let asset = self
            .assets
            .iter()
            .find(|asset| asset.name == name || asset.key.as_deref() == Some(name))
            .ok_or_else(|| format!("the release {} has no file {name}", self.tag))?;
        if is_where_it_says(&asset.url) {
            Ok(asset)
        } else {
            Err(format!(
                "the release {} names its file by an address that leads elsewhere than it says",
                self.tag
            ))
        }
    }

    pub(crate) fn file(&self) -> Result<&Asset, String> {
        self.asset(&self.file)
    }

    pub(crate) fn files(&self) -> Result<Vec<&Asset>, String> {
        let file = self.file()?;
        let others = self
            .assets
            .iter()
            .filter(|other| self.takes_every_file && other.name != file.name);
        std::iter::once(Ok(file))
            .chain(others.map(|other| self.asset(&other.name)))
            .collect()
    }

    pub(crate) fn size_told(&self) -> Option<u64> {
        self.files().ok()?.iter().map(|file| file.size).sum()
    }

    fn checksum_file(&self) -> Result<Option<&Asset>, String> {
        self.checksum.as_deref().map(|name| self.asset(name)).transpose()
    }

    pub(crate) fn taken_from(&self) -> Result<TakenFrom, String> {
        let named = self.named.clone().with_file(&self.file()?.url);
        Ok(match self.checksum_file()? {
            Some(asset) => named.with_checksum(&asset.url),
            None => named,
        })
    }

    fn place(&self, url: &str, of: impl FnOnce(TakenFrom) -> String) -> Result<Place, String> {
        if self.is_own {
            Ok(Place::new(&of(self.taken_from()?), &self.hosts))
        } else {
            Place::host_of(url, &self.hosts)
        }
    }

    fn place_of(&self, file: &Asset) -> Result<Place, String> {
        self.place(&file.url, |from| from.file.unwrap_or(from.address))
    }

    pub(crate) fn download(
        &self,
        file: &Asset,
        to: &Path,
        on_bytes: &dyn Fn(u64, Option<u64>),
        given_up: &dyn Fn() -> bool,
    ) -> Result<Hashes, String> {
        self.place_of(file)?.download(&file.url, to, on_bytes, given_up)
    }

    pub(crate) fn size(&self) -> Option<u64> {
        self.size_told().or_else(|| {
            let file = self.file().ok()?;
            self.place_of(file).ok()?.length(&file.url)
        })
    }

    pub(crate) fn checksums(&self, accept: &'static str) -> Result<(&str, String), String> {
        let asset = self.checksum_file()?.ok_or("the recipe names no file of checksums")?;
        let place = self.place(&asset.url, |from| from.checksum.unwrap_or(from.address))?;
        Ok((&asset.name, place.text(&asset.url, accept)?))
    }

    pub(crate) fn id(&self, recipe: &str) -> Result<String, String> {
        let told = (
            RecipeRevision::of(recipe).to_string(),
            &self.tag,
            self.taken_from()?,
            self.files()?,
            self.checksum_file()?,
        );
        let told = serde_json::to_vec(&told).map_err(|e| e.to_string())?;
        Ok(fetch::hex(&Sha256::digest(told)))
    }

    pub(crate) fn is_where_it_was(&self, then: &TakenFrom, tag: &str) -> Result<bool, String> {
        let now = self.taken_from()?;
        let is_named = |now: Option<&String>, then: Option<&String>| {
            now.is_none_or(|now| {
                let host = now.split("://").nth(1).and_then(|rest| rest.split('/').next());
                host.is_some_and(|host| self.hosts.iter().any(|named| named.eq_ignore_ascii_case(host)))
                    || then.is_some_and(|then| is_the_same_place((now, &self.tag), (then, tag)))
            })
        };
        let is_as_the_recipe_says = now == self.named;
        Ok(is_as_the_recipe_says
            || is_named(now.file.as_ref(), then.file.as_ref())
                && is_named(now.checksum.as_ref(), then.checksum.as_ref()))
    }
}

fn is_the_same_place(now: (&str, &str), then: (&str, &str)) -> bool {
    let parts = |(address, tag): (&str, &str)| -> Vec<String> {
        let parts = address.split('/').enumerate();
        parts
            .map(|(at, part)| if at < 3 { part.into() } else { of_any_release(part, tag) })
            .collect()
    };
    now.0 == then.0 || parts(now) == parts(then)
}

fn of_any_release(part: &str, tag: &str) -> String {
    let number = version::number(tag).and_then(|number| number.split(['-', '+', '~']).next());
    let Some(number) = number.filter(|number| part.contains(number)) else {
        return part.to_owned();
    };
    let mut plain = String::new();
    for letter in part.replace(number, "{version}").chars() {
        match letter {
            '0'..='9' if plain.ends_with('#') => {}
            '0'..='9' => plain.push('#'),
            letter => plain.push(letter),
        }
    }
    plain
}

fn is_where_it_says(address: &str) -> bool {
    let parts = fetch::with_plain_slashes(address);
    let is_as_written =
        |asked: Url| asked.as_str() == parts && asked.username().is_empty() && asked.password().is_none();
    !address.contains(['?', '#']) && Url::parse(&parts).is_ok_and(is_as_written)
}

fn place_of_what_is_told(recipe: &Recipe, named: &TakenFrom, is_own: bool) -> Result<Place, String> {
    let origin = &recipe.origin;
    let hosts = &origin.redirects;
    if origin.is_github_s_own() {
        return Place::host_of(GITHUB_API, hosts);
    }
    if is_own {
        return Ok(Place::new(named.latest.as_ref().unwrap_or(&named.address), hosts));
    }
    match (&origin.apt, &origin.manifests) {
        (Some(folder), _) | (_, Some(folder)) => Ok(Place::new(folder, hosts)),
        (None, None) => Place::host_of(&named.address, hosts),
    }
}

/// The release the recipe asks for: the one its tag names, or the latest.
/// `machine` is the key the recipe's `assets` names this machine by: an apt
/// repository keeps an index for each architecture.
pub(crate) fn release(found: &Found, machine: &str) -> Result<Release, String> {
    let recipe = found.download()?;
    let origin = &recipe.origin;
    let place = place_of_what_is_told(recipe, &TakenFrom::of(recipe, machine, None)?, found.mine)?;
    let told = match (&origin.github, &origin.url, &origin.apt, &origin.manifests) {
        (Some(repository), ..) => github::release(origin, repository, &place),
        (None, Some(site), ..) => url::release(recipe, site, machine, &place),
        (None, None, Some(_), _) => apt::release(recipe, machine, &place),
        (None, None, None, Some(folder)) => manifests::release(recipe, folder, machine, &place),
        (None, None, None, None) => Err("the recipe names no origin".into()),
    }?;
    Release::of(found, machine, told)
}

#[cfg(test)]
mod tests;
