use crowbar_protocol::lever::ShareAudit;

/// Classification state for a harness tool call identified as a Share read.
#[derive(Debug, Clone)]
pub(super) struct ShareActState {
    pub(super) kind: &'static str,
    /// Turn number of this act instance so a reused `harness_call_id` on a
    /// later turn resets cleanly while duplicate same-turn `ToolCall`s keep
    /// their classification and `audit_consumed` state.
    pub(super) turn: u64,
    /// Exact `ShareAudit` bound to this call when matched by payload
    /// fingerprint before completion, so concurrent out-of-order Share reads
    /// each record their own metadata.
    pub(super) pending_audit: Option<ShareAudit>,
    /// True when this act's payload matched multiple distinct pending captures
    /// ambiguously so completion must not guess via FIFO fallback.
    pub(super) ambiguous_audit: bool,
    pub(super) audit_consumed: bool,
}

/// Result of matching a harness act's `raw_detail` against queued Share audits.
pub(super) enum ShareAuditMatch {
    Matched(&'static str, ShareAudit),
    Ambiguous,
    None,
}

/// Queued MCP Share read audit waiting for its ACP act row, paired with a
/// bounded in-memory payload fingerprint (never persisted to SQLite) so raw
/// share output arriving under an arbitrary or pre-announced title is still
/// recognized and sanitized before reaching SQLite.
pub(super) struct PendingShareAudit {
    pub(super) audit: ShareAudit,
    pub(super) fingerprint: Option<String>,
    /// Full-payload SHA-256 digest of the normalized base64 image capture so
    /// distinct PNGs sharing a prefix never collide during audit attribution.
    pub(super) image_digest: Option<[u8; 32]>,
    /// Normalized base64 prefix (up to 4096 bytes) used only when an echo is
    /// truncated (`>= 64` base64 chars) and uniquely identifies one audit.
    pub(super) image_prefix: Option<String>,
}
