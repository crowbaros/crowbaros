// SPDX-License-Identifier: MIT
//! The person's spelling preference and explicit additions to the shared vocabulary.

use crate::settings_store::{self, StoreSpec};
use crate::{ActionError, ErrorKind};
use crowbar_spelling::word_key;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;

#[cfg(test)]
mod tests;

pub(crate) const FILE_NAME: &str = "spelling.json";

const STORE: StoreSpec = StoreSpec {
    title: "Spelling settings",
    noun: "spelling settings",
    temp_prefix: "spelling",
    max_bytes: 64 * 1024,
    expected_schema: 1,
    write_denied_hint: None,
    save_failed_hint: None,
    lock_conflict_msg: "Another spelling save is in progress. Try again.",
};

/// Storage belongs to the person, including when the launcher acts for the shell.
#[derive(Clone)]
pub struct SpellingPaths {
    pub(crate) dir: PathBuf,
}

impl SpellingPaths {
    pub fn for_user() -> Result<Self, ActionError> {
        Ok(Self::in_dir(settings_store::user_crowbar_config_dir()?))
    }

    pub fn in_dir(dir: PathBuf) -> Self {
        Self { dir }
    }
}

/// Private input for local checkers. Action replies carry only [`Spelling`].
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    schema_version: u32,
    pub enabled: bool,
    pub words: Vec<String>,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            schema_version: STORE.expected_schema,
            enabled: true,
            words: Vec::new(),
        }
    }
}

/// The public reply to all four actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spelling {
    pub enabled: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpellingGetArgs {}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpellingSetArgs {
    pub enabled: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpellingWordArgs {
    pub word: String,
}

fn corrupt() -> ActionError {
    ActionError::corrupt_state("Cannot read the saved spelling settings. The file was left unchanged.")
}

/// Load one consistent copy. Never include a word or a decoder diagnostic in an error.
pub fn snapshot(paths: &SpellingPaths) -> Result<Snapshot, ActionError> {
    settings_store::load_bounded_json(
        &STORE,
        &paths.dir.join(FILE_NAME),
        |saved: &Snapshot| saved.schema_version,
        |saved| {
            let mut seen = HashSet::new();
            for word in &saved.words {
                if !seen.insert(word_key(word).ok_or_else(corrupt)?) {
                    return Err(corrupt());
                }
            }
            Ok(())
        },
    )
    .map(Option::unwrap_or_default)
    .map_err(|error| {
        if error.kind == ErrorKind::CorruptState {
            corrupt()
        } else {
            error
        }
    })
}

pub fn get(paths: &SpellingPaths) -> Result<Spelling, ActionError> {
    Ok(Spelling {
        enabled: snapshot(paths)?.enabled,
    })
}

pub fn set(paths: &SpellingPaths, args: &SpellingSetArgs) -> Result<Spelling, ActionError> {
    update(paths, |saved| {
        std::mem::replace(&mut saved.enabled, args.enabled) != args.enabled
    })
}

pub fn add(paths: &SpellingPaths, args: &SpellingWordArgs) -> Result<Spelling, ActionError> {
    change_word(paths, &args.word, true)
}

pub fn remove(paths: &SpellingPaths, args: &SpellingWordArgs) -> Result<Spelling, ActionError> {
    change_word(paths, &args.word, false)
}

fn change_word(paths: &SpellingPaths, word: &str, add: bool) -> Result<Spelling, ActionError> {
    let key = word_key(word).ok_or_else(|| ActionError::invalid_input("Provide one word of up to 128 UTF-8 bytes."))?;
    update(paths, |saved| {
        match (add, saved.words.iter().position(|w| word_key(w).as_ref() == Some(&key))) {
            (true, None) => saved.words.push(word.to_owned()),
            (false, Some(index)) => {
                saved.words.remove(index);
            }
            _ => return false,
        }
        true
    })
}

fn update(paths: &SpellingPaths, change: impl FnOnce(&mut Snapshot) -> bool) -> Result<Spelling, ActionError> {
    let _lock = settings_store::open_and_acquire_lock(&STORE, &paths.dir, &paths.dir.join("spelling.lock"))?;
    let mut saved = snapshot(paths)?;
    if change(&mut saved) {
        let bytes =
            serde_json::to_vec(&saved).map_err(|_| ActionError::internal("Cannot encode spelling settings."))?;
        let bytes_when_disabled = bytes.len() as u64 + u64::from(saved.enabled);
        if bytes_when_disabled > STORE.max_bytes {
            return Err(ActionError::invalid_input("The personal dictionary is full."));
        }
        crowbar_fs::write_private_atomic(&paths.dir.join(FILE_NAME), &bytes)
            .map_err(|error| settings_store::write_error(&STORE, &paths.dir, error))?;
    }
    Ok(Spelling { enabled: saved.enabled })
}
