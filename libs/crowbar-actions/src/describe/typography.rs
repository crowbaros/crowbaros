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
        "description":"Fonts for every theme, each the name of an installed family from fonts list. The interface font reaches CrowbarOS apps, GTK apps and what programs call sans-serif. The monospace font reaches Editor, code, Foot, Ghostty and what programs call monospace.",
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
