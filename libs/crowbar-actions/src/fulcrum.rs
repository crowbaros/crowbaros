// SPDX-License-Identifier: MIT
//! Bounded IPC client and port for Fulcrum's settings bridge
//! (`CROWBAR_DISPLAY_SOCKET`).
//!
//! Used by the `input`, `power` and `displays` actions to query and apply live
//! settings on a running CrowbarOS desktop without giving callers access to the
//! shell's private control channel.

use crate::error::ActionError;
use crate::settings_model::input::{INPUT_SCHEMA_VERSION, InputSettings};
use crate::settings_model::power::{POWER_SCHEMA_VERSION, PowerSettings};
use crate::settings_model::windows::{WindowUpdate, WindowsSettings};
use crowbar_ipc::line::{LineError, line_exchange_with_timeouts};
use crowbar_protocol::settings_bridge::{
    ConfigureInput, ConfigurePower, Field, FieldKind, FrameCapabilities, InputConfig, PowerConfig, Reply, ReplyKind,
    Request, error_message,
};
use serde_json::{Value, json};
use std::env;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub use crowbar_ipc::settings_bridge::{DEFAULT_SOCKET_PATH, SOCKET_ENV};

const READ_TIMEOUT: Duration = Duration::from_secs(4);
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
pub const MAX_BRIDGE_REPLY: usize = 64 * 1024;
const MAX_DISPLAYS_REPLY: usize = 1024 * 1024;
pub(crate) const DISPLAYS_UNAVAILABLE: &str = "Display controls are currently unavailable on this session.";

/// Error returned while speaking to Fulcrum's settings bridge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FulcrumError {
    /// No settings bridge is configured for this session (offline/saved-only mode).
    NotConfigured(String),
    /// A configured bridge socket cannot currently be reached.
    Unavailable(String),
    /// Fulcrum explicitly rejected the request with `{"reply":"error",...}`.
    Rejected(String),
    /// Transport or framing failure (oversized/incomplete/unexpected reply or I/O).
    Failed(String),
}

impl FulcrumError {
    pub fn message(&self) -> &str {
        match self {
            Self::NotConfigured(msg) | Self::Unavailable(msg) | Self::Rejected(msg) | Self::Failed(msg) => msg,
        }
    }

    pub fn is_unavailable_or_not_configured(&self) -> bool {
        matches!(self, Self::NotConfigured(_) | Self::Unavailable(_))
    }

    pub fn into_action_error(self) -> ActionError {
        match self {
            Self::NotConfigured(msg) | Self::Unavailable(msg) => ActionError::unavailable(msg),
            Self::Rejected(msg) => {
                let lower = msg.to_ascii_lowercase();
                if lower.contains("invalid") || lower.contains("must be") {
                    ActionError::invalid_input(msg)
                } else {
                    ActionError::unavailable(msg)
                }
            }
            Self::Failed(msg) => ActionError::unavailable(msg),
        }
    }
}

/// Fulcrum’s settings bridge for displays, input, power and desktop capabilities.
pub trait FulcrumBridge: Send + Sync {
    fn supports_cursor(&self) -> Result<bool, FulcrumError> {
        Err(FulcrumError::NotConfigured("Cursor support is unknown.".into()))
    }
    fn load_input_config(&self) -> Result<InputSettings, FulcrumError>;
    fn configure_input(&self, settings: &InputSettings) -> Result<(), FulcrumError>;
    fn load_power_config(&self) -> Result<PowerSettings, FulcrumError>;
    fn configure_power(&self, settings: &PowerSettings) -> Result<(), FulcrumError>;
    /// Sends one display request and returns Fulcrum's reply to it.
    fn exchange_displays(&self, _request: &Value) -> Result<Value, FulcrumError> {
        Err(FulcrumError::NotConfigured(DISPLAYS_UNAVAILABLE.into()))
    }
    fn load_window_placement(&self) -> Result<WindowsSettings, FulcrumError> {
        Err(FulcrumError::NotConfigured(
            "Fulcrum window placement is unavailable.".into(),
        ))
    }
    fn update_window_placement(&self, _change: &WindowUpdate) -> Result<(), FulcrumError> {
        Err(FulcrumError::NotConfigured(
            "Fulcrum window placement is unavailable.".into(),
        ))
    }
}

#[derive(Debug, Clone)]
enum SocketMode {
    FromEnv,
    Explicit(PathBuf),
    Disabled,
}

/// Bounded Unix-socket client for Fulcrum's settings bridge.
#[derive(Debug, Clone)]
pub struct SocketFulcrumBridge {
    mode: SocketMode,
}

impl Default for SocketFulcrumBridge {
    fn default() -> Self {
        Self::from_env()
    }
}

impl SocketFulcrumBridge {
    /// Resolve the bridge socket from `CROWBAR_DISPLAY_SOCKET` (treating an
    /// explicit empty value as disabled), falling back to
    /// `/run/crowbar-displays/socket` only when the env var is unset and that
    /// socket exists on disk.
    pub fn from_env() -> Self {
        Self {
            mode: SocketMode::FromEnv,
        }
    }

    /// Connect to an explicit socket path (useful for tests).
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            mode: SocketMode::Explicit(path.into()),
        }
    }

    /// Always behave as offline (`NotConfigured`), never touching any socket.
    pub fn disabled() -> Self {
        Self {
            mode: SocketMode::Disabled,
        }
    }

    /// Returns `(path, is_implicit_default)`.
    fn resolve_path(&self) -> Result<(PathBuf, bool), FulcrumError> {
        const NOT_CONFIGURED: &str = "Fulcrum settings bridge is not available in this session.";
        match &self.mode {
            SocketMode::Disabled => Err(FulcrumError::NotConfigured(NOT_CONFIGURED.into())),
            SocketMode::Explicit(path) => Ok((path.clone(), false)),
            SocketMode::FromEnv => match env::var_os(SOCKET_ENV) {
                Some(val) if val.is_empty() => Err(FulcrumError::NotConfigured(NOT_CONFIGURED.into())),
                Some(val) => Ok((PathBuf::from(val), false)),
                None => {
                    let default = PathBuf::from(DEFAULT_SOCKET_PATH);
                    if default.exists() {
                        Ok((default, true))
                    } else {
                        Err(FulcrumError::NotConfigured(NOT_CONFIGURED.into()))
                    }
                }
            },
        }
    }

    fn exchange(&self, request: &Value, default_reject_msg: &str) -> Result<Value, FulcrumError> {
        self.exchange_within(
            request,
            MAX_BRIDGE_REPLY,
            "Fulcrum settings bridge is not available in this session.",
            default_reject_msg,
        )
    }

    fn exchange_within(
        &self,
        request: &Value,
        max_reply: usize,
        unavailable_msg: &str,
        default_reject_msg: &str,
    ) -> Result<Value, FulcrumError> {
        let (path, implicit_default) = self.resolve_path()?;
        match exchange_at(&path, request, max_reply, unavailable_msg, default_reject_msg) {
            // Treat a stale/unreachable implicit default socket as offline rather than unavailable.
            Err(FulcrumError::Unavailable(msg)) if implicit_default => Err(FulcrumError::NotConfigured(msg)),
            other => other,
        }
    }
}

/// Sends one bounded JSON-line request to Fulcrum's settings bridge at `path`.
fn exchange_at(
    path: &Path,
    request: &Value,
    max_reply: usize,
    unavailable_msg: &str,
    default_reject_msg: &str,
) -> Result<Value, FulcrumError> {
    let reply: Value = line_exchange_with_timeouts(path, request, max_reply, READ_TIMEOUT, WRITE_TIMEOUT).map_err(
        |err| match err {
            LineError::Connect(e)
                if matches!(
                    e.kind(),
                    ErrorKind::NotFound | ErrorKind::ConnectionRefused | ErrorKind::PermissionDenied
                ) =>
            {
                FulcrumError::Unavailable(unavailable_msg.into())
            }
            LineError::Connect(e) => FulcrumError::Failed(format!("Could not reach Fulcrum settings bridge: {e}")),
            LineError::Oversized { limit } => FulcrumError::Failed(format!(
                "Fulcrum settings bridge reply exceeded maximum size of {limit} bytes."
            )),
            LineError::Incomplete => {
                FulcrumError::Failed("Fulcrum settings bridge returned an incomplete reply.".into())
            }
            LineError::Json(e) => FulcrumError::Failed(format!("Invalid Fulcrum settings bridge reply: {e}")),
            LineError::Io(e) => FulcrumError::Failed(format!("Could not talk to Fulcrum settings bridge: {e}")),
        },
    )?;

    if ReplyKind::of(&reply) == Some(ReplyKind::Error) {
        let message = error_message(&reply).unwrap_or(default_reject_msg);
        return Err(FulcrumError::Rejected(message.to_string()));
    }
    Ok(reply)
}

fn unreadable(field: Field, settings: &str) -> FulcrumError {
    let fault = match field.kind {
        FieldKind::OutputName | FieldKind::LayoutName => "Missing",
        FieldKind::WholeNumber
        | FieldKind::RequiredWholeNumber
        | FieldKind::NonNegativeInteger
        | FieldKind::BasisPoints
        | FieldKind::Boolean => "Invalid",
        FieldKind::RequiredAppId | FieldKind::AppId | FieldKind::RequiredPlacementMode => "Invalid",
    };
    FulcrumError::Failed(format!("{fault} {} in Fulcrum {settings} reply.", field.name))
}

/// The settings bridge request that applies every field of `settings` to the
/// running desktop (`configure_input`).
pub fn configure_input_request(settings: &InputSettings) -> Value {
    let InputSettings {
        schema_version: _,
        layout,
        repeat_rate,
        repeat_delay,
        pointer_speed,
        natural_scroll,
    } = settings;
    json!(Request::ConfigureInput(ConfigureInput {
        layout: Some(layout.clone()),
        repeat_rate: Some(i64::from(*repeat_rate)),
        repeat_delay: Some(i64::from(*repeat_delay)),
        pointer_speed: Some(i64::from(*pointer_speed)),
        natural_scroll: Some(*natural_scroll),
    }))
}

/// The settings bridge request that applies every field of `settings` to the
/// running desktop (`configure_power`).
pub fn configure_power_request(settings: &PowerSettings) -> Value {
    let PowerSettings {
        schema_version: _,
        lock_after_secs,
        suspend_after_secs,
    } = settings;
    json!(Request::ConfigurePower(ConfigurePower {
        lock_after_secs: Some(u64::from(*lock_after_secs)),
        suspend_after_secs: Some(u64::from(*suspend_after_secs)),
    }))
}

impl FulcrumBridge for SocketFulcrumBridge {
    fn supports_cursor(&self) -> Result<bool, FulcrumError> {
        let reply = self.exchange(
            &json!(Request::FrameCapabilities),
            "Fulcrum rejected the capabilities query.",
        )?;
        match serde_json::from_value::<Reply>(reply) {
            Ok(Reply::FrameCapabilities(caps)) if caps.version == FrameCapabilities::VERSION => Ok(caps.cursor),
            _ => Err(FulcrumError::Failed("Unrecognized frame capabilities.".into())),
        }
    }

    fn load_input_config(&self) -> Result<InputSettings, FulcrumError> {
        let reply = self.exchange(&json!(Request::InputConfig), "Fulcrum rejected input query.")?;
        if ReplyKind::of(&reply) != Some(ReplyKind::InputConfig) {
            return Err(FulcrumError::Failed(
                "Unexpected reply when reading input settings.".into(),
            ));
        }
        let InputConfig {
            layout,
            repeat_rate,
            repeat_delay,
            pointer_speed,
            natural_scroll,
        } = InputConfig::from_reply(&reply).map_err(|field| unreadable(field, "input"))?;
        let settings = InputSettings {
            schema_version: INPUT_SCHEMA_VERSION,
            layout,
            repeat_rate,
            repeat_delay,
            pointer_speed,
            natural_scroll,
        };
        settings
            .validate()
            .map_err(|e| FulcrumError::Failed(format!("Invalid input settings from Fulcrum: {}", e.message)))?;
        Ok(settings)
    }

    fn configure_input(&self, settings: &InputSettings) -> Result<(), FulcrumError> {
        settings.validate().map_err(|e| FulcrumError::Rejected(e.message))?;
        let reply = self.exchange(&configure_input_request(settings), "Fulcrum rejected input change.")?;
        if ReplyKind::of(&reply) != Some(ReplyKind::Ok) {
            return Err(FulcrumError::Failed(
                "Unexpected reply when updating input settings.".into(),
            ));
        }
        Ok(())
    }

    fn load_power_config(&self) -> Result<PowerSettings, FulcrumError> {
        let reply = self.exchange(&json!(Request::PowerConfig), "Fulcrum rejected power query.")?;
        if ReplyKind::of(&reply) != Some(ReplyKind::PowerConfig) {
            return Err(FulcrumError::Failed(
                "Unexpected reply when reading power settings.".into(),
            ));
        }
        let PowerConfig {
            lock_after_secs,
            suspend_after_secs,
        } = PowerConfig::from_reply(&reply).map_err(|field| unreadable(field, "power"))?;
        let settings = PowerSettings {
            schema_version: POWER_SCHEMA_VERSION,
            lock_after_secs,
            suspend_after_secs,
        };
        settings
            .validate()
            .map_err(|e| FulcrumError::Failed(format!("Invalid power settings from Fulcrum: {}", e.message)))?;
        Ok(settings)
    }

    fn configure_power(&self, settings: &PowerSettings) -> Result<(), FulcrumError> {
        settings.validate().map_err(|e| FulcrumError::Rejected(e.message))?;
        let reply = self.exchange(&configure_power_request(settings), "Fulcrum rejected power change.")?;
        if ReplyKind::of(&reply) != Some(ReplyKind::Ok) {
            return Err(FulcrumError::Failed(
                "Unexpected reply when updating power settings.".into(),
            ));
        }
        Ok(())
    }

    fn exchange_displays(&self, request: &Value) -> Result<Value, FulcrumError> {
        self.exchange_within(
            request,
            MAX_DISPLAYS_REPLY,
            DISPLAYS_UNAVAILABLE,
            "Display request was refused.",
        )
    }

    fn load_window_placement(&self) -> Result<WindowsSettings, FulcrumError> {
        let reply = self.exchange(
            &json!(Request::WindowPlacementConfig),
            "Fulcrum rejected the window placement query.",
        )?;
        let Ok(Reply::WindowPlacementConfig(body)) = serde_json::from_value(reply) else {
            return Err(FulcrumError::Failed(
                "Unexpected reply when reading window placement.".into(),
            ));
        };
        let settings: WindowsSettings = serde_json::from_value(body)
            .map_err(|error| FulcrumError::Failed(format!("Invalid window placement from Fulcrum: {error}")))?;
        settings.validate().map_err(|e| FulcrumError::Failed(e.message))?;
        Ok(settings)
    }

    fn update_window_placement(&self, change: &WindowUpdate) -> Result<(), FulcrumError> {
        let reply = self.exchange(
            &json!(change.request()),
            "Fulcrum rejected the window placement change.",
        )?;
        if ReplyKind::of(&reply) != Some(ReplyKind::Ok) {
            return Err(FulcrumError::Failed(
                "Unexpected reply when updating window placement.".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn short_socket_path(label: &str) -> PathBuf {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        PathBuf::from("/tmp").join(format!("cb-act-fulcrum-{}-{label}-{id}.sock", std::process::id()))
    }

    #[test]
    fn socket_bridge_roundtrips_input_and_power_config() {
        let path = short_socket_path("roundtrip");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();

        let server = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for reply in [
                r#"{"reply":"input_config","layout":"gb","repeat_rate":35,"repeat_delay":300,"pointer_speed":4,"natural_scroll":true}"#,
                r#"{"reply":"ok"}"#,
                r#"{"reply":"power_config","lock_after_secs":600,"suspend_after_secs":1800}"#,
                r#"{"reply":"ok"}"#,
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(stream.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                seen.push(serde_json::from_str::<Value>(line.trim_end()).unwrap());
                stream.write_all(format!("{reply}\n").as_bytes()).unwrap();
            }
            seen
        });

        let client = SocketFulcrumBridge::at(&path);
        let input = client.load_input_config().unwrap();
        assert_eq!(input.layout, "gb");
        assert_eq!(input.repeat_rate, 35);
        assert!(input.natural_scroll);
        client.configure_input(&input).unwrap();

        let power = client.load_power_config().unwrap();
        assert_eq!(power.lock_after_secs, 600);
        assert_eq!(power.suspend_after_secs, 1800);
        client.configure_power(&power).unwrap();

        let seen = server.join().unwrap();
        assert_eq!(seen[0]["op"], "input_config");
        assert_eq!(seen[1]["op"], "configure_input");
        assert_eq!(seen[2]["op"], "power_config");
        assert_eq!(seen[3]["op"], "configure_power");
        let _ = std::fs::remove_file(&path);
    }

    macro_rules! contract {
        ($message:literal) => {
            serde_json::from_str::<Value>(include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../compositor/tests/fixtures/settings-bridge/",
                $message,
                ".json"
            )))
            .unwrap()
        };
    }

    #[test]
    fn cursor_support_requires_an_advertised_capability_in_a_known_reply() {
        let path = short_socket_path("capabilities");
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let request: Value = serde_json::from_str(include_str!(
                "../../../compositor/tests/fixtures/shell-control/frame_capabilities.request.json"
            ))
            .unwrap();
            for reply in [
                include_str!("../../../compositor/tests/fixtures/shell-control/frame_capabilities.reply.json"),
                r#"{"reply":"frame_capabilities","version":1,"blur":false,"shadows":true}"#,
                r#"{"reply":"frame_capabilities","version":2,"blur":false,"shadows":true,"cursor":true}"#,
                r#"{"reply":"frame_capabilities","version":1,"blur":false,"shadows":true,"cursor":"yes"}"#,
                r#"{"reply":"ok"}"#,
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                assert_eq!(serde_json::from_str::<Value>(&line).unwrap(), request);
                writeln!(stream, "{}", serde_json::from_str::<Value>(reply).unwrap()).unwrap();
            }
        });
        let client = SocketFulcrumBridge::at(&path);
        assert_eq!(client.supports_cursor(), Ok(true));
        assert_eq!(client.supports_cursor(), Ok(false));
        for _ in 0..3 {
            assert!(matches!(client.supports_cursor(), Err(FulcrumError::Failed(_))));
        }
        server.join().unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(matches!(client.supports_cursor(), Err(FulcrumError::Unavailable(_))));
    }

    #[test]
    fn socket_bridge_speaks_fulcrums_settings_bridge_contract() {
        let path = short_socket_path("contract");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();

        let server = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for reply in [
                contract!("input_config.reply"),
                contract!("configure_input.reply"),
                contract!("power_config.reply"),
                contract!("configure_power.reply"),
                contract!("window_placement_config.reply"),
                contract!("configure_window_default.reply"),
                contract!("configure_window_app.reply"),
                contract!("clear_window_placement.reply"),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(stream.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                seen.push(serde_json::from_str::<Value>(line.trim_end()).unwrap());
                stream.write_all(format!("{reply}\n").as_bytes()).unwrap();
            }
            seen
        });

        let input = InputSettings {
            schema_version: crate::input::INPUT_SCHEMA_VERSION,
            layout: "gb".into(),
            repeat_rate: 35,
            repeat_delay: 300,
            pointer_speed: 4,
            natural_scroll: true,
        };
        let power = PowerSettings {
            schema_version: crate::power::POWER_SCHEMA_VERSION,
            lock_after_secs: 600,
            suspend_after_secs: 1800,
        };
        let client = SocketFulcrumBridge::at(&path);
        assert_eq!(client.load_input_config(), Ok(input.clone()));
        assert_eq!(client.configure_input(&input), Ok(()));
        assert_eq!(client.load_power_config(), Ok(power.clone()));
        assert_eq!(client.configure_power(&power), Ok(()));
        use crate::windows::placement::{AppRule, Placement};
        assert_eq!(client.load_window_placement(), Ok(WindowsSettings::default()));
        let editor = "org.example.Editor".to_owned();
        for change in [
            WindowUpdate::Global(Some(Placement {
                x_bp: 2000,
                y_bp: 1000,
                width_bp: 6000,
                height_bp: 7500,
                apply_size: true,
            })),
            WindowUpdate::App(
                editor.clone(),
                Some(AppRule::Custom {
                    placement: Placement {
                        x_bp: 1200,
                        y_bp: 800,
                        width_bp: 5500,
                        height_bp: 7000,
                        apply_size: false,
                    },
                }),
            ),
            WindowUpdate::App(editor, None),
        ] {
            assert_eq!(client.update_window_placement(&change), Ok(()));
        }

        assert_eq!(
            server.join().unwrap(),
            [
                contract!("input_config.request"),
                contract!("configure_input.request"),
                contract!("power_config.request"),
                contract!("configure_power.request"),
                contract!("window_placement_config.request"),
                contract!("configure_window_default.request"),
                contract!("configure_window_app.request"),
                contract!("clear_window_placement.request"),
            ]
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_configure_request_is_the_line_its_op_and_then_each_setting_in_the_contracts_order_make() {
        assert_eq!(
            configure_input_request(&InputSettings::default()).to_string(),
            json!({
                "op": "configure_input",
                "layout": "us",
                "repeat_rate": 25,
                "repeat_delay": 200,
                "pointer_speed": 0,
                "natural_scroll": false,
            })
            .to_string()
        );
        assert_eq!(
            configure_power_request(&PowerSettings::default()).to_string(),
            json!({
                "op": "configure_power",
                "lock_after_secs": 300,
                "suspend_after_secs": 0,
            })
            .to_string()
        );
    }

    #[test]
    fn a_settings_reply_with_a_field_that_cannot_be_read_fails_naming_the_first_such_field() {
        const INPUT: [(&str, &str); 7] = [
            (
                r#"{"reply":"input_config","repeat_rate":35,"repeat_delay":300,"pointer_speed":4,"natural_scroll":true}"#,
                "Missing layout in Fulcrum input reply.",
            ),
            (
                r#"{"reply":"input_config","layout":7,"repeat_rate":35,"repeat_delay":300,"pointer_speed":4,"natural_scroll":true}"#,
                "Missing layout in Fulcrum input reply.",
            ),
            (
                r#"{"reply":"input_config","layout":"gb","repeat_rate":35.5,"repeat_delay":300,"pointer_speed":4,"natural_scroll":true}"#,
                "Invalid repeat_rate in Fulcrum input reply.",
            ),
            (
                r#"{"reply":"input_config","layout":"gb","repeat_rate":35,"repeat_delay":"300","pointer_speed":4,"natural_scroll":true}"#,
                "Invalid repeat_delay in Fulcrum input reply.",
            ),
            (
                r#"{"reply":"input_config","layout":"gb","repeat_rate":35,"repeat_delay":300,"pointer_speed":5000000000,"natural_scroll":true}"#,
                "Invalid pointer_speed in Fulcrum input reply.",
            ),
            (
                r#"{"reply":"input_config","layout":"gb","repeat_rate":35,"repeat_delay":300,"pointer_speed":4,"natural_scroll":"yes"}"#,
                "Invalid natural_scroll in Fulcrum input reply.",
            ),
            (
                r#"{"reply":"input_config","layout":"gb","repeat_rate":5000000000,"repeat_delay":"300","pointer_speed":4}"#,
                "Invalid repeat_rate in Fulcrum input reply.",
            ),
        ];
        const POWER: [(&str, &str); 4] = [
            (
                r#"{"reply":"power_config","lock_after_secs":-5,"suspend_after_secs":1800}"#,
                "Invalid lock_after_secs in Fulcrum power reply.",
            ),
            (
                r#"{"reply":"power_config","lock_after_secs":600}"#,
                "Invalid suspend_after_secs in Fulcrum power reply.",
            ),
            (
                r#"{"reply":"power_config","lock_after_secs":600,"suspend_after_secs":5000000000}"#,
                "Invalid suspend_after_secs in Fulcrum power reply.",
            ),
            (
                r#"{"reply":"power_config","lock_after_secs":"600","suspend_after_secs":true}"#,
                "Invalid lock_after_secs in Fulcrum power reply.",
            ),
        ];
        let path = short_socket_path("unreadable");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            for (reply, _) in INPUT.iter().chain(&POWER) {
                let (mut stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(stream.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                stream.write_all(format!("{reply}\n").as_bytes()).unwrap();
            }
        });

        let client = SocketFulcrumBridge::at(&path);
        for (reply, refusal) in INPUT {
            assert_eq!(
                client.load_input_config(),
                Err(FulcrumError::Failed(refusal.into())),
                "{reply}"
            );
        }
        for (reply, refusal) in POWER {
            assert_eq!(
                client.load_power_config(),
                Err(FulcrumError::Failed(refusal.into())),
                "{reply}"
            );
        }

        server.join().unwrap();
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn socket_bridge_rejects_oversized_error_and_unexpected_replies() {
        let path = short_socket_path("errors");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            for kind in ["oversized", "error", "unexpected_input", "unexpected_power"] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                let _ = BufReader::new(stream.try_clone().unwrap()).read_line(&mut line);
                match kind {
                    "oversized" => {
                        let huge = format!(
                            "{{\"reply\":\"input_config\",\"pad\":\"{}\"}}\n",
                            "x".repeat(MAX_BRIDGE_REPLY + 128)
                        );
                        let _ = stream.write_all(huge.as_bytes());
                    }
                    "error" => {
                        let _ = stream.write_all(b"{\"reply\":\"error\",\"message\":\"invalid keyboard layout\"}\n");
                    }
                    _ => {
                        let _ = stream.write_all(b"{\"reply\":\"unexpected\"}\n");
                    }
                }
            }
        });

        let client = SocketFulcrumBridge::at(&path);
        let err = client.load_input_config().unwrap_err();
        assert!(err.message().contains("exceeded maximum size"), "{err:?}");

        let err = client.configure_input(&InputSettings::default()).unwrap_err();
        assert_eq!(err, FulcrumError::Rejected("invalid keyboard layout".into()));

        let err = client.configure_input(&InputSettings::default()).unwrap_err();
        assert!(err.message().contains("Unexpected reply"), "{err:?}");

        let err = client.configure_power(&PowerSettings::default()).unwrap_err();
        assert!(err.message().contains("Unexpected reply"), "{err:?}");

        server.join().unwrap();
        let _ = std::fs::remove_file(&path);
    }
}
