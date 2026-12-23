// SPDX-License-Identifier: MIT
//! Shared async page lifecycle state (`AsyncState<T>`), replacing per-page
//! `*_loaded`, `*_loading`, `*_busy`, `*_unavailable`, `*_error`, and `*_status`
//! field bags.

/// Core data phase for an asynchronously loaded settings resource.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum AsyncData<T> {
    #[default]
    Idle,
    Loading,
    Ready(T),
    Unavailable(String),
    Failed(String),
}

/// Complete async page state: data lifecycle, in-flight refresh/mutation locks,
/// inline error, and footer status message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AsyncState<T> {
    pub(crate) data: AsyncData<T>,
    pub(crate) refreshing: bool,
    pub(crate) busy: bool,
    pub(crate) error: Option<String>,
    pub(crate) status: String,
}

impl<T> Default for AsyncState<T> {
    fn default() -> Self {
        Self {
            data: AsyncData::Idle,
            refreshing: false,
            busy: false,
            error: None,
            status: String::new(),
        }
    }
}

impl<T> AsyncState<T> {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn is_idle(&self) -> bool {
        matches!(self.data, AsyncData::Idle)
    }

    pub(crate) fn is_initial_loading(&self) -> bool {
        matches!(self.data, AsyncData::Loading)
    }

    /// True whenever a load or refresh is in flight.
    pub(crate) fn is_loading(&self) -> bool {
        matches!(self.data, AsyncData::Loading) || self.refreshing
    }

    /// True whenever any load, refresh, or mutation is in flight.
    pub(crate) fn is_in_flight(&self) -> bool {
        self.is_loading() || self.busy
    }

    pub(crate) fn can_refresh(&self) -> bool {
        !self.is_in_flight()
    }

    pub(crate) fn value(&self) -> Option<&T> {
        match &self.data {
            AsyncData::Ready(v) => Some(v),
            _ => None,
        }
    }

    pub(crate) fn value_mut(&mut self) -> Option<&mut T> {
        match &mut self.data {
            AsyncData::Ready(v) => Some(v),
            _ => None,
        }
    }

    pub(crate) fn unavailable(&self) -> Option<&str> {
        match &self.data {
            AsyncData::Unavailable(reason) => Some(reason.as_str()),
            _ => None,
        }
    }

    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref().or(match &self.data {
            AsyncData::Failed(msg) => Some(msg.as_str()),
            _ => None,
        })
    }

    /// Attempts to start a load/refresh. Returns `false` if a load or mutation
    /// is already in flight.
    pub(crate) fn begin_refresh(&mut self) -> bool {
        if self.is_in_flight() {
            return false;
        }
        if matches!(self.data, AsyncData::Idle | AsyncData::Failed(_)) {
            self.data = AsyncData::Loading;
        }
        self.status.clear();
        self.refreshing = true;
        self.error = None;
        true
    }

    /// Attempts to start a mutation. Strictly mutually exclusive with any
    /// in-flight load, refresh, or other mutation so a stale refresh can never
    /// overwrite a newer mutation result or erase a mutation error.
    pub(crate) fn begin_mutation(&mut self, pending_status: impl Into<String>) -> bool {
        if self.is_in_flight() {
            return false;
        }
        self.busy = true;
        self.error = None;
        self.status = pending_status.into();
        true
    }

    /// Completes an in-flight refresh with fresh data.
    pub(crate) fn finish_ready(&mut self, value: T) {
        self.refreshing = false;
        self.data = AsyncData::Ready(value);
        self.error = None;
    }

    /// Completes an in-flight refresh and keeps the data, which is newer than
    /// what the refresh read.
    pub(crate) fn finish_kept(&mut self) {
        self.refreshing = false;
        self.error = None;
    }

    /// Updates ready data from an out-of-band watcher without clearing
    /// in-flight `busy`, `refreshing`, or inline errors.
    pub(crate) fn sync_value(&mut self, value: T) {
        self.data = AsyncData::Ready(value);
    }

    pub(crate) fn finish_unavailable(&mut self, reason: impl Into<String>) {
        self.refreshing = false;
        self.data = AsyncData::Unavailable(reason.into());
        self.error = None;
    }

    /// Records a load/refresh failure. Keeps previously loaded `Ready` data on
    /// screen while surfacing the inline error banner.
    pub(crate) fn finish_load_failed(&mut self, error: impl Into<String>) {
        let msg = error.into();
        self.refreshing = false;
        if !matches!(self.data, AsyncData::Ready(_)) {
            self.data = AsyncData::Failed(msg.clone());
        }
        self.error = Some(msg);
    }

    pub(crate) fn finish_mutation_ok(&mut self, value: T, status: impl Into<String>) {
        self.busy = false;
        self.data = AsyncData::Ready(value);
        self.error = None;
        self.status = status.into();
    }

    pub(crate) fn finish_mutation_err(&mut self, error: impl Into<String>, status: impl Into<String>) {
        self.busy = false;
        self.error = Some(error.into());
        self.status = status.into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_reports_loading_until_the_read_finishes() {
        let mut state = AsyncState::new();
        assert!(state.begin_refresh());
        state.finish_load_failed("Read failed");
        assert!(state.begin_refresh());
        assert!(state.is_initial_loading());
        assert_eq!(state.error(), None);
        state.finish_ready(1);
        assert!(state.begin_mutation("Updating"));
        assert!(!state.begin_refresh());
        assert_eq!(state.status, "Updating");
        state.finish_mutation_ok(2, "Updated");
        assert!(state.begin_refresh());
        assert_eq!(state.value(), Some(&2));
        assert!(state.status.is_empty());
    }

    #[test]
    fn lifecycle_transitions_preserve_ready_data_on_refresh_and_lock_when_busy() {
        let mut state: AsyncState<Vec<u32>> = AsyncState::new();
        assert!(state.is_idle());
        assert!(state.can_refresh());

        assert!(state.begin_refresh());
        assert!(state.is_initial_loading());
        assert!(state.is_loading());
        assert!(!state.can_refresh());
        assert!(!state.begin_refresh(), "overlapping refresh must be rejected");

        state.finish_ready(vec![1, 2]);
        assert!(!state.is_loading());
        assert_eq!(state.value(), Some(&vec![1, 2]));
        assert!(state.can_refresh());

        assert!(state.begin_refresh());
        assert!(!state.is_initial_loading());
        assert!(state.is_loading());
        assert_eq!(state.value(), Some(&vec![1, 2]));

        state.finish_load_failed("temporary error");
        assert!(!state.is_loading());
        assert_eq!(state.value(), Some(&vec![1, 2]));
        assert_eq!(state.error(), Some("temporary error"));

        assert!(state.begin_mutation("Updating…"));
        assert!(state.busy);
        assert!(!state.can_refresh());
        assert!(!state.begin_mutation("Second mutation"));
        assert!(!state.begin_refresh());

        state.finish_mutation_ok(vec![1, 2, 3], "Updated.");
        assert!(!state.busy);
        assert_eq!(state.value(), Some(&vec![1, 2, 3]));
        assert_eq!(state.status, "Updated.");
        assert_eq!(state.error(), None);
    }

    #[test]
    fn unavailable_and_initial_failure_states_clear_stale_flags() {
        let mut state: AsyncState<String> = AsyncState::new();
        assert!(state.begin_refresh());
        state.finish_unavailable("Service not running");
        assert_eq!(state.unavailable(), Some("Service not running"));
        assert_eq!(state.error(), None);
        assert_eq!(state.value(), None);

        assert!(state.begin_refresh());
        state.finish_load_failed("D-Bus timed out");
        assert_eq!(state.error(), Some("D-Bus timed out"));
        assert_eq!(state.unavailable(), None);
        assert_eq!(state.value(), None);
    }

    #[test]
    fn refresh_and_mutation_are_mutually_exclusive_and_watcher_sync_preserves_busy() {
        let mut state: AsyncState<u32> = AsyncState::new();

        assert!(state.begin_refresh());
        assert!(!state.begin_mutation("Mutating during refresh…"));
        assert!(!state.busy && state.refreshing);
        state.finish_ready(42);
        assert_eq!(state.value(), Some(&42));
        assert!(!state.is_in_flight());

        assert!(state.begin_mutation("Mutating…"));
        assert!(!state.begin_refresh());
        assert!(!state.begin_mutation("Second mutation"));
        assert!(state.busy && !state.refreshing);

        state.error = Some("keep me".into());
        state.sync_value(99);
        assert_eq!(state.value(), Some(&99));
        assert!(state.busy);
        assert_eq!(state.error(), Some("keep me"));

        state.finish_mutation_ok(100, "Done.");
        assert!(!state.is_in_flight());
        assert_eq!(state.value(), Some(&100));
        assert_eq!(state.error(), None);
        assert!(state.begin_refresh());
    }
}
