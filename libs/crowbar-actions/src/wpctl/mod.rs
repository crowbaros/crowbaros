// SPDX-License-Identifier: MIT
//! What CrowbarOS knows of WirePlumber's `wpctl`: the arguments of each
//! command it is run with, how a volume is written and read, and, in
//! [`status`], the reader of the text `wpctl status` prints.
//!
//! Nothing here runs a process or changes a setting. A caller takes the
//! program's name ([`PROGRAM`]) or its path ([`PROGRAM_PATH`]) from here, runs
//! it itself, and words its own errors.

pub mod status;
#[cfg(test)]
mod tests;

use std::fmt;

/// The program's name, for a caller that finds it on `PATH` or names it to
/// the person.
pub const PROGRAM: &str = "wpctl";

/// The program's path, for a caller that runs it by path.
pub const PROGRAM_PATH: &str = "/usr/bin/wpctl";

/// The node a command acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Node {
    /// Whichever sink is the default when the command runs.
    DefaultSink,
    /// Whichever source is the default when the command runs.
    DefaultSource,
    /// The node of this ID, as `wpctl status` numbers it.
    Id(u32),
}

impl fmt::Display for Node {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DefaultSink => f.write_str("@DEFAULT_AUDIO_SINK@"),
            Self::DefaultSource => f.write_str("@DEFAULT_AUDIO_SOURCE@"),
            Self::Id(id) => write!(f, "{id}"),
        }
    }
}

/// The arguments that print every node: `status`.
pub fn status_args() -> Vec<String> {
    vec!["status".to_owned()]
}

/// The arguments that print a node's volume, for [`read_volume`]:
/// `get-volume <node>`.
pub fn get_volume_args(node: Node) -> Vec<String> {
    vec!["get-volume".to_owned(), node.to_string()]
}

/// The arguments that set a node's volume to `level`, written as
/// [`format_volume`] writes it under `ceiling`: `set-volume <node> <level>`.
pub fn set_volume_args(node: Node, level: f32, ceiling: f32) -> Vec<String> {
    vec!["set-volume".to_owned(), node.to_string(), format_volume(level, ceiling)]
}

/// The arguments that mute a node or end its mute: `set-mute <node> 1` or
/// `set-mute <node> 0`.
pub fn set_mute_args(node: Node, muted: bool) -> Vec<String> {
    vec![
        "set-mute".to_owned(),
        node.to_string(),
        if muted { "1" } else { "0" }.to_owned(),
    ]
}

/// The arguments that mute a node that is not muted and end the mute of one
/// that is: `set-mute <node> toggle`.
pub fn toggle_mute_args(node: Node) -> Vec<String> {
    vec!["set-mute".to_owned(), node.to_string(), "toggle".to_owned()]
}

/// The arguments that make the node of this ID the default of its kind:
/// `set-default <id>`.
pub fn set_default_args(id: u32) -> Vec<String> {
    vec!["set-default".to_owned(), id.to_string()]
}

/// A level held between nothing and `ceiling`, where `1.0` is 100 percent.
/// A level that is not a finite number is nothing.
pub fn clamp_level(level: f32, ceiling: f32) -> f32 {
    if !level.is_finite() {
        return 0.0;
    }
    level.clamp(0.0, ceiling)
}

/// A level as a command takes it: [`clamp_level`] under `ceiling`, with two
/// decimals.
pub fn format_volume(level: f32, ceiling: f32) -> String {
    format!("{:.2}", clamp_level(level, ceiling))
}

/// A level as a whole percent, rounded, and no more than `ceiling` percent.
pub fn level_percent(level: f32, ceiling: f32) -> u32 {
    (level * 100.0).round().clamp(0.0, ceiling) as u32
}

/// What `wpctl get-volume` prints of a node.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Volume {
    /// The number as printed, where `1.0` is 100 percent: finite and not
    /// negative, and otherwise unchecked.
    pub level: f32,
    pub muted: bool,
}

/// Reads what `wpctl get-volume` prints: `Volume: 0.65`, with `[MUTED]`
/// after the number where the node is muted.
///
/// `None` where the text does not open with `Volume:`, where no number
/// follows it, or where the number is negative or not finite.
pub fn read_volume(text: &str) -> Option<Volume> {
    let rest = text.trim().strip_prefix("Volume:")?.trim();
    let muted = rest.contains("[MUTED]");
    let level: f32 = rest.split_whitespace().next()?.parse().ok()?;
    if !level.is_finite() || level < 0.0 {
        return None;
    }
    Some(Volume { level, muted })
}
