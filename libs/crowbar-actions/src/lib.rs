// SPDX-License-Identifier: MIT
//! CrowbarOS OS actions library (ADR 0049).
//!
//! Every act the OS offers has a two-word name (`<thing> <act>`), typed
//! arguments, a typed answer, and mutation/privilege metadata. Apps link this
//! crate directly; the `crowbar` command is a thin face on it; Lever makes the
//! Agent's tools from `crowbar describe`.

pub mod appearance;
pub mod apps;
pub mod bluez;
pub mod describe;
pub mod dispatch;
pub mod displays;
pub mod error;
pub mod fulcrum;
pub mod input;
pub mod iwd;
pub mod meminfo;
pub mod power;
pub mod pw_mon;
pub mod root_helper;
pub mod services;
pub(crate) mod settings_model;
pub(crate) mod settings_store;
pub mod snapshots;
pub mod software;
#[expect(
    unsafe_code,
    reason = "sigaction, the handler's write to its wake pipe, and re-raising a caught signal use libc"
)]
pub mod terminal;
pub mod vendor_apps;
pub mod watch;
pub mod windows;
pub mod wpctl;

pub use describe::{ActionDescriptor, ActionId, CatalogDescription, DESCRIPTION_SCHEMA_VERSION, describe};
pub use error::{ActionError, AskRefusal, ErrorKind};
