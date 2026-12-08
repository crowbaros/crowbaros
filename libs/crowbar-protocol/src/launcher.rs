// SPDX-License-Identifier: MIT
//! The wire contract of Base's launcher service, `crowbar-launcher`: where
//! its two sockets are, the request each one reads, and the limits both ends
//! hold to.
//!
//! A client writes one request as a line of JSON and reads one line back
//! ([`crowbar_ipc::line`], [`crowbar_ipc::request`]). The shell's socket reads a
//! [`Request`] from the shell's user ID alone. The person's socket reads a
//! [`PersonRequest`] from the person's user ID alone. The launcher service
//! deserializes these types and its clients serialize them, so an op or a
//! field has one definition.
//!
//! A reply is a JSON object with `"ok": true` and what the request asked
//! for, or `"ok": false` and an `error` ([`crowbar_ipc::request::refusal`]).

use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

/// The shell's socket, in a directory root owns.
pub const SHELL_SOCKET: &str = "/run/crowbar-launch/socket";

/// The environment variable that names the launcher socket a client uses.
///
/// The shell is started with it set to [`SHELL_SOCKET`], and without it has
/// no launcher service. For the person's programs it overrides the person's
/// socket ([`socket_for_caller`]).
pub const SOCKET_ENV: &str = "CROWBAR_LAUNCH_SOCKET";

const PERSON_SOCKET_IN_RUNTIME_DIR: &str = "crowbar-launcher/socket";

/// The person's socket, in the private runtime directory of the account
/// with this user ID.
pub fn person_socket(uid: u32) -> PathBuf {
    PathBuf::from(format!("/run/user/{uid}")).join(PERSON_SOCKET_IN_RUNTIME_DIR)
}

/// The launcher socket one of the person's programs uses: `explicit`, the
/// value of [`SOCKET_ENV`], when it is set and not empty; otherwise the
/// person's socket in `runtime_dir`, the value of `XDG_RUNTIME_DIR`, when
/// that is set and not empty; otherwise [`person_socket`] for `euid`.
pub fn socket_for_caller(explicit: Option<OsString>, runtime_dir: Option<OsString>, euid: u32) -> PathBuf {
    if let Some(explicit) = explicit.filter(|value| !value.is_empty()) {
        return PathBuf::from(explicit);
    }
    match runtime_dir.filter(|value| !value.is_empty()) {
        Some(runtime_dir) => PathBuf::from(runtime_dir).join(PERSON_SOCKET_IN_RUNTIME_DIR),
        None => person_socket(euid),
    }
}

/// The longest request line the shell's socket reads, newline included.
pub const MAX_SHELL_REQUEST_BYTES: usize = crowbar_ipc::request::MAX_REQUEST;

/// The longest request line the person's socket reads, newline included.
pub const MAX_PERSON_REQUEST_BYTES: usize = crowbar_ipc::line::MAX_LAUNCH_REQUEST_BYTES;

/// The longest reply a client reads, newline included, to a request whose
/// reply has no bound of its own.
pub const MAX_REPLY_BYTES: usize = 65_537;

/// The longest reply to [`Request::Themes`] the shell reads, newline included.
pub const MAX_THEMES_REPLY_BYTES: usize = 512 * 1024;

/// The longest reply to [`Request::LauncherEntries`], newline included. The
/// launcher service writes no more and the shell reads no more.
pub const MAX_ENTRIES_REPLY_BYTES: usize = 4 << 20;

/// Each icon in the reply to [`Request::LauncherEntries`] is a square this
/// many pixels on a side, as straight RGBA.
pub const ICON_EDGE: u32 = 48;

/// The most file or link arguments one launch request passes.
pub const MAX_LAUNCH_ARGS: usize = 64;

/// The longest file or link argument of a launch request, in bytes.
pub const MAX_LAUNCH_ARG_BYTES: usize = 4096;

/// How long the launcher service lets an app take to start before it
/// refuses the launch. A client waits longer than this for the reply.
pub const LAUNCH_TIMEOUT: Duration = Duration::from_secs(8);

/// The most apps [`Request::SaveDockPins`] saves.
pub const MAX_DOCK_PINS: usize = 32;

/// The longest launcher entry ID a dock pin may name, in bytes: a file name's.
pub const MAX_DOCK_PIN_ID_BYTES: usize = 255;

/// Whether `id` is a launcher entry's ID as [`Request::SaveDockPins`] takes
/// one: a `.desktop` file name that does not start with a `.`, of at most
/// [`MAX_DOCK_PIN_ID_BYTES`], with no `/` and no control character.
pub fn is_dock_pin_id(id: &str) -> bool {
    id.len() <= MAX_DOCK_PIN_ID_BYTES
        && id.len() > ".desktop".len()
        && id.ends_with(".desktop")
        && !id.starts_with('.')
        && !id.chars().any(|c| c == '/' || c.is_control())
}

fn deserialize_non_null_string<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    String::deserialize(deserializer).map(Some)
}

/// What the shell asks the launcher service to do with the machine's power.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PowerAction {
    /// Put the machine to sleep.
    Suspend,
    /// Restart the machine.
    Reboot,
    /// Turn the machine off.
    Poweroff,
}

impl PowerAction {
    /// The word that names this action on the wire.
    pub const fn word(self) -> &'static str {
        match self {
            PowerAction::Suspend => "suspend",
            PowerAction::Reboot => "reboot",
            PowerAction::Poweroff => "poweroff",
        }
    }
}

/// One request on the shell's socket. `op` names it, and a field it does not
/// name is refused.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    /// The installed themes and the one in use.
    Themes {},
    /// Use an installed theme.
    ApplyTheme {
        /// The theme's ID.
        id: String,
        /// The file name of one of the theme's backgrounds. Left out, never
        /// null, when the theme's own choice stands.
        #[serde(
            default,
            deserialize_with = "deserialize_non_null_string",
            skip_serializing_if = "Option::is_none"
        )]
        background: Option<String>,
    },
    /// Use the next background of the theme in use.
    CycleBackground {},
    /// The person's saved appearance preferences.
    Appearance {},
    /// The size and revision of the person's own wallpaper, or null.
    WallpaperInfo {},
    /// The pixels of the person's own wallpaper, if it is still at this
    /// revision.
    WallpaperData {
        /// The revision [`Request::WallpaperInfo`] gave.
        revision: String,
    },
    /// The person's saved Input preferences.
    InputPreferences {},
    /// The person's saved Power preferences.
    PowerPreferences {},
    /// Where the person left the Agent's surface.
    DrawerPlace {},
    /// Save where the person left the Agent's surface.
    SaveDrawerPlace {
        /// The drawer's width as a part of its display's, or null for the
        /// width it starts with.
        fraction: Option<f64>,
        /// Whether the surface is a window of its own.
        popped: bool,
    },
    /// The apps the person keeps in the dock.
    DockPins {},
    /// Save the apps the person keeps in the dock.
    SaveDockPins {
        /// Their launcher entry IDs, in order, at most [`MAX_DOCK_PINS`].
        pins: Vec<String>,
    },
    /// The person's own launcher entries, and the icons launcher entries
    /// name, drawn.
    LauncherEntries {},
    /// Start the app of a desktop entry, as the person.
    Launch {
        /// The desktop entry's full path.
        desktop: String,
        /// The files or links to open with it, at most [`MAX_LAUNCH_ARGS`].
        /// Left out when there are none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<String>,
    },
    /// Save a screenshot in the person's home. The PNG follows the request
    /// line on the same connection.
    SaveScreenshot {
        /// The time it was taken, which names the file.
        stamp: String,
        /// How many bytes of PNG follow the line.
        bytes: u64,
    },
    /// Open a saved screenshot.
    OpenScreenshot {
        /// Its file name, as the reply to [`Request::SaveScreenshot`] gave it.
        name: String,
    },
    /// The state of audio, Wi-Fi, Bluetooth, and the display's backlight.
    QuickStatus {},
    /// Set the output volume.
    SetVolume {
        /// The volume, in percent.
        percent: u64,
    },
    /// Raise or lower the output volume.
    StepVolume {
        /// The change, in percent.
        delta: i64,
    },
    /// Mute the output, or end its mute.
    ToggleMute {},
    /// Mute the microphone, or end its mute.
    ToggleMicMute {},
    /// Set the display's brightness.
    SetBrightness {
        /// The brightness, in percent.
        percent: u64,
    },
    /// Raise or lower the display's brightness.
    StepBrightness {
        /// The change, in percent.
        delta: i64,
    },
    /// Turn Wi-Fi on or off.
    SetWifiPower {
        /// Whether it is on.
        powered: bool,
    },
    /// Turn Bluetooth on or off.
    SetBluetoothPower {
        /// Whether it is on.
        powered: bool,
    },
    /// Put the machine to sleep, restart it, or turn it off.
    Power {
        /// Which of the three.
        action: PowerAction,
    },
}

/// One request on the person's socket. `op` names it, and a field it does
/// not name is refused.
///
/// Each one is written as the [`Request`] of the same name is, so a client
/// that only launches sends the same line to either socket.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum PersonRequest {
    /// Start the app of a desktop entry, as the person.
    Launch {
        /// The desktop entry's full path.
        desktop: String,
        /// The files or links to open with it, at most [`MAX_LAUNCH_ARGS`].
        /// Left out when there are none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::collections::BTreeSet;

    const REQUEST_VARIANTS: usize = 26;

    fn variant(request: &Request) -> usize {
        match request {
            Request::Themes {} => 0,
            Request::ApplyTheme { .. } => 1,
            Request::CycleBackground {} => 2,
            Request::Appearance {} => 3,
            Request::WallpaperInfo {} => 4,
            Request::WallpaperData { .. } => 5,
            Request::InputPreferences {} => 6,
            Request::PowerPreferences {} => 7,
            Request::DrawerPlace {} => 8,
            Request::SaveDrawerPlace { .. } => 9,
            Request::DockPins {} => 10,
            Request::SaveDockPins { .. } => 11,
            Request::LauncherEntries {} => 12,
            Request::Launch { .. } => 13,
            Request::SaveScreenshot { .. } => 14,
            Request::OpenScreenshot { .. } => 15,
            Request::QuickStatus {} => 16,
            Request::SetVolume { .. } => 17,
            Request::StepVolume { .. } => 18,
            Request::ToggleMute {} => 19,
            Request::ToggleMicMute {} => 20,
            Request::SetBrightness { .. } => 21,
            Request::StepBrightness { .. } => 22,
            Request::SetWifiPower { .. } => 23,
            Request::SetBluetoothPower { .. } => 24,
            Request::Power { .. } => 25,
        }
    }

    const FOOT: &str = "/usr/share/applications/foot.desktop";
    const REVISION: &str = "abababababababababababababababab";

    fn requests_and_their_lines() -> Vec<(Request, Value)> {
        vec![
            (Request::Themes {}, json!({"op": "themes"})),
            (
                Request::ApplyTheme {
                    id: "dark".into(),
                    background: None,
                },
                json!({"op": "apply_theme", "id": "dark"}),
            ),
            (
                Request::ApplyTheme {
                    id: "dark".into(),
                    background: Some("nightwatch.png".into()),
                },
                json!({"op": "apply_theme", "id": "dark", "background": "nightwatch.png"}),
            ),
            (Request::CycleBackground {}, json!({"op": "cycle_background"})),
            (Request::Appearance {}, json!({"op": "appearance"})),
            (Request::WallpaperInfo {}, json!({"op": "wallpaper_info"})),
            (
                Request::WallpaperData {
                    revision: REVISION.into(),
                },
                json!({"op": "wallpaper_data", "revision": REVISION}),
            ),
            (Request::InputPreferences {}, json!({"op": "input_preferences"})),
            (Request::PowerPreferences {}, json!({"op": "power_preferences"})),
            (Request::DrawerPlace {}, json!({"op": "drawer_place"})),
            (
                Request::SaveDrawerPlace {
                    fraction: Some(0.5),
                    popped: true,
                },
                json!({"op": "save_drawer_place", "fraction": 0.5, "popped": true}),
            ),
            (
                Request::SaveDrawerPlace {
                    fraction: None,
                    popped: false,
                },
                json!({"op": "save_drawer_place", "fraction": null, "popped": false}),
            ),
            (Request::DockPins {}, json!({"op": "dock_pins"})),
            (
                Request::SaveDockPins {
                    pins: vec!["foot.desktop".into(), "My App.desktop".into()],
                },
                json!({"op": "save_dock_pins", "pins": ["foot.desktop", "My App.desktop"]}),
            ),
            (
                Request::SaveDockPins { pins: Vec::new() },
                json!({"op": "save_dock_pins", "pins": []}),
            ),
            (Request::LauncherEntries {}, json!({"op": "launcher_entries"})),
            (
                Request::Launch {
                    desktop: FOOT.into(),
                    args: Vec::new(),
                },
                json!({"op": "launch", "desktop": FOOT}),
            ),
            (
                Request::Launch {
                    desktop: FOOT.into(),
                    args: vec!["/home/alex/notes.md".into(), "https://example.org".into()],
                },
                json!({"op": "launch", "desktop": FOOT, "args": ["/home/alex/notes.md", "https://example.org"]}),
            ),
            (
                Request::SaveScreenshot {
                    stamp: "20261204-132244".into(),
                    bytes: 68,
                },
                json!({"op": "save_screenshot", "stamp": "20261204-132244", "bytes": 68}),
            ),
            (
                Request::OpenScreenshot {
                    name: "screenshot-20261204-132244.png".into(),
                },
                json!({"op": "open_screenshot", "name": "screenshot-20261204-132244.png"}),
            ),
            (Request::QuickStatus {}, json!({"op": "quick_status"})),
            (
                Request::SetVolume { percent: 100 },
                json!({"op": "set_volume", "percent": 100}),
            ),
            (
                Request::StepVolume { delta: -5 },
                json!({"op": "step_volume", "delta": -5}),
            ),
            (Request::ToggleMute {}, json!({"op": "toggle_mute"})),
            (Request::ToggleMicMute {}, json!({"op": "toggle_mic_mute"})),
            (
                Request::SetBrightness { percent: 80 },
                json!({"op": "set_brightness", "percent": 80}),
            ),
            (
                Request::StepBrightness { delta: -15 },
                json!({"op": "step_brightness", "delta": -15}),
            ),
            (
                Request::SetWifiPower { powered: false },
                json!({"op": "set_wifi_power", "powered": false}),
            ),
            (
                Request::SetBluetoothPower { powered: true },
                json!({"op": "set_bluetooth_power", "powered": true}),
            ),
            (
                Request::Power {
                    action: PowerAction::Suspend,
                },
                json!({"op": "power", "action": "suspend"}),
            ),
            (
                Request::Power {
                    action: PowerAction::Reboot,
                },
                json!({"op": "power", "action": "reboot"}),
            ),
            (
                Request::Power {
                    action: PowerAction::Poweroff,
                },
                json!({"op": "power", "action": "poweroff"}),
            ),
        ]
    }

    fn person_requests_and_their_lines() -> Vec<(PersonRequest, Value)> {
        vec![
            (
                PersonRequest::Launch {
                    desktop: FOOT.into(),
                    args: Vec::new(),
                },
                json!({"op": "launch", "desktop": FOOT}),
            ),
            (
                PersonRequest::Launch {
                    desktop: FOOT.into(),
                    args: vec!["/home/alex/notes.md".into()],
                },
                json!({"op": "launch", "desktop": FOOT, "args": ["/home/alex/notes.md"]}),
            ),
        ]
    }

    #[test]
    fn every_request_is_written_as_the_line_its_client_wrote_by_hand_and_read_back() {
        let pairs = requests_and_their_lines();
        let covered: BTreeSet<usize> = pairs.iter().map(|(request, _)| variant(request)).collect();
        assert_eq!(covered, (0..REQUEST_VARIANTS).collect::<BTreeSet<_>>());
        for (request, line) in pairs {
            assert_eq!(serde_json::to_value(&request).unwrap(), line, "{request:?}");
            let written = serde_json::to_string(&request).unwrap();
            assert_eq!(serde_json::from_str::<Value>(&written).unwrap(), line, "{written}");
            assert_eq!(serde_json::from_str::<Request>(&written).unwrap(), request, "{written}");
            assert_eq!(
                serde_json::from_value::<Request>(line.clone()).unwrap(),
                request,
                "{line}"
            );
        }
    }

    #[test]
    fn every_person_request_is_written_as_the_request_of_the_same_name() {
        for (request, line) in person_requests_and_their_lines() {
            assert_eq!(serde_json::to_value(&request).unwrap(), line, "{request:?}");
            assert_eq!(serde_json::from_value::<PersonRequest>(line.clone()).unwrap(), request);
            let PersonRequest::Launch { desktop, args } = request;
            assert_eq!(serde_json::to_value(Request::Launch { desktop, args }).unwrap(), line);
        }
    }

    #[test]
    fn a_theme_applied_with_no_background_names_none_and_a_null_one_is_refused() {
        let written = serde_json::to_string(&Request::ApplyTheme {
            id: "nord".into(),
            background: None,
        })
        .unwrap();
        assert!(!written.contains("background"), "{written}");
        assert_eq!(
            serde_json::from_str::<Value>(&written)
                .unwrap()
                .as_object()
                .unwrap()
                .len(),
            2
        );
        assert!(
            serde_json::from_value::<Request>(json!({"op": "apply_theme", "id": "nord", "background": null})).is_err()
        );
        assert!(
            serde_json::from_value::<Request>(json!({"op": "apply_theme", "id": "nord", "background": 7})).is_err()
        );
        assert!(serde_json::from_value::<Request>(json!({"op": "apply_theme"})).is_err());
    }

    #[test]
    fn a_launch_with_no_arguments_names_none_and_one_read_without_them_has_none() {
        let launch = Request::Launch {
            desktop: FOOT.into(),
            args: Vec::new(),
        };
        let written = serde_json::to_string(&launch).unwrap();
        assert!(!written.contains("args"), "{written}");
        assert_eq!(
            serde_json::from_value::<Request>(json!({"op": "launch", "desktop": FOOT, "args": []})).unwrap(),
            launch
        );
        assert_eq!(
            serde_json::from_value::<PersonRequest>(json!({"op": "launch", "desktop": FOOT})).unwrap(),
            PersonRequest::Launch {
                desktop: FOOT.into(),
                args: Vec::new(),
            }
        );
    }

    #[test]
    fn a_saved_drawer_place_always_names_its_fraction_and_reads_a_missing_one_as_none() {
        let written = serde_json::to_string(&Request::SaveDrawerPlace {
            fraction: None,
            popped: true,
        })
        .unwrap();
        assert!(written.contains("\"fraction\":null"), "{written}");
        assert_eq!(
            serde_json::from_value::<Request>(json!({"op": "save_drawer_place", "popped": true})).unwrap(),
            Request::SaveDrawerPlace {
                fraction: None,
                popped: true,
            }
        );
        assert!(serde_json::from_value::<Request>(json!({"op": "save_drawer_place", "fraction": 0.4})).is_err());
    }

    #[test]
    fn a_request_with_an_unknown_field_an_unknown_op_or_a_wrong_type_is_refused() {
        let with_extra = |line: &Value| {
            let mut line = line.clone();
            line["extra"] = json!(true);
            line
        };
        for (_, line) in requests_and_their_lines() {
            let line = with_extra(&line);
            assert!(serde_json::from_value::<Request>(line.clone()).is_err(), "{line}");
        }
        for (_, line) in person_requests_and_their_lines() {
            let line = with_extra(&line);
            assert!(serde_json::from_value::<PersonRequest>(line.clone()).is_err(), "{line}");
        }
        for line in [
            json!({"op": "run", "command": "sh"}),
            json!({"desktop": FOOT}),
            json!({"op": "launch", "desktop": FOOT, "uid": 0}),
            json!({"op": "launch", "desktop": 1}),
            json!({"op": "appearance", "path": "/etc/shadow"}),
            json!({"op": "set_volume", "percent": -5}),
            json!({"op": "set_brightness", "percent": "50"}),
            json!({"op": "set_wifi_power", "powered": "yes"}),
            json!({"op": "power", "action": "rm -rf /"}),
            json!({"op": "power", "action": "Suspend"}),
            json!("appearance"),
        ] {
            assert!(serde_json::from_value::<Request>(line.clone()).is_err(), "{line}");
        }
    }

    #[test]
    fn the_persons_socket_reads_a_launch_and_nothing_else_the_shells_socket_reads() {
        for (request, line) in requests_and_their_lines() {
            let read = serde_json::from_value::<PersonRequest>(line.clone());
            assert_eq!(read.is_ok(), matches!(request, Request::Launch { .. }), "{line}");
        }
    }

    #[test]
    fn a_power_action_is_written_as_its_word() {
        for action in [PowerAction::Suspend, PowerAction::Reboot, PowerAction::Poweroff] {
            assert_eq!(serde_json::to_value(action).unwrap(), json!(action.word()));
            assert_eq!(
                serde_json::from_value::<PowerAction>(json!(action.word())).unwrap(),
                action
            );
        }
    }

    #[test]
    fn each_socket_is_where_the_launcher_service_binds_it() {
        assert_eq!(SHELL_SOCKET, "/run/crowbar-launch/socket");
        assert_eq!(SOCKET_ENV, "CROWBAR_LAUNCH_SOCKET");
        assert_eq!(
            person_socket(1003),
            PathBuf::from("/run/user/1003/crowbar-launcher/socket")
        );
    }

    #[test]
    fn a_callers_socket_is_the_one_named_then_the_runtime_directorys_then_the_accounts() {
        let named = Some(OsString::from("/tmp/elsewhere/socket"));
        let runtime = Some(OsString::from("/run/user/1003"));
        assert_eq!(
            socket_for_caller(named.clone(), runtime.clone(), 1000),
            PathBuf::from("/tmp/elsewhere/socket")
        );
        assert_eq!(
            socket_for_caller(named, None, 1000),
            PathBuf::from("/tmp/elsewhere/socket")
        );
        for unset in [None, Some(OsString::new())] {
            assert_eq!(
                socket_for_caller(unset.clone(), runtime.clone(), 1000),
                person_socket(1003)
            );
            assert_eq!(
                socket_for_caller(unset.clone(), Some(OsString::from("/tmp/runtime")), 1000),
                PathBuf::from("/tmp/runtime/crowbar-launcher/socket")
            );
            assert_eq!(socket_for_caller(unset.clone(), None, 1000), person_socket(1000));
            assert_eq!(
                socket_for_caller(unset, Some(OsString::new()), 1000),
                person_socket(1000)
            );
        }
    }

    #[test]
    fn the_limits_are_the_ones_both_ends_held_before_they_shared_them() {
        assert_eq!(MAX_SHELL_REQUEST_BYTES, 4096);
        assert_eq!(MAX_PERSON_REQUEST_BYTES, 64 * 1024);
        assert_eq!(MAX_REPLY_BYTES, 65_537);
        assert_eq!(MAX_THEMES_REPLY_BYTES, 524_288);
        assert_eq!(MAX_ENTRIES_REPLY_BYTES, 4_194_304);
        assert_eq!(ICON_EDGE, 48);
        assert_eq!(MAX_LAUNCH_ARGS, 64);
        assert_eq!(MAX_LAUNCH_ARG_BYTES, 4096);
        assert_eq!(LAUNCH_TIMEOUT, Duration::from_secs(8));
        assert_eq!(MAX_DOCK_PINS, 32);
    }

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

        let src = include_str!("launcher.rs");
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
