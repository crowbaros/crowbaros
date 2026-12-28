// SPDX-License-Identifier: MIT
//! CrowbarOS OS actions library.
//!
//! Every act the OS offers has a two-word name (`<thing> <act>`), typed
//! arguments, a typed answer, and mutation/privilege metadata. Apps link this
//! crate directly; the `crowbar` command is a thin face on it; Lever makes the
//! Agent's tools from `crowbar describe`.

#![recursion_limit = "256"]

pub mod appearance;
pub mod apps;
pub mod bluetooth;
pub mod bluez;
pub mod chrony;
mod curl;
pub mod dbus_props;
pub mod default_apps;
pub mod describe;
pub mod diagnostics;
pub mod dispatch;
pub mod displays;
pub mod error;
pub mod ffmpeg;
pub mod fulcrum;
pub mod git;
pub mod gsettings;
pub mod idle_art;
pub mod input;
pub mod iwd;
pub mod job;
pub mod meminfo;
pub mod network;
pub mod open_with;
pub mod packs;
mod pending_package;
pub mod power;
pub mod pw_mon;
pub mod record;
pub mod remote;
pub mod root_helper;
pub mod screencopy;
pub mod services;
pub(crate) mod settings_model;
pub(crate) mod settings_store;
pub mod snapshots;
pub mod software;
pub mod sound;
pub mod spelling;
pub mod system_copy;
#[cfg(test)]
mod test_clock;
#[cfg(test)]
mod test_scripts;
pub mod text;
pub mod theme;
pub mod time_format;
pub mod time_zone;
pub mod transfer;
pub mod vendor_apps;
pub mod viewer;
pub mod watch;
pub mod windows;
pub mod wpctl;
pub mod zone_suggestions;

pub use describe::{ActionDescriptor, ActionId, CatalogDescription, DESCRIPTION_SCHEMA_VERSION, describe};
pub use error::{ActionError, AskRefusal, ErrorKind};
pub use settings_store::visible as visible_settings;
