// SPDX-License-Identifier: MIT

use super::{ActionDescriptor, ActionId, empty_input_schema};
use serde_json::{Value, json};

fn preference() -> Value {
    json!({
        "type":"object", "additionalProperties":false, "required":["enabled"],
        "properties":{"enabled":{"type":"boolean"}}
    })
}

fn word() -> Value {
    json!({
        "type":"object", "additionalProperties":false, "required":["word"],
        "properties":{"word":{
            "type":"string", "minLength":1, "maxLength":128,
            "description":"One word of up to 128 UTF-8 bytes. Internal apostrophes are allowed."
        }}
    })
}

fn describe(id: ActionId, summary: &str, detail: &str, input_schema: Value) -> ActionDescriptor {
    ActionDescriptor {
        thing: id.thing().to_owned(),
        act: id.act().to_owned(),
        summary: format!("{summary} Only at the person's explicit request."),
        description: format!("{summary} {detail} Use only at the person's request."),
        mutates: id != ActionId::SpellingGet,
        needs_root: false,
        input_schema,
        output_schema: preference(),
    }
}

pub(super) fn get(id: ActionId) -> ActionDescriptor {
    describe(
        id,
        "Read the spelling preference.",
        "Checking is on by default. The reply contains only the preference.",
        empty_input_schema(),
    )
}

pub(super) fn set(id: ActionId) -> ActionDescriptor {
    describe(
        id,
        "Turn spelling checks on or off.",
        "Turning checks off keeps learned words.",
        preference(),
    )
}

pub(super) fn add(id: ActionId) -> ActionDescriptor {
    describe(
        id,
        "Add one word to the personal dictionary.",
        "Preserve the first spelling across case variants. Never infer additions from text.",
        word(),
    )
}

pub(super) fn remove(id: ActionId) -> ActionDescriptor {
    describe(
        id,
        "Remove one learned word.",
        "A missing entry is harmless. Shipped words always remain available.",
        word(),
    )
}
