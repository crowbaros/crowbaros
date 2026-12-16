// SPDX-License-Identifier: MIT

use super::{ActionDescriptor, ActionId, settings};
use crate::appearance::{THEME_PAGE_LIMIT, drafts::PICTURE_LIMIT};
use crowbar_theme::{Appearance, editing::Role, extract::Study};
use serde_json::{Value, json};

pub(super) fn draft_id() -> Value {
    let mut schema = settings::theme_id_schema();
    schema["description"] = json!("Stable ID from theme drafts.");
    schema
}

fn name() -> Value {
    json!({"type":"string","minLength":1,"maxLength":80,"description":"Up to 80 bytes, including an ASCII letter or digit. No path components."})
}

pub(super) fn revision() -> Value {
    json!({"type":"integer","minimum":1,"maximum":u64::MAX})
}

fn accent() -> Value {
    json!({"type":"string","pattern":"^#[0-9a-fA-F]{6}$"})
}

fn color_edit() -> Value {
    let role = json!({"type":"string","enum":Role::ALL});
    json!({"oneOf":[
        {"type":"object","additionalProperties":false,"required":["action","role","value"],
         "properties":{"action":{"type":"string","enum":["set"]},"role":role,"value":accent()}},
        {"type":"object","additionalProperties":false,"required":["action","role"],
         "properties":{"action":{"type":"string","enum":["lock","unlock","relink"]},"role":role}},
        {"type":"object","additionalProperties":false,"required":["action"],
         "properties":{"action":{"type":"string","enum":["companion","correct"]}}}
    ]})
}

fn color_report() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["roles","partner","failing","remaining"],
        "properties":{
            "partner":{"enum":["dark","light","warm-paper",null]},
            "roles":{"type":"object","propertyNames":{"enum":Role::ALL},"minProperties":Role::ALL.len(),
                "additionalProperties":{"type":"object","additionalProperties":false,"required":["value","link"],
                    "properties":{"value":accent(),"link":{"enum":["linked","custom","locked"]},"correction":accent()}}},
            "failing":{"type":"integer","minimum":0},"remaining":{"type":"integer","minimum":0}
        }
    })
}

pub(super) fn variant() -> Value {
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
        "Read saved choices and revisions without opening pictures. Pass next_offset as offset to continue, or set colors to one draft ID for the current roles, links and a correction preview.",
        json!({"type":"object","additionalProperties":false,"properties":{"offset":{"type":"integer","minimum":0,"maximum":usize::MAX},"colors":draft_id()}}),
        json!({"type":"object","additionalProperties":false,"required":["drafts","next_offset"],
            "properties":{"colors":color_report(),"drafts":{"type":"array","maxItems":THEME_PAGE_LIMIT,"items":info()},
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
        "Keep omitted choices. One picture operation per edit. Image replaces the selected picture and samples it for a new accent. Add keeps the palette. Select and remove use zero-based indices. A rename keeps the draft ID. A color operation follows the variant, study and accent sample. Lock across tones, unlock to reveal the earlier choice, relink to follow the palette, generate or switch to a companion, or correct the failing pairs previewed in theme drafts. The desktop stays unchanged.",
        json!({"type":"object","additionalProperties":false,"required":["id","expected_revision"],
            "properties":{"id":draft_id(),"expected_revision":revision(),"name":name(),"variant":variant(),"study":study(),"accent":accent(),
            "image":image(),"add":image(),"select":index,"remove":index,"color":color_edit()}}),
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
