// SPDX-License-Identifier: MIT

use super::{ActionDescriptor, ActionId, empty_input_schema};
use serde_json::{Value, json};

pub(super) enum Action {
    Start,
    Stop,
    Status,
    Pause,
    Resume,
    Discard,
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
            "pointer":{"type":"boolean","description":"Whether the pointer is recorded. It is when left out."},
            "desktop_sound":{"type":"boolean","description":"Whether what the desktop plays is recorded. It is when left out."},
            "microphone":{"type":"boolean","description":"Whether the default microphone is recorded. It is not when left out."}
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

fn source() -> Value {
    json!({"type":"string","enum":["off","on","lost"],"description":"Lost means it is wanted and is missing or went away."})
}

fn status_output() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["state"],
        "properties":{
            "state":{"type":"string","enum":["idle","starting","recording","saving"]},
            "id":{"type":"integer","minimum":0,"description":"Tells one recording from every other until the machine restarts."},
            "target":target(),
            "elapsed_ms":{"type":"integer","minimum":0,"description":"The length recorded, without pauses."},
            "paused":{"type":"boolean"},
            "desktop_sound":source(),
            "microphone":source(),
            "camera":source(),
            "thread":{"type":"string","description":"The thread the Agent records for. It is left out for the person's own recording."}
        }
    })
}

pub(super) fn describe(id: ActionId, action: Action) -> ActionDescriptor {
    let (summary, description, mutates, input_schema, output_schema) = match action {
        Action::Start => (
            "Start recording the screen to a video.",
            "Record a display, a window or part of a display, with what the desktop plays unless told otherwise, until record stop. The microphone is recorded only when asked for. Give one of display, window and region. With none it records the display when there is exactly one. It also stops when the desktop locks, the window closes, the display goes away or the disk is almost full, and saves what it has. One recording runs at a time.",
            true,
            start_input(),
            json!({"type":"object","additionalProperties":false,"required":["target"],"properties":{"target":target()}}),
        ),
        Action::Stop => (
            "Stop the screen recording and save it.",
            "End the recording and answer with its file in Videos/Recordings once it is saved, which takes longer for a long recording.",
            true,
            empty_input_schema(),
            json!({
                "type":"object","additionalProperties":false,"required":["path","ending"],
                "properties":{
                    "path":{"type":"string"},
                    "ending":{"type":"string","enum":["stopped","locked","window_closed","display_removed","low_disk","failed","interrupted","time_limit","share_ended","turn_ended","person_stopped"],"description":"Why it ended."}
                }
            }),
        ),
        Action::Status => (
            "Read whether the screen is being recorded.",
            "Read what the recorder is doing: idle, starting, recording with its target, its length, whether it is paused and its sound, or saving.",
            false,
            empty_input_schema(),
            status_output(),
        ),
        Action::Pause => (
            "Pause the screen recording.",
            "Leave out of the recording what comes until record resume, and let go of the microphone. Answers with what the recorder is doing.",
            true,
            empty_input_schema(),
            status_output(),
        ),
        Action::Resume => (
            "Go on with a paused screen recording.",
            "Record again after record pause. Answers with what the recorder is doing.",
            true,
            empty_input_schema(),
            status_output(),
        ),
        Action::Discard => (
            "Stop the screen recording and move it to the Trash.",
            "End the recording and move its file to the Trash instead of saving it.",
            true,
            empty_input_schema(),
            json!({"type":"object","additionalProperties":false,"properties":{}}),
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
