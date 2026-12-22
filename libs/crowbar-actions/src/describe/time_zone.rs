// SPDX-License-Identifier: MIT

use super::{ActionDescriptor, ActionId, empty_input_schema};
use crate::time_zone::MAX_SEARCH_CHARS;
use crowbar_ipc::time_zone::MAX_ZONE_BYTES;
use serde_json::{Value, json};

pub(super) enum Action {
    Get,
    List,
    Set,
    ClockStatus,
}

fn offset(kind: Value) -> Value {
    json!({"type":kind,"description":"Minutes its clocks are ahead of UTC now, or behind when negative."})
}

pub(super) fn describe(id: ActionId, action: Action) -> ActionDescriptor {
    let (summary, description, mutates, input_schema, output_schema) = match action {
        Action::Get => (
            "Read the machine's time zone.",
            "Read the time zone every clock on this machine shows, and how far it is from UTC now. The zone is null when /etc/localtime names none.",
            false,
            empty_input_schema(),
            json!({
                "type":"object","additionalProperties":false,"required":["zone","utc_offset_minutes"],
                "properties":{
                    "zone":{"type":["string","null"],"description":"The zone's name, as Europe/Paris."},
                    "utc_offset_minutes":offset(json!(["integer","null"]))
                }
            }),
        ),
        Action::List => (
            "List time zones, or search them by city or country.",
            "List the time zones this machine can be set to, by city. A search keeps those that hold every word of it in their city, country, region or name.",
            false,
            json!({
                "type":"object","additionalProperties":false,
                "properties":{
                    "search":{"type":"string","maxLength":MAX_SEARCH_CHARS,"description":"Words to look for, as sweden or new york. Every zone is listed when left out."}
                }
            }),
            json!({
                "type":"object","additionalProperties":false,"required":["zones"],
                "properties":{"zones":{"type":"array","items":{
                    "type":"object","additionalProperties":false,
                    "required":["zone","city","country","region","utc_offset_minutes"],
                    "properties":{
                        "zone":{"type":"string","description":"The name time-zone set takes."},
                        "city":{"type":"string"},
                        "country":{"type":"string","description":"Empty for UTC."},
                        "region":{"type":"string","description":"What part of the country it covers, when the country has several."},
                        "utc_offset_minutes":offset(json!("integer"))
                    }
                }}}
            }),
        ),
        Action::Set => (
            "Change the machine's time zone.",
            "Change the time zone every clock on this machine shows, through Base's root helper. The clock itself does not change. A thread's change goes behind Fulcrum's ask, and the person's own on the desktop needs none. A zone the machine does not have is invalid input, refused before any ask.",
            true,
            json!({
                "type":"object","additionalProperties":false,"required":["zone"],
                "properties":{
                    "zone":{"type":"string","minLength":1,"maxLength":MAX_ZONE_BYTES,"description":"A zone's name from time-zone list, as Europe/Paris."}
                }
            }),
            json!({
                "type":"object","additionalProperties":false,"required":["zone"],
                "properties":{"zone":{"type":"string","description":"The machine's time zone now."}}
            }),
        ),
        Action::ClockStatus => (
            "Read whether the clock is synced.",
            "Read whether this machine's clock follows a time server that still answers, and when one last set or confirmed it.",
            false,
            empty_input_schema(),
            json!({
                "type":"object","additionalProperties":false,"required":["synced","last_sync"],
                "properties":{
                    "synced":{"type":"boolean"},
                    "last_sync":{"type":["integer","null"],"description":"Unix seconds, or null when it has not synced since it started."}
                }
            }),
        ),
    };
    ActionDescriptor {
        thing: id.thing().to_string(),
        act: id.act().to_string(),
        summary: summary.to_string(),
        description: description.to_string(),
        mutates,
        needs_root: mutates,
        input_schema,
        output_schema,
    }
}
