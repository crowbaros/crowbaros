// SPDX-License-Identifier: MIT

use super::{ActionDescriptor, ActionId, background_schema, settings, theme_id_schema};
use crate::appearance::THEME_PAGE_LIMIT;
use crowbar_protocol::launcher::ONE_SHOT_TRIAL;
use crowbar_theme::validation::{BUNDLE_SCHEMA_VERSION, LEGACY_BUNDLE_SCHEMA_VERSION};
use serde_json::{Value, json};

pub(super) fn backgrounds() -> Value {
    json!({ "type": "array", "maxItems": 16, "items": background_schema() })
}

pub(super) fn name() -> Value {
    json!({ "type": "string", "maxLength": 128 })
}

pub(super) fn version() -> Value {
    json!({ "type": "string", "pattern": "^[0-9a-f]{16}$", "description": "Identifies the theme as it is now. It changes with every edit." })
}

pub(super) fn entry() -> Value {
    json!({
        "type": "object", "additionalProperties": false,
        "required": ["id", "name", "appearance", "origin", "modified", "hidden", "favorite", "recent_rank", "backgrounds", "version"],
        "properties": {
            "id": theme_id_schema(),
            "name": name(),
            "appearance": { "type": "string", "enum": crowbar_theme::Appearance::ALL },
            "origin": { "type": "string", "enum": ["shipped", "installed", "personal"] },
            "modified": { "type": "boolean", "description": "The person edited this shipped or installed theme. Theme reset brings back the original." },
            "hidden": { "type": "boolean", "description": "Deleted. Theme restore lists it again." },
            "favorite": { "type": ["boolean", "null"] },
            "recent_rank": { "type": ["integer", "null"], "minimum": 1 },
            "backgrounds": backgrounds(),
            "version": version()
        }
    })
}

pub(super) fn download(id: ActionId) -> ActionDescriptor {
    let sha = json!({"type":"string","pattern":"^[a-f0-9]{64}$"});
    ActionDescriptor {
        thing: id.thing().into(),
        act: id.act().into(),
        summary: "Download a pinned CrowbarOS theme package without installing it. For an Omarchy theme, use theme_create with import.format set to omarchy.".into(),
        description: "Use a public https://github.com/OWNER/REPO, the full commit and the tar.gz SHA-256. Pass download to theme install as source. For an Omarchy theme, use theme create --import omarchy.".into(),
        mutates: true,
        needs_root: false,
        input_schema: json!({
            "type":"object","additionalProperties":false,"required":["repository","revision","sha256"],
            "properties":{
                "repository":{"type":"string","pattern":"^https://github[.]com/[a-zA-Z0-9-]{1,39}/[a-zA-Z0-9_.-]{1,100}$"},
                "revision":{"type":"string","pattern":"^[a-f0-9]{40}$"},"sha256":sha
            }
        }),
        output_schema: json!({
            "type":"object","additionalProperties":false,"required":["download","bytes"],
            "properties":{"download":sha,"bytes":{"type":"integer","minimum":0}}
        }),
    }
}

pub(super) fn install(id: ActionId) -> ActionDescriptor {
    let sha = json!({"type":"string","pattern":"^[a-f0-9]{64}$"});
    ActionDescriptor {
        thing: id.thing().into(),
        act: id.act().into(),
        summary: "Install a CrowbarOS theme package without applying it. For an Omarchy theme, use theme_create with import.format set to omarchy.".into(),
        description: "Install offline from a download ID or an absolute folder, theme.json, tar or tar.gz path. Check with review=true, then pass its sha256. Use alias on collision. Apply separately. For an Omarchy theme, use theme create --import omarchy.".into(),
        mutates: true,
        needs_root: false,
        input_schema: json!({
            "type":"object","additionalProperties":false,"required":["source"],
            "properties":{
                "source":{"type":"string","minLength":1},
                "alias":{"type":"string","maxLength":64,"pattern":"^[a-z0-9]([a-z0-9-]*[a-z0-9])?$"},
                "review":{"type":"boolean"},"sha256":sha
            }
        }),
        output_schema: json!({
            "type":"object","additionalProperties":false,
            "required":["id","name","version","sha256","variants","warnings","installed"],
            "properties":{
                "id":{"type":"string"},"name":{"type":"string"},"version":{"type":["string","null"]},
                "sha256":sha,"variants":{"type":"object","additionalProperties":{"type":"string"}},
                "warnings":{"type":"integer","minimum":0},"installed":{"type":"boolean"}
            }
        }),
    }
}

pub(super) fn update(id: ActionId) -> ActionDescriptor {
    let text = json!({"type":"string"});
    let optional = json!({"type":["string","null"]});
    let notes = json!({"type":"array","items":text});
    let sha = json!({"type":"string","pattern":"^[a-f0-9]{64}$"});
    let mut edition = json!({
        "type":"object","additionalProperties":false,"required":["family","name","author","swatches","source","revision","version","sha256"],
        "properties":{"family":text,"name":text,"author":text,"source":text,"revision":optional,"version":optional,"sha256":sha,
            "swatches":{"type":"array","minItems":6,"maxItems":6,"items":{"type":"integer","minimum":0,"maximum":16777215}}}
    });
    let current = edition.clone();
    edition["type"] = json!(["object", "null"]);
    ActionDescriptor {
        thing: id.thing().into(),
        act: id.act().into(),
        summary: "Review, pin or roll back an installed theme.".into(),
        description: "Use the family catalog ID. Propose an absolute package path, download ID, pin, unpin or rollback. Show changes, missing assets and conflicts. After approval repeat with accept set to the review code. Apply separately.".into(),
        mutates: true,
        needs_root: false,
        input_schema: json!({
            "type":"object","additionalProperties":false,"required":["id"],
            "properties":{
                "id":theme_id_schema(),
                "proposal":{"oneOf":[{"type":"string","enum":["pin","unpin","rollback"]},sha,{"type":"string","pattern":"^/"}]},
                "accept":sha
            }
        }),
        output_schema: json!({
            "type":"object","additionalProperties":false,
            "required":["id","operation","current","previous","proposed","pinned","changes","missing","conflicts","review","accepted"],
            "properties":{
                "id":text,"operation":{"type":"string","enum":["inspect","update","pin","unpin","rollback"]},
                "current":current,"previous":edition,"proposed":edition,"pinned":{"type":"boolean"},
                "changes":notes,"missing":notes,"conflicts":notes,"review":optional,"accepted":{"type":"boolean"}
            }
        }),
    }
}

pub(super) fn list(id: ActionId) -> ActionDescriptor {
    ActionDescriptor {
        thing: id.thing().into(),
        act: id.act().into(),
        summary: "List the themes of the library and their backgrounds.".into(),
        description: "Read the saved appearance and a page of the library. Each theme is dark or light and appears once, whether it is shipped, installed or personal. Pass hidden to include deleted ones. Favorites are null if unavailable. Recent rank starts at one for the theme applied last. Pass next_offset as offset to read another page. A null next_offset ends the list.".into(),
        mutates: false,
        needs_root: false,
        input_schema: json!({
            "type": "object", "additionalProperties": false,
            "properties": {
                "offset": { "type": "integer", "minimum": 0, "maximum": usize::MAX },
                "hidden": { "type": "boolean", "description": "List deleted shipped and installed themes too." }
            }
        }),
        output_schema: json!({
            "type": "object", "additionalProperties": false, "required": ["active", "themes", "next_offset"],
            "properties": {
                "active": settings::appearance_output_schema(),
                "next_offset": { "type": ["integer", "null"], "minimum": 0, "maximum": usize::MAX },
                "themes": {
                    "type": "array", "maxItems": THEME_PAGE_LIMIT,
                    "items": entry()
                }
            }
        }),
    }
}

pub(super) fn change(id: ActionId, summary: &str, description: &str, input_schema: Value) -> ActionDescriptor {
    ActionDescriptor {
        thing: id.thing().into(),
        act: id.act().into(),
        summary: summary.into(),
        description: description.into(),
        mutates: true,
        needs_root: false,
        input_schema,
        output_schema: settings::appearance_set_output_schema(),
    }
}

pub(super) fn wallpaper_adjust(id: ActionId) -> ActionDescriptor {
    change(
        id,
        "Change how the wallpaper is shown on every display or on the lock screen.",
        "Set any of fit, dim, tint and keep. Omitted choices stay. They hold for every wallpaper until changed. Keep leaves the wallpaper, and the colors of a solid or gradient one, in place when the theme changes. With target lock, a lock screen that follows the desktop first gets its own copy of that wallpaper, and the desktop stays. Reverse it with appearance undo.",
        super::wallpaper::adjust_input(),
    )
}

pub(super) fn preview(id: ActionId) -> ActionDescriptor {
    ActionDescriptor {
        thing: id.thing().into(),
        act: id.act().into(),
        summary: format!("Try a theme on the desktop for up to {} seconds.", ONE_SHOT_TRIAL.as_secs()),
        description: "Preview any theme of the library in the shell, frames and participating apps, with the saved fonts, style, icons and cursor. A pinned wallpaper stays unless you name a background. The preview ends early if the saved theme or wallpaper changes. The same terminal or Agent thread can replace or cancel its trial. Nothing is saved. Keep it with theme apply and the trial ID.".into(),
        mutates: true,
        needs_root: false,
        input_schema: json!({
            "type":"object", "additionalProperties":false, "required":["id"],
            "properties":{"id":theme_id_schema(),"background":background_schema()}
        }),
        output_schema: settings::trial_schema(ONE_SHOT_TRIAL.as_secs()),
    }
}

pub(super) fn cancel(id: ActionId) -> ActionDescriptor {
    ActionDescriptor {
        thing: id.thing().into(),
        act: id.act().into(),
        summary: "Cancel your desktop preview.".into(),
        description: "Discard this caller's trial and show the latest saved choice. No revision is written.".into(),
        mutates: true,
        needs_root: false,
        input_schema: json!({
            "type":"object","additionalProperties":false,"required":["trial_id"],
            "properties":{"trial_id":settings::trial_id_schema()}
        }),
        output_schema: json!({
            "type":"object","additionalProperties":false,"required":["revision"],
            "properties":{"revision":{"type":"integer","minimum":0,"maximum":u64::MAX}}
        }),
    }
}

pub(super) fn apply(id: ActionId) -> ActionDescriptor {
    change(
        id,
        "Apply a theme from the library.",
        "Keep this caller's matching preview or apply a theme as it is now, including the edits saved since it was last applied. Supply trial_id to refuse a stale or missing trial. An explicit background replaces a pinned picture. Otherwise keep a pin or recall the last picture or the first. Fonts, style, icons, cursor, text size and reduced motion stay as saved. Reverse it with appearance undo and the returned revision.",
        json!({
            "type": "object", "additionalProperties": false, "required": ["id"],
            "properties": { "id": theme_id_schema(), "background": background_schema(), "trial_id": settings::trial_id_schema() }
        }),
    )
}

pub(super) fn wallpaper_set(id: ActionId) -> ActionDescriptor {
    change(
        id,
        "Set any wallpaper: a background of the applied theme, one from wallpaper list, @solid or @gradient.",
        "Use a background filename of the applied theme to show it and follow the theme again. Use an ID from wallpaper list for a wallpaper of another theme or a picture of the person's, @solid for the theme's canvas color, or @gradient for a calm gradient of its colors. The theme does not change, and wallpaper adjust --keep decides whether the wallpaper stays when it does. With target lock, the lock screen gets its own wallpaper, which stays when the theme or the desktop changes. Reverse it with appearance undo.",
        json!({
            "type": "object", "additionalProperties": false, "required": ["background"],
            "properties": { "background": super::wallpaper::choice(), "target": super::wallpaper::target() }
        }),
    )
}

pub(super) fn wallpaper_next(id: ActionId) -> ActionDescriptor {
    change(
        id,
        "Choose the next background from the saved theme.",
        "Choose the next background in catalog order, wrapping to the first. If a wallpaper is pinned, release it with wallpaper follow first. A lock screen with its own wallpaper keeps it.",
        json!({ "type": "object", "additionalProperties": false, "properties": {} }),
    )
}

pub(super) fn wallpaper_pin(id: ActionId) -> ActionDescriptor {
    change(
        id,
        "Pin a personal picture across themes.",
        "Save a normalized local image without its path. The picture stays through theme changes until wallpaper follow or a named background. Nothing is added to the person's wallpapers. Use wallpaper add and wallpaper set for that. With target lock, only the lock screen shows the picture.",
        json!({
            "type":"object", "additionalProperties":false, "required":["path"],
            "properties":{
                "path":{"type":"string","pattern":"^/","description":"Absolute path to a local image, up to 64 MiB."},
                "target":super::wallpaper::target()
            }
        }),
    )
}

pub(super) fn wallpaper_follow(id: ActionId) -> ActionDescriptor {
    change(
        id,
        "Follow the theme's wallpaper, or the desktop's on the lock screen.",
        "Release the pinned wallpaper and return to the applied theme's last one. If its file cannot be read the pinned one stays. With target lock, the lock screen shows the desktop's wallpaper again, now and after each change.",
        json!({"type":"object","additionalProperties":false,"properties":{"target":super::wallpaper::target()}}),
    )
}

pub(super) fn validate(id: ActionId) -> ActionDescriptor {
    ActionDescriptor {
        thing: id.thing().to_string(),
        act: id.act().to_string(),
        summary: "Validate a local theme offline.".to_string(),
        description: "Check a local v1 or v2 theme folder or manifest, its palette and its referenced files. For a derived theme, supply the exact standalone parent. Structural errors name a field. Low contrast and missing rights information are reported separately. Nothing is downloaded, installed or applied.".to_string(),
        mutates: false,
        needs_root: false,
        input_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["path"],
            "properties": {
                "path": { "type": "string", "pattern": "^/", "description": "Absolute local path to a theme folder or JSON manifest." },
                "parent": { "type": "string", "pattern": "^/", "description": "Absolute local path to the v2 folder or manifest named by extends." }
            }
        }),
        output_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["schema_version", "id", "default_variant", "variants", "warnings", "export_restrictions"],
            "properties": {
                "schema_version": { "type": "integer", "enum": [LEGACY_BUNDLE_SCHEMA_VERSION, BUNDLE_SCHEMA_VERSION] },
                "id": { "type": "string" },
                "version": { "type": "string" },
                "default_variant": { "type": "string" },
                "variants": { "type": "array", "items": { "type": "string" } },
                "extends": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["id", "version", "variant"],
                    "properties": {
                        "id": { "type": "string" },
                        "version": { "type": "string" },
                        "variant": { "type": "string" }
                    }
                },
                "warnings": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "additionalProperties": false,
                        "required": ["path", "against", "ratio", "minimum"],
                        "properties": {
                            "path": { "type": "string" },
                            "against": { "type": "string" },
                            "ratio": { "type": "number", "description": "Measured contrast ratio." },
                            "minimum": { "type": "number", "description": "Recommended minimum contrast ratio." }
                        }
                    }
                },
                "export_restrictions": { "type": "array", "items": { "type": "string" } }
            }
        }),
    }
}

pub(super) fn favorite(id: ActionId) -> ActionDescriptor {
    ActionDescriptor {
        thing: id.thing().into(),
        act: id.act().into(),
        summary: "Add or remove a favorite theme.".into(),
        description: "Mark a theme by its ID, or unmark it with remove. The desktop stays unchanged.".into(),
        mutates: true,
        needs_root: false,
        input_schema: json!({
            "type": "object", "additionalProperties": false, "required": ["id"],
            "properties": {"id": theme_id_schema(), "remove": {"type": "boolean"}}
        }),
        output_schema: json!({
            "type": "object", "additionalProperties": false, "required": ["id", "favorite"],
            "properties": {
                "id": theme_id_schema(),
                "favorite": {"type":"boolean"}
            }
        }),
    }
}
