// SPDX-License-Identifier: MIT
//! The small decoded pictures the drawer keeps between frames.

use std::collections::HashMap;

/// How many pictures stay once the drawer no longer shows them.
const KEPT: usize = 128;

struct Preview<T> {
    /// `None` for a picture that could not be decoded.
    image: Option<T>,
    used: u64,
}

pub(crate) struct Previews<T> {
    frame: u64,
    kept: HashMap<String, Preview<T>>,
}

impl<T> Default for Previews<T> {
    fn default() -> Self {
        Self {
            frame: 0,
            kept: HashMap::new(),
        }
    }
}

impl<T: Clone> Previews<T> {
    /// The picture under `key`, decoded the first time it is asked for. One
    /// that could not be decoded is not tried again.
    pub(super) fn get(&mut self, key: &str, decode: impl FnOnce() -> Option<T>) -> Option<T> {
        if let Some(preview) = self.kept.get_mut(key) {
            preview.used = self.frame;
            return preview.image.clone();
        }
        let image = decode();
        let preview = Preview {
            image: image.clone(),
            used: self.frame,
        };
        self.kept.insert(key.to_owned(), preview);
        image
    }

    /// Begins a frame. Returns the pictures over the limit, the longest
    /// unused first, and never one the last frame showed.
    pub(super) fn next_frame(&mut self) -> Vec<T> {
        let shown = self.frame;
        self.frame += 1;
        let over = self.kept.len().saturating_sub(KEPT);
        if over == 0 {
            return Vec::new();
        }
        let mut unused: Vec<(u64, String)> = self
            .kept
            .iter()
            .filter(|(_, preview)| preview.used < shown)
            .map(|(key, preview)| (preview.used, key.clone()))
            .collect();
        unused.sort_unstable();
        unused
            .into_iter()
            .take(over)
            .filter_map(|(_, key)| self.kept.remove(&key)?.image)
            .collect()
    }

    pub(super) fn take_all(&mut self) -> Vec<T> {
        self.kept.drain().filter_map(|(_, preview)| preview.image).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{KEPT, Previews};
    use proptest::prelude::*;
    use std::collections::BTreeSet;

    proptest! {
        #[test]
        fn a_picture_the_last_frame_showed_stays_and_the_rest_are_bounded(
            frames in prop::collection::vec(prop::collection::vec(0u16..400, 0..220), 1..8),
        ) {
            let mut previews = Previews::default();
            let mut held = BTreeSet::new();
            for shown in frames {
                for key in &shown {
                    let decoded = previews.get(&key.to_string(), || Some(*key));
                    prop_assert_eq!(decoded, Some(*key));
                    held.insert(*key);
                }
                let shown: BTreeSet<u16> = shown.into_iter().collect();
                for dropped in previews.next_frame() {
                    prop_assert!(!shown.contains(&dropped));
                    prop_assert!(held.remove(&dropped));
                }
                prop_assert!(held.len() <= KEPT.max(shown.len()));
            }
            let left: BTreeSet<u16> = previews.take_all().into_iter().collect();
            prop_assert_eq!(left, held);
        }
    }

    #[test]
    fn the_longest_unused_goes_first_and_a_failed_decode_is_not_repeated() {
        let mut previews = Previews::default();
        for key in 0..=KEPT {
            previews.get(&key.to_string(), || Some(key));
            assert!(previews.next_frame().is_empty() || key == KEPT);
        }
        previews.get("0", || None);
        previews.next_frame();
        previews.get("new", || Some(usize::MAX));
        assert_eq!(previews.next_frame(), [2]);
        let mut tries = 0;
        for _ in 0..3 {
            assert_eq!(
                previews.get("broken", || {
                    tries += 1;
                    None
                }),
                None
            );
            previews.next_frame();
        }
        assert_eq!(tries, 1);
    }
}
