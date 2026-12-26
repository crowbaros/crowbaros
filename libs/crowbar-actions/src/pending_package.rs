// SPDX-License-Identifier: MIT

use serde::{Deserialize, Serialize};

/// One package an update changes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingPackage {
    pub name: String,
    /// `update`, `install`, `remove`, `reinstall`, or `downgrade`.
    pub action: String,
    /// The version that is installed now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// The version it has afterwards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// The bytes to fetch.
    pub download: u64,
    /// The bytes it takes once installed.
    pub size: u64,
}
