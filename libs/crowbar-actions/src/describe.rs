// SPDX-License-Identifier: MIT
//! Machine-readable action catalog served by `crowbar describe`.

use crate::appearance::{Theme, Wallpaper};
use crate::input::{
    MAX_LAYOUT_LEN, POINTER_SPEED_MAX, POINTER_SPEED_MIN, REPEAT_DELAY_MAX, REPEAT_DELAY_MIN, REPEAT_RATE_MAX,
    REPEAT_RATE_MIN,
};
use crate::power::{LOCK_AFTER_MAX_SECS, SUSPEND_AFTER_MAX_SECS};
use crate::software::{MAX_QUERY_CHARS, MAX_SEARCH_LIMIT};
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
    SoftwareSearch,
    SoftwareShow,
    SoftwareInstall,
    SoftwareRemove,
    SoftwareUpdate,
    WindowsList,
    WorkspacesShow,
    WindowsMove,
    WindowsFocus,
    WindowsClose,
    ServicesList,
    ServicesShow,
    ServicesStart,
    ServicesStop,
    ServicesRestart,
    VendorAppsList,
    VendorAppsShow,
    VendorAppsSave,
    VendorAppsInstall,
    VendorAppsRemove,
    VendorAppsUpdate,
}

impl ActionId {
    /// Number of actions in [`ActionId`]; kept equal to the highest [`Self::index`] + 1.
    pub const COUNT: usize = 35;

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
        Self::SoftwareSearch,
        Self::SoftwareShow,
        Self::SoftwareInstall,
        Self::SoftwareRemove,
        Self::SoftwareUpdate,
        Self::WindowsList,
        Self::WorkspacesShow,
        Self::WindowsMove,
        Self::WindowsFocus,
        Self::WindowsClose,
        Self::ServicesList,
        Self::ServicesShow,
        Self::ServicesStart,
        Self::ServicesStop,
        Self::ServicesRestart,
        Self::VendorAppsList,
        Self::VendorAppsShow,
        Self::VendorAppsSave,
        Self::VendorAppsInstall,
        Self::VendorAppsRemove,
        Self::VendorAppsUpdate,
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
            Self::SoftwareSearch => 14,
            Self::SoftwareShow => 15,
            Self::SoftwareInstall => 16,
            Self::SoftwareRemove => 17,
            Self::SoftwareUpdate => 18,
            Self::WindowsList => 19,
            Self::WorkspacesShow => 20,
            Self::WindowsMove => 21,
            Self::WindowsFocus => 22,
            Self::WindowsClose => 23,
            Self::ServicesList => 24,
            Self::ServicesShow => 25,
            Self::ServicesStart => 26,
            Self::ServicesStop => 27,
            Self::ServicesRestart => 28,
            Self::VendorAppsList => 29,
            Self::VendorAppsShow => 30,
            Self::VendorAppsSave => 31,
            Self::VendorAppsInstall => 32,
            Self::VendorAppsRemove => 33,
            Self::VendorAppsUpdate => 34,
        }
    }

    pub const fn thing(self) -> &'static str {
        match self {
            Self::AppearanceGet | Self::AppearanceSet => "appearance",
            Self::AppsList | Self::AppsStart => "apps",
            Self::InputGet | Self::InputSet => "input",
            Self::PowerGet | Self::PowerSet | Self::PowerRestart | Self::PowerOff | Self::PowerSleep => "power",
            Self::SnapshotsList | Self::SnapshotsCreate | Self::SnapshotsRestore => "snapshots",
            Self::SoftwareSearch
            | Self::SoftwareShow
            | Self::SoftwareInstall
            | Self::SoftwareRemove
            | Self::SoftwareUpdate => "software",
            Self::WindowsList | Self::WindowsMove | Self::WindowsFocus | Self::WindowsClose => "windows",
            Self::WorkspacesShow => "workspaces",
            Self::ServicesList
            | Self::ServicesShow
            | Self::ServicesStart
            | Self::ServicesStop
            | Self::ServicesRestart => "services",
            Self::VendorAppsList
            | Self::VendorAppsShow
            | Self::VendorAppsSave
            | Self::VendorAppsInstall
            | Self::VendorAppsRemove
            | Self::VendorAppsUpdate => "vendor-apps",
        }
    }

    pub const fn act(self) -> &'static str {
        match self {
            Self::AppearanceGet | Self::InputGet | Self::PowerGet => "get",
            Self::AppearanceSet | Self::InputSet | Self::PowerSet => "set",
            Self::AppsList | Self::SnapshotsList | Self::WindowsList | Self::ServicesList | Self::VendorAppsList => {
                "list"
            }
            Self::AppsStart | Self::ServicesStart => "start",
            Self::ServicesStop => "stop",
            Self::PowerRestart | Self::ServicesRestart => "restart",
            Self::PowerOff => "off",
            Self::PowerSleep => "sleep",
            Self::SnapshotsCreate => "create",
            Self::SnapshotsRestore => "restore",
            Self::SoftwareSearch => "search",
            Self::SoftwareShow | Self::WorkspacesShow | Self::ServicesShow | Self::VendorAppsShow => "show",
            Self::VendorAppsSave => "save",
            Self::SoftwareInstall | Self::VendorAppsInstall => "install",
            Self::SoftwareRemove | Self::VendorAppsRemove => "remove",
            Self::SoftwareUpdate | Self::VendorAppsUpdate => "update",
            Self::WindowsMove => "move",
            Self::WindowsFocus => "focus",
            Self::WindowsClose => "close",
        }
    }

    pub fn from_parts(thing: &str, act: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|id| id.thing() == thing && id.act() == act)
    }
}

const _: () = {
    assert!(ActionId::ALL.len() == ActionId::COUNT);
    let mut i = 0;
    while i < ActionId::COUNT {
        assert!(ActionId::ALL[i].index() == i);
        i += 1;
    }
};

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

impl ActionDescriptor {
    /// The input fields that may hold a secret, such as a passphrase: those
    /// whose schema says `"writeOnly": true`. The person's interface never
    /// draws them back.
    pub fn secret_inputs(&self) -> Vec<&str> {
        self.input_schema
            .get("properties")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter(|(_, schema)| schema.get("writeOnly").and_then(Value::as_bool) == Some(true))
            .map(|(name, _)| name.as_str())
            .collect()
    }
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
            description: "Start a desktop application by its launcher entry ID (from 'apps list'). Optionally pass local file paths or a link (URI) to open. Called by a thread, it starts the thread's own app: its windows open in the thread's Agent's workspace, where the thread uses them with no share, and never take the person's keyboard. Pass 'for': 'person' to start it as the person's app on their workspace, for the person to use, through Base's launcher service and outside the thread's control group; its window still never takes the person's keyboard while they type. Called by the person, it always starts the person's app.".to_string(),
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
                    },
                    "for": {
                        "type": "string",
                        "enum": ["agent", "person"],
                        "description": "Whose app to start. 'agent' (a thread's default) starts it in the calling thread's Agent's workspace, to work in. 'person' starts it on the person's workspace, for the person to use. Only a thread may pass 'agent'."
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
                        "description": "Always true when the application was started."
                    },
                    "for": {
                        "type": "string",
                        "enum": ["agent", "person"],
                        "description": "Whose app was started: 'agent', in the calling thread's Agent's workspace, or 'person', on the person's workspace."
                    }
                },
                "required": ["id", "name", "started", "for"],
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
        ActionId::SoftwareSearch => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Search Void packages by name or description.".to_string(),
            description: "Search Void Linux repositories for packages matching a name or description, returning each match's version, summary, and installed version if installed. Runs as the person with no root and no ask. For programs Void does not carry (such as antigravity-cli, claude-code, codex, google-chrome, or t3-code), check vendor-apps list or create a recipe with vendor-apps save.".to_string(),
            mutates: false,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "maxLength": MAX_QUERY_CHARS,
                        "description": "Package name or description substring to match against Void packages (empty string lists available packages up to limit)."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_SEARCH_LIMIT,
                        "description": "Maximum number of matches to return (defaults to 200, up to 500)."
                    }
                },
                "required": ["query"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "packages": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": { "type": "string" },
                                "version": { "type": "string" },
                                "description": { "type": "string" },
                                "installed": { "type": "boolean" },
                                "installed_version": { "type": ["string", "null"] }
                            },
                            "required": ["name", "version", "description", "installed", "installed_version"],
                            "additionalProperties": false
                        }
                    },
                    "total": { "type": "integer", "minimum": 0 },
                    "truncated": { "type": "boolean" }
                },
                "required": ["query", "packages", "total", "truncated"],
                "additionalProperties": false
            }),
        },
        ActionId::SoftwareShow => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Show details and installed status for a Void package.".to_string(),
            description: "Show a Void Linux package's repository version, description, installed and download sizes, license, and whether and what version is installed. Runs as the person with no root and no ask.".to_string(),
            mutates: false,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "package": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 128,
                        "pattern": "^[A-Za-z0-9][A-Za-z0-9._+~-]*$",
                        "description": "Void XBPS package name (or name-version identifier) to inspect."
                    }
                },
                "required": ["package"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "version": { "type": "string" },
                    "description": { "type": "string" },
                    "installed": { "type": "boolean" },
                    "installed_version": { "type": ["string", "null"] },
                    "installed_size": { "type": ["string", "null"] },
                    "download_size": { "type": ["string", "null"] },
                    "license": { "type": ["string", "null"] },
                    "homepage": { "type": ["string", "null"] },
                    "repository": { "type": ["string", "null"] },
                    "architecture": { "type": ["string", "null"] }
                },
                "required": [
                    "name",
                    "version",
                    "description",
                    "installed",
                    "installed_version",
                    "installed_size",
                    "download_size",
                    "license",
                    "homepage",
                    "repository",
                    "architecture"
                ],
                "additionalProperties": false
            }),
        },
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
        ActionId::ServicesList => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "List Base's services and what each is doing.".to_string(),
            description: format!(
                "List every runit service enabled in /var/service, with its state, process, and how long it has been in that state, as Base last published them (every five seconds). Needs no root and no ask. A report older than 20 seconds is refused as unavailable. {}",
                kept_up_note()
            ),
            mutates: false,
            needs_root: false,
            input_schema: empty_input_schema(),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "services": { "type": "array", "items": service_schema() },
                    "report_age_secs": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "How many seconds ago Base wrote the report."
                    }
                },
                "required": ["services", "report_age_secs"],
                "additionalProperties": false
            }),
        },
        ActionId::ServicesShow => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Show what one service is doing.".to_string(),
            description: "Show one runit service's state, process, and how long it has been in that state, as Base last published them. Needs no root and no ask. A service that is not enabled is invalid input.".to_string(),
            mutates: false,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 255,
                        "description": "The service's name, as services list gives it."
                    }
                },
                "required": ["name"],
                "additionalProperties": false
            }),
            output_schema: service_schema(),
        },
        ActionId::ServicesStart | ActionId::ServicesStop | ActionId::ServicesRestart => {
            let (summary, what) = match id {
                ActionId::ServicesStart => ("Start a service.", "Start a runit service (sv start)"),
                ActionId::ServicesStop => (
                    "Stop a service.",
                    "Stop a runit service (sv stop) until it is started again or the machine restarts",
                ),
                _ => ("Restart a service.", "Stop a runit service and start it again (sv restart)"),
            };
            ActionDescriptor {
                thing: id.thing().to_string(),
                act: id.act().to_string(),
                summary: summary.to_string(),
                description: format!(
                    "{what} via Base's root helper behind Fulcrum's ask, with no password and no terminal. Fails if the service does not reach its new state within seven seconds, and sv is ended if it runs past 30 seconds; runit goes on trying either way, so services show says where it got. {}",
                    kept_up_note()
                ),
                mutates: true,
                needs_root: true,
                input_schema: service_name_input_schema("The service's name, as services list gives it."),
                output_schema: json!({
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["start", "stop", "restart"] },
                        "service": { "type": "string" },
                        "exit_code": { "type": "integer" }
                    },
                    "required": ["action", "service", "exit_code"],
                    "additionalProperties": false
                }),
            }
        }
        ActionId::WindowsList => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "List the person's windows and the workspace that shows.".to_string(),
            description: format!("List every window on the desktop with its ID, app, title, workspace, and display, and whether it has the person's keyboard, as the desktop context gives them, and the workspace that shows. It never gives what a window holds. {WINDOWS_DOOR_NOTE}"),
            mutates: false,
            needs_root: false,
            input_schema: empty_input_schema(),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "workspace": workspace_schema("The workspace that shows, from 1 to 9."),
                    "windows": {
                        "type": "array",
                        "description": "Every window the actions may reach. The shell's bar, the Agent's surface, asks, and the lock screen are never listed.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": window_id_schema("The window's ID."),
                                "app_id": {
                                    "type": "string",
                                    "description": "The app's ID (for example 'foot' or 'com.crowbaros.Editor'), empty when the app gave none."
                                },
                                "title": {
                                    "type": "string",
                                    "description": "The window's title."
                                },
                                "workspace": workspace_schema("The workspace the window is on."),
                                "display": {
                                    "type": ["string", "null"],
                                    "description": "The display the window is on (for example 'HDMI-A-1'), or null when it is on none."
                                },
                                "focused": {
                                    "type": "boolean",
                                    "description": "Whether the window has the person's keyboard."
                                }
                            },
                            "required": ["id", "app_id", "title", "workspace", "display", "focused"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["workspace", "windows"],
                "additionalProperties": false
            }),
        },
        ActionId::WorkspacesShow => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Show one of the person's workspaces.".to_string(),
            description: format!("Show a workspace, from 1 to 9. Showing another workspace takes the keyboard from the window that had it. {WINDOWS_KEYBOARD_NOTE} {WINDOWS_DOOR_NOTE}"),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "workspace": workspace_schema("The workspace to show, from 1 to 9.")
                },
                "required": ["workspace"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "workspace": workspace_schema("The workspace that now shows."),
                    "shown": {
                        "type": "boolean",
                        "description": "Always true when Fulcrum showed the workspace."
                    }
                },
                "required": ["workspace", "shown"],
                "additionalProperties": false
            }),
        },
        ActionId::WindowsMove => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Move one of the person's windows to a workspace.".to_string(),
            description: format!("Move a window (by its ID from 'windows list') to a workspace, from 1 to 9. The workspace that shows does not change. {WINDOWS_KEYBOARD_NOTE} {WINDOWS_DOOR_NOTE}"),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "window": window_id_schema("The window's ID from 'windows list'."),
                    "workspace": workspace_schema("The workspace to move it to, from 1 to 9.")
                },
                "required": ["window", "workspace"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "window": window_id_schema("The window that moved."),
                    "workspace": workspace_schema("The workspace it is now on."),
                    "moved": {
                        "type": "boolean",
                        "description": "Always true when Fulcrum moved the window."
                    }
                },
                "required": ["window", "workspace", "moved"],
                "additionalProperties": false
            }),
        },
        ActionId::WindowsFocus => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Give one of the person's windows the keyboard.".to_string(),
            description: format!("Show a window's workspace, raise the window, and give it the person's keyboard. {WINDOWS_KEYBOARD_NOTE} {WINDOWS_DOOR_NOTE}"),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "window": window_id_schema("The window's ID from 'windows list'.")
                },
                "required": ["window"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "window": window_id_schema("The window that has the keyboard."),
                    "focused": {
                        "type": "boolean",
                        "description": "Always true when Fulcrum gave the window the keyboard."
                    }
                },
                "required": ["window", "focused"],
                "additionalProperties": false
            }),
        },
        ActionId::WindowsClose => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Ask one of the person's windows to close.".to_string(),
            description: format!("Ask a window to close, as its own close (Super+W) would. The app may ask the person first, for example to save, or refuse, so the window may still be open afterwards. Since that answer may be a window that takes the keyboard, a thread's close always waits while the person types. {WINDOWS_KEYBOARD_NOTE} {WINDOWS_DOOR_NOTE}"),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "window": window_id_schema("The window's ID from 'windows list'.")
                },
                "required": ["window"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "window": window_id_schema("The window asked to close."),
                    "asked_to_close": {
                        "type": "boolean",
                        "description": "Always true when Fulcrum asked the window to close. The app decides whether it does."
                    }
                },
                "required": ["window", "asked_to_close"],
                "additionalProperties": false
            }),
        },
        ActionId::VendorAppsList => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "List known vendor-app recipes and which are installed.".to_string(),
            description: "List every vendor-app recipe CrowbarOS ships (/usr/share/crowbaros/recipes) or the person created (~/.config/crowbaros/recipes) — such as antigravity-cli, claude-code, codex, google-chrome, and t3-code — along with whether each is installed and its reported version. Runs as the person with no root and no ask. Check this before installing a vendor app; if no recipe exists yet, create one with vendor-apps save.".to_string(),
            mutates: false,
            needs_root: false,
            input_schema: empty_input_schema(),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "apps": {
                        "type": "array",
                        "items": vendor_app_summary_schema()
                    },
                    "warnings": {
                        "type": "array",
                        "items": { "type": "string" }
                    }
                },
                "required": ["apps"],
                "additionalProperties": false
            }),
        },
        ActionId::VendorAppsShow => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Show one vendor app's recipe, version, and root acts.".to_string(),
            description: "Show full details for one vendor app or recipe by name, including its recipe TOML, origin, format, installed version, links, install-step paths, and any root acts. Useful before installing or when inspecting an existing shipped recipe (such as claude-code or codex) as a template for vendor-apps save. Runs as the person with no root and no ask.".to_string(),
            mutates: false,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": vendor_app_name_schema()
                },
                "required": ["name"],
                "additionalProperties": false
            }),
            output_schema: vendor_app_details_schema(),
        },
        ActionId::VendorAppsSave => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Create or update a person's vendor-app recipe.".to_string(),
            description: "Validate and save a vendor-app recipe in ~/.config/crowbaros/recipes/<name>.toml so vendor-apps install, update, remove, and Packages can manage the app. Pass either a structured 'recipe' object (matching the schema below) or raw 'toml' text, never both. Set check_release=true to verify the upstream release, asset for this machine, and its checksum (a SHA-256, or the SHA-512 a release manifest gives) against the vendor's origin before saving. A person's recipe takes precedence over a shipped recipe of the same name. Runs as the person with no root and no ask.".to_string(),
            mutates: true,
            needs_root: false,
            input_schema: vendor_app_save_input_schema(),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "path": { "type": "string" },
                    "replaces_shipped": { "type": "boolean" },
                    "needs_root": { "type": "boolean" },
                    "toml": { "type": "string" },
                    "checked_release": {
                        "type": ["object", "null"],
                        "properties": {
                            "origin": { "type": "string" },
                            "release": { "type": "string" },
                            "asset": { "type": "string" },
                            "sha256": { "type": "string" },
                            "sha512": { "type": "string" },
                            "checksum_source": { "type": "string" }
                        },
                        "required": ["origin", "release", "asset", "checksum_source"],
                        "additionalProperties": false
                    }
                },
                "required": ["name", "path", "replaces_shipped", "needs_root", "toml"],
                "additionalProperties": false
            }),
        },
        ActionId::VendorAppsInstall => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Install a vendor app from its recipe.".to_string(),
            description: "Install a vendor app by its recipe name (for example antigravity-cli, claude-code, codex, google-chrome, t3-code, or a recipe created with vendor-apps save). Downloads the vendor's release, verifies its SHA-256 (or the SHA-512 a release manifest gives), and places the app in ~/.local/share/crowbaros/apps/<name>/ as the person. If the recipe declares [root] acts, all root acts go to Base's root helper behind one Fulcrum ask before anything in home changes, and a refusal runs nothing. Recipes without [root] raise no ask.".to_string(),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": vendor_app_name_schema()
                },
                "required": ["name"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "origin": { "type": "string" },
                    "release": { "type": "string" },
                    "asset": { "type": "string" },
                    "sha256": { "type": "string" },
                    "sha512": { "type": "string" },
                    "installed_path": { "type": "string" },
                    "version": { "type": ["string", "null"] },
                    "links": { "type": "array", "items": { "type": "string" } },
                    "desktop_entries": { "type": "array", "items": { "type": "string" } },
                    "root_acts_ran": { "type": "integer", "minimum": 0 }
                },
                "required": [
                    "name",
                    "origin",
                    "release",
                    "asset",
                    "sha256",
                    "sha512",
                    "installed_path",
                    "version",
                    "links",
                    "desktop_entries",
                    "root_acts_ran"
                ],
                "additionalProperties": false
            }),
        },
        ActionId::VendorAppsRemove => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Remove an installed vendor app.".to_string(),
            description: "Remove an installed vendor app's files, ~/.local/bin links, vendor install-step paths, and launcher entries while keeping the app's own settings and sign-in data in home. If the app recorded root removal commands, they run through Base's root helper behind one Fulcrum ask first, and nothing is removed on a refusal.".to_string(),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": vendor_app_name_schema()
                },
                "required": ["name"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "removed_path": { "type": "string" },
                    "removed_links": { "type": "array", "items": { "type": "string" } },
                    "removed_creates": { "type": "array", "items": { "type": "string" } },
                    "removed_desktop_files": { "type": "integer", "minimum": 0 },
                    "root_acts_ran": { "type": "integer", "minimum": 0 }
                },
                "required": [
                    "name",
                    "removed_path",
                    "removed_links",
                    "removed_creates",
                    "removed_desktop_files",
                    "root_acts_ran"
                ],
                "additionalProperties": false
            }),
        },
        ActionId::VendorAppsUpdate => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Update installed vendor apps that do not update themselves.".to_string(),
            description: "Check installed vendor apps (or only the recipes listed in 'names') against their upstream releases and install newer versions for apps that do not update themselves. Apps with updates_itself=true are skipped. If an app's recipe declares [root] acts and needs an update, those root acts run behind one Fulcrum ask first.".to_string(),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "names": {
                        "type": "array",
                        "items": vendor_app_name_schema(),
                        "description": "Optional list of installed vendor-app recipe names to update. Omit or pass [] to check all installed vendor apps."
                    }
                },
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "results": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": { "type": "string" },
                                "status": {
                                    "type": "string",
                                    "enum": ["updated", "up_to_date", "updates_itself", "skipped", "failed"]
                                },
                                "release": { "type": ["string", "null"] },
                                "version": { "type": ["string", "null"] },
                                "message": { "type": ["string", "null"] },
                                "root_acts_ran": { "type": "integer", "minimum": 0 }
                            },
                            "required": ["name", "status", "root_acts_ran"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["results"],
                "additionalProperties": false
            }),
        },
    }
}

fn vendor_app_name_schema() -> Value {
    json!({
        "type": "string",
        "minLength": 1,
        "maxLength": 64,
        "pattern": "^[a-z0-9][a-z0-9._-]*$",
        "description": "Vendor-app recipe name (lowercase letters, digits, '.', '_', '-', starting with a letter or digit; for example 'claude-code', 'codex', 'google-chrome', or 't3-code')."
    })
}

fn root_command_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "argv": {
                "type": "array",
                "minItems": 1,
                "maxItems": crate::vendor_apps::recipe::MAX_ROOT_COMMAND_ARGS,
                "items": { "type": "string" },
                "description": "Explicit executable path (or plain program name on root PATH) and arguments. Never a shell string. Supports {version} in install commands."
            },
            "cwd": {
                "type": "string",
                "description": "Absolute working directory (defaults to '/')."
            }
        },
        "required": ["argv"],
        "additionalProperties": false
    })
}

fn vendor_app_summary_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "description": { "type": "string" },
            "format": { "type": ["string", "null"], "enum": ["tarball", "appimage", "binary", "deb", null] },
            "updates_itself": { "type": ["boolean", "null"] },
            "needs_root": { "type": "boolean" },
            "source": { "type": "string", "enum": ["shipped", "person", "missing"] },
            "replaces_shipped": { "type": "boolean" },
            "recipe_path": { "type": ["string", "null"] },
            "origin": { "type": ["string", "null"] },
            "installed": { "type": "boolean" },
            "version": { "type": ["string", "null"] },
            "version_error": { "type": ["string", "null"] }
        },
        "required": [
            "name",
            "description",
            "format",
            "updates_itself",
            "needs_root",
            "source",
            "replaces_shipped",
            "recipe_path",
            "origin",
            "installed",
            "version",
            "version_error"
        ],
        "additionalProperties": false
    })
}

fn vendor_app_details_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "description": { "type": "string" },
            "format": { "type": ["string", "null"], "enum": ["tarball", "appimage", "binary", "deb", null] },
            "updates_itself": { "type": ["boolean", "null"] },
            "needs_root": { "type": "boolean" },
            "source": { "type": "string", "enum": ["shipped", "person", "missing"] },
            "replaces_shipped": { "type": "boolean" },
            "recipe_path": { "type": ["string", "null"] },
            "toml": { "type": ["string", "null"] },
            "origin": { "type": ["string", "null"] },
            "installed": { "type": "boolean" },
            "version": { "type": ["string", "null"] },
            "version_error": { "type": ["string", "null"] },
            "installed_path": { "type": ["string", "null"] },
            "links": { "type": "object", "additionalProperties": { "type": "string" } },
            "creates": { "type": "array", "items": { "type": "string" } },
            "root_packages": { "type": "array", "items": { "type": "string" } },
            "root_install": { "type": "array", "items": root_command_schema() },
            "root_remove": { "type": "array", "items": root_command_schema() }
        },
        "required": [
            "name",
            "description",
            "format",
            "updates_itself",
            "needs_root",
            "source",
            "replaces_shipped",
            "recipe_path",
            "toml",
            "origin",
            "installed",
            "version",
            "version_error",
            "installed_path",
            "links",
            "creates",
            "root_packages",
            "root_install",
            "root_remove"
        ],
        "additionalProperties": false
    })
}

fn vendor_app_save_input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "name": vendor_app_name_schema(),
            "recipe": {
                "type": "object",
                "description": "Structured recipe definition (mutually exclusive with 'toml').",
                "properties": {
                    "description": { "type": "string", "description": "One-line description of the app." },
                    "format": {
                        "type": "string",
                        "enum": ["tarball", "appimage", "binary", "deb"],
                        "description": "Release archive/file format: tarball (.tar.gz), appimage (kept whole, FUSE mounted), binary (single file or .zst), or deb (unpacked from an apt repo, no scripts run)."
                    },
                    "updates_itself": {
                        "type": "boolean",
                        "description": "True if the app updates itself (must be false for deb)."
                    },
                    "version": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Command that prints the installed version (e.g. ['codex', '--version']). Omit for appimage."
                    },
                    "origin": {
                        "type": "object",
                        "description": "Exactly one of github ('owner/repo'), url (+ latest or tag), apt (+ suite, component, package), or manifests (a folder of per-machine JSON release manifests, each giving version, url, and sha512 or sha256).",
                        "properties": {
                            "github": { "type": "string", "description": "GitHub repository 'owner/name'." },
                            "url": { "type": "string", "description": "HTTPS base URL on the vendor's site." },
                            "latest": { "type": "string", "description": "Path under url holding the latest version string." },
                            "apt": { "type": "string", "description": "HTTPS base URL of an apt repository (format='deb' only)." },
                            "suite": { "type": "string", "description": "Apt suite (e.g. 'stable')." },
                            "component": { "type": "string", "description": "Apt component (e.g. 'main')." },
                            "package": { "type": "string", "description": "Debian package name in the apt index." },
                            "manifests": { "type": "string", "description": "HTTPS address of a vendor's folder of release manifests; assets names each machine's manifest under it, and checksum.source must be 'manifests'." },
                            "tag": { "type": "string", "description": "Optional pinned release tag or version." }
                        },
                        "additionalProperties": false
                    },
                    "assets": {
                        "type": "object",
                        "description": "Map of machine ('x86_64', 'aarch64', 'x86_64-musl', 'aarch64-musl') to release asset filename/path (or Debian arch like 'amd64' for apt, or the machine's manifest path under origin.manifests). Supports {version}.",
                        "additionalProperties": { "type": "string" }
                    },
                    "checksum": {
                        "type": "object",
                        "description": "How the download is verified: source='github-digest', 'apt', 'sums' (with file), 'manifest' (with file and dot-separated field string or per-machine map), each a SHA-256, or 'manifests' (the SHA-512 or SHA-256 the machine's release manifest gives, with origin.manifests only).",
                        "properties": {
                            "source": { "type": "string", "enum": ["github-digest", "sums", "manifest", "apt", "manifests"] },
                            "file": { "type": "string" },
                            "field": {
                                "oneOf": [
                                    { "type": "string" },
                                    { "type": "object", "additionalProperties": { "type": "string" } }
                                ]
                            }
                        },
                        "required": ["source"],
                        "additionalProperties": false
                    },
                    "links": {
                        "type": "object",
                        "description": "Programs to symlink into ~/.local/bin (command name -> relative path in app folder; supports {arch}). Omit for appimage.",
                        "additionalProperties": { "type": "string" }
                    },
                    "install": {
                        "type": "object",
                        "description": "Optional vendor install step run as the person after SHA-256 verification (not allowed for appimage or deb).",
                        "properties": {
                            "run": { "type": "array", "minItems": 1, "items": { "type": "string" } },
                            "creates": { "type": "array", "minItems": 1, "items": { "type": "string" } }
                        },
                        "required": ["run", "creates"],
                        "additionalProperties": false
                    },
                    "desktop": {
                        "type": "object",
                        "description": "Launcher entry and icon extraction settings for appimage or deb.",
                        "properties": {
                            "entry": { "type": "string", "description": "Desktop entry filename (e.g. 't3code.desktop')." },
                            "icons": { "type": "string", "description": "For deb only: relative icon path pattern containing {size}." }
                        },
                        "additionalProperties": false
                    },
                    "root": {
                        "type": "object",
                        "description": "Optional privileged acts executed via Base's root helper behind one Fulcrum ask.",
                        "properties": {
                            "packages": {
                                "type": "array",
                                "maxItems": crate::vendor_apps::recipe::MAX_ROOT_PACKAGES,
                                "items": { "type": "string" },
                                "description": "Void XBPS packages installed via software install before installing the vendor app."
                            },
                            "install": { "type": "array", "items": root_command_schema() },
                            "remove": { "type": "array", "items": root_command_schema() }
                        },
                        "additionalProperties": false
                    },
                    "signature": {
                        "type": "object",
                        "description": "Optional release signature metadata."
                    }
                },
                "required": ["description", "format", "updates_itself", "origin", "assets", "checksum"],
                "additionalProperties": false
            },
            "toml": {
                "type": "string",
                "description": "Complete recipe TOML text (mutually exclusive with 'recipe')."
            },
            "check_release": {
                "type": "boolean",
                "description": "When true, resolves the live upstream release, asset, and checksum before saving."
            }
        },
        "required": ["name"],
        "additionalProperties": false
    })
}

/// What every action on windows says about where it is refused.
const WINDOWS_DOOR_NOTE: &str = "Needs no share. Refused while the desktop is locked.";

/// What every action that may move the keyboard says about typing.
const WINDOWS_KEYBOARD_NOTE: &str =
    "A thread's call that would move the person's keyboard while they type is refused; try again once they stop.";

/// What every action on a service says about the services Base keeps up.
fn kept_up_note() -> String {
    let names: Vec<&str> = crowbar_ipc::root_helper::KEPT_UP_SERVICES
        .iter()
        .map(|(name, _)| *name)
        .collect();
    format!(
        "Base keeps these up, and refuses to stop or restart them, with the reason, before any ask: {}.",
        names.join(", ")
    )
}

fn service_name_input_schema(description: &str) -> Value {
    json!({
        "type": "object",
        "properties": {
            "name": {
                "type": "string",
                "minLength": 1,
                "maxLength": 64,
                "pattern": "^[A-Za-z0-9_@][A-Za-z0-9._@-]*$",
                "description": description
            }
        },
        "required": ["name"],
        "additionalProperties": false
    })
}

fn service_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "name": { "type": "string", "description": "The service's name, its directory in /var/service." },
            "state": {
                "type": "string",
                "enum": ["run", "down", "finish", "unknown"],
                "description": "What runit says it is doing: running, not running, running its finish script, or unknown (see detail)."
            },
            "pid": { "type": ["integer", "null"], "minimum": 0, "description": "Its process, while it runs." },
            "seconds": { "type": ["integer", "null"], "minimum": 0, "description": "How long it has been in this state." },
            "normally_up": {
                "type": ["boolean", "null"],
                "description": "Whether runit starts it at boot, or null when the report does not say."
            },
            "paused": { "type": "boolean", "description": "Whether it is paused." },
            "want": {
                "type": ["string", "null"],
                "enum": ["up", "down", null],
                "description": "Where runit has been told to bring it and it has not yet gone."
            },
            "kept_up": {
                "type": ["string", "null"],
                "description": "When Base keeps it up, what it is: services stop and services restart refuse it, and services start may bring it back."
            },
            "detail": { "type": ["string", "null"], "description": "For an unknown state, what runit said." }
        },
        "required": ["name", "state", "pid", "seconds", "normally_up", "paused", "want", "kept_up", "detail"],
        "additionalProperties": false
    })
}

fn empty_input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {},
        "additionalProperties": false
    })
}

fn workspace_schema(description: &str) -> Value {
    json!({
        "type": "integer",
        "minimum": crate::windows::MIN_WORKSPACE,
        "maximum": crate::windows::MAX_WORKSPACE,
        "description": description
    })
}

fn window_id_schema(description: &str) -> Value {
    json!({
        "type": "string",
        "pattern": crate::windows::WINDOW_ID_PATTERN,
        "description": format!("{description} Fulcrum's window ID: 0x and 1 to 16 lowercase hex digits.")
    })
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
    fn a_field_marked_write_only_is_secret_and_no_other_is() {
        let mut with_secret = descriptor_for(ActionId::AppsStart);
        with_secret.input_schema = json!({
            "type": "object",
            "properties": {
                "name": { "type": "string" },
                "passphrase": { "type": "string", "writeOnly": true },
                "hidden": { "type": "boolean", "writeOnly": false }
            }
        });
        assert_eq!(with_secret.secret_inputs(), vec!["passphrase"]);
        assert!(descriptor_for(ActionId::AppsStart).secret_inputs().is_empty());
    }

    #[test]
    fn every_action_id_is_described_with_valid_two_word_name_and_schemas() {
        let src = include_str!("describe.rs");
        let body = src
            .split_once(concat!("pub enum ", "ActionId {"))
            .and_then(|(_, rest)| rest.split_once('}'))
            .expect("ActionId enum body")
            .0;
        let variant_count: usize = body
            .lines()
            .map(|l| l.split("//").next().unwrap_or("").trim())
            .filter(|l| !l.is_empty())
            .flat_map(|l| l.split(','))
            .filter(|v| !v.trim().is_empty())
            .count();
        assert_eq!(
            variant_count,
            ActionId::COUNT,
            "every ActionId variant must be in ActionId::COUNT/ALL"
        );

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

        for id in [ActionId::SoftwareSearch, ActionId::SoftwareShow] {
            let desc = descriptor_for(id);
            assert!(!desc.mutates, "{id:?}");
            assert!(!desc.needs_root, "{id:?}");
            assert_eq!(desc.input_schema["additionalProperties"], false, "{id:?}");
            assert_eq!(desc.output_schema["additionalProperties"], false, "{id:?}");
        }
        assert_eq!(
            descriptor_for(ActionId::SoftwareSearch).input_schema["required"],
            json!(["query"])
        );
        assert_eq!(
            descriptor_for(ActionId::SoftwareShow).input_schema["required"],
            json!(["package"])
        );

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

        for id in [ActionId::ServicesList, ActionId::ServicesShow] {
            let desc = descriptor_for(id);
            assert!(!desc.mutates, "{id:?}");
            assert!(!desc.needs_root, "{id:?}");
        }
        for id in [
            ActionId::ServicesStart,
            ActionId::ServicesStop,
            ActionId::ServicesRestart,
        ] {
            let desc = descriptor_for(id);
            assert!(desc.mutates, "{id:?}");
            assert!(desc.needs_root, "{id:?}");
            assert!(desc.description.contains("crowbar-compositor"), "{id:?}");
            assert_eq!(desc.input_schema["required"], json!(["name"]), "{id:?}");
        }

        let windows_list = descriptor_for(ActionId::WindowsList);
        assert!(!windows_list.mutates);
        assert!(!windows_list.needs_root);
        for id in [
            ActionId::WorkspacesShow,
            ActionId::WindowsMove,
            ActionId::WindowsFocus,
            ActionId::WindowsClose,
        ] {
            let desc = descriptor_for(id);
            assert!(desc.mutates, "{id:?}");
            assert!(!desc.needs_root, "{id:?}");
            assert_eq!(desc.input_schema["additionalProperties"], false, "{id:?}");
        }
    }

    #[test]
    fn the_actions_on_windows_have_their_names() {
        let names: Vec<(&str, &str)> = [
            ActionId::WindowsList,
            ActionId::WorkspacesShow,
            ActionId::WindowsMove,
            ActionId::WindowsFocus,
            ActionId::WindowsClose,
        ]
        .iter()
        .map(|id| (id.thing(), id.act()))
        .collect();
        assert_eq!(
            names,
            [
                ("windows", "list"),
                ("workspaces", "show"),
                ("windows", "move"),
                ("windows", "focus"),
                ("windows", "close"),
            ]
        );
        let list = descriptor_for(ActionId::WindowsList);
        assert!(list.description.contains("never gives what a window holds"));
        let item = &list.output_schema["properties"]["windows"]["items"]["required"];
        assert_eq!(
            item,
            &json!(["id", "app_id", "title", "workspace", "display", "focused"])
        );
    }
}
