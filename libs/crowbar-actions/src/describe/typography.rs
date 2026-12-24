// SPDX-License-Identifier: MIT

use crowbar_theme::typography::{Family, Interface, Monospace, TextSize};
use serde_json::{Value, json};

fn weight() -> Value {
    json!({"type":"string","enum":["regular","semibold","bold"]})
}

pub(super) fn text_size(description: &str) -> Value {
    json!({"type":"integer","enum":TextSize::STOPS.map(TextSize::px),"description":description})
}

pub(super) fn edits() -> Value {
    json!({
        "type":"object","additionalProperties":false,"minProperties":1,
        "description":"Fonts for every theme. A pairing sets both families and keeps their weights. A family named beside it wins.",
        "properties":{
            "pairing":{"type":"string","enum":["crowbar","modern","industrial","geometric","traditional"]},
            "interface_family":{"type":"string","enum":Interface::ALL}, "interface_weight":weight(),
            "monospace_family":{"type":"string","enum":Monospace::ALL}, "monospace_weight":weight()
        }
    })
}

fn font<F: Family>() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["family","weight"],
        "properties":{"family":{"type":"string","enum":F::ALL.iter().map(|family| family.name()).collect::<Vec<_>>()},"weight":weight()}
    })
}

pub(super) fn choices() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["interface","monospace"],
        "description":"Fonts by display name. An app uses the bundled font if one is not installed.",
        "properties":{"interface":font::<Interface>(),"monospace":font::<Monospace>()}
    })
}
