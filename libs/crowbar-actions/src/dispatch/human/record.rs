// SPDX-License-Identifier: MIT

use super::printable;
use crate::record::RecordStarted;
use crowbar_protocol::recorder::{Ending, Saved, Source, State, Target};
use serde_json::Value;

fn named(target: &Target) -> String {
    match target {
        Target::Display { output } => printable(output),
        Target::Region {
            output,
            x,
            y,
            width,
            height,
        } => format!("{width}x{height} at {x},{y} on {}", printable(output)),
        Target::Window { id } => format!("window {}", printable(id)),
    }
}

fn raw(output: &Value) -> String {
    serde_json::to_string_pretty(output).unwrap_or_default()
}

pub(super) fn started(output: &Value) -> String {
    serde_json::from_value::<RecordStarted>(output.clone()).map_or_else(
        |_| raw(output),
        |started| {
            format!(
                "Recording {}.\nStop it with: crowbar record stop",
                named(&started.target)
            )
        },
    )
}

pub(super) fn saved(output: &Value) -> String {
    let Ok(saved) = serde_json::from_value::<Saved>(output.clone()) else {
        return raw(output);
    };
    let path = printable(&saved.path);
    let reason = match saved.ending {
        Ending::Stopped => return format!("Saved {path}"),
        Ending::PersonStopped => return format!("Saved the Agent's recording: {path}"),
        Ending::Locked => "the desktop locked",
        Ending::WindowClosed => "its window closed",
        Ending::DisplayRemoved => "its display went away",
        Ending::LowDisk => "the disk is almost full",
        Ending::Failed => "something failed",
        Ending::Interrupted => "the recorder was interrupted",
        Ending::TimeLimit => "it was as long as it was to be",
        Ending::ShareEnded => "its share ended",
        Ending::TurnEnded => "the Agent's turn ended",
    };
    format!("Saved {path}\nIt had already stopped because {reason}.")
}

fn heard(desktop: Source, microphone: Source) -> String {
    let source = |name: &str, source: Source| match source {
        Source::Off => None,
        Source::On => Some(name.to_owned()),
        Source::Lost => Some(format!("{name} (lost)")),
    };
    let on: Vec<_> = [source("desktop sound", desktop), source("microphone", microphone)]
        .into_iter()
        .flatten()
        .collect();
    if on.is_empty() {
        "Sound: none.".into()
    } else {
        format!("Sound: {}.", on.join(", "))
    }
}

pub(super) fn status(output: &Value) -> String {
    match serde_json::from_value::<State>(output.clone()) {
        Ok(State::Idle) => "Nothing is being recorded.".into(),
        Ok(State::Starting { target, .. }) => format!("Starting to record {}.", named(&target)),
        Ok(State::Recording {
            target,
            elapsed_ms,
            paused,
            desktop_sound,
            microphone,
            camera,
            thread,
            ..
        }) => {
            let (minutes, seconds) = (elapsed_ms / 60_000, elapsed_ms / 1000 % 60);
            let state = if paused {
                format!("Paused at {minutes}:{seconds:02}, recording {}.", named(&target))
            } else {
                format!("Recording {} for {minutes}:{seconds:02}.", named(&target))
            };
            let seen = match camera {
                Source::Off => "",
                Source::On => "\nCamera: on.",
                Source::Lost => "\nCamera: lost.",
            };
            let whose = thread.map_or(String::new(), |thread| {
                format!("\nThe Agent records it, for thread {}.", printable(&thread))
            });
            format!("{state}{whose}\n{}{seen}", heard(desktop_sound, microphone))
        }
        Ok(State::Saving) => "Saving a recording.".into(),
        Err(_) => raw(output),
    }
}
