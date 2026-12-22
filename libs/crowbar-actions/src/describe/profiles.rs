// SPDX-License-Identifier: MIT

use super::{ActionDescriptor, ActionId, empty_input_schema, settings, theme_id_schema};
use crowbar_theme::store::AppearanceProfile;
use serde_json::{Value, json};

fn name() -> Value {
    json!({
        "type":"string","minLength":1,"maxLength":AppearanceProfile::NAME_LIMIT,
        "description":"Profile name, without outer spaces, a leading dash or control characters. Names are case insensitive."
    })
}

fn revision() -> Value {
    json!({"type":"integer","minimum":0,"maximum":u64::MAX})
}

fn summary() -> Value {
    json!({
        "type":"object","additionalProperties":false,
        "required":["name","theme_id","theme_name","personal_theme","variant","visuals"],
        "properties":{
            "name":name(), "theme_id":theme_id_schema(), "theme_name":{"type":"string"},
            "personal_theme":{"type":"boolean"}, "variant":{"type":"string"}, "visuals":settings::visuals_schema()
        }
    })
}

fn preview() -> Value {
    let mut appearance = settings::appearance_output_schema();
    appearance["type"] = json!(["object", "null"]);
    let optional = json!({"type":["string","null"]});
    json!({
        "type":"object","additionalProperties":false,
        "required":["summary","is_current","renamed_from","appearance","swatches","wallpaper","unavailable","review"],
        "properties":{
            "summary":summary(), "is_current":{"type":"boolean"}, "renamed_from":optional, "appearance":appearance,
            "swatches":{"type":["array","null"],"minItems":5,"maxItems":5,"items":{"type":"integer","minimum":0,"maximum":16777215}},
            "wallpaper":{"type":"string"}, "unavailable":optional,
            "review":{"type":["string","null"],"pattern":"^[a-f0-9]{64}$"}
        }
    })
}

pub(super) fn list(id: ActionId) -> ActionDescriptor {
    ActionDescriptor {
        thing:id.thing().into(), act:id.act().into(),
        summary:"List saved appearance profiles and the current desktop revision.".into(),
        description:"Read names and saved themes, variants and styles. Use profile compare to check availability and see the resolved choices.".into(),
        mutates:false, needs_root:false, input_schema:empty_input_schema(),
        output_schema:json!({
            "type":"object","additionalProperties":false,"required":["revision","profiles"],
            "properties":{"revision":revision(),"profiles":{"type":"array","maxItems":AppearanceProfile::LIMIT,"items":summary()}}
        }),
    }
}

pub(super) fn save(id: ActionId) -> ActionDescriptor {
    ActionDescriptor {
        thing:id.thing().into(), act:id.act().into(),
        summary:"Save the current desktop’s theme, variant, style and personal adjustments under a new profile name.".into(),
        description:"Use a unique name. Pass expected_revision from profile list to save only that desktop. Global locks, pinned pictures, text size, accessibility, app preferences and displays stay independent.".into(),
        mutates:true, needs_root:false,
        input_schema:json!({
            "type":"object","additionalProperties":false,"required":["name"],
            "properties":{"name":name(),"expected_revision":revision()}
        }),
        output_schema:summary(),
    }
}

pub(super) fn compare(id: ActionId) -> ActionDescriptor {
    let text = json!({"type":"string"});
    ActionDescriptor {
        thing:id.thing().into(), act:id.act().into(),
        summary:"Preview differences between two appearance profiles or between the desktop and a profile without making changes.".into(),
        description:"Omit from to start with the current desktop. Show unavailable assets and renamed themes. Each available profile includes its own review code for profile apply. Stop here to cancel.".into(),
        mutates:false, needs_root:false,
        input_schema:json!({
            "type":"object","additionalProperties":false,"required":["to"],"properties":{"from":name(),"to":name()}
        }),
        output_schema:json!({
            "type":"object","additionalProperties":false,"required":["revision","from","to","differences"],
            "properties":{
                "revision":revision(),"from":preview(),"to":preview(),
                "differences":{"type":"array","items":{"type":"object","additionalProperties":false,
                    "required":["label","from","to"],"properties":{"label":text,"from":text,"to":text}}}
            }
        }),
    }
}

pub(super) fn apply(id: ActionId) -> ActionDescriptor {
    ActionDescriptor {
        thing:id.thing().into(), act:id.act().into(),
        summary:"Apply a saved appearance profile. Pass its review code from profile compare to apply only the reviewed choice.".into(),
        description:"Keep global locks, pinned pictures, text size, accessibility, app preferences and displays. Only use theme undo if applying the profile created a new revision. Undo that revision.".into(),
        mutates:true, needs_root:false,
        input_schema:json!({
            "type":"object","additionalProperties":false,"required":["name"],
            "properties":{"name":name(),"review":{"type":"string","pattern":"^[a-f0-9]{64}$"}}
        }),
        output_schema:settings::appearance_set_output_schema(),
    }
}
