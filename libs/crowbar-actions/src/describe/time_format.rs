// SPDX-License-Identifier: MIT

use super::{ActionDescriptor, ActionId, empty_input_schema};
use crowbar_protocol::launcher::TimeFormat;
use serde_json::{Value, json};

fn choice() -> Value {
    json!({
        "type":"object", "additionalProperties":false, "required":["format"],
        "properties":{"format":{
            "type":"string", "enum":TimeFormat::ALL.map(TimeFormat::name),
            "description":"12-hour reads as 3:05 PM and 24-hour as 15:05."
        }}
    })
}

fn describe(id: ActionId, summary: &str, detail: &str, input_schema: Value) -> ActionDescriptor {
    ActionDescriptor {
        thing: id.thing().to_owned(),
        act: id.act().to_owned(),
        summary: summary.to_owned(),
        description: format!("{summary} {detail}"),
        mutates: id == ActionId::TimeFormatSet,
        needs_root: false,
        input_schema,
        output_schema: choice(),
    }
}

pub(super) fn get(id: ActionId) -> ActionDescriptor {
    describe(
        id,
        "Read whether times show in 12-hour or 24-hour.",
        "12-hour is the default. Write times to the person in this format.",
        empty_input_schema(),
    )
}

pub(super) fn set(id: ActionId) -> ActionDescriptor {
    describe(
        id,
        "Show times in 12-hour or 24-hour.",
        "The bar, the lock screen and open apps change at once.",
        choice(),
    )
}
