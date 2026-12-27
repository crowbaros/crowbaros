// SPDX-License-Identifier: MIT

use super::{ActionDescriptor, ActionId};
use crowbar_theme::wallpaper::{Dim, Fit};
use serde_json::{Value, json};

pub(super) fn choice() -> Value {
    json!({
        "type": "string", "minLength": 1, "maxLength": 320,
        "description": "A background filename of the applied theme, an ID from wallpaper list, @solid or @gradient. Paths are refused."
    })
}

fn listed() -> Value {
    json!({ "type": "string", "minLength": 1, "maxLength": 320, "description": "An ID that wallpaper set takes." })
}

pub(super) fn target() -> Value {
    json!({ "type": "string", "enum": ["desktop", "lock"], "description": "Desktop by default. Lock changes the lock screen alone." })
}

pub(super) fn lock_choice() -> Value {
    json!({
        "type": "string", "minLength": 1, "maxLength": 320,
        "description": "The lock screen's own wallpaper: what wallpaper set takes, or @desktop to follow the desktop."
    })
}

pub(super) fn lock_adjustments() -> Value {
    json!({
        "type": "object", "additionalProperties": false, "minProperties": 1,
        "properties": { "fit": fit(), "dim": dim(), "tint": tint() },
        "description": "How the lock screen shows its own wallpaper. One that follows the desktop first gets a copy of the desktop's."
    })
}

fn fit() -> Value {
    json!({ "type": "string", "enum": Fit::ALL, "description": "Fill covers the display and crops the rest. Fit shows the whole picture on the theme's canvas. Center shows it at its own size." })
}

fn dim() -> Value {
    json!({ "type": "integer", "minimum": 0, "maximum": Dim::MOST, "description": "How much the wallpaper is darkened, in percent." })
}

fn tint() -> Value {
    json!({ "type": "boolean", "description": "Draw the wallpaper toward the theme's colors." })
}

pub(super) fn adjustments() -> Value {
    json!({
        "type": "object", "additionalProperties": false, "required": ["fit", "dim", "tint"],
        "properties": { "fit": fit(), "dim": dim(), "tint": tint() }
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
        mutates: id != ActionId::WallpaperList,
        needs_root: false,
        input_schema,
        output_schema,
    }
}

fn by_id() -> Value {
    json!({
        "type": "object", "additionalProperties": false, "required": ["wallpaper"],
        "properties": { "wallpaper": listed() }
    })
}

pub(super) fn list(id: ActionId) -> ActionDescriptor {
    action(
        id,
        "List every wallpaper: solid, gradient, those of all themes and the person's own.",
        "Shown names the wallpaper on the desktop and lock_screen the one on the lock screen. A picture that several themes share is listed once, with their names. IDs that start with @added are pictures the person added, and @generated ones the Agent made. No picture is opened.",
        json!({ "type": "object", "additionalProperties": false, "properties": {} }),
        json!({
            "type": "object", "additionalProperties": false, "required": ["shown", "lock_screen", "wallpapers"],
            "properties": {
                "shown": { "type": ["string", "null"] },
                "lock_screen": { "type": ["string", "null"] },
                "wallpapers": { "type": "array", "items": {
                    "type": "object", "additionalProperties": false, "required": ["wallpaper", "themes"],
                    "properties": {
                        "wallpaper": listed(),
                        "themes": { "type": "array", "items": { "type": "string" } }
                    }
                }}
            }
        }),
    )
}

pub(super) fn add(id: ActionId) -> ActionDescriptor {
    action(
        id,
        "Copy a picture to the person's wallpapers.",
        "Copy a local picture to Pictures/Wallpapers in the person's home and leave the original as it is. Set generated for a picture a Model made. The desktop does not change. Show it with wallpaper set and the returned ID.",
        json!({
            "type": "object", "additionalProperties": false, "required": ["path"],
            "properties": {
                "path": { "type": "string", "pattern": "^/", "description": "Absolute path to a local picture, at most 64 MiB and 40 megapixels." },
                "generated": { "type": "boolean", "description": "A Model made this picture." }
            }
        }),
        by_id(),
    )
}

pub(super) fn remove(id: ActionId) -> ActionDescriptor {
    action(
        id,
        "Move one of the person's own wallpapers to the Trash.",
        "Only @added and @generated pictures can be removed, so ask the person first. A desktop or lock screen that shows the picture keeps showing it.",
        by_id(),
        by_id(),
    )
}

pub(super) fn adjust_input() -> Value {
    json!({
        "type": "object", "additionalProperties": false, "minProperties": 1,
        "properties": {
            "target": target(), "fit": fit(), "dim": dim(), "tint": tint(),
            "keep": { "type": "boolean", "description": "Keep this wallpaper when the theme changes. For the lock screen, true gives it a copy of the desktop's wallpaper to keep and false is refused." }
        }
    })
}
