// SPDX-License-Identifier: MIT
//! Consolidated bounded IPC client and OS port for Fulcrum's settings bridge
//! (`CROWBAR_DISPLAY_SOCKET`).
//!
//! Serves displays, keyboard/pointer input, and power/lock idle timers through
//! one bounded `crowbar_ipc::line` transport.

use crate::displays::{DisplayError, OutputDraft, OutputInfo};
use crate::input_config::InputSettings;
use crate::power_config::PowerSettings;
use crowbar_ipc::line::{LineError, line_exchange_with_timeouts};
use serde_json::{Value, json};
use std::env;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const SOCKET_ENV: &str = "CROWBAR_DISPLAY_SOCKET";

const READ_TIMEOUT: Duration = Duration::from_secs(4);
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
pub const MAX_OUTPUTS_REPLY: usize = 1024 * 1024;
pub const MAX_BRIDGE_REPLY: usize = 64 * 1024;
pub const MAX_ACK_REPLY: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FulcrumError {
    /// `CROWBAR_DISPLAY_SOCKET` is unset (e.g. outside a Fulcrum desktop).
    NotConfigured(String),
    /// The socket exists in configuration but cannot currently be reached.
    Unavailable(String),
    /// Fulcrum rejected the request or returned an invalid/oversized reply.
    Failed(String),
}

impl FulcrumError {
    pub fn message(&self) -> &str {
        match self {
            Self::NotConfigured(msg) | Self::Unavailable(msg) | Self::Failed(msg) => msg,
        }
    }

    pub fn is_not_configured(&self) -> bool {
        matches!(self, Self::NotConfigured(_))
    }

    pub fn into_display_error(self) -> DisplayError {
        match self {
            Self::NotConfigured(msg) | Self::Unavailable(msg) => DisplayError::Unavailable(msg),
            Self::Failed(msg) => DisplayError::Failed(msg),
        }
    }
}

/// Port abstracting Fulcrum's live settings bridge for displays, input, and power.
pub trait FulcrumControl: Send + Sync {
    fn fetch_outputs(&self) -> Result<Vec<OutputInfo>, DisplayError>;
    fn apply_outputs(
        &self,
        live: &[OutputInfo],
        drafts: &[OutputDraft],
    ) -> Result<Vec<String>, DisplayError>;
    fn load_input_config(&self) -> Result<InputSettings, FulcrumError>;
    fn configure_input(&self, settings: &InputSettings) -> Result<(), FulcrumError>;
    fn load_power_config(&self) -> Result<PowerSettings, FulcrumError>;
    fn configure_power(&self, settings: &PowerSettings) -> Result<(), FulcrumError>;
}

/// Bounded Unix-socket client for Fulcrum's settings bridge.
#[derive(Debug, Clone, Default)]
pub struct SocketFulcrumControl {
    explicit_path: Option<PathBuf>,
}

impl SocketFulcrumControl {
    pub fn from_env() -> Self {
        Self {
            explicit_path: None,
        }
    }

    #[cfg(test)]
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            explicit_path: Some(path.into()),
        }
    }

    fn resolve_path(&self, not_configured_msg: &str) -> Result<PathBuf, FulcrumError> {
        if let Some(path) = &self.explicit_path {
            return Ok(path.clone());
        }
        env::var_os(SOCKET_ENV)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| FulcrumError::NotConfigured(not_configured_msg.into()))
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
    let reply: Value =
        line_exchange_with_timeouts(path, request, max_reply, READ_TIMEOUT, WRITE_TIMEOUT)
            .map_err(|err| match err {
                LineError::Connect(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::NotFound
                            | ErrorKind::ConnectionRefused
                            | ErrorKind::PermissionDenied
                    ) =>
                {
                    FulcrumError::Unavailable(unavailable_msg.into())
                }
                LineError::Connect(e) => {
                    FulcrumError::Failed(format!("Could not reach Fulcrum settings bridge: {e}"))
                }
                LineError::Oversized { limit } => FulcrumError::Failed(format!(
                    "Fulcrum settings bridge reply exceeded maximum size of {limit} bytes."
                )),
                LineError::Incomplete => FulcrumError::Failed(
                    "Fulcrum settings bridge returned an incomplete reply.".into(),
                ),
                LineError::Json(e) => {
                    FulcrumError::Failed(format!("Invalid Fulcrum settings bridge reply: {e}"))
                }
                LineError::Io(e) => {
                    FulcrumError::Failed(format!("Could not talk to Fulcrum settings bridge: {e}"))
                }
            })?;

    if reply["reply"].as_str() == Some("error") {
        let message = reply["message"].as_str().unwrap_or(default_reject_msg);
        return Err(FulcrumError::Failed(message.to_string()));
    }
    Ok(reply)
}

impl FulcrumControl for SocketFulcrumControl {
    fn fetch_outputs(&self) -> Result<Vec<OutputInfo>, DisplayError> {
        let path = self
            .resolve_path("Display controls are available on the CrowbarOS Fulcrum desktop.")
            .map_err(FulcrumError::into_display_error)?;
        let reply = exchange_at(
            &path,
            &json!({ "op": "outputs" }),
            MAX_OUTPUTS_REPLY,
            "Display controls are currently unavailable on this session.",
            "Display request was refused.",
        )
        .map_err(FulcrumError::into_display_error)?;

        if reply["reply"].as_str() != Some("outputs") {
            return Err(DisplayError::Failed(
                "Unexpected reply when reading displays.".into(),
            ));
        }
        #[derive(serde::Deserialize)]
        struct OutputsReply {
            outputs: Vec<OutputInfo>,
        }
        let parsed: OutputsReply = serde_json::from_value(reply)
            .map_err(|e| DisplayError::Failed(format!("Could not parse display list: {e}")))?;
        Ok(parsed.outputs)
    }

    fn apply_outputs(
        &self,
        live: &[OutputInfo],
        drafts: &[OutputDraft],
    ) -> Result<Vec<String>, DisplayError> {
        let path = self
            .resolve_path("Display controls are available on the CrowbarOS Fulcrum desktop.")
            .map_err(FulcrumError::into_display_error)?;
        let mut applied = Vec::new();
        for (output, draft) in live.iter().zip(drafts.iter()) {
            if let Some(request) = draft.to_configure_request(output) {
                let reply = exchange_at(
                    &path,
                    &request,
                    MAX_ACK_REPLY,
                    "Display controls are currently unavailable on this session.",
                    "Display request was refused.",
                )
                .map_err(FulcrumError::into_display_error)?;
                if reply["reply"].as_str() != Some("ok") {
                    return Err(DisplayError::Failed(format!(
                        "Unexpected reply while configuring {}.",
                        output.name
                    )));
                }
                applied.push(output.name.clone());
            }
        }
        Ok(applied)
    }

    fn load_input_config(&self) -> Result<InputSettings, FulcrumError> {
        let path =
            self.resolve_path("Fulcrum settings bridge is not available in this session.")?;
        let reply = exchange_at(
            &path,
            &json!({ "op": "input_config" }),
            MAX_BRIDGE_REPLY,
            "Fulcrum settings bridge is not available in this session.",
            "Fulcrum rejected input query.",
        )?;
        if reply["reply"].as_str() != Some("input_config") {
            return Err(FulcrumError::Failed(
                "Unexpected reply when reading input settings.".into(),
            ));
        }
        Ok(InputSettings {
            schema_version: 1,
            layout: reply["layout"].as_str().unwrap_or("us").to_string(),
            repeat_rate: reply["repeat_rate"].as_i64().unwrap_or(25) as i32,
            repeat_delay: reply["repeat_delay"].as_i64().unwrap_or(200) as i32,
            pointer_speed: reply["pointer_speed"].as_i64().unwrap_or(0) as i32,
            natural_scroll: reply["natural_scroll"].as_bool().unwrap_or(false),
        }
        .clamped())
    }

    fn configure_input(&self, settings: &InputSettings) -> Result<(), FulcrumError> {
        let path =
            self.resolve_path("Fulcrum settings bridge is not available in this session.")?;
        let clean = settings.clone().clamped();
        let reply = exchange_at(
            &path,
            &json!({
                "op": "configure_input",
                "layout": clean.layout,
                "repeat_rate": clean.repeat_rate,
                "repeat_delay": clean.repeat_delay,
                "pointer_speed": clean.pointer_speed,
                "natural_scroll": clean.natural_scroll,
            }),
            MAX_BRIDGE_REPLY,
            "Fulcrum settings bridge is not available in this session.",
            "Fulcrum rejected input change.",
        )?;
        if reply["reply"].as_str() != Some("ok") {
            return Err(FulcrumError::Failed(
                "Unexpected reply when updating input settings.".into(),
            ));
        }
        Ok(())
    }

    fn load_power_config(&self) -> Result<PowerSettings, FulcrumError> {
        let path =
            self.resolve_path("Fulcrum settings bridge is not available in this session.")?;
        let reply = exchange_at(
            &path,
            &json!({ "op": "power_config" }),
            MAX_BRIDGE_REPLY,
            "Fulcrum settings bridge is not available in this session.",
            "Fulcrum rejected power query.",
        )?;
        if reply["reply"].as_str() != Some("power_config") {
            return Err(FulcrumError::Failed(
                "Unexpected reply when reading power settings.".into(),
            ));
        }
        Ok(PowerSettings {
            schema_version: 1,
            lock_after_secs: reply["lock_after_secs"].as_u64().unwrap_or(0) as u32,
            suspend_after_secs: reply["suspend_after_secs"].as_u64().unwrap_or(0) as u32,
        }
        .clamped())
    }

    fn configure_power(&self, settings: &PowerSettings) -> Result<(), FulcrumError> {
        let path =
            self.resolve_path("Fulcrum settings bridge is not available in this session.")?;
        let clean = settings.clone().clamped();
        let reply = exchange_at(
            &path,
            &json!({
                "op": "configure_power",
                "lock_after_secs": clean.lock_after_secs,
                "suspend_after_secs": clean.suspend_after_secs,
            }),
            MAX_BRIDGE_REPLY,
            "Fulcrum settings bridge is not available in this session.",
            "Fulcrum rejected power change.",
        )?;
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
        PathBuf::from("/tmp").join(format!(
            "cb-fulcrum-{}-{label}-{id}.sock",
            std::process::id()
        ))
    }

    #[test]
    fn socket_control_roundtrips_input_and_power_config() {
        let path = short_socket_path("input-power");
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

        let client = SocketFulcrumControl::at(&path);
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

    #[test]
    fn socket_control_rejects_oversized_error_and_unexpected_replies() {
        let path = short_socket_path("oversized");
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
                        let _ = stream
                            .write_all(b"{\"reply\":\"error\",\"message\":\"invalid layout\"}\n");
                    }
                    _ => {
                        let _ = stream.write_all(b"{\"reply\":\"unexpected\"}\n");
                    }
                }
            }
        });

        let client = SocketFulcrumControl::at(&path);
        let err = client.load_input_config().unwrap_err();
        assert!(err.message().contains("exceeded maximum size"), "{err:?}");

        let err = client.configure_input(&InputSettings::default()).unwrap_err();
        assert_eq!(err, FulcrumError::Failed("invalid layout".into()));

        let err = client.configure_input(&InputSettings::default()).unwrap_err();
        assert!(err.message().contains("Unexpected reply"), "{err:?}");

        let err = client.configure_power(&PowerSettings::default()).unwrap_err();
        assert!(err.message().contains("Unexpected reply"), "{err:?}");

        server.join().unwrap();
        let _ = std::fs::remove_file(&path);
    }
}
