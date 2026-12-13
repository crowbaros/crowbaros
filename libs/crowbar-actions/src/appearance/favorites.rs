// SPDX-License-Identifier: MIT

use super::{AppearancePaths, HISTORY_PAGE_SIZE, catalog_fingerprint, revision};
use crate::ActionError;
use crowbar_theme::{Theme, store::ThemeFavorite, validate_slug};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeFavoriteArgs {
    pub id: String,
    #[serde(default)]
    pub remove: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FavoriteResult {
    pub id: String,
    pub personal_theme: bool,
    pub favorite: bool,
}

/// Favorite the reviewed catalog choice without applying it or changing history.
pub fn favorite_theme(
    paths: &AppearancePaths,
    args: &ThemeFavoriteArgs,
    expected: Option<[u8; 32]>,
) -> Result<FavoriteResult, ActionError> {
    validate_slug(&args.id).map_err(|_| ActionError::invalid_input("Invalid theme ID."))?;
    let store = paths.theme_store();
    let design = store
        .get_theme(&args.id)
        .ok_or_else(|| ActionError::invalid_input("Theme unavailable."))?;
    if let Some(reviewed) = expected
        && catalog_fingerprint(&design)? != reviewed
    {
        return Err(ActionError::conflict("This theme changed. Choose it again."));
    }
    store
        .set_theme_favorite(&design, !args.remove)
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::InvalidInput => ActionError::conflict(error.to_string()),
            _ => revision::store_error(error),
        })?;
    Ok(FavoriteResult {
        id: design.id,
        personal_theme: !design.builtin,
        favorite: !args.remove,
    })
}

/// Session-independent browsing hints for one read of the catalog.
pub struct ThemeHints {
    stars: Option<Vec<ThemeFavorite>>,
    recent: Vec<(String, bool)>,
}

impl ThemeHints {
    pub fn read(paths: &AppearancePaths) -> Self {
        let store = paths.theme_store();
        let mut recent = Vec::new();
        if let Ok((entries, _)) = store.appearance_history_page(None, HISTORY_PAGE_SIZE) {
            for entry in entries {
                let key = (entry.after.theme_id, entry.after.personal_theme);
                if !recent.contains(&key) {
                    recent.push(key);
                }
            }
        }
        Self {
            stars: store.theme_favorites().ok(),
            recent,
        }
    }

    pub fn favorite(&self, theme: &Theme) -> Option<bool> {
        Some(self.stars.as_ref()?.iter().any(|item| item.matches(theme)))
    }

    /// Position among distinct designs in the last page of saved changes, starting at one.
    pub fn recent_rank(&self, theme: &Theme) -> Option<usize> {
        self.recent
            .iter()
            .position(|(id, personal)| id == &theme.id && *personal != theme.builtin)
            .map(|index| index + 1)
    }
}
