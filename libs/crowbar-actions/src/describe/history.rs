// SPDX-License-Identifier: MIT

use super::{ActionDescriptor, ActionId, settings};
use crowbar_theme::wallpaper::MAX_EDGE;
use serde_json::{Value, json};

fn revision() -> Value {
    json!({ "type": "integer", "minimum": 1, "maximum": u64::MAX })
}

fn fields() -> Value {
    let mut fields = vec![
        json!("theme"),
        json!("accent"),
        json!("interface-font"),
        json!("monospace-font"),
        json!("icon-treatment"),
        json!("folder-color"),
        json!("icon-lock"),
        json!("cursor-family"),
        json!("cursor-size"),
        json!("wallpaper"),
        json!("studio"),
        json!("reduced-motion"),
        json!("high-contrast"),
        json!("text-size"),
    ];
    fields.extend(crowbar_theme::applications::Application::ALL.map(|app| json!(app)));
    fields.extend(crowbar_theme::style::StyleField::ALL.map(|field| json!(field)));
    json!({
        "type": "array",
        "items": { "type": "string", "enum": fields }
    })
}

fn accent_changes() -> Value {
    let value = json!({"type":["string","null"],"pattern":"^#[0-9a-f]{6}$"});
    scoped_changes(
        &value,
        &value,
        "Each changed lock or theme adjustment, from its prior value to its target. Null means unlocked or inherited.",
    )
}

fn icon_changes() -> Value {
    scoped_changes(
        &super::icons::lock(),
        &super::icons::adjustment(),
        "A null lock means unlocked. For each theme field, null in both before and after means unchanged. Null on one side means inherited on that side.",
    )
}

const PAIR_CHANGE: &str = "Null in both before and after means unchanged. Null on one side means inherited for a theme or unlocked for a lock.";

fn cursor_changes() -> Value {
    let pair = super::cursor::pair();
    scoped_changes(&pair, &pair, PAIR_CHANGE)
}

fn scoped_changes(lock: &Value, adjustment: &Value, description: &str) -> Value {
    json!({
        "type":"array",
        "description":description,
        "items":{"oneOf":[
            {
                "type":"object", "additionalProperties":false, "required":["scope","before","after"],
                "properties":{"scope":{"const":"lock"},"before":lock,"after":lock}
            },
            {
                "type":"object", "additionalProperties":false, "required":["scope","theme_id","personal_theme","before","after"],
                "properties":{
                    "scope":{"const":"theme"},"theme_id":super::theme_id_schema(),
                    "personal_theme":{"type":"boolean"},"before":adjustment,"after":adjustment
                }
            }
        ]}
    })
}

fn font_changes() -> Value {
    json!({
        "type":"array",
        "description":PAIR_CHANGE,
        "items":{
            "type":"object","additionalProperties":false,"required":["scope","before","after"],
            "properties":{
                "scope":{"enum":["lock","theme"]},"theme_id":super::theme_id_schema(),"personal_theme":{"type":"boolean"},
                "before":super::typography::pair(),"after":super::typography::pair()
            },
            "if":{"properties":{"scope":{"const":"theme"}}},"then":{"required":["theme_id","personal_theme"]}
        }
    })
}

fn choices() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": [
            "theme_id", "personal_theme", "accent", "theme_accent", "visuals", "background", "background_revision",
            "wallpaper", "picture", "studio", "reduced_motion", "high_contrast", "text_size"
        ],
        "properties": {
            "theme_id": { "type": "string" },
            "personal_theme": { "type": "boolean" },
            "accent": settings::accent_schema(),
            "theme_accent": settings::theme_accent_schema(),
            "visuals": settings::visuals_schema(),
            "typography": super::typography::stored(),
            "icons": super::icons::stored(),
            "cursor": super::cursor::stored(),
            "apps": settings::app_edits(),
            "background": { "type": ["string", "null"] },
            "background_revision": { "type": ["string", "null"] },
            "wallpaper": { "type": "string", "enum": settings::wallpaper_slugs() },
            "picture": {
                "type": ["object", "null"],
                "additionalProperties": false,
                "required": ["revision", "width", "height"],
                "properties": {
                    "revision": { "type": "string", "pattern": "^[0-9a-f]{32}$" },
                    "width": { "type": "integer", "minimum": 1, "maximum": MAX_EDGE },
                    "height": { "type": "integer", "minimum": 1, "maximum": MAX_EDGE },
                    "origin": { "type": "string", "enum": ["bundled", "personal"], "description": "Omitted when unknown." }
                }
            },
            "studio": { "type": "boolean" },
            "reduced_motion": { "type": "boolean" },
            "high_contrast": { "type": "boolean" },
            "text_size": super::typography::text_size("Body text size in pixels.")
        }
    })
}

fn entry() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["revision", "pinned", "unix_seconds", "local_time", "source", "from_agent", "fields", "before", "after"],
        "properties": {
            "revision": revision(),
            "pinned": { "type": "boolean" },
            "unix_seconds": { "type": "integer", "minimum": 0 },
            "local_time": { "type": ["string","null"], "description": "Local time with UTC offset, or null if unavailable." },
            "source": { "type": "string", "enum": ["appearance", "theme", "profile", "wallpaper", "restore", "undo", "reset"] },
            "from_agent": { "type": "boolean", "description": "Whether the change was marked as coming from an Agent thread." },
            "fields": fields(),
            "accent_changes": accent_changes(),
            "font_changes": font_changes(),
            "icon_changes": icon_changes(),
            "cursor_changes": cursor_changes(),
            "before": choices(),
            "after": choices()
        }
    })
}

pub(super) fn history(id: ActionId) -> ActionDescriptor {
    ActionDescriptor {
        thing: id.thing().into(),
        act: id.act().into(),
        summary: "List saved appearances or find a date or Agent edit.".into(),
        description: "Search the latest 30 changes and older pins, newest first. Pictures have metadata only. For 'Go back to Friday', pass on=Friday. If lookup.status is choose, ask which revision by local time and changes. For single, show the match and confirm before restoring. For missing, explain what history retains. Never guess. For older matches, pass next_before as before with the same filters and resolved date. Pass the chosen revision to appearance restore, or theme undo for one edit, with lookup.current_revision as expected_revision.".into(),
        mutates: false,
        needs_root: false,
        input_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "before": revision(),
                "on": {"type":"string","minLength":5,"maxLength":10,"description":"Local YYYY-MM-DD, today, yesterday or full weekday name (most recent, including today)."},
                "at": {"type":"string","minLength":5,"maxLength":5,"description":"Local HH:MM on that day. Requires on."},
                "agent": {"type":"boolean","description":"Use true for changes marked as made in an Agent thread."}
            }
        }),
        output_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["entries", "next_before"],
            "properties": {
                "entries": { "type": "array", "maxItems": crate::appearance::HISTORY_PAGE_SIZE, "items": entry() },
                "next_before": { "type": ["integer", "null"], "minimum": 1 },
                "lookup": {
                    "type":"object","additionalProperties":false,
                    "required":["on","at","agent","current_revision","total","status"],
                    "properties":{
                        "on":{"type":["string","null"],"description":"Resolved local YYYY-MM-DD."},
                        "at":{"type":["string","null"]},
                        "agent":{"type":"boolean"},
                        "current_revision":{"type":"integer","minimum":0},
                        "total":{"type":"integer","minimum":0,"description":"All retained matches, across pages."},
                        "status":{"enum":["missing","single","choose","end"],"description":"End means no more matches before the cursor."}
                    }
                }
            }
        }),
    }
}

pub(super) fn pin(id: ActionId) -> ActionDescriptor {
    ActionDescriptor {
        thing: id.thing().into(),
        act: id.act().into(),
        summary: "Pin a saved appearance or remove its pin.".into(),
        description: "Keep a revision beyond the last 30 changes without changing the desktop. Removing its pin can release an older revision and its unused pictures. Supply the current revision as expected_revision to reject a stale request.".into(),
        mutates: true,
        needs_root: false,
        input_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["revision"],
            "properties": {
                "revision": revision(),
                "expected_revision": revision(),
                "remove": { "type": "boolean", "description": "Use true to unpin. Omit to pin." }
            }
        }),
        output_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["revision", "pinned"],
            "properties": { "revision": revision(), "pinned": { "type": "boolean" } }
        }),
    }
}

fn outcome(statuses: &[&str]) -> Value {
    let mut schema = settings::appearance_set_output_schema();
    let props = &mut schema["properties"];
    props["status"] = json!({ "type": "string", "enum": statuses });
    props["source_revision"] = revision();
    props["source_from_agent"] = json!({"type":"boolean"});
    if statuses.contains(&"review") {
        props["values"] = json!({
            "type":"array",
            "description":"During review, current and proposed labels for fields and conflicts. See the scoped changes and conflicts for accents, fonts, icons and cursors.",
            "items":{"type":"object","additionalProperties":false,"required":["field","current","proposed"],"properties":{
                "field": fields()["items"], "current":{"type":"string"}, "proposed":{"type":"string"}
            }}
        });
    }
    props["revision"] = revision();
    props["fields"] = fields();
    props["conflicts"] = fields();
    props["accent_changes"] = accent_changes();
    props["font_changes"] = font_changes();
    props["icon_changes"] = icon_changes();
    props["cursor_changes"] = cursor_changes();
    for field in ["accent", "font", "icon", "cursor"] {
        props[format!("{field}_conflicts")] = json!({"$ref": format!("#/properties/{field}_changes")});
    }
    props["accent_conflicts"]["description"] = json!(
        "Later edits kept by default. Each before is the current value, each after the value that replacement would restore."
    );
    props["warnings"]["description"] =
        json!("Application settings that need attention or a restart after the change was saved.");
    if let Some(required) = schema["required"].as_array_mut() {
        required.extend(
            [
                "status",
                "source_revision",
                "source_from_agent",
                "fields",
                "conflicts",
                "warnings",
            ]
            .map(Value::from),
        );
    }
    schema
}

fn target() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["revision"],
        "properties": {
            "revision": revision(),
            "expected_revision": revision()
        }
    })
}

pub(super) fn remove(id: ActionId) -> ActionDescriptor {
    ActionDescriptor {
        thing: id.thing().into(),
        act: id.act().into(),
        summary: "Remove a prior appearance from local history.".into(),
        description: "Permanently remove one unpinned revision other than the current appearance. The desktop stays unchanged. A later change can still keep its own Undo data. Supply the current revision as expected_revision to reject a stale request.".into(),
        mutates: true,
        needs_root: false,
        input_schema: target(),
        output_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["removed_revision", "revision"],
            "properties": {
                "removed_revision": revision(),
                "revision": revision()
            }
        }),
    }
}

pub(super) fn restore(id: ActionId) -> ActionDescriptor {
    ActionDescriptor {
        thing: id.thing().into(),
        act: id.act().into(),
        summary: "Restore a saved appearance as a new revision.".into(),
        description: "Restore the saved theme, app choices, wallpaper, style, density, effects, Studio Mode, high contrast and reduced motion. Restore that theme's accent, font, icon and cursor choices and the saved cross-theme locks. Keep other themes' adjustments. Matching settings stay unchanged. Supply the current revision you reviewed as expected_revision to reject a stale restore.".into(),
        mutates: true,
        needs_root: false,
        input_schema: target(),
        output_schema: outcome(&["applied", "unchanged"]),
    }
}

pub(super) fn undo(id: ActionId) -> ActionDescriptor {
    ActionDescriptor {
        thing: id.thing().into(),
        act: id.act().into(),
        summary: "Undo one appearance change and preserve later unrelated edits.".into(),
        description: "Undo a named change or the latest one by default. For an Agent edit, use appearance history with agent=true, then pass agent=true, its revision and current_revision as expected_revision. Set review=true to inspect without writing. Show values and scoped changes. For needs-decision, ask whether to keep later edits or replace the overlapping fields too. Neither review nor needs-decision writes. After a decision omit review, keep both revisions and pass overlap. An unrelated later edit survives either choice.".into(),
        mutates: true,
        needs_root: false,
        input_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "revision": revision(),
                "expected_revision": revision(),
                "agent": {"type":"boolean","description":"Require an Agent edit. Needs revision and expected_revision."},
                "review": {"type":"boolean","description":"Show Undo without applying. Requires revision. Omit overlap."},
                "overlap": {
                    "type": "string",
                    "enum": ["keep", "replace"],
                    "description": "Requires both revision and expected_revision."
                }
            }
        }),
        output_schema: outcome(&["applied", "unchanged", "needs-decision", "review"]),
    }
}
