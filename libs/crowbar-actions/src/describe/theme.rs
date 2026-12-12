// SPDX-License-Identifier: MIT

use super::{ActionDescriptor, ActionId};
use crowbar_theme::validation::{BUNDLE_SCHEMA_VERSION, LEGACY_BUNDLE_SCHEMA_VERSION};
use serde_json::json;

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
