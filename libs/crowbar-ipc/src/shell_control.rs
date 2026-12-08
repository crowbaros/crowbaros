// SPDX-License-Identifier: MIT
//! How the shell is handed its control channel to Fulcrum (ADR 0032).
//!
//! Base's `crowbar-shell-connect` connects to the compositor's control
//! socket as the shell's account and then becomes the shell, which inherits
//! the connection. The messages on the channel are Fulcrum's to define
//! (`compositor/README.md`, "The control channel").

/// Environment variable holding the number of the file descriptor that is
/// the shell's control channel. `crowbar-shell-connect` sets it, the shell
/// adopts the descriptor it names, and the shell removes it from the
/// environment of every program it starts.
pub const FD_ENV: &str = "CROWBAR_SHELL_CONTROL_FD";
