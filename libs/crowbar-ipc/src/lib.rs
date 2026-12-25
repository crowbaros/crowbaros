// SPDX-License-Identifier: MIT
//! Shared local IPC primitives for CrowbarOS:
//!
//! - [`cgroup`]: Lever's per-thread control group path contract and
//!   `/proc/<pid>/cgroup` parser.
//! - [`frames`]: 4-byte big-endian length-prefixed JSON framing, incremental
//!   decoding, version-1 handshakes, and monotonic deadline I/O.
//! - [`identity_check`]: what the identity service asks of Base's unlock
//!   helper, and the apps that can have the person's identity checked.
//! - [`line`]: bounded newline-delimited JSON RPC over Unix stream sockets,
//!   and the one JSON line in and one out that the sockets of Base's unlock
//!   helper and launcher share.
//! - [`login`]: whether a peer came from a login, a text console or SSH.
//! - [`package_use`]: whether a program XBPS knows nothing of uses a Void
//!   package, which Base's root helper and the vendor-app installer both ask.
//! - [`peer`]: safe `SO_PEERCRED` and `SO_PEERPIDFD` peer lookups.
//! - [`process`]: when a process started, from `/proc/<pid>/stat`, to tell it
//!   from a later one with the same ID.
//! - [`root_helper`]: typed framed wire protocol for Base's root helper.
//! - [`secret`]: a buffer for the person's password that never moves and is
//!   zeroed when dropped.
//! - [`secret_service`]: Freedesktop Secret Service D-Bus names shared by
//!   Base's unlock helper and Lever.
//! - [`settings_bridge`]: where Fulcrum's settings bridge is reached, and the
//!   environment variable that names its socket.
//! - [`shell_control`]: the environment variable that hands the shell its
//!   control channel to Fulcrum.
//! - [`time_zone`]: where the machine's time zone is kept, and how a zone's
//!   name is checked.
//! - [`unlock`]: the request the shell writes on the unlock helper's socket
//!   and the reply the helper writes back.
//! - [`utc`]: a moment as its date and time of day in UTC.
//!
//! The desktop's wire contracts (Lever's protocol, the launcher's requests,
//! the notification link, and the action catalog) are `crowbar-protocol`,
//! which depends on this crate. This crate never depends on it, so the root
//! helper links none of them.
//!
//! All `unsafe` code is isolated to kernel socket syscalls in [`peer`],
//! non-blocking `connect`/`poll` in [`frames`], the volatile writes that
//! zero a secret in [`secret`], and the adoption of the descriptor the shell
//! is handed in [`shell_control`].

pub mod cgroup;
pub mod frames;
pub mod identity_check;
pub mod line;
pub mod login;
pub mod package_use;
#[expect(unsafe_code, reason = "peer identity ioctls/sockopts and geteuid use libc")]
pub mod peer;
pub mod process;
pub mod root_helper;
#[expect(unsafe_code, reason = "volatile secret zeroing uses ptr::write_volatile")]
pub mod secret;
pub mod secret_service;
pub mod settings_bridge;
#[expect(
    unsafe_code,
    reason = "adopting a descriptor by its number and marking it close-on-exec use libc"
)]
pub mod shell_control;
pub mod time_zone;
pub mod unlock;
pub mod utc;

pub use peer::{PeerCred, current_euid, peer_cred, peer_uid};
