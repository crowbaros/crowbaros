// SPDX-License-Identifier: MIT
//! Machine-readable action catalog served by `crowbar describe`.

use crate::appearance::{Theme, Wallpaper};
use crate::input::{
    MAX_LAYOUT_LEN, POINTER_SPEED_MAX, POINTER_SPEED_MIN, REPEAT_DELAY_MAX, REPEAT_DELAY_MIN, REPEAT_RATE_MAX,
    REPEAT_RATE_MIN,
};
use crate::power::{LOCK_AFTER_MAX_SECS, SUSPEND_AFTER_MAX_SECS};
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
    AppsList,
    AppsStart,
    InputGet,
    InputSet,
    PowerGet,
    PowerSet,
    PowerRestart,
    PowerOff,
    PowerSleep,
    SnapshotsList,
    SnapshotsCreate,
    SnapshotsRestore,
    SoftwareInstall,
    SoftwareRemove,
    SoftwareUpdate,
}

impl ActionId {
    /// Number of actions in [`ActionId`]; kept equal to the highest [`Self::index`] + 1.
    pub const COUNT: usize = 17;

    /// Every action offered by this crate, in canonical display order.
    pub const ALL: &'static [Self] = &[
        Self::AppearanceGet,
        Self::AppearanceSet,
        Self::AppsList,
        Self::AppsStart,
        Self::InputGet,
        Self::InputSet,
        Self::PowerGet,
        Self::PowerSet,
        Self::PowerRestart,
        Self::PowerOff,
        Self::PowerSleep,
        Self::SnapshotsList,
        Self::SnapshotsCreate,
        Self::SnapshotsRestore,
        Self::SoftwareInstall,
        Self::SoftwareRemove,
        Self::SoftwareUpdate,
    ];

    /// Exhaustive 0-based index for compile-time coverage checks against [`Self::ALL`].
    pub const fn index(self) -> usize {
        match self {
            Self::AppearanceGet => 0,
            Self::AppearanceSet => 1,
            Self::AppsList => 2,
            Self::AppsStart => 3,
            Self::InputGet => 4,
            Self::InputSet => 5,
            Self::PowerGet => 6,
            Self::PowerSet => 7,
            Self::PowerRestart => 8,
            Self::PowerOff => 9,
            Self::PowerSleep => 10,
            Self::SnapshotsList => 11,
            Self::SnapshotsCreate => 12,
            Self::SnapshotsRestore => 13,
            Self::SoftwareInstall => 14,
            Self::SoftwareRemove => 15,
            Self::SoftwareUpdate => 16,
        }
    }

    pub const fn thing(self) -> &'static str {
        match self {
            Self::AppearanceGet | Self::AppearanceSet => "appearance",
            Self::AppsList | Self::AppsStart => "apps",
            Self::InputGet | Self::InputSet => "input",
            Self::PowerGet | Self::PowerSet | Self::PowerRestart | Self::PowerOff | Self::PowerSleep => "power",
            Self::SnapshotsList | Self::SnapshotsCreate | Self::SnapshotsRestore => "snapshots",
            Self::SoftwareInstall | Self::SoftwareRemove | Self::SoftwareUpdate => "software",
        }
    }

    pub const fn act(self) -> &'static str {
        match self {
            Self::AppearanceGet | Self::InputGet | Self::PowerGet => "get",
            Self::AppearanceSet | Self::InputSet | Self::PowerSet => "set",
            Self::AppsList | Self::SnapshotsList => "list",
            Self::AppsStart => "start",
            Self::PowerRestart => "restart",
            Self::PowerOff => "off",
            Self::PowerSleep => "sleep",
            Self::SnapshotsCreate => "create",
            Self::SnapshotsRestore => "restore",
            Self::SoftwareInstall => "install",
            Self::SoftwareRemove => "remove",
            Self::SoftwareUpdate => "update",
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

fn input_output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "layout": {
                "type": "string",
                "minLength": 1,
                "maxLength": MAX_LAYOUT_LEN,
                "pattern": "^[a-z0-9_-]+$",
                "description": "Active XKB keyboard layout code (for example 'us', 'gb', 'de', 'fr', 'es', 'ca', 'se', 'jp')."
            },
            "repeat_rate": {
                "type": "integer",
                "minimum": REPEAT_RATE_MIN,
                "maximum": REPEAT_RATE_MAX,
                "description": "Key repeat rate in keys per second."
            },
            "repeat_delay": {
                "type": "integer",
                "minimum": REPEAT_DELAY_MIN,
                "maximum": REPEAT_DELAY_MAX,
                "description": "Delay before key repeat starts, in milliseconds."
            },
            "pointer_speed": {
                "type": "integer",
                "minimum": POINTER_SPEED_MIN,
                "maximum": POINTER_SPEED_MAX,
                "description": "Pointer speed offset from -10 (slowest) to 10 (fastest)."
            },
            "natural_scroll": {
                "type": "boolean",
                "description": "Whether scrolling tracks finger movement instead of scrollbar direction."
            },
            "live": {
                "type": "boolean",
                "description": "Whether these values were read from or applied live to Fulcrum's settings bridge."
            }
        },
        "required": ["layout", "repeat_rate", "repeat_delay", "pointer_speed", "natural_scroll", "live"],
        "additionalProperties": false
    })
}

fn power_output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "lock_after_secs": {
                "type": "integer",
                "minimum": 0,
                "maximum": LOCK_AFTER_MAX_SECS,
                "description": "Seconds of inactivity before locking the desktop (0 disables automatic lock)."
            },
            "suspend_after_secs": {
                "type": "integer",
                "minimum": 0,
                "maximum": SUSPEND_AFTER_MAX_SECS,
                "description": "Seconds of inactivity before suspending the machine (0 disables automatic suspend)."
            },
            "live": {
                "type": "boolean",
                "description": "Whether these timers were read from or applied live to Fulcrum's settings bridge."
            }
        },
        "required": ["lock_after_secs", "suspend_after_secs", "live"],
        "additionalProperties": false
    })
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
        ActionId::AppsList => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "List desktop applications that can be started.".to_string(),
            description: "List startable desktop applications from system launcher entries and the person's own entries in ~/.local/share/applications, with each app's desktop entry ID, localized name, description, and the MIME types and URI schemes it opens.".to_string(),
            mutates: false,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "apps": {
                        "type": "array",
                        "description": "Startable desktop applications, sorted by name.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": {
                                    "type": "string",
                                    "description": "Desktop entry ID (for example 'foot.desktop' or 'com.crowbaros.Editor.desktop')."
                                },
                                "name": {
                                    "type": "string",
                                    "description": "Localized application display name."
                                },
                                "description": {
                                    "type": "string",
                                    "description": "Localized application description or comment (empty if none)."
                                },
                                "mime_types": {
                                    "type": "array",
                                    "items": { "type": "string" },
                                    "description": "MIME types and URI schemes (such as 'text/plain' or 'x-scheme-handler/https') the application declares it can open."
                                }
                            },
                            "required": ["id", "name", "description", "mime_types"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["apps"],
                "additionalProperties": false
            }),
        },
        ActionId::AppsStart => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Start an installed desktop application by its ID.".to_string(),
            description: "Start a desktop application by its launcher entry ID (from 'apps list') through Base's launcher service so it runs as the person's app outside any thread's control group. Optionally pass local file paths or a link (URI) to open.".to_string(),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "id": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Desktop entry ID from 'apps list' (for example 'foot.desktop' or 'com.crowbaros.Editor.desktop')."
                    },
                    "files": {
                        "type": "array",
                        "items": { "type": "string", "minLength": 1 },
                        "maxItems": crate::apps::MAX_START_ARGS,
                        "description": "Optional list of file paths to open in the app (cannot be combined with 'link')."
                    },
                    "link": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Optional URI link to open in the app, such as 'https://example.org' (cannot be combined with 'files')."
                    }
                },
                "required": ["id"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "id": {
                        "type": "string",
                        "description": "Desktop entry ID of the started application."
                    },
                    "name": {
                        "type": "string",
                        "description": "Display name of the started application."
                    },
                    "started": {
                        "type": "boolean",
                        "description": "Always true when Base's launcher service accepted and started the application."
                    }
                },
                "required": ["id", "name", "started"],
                "additionalProperties": false
            }),
        },
        ActionId::InputGet => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Read the person's keyboard and pointer settings.".to_string(),
            description: "Read the person's current keyboard layout, key repeat rate and delay, pointer speed, and natural scrolling setting, live from Fulcrum's settings bridge when available or from input.json.".to_string(),
            mutates: false,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
            output_schema: input_output_schema(),
        },
        ActionId::InputSet => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Change the person's keyboard and pointer settings.".to_string(),
            description: "Change one or more input settings (layout, repeat_rate, repeat_delay, pointer_speed, natural_scroll). Unspecified fields keep their current values. Applies live through Fulcrum's settings bridge when available and saves input.json atomically.".to_string(),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "layout": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": MAX_LAYOUT_LEN,
                        "pattern": "^[a-z0-9_-]+$",
                        "description": "XKB keyboard layout code (for example 'us', 'gb', 'de', 'fr', 'es', 'ca', 'se', 'jp')."
                    },
                    "repeat_rate": {
                        "type": "integer",
                        "minimum": REPEAT_RATE_MIN,
                        "maximum": REPEAT_RATE_MAX,
                        "description": "Key repeat rate in keys per second (10 to 80)."
                    },
                    "repeat_delay": {
                        "type": "integer",
                        "minimum": REPEAT_DELAY_MIN,
                        "maximum": REPEAT_DELAY_MAX,
                        "description": "Delay before key repeat starts, in milliseconds (150 to 1000)."
                    },
                    "pointer_speed": {
                        "type": "integer",
                        "minimum": POINTER_SPEED_MIN,
                        "maximum": POINTER_SPEED_MAX,
                        "description": "Pointer speed offset (-10 to 10)."
                    },
                    "natural_scroll": {
                        "type": "boolean",
                        "description": "Enable or disable natural scrolling."
                    }
                },
                "minProperties": 1,
                "additionalProperties": false
            }),
            output_schema: input_output_schema(),
        },
        ActionId::PowerGet => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Read the person's idle lock and suspend timers.".to_string(),
            description: "Read when the desktop automatically locks and when the machine automatically suspends on inactivity, live from Fulcrum's settings bridge when available or from power.json.".to_string(),
            mutates: false,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
            output_schema: power_output_schema(),
        },
        ActionId::PowerSet => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Change the person's idle lock and suspend timers.".to_string(),
            description: "Change when the desktop automatically locks (lock_after_secs, 0 to 7200) and/or when the machine automatically suspends (suspend_after_secs, 0 to 14400). Use 0 to disable a timer. Applies live through Fulcrum's settings bridge when available and saves power.json atomically.".to_string(),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "lock_after_secs": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": LOCK_AFTER_MAX_SECS,
                        "description": "Seconds of inactivity before locking the desktop (0 to 7200; 0 disables)."
                    },
                    "suspend_after_secs": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": SUSPEND_AFTER_MAX_SECS,
                        "description": "Seconds of inactivity before suspending the machine (0 to 14400; 0 disables)."
                    }
                },
                "minProperties": 1,
                "additionalProperties": false
            }),
            output_schema: power_output_schema(),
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
        ActionId::PowerRestart | ActionId::PowerOff | ActionId::PowerSleep => {
            let (summary, description) = match id {
                ActionId::PowerRestart => (
                    "Restart the machine.",
                    "Restart the machine now (/usr/bin/reboot) via Base's root helper behind Fulcrum's ask. Apps close without saving.",
                ),
                ActionId::PowerOff => (
                    "Power off the machine.",
                    "Power off the machine now (/usr/bin/poweroff) via Base's root helper behind Fulcrum's ask. Apps close without saving.",
                ),
                _ => (
                    "Lock the desktop and sleep the machine.",
                    "Lock the desktop and suspend the machine (/usr/bin/zzz) via Base's root helper behind Fulcrum's ask. Returns when the machine wakes.",
                ),
            };
            ActionDescriptor {
                thing: id.thing().to_string(),
                act: id.act().to_string(),
                summary: summary.to_string(),
                description: description.to_string(),
                mutates: true,
                needs_root: true,
                input_schema: json!({
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }),
                output_schema: json!({
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["restart", "off", "sleep"] },
                        "exit_code": { "type": "integer" }
                    },
                    "required": ["action", "exit_code"],
                    "additionalProperties": false
                }),
            }
        }
        ActionId::SnapshotsCreate | ActionId::SnapshotsRestore => {
            let (summary, description) = if id == ActionId::SnapshotsCreate {
                (
                    "Make a read-only system snapshot.",
                    "Make a read-only Btrfs snapshot of the system files, named by its label, via Base's root helper behind Fulcrum's ask. The person's home is not in it.",
                )
            } else {
                (
                    "Restore the system from a snapshot at the next boot.",
                    "Stage a read-only system snapshot so the system files return to it at the next boot, via Base's root helper behind Fulcrum's ask. The person's home stays as it is.",
                )
            };
            ActionDescriptor {
                thing: id.thing().to_string(),
                act: id.act().to_string(),
                summary: summary.to_string(),
                description: description.to_string(),
                mutates: true,
                needs_root: true,
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "label": {
                            "type": "string",
                            "minLength": 1,
                            "maxLength": 48,
                            "pattern": "^[A-Za-z0-9][A-Za-z0-9_-]*$",
                            "description": "The snapshot's label: letters, digits, hyphens, or underscores, starting with a letter or digit."
                        }
                    },
                    "required": ["label"],
                    "additionalProperties": false
                }),
                output_schema: json!({
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["create", "restore"] },
                        "label": { "type": "string" }
                    },
                    "required": ["action", "label"],
                    "additionalProperties": false
                }),
            }
        }
        ActionId::SoftwareInstall => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Install one or more Void packages.".to_string(),
            description: "Install one or more Void Linux packages via Base's root helper behind Fulcrum's ask, with no password and no terminal.".to_string(),
            mutates: true,
            needs_root: true,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "packages": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 64,
                        "items": { "type": "string" },
                        "description": "Void XBPS package names (or name-version identifiers) to install."
                    },
                    "sync": {
                        "type": "boolean",
                        "description": "Optional override for syncing remote XBPS indexes (-S). Defaults to syncing only when local indexes are missing."
                    }
                },
                "required": ["packages"],
                "additionalProperties": false
            }),
            output_schema: software_result_schema(),
        },
        ActionId::SoftwareRemove => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Remove one or more Void packages.".to_string(),
            description: "Remove one or more Void Linux packages recursively (xbps-remove -R) via Base's root helper behind Fulcrum's ask, with no password and no terminal.".to_string(),
            mutates: true,
            needs_root: true,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "packages": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 64,
                        "items": { "type": "string" },
                        "description": "Void XBPS package names to remove."
                    }
                },
                "required": ["packages"],
                "additionalProperties": false
            }),
            output_schema: software_result_schema(),
        },
        ActionId::SoftwareUpdate => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Apply available Void system updates.".to_string(),
            description: "Synchronize repositories and apply available Void Linux updates (xbps-install -Su) via Base's root helper behind Fulcrum's ask.".to_string(),
            mutates: true,
            needs_root: true,
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
            output_schema: software_result_schema(),
        },
    }
}

fn software_result_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "action": { "type": "string" },
            "packages": {
                "type": "array",
                "items": { "type": "string" }
            },
            "exit_code": { "type": "integer" }
        },
        "required": ["action", "exit_code"],
        "additionalProperties": false
    })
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

        let apps_list = descriptor_for(ActionId::AppsList);
        assert!(!apps_list.mutates);
        assert!(!apps_list.needs_root);

        let apps_start = descriptor_for(ActionId::AppsStart);
        assert!(apps_start.mutates);
        assert!(!apps_start.needs_root);

        let input_get = descriptor_for(ActionId::InputGet);
        assert!(!input_get.mutates);
        assert!(!input_get.needs_root);

        let input_set = descriptor_for(ActionId::InputSet);
        assert!(input_set.mutates);
        assert!(!input_set.needs_root);

        let power_get = descriptor_for(ActionId::PowerGet);
        assert!(!power_get.mutates);
        assert!(!power_get.needs_root);

        let power_set = descriptor_for(ActionId::PowerSet);
        assert!(power_set.mutates);
        assert!(!power_set.needs_root);

        let list = descriptor_for(ActionId::SnapshotsList);
        assert!(!list.mutates);
        assert!(list.needs_root);

        for id in [
            ActionId::SoftwareInstall,
            ActionId::SoftwareRemove,
            ActionId::SoftwareUpdate,
            ActionId::PowerRestart,
            ActionId::PowerOff,
            ActionId::PowerSleep,
            ActionId::SnapshotsCreate,
            ActionId::SnapshotsRestore,
        ] {
            let desc = descriptor_for(id);
            assert!(desc.mutates);
            assert!(desc.needs_root);
        }
    }
}
