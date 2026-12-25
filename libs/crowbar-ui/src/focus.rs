// SPDX-License-Identifier: MIT
//! Typed focus-handle pool replacing fixed-capacity magic-indexed `Vec<FocusHandle>` arrays.

use gpui::{App, FocusHandle, Window};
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

    /// The key whose handle has the keyboard.
    pub fn focused(&self, window: &Window) -> Option<&K> {
        let mut handles = self.handles.iter();
        handles.find_map(|(key, handle)| handle.is_focused(window).then_some(key))
    }

    /// Drop handles for keys that are no longer mounted.
    pub fn retain<F>(&mut self, mut keep: F)
    where
        F: FnMut(&K) -> bool,
    {
        self.handles.retain(|k, _| keep(k));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn focus_pool_reuses_handles_and_prunes_with_retain(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let mut pool = FocusPool::new();
            assert!(pool.is_empty());

            let a1 = pool.handle("a", cx);
            let a2 = pool.handle("a", cx);
            let b = pool.handle("b", cx);
            assert_eq!(a1, a2);
            assert_ne!(a1, b);
            assert_eq!(pool.len(), 2);
            assert_eq!(pool.get(&"a"), Some(&a1));

            pool.retain(|k| *k == "a");
            assert_eq!(pool.len(), 1);
            assert!(pool.get(&"a").is_some());
            assert!(pool.get(&"b").is_none());

            pool.clear();
            assert!(pool.is_empty());
        });
    }
}
