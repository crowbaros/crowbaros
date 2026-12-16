// SPDX-License-Identifier: MIT

use crowbar_theme::cursor::{Family, Size};
use serde_json::{Value, json};

fn family() -> Value {
    json!({"type":"string","enum":Family::ALL})
}

fn size() -> Value {
    json!({"type":"integer","enum":Size::ALL,"description":"Logical pixels before output scaling."})
}

pub(super) fn edits() -> Value {
    json!({
        "type":"object","additionalProperties":false,"minProperties":1,
        "description":"Reset local fields, then choose the family or size. Each lock keeps one field across themes. Local edits leave locks alone unless supplied.",
        "properties":{
            "family":family(),"size":size(),
            "lock_family":{"type":"boolean"},"lock_size":{"type":"boolean"},
            "reset":{"type":"string","enum":["family","size","both"]}
        }
    })
}

pub(super) fn pair() -> Value {
    let optional = |values: Value| json!({"anyOf":[values,{"type":"null"}]});
    json!({
        "type":"object","additionalProperties":false,"required":["family","size"],
        "properties":{"family":optional(family()),"size":optional(size())}
    })
}

pub(super) fn stored() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["adjustment","locked"],
        "properties":{"adjustment":pair(),"locked":pair()}
    })
}

pub(super) fn choices() -> Value {
    use super::icons::resolved;
    json!({
        "type":"object","additionalProperties":false,"required":["family","size","adjustment"],
        "description":"Resolved selection for system shapes. Apps may supply their own cursor. A session without cursor support keeps its system theme.",
        "properties":{"family":resolved(family(),false),"size":resolved(size(),false),"adjustment":pair()}
    })
}
