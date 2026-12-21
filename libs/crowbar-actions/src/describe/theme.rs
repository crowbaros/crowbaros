// SPDX-License-Identifier: MIT

use super::{ActionDescriptor, ActionId, drafts, settings};
use crate::appearance::THEME_PAGE_LIMIT;
use crowbar_protocol::launcher::ONE_SHOT_TRIAL;
use crowbar_theme::validation::{BUNDLE_SCHEMA_VERSION, LEGACY_BUNDLE_SCHEMA_VERSION};
use serde_json::{Value, json};

fn background_schema() -> Value {
    json!({
        "type": "string", "minLength": 1, "maxLength": 255,
        "description": "A background filename listed for this theme, up to 255 bytes. Paths are refused."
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
                "id":super::theme_id_schema(),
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
        summary: "List available themes and their backgrounds.".into(),
        description: "Read the saved appearance and a page of installed and personal themes. Favorites are null if unavailable. Recent rank starts at one for the latest distinct design among the last 30 saves. Pass next_offset as offset to read another page. A null next_offset ends the list.".into(),
        mutates: false,
        needs_root: false,
        input_schema: json!({
            "type": "object", "additionalProperties": false,
            "properties": { "offset": { "type": "integer", "minimum": 0, "maximum": usize::MAX } }
        }),
        output_schema: json!({
            "type": "object", "additionalProperties": false, "required": ["active", "themes", "next_offset"],
            "properties": {
                "active": settings::appearance_output_schema(),
                "next_offset": { "type": ["integer", "null"], "minimum": 0, "maximum": usize::MAX },
                "themes": {
                    "type": "array", "maxItems": THEME_PAGE_LIMIT,
                    "items": {
                        "type": "object", "additionalProperties": false,
                        "required": ["id", "name", "theme", "personal_theme", "favorite", "recent_rank", "backgrounds"],
                        "properties": {
                            "id": super::theme_id_schema(),
                            "name": { "type": "string", "maxLength": 128 },
                            "theme": { "type": "string", "enum": settings::theme_slugs() },
                            "personal_theme": { "type": "boolean" },
                            "favorite": { "type": ["boolean", "null"] },
                            "recent_rank": { "type": ["integer", "null"], "minimum": 1, "maximum": crate::appearance::HISTORY_PAGE_SIZE },
                            "backgrounds": { "type": "array", "maxItems": 16, "items": background_schema() }
                        }
                    }
                }
            }
        }),
    }
}

fn change(id: ActionId, summary: &str, description: &str, input_schema: Value) -> ActionDescriptor {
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

fn selection_id() -> Value {
    let mut selection = super::theme_id_schema();
    selection["description"] =
        json!("Use an ID from theme list. With draft, use an ID from theme drafts, theme suggest or theme artwork.");
    selection
}

pub(super) fn preview(id: ActionId) -> ActionDescriptor {
    ActionDescriptor {
        thing: id.thing().into(),
        act: id.act().into(),
        summary: format!("Try a theme on the desktop for up to {} seconds.", ONE_SHOT_TRIAL.as_secs()),
        description: "Preview a catalog theme or a saved draft in the shell, frames and participating apps. Supply draft with the expected revision and optional tone to try its selected picture. Draft previews cannot take a background argument or be kept. A pinned photo stays unless you name a catalog background. Studio Mode stays neutral. The same terminal or Agent thread can replace or cancel its trial. No preferences, history or external app settings are written.".into(),
        mutates: true,
        needs_root: false,
        input_schema: json!({
            "type":"object", "additionalProperties":false, "required":["id"],
            "properties":{"id":selection_id(),"background":background_schema(),
                "draft":{"type":"object","additionalProperties":false,"required":["expected_revision"],
                    "properties":{"expected_revision":drafts::revision(),"variant":drafts::variant()}}}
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
        "Apply a catalog theme or add and apply a chosen draft.",
        "For a catalog ID, keep this caller's matching preview or select a theme. Supply trial_id to refuse a stale or missing trial. An explicit background replaces a pinned picture. Otherwise keep a pin or recall the last picture or the first. For a returned picture, keep the artwork after review before applying. For a draft ID, only after the person chooses it, end any preview and pass draft with its saved revision and the desktop revision from appearance get or theme suggest. Omit trial_id and background. Add a new personal theme using its selected picture and keep fonts, icons, cursor and locks. Studio Mode, high contrast and reduced motion stay as saved. Use theme undo with the returned revision to restore the desktop. The new theme stays in the library.",
        json!({
            "type": "object", "additionalProperties": false, "required": ["id"],
            "properties": { "id": selection_id(), "background": background_schema(), "trial_id": settings::trial_id_schema(),
                "draft":{"type":"object","additionalProperties":false,"required":["expected_revision","expected_appearance"],
                    "properties":{"expected_revision":drafts::revision(),"expected_appearance":{"type":"integer","minimum":0,"maximum":u64::MAX}}}
            }
        }),
    )
}

pub(super) fn wallpaper_set(id: ActionId) -> ActionDescriptor {
    change(
        id,
        "Set a background from the saved theme.",
        "Replace the wallpaper with a named background from the active theme and release any pinned photo, including in Studio Mode.",
        json!({
            "type": "object", "additionalProperties": false, "required": ["background"],
            "properties": { "background": background_schema() }
        }),
    )
}

pub(super) fn wallpaper_next(id: ActionId) -> ActionDescriptor {
    change(
        id,
        "Choose the next background from the saved theme.",
        "Choose the next background in catalog order, wrapping to the first. If a picture is pinned, release it with wallpaper follow first.",
        json!({ "type": "object", "additionalProperties": false, "properties": {} }),
    )
}

pub(super) fn wallpaper_pin(id: ActionId) -> ActionDescriptor {
    change(
        id,
        "Pin a personal picture across themes.",
        "Save a normalized local image without its path. The picture stays through theme changes and reappears when Studio Mode ends.",
        json!({
            "type":"object", "additionalProperties":false, "required":["path"],
            "properties":{"path":{"type":"string","pattern":"^/","description":"Absolute path to a local image, up to 64 MiB."}}
        }),
    )
}

pub(super) fn wallpaper_follow(id: ActionId) -> ActionDescriptor {
    change(
        id,
        "Follow theme wallpaper.",
        "Release the pinned picture and restore the current design's last wallpaper. An unavailable selection leaves the picture pinned.",
        json!({"type":"object","additionalProperties":false,"properties":{}}),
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
        description: "Keep this catalog choice in Favorites. Use remove to unstar it. The desktop and its history stay unchanged.".into(),
        mutates: true,
        needs_root: false,
        input_schema: json!({
            "type": "object", "additionalProperties": false, "required": ["id"],
            "properties": {"id": super::theme_id_schema(), "remove": {"type": "boolean"}}
        }),
        output_schema: json!({
            "type": "object", "additionalProperties": false, "required": ["id", "personal_theme", "favorite"],
            "properties": {
                "id": super::theme_id_schema(),
                "personal_theme": {"type":"boolean"},
                "favorite": {"type":"boolean"}
            }
        }),
    }
}
