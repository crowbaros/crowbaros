use serde::de::{Deserializer, Error as _};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::app::{App, check_description};
use super::model::Recipe;
use super::web::WebApp;

/// The largest recipe file read, in bytes.
pub(super) const MAX_RECIPE_BYTES: u64 = 128 << 10;

const KEYS: &[&str] = &[
    "description",
    "app",
    "format",
    "updates_itself",
    "version",
    "version_env",
    "origin",
    "assets",
    "checksum",
    "links",
    "install",
    "desktop",
    "start",
    "remove",
    "root",
    "signature",
    WEB,
];
const WEB: &str = "web";

/// One app of the catalog, read from its recipe file and checked.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// One line that says what the app is, without its name.
    pub description: String,
    /// What people see of the app. With no `[app]` in the file, its name
    /// comes from the file's.
    pub app: App,
    pub source: Source,
}

/// Where an app comes from, and how it is put in place.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// Its maker's own release, downloaded into the person's home.
    Download(Box<Recipe>),
    /// A website, opened in a window of its own.
    Web(WebApp),
}

/// What an app is, by how it is put in place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppKind {
    /// Its maker's own release, downloaded into the person's home.
    Download,
    /// A website in a window of its own.
    Web,
}

impl Source {
    pub const fn kind(&self) -> AppKind {
        match self {
            Self::Download(_) => AppKind::Download,
            Self::Web(_) => AppKind::Web,
        }
    }
}

/// An entry as a recipe file or `vendor-apps save` writes it, before the
/// file's name says what the app is called.
#[derive(Clone, Debug, PartialEq)]
pub struct EntryInput {
    pub description: String,
    pub app: Option<App>,
    pub source: Source,
}

impl<'de> Deserialize<'de> for EntryInput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Head {
            description: String,
            #[serde(default)]
            app: Option<App>,
            #[serde(flatten)]
            source: Map<String, Value>,
        }
        let mut head = Head::deserialize(deserializer)?;
        if let Some(key) = head.source.keys().find(|key| !KEYS.contains(&key.as_str())) {
            return Err(D::Error::unknown_field(key, KEYS));
        }
        let source = match head.source.remove(WEB) {
            Some(web) => {
                if let Some(key) = head.source.keys().next() {
                    return Err(D::Error::custom(format!(
                        "`[web]` is for a web app, which has no `{key}`"
                    )));
                }
                Source::Web(WebApp::deserialize(web).map_err(D::Error::custom)?)
            }
            None => {
                let recipe = Recipe::deserialize(Value::Object(head.source)).map_err(D::Error::custom)?;
                Source::Download(Box::new(recipe))
            }
        };
        Ok(Self {
            description: head.description,
            app: head.app,
            source,
        })
    }
}

impl EntryInput {
    /// The entry this is under its file's name, once its shape is checked.
    /// What this version cannot install yet is
    /// [`Recipe::check_supported`]'s to refuse.
    pub fn named(self, name: &str) -> Result<Entry, String> {
        check_description(&self.description)?;
        if let Some(app) = &self.app {
            app.check()?;
        }
        match &self.source {
            Source::Download(recipe) => recipe.check_shape()?,
            Source::Web(web) => {
                web.check()?;
                if self.app.as_ref().is_some_and(|app| app.maker.is_some()) {
                    return Err("`app.maker` is who publishes a download, and a web app has none".into());
                }
            }
        }
        Ok(Entry {
            description: self.description,
            app: self.app.unwrap_or_else(|| App::named_for(name)),
            source: self.source,
        })
    }
}

impl Entry {
    /// Reads the recipe file `<name>.toml` from its text.
    pub fn parse(name: &str, text: &str) -> Result<Self, String> {
        if text.len() as u64 > MAX_RECIPE_BYTES {
            return Err(format!("a recipe is at most {MAX_RECIPE_BYTES} bytes"));
        }
        let input: EntryInput = toml::from_str(text).map_err(|e| e.message().to_string())?;
        input.named(name)
    }

    /// The recipe of an app that is downloaded from its maker.
    pub fn download(&self) -> Option<&Recipe> {
        match &self.source {
            Source::Download(recipe) => Some(recipe),
            Source::Web(_) => None,
        }
    }

    /// The website of a web app.
    pub const fn web(&self) -> Option<&WebApp> {
        match &self.source {
            Source::Download(_) => None,
            Source::Web(web) => Some(web),
        }
    }
}
