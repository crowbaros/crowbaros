// SPDX-License-Identifier: MIT
//! Shared local IPC primitives for CrowbarOS:
//!
//! - [`frames`]: 4-byte big-endian length-prefixed JSON framing, incremental
//!   decoding, version-1 handshakes, and monotonic deadline I/O.
//! - [`line`]: bounded newline-delimited JSON RPC over Unix stream sockets.
//! - [`peer`]: safe `SO_PEERCRED` peer-UID lookup.
//! - [`protocol`]: strongly typed Lever wire contract and desktop context types.
//!
//! All `unsafe` code is isolated to kernel socket syscalls in [`peer`] and
//! non-blocking `connect`/`poll` in [`frames`].

#![deny(unsafe_code)]

pub mod frames;
pub mod line;
#[allow(unsafe_code)]
pub mod peer;
pub mod protocol;

pub use peer::peer_uid;
