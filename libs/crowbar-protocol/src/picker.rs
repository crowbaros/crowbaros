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
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Selection {
    pub uris: Vec<String>,
}
