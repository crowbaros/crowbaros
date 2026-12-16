// SPDX-License-Identifier: MIT

use super::{ActionDescriptor, ActionId, settings};
use crate::appearance::{THEME_PAGE_LIMIT, drafts::PICTURE_LIMIT};
use crowbar_theme::{Appearance, extract::Study};
use serde_json::{Value, json};

fn draft_id() -> Value {
    let mut schema = settings::theme_id_schema();
    schema["description"] = json!("Stable ID from theme drafts.");
    schema
}

fn name() -> Value {
    json!({"type":"string","minLength":1,"maxLength":80,"description":"Up to 80 bytes, including an ASCII letter or digit. No path components."})
}

fn revision() -> Value {
    json!({"type":"integer","minimum":1,"maximum":u64::MAX})
}

fn accent() -> Value {
    json!({"type":"string","pattern":"^#[0-9a-fA-F]{6}$"})
}

fn variant() -> Value {
    json!({"type":"string","enum":Appearance::ALL})
}

fn study() -> Value {
    json!({"type":"string","enum":Study::ALL})
}

fn image() -> Value {
    json!({"type":"string","pattern":"^/","description":"Absolute path to a local picture, at most 64 MiB and 40 megapixels."})
}

fn info() -> Value {
    json!({
        "type":"object","additionalProperties":false,
        "required":["id","name","revision","study","variant","accent","samples","pictures","selected"],
        "properties":{
            "id":draft_id(),"name":name(),"revision":revision(),"study":study(),"variant":variant(),"accent":accent(),
            "samples":{"type":"array","minItems":1,"maxItems":8,"items":accent()},
            "pictures":{"type":"integer","minimum":0,"maximum":PICTURE_LIMIT},
            "selected":{"type":["integer","null"],"minimum":0,"maximum":PICTURE_LIMIT-1,"description":"Index of the first wallpaper, counting from zero. Null for no pictures."}
        }
    })
}

fn action(
    id: ActionId,
    summary: &str,
    description: &str,
    input_schema: Value,
    output_schema: Value,
) -> ActionDescriptor {
    ActionDescriptor {
        thing: id.thing().into(),
        act: id.act().into(),
        summary: summary.into(),
        description: description.into(),
        mutates: id != ActionId::ThemeDrafts,
        needs_root: false,
        input_schema,
        output_schema,
    }
}

pub(super) fn drafts(id: ActionId) -> ActionDescriptor {
    action(
        id,
        "List private Theme Studio drafts.",
        "Read saved draft choices and revision numbers without opening their pictures. Pass next_offset as offset to continue.",
        json!({"type":"object","additionalProperties":false,"properties":{"offset":{"type":"integer","minimum":0,"maximum":usize::MAX}}}),
        json!({"type":"object","additionalProperties":false,"required":["drafts","next_offset"],
            "properties":{"drafts":{"type":"array","maxItems":THEME_PAGE_LIMIT,"items":info()},
            "next_offset":{"type":["integer","null"],"minimum":0,"maximum":usize::MAX}}}),
    )
}

pub(super) fn create(id: ActionId) -> ActionDescriptor {
    action(
        id,
        "Create an editable Theme Studio draft.",
        "Start blank, duplicate one catalog variant with from, or sample one local image offline. Store the draft and copies of its pictures privately. The source, catalog and desktop stay unchanged.",
        json!({"type":"object","additionalProperties":false,"required":["name"],
            "properties":{"name":name(),"from":settings::theme_id_schema(),"image":image(),"variant":variant(),"study":study(),"accent":accent()}}),
        info(),
    )
}

pub(super) fn edit(id: ActionId) -> ActionDescriptor {
    let index = json!({"type":"integer","minimum":0,"maximum":PICTURE_LIMIT-1});
    action(
        id,
        "Edit a saved draft at a known revision.",
        "Keep omitted choices. One picture operation per edit. Image replaces the selected picture and samples it for a new accent. Add keeps the palette. Select and remove use zero-based indices. A rename keeps the draft ID. The desktop stays unchanged.",
        json!({"type":"object","additionalProperties":false,"required":["id","expected_revision"],
            "properties":{"id":draft_id(),"expected_revision":revision(),"name":name(),"variant":variant(),"study":study(),"accent":accent(),
            "image":image(),"add":image(),"select":index,"remove":index}}),
        info(),
    )
}

pub(super) fn save(id: ActionId) -> ActionDescriptor {
    action(
        id,
        "Save a reviewed draft as a new personal theme.",
        "Create a catalog entry from this exact draft revision. Supply a new name to save another version. Existing themes, the draft and the active desktop stay unchanged. Apply separately with theme apply.",
        json!({"type":"object","additionalProperties":false,"required":["id","expected_revision"],
            "properties":{"id":draft_id(),"expected_revision":revision(),"name":name()}}),
        json!({"type":"object","additionalProperties":false,"required":["id","name"],
            "properties":{"id":settings::theme_id_schema(),"name":name()}}),
    )
}
