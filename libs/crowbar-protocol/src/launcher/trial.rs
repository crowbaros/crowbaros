// SPDX-License-Identifier: MIT

use super::{deserialize_non_null_string, is_false};
use serde::{Deserialize, Serialize};

/// The shell reports Fulcrum's lock state on its open appearance watch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrialLock {
    pub locked: bool,
}

/// The saved desktop and catalog tile the person reviewed in the switcher.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrialReview {
    pub base_revision: u64,
    pub design: [u8; 32],
    #[serde(deserialize_with = "Option::deserialize")]
    pub digest: Option<[u8; 32]>,
    pub wallpaper_only: bool,
}

/// A temporary appearance change. Ownership always comes from the connection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum TrialCommand {
    /// Stage a choice. A connected preview ends when this client disconnects.
    Preview {
        id: String,
        #[serde(
            default,
            deserialize_with = "deserialize_non_null_string",
            skip_serializing_if = "Option::is_none"
        )]
        background: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        connected: bool,
    },
    /// Preview a reviewed shell tile for the lifetime of the connection.
    Browse {
        id: String,
        #[serde(deserialize_with = "Option::deserialize")]
        background: Option<String>,
        review: TrialReview,
    },
    /// Keep a reviewed selection, or resolve an explicitly different choice.
    Apply {
        id: String,
        #[serde(
            default,
            deserialize_with = "deserialize_non_null_string",
            skip_serializing_if = "Option::is_none"
        )]
        background: Option<String>,
        #[serde(
            default,
            deserialize_with = "deserialize_non_null_string",
            skip_serializing_if = "Option::is_none"
        )]
        trial_id: Option<String>,
    },
    Cancel {
        trial_id: String,
    },
    /// Connect the editor to the shell's draft before its invitation expires.
    Accept {
        invitation: String,
        base_revision: u64,
    },
    /// Read this caller's current trial.
    Current {},
}

/// An owner's receipt for one staged choice. A replacement has a new ID.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrialInfo {
    pub trial_id: String,
    pub sequence: u64,
    pub base_revision: u64,
    pub theme_id: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub background: Option<String>,
    pub keeps_photo: bool,
    pub expires_in_seconds: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrialStatus {
    #[serde(deserialize_with = "Option::deserialize")]
    pub trial: Option<TrialInfo>,
}

/// A preview received by the editor, bound to the design and reviewed image.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrialDraft {
    pub trial: TrialInfo,
    pub design: [u8; 32],
    #[serde(deserialize_with = "Option::deserialize")]
    pub digest: Option<[u8; 32]>,
}

/// The revision visible after a canceled trial, including any intervening saves.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrialCanceled {
    pub revision: u64,
}

/// The choice published by Apply and its app settings report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrialApplied<Appearance, Report> {
    pub appearance: Appearance,
    pub applications: Report,
}

/// A private palette notification to native apps. Null removes the overlay.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(bound(deserialize = "Active: Deserialize<'de>"))]
pub struct TrialPalette<Active> {
    pub sequence: u64,
    #[serde(deserialize_with = "Option::deserialize")]
    pub active: Option<Active>,
}
