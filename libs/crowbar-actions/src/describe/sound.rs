// SPDX-License-Identifier: MIT
use super::{ActionDescriptor, ActionId, empty_input_schema};
use crate::sound::MAX_VOLUME_PERCENT;
use serde_json::{Value, json};

fn id() -> Value {
    json!({"type":"integer", "minimum":0, "maximum":u32::MAX})
}

fn percent() -> Value {
    json!({"type":"integer", "minimum":0, "maximum":MAX_VOLUME_PERCENT})
}

fn devices() -> Value {
    json!({
        "type":"array", "items":{
            "type":"object", "additionalProperties":false,
            "required":["id","name","volume_percent","muted","is_default"],
            "properties":{
                "id":id(),
                "name":{"type":"string", "description":"Device name reported by PipeWire."},
                "volume_percent":percent(),
                "muted":{"type":"boolean"},
                "is_default":{"type":"boolean", "description":"Whether PipeWire marks this device as the default for its group."}
            }
        }
    })
}

fn set_input() -> Value {
    json!({
        "type":"object", "additionalProperties":false, "required":["target","change"],
        "properties":{
            "target":{
                "type":"object", "additionalProperties":false, "required":["kind","id","name"],
                "description":"Use the group, numeric ID and exact name from sound get. A different device can reuse an ID.",
                "properties":{
                    "kind":{"type":"string","enum":["output","input"]},
                    "id":id(),
                    "name":{"type":"string","minLength":1}
                }
            },
            "change":{"oneOf":[
                {"type":"object", "additionalProperties":false, "required":["type"],
                    "properties":{"type":{"type":"string","enum":["default"]}}},
                {"type":"object", "additionalProperties":false, "required":["type","percent"],
                    "properties":{"type":{"type":"string","enum":["volume"]},"percent":percent()}},
                {"type":"object", "additionalProperties":false, "required":["type","muted"],
                    "properties":{"type":{"type":"string","enum":["mute"]},"muted":{"type":"boolean"}}}
            ]}
        }
    })
}

pub(super) fn describe(action: ActionId) -> ActionDescriptor {
    let mutates = action == ActionId::SoundSet;
    let (summary, description, input_schema) = if mutates {
        (
            "Set the default output or input, volume or mute state for one sound device.",
            "Choose a device by kind, ID and exact name from sound get. Make it the default of its kind, set its volume in whole percentage points or mute or unmute it. Changes take effect immediately. Returns both device lists.",
            set_input(),
        )
    } else {
        (
            "List sound outputs and inputs with their defaults, volume and mute state.",
            "Read the current PipeWire outputs and inputs. Each group can be empty or have no default. Volumes are whole percentages.",
            empty_input_schema(),
        )
    };
    ActionDescriptor {
        thing: action.thing().into(),
        act: action.act().into(),
        summary: summary.into(),
        description: description.into(),
        mutates,
        needs_root: false,
        input_schema,
        output_schema: json!({
            "type":"object","additionalProperties":false,"required":["outputs","inputs"],
            "properties":{"outputs":devices(),"inputs":devices()}
        }),
    }
}
