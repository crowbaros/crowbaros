// SPDX-License-Identifier: MIT

use super::{Draft, PathBuf, Pick, artwork::Artwork};
use crowbar_actions::{
    ActionError, ErrorKind,
    appearance::{self, AppearancePaths, drafts},
};
use crowbar_theme::ThemeStore;

pub(super) enum Job {
    Refresh,
    Duplicate(String),
    Open(String),
    Picture(PathBuf, Pick),
    Save(u64),
    Create(String),
    Apply(String),
    ReviewDelete(String),
    Delete(Box<appearance::ThemeRemoval>),
}

pub(super) enum Outcome {
    Message(String),
    Removal(Box<appearance::ThemeRemoval>),
    Opened(Artwork),
    Picture(Artwork, Pick),
    Saved(Draft, u64),
    Created(drafts::SavedTheme),
}

pub(super) struct Failure {
    pub(super) message: String,
    pub(super) brief: Option<&'static str>,
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self { message, brief: None }
    }
}

impl From<ActionError> for Failure {
    fn from(error: ActionError) -> Self {
        let brief = match error.kind {
            ErrorKind::PermissionDenied => Some("Access denied."),
            ErrorKind::CorruptState | ErrorKind::IoError => Some("Read error."),
            ErrorKind::Unavailable => Some("Not found."),
            ErrorKind::Conflict | ErrorKind::InvalidInput | ErrorKind::Internal => None,
        };
        Self {
            message: error.message,
            brief,
        }
    }
}

impl Job {
    pub(super) fn perform(self, store: &ThemeStore, current: Option<Draft>) -> Result<Outcome, Failure> {
        let paths = AppearancePaths::from(store);
        let missing = || "Choose or create a draft first.".to_owned();
        Ok(match self {
            Self::Refresh => {
                if let Some(draft) = current {
                    draft.check_saved(&paths)?;
                }
                Outcome::Message(String::new())
            }
            Self::Duplicate(id) => Outcome::Opened(Artwork::prepare(Draft::duplicate(&paths, &id)?)?),
            Self::Open(id) => Outcome::Opened(Artwork::prepare(drafts::open_draft(&paths, &id)?)?),
            Self::Picture(path, kind) => {
                let mut draft = current.unwrap_or_else(Draft::blank);
                draft.picture(&path, kind)?;
                Outcome::Picture(Artwork::prepare(draft)?, kind)
            }
            Self::Save(revision) => {
                let draft = drafts::save_draft(&paths, &current.ok_or_else(missing)?)?;
                Outcome::Saved(draft, revision)
            }
            Self::Create(name) => {
                Outcome::Created(drafts::save_as_theme(&paths, &current.ok_or_else(missing)?, &name)?)
            }
            Self::Apply(id) => Outcome::Message(crowbaros_theme_studio::saved_message(
                crowbaros_theme_studio::apply_theme(store, &id, None),
                |active| format!("Applied {}", active.theme_name),
            )?),
            Self::ReviewDelete(id) => {
                let review = appearance::review_theme_removal(&paths, &id).map_err(|e| e.to_string())?;
                Outcome::Removal(Box::new(review))
            }
            Self::Delete(review) => match appearance::delete_reviewed_theme(&paths, *review) {
                Err(appearance::AppearanceError::Conflict { .. }) => {
                    return Err("Nothing deleted. Review the theme again.".to_owned().into());
                }
                result => Outcome::Message(crowbaros_theme_studio::saved_message(result, |()| {
                    "Theme deleted.".into()
                })?),
            },
        })
    }
}
