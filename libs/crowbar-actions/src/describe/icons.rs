// SPDX-License-Identifier: MIT

use crowbar_theme::icons::{FolderColor, Treatment};
use serde_json::{Value, json};

fn properties() -> Value {
    json!({
        "treatment":{"type":"string","enum":Treatment::ALL},
        "folder":{"type":"string","enum":FolderColor::ALL}
    })
}

pub(super) fn edits() -> Value {
    json!({
        "type":"object","additionalProperties":false,"minProperties":1,
        "description":"Icon treatment and folder color for every theme.",
        "properties":properties()
    })
}

pub(super) fn choices() -> Value {
    json!({"type":"object","additionalProperties":false,"required":["treatment","folder"],"properties":properties()})
}
