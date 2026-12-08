//! A recipe: one TOML file that describes one vendor app (ADR 0040, ADR 0065),
//! and where the command looks for it. `recipes/README.md` lists every key.

mod discovery;
mod model;
mod render;
#[cfg(test)]
mod tests;
mod validate;

pub use discovery::{Found, Places, SHIPPED_RECIPES_DIR};
pub use model::with_version;
pub use model::{Checksum, Desktop, Field, Format, InstallStep, Origin, Recipe, RootCommand, RootSteps, makes_program};
pub use validate::{check_creates, check_name, parse};
