// SPDX-License-Identifier: MIT
use crate::ActionError;
use crate::wpctl::status::{self, StatusList, StatusRow, StatusTree};
use crate::wpctl::{self, Node};
use serde::{Deserialize, Serialize};
use std::process::Command;
use std::time::Duration;

#[cfg(test)]
mod tests;

/// The maximum volume in whole percentage points, including amplification.
pub const MAX_VOLUME_PERCENT: u32 = 150;

const DEFAULT_CHECKS: u32 = 10;
const DEFAULT_CHECK_EVERY: Duration = Duration::from_millis(50);

/// Arguments for `sound get`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundGetArgs {}

/// A device from the current PipeWire graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioEndpoint {
    pub id: u32,
    pub name: String,
    pub volume_percent: u32,
    pub muted: bool,
    pub is_default: bool,
}

/// The current output and input devices, in WirePlumber's order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundSnapshot {
    pub outputs: Vec<AudioEndpoint>,
    pub inputs: Vec<AudioEndpoint>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EndpointKind {
    Output,
    Input,
}

impl EndpointKind {
    pub fn endpoints(self, snapshot: &SoundSnapshot) -> &[AudioEndpoint] {
        match self {
            Self::Output => &snapshot.outputs,
            Self::Input => &snapshot.inputs,
        }
    }
}

/// The kind and name guard against a different device reusing an ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub kind: EndpointKind,
    pub id: u32,
    pub name: String,
}

impl Target {
    pub fn new(kind: EndpointKind, endpoint: &AudioEndpoint) -> Self {
        Self {
            kind,
            id: endpoint.id,
            name: endpoint.name.clone(),
        }
    }

    pub fn find<'a>(&self, snapshot: &'a SoundSnapshot) -> Option<&'a AudioEndpoint> {
        self.kind
            .endpoints(snapshot)
            .iter()
            .find(|ep| ep.id == self.id && ep.name == self.name)
    }

    fn check<'a>(&self, snapshot: &'a SoundSnapshot) -> Result<&'a AudioEndpoint, ActionError> {
        let matches = snapshot
            .outputs
            .iter()
            .chain(&snapshot.inputs)
            .filter(|ep| ep.id == self.id);
        self.find(snapshot).filter(|_| matches.count() == 1).ok_or_else(|| {
            ActionError::conflict(format!(
                "Audio device {} is gone or has changed. Run 'crowbar sound get' and choose a device again.",
                self.id
            ))
        })
    }
}

/// One absolute change to a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Change {
    Default {},
    Volume { percent: u32 },
    Mute { muted: bool },
}

/// Arguments for `sound set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundSetArgs {
    pub target: Target,
    pub change: Change,
}

fn endpoint_of(row: &StatusRow<'_>) -> Option<AudioEndpoint> {
    let volume = row.volume?;
    let level = volume.level?;
    if !level.is_finite() || level < 0.0 {
        return None;
    }
    Some(AudioEndpoint {
        id: row.id?,
        name: row.name.to_owned(),
        volume_percent: wpctl::level_percent(level, MAX_VOLUME_PERCENT as f32),
        muted: volume.muted,
        is_default: row.is_default,
    })
}

fn offline() -> ActionError {
    ActionError::unavailable("PipeWire audio service is not running.")
}

fn parse_status(raw: &str) -> Result<SoundSnapshot, ActionError> {
    if !raw
        .lines()
        .any(|line| line.trim() == "Audio" || line.starts_with("PipeWire "))
    {
        return Err(offline());
    }
    let mut snapshot = SoundSnapshot::default();
    for section in status::read(raw) {
        let devices = match (section.tree, section.list) {
            (StatusTree::Audio, Some(StatusList::Sinks)) => &mut snapshot.outputs,
            (StatusTree::Audio, Some(StatusList::Sources)) => &mut snapshot.inputs,
            _ => continue,
        };
        devices.extend(section.rows.iter().filter_map(endpoint_of));
    }
    Ok(snapshot)
}

fn status_not_run(err: &std::io::Error) -> ActionError {
    if err.kind() == std::io::ErrorKind::NotFound {
        ActionError::unavailable(format!("WirePlumber (`{}`) is not installed.", wpctl::PROGRAM))
    } else {
        ActionError::unavailable(format!("Could not run `{}`: {err}", wpctl::PROGRAM))
    }
}

/// Reads the outputs and inputs of `sound get` from PipeWire.
pub fn get() -> Result<SoundSnapshot, ActionError> {
    let output = Command::new(wpctl::PROGRAM)
        .args(wpctl::status_args())
        .output()
        .map_err(|err| status_not_run(&err))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("Could not connect") || stderr.contains("No such file") || stderr.trim().is_empty() {
            return Err(offline());
        }
        return Err(ActionError::io(format!(
            "Could not query PipeWire audio state: {}",
            stderr.trim().escape_debug()
        )));
    }
    parse_status(&String::from_utf8_lossy(&output.stdout))
}

fn change_args(id: u32, change: Change) -> Vec<String> {
    match change {
        Change::Default {} => wpctl::set_default_args(id),
        Change::Volume { percent } => {
            wpctl::set_volume_args(Node::Id(id), percent as f32 / 100.0, MAX_VOLUME_PERCENT as f32 / 100.0)
        }
        Change::Mute { muted } => wpctl::set_mute_args(Node::Id(id), muted),
    }
}

fn write(id: u32, change: Change) -> Result<(), ActionError> {
    let output = Command::new(wpctl::PROGRAM)
        .args(change_args(id, change))
        .output()
        .map_err(|err| ActionError::io(format!("Could not invoke `{}`: {err}", wpctl::PROGRAM)))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = stderr.trim();
    Err(ActionError::io(if detail.is_empty() {
        "PipeWire rejected the audio change.".into()
    } else {
        format!("PipeWire rejected the audio change: {}", detail.escape_debug())
    }))
}

/// Changes one device through PipeWire and reads back the graph.
pub fn set(args: &SoundSetArgs) -> Result<SoundSnapshot, ActionError> {
    set_with(args, get, write)
}

/// Checks the target against a fresh read and writes at most once, only when needed.
/// WirePlumber can take a moment to follow a new default, so success waits for it.
pub fn set_with(
    args: &SoundSetArgs,
    mut read: impl FnMut() -> Result<SoundSnapshot, ActionError>,
    write: impl FnOnce(u32, Change) -> Result<(), ActionError>,
) -> Result<SoundSnapshot, ActionError> {
    if args.target.name.trim().is_empty() {
        return Err(ActionError::invalid_input(
            "Provide the device name from 'crowbar sound get'.",
        ));
    }
    if let Change::Volume { percent } = args.change
        && percent > MAX_VOLUME_PERCENT
    {
        return Err(ActionError::invalid_input(format!(
            "Volume must be a whole percentage from 0 to {MAX_VOLUME_PERCENT}."
        )));
    }
    let current = read()?;
    let endpoint = args.target.check(&current)?;
    let unchanged = match args.change {
        Change::Default {} => endpoint.is_default,
        Change::Volume { percent } => endpoint.volume_percent == percent && percent < MAX_VOLUME_PERCENT,
        Change::Mute { muted } => endpoint.muted == muted,
    };
    if unchanged {
        return Ok(current);
    }
    write(endpoint.id, args.change)?;
    let mut updated = read()?;
    for _ in 0..DEFAULT_CHECKS {
        if !matches!(args.change, Change::Default {}) || args.target.check(&updated)?.is_default {
            break;
        }
        std::thread::sleep(DEFAULT_CHECK_EVERY);
        updated = read()?;
    }
    let endpoint = args.target.check(&updated)?;
    if matches!(args.change, Change::Default {}) && !endpoint.is_default {
        return Err(ActionError::io(format!(
            "PipeWire has not made {} the default. Check the devices and try again.",
            args.target.name.escape_debug()
        )));
    }
    Ok(updated)
}
