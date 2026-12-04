// SPDX-License-Identifier: MIT
//! Keyboard and pointer input settings actions (`input get`, `input set`).
//!
//! Owns reading and atomic writing of `$XDG_CONFIG_HOME/crowbaros/input.json`
//! (schema 1) and live application through Fulcrum's settings bridge
//! (`CROWBAR_DISPLAY_SOCKET`).

use crate::error::ActionError;
use crate::fulcrum::{FulcrumBridge, FulcrumError, SocketFulcrumBridge};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// Schema version of `$XDG_CONFIG_HOME/crowbaros/input.json`.
pub const INPUT_SCHEMA_VERSION: u32 = 1;

const MAX_INPUT_BYTES: u64 = 64 * 1024;

/// Validation bounds aligned with Fulcrum's `configure_input` handler.
pub const MAX_LAYOUT_LEN: usize = 32;
pub const REPEAT_RATE_MIN: i32 = 10;
pub const REPEAT_RATE_MAX: i32 = 80;
pub const REPEAT_DELAY_MIN: i32 = 150;
pub const REPEAT_DELAY_MAX: i32 = 1000;
pub const POINTER_SPEED_MIN: i32 = -10;
pub const POINTER_SPEED_MAX: i32 = 10;

/// Common keyboard layouts surfaced as presets in Studio Settings.
pub const LAYOUTS: [(&str, &str); 8] = [
    ("us", "English (US)"),
    ("gb", "English (UK)"),
    ("de", "German"),
    ("fr", "French"),
    ("es", "Spanish"),
    ("ca", "Canadian"),
    ("se", "Swedish"),
    ("jp", "Japanese"),
];

pub const REPEAT_RATES: [i32; 5] = [15, 25, 35, 50, 65];
pub const REPEAT_DELAYS: [i32; 5] = [150, 200, 300, 450, 600];
pub const POINTER_SPEEDS: [(i32, &str); 5] = [(-6, "Slow"), (-3, "Slower"), (0, "Default"), (4, "Faster"), (8, "Fast")];

/// Strict schema-1 on-disk model for `$XDG_CONFIG_HOME/crowbaros/input.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputSettings {
    pub schema_version: u32,
    pub layout: String,
    pub repeat_rate: i32,
    pub repeat_delay: i32,
    pub pointer_speed: i32,
    pub natural_scroll: bool,
}

impl Default for InputSettings {
    fn default() -> Self {
        Self {
            schema_version: INPUT_SCHEMA_VERSION,
            layout: "us".into(),
            repeat_rate: 25,
            repeat_delay: 200,
            pointer_speed: 0,
            natural_scroll: false,
        }
    }
}

impl InputSettings {
    /// Validates every field against Fulcrum's accepted bounds and syntax.
    pub fn validate(&self) -> Result<(), ActionError> {
        if self.schema_version != INPUT_SCHEMA_VERSION {
            return Err(ActionError::invalid_input(format!(
                "Unsupported input schema {} (expected {}).",
                self.schema_version, INPUT_SCHEMA_VERSION
            )));
        }
        validate_layout_syntax(&self.layout)?;
        validate_repeat_rate(self.repeat_rate)?;
        validate_repeat_delay(self.repeat_delay)?;
        validate_pointer_speed(self.pointer_speed)?;
        Ok(())
    }
}

/// Validates XKB layout identifier syntax (matching Fulcrum's `configure_input`
/// parser) without consulting the local `evdev.lst` registry.
pub fn validate_layout_syntax(layout: &str) -> Result<(), ActionError> {
    if layout.is_empty()
        || layout.len() > MAX_LAYOUT_LEN
        || !layout
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
    {
        return Err(ActionError::invalid_input(format!(
            "Invalid keyboard layout '{layout}': must be 1 to {MAX_LAYOUT_LEN} lowercase ASCII letters, digits, '-' or '_'."
        )));
    }
    Ok(())
}

/// Validates layout syntax and checks that the layout exists in the installed
/// XKB `! layout` registry (used for new offline layout requests when Fulcrum
/// is not available to compile the keymap).
pub fn validate_layout(layout: &str) -> Result<(), ActionError> {
    validate_layout_syntax(layout)?;
    if !is_known_xkb_layout(layout) {
        return Err(ActionError::invalid_input(format!(
            "Unknown keyboard layout '{layout}': not listed in installed XKB layouts."
        )));
    }
    Ok(())
}

fn xkb_evdev_lst_path() -> PathBuf {
    let root = std::env::var_os("XKB_CONFIG_ROOT")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/share/X11/xkb"));
    root.join("rules/evdev.lst")
}

/// Checks whether `layout` is listed under `! layout` in XKB's `rules/evdev.lst`,
/// falling back to the built-in [`LAYOUTS`] presets if `evdev.lst` is absent.
fn is_known_xkb_layout(layout: &str) -> bool {
    let Ok(contents) = fs::read_to_string(xkb_evdev_lst_path()) else {
        return LAYOUTS.iter().any(|(code, _)| *code == layout);
    };
    let mut in_layout_section = false;
    let mut saw_layout_section = false;
    for line in contents.lines() {
        if let Some(section) = line.strip_prefix('!') {
            in_layout_section = section.trim() == "layout";
            if in_layout_section {
                saw_layout_section = true;
            }
            continue;
        }
        if in_layout_section && line.split_whitespace().next() == Some(layout) {
            return true;
        }
    }
    if !saw_layout_section {
        return LAYOUTS.iter().any(|(code, _)| *code == layout);
    }
    false
}

pub fn validate_repeat_rate(rate: i32) -> Result<(), ActionError> {
    if !(REPEAT_RATE_MIN..=REPEAT_RATE_MAX).contains(&rate) {
        return Err(ActionError::invalid_input(format!(
            "Invalid repeat_rate {rate}: must be between {REPEAT_RATE_MIN} and {REPEAT_RATE_MAX} keys per second."
        )));
    }
    Ok(())
}

pub fn validate_repeat_delay(delay: i32) -> Result<(), ActionError> {
    if !(REPEAT_DELAY_MIN..=REPEAT_DELAY_MAX).contains(&delay) {
        return Err(ActionError::invalid_input(format!(
            "Invalid repeat_delay {delay}: must be between {REPEAT_DELAY_MIN} and {REPEAT_DELAY_MAX} milliseconds."
        )));
    }
    Ok(())
}

pub fn validate_pointer_speed(speed: i32) -> Result<(), ActionError> {
    if !(POINTER_SPEED_MIN..=POINTER_SPEED_MAX).contains(&speed) {
        return Err(ActionError::invalid_input(format!(
            "Invalid pointer_speed {speed}: must be between {POINTER_SPEED_MIN} and {POINTER_SPEED_MAX}."
        )));
    }
    Ok(())
}

/// Typed answer returned by `input get` and `input set`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Input {
    pub layout: String,
    pub repeat_rate: i32,
    pub repeat_delay: i32,
    pub pointer_speed: i32,
    pub natural_scroll: bool,
    pub live: bool,
}

impl Input {
    pub fn from_settings(settings: &InputSettings, live: bool) -> Self {
        Self {
            layout: settings.layout.clone(),
            repeat_rate: settings.repeat_rate,
            repeat_delay: settings.repeat_delay,
            pointer_speed: settings.pointer_speed,
            natural_scroll: settings.natural_scroll,
            live,
        }
    }

    pub fn to_settings(&self) -> InputSettings {
        InputSettings {
            schema_version: INPUT_SCHEMA_VERSION,
            layout: self.layout.clone(),
            repeat_rate: self.repeat_rate,
            repeat_delay: self.repeat_delay,
            pointer_speed: self.pointer_speed,
            natural_scroll: self.natural_scroll,
        }
    }
}

/// Typed arguments for `input get` (none).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputGetArgs {}

fn deserialize_some<'de, T, D>(deserializer: D) -> Result<Option<T>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/// Typed arguments for `input set`. At least one field must be specified.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputSetArgs {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_some"
    )]
    pub layout: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_some"
    )]
    pub repeat_rate: Option<i32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_some"
    )]
    pub repeat_delay: Option<i32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_some"
    )]
    pub pointer_speed: Option<i32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_some"
    )]
    pub natural_scroll: Option<bool>,
}

impl InputSetArgs {
    pub fn is_empty(&self) -> bool {
        self.layout.is_none()
            && self.repeat_rate.is_none()
            && self.repeat_delay.is_none()
            && self.pointer_speed.is_none()
            && self.natural_scroll.is_none()
    }

    pub fn validate(&self) -> Result<(), ActionError> {
        if self.is_empty() {
            return Err(ActionError::invalid_input(
                "Provide at least one setting to change: layout, repeat_rate, repeat_delay, pointer_speed, or natural_scroll.",
            ));
        }
        if let Some(layout) = &self.layout {
            validate_layout_syntax(layout)?;
        }
        if let Some(rate) = self.repeat_rate {
            validate_repeat_rate(rate)?;
        }
        if let Some(delay) = self.repeat_delay {
            validate_repeat_delay(delay)?;
        }
        if let Some(speed) = self.pointer_speed {
            validate_pointer_speed(speed)?;
        }
        Ok(())
    }
}

/// Filesystem paths for input settings (`$XDG_CONFIG_HOME/crowbaros/input.json`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputPaths {
    config_dir: PathBuf,
}

impl InputPaths {
    /// Resolve paths for the current person's account (`$XDG_CONFIG_HOME/crowbaros`,
    /// falling back to `$HOME/.config/crowbaros`).
    pub fn for_user() -> Result<Self, ActionError> {
        let xdg_config_dir = crowbar_fs::xdg_config_dir()
            .map_err(|_| ActionError::unavailable("Cannot find your configuration directory."))?;
        Ok(Self {
            config_dir: xdg_config_dir.join("crowbaros"),
        })
    }

    /// Construct isolated paths rooted in `config_dir`.
    pub fn in_dir(config_dir: PathBuf) -> Self {
        Self { config_dir }
    }

    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    pub fn input_path(&self) -> PathBuf {
        self.config_dir.join("input.json")
    }

    pub fn lock_path(&self) -> PathBuf {
        self.config_dir.join("input.lock")
    }
}

/// Load the raw schema-1 `input.json` settings, returning `Ok(None)` when the
/// file does not exist yet.
pub fn load_saved(paths: &InputPaths) -> Result<Option<InputSettings>, ActionError> {
    let path = paths.input_path();
    let bytes = match crowbar_fs::read_regular_bounded(&path, MAX_INPUT_BYTES) {
        Ok(bytes) => bytes,
        Err(crowbar_fs::ReadError::NotFound(_)) => return Ok(None),
        Err(crowbar_fs::ReadError::TooLarge { .. }) => {
            return Err(ActionError::corrupt_state(
                "Input settings exceed the 64 KiB limit; file left unchanged.",
            ));
        }
        Err(crowbar_fs::ReadError::Io(source)) if source.kind() == std::io::ErrorKind::PermissionDenied => {
            return Err(ActionError::permission_denied(format!(
                "Cannot read input settings: {source}"
            )));
        }
        Err(e) => return Err(ActionError::io(format!("Cannot read input settings: {e}"))),
    };
    let parsed: InputSettings = serde_json::from_slice(&bytes)
        .map_err(|e| ActionError::corrupt_state(format!("Input settings are invalid; file left unchanged: {e}")))?;
    if parsed.schema_version != INPUT_SCHEMA_VERSION {
        return Err(ActionError::corrupt_state(format!(
            "Input settings use schema {}. This version supports schema {}; file left unchanged.",
            parsed.schema_version, INPUT_SCHEMA_VERSION
        )));
    }
    parsed.validate().map_err(|e| {
        ActionError::corrupt_state(format!(
            "Input settings contain an out-of-range value; file left unchanged: {}",
            e.message
        ))
    })?;
    Ok(Some(parsed))
}

/// Read current input settings (`input get`), querying Fulcrum's settings bridge
/// from the environment when available and falling back to `input.json`.
pub fn get(paths: &InputPaths) -> Result<Input, ActionError> {
    get_with(paths, &SocketFulcrumBridge::from_env())
}

/// Read current input settings (`input get`) using an explicit [`FulcrumBridge`].
pub fn get_with(paths: &InputPaths, bridge: &dyn FulcrumBridge) -> Result<Input, ActionError> {
    match bridge.load_input_config() {
        Ok(live) => Ok(Input::from_settings(&live, true)),
        Err(err) if err.is_unavailable_or_not_configured() => {
            let saved = load_saved(paths)?.unwrap_or_default();
            Ok(Input::from_settings(&saved, false))
        }
        Err(err) => Err(err.into_action_error()),
    }
}

/// Apply a partial input settings change (`input set`) using Fulcrum's settings
/// bridge from the environment when available.
pub fn set(paths: &InputPaths, args: &InputSetArgs) -> Result<Input, ActionError> {
    set_with(paths, args, &SocketFulcrumBridge::from_env())
}

fn write_error(config_dir: &Path, error: std::io::Error) -> ActionError {
    let folder = config_dir.display();
    if error.kind() == std::io::ErrorKind::PermissionDenied {
        ActionError::permission_denied(format!("Cannot write input settings in {folder}: {error}"))
    } else {
        ActionError::io(format!("Cannot save input settings in {folder}: {error}"))
    }
}

fn acquire_lock(lock: &fs::File) -> Result<(), ActionError> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(()),
            Err(fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            Err(_) => {
                return Err(ActionError::conflict(
                    "Another input settings save is in progress. Try again.",
                ));
            }
        }
    }
}

/// Apply a partial input settings change (`input set`) with an explicit
/// [`FulcrumBridge`].
///
/// Validates input first, acquires `input.lock`, stages the complete schema-1
/// JSON into a private `0600` temp file, applies live via Fulcrum when
/// configured, and atomically renames `input.json` into place (rolling back
/// Fulcrum if the rename fails).
pub fn set_with(paths: &InputPaths, args: &InputSetArgs, bridge: &dyn FulcrumBridge) -> Result<Input, ActionError> {
    args.validate()?;

    let parent = paths.config_dir();
    let input_path = paths.input_path();
    crowbar_fs::ensure_dir(parent, 0o700).map_err(|e| write_error(parent, e))?;

    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(paths.lock_path())
        .map_err(|e| write_error(parent, e))?;
    acquire_lock(&lock)?;

    // Reject corrupt existing state before touching Fulcrum or the file.
    let saved = load_saved(paths)?;
    let previous_live = match bridge.load_input_config() {
        Ok(live) => Some(live),
        Err(FulcrumError::NotConfigured(_)) => None,
        Err(err) => return Err(err.into_action_error()),
    };

    // When offline (no live Fulcrum bridge to compile the XKB keymap), check any
    // newly requested layout against the local XKB registry before staging.
    if previous_live.is_none()
        && let Some(layout) = &args.layout
    {
        validate_layout(layout)?;
    }

    let mut next = previous_live.clone().or(saved).unwrap_or_default();
    if let Some(layout) = &args.layout {
        next.layout = layout.clone();
    }
    if let Some(rate) = args.repeat_rate {
        next.repeat_rate = rate;
    }
    if let Some(delay) = args.repeat_delay {
        next.repeat_delay = delay;
    }
    if let Some(speed) = args.pointer_speed {
        next.pointer_speed = speed;
    }
    if let Some(natural) = args.natural_scroll {
        next.natural_scroll = natural;
    }
    next.schema_version = INPUT_SCHEMA_VERSION;
    next.validate()?;

    let (temp, mut file) =
        crowbar_fs::create_private_temp(parent, "input", 0o600).map_err(|e| write_error(parent, e))?;
    let commit = (|| -> Result<bool, ActionError> {
        let bytes = serde_json::to_vec_pretty(&next).map_err(|e| ActionError::internal(e.to_string()))?;
        file.write_all(&bytes)
            .and_then(|_| file.write_all(b"\n"))
            .and_then(|_| file.sync_all())
            .map_err(|e| write_error(parent, e))?;
        drop(file);

        let live = match bridge.configure_input(&next) {
            Ok(()) => true,
            Err(FulcrumError::NotConfigured(_)) => {
                if let Some(layout) = &args.layout {
                    validate_layout(layout)?;
                }
                false
            }
            Err(err) => return Err(err.into_action_error()),
        };

        if let Err(e) = fs::rename(&temp, &input_path) {
            if live && let Some(prev) = &previous_live {
                return Err(ActionError::io(match bridge.configure_input(prev) {
                    Ok(()) => format!("Could not save input settings; live input settings were restored: {e}"),
                    Err(rb) => format!(
                        "Could not save input settings ({e}); live input settings could not be restored ({}).",
                        rb.message()
                    ),
                }));
            }
            return Err(write_error(parent, e));
        }
        let _ = crowbar_fs::sync_parent_dir(&input_path);
        Ok(live)
    })();
    let _ = fs::remove_file(temp);
    let live = commit?;

    Ok(Input::from_settings(&next, live))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorKind;
    use crate::power::PowerSettings;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct Fixture {
        root: PathBuf,
        paths: InputPaths,
    }

    impl Fixture {
        fn new(label: &str) -> Self {
            let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let root =
                std::env::temp_dir().join(format!("cb-actions-input-{label}-{}-{stamp}-{id}", std::process::id()));
            let paths = InputPaths::in_dir(root.join("xdg/crowbaros"));
            Self { root, paths }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    struct FakeBridge {
        state: Mutex<InputSettings>,
        configured: bool,
        reject_with: Option<String>,
        unavailable: bool,
    }

    impl FakeBridge {
        fn live(initial: InputSettings) -> Self {
            Self {
                state: Mutex::new(initial),
                configured: true,
                reject_with: None,
                unavailable: false,
            }
        }

        fn offline() -> Self {
            Self {
                state: Mutex::new(InputSettings::default()),
                configured: false,
                reject_with: None,
                unavailable: false,
            }
        }
    }

    impl FulcrumBridge for FakeBridge {
        fn load_input_config(&self) -> Result<InputSettings, FulcrumError> {
            if !self.configured {
                return Err(FulcrumError::NotConfigured("offline".into()));
            }
            if self.unavailable {
                return Err(FulcrumError::Unavailable("bridge down".into()));
            }
            Ok(self.state.lock().unwrap().clone())
        }

        fn configure_input(&self, settings: &InputSettings) -> Result<(), FulcrumError> {
            if !self.configured {
                return Err(FulcrumError::NotConfigured("offline".into()));
            }
            if self.unavailable {
                return Err(FulcrumError::Unavailable("bridge down".into()));
            }
            if let Some(msg) = &self.reject_with {
                return Err(FulcrumError::Rejected(msg.clone()));
            }
            *self.state.lock().unwrap() = settings.clone();
            Ok(())
        }

        fn load_power_config(&self) -> Result<PowerSettings, FulcrumError> {
            Err(FulcrumError::NotConfigured("unused".into()))
        }

        fn configure_power(&self, _: &PowerSettings) -> Result<(), FulcrumError> {
            Err(FulcrumError::NotConfigured("unused".into()))
        }
    }

    #[test]
    fn get_returns_defaults_when_uninitialized_without_creating_files() {
        let fx = Fixture::new("defaults");
        let got = get_with(&fx.paths, &FakeBridge::offline()).unwrap();
        assert_eq!(
            got,
            Input {
                layout: "us".into(),
                repeat_rate: 25,
                repeat_delay: 200,
                pointer_speed: 0,
                natural_scroll: false,
                live: false,
            }
        );
        assert!(!fx.paths.input_path().exists());
    }

    #[test]
    fn set_writes_private_schema_1_json_and_merges_partial_updates() {
        let fx = Fixture::new("partial");
        let offline = FakeBridge::offline();

        let first = set_with(
            &fx.paths,
            &InputSetArgs {
                layout: Some("de".into()),
                repeat_rate: Some(50),
                natural_scroll: Some(true),
                ..Default::default()
            },
            &offline,
        )
        .unwrap();
        assert_eq!(first.layout, "de");
        assert_eq!(first.repeat_rate, 50);
        assert_eq!(first.repeat_delay, 200);
        assert_eq!(first.pointer_speed, 0);
        assert!(first.natural_scroll);
        assert!(!first.live);

        let mode = fs::metadata(fx.paths.input_path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        // Partial update keeps previous values.
        let second = set_with(
            &fx.paths,
            &InputSetArgs {
                pointer_speed: Some(-6),
                repeat_delay: Some(300),
                ..Default::default()
            },
            &offline,
        )
        .unwrap();
        assert_eq!(second.layout, "de");
        assert_eq!(second.repeat_rate, 50);
        assert_eq!(second.repeat_delay, 300);
        assert_eq!(second.pointer_speed, -6);
        assert!(second.natural_scroll);

        assert_eq!(get_with(&fx.paths, &offline).unwrap(), second);
    }

    #[test]
    fn bad_values_are_refused_and_leave_file_and_bridge_unchanged() {
        let fx = Fixture::new("bad-values");
        let bridge = FakeBridge::live(InputSettings::default());
        set_with(
            &fx.paths,
            &InputSetArgs {
                layout: Some("gb".into()),
                repeat_rate: Some(35),
                ..Default::default()
            },
            &bridge,
        )
        .unwrap();
        let before_bytes = fs::read(fx.paths.input_path()).unwrap();
        let before_live = bridge.state.lock().unwrap().clone();

        for bad in [
            InputSetArgs::default(),
            InputSetArgs {
                layout: Some("".into()),
                ..Default::default()
            },
            InputSetArgs {
                layout: Some("US!".into()),
                ..Default::default()
            },
            InputSetArgs {
                layout: Some("a".repeat(33)),
                ..Default::default()
            },
            InputSetArgs {
                repeat_rate: Some(9),
                ..Default::default()
            },
            InputSetArgs {
                repeat_rate: Some(81),
                ..Default::default()
            },
            InputSetArgs {
                repeat_delay: Some(149),
                ..Default::default()
            },
            InputSetArgs {
                repeat_delay: Some(1001),
                ..Default::default()
            },
            InputSetArgs {
                pointer_speed: Some(-11),
                ..Default::default()
            },
            InputSetArgs {
                pointer_speed: Some(11),
                ..Default::default()
            },
        ] {
            let err = set_with(&fx.paths, &bad, &bridge).unwrap_err();
            assert_eq!(err.kind, ErrorKind::InvalidInput, "args={bad:?} err={err:?}");
            assert_eq!(fs::read(fx.paths.input_path()).unwrap(), before_bytes);
            assert_eq!(*bridge.state.lock().unwrap(), before_live);
        }

        // Unknown XKB layout is refused offline before writing disk.
        let offline = FakeBridge::offline();
        let err = set_with(
            &fx.paths,
            &InputSetArgs {
                layout: Some("definitely-not-a-layout".into()),
                ..Default::default()
            },
            &offline,
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
        assert_eq!(fs::read(fx.paths.input_path()).unwrap(), before_bytes);
    }

    #[test]
    fn saved_or_live_non_preset_layout_still_reads_and_can_be_replaced() {
        let fx = Fixture::new("non-preset-layout");
        // Write a valid-syntax layout not in the 8 built-in UI presets.
        let saved = InputSettings {
            layout: "custom_layout".into(),
            ..InputSettings::default()
        };
        fs::create_dir_all(fx.paths.config_dir()).unwrap();
        fs::write(fx.paths.input_path(), serde_json::to_vec_pretty(&saved).unwrap()).unwrap();

        // Reading saved file and replacing it with a valid layout must both succeed.
        let offline = FakeBridge::offline();
        assert_eq!(get_with(&fx.paths, &offline).unwrap().layout, "custom_layout");
        let replaced = set_with(
            &fx.paths,
            &InputSetArgs {
                layout: Some("us".into()),
                ..Default::default()
            },
            &offline,
        )
        .unwrap();
        assert_eq!(replaced.layout, "us");

        // Live Fulcrum bridge reporting a non-preset layout is also accepted on get and set.
        let live = FakeBridge::live(InputSettings {
            layout: "custom_layout".into(),
            ..InputSettings::default()
        });
        assert_eq!(get_with(&fx.paths, &live).unwrap().layout, "custom_layout");
        let updated = set_with(
            &fx.paths,
            &InputSetArgs {
                layout: Some("custom_layout".into()),
                ..Default::default()
            },
            &live,
        )
        .unwrap();
        assert_eq!(updated.layout, "custom_layout");
        assert!(updated.live);
    }

    #[test]
    fn bridge_disappearing_between_read_and_configure_still_validates_layout_offline() {
        struct DisappearingBridge;
        impl FulcrumBridge for DisappearingBridge {
            fn load_input_config(&self) -> Result<InputSettings, FulcrumError> {
                Ok(InputSettings::default())
            }
            fn configure_input(&self, _: &InputSettings) -> Result<(), FulcrumError> {
                Err(FulcrumError::NotConfigured("socket vanished".into()))
            }
            fn load_power_config(&self) -> Result<PowerSettings, FulcrumError> {
                Err(FulcrumError::NotConfigured("unused".into()))
            }
            fn configure_power(&self, _: &PowerSettings) -> Result<(), FulcrumError> {
                Err(FulcrumError::NotConfigured("unused".into()))
            }
        }

        let fx = Fixture::new("vanishing-bridge");
        let err = set_with(
            &fx.paths,
            &InputSetArgs {
                layout: Some("definitely-not-a-layout".into()),
                ..Default::default()
            },
            &DisappearingBridge,
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
        assert!(!fx.paths.input_path().exists());
    }

    #[test]
    fn fulcrum_rejection_and_corrupt_file_leave_disk_unchanged() {
        let fx = Fixture::new("reject-and-corrupt");
        let ok_bridge = FakeBridge::live(InputSettings::default());
        set_with(
            &fx.paths,
            &InputSetArgs {
                layout: Some("fr".into()),
                ..Default::default()
            },
            &ok_bridge,
        )
        .unwrap();
        let before = fs::read(fx.paths.input_path()).unwrap();

        let rejecting = FakeBridge {
            state: Mutex::new(ok_bridge.state.lock().unwrap().clone()),
            configured: true,
            reject_with: Some("invalid keyboard layout \"se\"".into()),
            unavailable: false,
        };
        let err = set_with(
            &fx.paths,
            &InputSetArgs {
                layout: Some("se".into()),
                ..Default::default()
            },
            &rejecting,
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
        assert!(err.message.contains("invalid keyboard layout"));
        assert_eq!(fs::read(fx.paths.input_path()).unwrap(), before);

        // Corrupt input.json is refused and untouched.
        fs::write(fx.paths.input_path(), b"{broken").unwrap();
        let err = get_with(&fx.paths, &FakeBridge::offline()).unwrap_err();
        assert_eq!(err.kind, ErrorKind::CorruptState);
        let err = set_with(
            &fx.paths,
            &InputSetArgs {
                layout: Some("us".into()),
                ..Default::default()
            },
            &FakeBridge::offline(),
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::CorruptState);
        assert_eq!(fs::read(fx.paths.input_path()).unwrap(), b"{broken");
    }

    #[test]
    fn unwritable_config_dir_fails_before_touching_fulcrum() {
        let fx = Fixture::new("unwritable");
        let blocker = fx.root.join("not-a-dir");
        fs::create_dir_all(&fx.root).unwrap();
        fs::write(&blocker, b"blocker").unwrap();
        let bad_paths = InputPaths::in_dir(blocker);

        let bridge = FakeBridge::live(InputSettings::default());
        let err = set_with(
            &bad_paths,
            &InputSetArgs {
                layout: Some("gb".into()),
                ..Default::default()
            },
            &bridge,
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::IoError);
        assert_eq!(bridge.state.lock().unwrap().layout, "us");
    }

    #[test]
    fn explicit_null_field_is_rejected_by_deserializer_and_partial_roundtrips() {
        for raw in [
            r#"{"layout":null,"pointer_speed":3}"#,
            r#"{"repeat_rate":null,"pointer_speed":3}"#,
            r#"{"repeat_delay":null,"pointer_speed":3}"#,
            r#"{"pointer_speed":null,"layout":"gb"}"#,
            r#"{"natural_scroll":null,"layout":"gb"}"#,
        ] {
            assert!(
                serde_json::from_str::<InputSetArgs>(raw).is_err(),
                "explicit null must be rejected: {raw}"
            );
        }

        let one_field = InputSetArgs {
            pointer_speed: Some(3),
            ..Default::default()
        };
        let encoded = serde_json::to_value(&one_field).unwrap();
        assert_eq!(encoded, serde_json::json!({"pointer_speed": 3}));
        let decoded: InputSetArgs = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, one_field);
    }
}
