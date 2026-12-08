//! JSON request schemas for `crowbar-launcher`'s shell and person sockets.

use super::quick_controls::PowerAction;
use serde::Deserialize;

fn deserialize_non_null_string<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    String::deserialize(deserializer).map(Some)
}

#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Request {
    Themes {},
    ApplyTheme {
        id: String,
        #[serde(default, deserialize_with = "deserialize_non_null_string")]
        background: Option<String>,
    },
    CycleBackground {},
    Appearance {},
    WallpaperInfo {},
    WallpaperData {
        revision: String,
    },
    InputPreferences {},
    PowerPreferences {},
    DrawerPlace {},
    SaveDrawerPlace {
        fraction: Option<f64>,
        popped: bool,
    },
    DockPins {},
    SaveDockPins {
        pins: Vec<String>,
    },
    LauncherEntries {},
    Launch {
        desktop: String,
        #[serde(default)]
        args: Vec<String>,
    },
    SaveScreenshot {
        stamp: String,
        bytes: u64,
    },
    OpenScreenshot {
        name: String,
    },
    QuickStatus {},
    SetVolume {
        percent: u64,
    },
    StepVolume {
        delta: i64,
    },
    ToggleMute {},
    ToggleMicMute {},
    SetBrightness {
        percent: u64,
    },
    StepBrightness {
        delta: i64,
    },
    SetWifiPower {
        powered: bool,
    },
    SetBluetoothPower {
        powered: bool,
    },
    Power {
        action: PowerAction,
    },
}

#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum PersonRequest {
    Launch {
        desktop: String,
        #[serde(default)]
        args: Vec<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn zero_arg_requests_use_struct_variants_and_reject_extra_fields() {
        for op in [
            "themes",
            "cycle_background",
            "appearance",
            "wallpaper_info",
            "input_preferences",
            "power_preferences",
            "drawer_place",
            "dock_pins",
            "launcher_entries",
            "quick_status",
            "toggle_mute",
            "toggle_mic_mute",
        ] {
            let err = serde_json::from_value::<Request>(json!({ "op": op, "extra": true }));
            assert!(err.is_err(), "{op} must reject unknown fields");
        }

        let src = include_str!("protocol.rs");
        for enum_head in ["enum Request {", "enum PersonRequest {"] {
            let body = src.split_once(enum_head).unwrap().1;
            let mut depth = 1usize;
            let mut prev_non_ws = '{';
            let mut chars = body.chars().peekable();
            while let Some(c) = chars.next() {
                if c == '/' && chars.peek() == Some(&'/') {
                    for nc in chars.by_ref() {
                        if nc == '\n' {
                            break;
                        }
                    }
                    continue;
                }
                if c == '"' {
                    while let Some(sc) = chars.next() {
                        if sc == '\\' {
                            let _ = chars.next();
                        } else if sc == '"' {
                            break;
                        }
                    }
                    prev_non_ws = '"';
                    continue;
                }
                if c == '#' && chars.peek() == Some(&'[') {
                    chars.next();
                    let mut bracket = 1usize;
                    while let Some(ac) = chars.next() {
                        if ac == '"' {
                            while let Some(sc) = chars.next() {
                                if sc == '\\' {
                                    let _ = chars.next();
                                } else if sc == '"' {
                                    break;
                                }
                            }
                        } else if ac == '[' {
                            bracket += 1;
                        } else if ac == ']' {
                            bracket -= 1;
                            if bracket == 0 {
                                break;
                            }
                        }
                    }
                    continue;
                }
                match c {
                    '{' => {
                        depth += 1;
                        prev_non_ws = '{';
                    }
                    '}' => {
                        assert!(
                            !(depth == 1 && prev_non_ws != '{' && prev_non_ws != ',' && prev_non_ws != '}'),
                            "{enum_head} contains a non-struct variant"
                        );
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                        prev_non_ws = '}';
                    }
                    ',' if depth == 1 => {
                        assert_eq!(
                            prev_non_ws, '}',
                            "{enum_head} variants must use struct syntax `{{}}` so serde deny_unknown_fields applies"
                        );
                        prev_non_ws = ',';
                    }
                    c if !c.is_whitespace() => prev_non_ws = c,
                    _ => {}
                }
            }
            assert_eq!(depth, 0);
        }
    }
}
