//! Where a recipe's releases come from: the release to take, and the files
//! it holds. Only GitHub for now; a vendor's own site follows.

pub mod github;

use crate::recipe::Recipe;

/// One release of an app.
#[derive(Debug)]
pub struct Release {
    pub tag: String,
    /// The origin, as the command shows it before a first install.
    pub origin: String,
    pub assets: Vec<Asset>,
}

/// One file of a release.
#[derive(Debug)]
pub struct Asset {
    pub name: String,
    pub url: String,
    /// The origin's own SHA-256 of the file, as `sha256:<hex>`, if it gives one.
    pub digest: Option<String>,
}

impl Release {
    pub fn asset(&self, name: &str) -> Result<&Asset, String> {
        self.assets
            .iter()
            .find(|asset| asset.name == name)
            .ok_or_else(|| format!("the release {} has no file {name}", self.tag))
    }
}

/// The release the recipe asks for: the one its tag names, or the latest.
pub fn release(recipe: &Recipe) -> Result<Release, String> {
    match &recipe.origin.github {
        Some(repository) => github::release(recipe.origin.api.as_deref(), repository, recipe.origin.tag.as_deref()),
        None => Err("an origin other than GitHub (`origin.url`) is not supported yet".into()),
    }
}
