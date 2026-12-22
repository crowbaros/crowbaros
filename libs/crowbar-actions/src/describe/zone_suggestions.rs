// SPDX-License-Identifier: MIT

use super::{ActionDescriptor, ActionId, empty_input_schema};
use serde_json::{Value, json};

fn setting() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["enabled"],
        "properties":{"enabled":{"type":"boolean"}}
    })
}

fn describe(id: ActionId, summary: &str, description: &str, input_schema: Value) -> ActionDescriptor {
    ActionDescriptor {
        thing: id.thing().to_owned(),
        act: id.act().to_owned(),
        summary: summary.to_owned(),
        description: description.to_owned(),
        mutates: id == ActionId::ZoneSuggestionsSet,
        needs_root: false,
        input_schema,
        output_schema: setting(),
    }
}

pub(super) fn get(id: ActionId) -> ActionDescriptor {
    describe(
        id,
        "Read whether time zones are suggested.",
        "Read whether a network in another time zone is looked up and offered to the person in a notification. It is on by default.",
        empty_input_schema(),
    )
}

pub(super) fn set(id: ActionId) -> ActionDescriptor {
    describe(
        id,
        "Turn time zone suggestions on or off.",
        "Turn time zone suggestions on or off. While on, each new network is looked up once at ipapi.co, which sees the machine's public address. Off means no lookup is made, and one under way is stopped.",
        setting(),
    )
}
