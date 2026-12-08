// SPDX-License-Identifier: MIT
//! Bounded IPC client and OS port for Fulcrum's display settings bridge
//! (`CROWBAR_DISPLAY_SOCKET`).
//!
//! Input and power settings moved to `crowbar-actions` (ADR 0049); displays
//! remain here until their action slice (#580) moves them.

use crate::displays::{DisplayError, OutputDraft, OutputInfo};
use crowbar_actions::fulcrum::{FulcrumError as ActionsFulcrumError, SOCKET_ENV, exchange_at};
use serde_json::{Value, json};
use std::env;
use std::path::{Path, PathBuf};

const MAX_OUTPUTS_REPLY: usize = 1024 * 1024;
const MAX_ACK_REPLY: usize = 4096;

fn into_display_error(err: ActionsFulcrumError) -> DisplayError {
    match err {
        ActionsFulcrumError::NotConfigured(msg) | ActionsFulcrumError::Unavailable(msg) => {
            DisplayError::Unavailable(msg)
        }
        ActionsFulcrumError::Rejected(msg) | ActionsFulcrumError::Failed(msg) => DisplayError::Failed(msg),
    }
}

/// Port abstracting Fulcrum's live settings bridge for displays.
pub(crate) trait FulcrumControl: Send + Sync {
    fn fetch_outputs(&self) -> Result<Vec<OutputInfo>, DisplayError>;
    fn apply_outputs(&self, live: &[OutputInfo], drafts: &[OutputDraft]) -> Result<Vec<String>, DisplayError>;
}

/// Bounded Unix-socket client for Fulcrum's display settings bridge.
#[derive(Debug, Clone, Default)]
pub(crate) struct SocketFulcrumControl {
    explicit_path: Option<PathBuf>,
}

impl SocketFulcrumControl {
    pub(crate) fn from_env() -> Self {
        Self { explicit_path: None }
    }

    #[cfg(test)]
    pub(crate) fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            explicit_path: Some(path.into()),
        }
    }

    fn resolve_path(&self, not_configured_msg: &str) -> Result<PathBuf, DisplayError> {
        if let Some(path) = &self.explicit_path {
            return Ok(path.clone());
        }
        env::var_os(SOCKET_ENV)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| DisplayError::Unavailable(not_configured_msg.into()))
    }
}

fn exchange(path: &Path, request: &Value, max_reply: usize) -> Result<Value, DisplayError> {
    exchange_at(
        path,
        request,
        max_reply,
        "Display controls are currently unavailable on this session.",
        "Display request was refused.",
    )
    .map_err(into_display_error)
}

impl FulcrumControl for SocketFulcrumControl {
    fn fetch_outputs(&self) -> Result<Vec<OutputInfo>, DisplayError> {
        let path = self.resolve_path("Display controls are available on the CrowbarOS Fulcrum desktop.")?;
        let reply = exchange(&path, &json!({ "op": "outputs" }), MAX_OUTPUTS_REPLY)?;

        if reply["reply"].as_str() != Some("outputs") {
            return Err(DisplayError::Failed("Unexpected reply when reading displays.".into()));
        }
        #[derive(serde::Deserialize)]
        struct OutputsReply {
            outputs: Vec<OutputInfo>,
        }
        let parsed: OutputsReply = serde_json::from_value(reply)
            .map_err(|e| DisplayError::Failed(format!("Could not parse display list: {e}")))?;
        Ok(parsed.outputs)
    }

    fn apply_outputs(&self, live: &[OutputInfo], drafts: &[OutputDraft]) -> Result<Vec<String>, DisplayError> {
        let path = self.resolve_path("Display controls are available on the CrowbarOS Fulcrum desktop.")?;
        let mut applied = Vec::new();
        for (output, draft) in live.iter().zip(drafts.iter()) {
            if let Some(request) = draft.to_configure_request(output) {
                let reply = exchange(&path, &request, MAX_ACK_REPLY)?;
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::displays::DisplayMode;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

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

    fn mode(width: i32, height: i32, refresh: i32) -> DisplayMode {
        DisplayMode { width, height, refresh }
    }

    #[test]
    fn socket_control_speaks_fulcrums_settings_bridge_contract() {
        let path = PathBuf::from("/tmp").join(format!("cb-disp-contract-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();

        let server = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for reply in [contract!("outputs.reply"), contract!("configure_output.reply")] {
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

        let control = SocketFulcrumControl::at(&path);
        let outputs = control.fetch_outputs().unwrap();
        assert_eq!(
            outputs,
            [
                OutputInfo {
                    name: "DP-1".into(),
                    identity: "CRB Studio 27 SN0042".into(),
                    width: 2560,
                    height: 1440,
                    refresh: 60000,
                    x: 0,
                    y: 0,
                    scale: 120,
                    modes: vec![mode(2560, 1440, 60000), mode(1920, 1080, 59951)],
                },
                OutputInfo {
                    name: "HDMI-A-1".into(),
                    identity: "HDMI-A-1".into(),
                    width: 1920,
                    height: 1080,
                    refresh: 60000,
                    x: 2560,
                    y: 0,
                    scale: 120,
                    modes: vec![mode(1920, 1080, 60000)],
                },
            ]
        );

        let drafts = [
            OutputDraft {
                width: 1920,
                height: 1080,
                refresh: 59951,
                x: 2560,
                y: 1080,
                scale: 180,
            },
            OutputDraft::from_output(&outputs[1]),
        ];
        assert_eq!(control.apply_outputs(&outputs, &drafts), Ok(vec!["DP-1".to_string()]));

        assert_eq!(
            server.join().unwrap(),
            [contract!("outputs.request"), contract!("configure_output.request")]
        );
        let _ = std::fs::remove_file(&path);
    }
}
