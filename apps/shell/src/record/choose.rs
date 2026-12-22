// SPDX-License-Identifier: MIT
use crowbar_protocol::recorder;
use gpui::Keystroke;

use crate::{
    capture::Selection,
    capture_ui::Shortcut,
    compositor::Target,
    picker::{Choice, Confirm, Look, Mode, Setup, Switch},
};

pub(super) const POINTER: &str = "record-pointer";
pub(super) const DESKTOP_SOUND: &str = "record-desktop-sound";
pub(super) const MICROPHONE: &str = "record-microphone";
pub(super) const CAMERA: &str = "record-camera";

pub(super) static SETUP: Setup = Setup {
    name: "Recording controls",
    mode_name: "Record mode",
    opens_in: Mode::Region,
    modes: &[Mode::Region, Mode::Window, Mode::Display],
    switches: &[
        Switch {
            id: POINTER,
            name: "Show pointer",
            label: "Show pointer",
            short: "Pointer",
            hint: "Show pointer · P",
            keys: "P",
            pressed: |stroke: &Keystroke| stroke.key == "p" && !stroke.modifiers.modified(),
            look: Look::Check {
                width: 124.,
                small: 76.,
            },
            starts_on: true,
            takes: false,
            choice: None,
        },
        Switch {
            id: DESKTOP_SOUND,
            name: "Record desktop sound",
            label: "Desktop sound",
            short: "Sound",
            hint: "Record desktop sound · S",
            keys: "S",
            pressed: |stroke: &Keystroke| stroke.key == "s" && !stroke.modifiers.modified(),
            look: Look::Check {
                width: 132.,
                small: 68.,
            },
            starts_on: true,
            takes: false,
            choice: None,
        },
        Switch {
            id: MICROPHONE,
            name: "Record the microphone",
            label: "Microphone",
            short: "Mic",
            hint: "Record the microphone · V",
            keys: "V",
            pressed: |stroke: &Keystroke| stroke.key == "v" && !stroke.modifiers.modified(),
            look: Look::Check {
                width: 116.,
                small: 54.,
            },
            starts_on: false,
            takes: false,
            choice: None,
        },
        Switch {
            id: CAMERA,
            name: "Record the camera",
            label: "Camera",
            short: "Cam",
            hint: "Record the camera · B",
            keys: "B",
            pressed: |stroke: &Keystroke| stroke.key == "b" && !stroke.modifiers.modified(),
            look: Look::Check { width: 90., small: 58. },
            starts_on: false,
            takes: false,
            choice: Some(&Choice {
                name: "Choose a camera",
                hint: "Choose a camera · Shift+B",
                keys: "Shift+B",
                pressed: |stroke: &Keystroke| stroke.key == "b" && stroke.modifiers == gpui::Modifiers::shift(),
            }),
        },
    ],
    one_switch: false,
    prompt: |_, _, _| None,
    confirm: |_| Confirm {
        id: "capture-record",
        name: "Record",
        label: "Record",
        description: "Start after a 3-second countdown",
    },
    shortcuts: |narrow| if narrow { SHORT_KEYS } else { KEYS },
};

/// What `selection` is to the recorder, in whole logical pixels of the display. `None` for a
/// window Fulcrum did not name.
pub(super) fn target(selection: Selection, on: &Target) -> Option<recorder::Target> {
    let output = on.output.clone();
    match selection {
        Selection::Display => Some(recorder::Target::Display { output }),
        Selection::Window { index, .. } => on
            .window_id(index)
            .map(|id| recorder::Target::Window { id: id.to_owned() }),
        Selection::Region { start, end } => {
            let span = |a: f64, b: f64, limit: i32| {
                let from = (a.min(b).floor() as i32).clamp(0, (limit - 1).max(0));
                let to = (a.max(b).ceil() as i32).clamp(from + 1, limit.max(from + 1));
                (from, to - from)
            };
            let (x, width) = span(start.0, end.0, on.width);
            let (y, height) = span(start.1, end.1, on.height);
            Some(recorder::Target::Region {
                output,
                x,
                y,
                width,
                height,
            })
        }
    }
}

const SHORT_KEYS: &[Shortcut] = &[
    ("Drag", "Select a region"),
    ("Enter", "Record selection"),
    ("M", "Record mode"),
    ("W", "Choose window"),
    ("D", "Select display"),
    ("Ctrl+A", "Record display"),
    ("P", "Show pointer"),
    ("S", "Desktop sound"),
    ("V", "Microphone"),
    ("B", "Camera"),
    ("Shift+B", "Choose a camera"),
    ("Space", "Move controls"),
    ("Space + drag", "Slide region"),
    ("Alt · Z", "Hold or toggle loupe"),
    ("Wheel", "Loupe 4×–16×"),
    ("Arrows", "Aim by 1 px"),
    ("Shift + arrows", "Aim by 10 px"),
    ("Tab", "Change ratio"),
    ("R", "Recall region"),
    ("Enter twice", "Set corners"),
    ("Super+Print", "Cancel or stop"),
    ("Esc", "Cancel"),
];

const KEYS: &[Shortcut] = &[
    ("Drag", "Select a region"),
    ("Enter", "Record the selection"),
    ("M", "Choose what to record"),
    ("W", "Choose window with arrows"),
    ("D", "Select the display"),
    ("Ctrl+A", "Record the display"),
    ("P", "Show or hide the pointer"),
    ("S", "Record desktop sound or not"),
    ("V", "Record the microphone or not"),
    ("B", "Record the camera or not"),
    ("Shift+B", "Choose a camera"),
    ("Space", "Move controls to the other edge"),
    ("Space + drag", "Slide the whole region"),
    ("Hold Alt · Z", "Show or toggle the loupe"),
    ("Wheel", "Zoom 4×–16× or hide below 4×"),
    ("Arrows", "Nudge 1 pixel and show loupe"),
    ("Shift + arrows", "Nudge 10 pixels"),
    ("Tab", "Cycle aspect ratio"),
    ("R", "Restore region or draw one"),
    ("Enter twice", "Set both corners in Region"),
    ("Super+Print", "Cancel, or stop a recording"),
    ("Esc", "Cancel"),
];
