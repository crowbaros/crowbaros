//! Protocol and package version constants shared across Lever modules.

/// Lever's protocol version spoken on both the surface and person sockets.
pub(crate) const PROTOCOL_VERSION: u64 = crowbar_ipc::frames::VERSION_1 as u64;

/// Lever's package version reported in `status` replies and client handshakes.
pub const LEVER_VERSION: &str = env!("CARGO_PKG_VERSION");
