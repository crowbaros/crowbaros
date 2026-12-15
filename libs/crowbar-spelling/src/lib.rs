// SPDX-License-Identifier: MIT

use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{Arc, Mutex},
};

use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};

mod english;
mod load;
pub mod prose;
mod suggest;

#[cfg(test)]
mod tests;

/// The shared dictionary could not be read, verified or understood. Leave text alone and retry later.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Unavailable;

/// Whether a single complete word needs attention.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Check {
    Shipped,
    Learned,
    Misspelled,
    Skip,
}

/// The comparison key for a single word. Keep the original spelling for display.
pub fn word_key(word: &str) -> Option<String> {
    if word.is_empty() || word.len() > 128 {
        return None;
    }
    let mut letter = false;
    for ch in word.chars() {
        if ch.is_ascii_alphabetic() {
            letter = true;
        } else if matches!(ch, '\'' | '’') && letter {
            letter = false;
        } else if !ch.is_ascii() {
            match ch.general_category_group() {
                GeneralCategoryGroup::Letter => letter = true,
                GeneralCategoryGroup::Mark if letter => {}
                _ => return None,
            }
        } else {
            return None;
        }
    }
    letter.then(|| {
        let key = word.to_lowercase();
        if key.contains('’') {
            key.replace('’', "'")
        } else {
            key
        }
    })
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Source {
    Hidden,
    Personal,
    Project,
    Stem,
    Derived,
}

struct Form {
    source: Source,
    preferred: Option<Box<str>>,
}

type Words = HashMap<Box<str>, Form>;

fn insert(words: &mut Words, word: &str, source: Source) -> Result<(), Unavailable> {
    let key = word_key(word).ok_or(Unavailable)?;
    let form = Form {
        source,
        preferred: (word != key).then(|| word.into()),
    };
    match words.entry(key.into_boxed_str()) {
        Entry::Vacant(slot) => {
            slot.insert(form);
        }
        Entry::Occupied(mut slot)
            if source < slot.get().source || source == slot.get().source && form.preferred.is_none() =>
        {
            slot.insert(form);
        }
        Entry::Occupied(_) => {}
    }
    Ok(())
}

/// An immutable snapshot. Clones share the English dictionary and personal vocabulary.
#[derive(Clone)]
pub struct Checker {
    shipped: Arc<Words>,
    personal: Arc<Words>,
}

impl Checker {
    /// Load Base's verified vocabulary on demand. Only a successful load is cached.
    pub fn load() -> Result<Self, Unavailable> {
        static CACHE: Mutex<Option<Arc<Words>>> = Mutex::new(None);
        Self::shared(&CACHE, load::installed)
    }

    fn shared(
        cache: &Mutex<Option<Arc<Words>>>,
        read: impl FnOnce() -> Result<Words, Unavailable>,
    ) -> Result<Self, Unavailable> {
        let mut slot = cache.lock().map_err(|_| Unavailable)?;
        let shipped = match &*slot {
            Some(words) => Arc::clone(words),
            None => {
                let words = Arc::new(read()?);
                *slot = Some(Arc::clone(&words));
                words
            }
        };
        Ok(Self {
            shipped,
            personal: Arc::default(),
        })
    }

    /// Replace the entire learned vocabulary, preserving the first spelling of each distinct word.
    pub fn with_personal<'a>(&self, words: impl IntoIterator<Item = &'a str>) -> Self {
        let mut personal = Words::new();
        for word in words {
            if let Some(key) = word_key(word)
                && !self.shipped.contains_key(key.as_str())
            {
                personal.entry(key.into_boxed_str()).or_insert_with(|| Form {
                    source: Source::Personal,
                    preferred: Some(word.into()),
                });
            }
        }
        Self {
            shipped: Arc::clone(&self.shipped),
            personal: Arc::new(personal),
        }
    }

    /// Classify a word without ranking corrections.
    pub fn check(&self, word: &str) -> Check {
        let Some(key) = word_key(word) else { return Check::Skip };
        if self.shipped.contains_key(key.as_str()) {
            Check::Shipped
        } else if self.personal.contains_key(key.as_str()) {
            Check::Learned
        } else {
            Check::Misspelled
        }
    }

    /// Rank at most five distinct replacements on request, off the input path.
    pub fn suggestions(&self, word: &str) -> Vec<String> {
        let Some(key) = word_key(word) else { return Vec::new() };
        if self.shipped.contains_key(key.as_str()) || self.personal.contains_key(key.as_str()) {
            return Vec::new();
        }
        suggest::rank(&key, self.personal.iter().chain(self.shipped.iter()))
    }
}
