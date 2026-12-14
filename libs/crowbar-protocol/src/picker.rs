// SPDX-License-Identifier: MIT
use serde::{Deserialize, Serialize};

pub const PICK: &str = "--pick";

#[derive(Debug, Deserialize, Serialize)]
pub struct Picker {
    pub title: String,
    pub accept: String,
    pub multiple: bool,
    pub directory: bool,
    pub folder: Option<Vec<u8>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wayland_parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save_name: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Selection {
    pub uris: Vec<String>,
}
