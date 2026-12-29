// SPDX-License-Identifier: MIT

use crowbar_theme::typography::{FontName, TextSize};
use serde_json::{Value, json};

fn name() -> Value {
    json!({"type":"string","minLength":1,"maxLength":FontName::MAX_BYTES})
}

pub(super) fn text_size(description: &str) -> Value {
    json!({"type":"integer","enum":TextSize::STOPS.map(TextSize::px),"description":description})
}

pub(super) fn edits() -> Value {
    json!({
        "type":"object","additionalProperties":false,"minProperties":1,
        "description":"Installed families from fonts list for all themes. Interface covers CrowbarOS, GTK and sans-serif. Monospace covers Editor, code, Foot, Ghostty and monospace.",
        "properties":{"interface":name(),"monospace":name()}
    })
}

pub(super) fn choices() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["interface","monospace"],
        "description":"Fonts by name. The bundled font is drawn where one is not installed.",
        "properties":{"interface":name(),"monospace":name()}
    })
}
