//! Thread-scoped Shares and Allowances enforced by Fulcrum.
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
/// display on every take.
pub(crate) const CAPTURE_OUTLINE_DURATION: Duration = Duration::from_millis(1500);

mod outlines;
mod recordings;

pub(crate) use recordings::AskedRecording;
