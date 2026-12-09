//! Protocol and package version constants shared across Lever modules.

/// Lever's protocol version spoken on both the surface and person sockets.
pub(crate) const PROTOCOL_VERSION: u64 = crowbar_ipc::frames::VERSION_1 as u64;

/// Lever's package version reported in `status` replies and client handshakes.
pub(crate) const LEVER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Parses a `MAJOR.MINOR[.PATCH]` prefix from a version string.
pub fn parse_semver(s: &str) -> Option<(u64, u64, u64)> {
    let s = s.trim();
    let s = s.strip_prefix('v').or_else(|| s.strip_prefix('V')).unwrap_or(s);
    let core = s.split(['-', '+']).next().unwrap_or(s);
    let mut parts = core.split('.');
    let major: u64 = parts.next()?.parse().ok()?;
    let minor: u64 = parts.next()?.parse().ok()?;
    let patch: u64 = match parts.next() {
        Some(p) => p.parse().ok()?,
        None => 0,
    };
    Some((major, minor, patch))
}
