// SPDX-License-Identifier: MIT
//! LocalSend v2 discovery, identity, transfer, and safe file staging.

#![forbid(unsafe_code)]

pub mod browser;
mod config;
mod discovery;
mod identity;
mod localsend;
mod writer;

pub use config::{ConfigError, ConfigStore, default_alias, default_download_dir};
pub use discovery::{
    Announcement, Discovery, DiscoveryError, DiscoveryListener, MULTICAST_ADDRESS, PEER_TTL, PORT, announcement_bytes,
    now_seconds, register,
};
pub use identity::{Identity, IdentityError, fingerprint};
pub use localsend::{Cancellation, Inbox, Receiver, random_id, send};
pub use writer::{SafeWriter, WriterError, sanitize_relative_path};
