use super::{ActionDescriptor, ActionId, drafts, theme_id_schema};
use crate::appearance::{Theme, Wallpaper};
use crate::input::{
    MAX_LAYOUT_LEN, POINTER_SPEED_MAX, POINTER_SPEED_MIN, REPEAT_DELAY_MAX, REPEAT_DELAY_MIN, REPEAT_RATE_MAX,
    REPEAT_RATE_MIN,
};
use crate::power::{LOCK_AFTER_MAX_SECS, SUSPEND_AFTER_MAX_SECS};
use serde_json::{Value, json};

pub(super) enum Action {
    AppearanceGet,
    AppearanceSync,
    AppearanceReset,
    AppearanceSet,
    InputGet,
    InputSet,
    PowerGet,
    PowerSet,
    IdleArtGet,
    IdleArtSet,
    IdleArtDisable,
}

pub(super) fn theme_slugs() -> Vec<&'static str> {
    Theme::ALL.iter().copied().map(Theme::slug).collect()
}

pub(super) fn trial_id_schema() -> Value {
    json!({"type":"string", "pattern":"^[0-9a-f]{32}$", "description":"The trial ID returned by theme preview."})
}

pub(super) fn trial_schema(seconds: u64) -> Value {
    let mut trial_id = theme_id_schema();
    trial_id["description"] = json!("Catalog ID or temporary overlay ID for a private draft.");
    json!({
        "type":"object", "additionalProperties":false,
        "required":["trial_id","sequence","base_revision","theme_id","background","keeps_photo","expires_in_seconds"],
        "properties":{
            "trial_id":trial_id_schema(),
            "sequence":{"type":"integer","minimum":1,"maximum":u64::MAX},
            "base_revision":{"type":"integer","minimum":0,"maximum":u64::MAX},
            "theme_id":trial_id,
            "draft":{"type":"object","additionalProperties":false,"required":["id","revision","variant"],
                "properties":{"id":drafts::draft_id(),"revision":drafts::revision(),"variant":drafts::variant()}},
            "background":{"type":["string","null"],"minLength":1,"maxLength":255},
            "keeps_photo":{"type":"boolean","description":"The preview keeps the person's photo."},
            "expires_in_seconds":{"type":"integer","minimum":1,"maximum":seconds}
        }
    })
}

pub(super) fn wallpaper_slugs() -> Vec<&'static str> {
    Wallpaper::ALL.iter().copied().map(Wallpaper::slug).collect()
}

pub(super) fn accent_schema() -> Value {
    let color = json!({"type":"string","pattern":"^#[0-9a-f]{6}$"});
    let chosen = json!({"type":"string","enum":["locked","adjustment","author"]});
    json!({
        "type":"object", "additionalProperties":false,
        "description":"Studio Mode or contrast may mask the displayed value. The choice and choice_source stay intact.",
        "required":["value","source","choice","choice_source"],
        "properties":{
            "value":color,
            "source":{"type":"string","enum":["accessibility","studio","locked","adjustment","author"]},
            "choice":color,
            "choice_source":chosen
        }
    })
}

pub(super) fn theme_accent_schema() -> Value {
    json!({ "type": ["string", "null"], "pattern": "^#[0-9a-f]{6}$", "description": "Theme adjustment under any lock. Null inherits." })
}

fn visual_properties() -> Value {
    let size = json!({"type":"string","enum":["inherit","small","medium","large"]});
    json!({
        "style": {"type":"string","enum":["crowbar","minimal","glass","sharp","soft","classic"]},
        "density": {"type":"string","enum":["compact","comfortable","spacious"]},
        "bar_height": size,
        "dock_icons": size,
        "frame_border": {"type":"string","enum":["inherit","none","thin","bold"]},
        "corners": {"type":"string","enum":["inherit","square","rounded","soft"]},
        "shadow": {"type":"string","enum":["inherit","none","soft","deep"]},
        "opacity": {"type":"string","enum":["inherit","opaque","tinted","glass"]},
        "effects": {"type":"string","enum":["automatic","full","minimal"]}
    })
}

pub(super) fn visuals_schema() -> Value {
    json!({
        "type":"object", "additionalProperties":false, "properties":visual_properties(),
        "required":["style","density","bar_height","dock_icons","frame_border","corners","shadow","opacity","effects"]
    })
}

fn app_choice(terminal: bool) -> Value {
    let mut modes = vec!["follow-desktop", "always-dark", "always-light"];
    if terminal {
        modes.push("leave-unchanged");
    }
    json!({"oneOf":[
        {"type":"string","enum":modes},
        {"type":"string","pattern":"^installed:[a-z0-9]([a-z0-9-]{0,62}[a-z0-9])?$"},
        {"type":"string","pattern":"^personal:[a-z0-9]([a-z0-9-]{0,62}[a-z0-9])?$"}
    ]})
}

pub(super) fn app_edits() -> Value {
    json!({
        "type":"object","additionalProperties":false,"minProperties":1,
        "description":"Change only the apps named. Use installed:ID or personal:ID from theme list. Terminals can opt out with leave-unchanged.",
        "properties":{"editor":app_choice(false),"foot":app_choice(true),"ghostty":app_choice(true)}
    })
}

fn app_choices() -> Value {
    json!({
        "type":"object","required":["editor","foot","ghostty"],"maxProperties":3,
        "additionalProperties":{
            "type":"object","additionalProperties":false,
            "required":["choice","theme_id","available","dark_available","light_available","support"],
            "properties":{
                "choice":app_choice(true),
                "theme_id":{"type":["string","null"]},
                "available":{"type":"boolean"},"retained":{"type":"boolean"},
                "dark_available":{"type":"boolean"},"light_available":{"type":"boolean"},
                "support":{"enum":["live","new-window","reload","not-configured","personal-config","unavailable"]}
            }
        }
    })
}

pub(super) fn appearance_output_schema() -> Value {
    let pixels = json!({ "type": ["string", "null"], "pattern": "^[0-9a-f]{32}$" });
    json!({
        "type": "object",
        "properties": {
            "revision": { "type": "integer", "minimum": 0, "maximum": u64::MAX, "description": "Zero until the first save." },
            "theme_id": theme_id_schema(),
            "accent": accent_schema(),
            "theme_accent": theme_accent_schema(),
            "visuals": visuals_schema(),
            "typography": super::typography::choices(),
            "icons": super::icons::choices(),
            "cursor": super::cursor::choices(),
            "apps": app_choices(),
            "personal_theme": { "type": "boolean", "description": "True for a personal design." },
            "background": { "type": ["string", "null"], "minLength": 1, "maxLength": 255, "description": "Saved wallpaper filename in the theme." },
            "background_revision": pixels,
            "selected_background": { "type": ["string", "null"], "minLength": 1, "maxLength": 255, "description": "Filename matching the saved wallpaper." },
            "wallpaper_origin": { "type": "string", "enum": ["built-in", "bundled", "personal", "ambiguous"] },
            "wallpaper_revision": pixels,
            "wallpaper_pinned": { "type": "boolean", "description": "Personal or unidentified pictures stay across theme changes." },
            "theme": {
                "type": "string",
                "enum": theme_slugs(),
                "description": "Active built-in theme family."
            },
            "wallpaper": {
                "type": "string",
                "enum": wallpaper_slugs(),
                "description": "Selected built-in wallpaper."
            },
            "studio": {
                "type": "boolean",
                "description": "Use neutral grays."
            },
            "reduced_motion": {
                "type": "boolean",
                "description": "Prefer less motion."
            },
            "high_contrast": { "type": "boolean", "description": "High contrast with opaque surfaces and instant transitions." },
            "text_size": super::typography::text_size("Body text size in pixels. Other text keeps its proportion to it. Independent of display scale and theme."),
            "contrast_adjusted": { "type": "boolean", "description": "True when readability fixes change the palette outside Studio Mode and high contrast. Saved colors stay intact." },
            "automation_paused": { "type": "boolean", "description": "Recovery paused automatic changes." },
            "custom_wallpaper": {
                "type": "boolean",
                "description": "Separate saved wallpaper pixels."
            }
        },
        "required": ["revision", "theme_id", "personal_theme", "accent", "theme_accent", "visuals", "typography", "icons", "cursor", "apps", "background", "background_revision", "selected_background", "wallpaper_origin", "wallpaper_revision", "wallpaper_pinned", "theme", "wallpaper", "studio", "reduced_motion", "high_contrast", "text_size", "contrast_adjusted", "custom_wallpaper", "automation_paused"],
        "additionalProperties": false
    })
}

pub(super) fn app_report_schema() -> Value {
    let status = json!({
        "type": "string",
        "enum": ["unchanged", "restart-required", "opted-out", "not-configured", "not-running", "reload-requested", "personal-config", "write-failed", "reload-failed"]
    });
    json!({
        "type": "object",
        "properties": {
            "revision": { "type": "integer", "minimum": 0 },
            "foot": status, "ghostty": status, "gtk3": status, "gtk4": status
        },
        "required": ["revision", "foot", "ghostty", "gtk3", "gtk4"],
        "additionalProperties": false
    })
}

pub(super) fn appearance_set_output_schema() -> Value {
    let mut schema = appearance_output_schema();
    if let Some(props) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        props.insert("applications".into(), app_report_schema());
        props.insert(
            "warnings".to_string(),
            json!({
                "type": "array",
                "items": { "type": "string" },
                "description": "App file problems after saving."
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

fn idle_art_output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "enabled": { "type": "boolean", "description": "Whether Fjord starts automatically after two idle minutes." },
            "wake_on_mouse": { "type": "boolean", "description": "Whether mouse or touchpad input dismisses the screensaver." },
            "installed": { "type": "boolean", "description": "Whether this image has a verified Fjord player and pack." },
            "schema_version": { "type": "integer", "const": crate::idle_art::IDLE_ART_SCHEMA_VERSION },
            "profile": { "type": "string", "enum": ["automatic", "eco", "balanced"] },
            "fixed": { "type": "boolean", "description": "Hold the camera still." },
            "gentle": { "type": "boolean", "description": "Use the gentler movement mode." },
            "dim": { "type": "boolean", "description": "Dim the idle-art picture." },
            "natural": { "type": "boolean", "description": "Show ordinary flight without spectacles." }
        },
        "required": ["enabled", "installed", "schema_version", "profile", "fixed", "gentle", "dim", "natural", "wake_on_mouse"],
        "additionalProperties": false
    })
}

fn idle_art_set_input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "wake_on_mouse": { "type": "boolean", "description": "Turn off to dismiss Fjord with a key only. Changing this alone keeps the idle timer setting." },
            "profile": { "type": "string", "enum": ["automatic", "eco", "balanced"] },
            "fixed": { "type": "boolean", "description": "Hold the camera still." },
            "gentle": { "type": "boolean" },
            "dim": { "type": "boolean" },
            "natural": { "type": "boolean", "description": "Show ordinary flight without spectacles." }
        },
        "minProperties": 1,
        "additionalProperties": false
    })
}

pub(super) fn describe(id: ActionId, action: Action) -> ActionDescriptor {
    match action {
        Action::AppearanceGet => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Read the person's desktop appearance settings.".to_string(),
            description: "Read the saved revision, theme ID, family and background. Check per-app palettes and availability, accent, font, icon and cursor choices, their sources and adjustments under locks, desktop style, density, effects and overrides. Includes the built-in wallpaper, the origin and revision of a separate picture, Studio Mode, high contrast and reduced motion. Studio Mode preserves the saved design. The optional trial field describes only the caller's temporary preview.".to_string(),
            mutates: false,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
            output_schema: {
                let mut schema = appearance_output_schema();
                schema["properties"]["trial"] = trial_schema(crowbar_protocol::launcher::CONNECTED_TRIAL.as_secs());
                schema
            },
        },
        Action::AppearanceReset => ActionDescriptor {
            thing: id.thing().into(),
            act: id.act().into(),
            summary: "Restore a readable desktop and pause appearance rules.".into(),
            description: "Restore embedded Nullkeel Dark and Signal Feather, turn off Studio Mode and pause appearance rules. Clear all local accents and the accent lock. Return apps to Follow desktop while keeping terminal opt-outs. Clear font, icon and cursor choices and their locks for every theme. Restore Crowbar style, Comfortable density and Automatic effects and clear style overrides. Keep high contrast, reduced motion, personal themes, pins and history. Works without a running desktop. Reports application settings separately.".into(),
            mutates: true,
            needs_root: false,
            input_schema: super::empty_input_schema(),
            output_schema: appearance_set_output_schema(),
        },
        Action::AppearanceSync => ActionDescriptor {
            thing: id.thing().into(),
            act: id.act().into(),
            summary: "Retry application settings for the current appearance.".into(),
            description: "Repair Foot, Ghostty and GTK settings from the latest saved revision. Report failed writes, reloads and restart needs separately. No history entry is created. Revision zero means there was no saved choice.".into(),
            mutates: true,
            needs_root: false,
            input_schema: super::empty_input_schema(),
            output_schema: app_report_schema(),
        },
        Action::AppearanceSet => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Change the person's desktop appearance settings.".to_string(),
            description: "Change at least one setting. Use apps for editor, foot or ghostty. Choose follow-desktop, always-dark, always-light, installed:ID or personal:ID. Terminals also accept leave-unchanged to stop writes and reloads. Check appearance get for available variants and integration limits. High contrast and reduced motion take precedence over themes and styles. Set cursor to choose or lock family and size independently. Set icons to choose a treatment and folder color or lock both across themes. Set typography to choose a font pairing or lock either font across themes. The visuals object controls style, density and effects across themes. Minimal effects keep surfaces opaque and hide shadows without clearing those choices. Set accent to a color like #ff8c42 or use inherit to clear this theme's adjustment. Lock the chosen accent across themes with lock_accent or unlock to reveal the local choice. Setting theme or wallpaper selects a built-in design for the edit. Setting wallpaper clears the separate picture. Save one revision, then update app theme files as needed.".to_string(),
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
                        "description": "Built-in wallpaper: 'signal-feather', 'nightwatch', or 'quiet-signal'. Explicitly setting this clears any separate picture."
                    },
                    "accent": {
                        "oneOf": [
                            { "type": "string", "pattern": "^#[0-9A-Fa-f]{6}$", "description": "Accent for this design, beneath any lock." },
                            { "type": "string", "enum": ["inherit"], "description": "Use the inherited accent for this design." }
                        ]
                    },
                    "lock_accent": { "type": "boolean", "description": "True keeps the chosen accent across themes. False releases it." },
                    "typography": super::typography::edits(),
                    "icons": super::icons::edits(),
                    "cursor": super::cursor::edits(),
                    "apps": app_edits(),
                    "visuals": {
                        "type":"object", "additionalProperties":false, "minProperties":1,
                        "properties":visual_properties(),
                        "description":"Style and density apply across themes. Omit a setting to keep it. Use inherit on an override to follow the style or density."
                    },
                    "expected_revision": { "type": "integer", "minimum": 0, "maximum": u64::MAX, "description": "Use the revision from appearance get to reject a stale edit. Zero means no saved choice. Include a setting to change." },
                    "studio": {
                        "type": "boolean",
                        "description": "Enable or disable Studio Mode neutral grays."
                    },
                    "high_contrast": {
                        "type": "boolean",
                        "description": "Use high-contrast colors, opaque surfaces and instant transitions. Turn off to reveal the retained settings."
                    },
                    "reduced_motion": {
                        "type": "boolean",
                        "description": "Enable or disable the reduced motion preference."
                    },
                    "text_size": super::typography::text_size("Body text size in pixels for every theme and display. Other text keeps its proportion to it. Display scale is separate.")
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
        Action::IdleArtGet => ActionDescriptor {
            thing: id.thing().into(),
            act: id.act().into(),
            summary: "Read the person's Murmuration idle-art settings.".into(),
            description: "Read whether Fjord idle art is enabled and its saved playback choices. The action returns disabled when no idle-art preference is saved.".into(),
            mutates: false,
            needs_root: false,
            input_schema: super::empty_input_schema(),
            output_schema: idle_art_output_schema(),
        },
        Action::IdleArtSet => ActionDescriptor {
            thing: id.thing().into(),
            act: id.act().into(),
            summary: "Change the person's Murmuration idle-art settings.".into(),
            description: "Choose how to dismiss Fjord or set a playback option to enable automatic starts. Changing only wake_on_mouse keeps automatic starts as they are. Base must install the verified player and pack before playback can begin.".into(),
            mutates: true,
            needs_root: false,
            input_schema: idle_art_set_input_schema(),
            output_schema: idle_art_output_schema(),
        },
        Action::IdleArtDisable => ActionDescriptor {
            thing: id.thing().into(),
            act: id.act().into(),
            summary: "Turn off automatic starts for Fjord.".into(),
            description: "Keep playback and wake choices for Start Screensaver in the launcher. The idle timer will no longer start Fjord.".into(),
            mutates: true,
            needs_root: false,
            input_schema: super::empty_input_schema(),
            output_schema: idle_art_output_schema(),
        },
    }
}
