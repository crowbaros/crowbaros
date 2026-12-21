// SPDX-License-Identifier: MIT
use super::{ActionDescriptor, ActionId, empty_input_schema};
use serde_json::{Value, json};

pub(super) enum Action {
    List,
    Configure,
    Keep,
    Revert,
}

fn name() -> Value {
    json!({"type":"string","minLength":1,"description":"A display's name from displays list, such as DP-1."})
}

fn integer(description: &str) -> Value {
    json!({"type":"integer","minimum":i32::MIN,"maximum":i32::MAX,"description":description})
}

fn pixels(description: &str) -> Value {
    json!({"type":"integer","minimum":1,"maximum":i32::MAX,"description":description})
}

fn refresh() -> Value {
    json!({"type":"integer","minimum":0,"maximum":i32::MAX,"description":"Refresh rate in millihertz. 59951 is 59.951 Hz."})
}

fn deadline() -> Value {
    json!({"type":"integer","minimum":1,"maximum":i64::MAX,"description":"The trial's deadline_ns from displays configure."})
}

fn percent() -> Value {
    json!({"type":"integer","minimum":100,"maximum":300,"description":"Scale as a percentage, in steps of 5."})
}

fn list_output() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["displays"],
        "properties":{"displays":{"type":"array","items":{
            "type":"object","additionalProperties":false,
            "required":["name","identity","width","height","refresh","x","y","scale_percent","logical_width","logical_height","modes"],
            "properties":{
                "name":{"type":"string","description":"The connector, which names the display in the other displays actions."},
                "identity":{"type":"string","description":"The monitor. Fulcrum keeps its placement by this on any port."},
                "width":integer("Width of the current mode in pixels."),
                "height":integer("Height of the current mode in pixels."),
                "refresh":refresh(),
                "x":integer("Left edge on the desktop, in logical pixels."),
                "y":integer("Top edge on the desktop, in logical pixels."),
                "scale_percent":percent(),
                "logical_width":pixels("Width it covers on the desktop at its scale."),
                "logical_height":pixels("Height it covers on the desktop at its scale."),
                "modes":{"type":"array","items":{
                    "type":"object","additionalProperties":false,"required":["width","height","refresh"],
                    "properties":{"width":integer("Pixels."),"height":integer("Pixels."),"refresh":refresh()}
                }}
            }
        }}}
    })
}

fn configure_input() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["name"],"minProperties":2,
        "properties":{
            "name":name(),
            "width":pixels("Width of a mode the display has, in pixels."),
            "height":pixels("Height of a mode the display has, in pixels."),
            "refresh":json!({"type":"integer","minimum":0,"maximum":i32::MAX,
                "description":"Refresh rate of a mode the display has, in millihertz. A new size without one takes its highest rate."}),
            "x":integer("Left edge on the desktop, in logical pixels."),
            "y":integer("Top edge on the desktop, in logical pixels."),
            "scale_percent":percent()
        }
    })
}

fn configure_output() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["name","changed"],
        "properties":{
            "name":name(),
            "changed":{"type":"boolean","description":"False when the display already had these settings."},
            "trial":{
                "type":"object","additionalProperties":false,"required":["deadline_ns","expires_in_seconds"],
                "description":"Present when a new mode is on trial and not saved.",
                "properties":{
                    "deadline_ns":deadline(),
                    "expires_in_seconds":{"type":"integer","minimum":0,"maximum":15}
                }
            }
        }
    })
}

fn trial_input() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["name","deadline_ns"],
        "properties":{"name":name(),"deadline_ns":deadline()}
    })
}

fn decided_output() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["name","kept"],
        "properties":{"name":name(),"kept":{"type":"boolean"}}
    })
}

pub(super) fn describe(id: ActionId, action: Action) -> ActionDescriptor {
    let (summary, description, mutates, input_schema, output_schema) = match action {
        Action::List => (
            "List the connected displays.",
            "Read each connected display's name, monitor, mode, place, scale and the modes it has, as Fulcrum reports them.",
            false,
            empty_input_schema(),
            list_output(),
        ),
        Action::Configure => (
            "Set a display's mode, place or scale.",
            "Change one connected display. A field left out stays as it is. A place or scale is saved at once. A place may not overlap another display. A new width, height or refresh starts a 15-second trial and is sent on its own: the answer's trial holds a deadline_ns, and Fulcrum restores the old mode unless displays keep names it in time. Fulcrum keeps the placement for that monitor.",
            true,
            configure_input(),
            configure_output(),
        ),
        Action::Keep => (
            "Save the mode a display is trying.",
            "Keep the mode displays configure started, before its 15 seconds end. Keep it only once the person can see the display in the new mode. If they cannot, do nothing and Fulcrum restores the old mode.",
            true,
            trial_input(),
            decided_output(),
        ),
        Action::Revert => (
            "Put back the mode a display had before its trial.",
            "End the trial displays configure started and restore the old mode now. A trial that has already ended is left alone.",
            true,
            trial_input(),
            decided_output(),
        ),
    };
    ActionDescriptor {
        thing: id.thing().into(),
        act: id.act().into(),
        summary: summary.into(),
        description: description.into(),
        mutates,
        needs_root: false,
        input_schema,
        output_schema,
    }
}
