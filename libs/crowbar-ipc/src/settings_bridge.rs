// SPDX-License-Identifier: MIT
//! Where Fulcrum's settings bridge is reached: the socket's path on Base,
//! and the environment variable that names it to the person's programs.
//!
//! The requests and replies that go over the socket are `crowbar-protocol`'s.
//! These two are here because `crowbar-person`, which sets the variable for
//! every app the launcher starts, is linked into the root helper and so
//! links this crate and never that one.

/// Environment variable pointing to Fulcrum's settings bridge socket.
pub const SOCKET_ENV: &str = "CROWBAR_DISPLAY_SOCKET";

/// Default settings bridge socket path on Base when [`SOCKET_ENV`] is unset
/// (for example, at a console or over SSH while the desktop is running).
pub const DEFAULT_SOCKET_PATH: &str = "/run/crowbar-displays/socket";
