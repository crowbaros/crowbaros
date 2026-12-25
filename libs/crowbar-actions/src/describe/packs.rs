// SPDX-License-Identifier: MIT

use super::{ActionDescriptor, ActionId};
use crate::packs::PACKS;
use serde_json::{Value, json};

#[derive(Clone, Copy)]
pub(super) enum Action {
    FontsList,
    FontsInstall,
    FontsAdd,
    FontsRemove,
    IconPacksList,
    IconPacksInstall,
    IconPacksRemove,
}

fn ids(fonts: bool) -> Vec<&'static str> {
    PACKS
        .iter()
        .filter(|pack| pack.is_font() == fonts)
        .map(|pack| pack.id)
        .collect()
}

fn one(fonts: bool) -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["id"],
        "properties":{"id":{"type":"string","enum":ids(fonts),"description":"An ID from the list's available entries."}}
    })
}

fn offers() -> Value {
    json!({
        "type":"array","description":"What an install can add. Bytes is the size of the download.",
        "items":{
            "type":"object","additionalProperties":false,
            "required":["id","name","license","source","bytes","installed"],
            "properties":{
                "id":{"type":"string"},"name":{"type":"string"},"license":{"type":"string"},
                "source":{"type":"string"},"bytes":{"type":"integer","minimum":1},"installed":{"type":"boolean"}
            }
        }
    })
}

fn families() -> Value {
    json!({
        "type":"array",
        "items":{
            "type":"object","additionalProperties":false,"required":["name","symbols","source"],
            "properties":{
                "name":{"type":"string"},
                "symbols":{"type":"boolean","description":"Has the symbols of Nerd Fonts, which terminal prompts draw."},
                "source":{
                    "description":"Where it comes from. Only a pack or an added font can be removed.",
                    "oneOf":[
                        {"type":"string","enum":["bundled","added","system"]},
                        {"type":"object","additionalProperties":false,"required":["pack"],"properties":{"pack":{"type":"string"}}}
                    ]
                }
            }
        }
    })
}

fn addition(names: &str) -> Value {
    let mut schema = change(names);
    schema["properties"]["refused"] = json!({
        "type":"array","items":{"type":"string"},"description":"The files left out because they hold no font, by name."
    });
    schema["properties"]["unread"] = json!({
        "type":"array","items":{"type":"string"},"description":"The files left out because they could not be read, by name."
    });
    schema
}

fn removal(names: &str) -> Value {
    let mut schema = change(names);
    schema["properties"]["kept"] = json!({
        "type":"array","items":{"type":"string"},"description":"The added files that stay because they were changed since, by name."
    });
    schema
}

fn change(names: &str) -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["names","changed"],
        "properties":{
            "names":{"type":"array","items":{"type":"string"},"description":names},
            "changed":{"type":"boolean","description":"False when it was already so."}
        }
    })
}

pub(super) fn describe(id: ActionId, action: Action) -> ActionDescriptor {
    let (summary, description, mutates, input_schema, output_schema) = match action {
        Action::FontsList => (
            "List the installed fonts and the ones CrowbarOS can install.",
            "Read the installed font families, the interface's and the monospace ones apart, and the fonts a fonts install can add. Choose one by its name with appearance set. Nothing is downloaded.",
            false,
            super::empty_input_schema(),
            json!({
                "type":"object","additionalProperties":false,"required":["interface","monospace","available"],
                "properties":{"interface":families(),"monospace":families(),"available":offers()}
            }),
        ),
        Action::FontsInstall => (
            "Install a font from its official release for this person.",
            "Download one font of the list's available entries from its official release, check it against the digest CrowbarOS ships and place it in the person's own fonts. Needs no root. The desktop keeps its fonts until appearance set names the new one. Tell the person the size and the source first.",
            true,
            one(true),
            change("The font's name for appearance set."),
        ),
        Action::FontsAdd => (
            "Add the person's own font files to their fonts.",
            "Copy TTF, OTF, TTC or OTC files into the person's own fonts. The originals stay. A file that holds no font is left out and named in refused, and one that cannot be read in unread.",
            true,
            json!({
                "type":"object","additionalProperties":false,"required":["files"],
                "properties":{"files":{
                    "type":"array","minItems":1,"maxItems":128,
                    "items":{"type":"string","minLength":1,"description":"An absolute path."}
                }}
            }),
            addition("The names of the fonts in the files, for appearance set."),
        ),
        Action::FontsRemove => (
            "Remove a font that was installed or added through CrowbarOS.",
            "Take away a font of a fonts install, or move the files of an added font to the Trash. A name stands for what the list shows under it, so an added font goes before an install of the same name. Files CrowbarOS did not put there and the system's fonts stay, and so does an added file that was changed since, named in kept. Where the desktop uses it, the bundled font is drawn in its place and the choice is kept.",
            true,
            json!({
                "type":"object","additionalProperties":false,"required":["name"],
                "properties":{"name":{"type":"string","minLength":1,"maxLength":63,"description":"The font's name, or the ID of its install."}}
            }),
            removal("Every font that was in the files removed."),
        ),
        Action::IconPacksList => (
            "List the installed icon packs and the ones CrowbarOS can install.",
            "Read the icon packs that can stand in for the icons of other apps in the launcher, the dock and the window switcher, and the packs an icon-packs install can add. Choose one by its ID with appearance set. Nothing is downloaded.",
            false,
            super::empty_input_schema(),
            json!({
                "type":"object","additionalProperties":false,"required":["installed","available"],
                "properties":{
                    "installed":{"type":"array","items":{
                        "type":"object","additionalProperties":false,"required":["id","name"],
                        "properties":{
                            "id":{"type":"string","description":"What appearance set takes."},"name":{"type":"string"},
                            "pack":{"type":"string","description":"The ID of its install, which alone can be removed."}
                        }
                    }},
                    "available":offers()
                }
            }),
        ),
        Action::IconPacksInstall => (
            "Install an icon pack from its official release for this person.",
            "Download one icon pack of the list's available entries, check it against the digest CrowbarOS ships and place its app icons in the person's own icons. Needs no root. Choose it with appearance set. Tell the person the size and the source first.",
            true,
            one(false),
            change("The pack's ID for appearance set."),
        ),
        Action::IconPacksRemove => (
            "Remove an icon pack that CrowbarOS installed.",
            "Take away an icon pack of an icon-packs install. Apps show their own icons where the desktop uses it.",
            true,
            one(false),
            change("The pack removed."),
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
