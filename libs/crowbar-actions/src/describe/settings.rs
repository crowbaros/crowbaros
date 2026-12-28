use super::{ActionDescriptor, ActionId, theme_id_schema};
use crate::appearance::Wallpaper;
use crate::input::{
    MAX_LAYOUT_LEN, POINTER_SPEED_MAX, POINTER_SPEED_MIN, REPEAT_DELAY_MAX, REPEAT_DELAY_MIN, REPEAT_RATE_MAX,
    REPEAT_RATE_MIN,
};
use crate::power::{LOCK_AFTER_MAX_SECS, SUSPEND_AFTER_MAX_SECS};
use crowbar_theme::lock_screen::{CardReveal, CardTimeout, ClockDim, LockScreenLayout};
use serde_json::{Value, json};

pub(super) enum Action {
    AppearanceGet,
    AppearanceSync,
    AppearanceReset,
    AppearanceUndo,
    AppearanceSet,
    InputGet,
    InputSet,
    PowerGet,
    PowerSet,
    PowerLock,
    IdleArtGet,
    IdleArtSet,
    IdleArtDisable,
}

pub(super) fn trial_id_schema() -> Value {
    json!({"type":"string", "pattern":"^[0-9a-f]{32}$", "description":"The trial ID returned by theme preview."})
}

pub(super) fn trial_schema(seconds: u64) -> Value {
    json!({
        "type":"object", "additionalProperties":false,
        "required":["trial_id","sequence","base_revision","theme_id","background","keeps_photo","expires_in_seconds"],
        "properties":{
            "trial_id":trial_id_schema(),
            "sequence":{"type":"integer","minimum":1,"maximum":u64::MAX},
            "base_revision":{"type":"integer","minimum":0,"maximum":u64::MAX},
            "theme_id":theme_id_schema(),
            "background":{"type":["string","null"],"minLength":1,"maxLength":255},
            "keeps_photo":{"type":"boolean","description":"The preview keeps the person's photo."},
            "expires_in_seconds":{"type":"integer","minimum":1,"maximum":seconds}
        }
    })
}

fn expected_revision(note: &str) -> Value {
    json!({ "type": "integer", "minimum": 0, "maximum": u64::MAX, "description": format!("The revision from appearance get or the last change. Another saved revision is refused. {note}") })
}

fn visual_properties() -> Value {
    let size = json!({"type":"string","enum":["inherit","small","medium","large"]});
    json!({
        "style": {"type":"string","enum":["crowbar","sharp","soft","minimal"]},
        "density": {"type":"string","enum":["compact","comfortable","spacious"]},
        "corners": {"type":"string","enum":["inherit","square","rounded","soft"]},
        "frame_border": {"type":"string","enum":["inherit","none","thin","bold"],"description":"Window borders."},
        "bar_and_dock": size
    })
}

pub(super) fn visuals_schema() -> Value {
    json!({
        "type":"object", "additionalProperties":false, "properties":visual_properties(),
        "required":["style","density","corners","frame_border","bar_and_dock"]
    })
}

fn app_support() -> Value {
    json!({
        "type":"object","additionalProperties":{"enum":["new-window","reload","not-configured","personal-config","unavailable"]},
        "required":["foot","ghostty"],"maxProperties":2,
        "description":"How each terminal takes the saved colors. CrowbarOS leaves a personal configuration untouched."
    })
}

fn pixel_revision() -> Value {
    json!({ "type": ["string", "null"], "pattern": "^[0-9a-f]{32}$" })
}

fn wallpaper_origin() -> Value {
    json!({ "type": "string", "enum": ["built-in", "plain", "bundled", "personal", "ambiguous"], "description": "Plain is a solid color or a gradient from the theme." })
}

fn lock_layout() -> Value {
    json!({
        "type": "string", "enum": LockScreenLayout::ALL.map(LockScreenLayout::slug),
        "description": "Centered stacks the clock and the sign-in controls. Left puts them at the left. Split puts the clock at the top left and the controls at the bottom right. Minimal is small, with a clock at the top and controls at the bottom."
    })
}

fn card_timeout() -> Value {
    json!({
        "type": "string", "enum": CardTimeout::ALL,
        "description": "Start with the sign-in card hidden and hide it again after this much inactivity. The default is 30s. Choose never to keep the card visible."
    })
}

fn card_reveal() -> Value {
    json!({
        "type": "string", "enum": CardReveal::ALL,
        "description": "Show the hidden card on a keypress, mouse movement or click, or both. Enter always brings it back. A key that reveals the card does not enter a password character or submit it."
    })
}

fn clock_dim() -> Value {
    json!({
        "type": "integer", "minimum": 0, "maximum": ClockDim::MAX,
        "description": "Dim the clock by this percentage independently of the wallpaper. Zero gives normal brightness."
    })
}

fn hide_clock() -> Value {
    json!({
        "type": "boolean",
        "description": "Hide the clock and date whenever the sign-in card is hidden. Off by default."
    })
}

fn lock_screen() -> Value {
    json!({
        "type": "object", "additionalProperties": false,
        "required": ["layout", "card_timeout", "card_reveal", "clock_dim", "hide_clock", "follows_desktop", "wallpaper", "wallpaper_origin", "wallpaper_revision", "wallpaper_choice", "wallpaper_adjustments"],
        "description": "The lock screen and the wallpaper on show there.",
        "properties": {
            "layout": lock_layout(),
            "card_timeout": card_timeout(),
            "card_reveal": card_reveal(),
            "clock_dim": clock_dim(),
            "hide_clock": hide_clock(),
            "follows_desktop": { "type": "boolean", "description": "It shows the desktop's wallpaper and adjustments, so these are the desktop's. False when it has its own." },
            "wallpaper": { "type": "string", "enum": Wallpaper::ALL },
            "wallpaper_origin": wallpaper_origin(),
            "wallpaper_revision": pixel_revision(),
            "wallpaper_choice": { "type": ["string", "null"] },
            "wallpaper_adjustments": super::wallpaper::adjustments()
        }
    })
}

pub(super) fn appearance_output_schema() -> Value {
    let pixels = pixel_revision();
    json!({
        "type": "object",
        "properties": {
            "revision": { "type": "integer", "minimum": 0, "maximum": u64::MAX, "description": "Zero until the first save." },
            "theme_id": theme_id_schema(),
            "theme_name": { "type": "string" },
            "appearance": { "type": "string", "enum": crowbar_theme::Appearance::ALL, "description": "The tone of the applied theme." },
            "theme_changed": { "type": "boolean", "description": "The theme was edited or updated since it was applied. Apply it again to see the changes." },
            "accent": { "type": "string", "pattern": "^#[0-9a-f]{6}$", "description": "The accent on screen." },
            "contrast_adjusted": { "type": "boolean", "description": "True when readability fixes change the colors on screen. The theme keeps its own." },
            "background": { "type": ["string", "null"], "minLength": 1, "maxLength": 255, "description": "The applied theme's background, even while a pinned wallpaper covers it." },
            "background_revision": pixels,
            "selected_background": { "type": ["string", "null"], "minLength": 1, "maxLength": 255, "description": "The background on screen, or null if it shows another picture." },
            "wallpaper": { "type": "string", "enum": Wallpaper::ALL, "description": "The built-in picture that is drawn when wallpaper_origin is built-in." },
            "wallpaper_origin": wallpaper_origin(),
            "wallpaper_revision": pixels,
            "wallpaper_pinned": { "type": "boolean", "description": "The wallpaper stays when the theme changes." },
            "custom_wallpaper": { "type": "boolean", "description": "Separate saved wallpaper pixels." },
            "wallpaper_choice": { "type": ["string", "null"], "description": "What wallpaper set takes to show this wallpaper again. Null for a pinned picture without a file." },
            "wallpaper_adjustments": super::wallpaper::adjustments(),
            "lock_screen": lock_screen(),
            "visuals": visuals_schema(),
            "typography": super::typography::choices(),
            "text_size": super::typography::text_size("Body text size in pixels. Other text keeps its proportion to it. Independent of display scale."),
            "icons": super::icons::choices(),
            "cursor": super::cursor::choices(),
            "reduced_motion": { "type": "boolean", "description": "Prefer less motion." },
            "apps": app_support(),
            "can_undo": { "type": "boolean", "description": "Appearance undo can return to the desktop before the last change." },
            "changed_by_agent": { "type": "boolean", "description": "An Agent thread made the last change." },
            "automation_paused": { "type": "boolean", "description": "Recovery paused automatic changes." }
        },
        "required": ["revision", "theme_id", "theme_name", "appearance", "theme_changed", "accent", "contrast_adjusted", "background", "background_revision", "selected_background", "wallpaper", "wallpaper_origin", "wallpaper_revision", "wallpaper_pinned", "custom_wallpaper", "wallpaper_choice", "wallpaper_adjustments", "lock_screen", "visuals", "typography", "text_size", "icons", "cursor", "reduced_motion", "apps", "can_undo", "changed_by_agent", "automation_paused"],
        "additionalProperties": false
    })
}

pub(super) fn app_report_schema() -> Value {
    let status = json!({
        "type": "string",
        "enum": ["unchanged", "restart-required", "not-configured", "not-running", "reload-requested", "personal-config", "write-failed", "reload-failed"]
    });
    json!({
        "type": "object",
        "properties": {
            "revision": { "type": "integer", "minimum": 0 },
            "foot": status, "ghostty": status, "gtk3": status, "gtk4": status, "fontconfig": status
        },
        "required": ["revision", "foot", "ghostty", "gtk3", "gtk4", "fontconfig"],
        "additionalProperties": false
    })
}

pub(super) fn app_warnings_schema() -> Value {
    json!({
        "type": "array",
        "items": { "type": "string" },
        "description": "App file problems after saving."
    })
}

pub(super) fn appearance_set_output_schema() -> Value {
    let mut schema = appearance_output_schema();
    if let Some(props) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        props.insert("applications".into(), app_report_schema());
        props.insert("warnings".into(), app_warnings_schema());
        props.insert(
            "lock_screen_change".into(),
            json!({ "type": "string", "description": "What this change did to the lock screen. Absent if nothing." }),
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
            description: "Read the saved revision, the applied theme, its tone and whether it was edited since. Includes the wallpaper, the origin and revision of a separate picture, the lock screen's layout and wallpaper, and the choices that hold for every theme: style, density, fonts, text size, icons, cursor and reduced motion. The optional trial field describes only the caller's temporary preview.".to_string(),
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
            description: "Restore embedded Nullkeel Dark, Signal Feather and the default style, fonts, text size, icons and cursor, with a centered lock screen that follows the desktop, and pause appearance rules. Reduced motion and every theme in the library stay. Works without a running desktop, and when the saved appearance cannot be read, which it sets aside. Appearance undo returns to a readable desktop. Reports application settings separately.".into(),
            mutates: true,
            needs_root: false,
            input_schema: super::empty_input_schema(),
            output_schema: appearance_set_output_schema(),
        },
        Action::AppearanceUndo => ActionDescriptor {
            thing: id.thing().into(),
            act: id.act().into(),
            summary: "Return to the desktop before the last change.".into(),
            description: "Swap the saved theme, wallpaper, preferences and lock screen with those before the last change. A second undo brings the change back. Pass expected_revision, from the change to reverse, to leave later changes alone. Themes in the library stay as they are, and a deleted theme does not come back.".into(),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object", "additionalProperties": false,
                "properties": { "expected_revision": expected_revision("Leave it out to undo whatever changed last.") }
            }),
            output_schema: appearance_set_output_schema(),
        },
        Action::AppearanceSync => ActionDescriptor {
            thing: id.thing().into(),
            act: id.act().into(),
            summary: "Retry application settings for the current appearance.".into(),
            description: "Repair Foot, Ghostty, GTK and Fontconfig settings from the saved desktop. Report failed writes, reloads and restart needs separately. Nothing is saved. Revision zero means there was no saved choice.".into(),
            mutates: true,
            needs_root: false,
            input_schema: super::empty_input_schema(),
            output_schema: app_report_schema(),
        },
        Action::AppearanceSet => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Change the person's desktop appearance settings.".to_string(),
            description: "Change at least one setting in one saved revision. Settings you leave out stay as they are. Theme takes an ID from theme list and wallpaper a background of that theme, or of the applied one. A pinned picture stays unless wallpaper is set. Style, density, fonts, text size, icons, cursor and reduced motion hold for every theme. The lock_ settings change the lock screen alone. For high contrast apply the theme high-contrast-dark or high-contrast-light. Colors and the accent belong to a theme: change them with theme edit. Reverse the change with appearance undo. App theme files update as needed.".to_string(),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "theme": theme_id_schema(),
                    "wallpaper": super::wallpaper::choice(),
                    "visuals": {
                        "type":"object", "additionalProperties":false, "minProperties":1,
                        "properties":visual_properties(),
                        "description":"Omit a setting to keep it. Use inherit on an override to follow the style or density."
                    },
                    "typography": super::typography::edits(),
                    "text_size": super::typography::text_size("Body text size in pixels for every theme and display. Other text keeps its proportion to it. Display scale is separate."),
                    "icons": super::icons::edits(),
                    "cursor": super::cursor::edits(),
                    "reduced_motion": { "type": "boolean", "description": "Prefer less motion." },
                    "lock_layout": lock_layout(),
                    "lock_card_timeout": card_timeout(),
                    "lock_card_reveal": card_reveal(),
                    "lock_clock_dim": clock_dim(),
                    "lock_hide_clock": hide_clock(),
                    "lock_wallpaper": super::wallpaper::lock_choice(),
                    "lock_adjustments": super::wallpaper::lock_adjustments(),
                    "expected_revision": expected_revision("Zero means no saved choice. Include a setting to change.")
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
        Action::PowerLock => ActionDescriptor {
            thing: id.thing().to_string(),
            act: id.act().to_string(),
            summary: "Lock the desktop now.".to_string(),
            description: "Lock the desktop now. Returns once the session is locked. Works only for the person's own programs, never for an Agent's thread. Apps keep running, but nothing can use the desktop until the person signs in again, and no action unlocks it. Locking ends a recording, which is saved, and clears the clipboard history. Locking a locked desktop changes nothing.".to_string(),
            mutates: true,
            needs_root: false,
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "locked": { "type": "boolean", "description": "Whether the desktop is locked now." }
                },
                "required": ["locked"],
                "additionalProperties": false
            }),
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
