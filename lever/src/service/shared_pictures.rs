//! Which pictures reached a harness as a share, so that none of them is kept
//! as something the Agent looked at.

use crate::store::{MAX_SHARED_PICTURES as MAX_DIGESTS, PictureDigest};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};

/// The digests of the shared pictures of every thread, and the last turn each
/// thread was shown one in.
#[derive(Default)]
pub(super) struct SharedPictures {
    digests: HashSet<PictureDigest>,
    oldest_first: VecDeque<PictureDigest>,
    unsaved: Vec<PictureDigest>,
    shown: HashMap<String, LastShown>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LastShown {
    Now,
    Turn(u64),
}

impl SharedPictures {
    pub(super) fn shown(&mut self, thread: &str, data_base64: &str) {
        self.shown.insert(thread.to_owned(), LastShown::Now);
        if let Some(bytes) = crate::fulcrum::decode_base64(data_base64) {
            let digest = Sha256::digest(&bytes).into();
            self.remember(digest);
            self.unsaved.push(digest);
        }
    }

    /// Knows the pictures an earlier run of Lever saved, the oldest first.
    pub(super) fn restore(&mut self, saved: Vec<PictureDigest>) {
        for digest in saved {
            self.remember(digest);
        }
    }

    /// The digests to save, in the order they were shown.
    pub(super) fn unsaved(&self) -> &[PictureDigest] {
        &self.unsaved
    }

    pub(super) fn saved(&mut self) {
        self.unsaved.clear();
    }

    fn remember(&mut self, digest: PictureDigest) {
        if !self.digests.insert(digest) {
            self.oldest_first.retain(|known| known != &digest);
        }
        self.oldest_first.push_back(digest);
        if self.oldest_first.len() > MAX_DIGESTS
            && let Some(oldest) = self.oldest_first.pop_front()
        {
            self.digests.remove(&oldest);
        }
    }

    pub(super) fn is_shared(&self, digest: &PictureDigest) -> bool {
        self.digests.contains(digest)
    }

    /// Whether the thread had been shown a picture by the end of `turn`, or
    /// has been since.
    pub(super) fn shown_by(&self, thread: &str, turn: u64) -> bool {
        self.shown.get(thread).is_some_and(|last| match last {
            LastShown::Now => true,
            LastShown::Turn(shown) => turn <= *shown,
        })
    }

    pub(super) fn turn_ended(&mut self, thread: &str, turn: u64) {
        if let Some(last @ LastShown::Now) = self.shown.get_mut(thread) {
            *last = LastShown::Turn(turn);
        }
    }

    pub(super) fn forget_thread(&mut self, thread: &str) {
        self.shown.remove(thread);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fulcrum::encode_base64;

    fn digest(n: usize) -> [u8; 32] {
        Sha256::digest(n.to_le_bytes()).into()
    }

    #[test]
    fn the_newest_pictures_shown_are_known_again_and_no_others() {
        let mut state = 17u64;
        let mut pictures = SharedPictures::default();
        let mut order: Vec<usize> = Vec::new();
        for _ in 0..3 * MAX_DIGESTS {
            state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let picture = (state >> 33) as usize % (MAX_DIGESTS + MAX_DIGESTS / 4);
            pictures.shown("thread", &encode_base64(&picture.to_le_bytes()));
            order.push(picture);
        }
        let mut newest = Vec::new();
        for picture in order.iter().rev() {
            if !newest.contains(picture) {
                newest.push(*picture);
            }
        }
        assert!(newest.len() > MAX_DIGESTS);
        for (at, picture) in newest.iter().enumerate() {
            assert_eq!(pictures.is_shared(&digest(*picture)), at < MAX_DIGESTS);
        }
        assert_eq!(pictures.digests.len(), MAX_DIGESTS);
        assert_eq!(pictures.oldest_first.len(), MAX_DIGESTS);
    }

    #[test]
    fn a_turn_counts_as_shown_a_picture_through_the_last_turn_that_was() {
        for shown_in in 1..5u64 {
            let mut pictures = SharedPictures::default();
            for turn in 1..=5 {
                if turn == shown_in {
                    pictures.shown("thread", "cG5n");
                    assert!(pictures.shown_by("thread", turn));
                }
                pictures.turn_ended("thread", turn);
            }
            for turn in 1..=6 {
                assert_eq!(pictures.shown_by("thread", turn), turn <= shown_in);
                assert!(!pictures.shown_by("other", turn));
            }
            pictures.forget_thread("thread");
            assert!(!pictures.shown_by("thread", shown_in));
            assert!(pictures.is_shared(&Sha256::digest(b"png").into()));
        }
    }
}
