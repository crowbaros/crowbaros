// SPDX-License-Identifier: MIT

use serde::{Deserialize, Serialize};

/// A bounded view of the saved catalog, independent of any live trial.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeGuide {
    pub revision: u64,
    pub choices: Vec<ThemeHint>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeHint {
    pub id: String,
    pub design: [u8; 32],
    pub personal_theme: bool,
    pub favorite: Option<bool>,
    pub recent_rank: Option<usize>,
    pub background: Option<String>,
}

/// A single thumbnail with tightly packed, base64-encoded RGBA bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemePicture {
    pub design: [u8; 32],
    pub background: String,
    pub width: u32,
    pub height: u32,
    pub rgba: String,
    pub digest: [u8; 32],
}
