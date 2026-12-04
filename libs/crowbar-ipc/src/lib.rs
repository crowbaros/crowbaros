// SPDX-License-Identifier: MIT
//! Shared local IPC primitives for CrowbarOS:
//!
//! - [`cgroup`]: Lever's per-thread control group path contract and
//!   `/proc/<pid>/cgroup` parser (ADR 0050, ADR 0054).
//! - [`frames`]: 4-byte big-endian length-prefixed JSON framing, incremental
//!   decoding, version-1 handshakes, and monotonic deadline I/O.
//! - [`line`]: bounded newline-delimited JSON RPC over Unix stream sockets.
//! - [`notifications`]: the link between the notification service and the
//!   shell, and the bounds both ends hold its text to.
//! - [`peer`]: safe `SO_PEERCRED` and `SO_PEERPIDFD` peer lookups.
//! - [`protocol`]: strongly typed Lever wire contract and desktop context types.
//! - [`root_helper`]: typed framed wire protocol for Base's root helper (ADR 0054).
//!
//! All `unsafe` code is isolated to kernel socket syscalls in [`peer`] and
//! non-blocking `connect`/`poll` in [`frames`].

#![deny(unsafe_code)]

pub mod cgroup;
pub mod frames;
pub mod line;
pub mod notifications;
#[allow(unsafe_code)]
pub mod peer;
pub mod protocol;
pub mod root_helper;

pub use peer::{PeerCred, peer_cred, peer_uid};
