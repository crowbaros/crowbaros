//! Thread-scoped Shares and Allowances enforced by Fulcrum (ADR 0044).
//!
//! The shell grants and revokes Shares over its trusted control channel. A
//! grant is accepted only while the desktop is unlocked, the Agent's surface
//! is mapped, and Fulcrum recently saw real human pointer or keyboard input on
//! the Agent's surface (never synthetic input from any Agent pointer or
//! keyboard).
//!
//! Shares and Allowances live strictly in Fulcrum's memory. Allowances end on
//! explicit revoke, when a pinned window closes or display disappears, when the
//! thread is archived or deleted, or when Lever or Fulcrum disconnects or
//! restarts. Reads on the Agent socket are always refused while locked, even
//! when YOLO mode is enabled.

use std::time::Duration;

/// Duration of the brief accent outline drawn around a captured window or
/// display on every take (ADR 0044).
pub(crate) const CAPTURE_OUTLINE_DURATION: Duration = Duration::from_millis(1500);
/// Maximum length of a thread identifier accepted on the share ops.
const MAX_THREAD_ID_BYTES: usize = 128;
/// Maximum length of an optional single-use share token.
const MAX_SHARE_TOKEN_BYTES: usize = 128;

mod control;
mod outlines;
