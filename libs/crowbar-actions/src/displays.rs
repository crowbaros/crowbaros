// SPDX-License-Identifier: MIT
//! Client of the display messages on Fulcrum's settings bridge.
//!
//! These are library functions for a caller that already knows the bridge's
//! socket, such as Studio Settings' Displays page. No action in the catalog
//! reads or changes displays.

use crate::fulcrum::{FulcrumError, exchange_at};
use crowbar_protocol::settings_bridge::{ConfigureOutput, Outputs, Reply, ReplyKind, Request, TrialOutput};
pub use crowbar_protocol::settings_bridge::{DisplayMode, OutputInfo, OutputTrial};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

const MAX_OUTPUTS_REPLY: usize = 1024 * 1024;
const MAX_ACK_REPLY: usize = 4096;
const UNAVAILABLE: &str = "Display controls are currently unavailable on this session.";
const REFUSED: &str = "Display request was refused.";

/// The mode, place, and scale a caller wants a display to have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputDraft {
    pub width: i32,
    pub height: i32,
    pub refresh: i32,
    pub x: i32,
    pub y: i32,
    pub scale: i32,
    /// Choose this scale explicitly even when it matches the automatic scale.
    pub pin_scale: bool,
}

impl OutputDraft {
    /// A draft that asks for what `output` already has.
    pub fn from_output(output: &OutputInfo) -> Self {
        Self {
            width: output.width,
            height: output.height,
            refresh: output.refresh,
            x: output.x,
            y: output.y,
            scale: output.scale,
            pin_scale: false,
        }
    }

    /// Whether the current output satisfies this draft without a request.
    pub fn matches_output(&self, output: &OutputInfo) -> bool {
        self.width == output.width
            && self.height == output.height
            && self.refresh == output.refresh
            && self.x == output.x
            && self.y == output.y
            && self.scale == output.scale
            && !self.pin_scale
    }

    /// This draft's changes from `before`, made again on `now`: each of the
    /// mode, the place, and the scale this draft changed is taken from it,
    /// and the rest from `now`.
    pub fn carried_onto(&self, before: &OutputInfo, now: &OutputInfo) -> Self {
        let mut carried = Self::from_output(now);
        if self.width != before.width || self.height != before.height || self.refresh != before.refresh {
            (carried.width, carried.height, carried.refresh) = (self.width, self.height, self.refresh);
        }
        if self.x != before.x || self.y != before.y {
            (carried.x, carried.y) = (self.x, self.y);
        }
        if self.pin_scale || self.scale != before.scale {
            carried.scale = self.scale;
            carried.pin_scale = self.pin_scale;
        }
        carried
    }

    /// The mode this draft asks for.
    pub fn mode(&self) -> DisplayMode {
        DisplayMode {
            width: self.width,
            height: self.height,
            refresh: self.refresh,
        }
    }

    /// The `configure_output` request that brings `live` to this draft, naming
    /// a changed mode or place as a whole and any changed or pinned scale.
    /// None when no request is needed.
    pub fn to_configure_request(&self, live: &OutputInfo) -> Option<Value> {
        if self.matches_output(live) {
            return None;
        }
        let mode_differs = self.width != live.width || self.height != live.height || self.refresh != live.refresh;
        let place_differs = self.x != live.x || self.y != live.y;
        let set_scale = self.pin_scale || self.scale != live.scale;
        Some(json!(Request::ConfigureOutput(ConfigureOutput {
            name: live.name.clone(),
            width: mode_differs.then_some(i64::from(self.width)),
            height: mode_differs.then_some(i64::from(self.height)),
            refresh: mode_differs.then_some(i64::from(self.refresh)),
            x: place_differs.then_some(i64::from(self.x)),
            y: place_differs.then_some(i64::from(self.y)),
            scale: set_scale.then_some(i64::from(self.scale)),
        })))
    }
}

/// The `outputs` request, which asks Fulcrum for the connected displays.
pub fn outputs_request() -> Value {
    json!(Request::Outputs)
}

/// Reads the displays out of Fulcrum's reply to an `outputs` request.
pub fn parse_outputs_reply(reply: Value) -> Result<Vec<OutputInfo>, FulcrumError> {
    if ReplyKind::of(&reply) != Some(ReplyKind::Outputs) {
        return Err(FulcrumError::Failed("Unexpected reply when reading displays.".into()));
    }
    let Outputs { outputs } = serde_json::from_value(reply)
        .map_err(|e| FulcrumError::Failed(format!("Could not parse display list: {e}")))?;
    Ok(outputs)
}

/// Asks the settings bridge at `socket` for the connected displays.
pub fn fetch_outputs(socket: &Path) -> Result<Vec<OutputInfo>, FulcrumError> {
    parse_outputs_reply(exchange_at(
        socket,
        &outputs_request(),
        MAX_OUTPUTS_REPLY,
        UNAVAILABLE,
        REFUSED,
    )?)
}

/// Shows a mode until Fulcrum's deadline without saving it to the layout.
pub fn trial_output(socket: &Path, name: &str, mode: DisplayMode) -> Result<OutputTrial, FulcrumError> {
    let request = Request::TrialOutput(TrialOutput {
        name: name.to_owned(),
        width: i64::from(mode.width),
        height: i64::from(mode.height),
        refresh: i64::from(mode.refresh),
    });
    let reply = exchange_at(socket, &json!(request), MAX_ACK_REPLY, UNAVAILABLE, REFUSED)?;
    match serde_json::from_value(reply) {
        Ok(Reply::OutputTrial(trial)) if trial.name == name && trial.deadline_ns > 0 => Ok(trial),
        _ => Err(FulcrumError::Failed(
            "Missing or invalid display trial deadline.".into(),
        )),
    }
}

/// Time left on the same monotonic clock Fulcrum used to start the trial.
pub fn trial_remaining(trial: &OutputTrial) -> Duration {
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    let deadline = Duration::from_nanos(u64::try_from(trial.deadline_ns).unwrap_or_default());
    deadline.saturating_sub(Duration::try_from(now).unwrap_or(Duration::MAX))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputDecision {
    Keep,
    Revert,
}

/// Keeps or cancels the exact display trial Fulcrum acknowledged.
pub fn decide_output(socket: &Path, trial: &OutputTrial, decision: OutputDecision) -> Result<(), FulcrumError> {
    let request = match decision {
        OutputDecision::Keep => Request::ConfirmOutput(trial.clone()),
        OutputDecision::Revert => Request::RevertOutput(trial.clone()),
    };
    acknowledge(socket, &json!(request), &trial.name)
}

fn acknowledge(socket: &Path, request: &Value, name: &str) -> Result<(), FulcrumError> {
    let reply = exchange_at(socket, request, MAX_ACK_REPLY, UNAVAILABLE, REFUSED)?;
    if ReplyKind::of(&reply) == Some(ReplyKind::Ok) {
        Ok(())
    } else {
        Err(FulcrumError::Failed(format!(
            "Unexpected reply while configuring {name}."
        )))
    }
}

/// Why [`apply_outputs`] stopped: the names of the displays it configured
/// before the request that failed, and how that request failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyStopped {
    pub applied: Vec<String>,
    pub error: FulcrumError,
}

/// Sends one `configure_output` request to the settings bridge at `socket`
/// for each display whose draft differs from it, pairing `live` with `drafts`
/// in order, and stops at the first that fails. Returns the names of the
/// displays it configured.
pub fn apply_outputs(socket: &Path, live: &[OutputInfo], drafts: &[OutputDraft]) -> Result<Vec<String>, ApplyStopped> {
    let mut applied = Vec::new();
    for (output, draft) in live.iter().zip(drafts.iter()) {
        if let Some(request) = draft.to_configure_request(output) {
            if let Err(error) = acknowledge(socket, &request, &output.name) {
                return Err(ApplyStopped { applied, error });
            }
            applied.push(output.name.clone());
        }
    }
    Ok(applied)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;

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

    fn socket_path(label: &str) -> PathBuf {
        PathBuf::from("/tmp").join(format!("cb-act-displays-{}-{label}.sock", std::process::id()))
    }

    fn mode(width: i32, height: i32, refresh: i32) -> DisplayMode {
        DisplayMode { width, height, refresh }
    }

    #[test]
    fn display_client_speaks_fulcrums_settings_bridge_contract() {
        let path = socket_path("contract");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();

        let server = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for reply in [
                contract!("outputs.reply"),
                contract!("configure_output.reply"),
                contract!("trial_output.reply"),
                contract!("confirm_output.reply"),
                contract!("trial_output.reply"),
                contract!("revert_output.reply"),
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

        let outputs = fetch_outputs(&path).unwrap();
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
                pin_scale: false,
            },
            OutputDraft::from_output(&outputs[1]),
        ];
        assert_eq!(apply_outputs(&path, &outputs, &drafts), Ok(vec!["DP-1".to_string()]));

        for decision in [OutputDecision::Keep, OutputDecision::Revert] {
            let trial = trial_output(&path, "DP-1", mode(1920, 1080, 59_951)).unwrap();
            assert_eq!(trial.name, "DP-1");
            assert_eq!(trial.deadline_ns, 15_000_000_000);
            decide_output(&path, &trial, decision).unwrap();
        }
        assert_eq!(
            server.join().unwrap(),
            [
                contract!("outputs.request"),
                contract!("configure_output.request"),
                contract!("trial_output.request"),
                contract!("confirm_output.request"),
                contract!("trial_output.request"),
                contract!("revert_output.request"),
            ]
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn an_absolute_trial_deadline_counts_only_the_time_still_available() {
        let clock = || Duration::try_from(rustix::time::clock_gettime(rustix::time::ClockId::Monotonic)).unwrap();
        let before = clock();
        for deadline in [Duration::ZERO, before, before + Duration::from_secs(8)] {
            let trial = OutputTrial {
                name: "DP-1".into(),
                deadline_ns: i64::try_from(deadline.as_nanos()).unwrap(),
            };
            let remaining = trial_remaining(&trial);
            assert!((deadline.saturating_sub(clock())..=deadline.saturating_sub(before)).contains(&remaining));
        }
    }

    #[test]
    fn an_apply_that_stops_partway_names_the_displays_it_configured() {
        let path = socket_path("partway");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            for reply in [r#"{"reply":"ok"}"#, r#"{"reply":"error","message":"mode refused"}"#] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(stream.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                stream.write_all(format!("{reply}\n").as_bytes()).unwrap();
            }
        });
        let first = OutputInfo {
            name: "DP-1".into(),
            identity: "EDID-DP-1".into(),
            width: 1920,
            height: 1080,
            refresh: 60000,
            x: 0,
            y: 0,
            scale: 120,
            modes: vec![],
        };
        let live = [
            first.clone(),
            OutputInfo {
                name: "DP-2".into(),
                identity: "EDID-DP-2".into(),
                x: 1920,
                ..first
            },
        ];
        let drafts: Vec<OutputDraft> = live
            .iter()
            .map(|output| OutputDraft {
                scale: 180,
                ..OutputDraft::from_output(output)
            })
            .collect();

        assert_eq!(
            apply_outputs(&path, &live, &drafts),
            Err(ApplyStopped {
                applied: vec!["DP-1".to_string()],
                error: FulcrumError::Rejected("mode refused".into()),
            })
        );
        server.join().unwrap();
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_draft_carried_onto_a_newer_reading_keeps_only_the_parts_it_changed() {
        let before = OutputInfo {
            name: "DP-2".into(),
            identity: "EDID-DP-2".into(),
            width: 1920,
            height: 1080,
            refresh: 60000,
            x: 1920,
            y: 0,
            scale: 120,
            modes: vec![],
        };
        let now = OutputInfo {
            x: 960,
            y: 40,
            scale: 150,
            ..before.clone()
        };
        let mut draft = OutputDraft::from_output(&before);
        draft.width = 1280;
        draft.height = 720;

        let carried = draft.carried_onto(&before, &now);

        assert_eq!(carried.mode(), mode(1280, 720, 60000));
        assert_eq!((carried.x, carried.y, carried.scale), (960, 40, 150));
        draft.y = 10;
        draft.scale = 240;
        let carried = draft.carried_onto(&before, &now);
        assert_eq!((carried.x, carried.y), (1920, 10), "a place is carried whole");
        assert_eq!(carried.scale, 240);
    }

    #[test]
    fn configure_request_only_includes_changed_fields() {
        let live = OutputInfo {
            name: "Virtual-1".into(),
            identity: "EDID-Virtual-1".into(),
            width: 1280,
            height: 720,
            refresh: 60000,
            x: 0,
            y: 0,
            scale: 120,
            modes: vec![mode(1280, 720, 60000), mode(1920, 1080, 59951)],
        };
        let mut draft = OutputDraft::from_output(&live);
        assert!(draft.to_configure_request(&live).is_none());
        let pinned = OutputDraft {
            pin_scale: true,
            ..draft.clone()
        };
        assert_eq!(
            pinned.to_configure_request(&live),
            Some(json!({ "op": "configure_output", "name": "Virtual-1", "scale": 120 }))
        );
        let denser = OutputInfo {
            scale: 180,
            ..live.clone()
        };
        assert_eq!(pinned.carried_onto(&live, &denser), pinned);

        draft.scale = 150;
        assert_eq!(
            draft.to_configure_request(&live),
            Some(json!({
                "op": "configure_output",
                "name": "Virtual-1",
                "scale": 150
            }))
        );

        draft.width = 1920;
        draft.height = 1080;
        draft.refresh = 59951;
        assert_eq!(
            draft.to_configure_request(&live),
            Some(json!({
                "op": "configure_output",
                "name": "Virtual-1",
                "width": 1920,
                "height": 1080,
                "refresh": 59951,
                "scale": 150
            }))
        );
    }

    #[test]
    fn a_display_request_is_the_line_its_op_and_then_each_field_in_the_contracts_order_make() {
        assert_eq!(outputs_request().to_string(), json!({ "op": "outputs" }).to_string());

        let live = OutputInfo {
            name: "Virtual-1".into(),
            identity: "EDID-Virtual-1".into(),
            width: 1280,
            height: 720,
            refresh: 60000,
            x: 0,
            y: 0,
            scale: 120,
            modes: vec![mode(1280, 720, 60000), mode(1920, 1080, 59951)],
        };
        let everything = OutputDraft {
            width: 1920,
            height: 1080,
            refresh: 59951,
            x: -1920,
            y: 360,
            scale: 150,
            pin_scale: false,
        };
        assert_eq!(
            everything.to_configure_request(&live).unwrap().to_string(),
            json!({
                "op": "configure_output",
                "name": "Virtual-1",
                "width": 1920,
                "height": 1080,
                "refresh": 59951,
                "x": -1920,
                "y": 360,
                "scale": 150,
            })
            .to_string()
        );

        let moved = OutputDraft {
            y: 360,
            ..OutputDraft::from_output(&live)
        };
        assert_eq!(
            moved.to_configure_request(&live).unwrap().to_string(),
            json!({ "op": "configure_output", "name": "Virtual-1", "x": 0, "y": 360 }).to_string()
        );
    }

    #[test]
    fn a_missing_socket_is_unavailable_and_a_reply_that_is_not_the_display_list_fails() {
        let missing = socket_path("missing");
        let _ = std::fs::remove_file(&missing);
        assert_eq!(
            fetch_outputs(&missing),
            Err(FulcrumError::Unavailable(UNAVAILABLE.into()))
        );

        assert_eq!(
            parse_outputs_reply(json!({ "reply": "ok" })),
            Err(FulcrumError::Failed("Unexpected reply when reading displays.".into()))
        );
        let Err(FulcrumError::Failed(message)) = parse_outputs_reply(json!({ "reply": "outputs", "outputs": [{}] }))
        else {
            panic!("a display with no name must not parse");
        };
        assert!(message.starts_with("Could not parse display list: "), "{message}");
    }
}
