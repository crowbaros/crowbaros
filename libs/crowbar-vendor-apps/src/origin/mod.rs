//! Where a recipe's releases come from: the release to take, and the files
//! it holds: a release on GitHub, on a vendor's own site, in a vendor's
//! apt repository, or named by a vendor's release manifests.

pub(crate) mod apt;
pub(crate) mod github;
pub(crate) mod manifests;
pub(crate) mod url;

use crowbar_actions::vendor_apps::recipe::Recipe;

/// One release of an app.
#[derive(Debug)]
pub(crate) struct Release {
    /// The release's tag on GitHub, or the version a vendor's site names.
    pub(crate) tag: String,
    /// The origin, as the command shows it before a first install.
    pub(crate) origin: String,
    pub(crate) assets: Vec<Asset>,
    pub(crate) redirects: Vec<String>,
}

/// One file of a release.
#[derive(Debug)]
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
    pub(crate) fn asset(&self, name: &str) -> Result<&Asset, String> {
        self.assets
            .iter()
            .find(|asset| asset.name == name || asset.key.as_deref() == Some(name))
            .ok_or_else(|| format!("the release {} has no file {name}", self.tag))
    }
}

/// The release the recipe asks for: the one its tag names, or the latest.
/// `machine` is the key the recipe's `assets` names this machine by: an apt
/// repository keeps an index for each architecture.
pub(crate) fn release(recipe: &Recipe, machine: &str) -> Result<Release, String> {
    let origin = &recipe.origin;
    match (&origin.github, &origin.url, &origin.apt) {
        (Some(repository), _, _) => github::release(origin, repository),
        (None, Some(site), _) => url::release(recipe, site),
        (None, None, Some(_)) => apt::release(recipe, machine),
        (None, None, None) => match &origin.manifests {
            Some(folder) => manifests::release(recipe, folder, machine),
            None => Err("the recipe names no origin".into()),
        },
    }
}
