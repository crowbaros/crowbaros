// SPDX-License-Identifier: MIT
//! Shared local IPC primitives for CrowbarOS:
//!
//! - [`cgroup`]: Lever's per-thread control group path contract and
//!   `/proc/<pid>/cgroup` parser (ADR 0050, ADR 0054).
//! - [`describe`]: the action catalog `crowbar describe` prints and Lever
//!   reads, and its schema version (ADR 0049).
//! - [`frames`]: 4-byte big-endian length-prefixed JSON framing, incremental
//!   decoding, version-1 handshakes, and monotonic deadline I/O.
//! - [`launcher`]: the wire contract of Base's launcher service: its sockets,
//!   the requests each reads, and the limits both ends hold to.
//! - [`line`]: bounded newline-delimited JSON RPC over Unix stream sockets.
//! - [`login`]: whether a peer came from a login, a text console or SSH.
//! - [`notifications`]: the link between the notification service and the
//!   shell, and the bounds both ends hold its text to.
//! - [`peer`]: safe `SO_PEERCRED` and `SO_PEERPIDFD` peer lookups.
//! - [`protocol`]: strongly typed Lever wire contract and desktop context types.
//! - [`request`]: the one JSON line in and one out that the sockets of Base's
//!   unlock helper and launcher share.
//! - [`root_helper`]: typed framed wire protocol for Base's root helper (ADR 0054).
//! - [`secret`]: a buffer for the person's password that never moves and is
//!   zeroed when dropped.
//!
//! All `unsafe` code is isolated to kernel socket syscalls in [`peer`],
//! non-blocking `connect`/`poll` in [`frames`], and the volatile writes that
//! zero a secret in [`secret`].

#![deny(unsafe_code)]

pub mod cgroup;
pub mod describe;
pub mod frames;
pub mod launcher;
pub mod line;
pub mod login;
pub mod notifications;
#[expect(unsafe_code, reason = "peer identity ioctls/sockopts and geteuid use libc")]
pub mod peer;
pub mod protocol;
pub mod request;
pub mod root_helper;
#[expect(unsafe_code, reason = "volatile secret zeroing uses ptr::write_volatile")]
pub mod secret;

pub use peer::{PeerCred, current_euid, peer_cred, peer_uid};
