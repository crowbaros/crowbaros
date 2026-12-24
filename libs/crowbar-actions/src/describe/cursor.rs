// SPDX-License-Identifier: MIT

use crowbar_theme::cursor::{Family, Size};
use serde_json::{Value, json};

fn properties() -> Value {
    json!({
        "family":{"type":"string","enum":Family::ALL},
        "size":{"type":"integer","enum":Size::ALL,"description":"Logical pixels."}
    })
}

pub(super) fn edits() -> Value {
    json!({
        "type":"object","additionalProperties":false,"minProperties":1,
        "description":"Cursor shapes and size for every theme.",
        "properties":properties()
    })
}

pub(super) fn choices() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["family","size"],
        "description":"Selection for system shapes. Apps may supply their own cursor. A session without cursor support keeps its system theme.",
        "properties":properties()
    })
}
