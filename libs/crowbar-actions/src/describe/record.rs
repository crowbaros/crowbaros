// SPDX-License-Identifier: MIT

use super::{ActionDescriptor, ActionId, empty_input_schema};
use serde_json::{Value, json};

pub(super) enum Action {
    Start,
    Stop,
    Status,
}

fn display() -> Value {
    json!({"type":"string","minLength":1,"description":"A display's connector name from displays list."})
}

fn side(minimum: i32) -> Value {
    json!({"type":"integer","minimum":minimum,"maximum":i32::MAX,"description":"Logical pixels, from the display's top left corner."})
}

fn start_input() -> Value {
    json!({
        "type":"object","additionalProperties":false,
        "properties":{
            "display":display(),
            "window":{"type":"string","minLength":1,"description":"A window's ID from windows list."},
            "region":{
                "type":"object","additionalProperties":false,"required":["display","x","y","width","height"],
                "description":"Part of one display.",
                "properties":{"display":display(),"x":side(0),"y":side(0),"width":side(1),"height":side(1)}
            },
            "pointer":{"type":"boolean","description":"Whether the pointer is recorded. It is when left out."}
        }
    })
}

fn target() -> Value {
    json!({
        "type":"object","required":["kind"],
        "properties":{
            "kind":{"type":"string","enum":["display","region","window"]},
            "output":{"type":"string"},"id":{"type":"string"},
            "x":{"type":"integer"},"y":{"type":"integer"},"width":{"type":"integer"},"height":{"type":"integer"}
        }
    })
}

pub(super) fn describe(id: ActionId, action: Action) -> ActionDescriptor {
    let (summary, description, mutates, input_schema, output_schema) = match action {
        Action::Start => (
            "Start recording the screen to a video. Only the person can: a thread is refused.",
            "Record a display, a window or part of a display, without sound, until record stop. Give one of display, window and region. With none it records the display when there is exactly one. It also stops when the desktop locks, the window closes, the display goes away or the disk is almost full, and saves what it has. One recording runs at a time.",
            true,
            start_input(),
            json!({"type":"object","additionalProperties":false,"required":["target"],"properties":{"target":target()}}),
        ),
        Action::Stop => (
            "Stop the screen recording and save it. Only the person can: a thread is refused.",
            "End the recording and answer with its file in Videos/Recordings once it is saved, which takes longer for a long recording.",
            true,
            empty_input_schema(),
            json!({
                "type":"object","additionalProperties":false,"required":["path","ending"],
                "properties":{
                    "path":{"type":"string"},
                    "ending":{"type":"string","enum":["stopped","locked","window_closed","display_removed","low_disk","failed","interrupted"],"description":"Why it ended."}
                }
            }),
        ),
        Action::Status => (
            "Read whether the screen is being recorded. Only the person can: a thread is refused.",
            "Read what the recorder is doing: idle, starting, recording with its target and length, or saving.",
            false,
            empty_input_schema(),
            json!({
                "type":"object","additionalProperties":false,"required":["state"],
                "properties":{
                    "state":{"type":"string","enum":["idle","starting","recording","saving"]},
                    "target":target(),
                    "elapsed_ms":{"type":"integer","minimum":0}
                }
            }),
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
