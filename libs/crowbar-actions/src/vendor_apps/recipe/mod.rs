//! A recipe: one TOML file that describes one vendor app,
//! and where the command looks for it. `recipes/README.md` lists every key.

mod discovery;
mod model;
mod render;
#[cfg(test)]
mod tests;
mod validate;

pub use discovery::{Found, Places, SHIPPED_RECIPES_DIR};
pub use model::with_version;
pub use model::{
    Checksum, Desktop, Field, Format, InstallStep, Origin, Recipe, Removal, RootCommand, RootSteps, Start, StartAction,
    makes_program,
};
pub use validate::{MAX_VERSION_ENV, check_creates, check_keeps, check_name, check_version_env, parse};
