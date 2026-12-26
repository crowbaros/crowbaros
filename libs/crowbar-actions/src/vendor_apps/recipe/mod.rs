//! A recipe: one TOML file that describes one app of the catalog,
//! and where the command looks for it. `recipes/README.md` lists every key.

mod app;
mod discovery;
mod entry;
mod model;
mod next;
mod render;
mod saved_by;
mod taken_from;
#[cfg(test)]
mod tests;
mod validate;
mod void;
mod web;

pub use app::{App, Group, check_app_name, paragraphs};
pub(super) use discovery::shipped_recipes;
pub use discovery::{Found, Places, RecipeFile, SHIPPED_RECIPES_DIR};
pub use entry::{AppKind, Entry, EntryInput, Source};
pub use model::with_version;
pub use model::{
    Checksum, Desktop, Field, Format, GITHUB_API, InstallStep, Origin, Recipe, Removal, RootCommand, RootSteps, Start,
    StartAction, System, makes_program,
};
pub use next::Next;
pub use saved_by::saved_by;
pub use taken_from::{AptPackage, TakenFrom};
pub(crate) use validate::MAX_HOLDS;
pub use validate::{MAX_VERSION_ENV, check_creates, check_keeps, check_name, check_version_env, check_work};
pub use void::{PERSON, VoidApp};
pub use web::WebApp;
