// SPDX-License-Identifier: MIT
//! Shared unsaved-changes close guard (`DraftGuard`).
//!
//! Pure Rust — tracks both revision-based drafts (handling async saves where new edits arrive
//! while persistence is in flight) and external boolean dirty checks.

/// Tracks whether a draft has unsaved changes and whether a close-confirmation prompt is active.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DraftGuard {
    revision: u64,
    saved: u64,
    pub confirming_close: bool,
}

impl DraftGuard {
    /// Record an edit to the draft, advancing its revision and dismissing any active close prompt.
    pub fn changed(&mut self) {
        self.revision = self.revision.saturating_add(1);
        self.confirming_close = false;
    }

    /// Return the current draft revision token to pass to [`Self::saved`] when persistence
    /// succeeds.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Record that the draft at `revision` was persisted. If newer edits occurred after
    /// `revision`, [`Self::is_dirty`] remains `true`.
    pub fn saved(&mut self, revision: u64) {
        self.saved = revision;
    }

    /// Whether the draft has edits newer than the last saved revision.
    pub fn is_dirty(&self) -> bool {
        self.revision != self.saved
    }

    /// Request closing using the internal revision counter.
    ///
    /// Returns `true` when closing may proceed immediately, or `false` when unsaved edits exist
    /// (setting `confirming_close = true`).
    pub fn request_close(&mut self) -> bool {
        self.request_close_if(self.is_dirty())
    }

    /// Request closing given an external `has_unsaved_edits` flag (for views that compute
    /// dirtiness by comparing draft vs saved state directly).
    ///
    /// Returns `true` when closing may proceed immediately, or `false` when unsaved edits exist
    /// (setting `confirming_close = true`).
    pub fn request_close_if(&mut self, has_unsaved_edits: bool) -> bool {
        self.confirming_close = has_unsaved_edits;
        !self.confirming_close
    }

    /// Dismiss the close-confirmation prompt and keep editing.
    pub fn keep_editing(&mut self) {
        self.confirming_close = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_preserves_unsaved_work_and_a_late_save_does_not_erase_edits() {
        let mut draft = DraftGuard::default();
        assert!(!draft.is_dirty());
        assert!(draft.request_close());

        draft.changed();
        assert!(draft.is_dirty());
        assert!(!draft.request_close());
        assert!(draft.confirming_close);

        draft.keep_editing();
        assert!(!draft.confirming_close);

        let saving = draft.revision();
        draft.changed();
        draft.saved(saving);
        assert!(draft.is_dirty());
        assert!(!draft.request_close());

        draft.saved(draft.revision());
        assert!(!draft.is_dirty());
        assert!(draft.request_close());
    }

    #[test]
    fn request_close_if_tracks_external_dirty_checks() {
        let mut draft = DraftGuard::default();
        assert!(draft.request_close_if(false));
        assert!(!draft.confirming_close);

        assert!(!draft.request_close_if(true));
        assert!(draft.confirming_close);

        draft.keep_editing();
        assert!(!draft.confirming_close);
    }
}
