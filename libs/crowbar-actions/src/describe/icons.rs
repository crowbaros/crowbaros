// SPDX-License-Identifier: MIT

use crowbar_theme::icons::{FolderColor, Treatment};
use serde_json::{Value, json};

fn properties() -> Value {
    json!({
        "treatment":{"type":"string","enum":Treatment::ALL},
        "folder":{"type":"string","enum":FolderColor::ALL},
        "apps":{"type":"string","minLength":1,"maxLength":63,"description":"The icons of apps that are not CrowbarOS's own: own, or the ID of an installed pack from icon-packs list. An app the pack lacks keeps its own."}
    })
}

pub(super) fn edits() -> Value {
    json!({
        "type":"object","additionalProperties":false,"minProperties":1,
        "description":"Icon treatment, folder color and app icons for every theme.",
        "properties":properties()
    })
}

pub(super) fn choices() -> Value {
    json!({"type":"object","additionalProperties":false,"required":["treatment","folder","apps"],"properties":properties()})
}
