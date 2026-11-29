// SPDX-License-Identifier: MIT
//! Typed focus-handle pool replacing fixed-capacity magic-indexed `Vec<FocusHandle>` arrays.

use gpui::{App, FocusHandle};
use std::{collections::HashMap, hash::Hash};

/// Lazily allocates and reuses stable tab-stoppable [`FocusHandle`]s keyed by any typed key `K`.
///
/// Eliminates fixed-size `Vec<FocusHandle>` arrays with hand-numbered index offsets and prevents
/// out-of-bounds panics when dynamic lists grow.
#[derive(Debug)]
pub struct FocusPool<K> {
    handles: HashMap<K, FocusHandle>,
}

impl<K> Default for FocusPool<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K> FocusPool<K> {
    pub fn new() -> Self {
        Self {
            handles: HashMap::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.handles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.handles.is_empty()
    }

    pub fn clear(&mut self) {
        self.handles.clear();
    }
}

impl<K: Eq + Hash> FocusPool<K> {
    /// Return the existing [`FocusHandle`] for `key`, or allocate a new tab-stoppable one.
    pub fn handle(&mut self, key: K, cx: &mut App) -> FocusHandle {
        self.handles
            .entry(key)
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    /// Look up an already-allocated [`FocusHandle`] without creating one.
    pub fn get(&self, key: &K) -> Option<&FocusHandle> {
        self.handles.get(key)
    }

    /// Drop handles for keys that are no longer mounted.
    pub fn retain<F>(&mut self, mut keep: F)
    where
        F: FnMut(&K) -> bool,
    {
        self.handles.retain(|k, _| keep(k));
    }
}
