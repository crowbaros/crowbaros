//! A recipe: one TOML file that describes one vendor app (ADR 0040, ADR 0065),
//! and where the command looks for it. `recipes/README.md` lists every key.

mod discovery;
mod model;
mod render;
#[cfg(test)]
mod tests;
mod validate;

pub(crate) use discovery::{Found, Places};
pub use model::{Checksum, Desktop, Field, Format, InstallStep, Origin, Recipe, RootCommand, RootSteps};
pub(crate) use model::{MAX_ROOT_COMMAND_ARGS, MAX_ROOT_PACKAGES, with_version};
pub(crate) use validate::{check_creates, check_name, makes_program, parse};
