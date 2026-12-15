// SPDX-License-Identifier: MIT

use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};

use super::word_key;

/// Temporary exceptions shared only by views and workers for the same draft or document.
#[derive(Clone, Default)]
pub struct IgnoredWords(Arc<Mutex<HashSet<String>>>);

impl std::fmt::Debug for IgnoredWords {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("IgnoredWords")
    }
}

impl IgnoredWords {
    pub fn same_scope(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub fn ignore(&self, word: &str) {
        if let Some(key) = word_key(word) {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(key);
        }
    }

    pub fn contains(&self, word: &str) -> bool {
        let words = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        !words.is_empty() && word_key(word).is_some_and(|key| words.contains(&key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_belong_to_one_draft_and_use_the_dictionary_key() {
        let first = IgnoredWords::default();
        let stashed = first.clone();
        let other = IgnoredWords::default();
        first.ignore("L’été");
        assert!(first.same_scope(&stashed));
        assert!(stashed.contains("L'ÉTÉ"));
        assert!(!first.same_scope(&other));
        assert!(!other.contains("L'été"));
        assert!(!format!("{first:?}").contains("été"));
    }
}
