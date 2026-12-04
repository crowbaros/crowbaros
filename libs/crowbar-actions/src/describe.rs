// SPDX-License-Identifier: MIT
//! Machine-readable action catalog served by `crowbar describe`.

use crate::appearance::{Theme, Wallpaper};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Version of the `crowbar describe` JSON document schema.
pub const DESCRIPTION_SCHEMA_VERSION: u32 = 1;

/// Exhaustive registry of every OS action offered by `crowbar-actions`.
///
/// Every variant here must have an index in [`Self::index`], an entry in
/// [`Self::ALL`], a descriptor in [`descriptor_for`], and a handler in
/// [`crate::dispatch`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActionId {
    AppearanceGet,
    AppearanceSet,
    SnapshotsList,
}

impl ActionId {
    /// Number of actions in [`ActionId`]; kept equal to the highest [`Self::index`] + 1.
    pub const COUNT: usize = 3;

    /// Every action offered by this crate, in canonical display order.
    pub const ALL: &'static [Self] = &[Self::AppearanceGet, Self::AppearanceSet, Self::SnapshotsList];

    /// Exhaustive 0-based index for compile-time coverage checks against [`Self::ALL`].
    pub const fn index(self) -> usize {
        match self {
            Self::AppearanceGet => 0,
            Self::AppearanceSet => 1,
            Self::SnapshotsList => 2,
        }
    }

    pub const fn thing(self) -> &'static str {
        match self {
            Self::AppearanceGet | Self::AppearanceSet => "appearance",
            Self::SnapshotsList => "snapshots",
        }
    }

    pub const fn act(self) -> &'static str {
        match self {
            Self::AppearanceGet => "get",
            Self::AppearanceSet => "set",
            Self::SnapshotsList => "list",
        }
    }

    pub fn from_parts(thing: &str, act: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|id| id.thing() == thing && id.act() == act)
    }
}

/// Description of one OS action, with its two-word name, mutation/privilege
/// metadata, and JSON Schemas for its typed arguments and typed answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActionDescriptor {
    pub thing: String,
    pub act: String,
    pub summary: String,
    pub description: String,
    pub mutates: bool,
    pub needs_root: bool,
    pub input_schema: Value,
    pub output_schema: Value,
}

/// Top-level document printed by `crowbar describe`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CatalogDescription {
    pub schema_version: u32,
    pub actions: Vec<ActionDescriptor>,
}

fn theme_slugs() -> Vec<&'static str> {
    Theme::ALL.iter().copied().map(Theme::slug).collect()
}

fn wallpaper_slugs() -> Vec<&'static str> {
    Wallpaper::ALL.iter().copied().map(Wallpaper::slug).collect()
}

fn appearance_output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "theme": {
                "type": "string",
                "enum": theme_slugs(),
                "description": "Active CrowbarOS appearance theme."
            },
            "wallpaper": {
                "type": "string",
                "enum": wallpaper_slugs(),
                "description": "Selected built-in wallpaper."
            },
            "studio": {
                "type": "boolean",
                "description": "Whether Studio Mode neutral grays are enabled."
            },
            "reduced_motion": {
                "type": "boolean",
                "description": "Whether reduced motion is preferred."
            },
            "custom_wallpaper": {
                "type": "boolean",
                "description": "Whether a custom wallpaper override file is currently active."
            }
        },
        "required": ["theme", "wallpaper", "studio", "reduced_motion", "custom_wallpaper"],
        "additionalProperties": false
    })
}

fn appearance_set_output_schema() -> Value {
    let mut schema = appearance_output_schema();
    if let Some(props) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        props.insert(
            "warnings".to_string(),
            json!({
                "type": "array",
                "items": { "type": "string" },
                "description": "Non-fatal post-commit warnings (present only if a follow-up step such as theme file sync or custom wallpaper removal failed after preferences were saved)."
            }),
        );
    }
    schema
}

/// Returns the descriptor for a single [`ActionId`].
pub fn descriptor_for(id: ActionId) -> ActionDescriptor {
    match id {
        ActionId::AppearanceGet => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Read the person's desktop appearance settings.".to_string(),
            description: "Read the person's current desktop appearance: theme (dark, light, warm-paper), built-in wallpaper (signal-feather, nightwatch, quiet-signal), Studio Mode, reduced motion preference, and whether a custom wallpaper override is active.".to_string(),
            mutates: false,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
            output_schema: appearance_output_schema(),
        },
        ActionId::AppearanceSet => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Change the person's desktop appearance settings.".to_string(),
            description: "Change one or more desktop appearance settings (theme, wallpaper, studio, reduced_motion). Unspecified fields keep their saved values. Explicitly setting wallpaper clears any custom wallpaper override. Saves atomically and updates the theme store (current-theme.json, foot, GTK) and appearance.json together.".to_string(),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "theme": {
                        "type": "string",
                        "enum": theme_slugs(),
                        "description": "Desktop theme: 'dark', 'light', or 'warm-paper'."
                    },
                    "wallpaper": {
                        "type": "string",
                        "enum": wallpaper_slugs(),
                        "description": "Built-in wallpaper: 'signal-feather', 'nightwatch', or 'quiet-signal'. Explicitly setting this clears any custom wallpaper override."
                    },
                    "studio": {
                        "type": "boolean",
                        "description": "Enable or disable Studio Mode neutral grays."
                    },
                    "reduced_motion": {
                        "type": "boolean",
                        "description": "Enable or disable the reduced motion preference."
                    }
                },
                "minProperties": 1,
                "additionalProperties": false
            }),
            output_schema: appearance_set_output_schema(),
        },
        ActionId::SnapshotsList => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "List read-only system snapshots.".to_string(),
            description: "List read-only Btrfs system snapshots and any rollback staged for the next boot through Base's root helper, with no password and no ask.".to_string(),
            mutates: false,
            needs_root: true,
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "snapshots": {
                        "type": "array",
                        "description": "Read-only system snapshots, newest first.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "label": {
                                    "type": "string",
                                    "description": "Snapshot label."
                                },
                                "created": {
                                    "type": "string",
                                    "description": "Btrfs snapshot creation timestamp."
                                },
                                "exclusive_bytes": {
                                    "type": ["integer", "null"],
                                    "minimum": 0,
                                    "description": "Bytes charged exclusively to this snapshot, or null while Btrfs quota counters are unavailable."
                                }
                            },
                            "required": ["label", "created", "exclusive_bytes"],
                            "additionalProperties": false
                        }
                    },
                    "pending": {
                        "type": ["string", "null"],
                        "description": "Snapshot label staged for restore on the next boot, or null if none is staged."
                    }
                },
                "required": ["snapshots", "pending"],
                "additionalProperties": false
            }),
        },
    }
}

/// Returns the full machine-readable catalog for `crowbar describe`.
pub fn describe() -> CatalogDescription {
    CatalogDescription {
        schema_version: DESCRIPTION_SCHEMA_VERSION,
        actions: ActionId::ALL.iter().copied().map(descriptor_for).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_action_id_is_described_with_valid_two_word_name_and_schemas() {
        assert_eq!(
            ActionId::ALL.len(),
            ActionId::COUNT,
            "ActionId::ALL length must match ActionId::COUNT"
        );
        for (expected_idx, id) in ActionId::ALL.iter().copied().enumerate() {
            assert_eq!(
                id.index(),
                expected_idx,
                "ActionId::ALL[{expected_idx}] has mismatched index {}",
                id.index()
            );
        }

        let catalog = describe();
        assert_eq!(catalog.schema_version, DESCRIPTION_SCHEMA_VERSION);
        assert_eq!(catalog.actions.len(), ActionId::ALL.len());

        let mut seen = HashSet::new();
        for id in ActionId::ALL {
            let desc = catalog
                .actions
                .iter()
                .find(|a| a.thing == id.thing() && a.act == id.act())
                .unwrap_or_else(|| panic!("Action {} {} missing from describe()", id.thing(), id.act()));
            assert!(
                seen.insert((desc.thing.clone(), desc.act.clone())),
                "Duplicate action {} {}",
                desc.thing,
                desc.act
            );
            assert!(!desc.thing.is_empty() && !desc.thing.contains(' '));
            assert!(!desc.act.is_empty() && !desc.act.contains(' '));
            assert!(!desc.summary.is_empty());
            assert!(!desc.description.is_empty());
            assert_eq!(desc.input_schema["type"], "object");
            assert_eq!(desc.output_schema["type"], "object");
            assert_eq!(ActionId::from_parts(&desc.thing, &desc.act), Some(*id));
        }
    }

    #[test]
    fn appearance_and_snapshots_metadata_flags_read_vs_write_and_root() {
        let get = descriptor_for(ActionId::AppearanceGet);
        assert!(!get.mutates);
        assert!(!get.needs_root);

        let set = descriptor_for(ActionId::AppearanceSet);
        assert!(set.mutates);
        assert!(!set.needs_root);

        let list = descriptor_for(ActionId::SnapshotsList);
        assert!(!list.mutates);
        assert!(list.needs_root);
    }
}
