use serde::de::{Deserializer, Error as _};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::app::{App, check_description};
use super::model::{Recipe, Removal};
use super::next::Next;
use super::void::VoidApp;
use super::web::WebApp;

/// The largest recipe file read, in bytes.
pub(super) const MAX_RECIPE_BYTES: u64 = 128 << 10;

const KEYS: &[&str] = &[
    "description",
    "app",
    "next",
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
    REMOVE,
    "root",
    "system",
    "signature",
    VOID,
    WEB,
];
const VOID: &str = "void";
const WEB: &str = "web";
const REMOVE: &str = "remove";

/// One app of the catalog, read from its recipe file and checked.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// One line that says what the app is, without its name.
    pub description: String,
    /// What people see of the app. With no `[app]` in the file, its name
    /// comes from the file's.
    pub app: App,
    /// The step left to the person once it is installed.
    pub next: Option<Next>,
    pub source: Source,
}

/// Where an app comes from, and how it is put in place.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// Its maker's own release, downloaded into the person's home.
    Download(Box<Recipe>),
    /// Void's own packages, with the setup that makes an app of them.
    Void(Box<VoidApp>),
    /// A website, opened in a window of its own.
    Web(WebApp),
}

/// What an app is, by how it is put in place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppKind {
    /// Its maker's own release, downloaded into the person's home.
    Download,
    /// Void's own packages, installed as root.
    Void,
    /// A website in a window of its own.
    Web,
}

impl Source {
    pub const fn kind(&self) -> AppKind {
        match self {
            Self::Download(_) => AppKind::Download,
            Self::Void(_) => AppKind::Void,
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
    pub next: Option<Next>,
    pub source: Source,
}

impl<'de> Deserialize<'de> for EntryInput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Head {
            description: String,
            #[serde(default)]
            app: Option<App>,
            #[serde(default)]
            next: Option<Next>,
            #[serde(flatten)]
            source: Map<String, Value>,
        }
        let mut head = Head::deserialize(deserializer)?;
        if let Some(key) = head.source.keys().find(|key| !KEYS.contains(&key.as_str())) {
            return Err(D::Error::unknown_field(key, KEYS));
        }
        let has_no_more = |source: &Map<String, Value>, what: &str| match source.keys().next() {
            Some(key) => Err(D::Error::custom(format!("{what}, which has no `{key}`"))),
            None => Ok(()),
        };
        let source = match (head.source.remove(WEB), head.source.remove(VOID)) {
            (Some(web), None) => {
                has_no_more(&head.source, "`[web]` is for a web app")?;
                Source::Web(WebApp::deserialize(web).map_err(D::Error::custom)?)
            }
            (None, Some(void)) => {
                let removal = head.source.remove(REMOVE).map(Removal::deserialize);
                has_no_more(&head.source, "`[void]` is for an app in Void's packages")?;
                let void = VoidApp::deserialize(void).map_err(D::Error::custom)?;
                Source::Void(Box::new(VoidApp {
                    removal: removal.transpose().map_err(D::Error::custom)?,
                    ..void
                }))
            }
            (Some(_), Some(_)) => return Err(D::Error::custom("a recipe has one of `[web]` and `[void]`, not both")),
            (None, None) => {
                let recipe = Recipe::deserialize(Value::Object(head.source)).map_err(D::Error::custom)?;
                Source::Download(Box::new(recipe))
            }
        };
        Ok(Self {
            description: head.description,
            app: head.app,
            next: head.next,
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
            Source::Void(void) => void.check()?,
            Source::Web(web) => web.check()?,
        }
        let recipe = match &self.source {
            Source::Download(recipe) => Some(recipe),
            Source::Void(_) | Source::Web(_) => None,
        };
        if recipe.is_none() && self.app.as_ref().is_some_and(|app| app.maker.is_some()) {
            return Err("`app.maker` is who publishes a download, and this app is none".into());
        }
        let system = recipe.and_then(|recipe| recipe.system.as_ref());
        if system.is_some_and(|system| system.files != name) {
            return Err(format!("`system.files` must be `{name}`, the recipe's own name"));
        }
        if let Some(next) = &self.next {
            if self.source.kind() == AppKind::Web {
                return Err("`[next]` runs a program of the app's, and a web app has none".into());
            }
            if system.is_some() {
                return Err("`[next]` is not for a recipe with `[system]`".into());
            }
            next.check(|program| recipe.is_none_or(|recipe| recipe.links.contains_key(program)))?;
        }
        Ok(Entry {
            description: self.description,
            app: self.app.unwrap_or_else(|| App::named_for(name)),
            next: self.next,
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
            Source::Void(_) | Source::Web(_) => None,
        }
    }

    /// What is an app of Void's packages, with its setup.
    pub const fn void(&self) -> Option<&VoidApp> {
        match &self.source {
            Source::Void(void) => Some(void),
            Source::Download(_) | Source::Web(_) => None,
        }
    }

    /// The Void packages the app needs, or is.
    pub fn void_packages(&self) -> &[String] {
        match &self.source {
            Source::Download(recipe) => recipe.void_packages(),
            Source::Void(void) => &void.packages,
            Source::Web(_) => &[],
        }
    }

    /// What removing the app does besides, and what it keeps of its own.
    pub fn removal(&self) -> Option<&Removal> {
        match &self.source {
            Source::Download(recipe) => recipe.remove.as_ref(),
            Source::Void(void) => void.removal.as_ref(),
            Source::Web(_) => None,
        }
    }

    /// The website of a web app.
    pub const fn web(&self) -> Option<&WebApp> {
        match &self.source {
            Source::Download(_) | Source::Void(_) => None,
            Source::Web(web) => Some(web),
        }
    }
}
