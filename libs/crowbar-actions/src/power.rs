// SPDX-License-Identifier: MIT
//! Power & Lock idle timeout settings actions (`power get`, `power set`), and
//! the machine's power acts as root (`power restart`, `power off`, `power
//! sleep`).
//!
//! Owns reading and atomic writing of `$XDG_CONFIG_HOME/crowbaros/power.json`
//! (schema 1) and live application through Fulcrum's settings bridge
//! (`CROWBAR_DISPLAY_SOCKET`). The power acts go to Base's root helper, which
//! carries one out only on the person's yes at Fulcrum's ask (ADR 0054).

use crate::error::ActionError;
use crate::fulcrum::{FulcrumBridge, FulcrumError, SocketFulcrumBridge};
use crate::root_helper;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// Schema version of `$XDG_CONFIG_HOME/crowbaros/power.json`.
pub const POWER_SCHEMA_VERSION: u32 = 1;

const MAX_POWER_BYTES: u64 = 64 * 1024;

/// Validation bounds aligned with Fulcrum's `configure_power` handler.
pub const LOCK_AFTER_MAX_SECS: u32 = 7200;
pub const SUSPEND_AFTER_MAX_SECS: u32 = 14400;

/// Common idle lock timeout presets surfaced in Studio Settings.
pub const LOCK_TIMEOUTS: [(u32, &str); 6] = [
    (0, "Never"),
    (120, "2 minutes"),
    (300, "5 minutes"),
    (600, "10 minutes"),
    (900, "15 minutes"),
    (1800, "30 minutes"),
];

/// Common idle suspend timeout presets surfaced in Studio Settings.
pub const SUSPEND_TIMEOUTS: [(u32, &str); 5] = [
    (0, "Never"),
    (900, "15 minutes"),
    (1800, "30 minutes"),
    (3600, "1 hour"),
    (7200, "2 hours"),
];

/// Strict schema-1 on-disk model for `$XDG_CONFIG_HOME/crowbaros/power.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PowerSettings {
    pub schema_version: u32,
    pub lock_after_secs: u32,
    pub suspend_after_secs: u32,
}

impl Default for PowerSettings {
    fn default() -> Self {
        Self {
            schema_version: POWER_SCHEMA_VERSION,
            lock_after_secs: 300,
            suspend_after_secs: 0,
        }
    }
}

impl PowerSettings {
    /// Validates every field against Fulcrum's accepted bounds.
    pub fn validate(&self) -> Result<(), ActionError> {
        if self.schema_version != POWER_SCHEMA_VERSION {
            return Err(ActionError::invalid_input(format!(
                "Unsupported power schema {} (expected {}).",
                self.schema_version, POWER_SCHEMA_VERSION
            )));
        }
        validate_lock_after_secs(self.lock_after_secs)?;
        validate_suspend_after_secs(self.suspend_after_secs)?;
        Ok(())
    }
}

pub fn validate_lock_after_secs(secs: u32) -> Result<(), ActionError> {
    if secs > LOCK_AFTER_MAX_SECS {
        return Err(ActionError::invalid_input(format!(
            "Invalid lock_after_secs {secs}: must be between 0 and {LOCK_AFTER_MAX_SECS} seconds (0 disables automatic lock)."
        )));
    }
    Ok(())
}

pub fn validate_suspend_after_secs(secs: u32) -> Result<(), ActionError> {
    if secs > SUSPEND_AFTER_MAX_SECS {
        return Err(ActionError::invalid_input(format!(
            "Invalid suspend_after_secs {secs}: must be between 0 and {SUSPEND_AFTER_MAX_SECS} seconds (0 disables automatic suspend)."
        )));
    }
    Ok(())
}

/// Human-readable label for a power/lock idle timeout in seconds.
pub fn format_timeout(secs: u32) -> String {
    if secs == 0 {
        "Never".into()
    } else if secs < 60 {
        format!("{secs} seconds")
    } else if secs.is_multiple_of(3600) {
        let h = secs / 3600;
        if h == 1 { "1 hour".into() } else { format!("{h} hours") }
    } else if secs.is_multiple_of(60) {
        let m = secs / 60;
        if m == 1 {
            "1 minute".into()
        } else {
            format!("{m} minutes")
        }
    } else {
        format!("{secs} seconds")
    }
}

/// Typed answer returned by `power get` and `power set`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Power {
    pub lock_after_secs: u32,
    pub suspend_after_secs: u32,
    pub live: bool,
}

impl Power {
    pub fn from_settings(settings: &PowerSettings, live: bool) -> Self {
        Self {
            lock_after_secs: settings.lock_after_secs,
            suspend_after_secs: settings.suspend_after_secs,
            live,
        }
    }

    pub fn to_settings(&self) -> PowerSettings {
        PowerSettings {
            schema_version: POWER_SCHEMA_VERSION,
            lock_after_secs: self.lock_after_secs,
            suspend_after_secs: self.suspend_after_secs,
        }
    }
}

/// Typed arguments for `power get` (none).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PowerGetArgs {}

fn deserialize_some<'de, T, D>(deserializer: D) -> Result<Option<T>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/// Typed arguments for `power set`. At least one field must be specified.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PowerSetArgs {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_some"
    )]
    pub lock_after_secs: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_some"
    )]
    pub suspend_after_secs: Option<u32>,
}

impl PowerSetArgs {
    pub fn is_empty(&self) -> bool {
        self.lock_after_secs.is_none() && self.suspend_after_secs.is_none()
    }

    pub fn validate(&self) -> Result<(), ActionError> {
        if self.is_empty() {
            return Err(ActionError::invalid_input(
                "Provide at least one setting to change: lock_after_secs or suspend_after_secs.",
            ));
        }
        if let Some(secs) = self.lock_after_secs {
            validate_lock_after_secs(secs)?;
        }
        if let Some(secs) = self.suspend_after_secs {
            validate_suspend_after_secs(secs)?;
        }
        Ok(())
    }
}

/// Filesystem paths for power settings (`$XDG_CONFIG_HOME/crowbaros/power.json`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PowerPaths {
    config_dir: PathBuf,
}

impl PowerPaths {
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

    pub fn power_path(&self) -> PathBuf {
        self.config_dir.join("power.json")
    }

    pub fn lock_path(&self) -> PathBuf {
        self.config_dir.join("power.lock")
    }
}

/// Load the raw schema-1 `power.json` settings, returning `Ok(None)` when the
/// file does not exist yet.
pub fn load_saved(paths: &PowerPaths) -> Result<Option<PowerSettings>, ActionError> {
    let path = paths.power_path();
    let bytes = match crowbar_fs::read_regular_bounded(&path, MAX_POWER_BYTES) {
        Ok(bytes) => bytes,
        Err(crowbar_fs::ReadError::NotFound(_)) => return Ok(None),
        Err(crowbar_fs::ReadError::TooLarge { .. }) => {
            return Err(ActionError::corrupt_state(
                "Power settings exceed the 64 KiB limit; file left unchanged.",
            ));
        }
        Err(crowbar_fs::ReadError::Io(source)) if source.kind() == std::io::ErrorKind::PermissionDenied => {
            return Err(ActionError::permission_denied(format!(
                "Cannot read power settings: {source}"
            )));
        }
        Err(e) => return Err(ActionError::io(format!("Cannot read power settings: {e}"))),
    };
    let parsed: PowerSettings = serde_json::from_slice(&bytes)
        .map_err(|e| ActionError::corrupt_state(format!("Power settings are invalid; file left unchanged: {e}")))?;
    if parsed.schema_version != POWER_SCHEMA_VERSION {
        return Err(ActionError::corrupt_state(format!(
            "Power settings use schema {}. This version supports schema {}; file left unchanged.",
            parsed.schema_version, POWER_SCHEMA_VERSION
        )));
    }
    parsed.validate().map_err(|e| {
        ActionError::corrupt_state(format!(
            "Power settings contain an out-of-range value; file left unchanged: {}",
            e.message
        ))
    })?;
    Ok(Some(parsed))
}

/// Read current power settings (`power get`), querying Fulcrum's settings bridge
/// from the environment when available and falling back to `power.json`.
pub fn get(paths: &PowerPaths) -> Result<Power, ActionError> {
    get_with(paths, &SocketFulcrumBridge::from_env())
}

/// Read current power settings (`power get`) using an explicit [`FulcrumBridge`].
pub fn get_with(paths: &PowerPaths, bridge: &dyn FulcrumBridge) -> Result<Power, ActionError> {
    match bridge.load_power_config() {
        Ok(live) => Ok(Power::from_settings(&live, true)),
        Err(err) if err.is_unavailable_or_not_configured() => {
            let saved = load_saved(paths)?.unwrap_or_default();
            Ok(Power::from_settings(&saved, false))
        }
        Err(err) => Err(err.into_action_error()),
    }
}

/// Apply a partial power settings change (`power set`) using Fulcrum's settings
/// bridge from the environment when available.
pub fn set(paths: &PowerPaths, args: &PowerSetArgs) -> Result<Power, ActionError> {
    set_with(paths, args, &SocketFulcrumBridge::from_env())
}

fn write_error(config_dir: &Path, error: std::io::Error) -> ActionError {
    let folder = config_dir.display();
    if error.kind() == std::io::ErrorKind::PermissionDenied {
        ActionError::permission_denied(format!("Cannot write power settings in {folder}: {error}"))
    } else {
        ActionError::io(format!("Cannot save power settings in {folder}: {error}"))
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
                    "Another power settings save is in progress. Try again.",
                ));
            }
        }
    }
}

/// Apply a partial power settings change (`power set`) with an explicit
/// [`FulcrumBridge`].
///
/// Validates input first, acquires `power.lock`, stages the complete schema-1
/// JSON into a private `0600` temp file, applies live via Fulcrum when
/// configured, and atomically renames `power.json` into place (rolling back
/// Fulcrum if the rename fails).
pub fn set_with(paths: &PowerPaths, args: &PowerSetArgs, bridge: &dyn FulcrumBridge) -> Result<Power, ActionError> {
    args.validate()?;

    let parent = paths.config_dir();
    let power_path = paths.power_path();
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

    let saved = load_saved(paths)?;
    let previous_live = match bridge.load_power_config() {
        Ok(live) => Some(live),
        Err(FulcrumError::NotConfigured(_)) => None,
        Err(err) => return Err(err.into_action_error()),
    };

    let mut next = previous_live.clone().or(saved).unwrap_or_default();
    if let Some(secs) = args.lock_after_secs {
        next.lock_after_secs = secs;
    }
    if let Some(secs) = args.suspend_after_secs {
        next.suspend_after_secs = secs;
    }
    next.schema_version = POWER_SCHEMA_VERSION;
    next.validate()?;

    let (temp, mut file) =
        crowbar_fs::create_private_temp(parent, "power", 0o600).map_err(|e| write_error(parent, e))?;
    let commit = (|| -> Result<bool, ActionError> {
        let bytes = serde_json::to_vec_pretty(&next).map_err(|e| ActionError::internal(e.to_string()))?;
        file.write_all(&bytes)
            .and_then(|_| file.write_all(b"\n"))
            .and_then(|_| file.sync_all())
            .map_err(|e| write_error(parent, e))?;
        drop(file);

        let live = match bridge.configure_power(&next) {
            Ok(()) => true,
            Err(FulcrumError::NotConfigured(_)) => false,
            Err(err) => return Err(err.into_action_error()),
        };

        if let Err(e) = fs::rename(&temp, &power_path) {
            if live && let Some(prev) = &previous_live {
                return Err(ActionError::io(match bridge.configure_power(prev) {
                    Ok(()) => format!("Could not save power settings; live power timers were restored: {e}"),
                    Err(rb) => format!(
                        "Could not save power settings ({e}); live power timers could not be restored ({}).",
                        rb.message()
                    ),
                }));
            }
            return Err(write_error(parent, e));
        }
        let _ = crowbar_fs::sync_parent_dir(&power_path);
        Ok(live)
    })();
    let _ = fs::remove_file(temp);
    let live = commit?;

    Ok(Power::from_settings(&next, live))
}

/// One of the machine's power acts, each carried out as root behind the ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAct {
    Restart,
    Off,
    Sleep,
}

impl PowerAct {
    /// The act's word in its action name: `power restart`, `power off`, `power sleep`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Restart => "restart",
            Self::Off => "off",
            Self::Sleep => "sleep",
        }
    }
}

/// Empty arguments object for `power restart`, `power off`, and `power sleep`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PowerActArgs {}

/// Answer after a power act's command ran as root.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PowerActResult {
    pub action: String,
    pub exit_code: i32,
}

/// Restarts, powers off, or sleeps the machine through Base's root helper,
/// behind Fulcrum's ask. Returns once the person has answered and the act's
/// command has run; sleep returns when the machine wakes.
pub fn run_act(act: PowerAct) -> Result<PowerActResult, ActionError> {
    run_act_at(&root_helper::default_socket_path(), act)
}

/// Same as [`run_act`] targeting an explicit root helper socket path.
pub fn run_act_at(socket: &Path, act: PowerAct) -> Result<PowerActResult, ActionError> {
    let value = root_helper::run_action_streaming(socket, "power", act.name(), serde_json::json!({}), |_, _| {})?;
    serde_json::from_value(value).map_err(|e| {
        ActionError::corrupt_state(format!("Unreadable power {} result from root helper: {e}", act.name()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_acts_go_to_the_root_helper_by_name_and_read_its_answer() {
        use crowbar_ipc::frames::{self, FramedStream};
        use crowbar_ipc::root_helper::{
            MAX_REQUEST_FRAME, PROTOCOL_VERSION, RootAct, RootErrorCode, RootReply, RootRequest,
        };
        use std::os::unix::net::UnixListener;
        use std::time::{Duration, Instant};

        for (act, reply) in [
            (
                PowerAct::Restart,
                RootReply::Ok {
                    result: serde_json::json!({ "action": "restart", "exit_code": 0 }),
                },
            ),
            (
                PowerAct::Off,
                RootReply::Ok {
                    result: serde_json::json!({ "action": "off", "exit_code": 0 }),
                },
            ),
            (
                PowerAct::Sleep,
                RootReply::Error {
                    code: RootErrorCode::PermissionDenied,
                    message: "Refused at Fulcrum's ask.".into(),
                },
            ),
        ] {
            let path = std::env::temp_dir().join(format!("cb-power-act-{}-{}.sock", std::process::id(), act.name()));
            let _ = fs::remove_file(&path);
            let listener = UnixListener::bind(&path).unwrap();
            let refused = matches!(reply, RootReply::Error { .. });
            let server = std::thread::spawn(move || {
                let (stream, _) = listener.accept().unwrap();
                let deadline = Instant::now() + Duration::from_secs(3);
                let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
                let hello = framed.read_frame_bytes_before(deadline).unwrap();
                assert!(frames::states_version(&hello, PROTOCOL_VERSION));
                framed
                    .write_frame_before(&serde_json::json!({ "version": PROTOCOL_VERSION }), deadline)
                    .unwrap();
                let req: RootRequest = framed.read_frame_before(deadline).unwrap();
                framed.write_frame_before(&reply, deadline).unwrap();
                req
            });
            let result = run_act_at(&path, act);
            let req = server.join().unwrap();
            let _ = fs::remove_file(&path);
            assert_eq!(
                req,
                RootRequest::Act {
                    act: RootAct::Action {
                        thing: "power".into(),
                        act: act.name().into(),
                        args: serde_json::json!({}),
                    },
                    thread_id: None,
                }
            );
            if refused {
                assert_eq!(result.unwrap_err().kind, crate::error::ErrorKind::PermissionDenied);
            } else {
                assert_eq!(
                    result.unwrap(),
                    PowerActResult {
                        action: act.name().into(),
                        exit_code: 0
                    }
                );
            }
        }
    }
    use crate::error::ErrorKind;
    use crate::input::InputSettings;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct Fixture {
        root: PathBuf,
        paths: PowerPaths,
    }

    impl Fixture {
        fn new(label: &str) -> Self {
            let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let root =
                std::env::temp_dir().join(format!("cb-actions-power-{label}-{}-{stamp}-{id}", std::process::id()));
            let paths = PowerPaths::in_dir(root.join("xdg/crowbaros"));
            Self { root, paths }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    struct FakeBridge {
        state: Mutex<PowerSettings>,
        configured: bool,
        reject_with: Option<String>,
    }

    impl FakeBridge {
        fn live(initial: PowerSettings) -> Self {
            Self {
                state: Mutex::new(initial),
                configured: true,
                reject_with: None,
            }
        }

        fn offline() -> Self {
            Self {
                state: Mutex::new(PowerSettings::default()),
                configured: false,
                reject_with: None,
            }
        }
    }

    impl FulcrumBridge for FakeBridge {
        fn load_input_config(&self) -> Result<InputSettings, FulcrumError> {
            Err(FulcrumError::NotConfigured("unused".into()))
        }

        fn configure_input(&self, _: &InputSettings) -> Result<(), FulcrumError> {
            Err(FulcrumError::NotConfigured("unused".into()))
        }

        fn load_power_config(&self) -> Result<PowerSettings, FulcrumError> {
            if !self.configured {
                return Err(FulcrumError::NotConfigured("offline".into()));
            }
            Ok(self.state.lock().unwrap().clone())
        }

        fn configure_power(&self, settings: &PowerSettings) -> Result<(), FulcrumError> {
            if !self.configured {
                return Err(FulcrumError::NotConfigured("offline".into()));
            }
            if let Some(msg) = &self.reject_with {
                return Err(FulcrumError::Rejected(msg.clone()));
            }
            *self.state.lock().unwrap() = settings.clone();
            Ok(())
        }
    }

    #[test]
    fn get_returns_defaults_and_formats_timeouts() {
        let fx = Fixture::new("defaults");
        let got = get_with(&fx.paths, &FakeBridge::offline()).unwrap();
        assert_eq!(
            got,
            Power {
                lock_after_secs: 300,
                suspend_after_secs: 0,
                live: false,
            }
        );
        assert!(!fx.paths.power_path().exists());
        assert_eq!(format_timeout(0), "Never");
        assert_eq!(format_timeout(45), "45 seconds");
        assert_eq!(format_timeout(60), "1 minute");
        assert_eq!(format_timeout(90), "90 seconds");
        assert_eq!(format_timeout(300), "5 minutes");
        assert_eq!(format_timeout(3600), "1 hour");
        assert_eq!(format_timeout(7200), "2 hours");
    }

    #[test]
    fn set_writes_private_schema_1_json_and_merges_partial_updates() {
        let fx = Fixture::new("partial");
        let bridge = FakeBridge::live(PowerSettings::default());

        let first = set_with(
            &fx.paths,
            &PowerSetArgs {
                lock_after_secs: Some(600),
                suspend_after_secs: None,
            },
            &bridge,
        )
        .unwrap();
        assert_eq!(first.lock_after_secs, 600);
        assert_eq!(first.suspend_after_secs, 0);
        assert!(first.live);

        let mode = fs::metadata(fx.paths.power_path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        let second = set_with(
            &fx.paths,
            &PowerSetArgs {
                lock_after_secs: None,
                suspend_after_secs: Some(3600),
            },
            &bridge,
        )
        .unwrap();
        assert_eq!(second.lock_after_secs, 600);
        assert_eq!(second.suspend_after_secs, 3600);
        assert_eq!(get_with(&fx.paths, &bridge).unwrap(), second);
    }

    #[test]
    fn bad_values_and_corrupt_file_are_refused_and_change_nothing() {
        let fx = Fixture::new("bad-values");
        let bridge = FakeBridge::live(PowerSettings::default());
        set_with(
            &fx.paths,
            &PowerSetArgs {
                lock_after_secs: Some(900),
                suspend_after_secs: Some(1800),
            },
            &bridge,
        )
        .unwrap();
        let before_bytes = fs::read(fx.paths.power_path()).unwrap();
        let before_live = bridge.state.lock().unwrap().clone();

        for bad in [
            PowerSetArgs::default(),
            PowerSetArgs {
                lock_after_secs: Some(7201),
                suspend_after_secs: None,
            },
            PowerSetArgs {
                lock_after_secs: None,
                suspend_after_secs: Some(14401),
            },
        ] {
            let err = set_with(&fx.paths, &bad, &bridge).unwrap_err();
            assert_eq!(err.kind, ErrorKind::InvalidInput, "args={bad:?} err={err:?}");
            assert_eq!(fs::read(fx.paths.power_path()).unwrap(), before_bytes);
            assert_eq!(*bridge.state.lock().unwrap(), before_live);
        }

        // Corrupt power.json is refused and left unchanged.
        fs::write(fx.paths.power_path(), b"{broken").unwrap();
        let err = get_with(&fx.paths, &FakeBridge::offline()).unwrap_err();
        assert_eq!(err.kind, ErrorKind::CorruptState);
        let err = set_with(
            &fx.paths,
            &PowerSetArgs {
                lock_after_secs: Some(300),
                suspend_after_secs: None,
            },
            &FakeBridge::offline(),
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::CorruptState);
        assert_eq!(fs::read(fx.paths.power_path()).unwrap(), b"{broken");
    }

    #[test]
    fn fulcrum_rejection_leaves_disk_unchanged() {
        let fx = Fixture::new("reject");
        let ok_bridge = FakeBridge::live(PowerSettings::default());
        set_with(
            &fx.paths,
            &PowerSetArgs {
                lock_after_secs: Some(600),
                suspend_after_secs: Some(1800),
            },
            &ok_bridge,
        )
        .unwrap();
        let before = fs::read(fx.paths.power_path()).unwrap();

        let rejecting = FakeBridge {
            state: Mutex::new(ok_bridge.state.lock().unwrap().clone()),
            configured: true,
            reject_with: Some("bridge refused timer".into()),
        };
        let err = set_with(
            &fx.paths,
            &PowerSetArgs {
                lock_after_secs: Some(120),
                suspend_after_secs: None,
            },
            &rejecting,
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unavailable);
        assert!(err.message.contains("bridge refused timer"));
        assert_eq!(fs::read(fx.paths.power_path()).unwrap(), before);
    }

    #[test]
    fn explicit_null_field_is_rejected_by_deserializer_and_partial_roundtrips() {
        for raw in [
            r#"{"lock_after_secs":null,"suspend_after_secs":600}"#,
            r#"{"suspend_after_secs":null,"lock_after_secs":300}"#,
        ] {
            assert!(
                serde_json::from_str::<PowerSetArgs>(raw).is_err(),
                "explicit null must be rejected: {raw}"
            );
        }

        let one_field = PowerSetArgs {
            lock_after_secs: Some(600),
            suspend_after_secs: None,
        };
        let encoded = serde_json::to_value(&one_field).unwrap();
        assert_eq!(encoded, serde_json::json!({"lock_after_secs": 600}));
        let decoded: PowerSetArgs = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, one_field);
    }
}
