// SPDX-License-Identifier: MIT

use super::{Draft, PathBuf, Pick, artwork::Artwork};
use crowbar_actions::appearance::{
    self, AppearancePaths,
    drafts::{self, ThemeSaveArgs},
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

impl Job {
    pub(super) fn perform(self, store: &ThemeStore, current: Option<Draft>) -> Result<Outcome, String> {
        let paths = AppearancePaths::from(store);
        let missing = "Choose or create a draft first.";
        match self {
            Self::Refresh => Ok(Outcome::Message(String::new())),
            Self::Duplicate(id) => Draft::duplicate(&paths, &id)
                .map_err(|e| e.message)
                .and_then(Artwork::prepare)
                .map(Outcome::Opened),
            Self::Open(id) => drafts::open_draft(&paths, &id)
                .map_err(|e| e.message)
                .and_then(Artwork::prepare)
                .map(Outcome::Opened),
            Self::Picture(path, kind) => {
                let mut draft = current.unwrap_or_else(Draft::blank);
                draft.picture(&path, kind).map_err(|e| e.message)?;
                Ok(Outcome::Picture(Artwork::prepare(draft)?, kind))
            }
            Self::Save(revision) => drafts::save_draft(&paths, &current.ok_or(missing)?)
                .map(|draft| Outcome::Saved(draft, revision))
                .map_err(|e| e.message),
            Self::Create(name) => {
                let draft = current.ok_or(missing)?;
                let args = ThemeSaveArgs {
                    id: draft.id().ok_or(missing)?.to_owned(),
                    expected_revision: draft.revision(),
                    name: Some(name),
                };
                drafts::save(&paths, &args).map(Outcome::Created).map_err(|e| e.message)
            }
            Self::Apply(id) => {
                crowbaros_theme_studio::saved_message(crowbaros_theme_studio::apply_theme(store, &id, None), |active| {
                    format!("Applied {}", active.theme_name)
                })
                .map(Outcome::Message)
            }
            Self::ReviewDelete(id) => appearance::review_theme_removal(&paths, &id)
                .map(|review| Outcome::Removal(Box::new(review)))
                .map_err(|error| error.to_string()),
            Self::Delete(review) => match appearance::delete_reviewed_theme(&paths, *review) {
                Err(appearance::AppearanceError::Conflict { .. }) => {
                    Err("Nothing deleted. Review the theme again.".into())
                }
                result => {
                    crowbaros_theme_studio::saved_message(result, |()| "Theme deleted.".into()).map(Outcome::Message)
                }
            },
        }
    }
}
