// SPDX-License-Identifier: MIT

use serde_json::{Value, json};

fn interface() -> Value {
    json!({"type":"string","enum":["manrope","inter","ibm-plex-sans","space-grotesk","source-sans-3"]})
}

fn monospace() -> Value {
    json!({"type":"string","enum":["ibm-plex-mono","jetbrains-mono","space-mono","source-code-pro"]})
}

fn size() -> Value {
    json!({"type":"string","enum":["small","medium","large"]})
}

fn weight() -> Value {
    json!({"type":"string","enum":["regular","semibold","bold"]})
}

pub(super) fn edits() -> Value {
    json!({
        "type":"object","additionalProperties":false,"minProperties":1,
        "description":"Reset local roles first, then choose a pairing and override either font. Pairings preserve size and weight. Lock a role across themes or unlock it to use this theme's font.",
        "properties":{
            "reset":{"type":"string","enum":["interface","monospace","both"]},
            "pairing":{"type":"string","enum":["crowbar","modern","industrial","geometric","traditional"]},
            "interface_family":interface(), "interface_size":size(), "interface_weight":weight(),
            "monospace_family":monospace(), "monospace_size":size(), "monospace_weight":weight(),
            "lock_interface":{"type":"boolean"}, "lock_monospace":{"type":"boolean"}
        }
    })
}

fn optional(family: &Value) -> Value {
    json!({
        "type":["object","null"],"additionalProperties":false,"required":["family","size","weight"],
        "properties":{"family":family,"size":size(),"weight":weight()}
    })
}

fn choice(family: &Value) -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["family","size","weight","source","adjustment"],
        "properties":{
            "family":family,"size":size(),"weight":weight(),
            "source":{"type":"string","enum":["default","adjustment","locked"]},
            "adjustment":optional(family)
        }
    })
}

pub(super) fn choices() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["interface","monospace"],
        "description":"Requested fonts and any adjustment under a lock. Each native app checks local availability and uses the bundled fallback if needed.",
        "properties":{"interface":choice(&interface()),"monospace":choice(&monospace())}
    })
}

pub(super) fn pair() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["interface","monospace"],
        "properties":{"interface":optional(&interface()),"monospace":optional(&monospace())}
    })
}

pub(super) fn stored() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["adjustment","locked"],
        "properties":{"adjustment":pair(),"locked":pair()}
    })
}
