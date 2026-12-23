// SPDX-License-Identifier: MIT

use super::{ActionDescriptor, ActionId, empty_input_schema};
use crate::default_apps::AppCategory;
use serde_json::json;

pub(super) fn describe(id: ActionId) -> ActionDescriptor {
    let set = id == ActionId::DefaultAppsSet;
    let category = json!({"type": "string", "enum": AppCategory::ALL});
    let (summary, description, input_schema) = if set {
        (
            "Choose the default app for one category.",
            "Set all file types or links in this category together. Choose a candidate ID from default-apps get. Changing the terminal affects Super+Enter.",
            json!({
                "type": "object", "additionalProperties": false, "required": ["category", "id"],
                "properties": {
                    "category": category,
                    "id": {"type": "string", "minLength": 1, "description": "Desktop entry ID listed for this category, including .desktop."}
                }
            }),
        )
    } else {
        (
            "List default apps and the installed choices for each category.",
            "Read the browser, terminal, file manager, text editor, image and PDF viewer, and media player. A category can have different defaults by type.",
            empty_input_schema(),
        )
    };
    ActionDescriptor {
        thing: id.thing().to_owned(),
        act: id.act().to_owned(),
        summary: summary.into(),
        description: description.into(),
        mutates: set,
        needs_root: false,
        input_schema,
        output_schema: json!({
            "type": "object", "additionalProperties": false, "required": ["categories"],
            "properties": {"categories": {"type": "array", "items": {
                "type": "object", "additionalProperties": false,
                "required": ["category", "current", "varies_by_type", "candidates"],
                "properties": {
                    "category": category,
                    "current": {"type": ["string", "null"], "description": "Desktop ID, or null if unset or split across types. An ID absent from candidates is not installed, or is installed and not offered for this category."},
                    "current_name": {"type": "string", "description": "Name of the current app when it is installed and not among the candidates, such as one hidden from the launcher."},
                    "varies_by_type": {"type": "boolean"},
                    "candidates": {"type": "array", "items": {
                        "type": "object", "additionalProperties": false, "required": ["id", "name"],
                        "properties": {"id": {"type": "string"}, "name": {"type": "string"}}
                    }}
                }
            }}}
        }),
    }
}
