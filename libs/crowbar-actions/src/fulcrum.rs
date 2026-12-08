// SPDX-License-Identifier: MIT
//! Bounded IPC client and port for Fulcrum's settings bridge
//! (`CROWBAR_DISPLAY_SOCKET`).
//!
//! Used by `input` and `power` actions (and later display actions) to query and
//! apply live settings on a running CrowbarOS desktop without giving callers
//! access to the shell's private control channel.

use crate::error::ActionError;
use crate::settings_model::input::{INPUT_SCHEMA_VERSION, InputSettings};
use crate::settings_model::power::{POWER_SCHEMA_VERSION, PowerSettings};
use crowbar_ipc::line::{LineError, line_exchange_with_timeouts};
use serde_json::{Value, json};
use std::env;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Environment variable pointing to Fulcrum's settings bridge socket.
pub const SOCKET_ENV: &str = "CROWBAR_DISPLAY_SOCKET";

/// Default settings bridge socket path on Base when `CROWBAR_DISPLAY_SOCKET` is
/// unset (for example, at a console or over SSH while the desktop is running).
pub const DEFAULT_SOCKET_PATH: &str = "/run/crowbar-displays/socket";

const READ_TIMEOUT: Duration = Duration::from_secs(4);
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
pub const MAX_BRIDGE_REPLY: usize = 64 * 1024;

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

/// Port abstracting Fulcrum's live settings bridge for input and power actions.
pub trait FulcrumBridge: Send + Sync {
    fn load_input_config(&self) -> Result<InputSettings, FulcrumError>;
    fn configure_input(&self, settings: &InputSettings) -> Result<(), FulcrumError>;
    fn load_power_config(&self) -> Result<PowerSettings, FulcrumError>;
    fn configure_power(&self, settings: &PowerSettings) -> Result<(), FulcrumError>;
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
        let (path, implicit_default) = self.resolve_path()?;
        match exchange_at(
            &path,
            request,
            MAX_BRIDGE_REPLY,
            "Fulcrum settings bridge is not available in this session.",
            default_reject_msg,
        ) {
            // Treat a stale/unreachable implicit default socket as offline rather than unavailable.
            Err(FulcrumError::Unavailable(msg)) if implicit_default => Err(FulcrumError::NotConfigured(msg)),
            other => other,
        }
    }
}

/// Sends one bounded JSON-line request to Fulcrum's settings bridge at `path`.
pub fn exchange_at(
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

    if reply["reply"].as_str() == Some("error") {
        let message = reply["message"].as_str().unwrap_or(default_reject_msg);
        return Err(FulcrumError::Rejected(message.to_string()));
    }
    Ok(reply)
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
    json!({
        "op": "configure_input",
        "layout": layout,
        "repeat_rate": repeat_rate,
        "repeat_delay": repeat_delay,
        "pointer_speed": pointer_speed,
        "natural_scroll": natural_scroll,
    })
}

/// The settings bridge request that applies every field of `settings` to the
/// running desktop (`configure_power`).
pub fn configure_power_request(settings: &PowerSettings) -> Value {
    let PowerSettings {
        schema_version: _,
        lock_after_secs,
        suspend_after_secs,
    } = settings;
    json!({
        "op": "configure_power",
        "lock_after_secs": lock_after_secs,
        "suspend_after_secs": suspend_after_secs,
    })
}

impl FulcrumBridge for SocketFulcrumBridge {
    fn load_input_config(&self) -> Result<InputSettings, FulcrumError> {
        let reply = self.exchange(&json!({ "op": "input_config" }), "Fulcrum rejected input query.")?;
        if reply["reply"].as_str() != Some("input_config") {
            return Err(FulcrumError::Failed(
                "Unexpected reply when reading input settings.".into(),
            ));
        }
        let layout = reply["layout"]
            .as_str()
            .ok_or_else(|| FulcrumError::Failed("Missing layout in Fulcrum input reply.".into()))?;
        let repeat_rate = reply["repeat_rate"]
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .ok_or_else(|| FulcrumError::Failed("Invalid repeat_rate in Fulcrum input reply.".into()))?;
        let repeat_delay = reply["repeat_delay"]
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .ok_or_else(|| FulcrumError::Failed("Invalid repeat_delay in Fulcrum input reply.".into()))?;
        let pointer_speed = reply["pointer_speed"]
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .ok_or_else(|| FulcrumError::Failed("Invalid pointer_speed in Fulcrum input reply.".into()))?;
        let natural_scroll = reply["natural_scroll"]
            .as_bool()
            .ok_or_else(|| FulcrumError::Failed("Invalid natural_scroll in Fulcrum input reply.".into()))?;
        let settings = InputSettings {
            schema_version: INPUT_SCHEMA_VERSION,
            layout: layout.to_string(),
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
        if reply["reply"].as_str() != Some("ok") {
            return Err(FulcrumError::Failed(
                "Unexpected reply when updating input settings.".into(),
            ));
        }
        Ok(())
    }

    fn load_power_config(&self) -> Result<PowerSettings, FulcrumError> {
        let reply = self.exchange(&json!({ "op": "power_config" }), "Fulcrum rejected power query.")?;
        if reply["reply"].as_str() != Some("power_config") {
            return Err(FulcrumError::Failed(
                "Unexpected reply when reading power settings.".into(),
            ));
        }
        let lock_after_secs = reply["lock_after_secs"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| FulcrumError::Failed("Invalid lock_after_secs in Fulcrum power reply.".into()))?;
        let suspend_after_secs = reply["suspend_after_secs"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| FulcrumError::Failed("Invalid suspend_after_secs in Fulcrum power reply.".into()))?;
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
        if reply["reply"].as_str() != Some("ok") {
            return Err(FulcrumError::Failed(
                "Unexpected reply when updating power settings.".into(),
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

        assert_eq!(
            server.join().unwrap(),
            [
                contract!("input_config.request"),
                contract!("configure_input.request"),
                contract!("power_config.request"),
                contract!("configure_power.request"),
            ]
        );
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
