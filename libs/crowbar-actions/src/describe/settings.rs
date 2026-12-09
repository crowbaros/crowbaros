use super::{ActionDescriptor, ActionId};
use crate::appearance::{Theme, Wallpaper};
use crate::input::{
    MAX_LAYOUT_LEN, POINTER_SPEED_MAX, POINTER_SPEED_MIN, REPEAT_DELAY_MAX, REPEAT_DELAY_MIN, REPEAT_RATE_MAX,
    REPEAT_RATE_MIN,
};
use crate::power::{LOCK_AFTER_MAX_SECS, SUSPEND_AFTER_MAX_SECS};
use serde_json::{Value, json};

pub(super) enum Action {
    AppearanceGet,
    AppearanceSet,
    InputGet,
    InputSet,
    PowerGet,
    PowerSet,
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

pub(super) fn describe(id: ActionId, action: Action) -> ActionDescriptor {
    match action {
        Action::AppearanceGet => ActionDescriptor {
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
        Action::AppearanceSet => ActionDescriptor {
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
        Action::InputGet => ActionDescriptor {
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
        Action::InputSet => ActionDescriptor {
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
        Action::PowerGet => ActionDescriptor {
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
        Action::PowerSet => ActionDescriptor {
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
    }
}
