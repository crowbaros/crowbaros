// SPDX-License-Identifier: MIT
use gpui::{ClipboardItem, Context, Entity, Keystroke, Window};

use super::{Overlay, Screen};
use crate::{
    capture_ui::Shortcut,
    model::{Model, Popover},
    picker::{Confirm, Event, Host, Look, Mode, Picker, Setup, Switch},
};

pub(super) const EDIT: &str = "annotate";
pub(super) const ASK: &str = "capture-ask";

pub(super) static SETUP: Setup = Setup {
    name: "Screenshot controls",
    opens_in: Mode::Smart,
    modes: &[Mode::Smart, Mode::Region, Mode::Window, Mode::Display],
    switches: &[
        Switch {
            id: EDIT,
            name: "Edit before saving",
            label: "Edit first",
            short: "Edit first",
            hint: "Edit first · E",
            keys: "E",
            pressed: |stroke: &Keystroke| {
                let mods = stroke.modifiers;
                matches!(stroke.key.as_str(), "e" | "a")
                    && !(mods.control || mods.alt || mods.platform || mods.function)
            },
            look: Look::Check {
                width: 102.,
                small: 70.,
            },
            starts_on: false,
            takes: false,
        },
        Switch {
            id: ASK,
            name: "Ask Agent",
            label: "Ask Agent",
            short: "Ask",
            hint: "Ask Agent · Ctrl+Shift+A",
            keys: "Control+Shift+A",
            pressed: asks_agent,
            look: Look::Button,
            starts_on: false,
            takes: true,
        },
    ],
    one_switch: true,
    prompt,
    confirm,
    shortcuts: |narrow| if narrow { SHORT_KEYS } else { KEYS },
};

pub(super) fn asks_agent(stroke: &Keystroke) -> bool {
    let mods = stroke.modifiers;
    mods.control && mods.shift && !mods.alt && stroke.key == "a"
}

fn prompt(picker: &Picker, small: bool, large_text: bool) -> Option<&'static str> {
    let ask = picker.is_on(ASK);
    match picker.mode() {
        Mode::Smart if ask => Some("Drag or click to ask"),
        Mode::Region if ask && picker.pixels().is_none() => Some("Drag a region to ask"),
        Mode::Smart if picker.is_on(EDIT) => Some("Drag or click to edit"),
        Mode::Smart if small && large_text => Some("Save + copy"),
        Mode::Smart if small => Some("Drag or click · Save + copy"),
        Mode::Smart => Some("Drag or click to save and copy"),
        _ => None,
    }
}

fn confirm(picker: &Picker) -> Confirm {
    if picker.is_on(ASK) {
        Confirm {
            id: "capture-save",
            name: "Capture",
            label: "Ask Agent",
            description: "Review in Quote",
        }
    } else if picker.is_on(EDIT) {
        Confirm {
            id: "capture-edit",
            name: "Capture",
            label: "Capture to edit",
            description: "Open in the editor",
        }
    } else {
        Confirm {
            id: "capture-save",
            name: "Capture",
            label: "Capture",
            description: "Save and copy",
        }
    }
}

impl Host for Overlay {
    fn model(&self) -> &Entity<Model> {
        &self.model
    }

    fn picker(&mut self) -> Option<&mut Picker> {
        match &mut self.screen {
            Screen::Pick(picker) => Some(picker),
            Screen::Edit(_) => None,
        }
    }

    fn ready(&self) -> bool {
        !self.busy && self.sheet.is_none()
    }

    fn picked(&mut self, event: Event, w: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::Began => self.empty_recall = None,
            Event::Took(selection) => self.capture(selection, w, cx),
            Event::Sampled(color) => {
                if self.active(w, cx) {
                    cx.write_to_clipboard(ClipboardItem::new_string(format!("#{color:06X}")));
                    self.close(w, cx);
                }
            }
            Event::Cancelled => self.close(w, cx),
        }
    }
}

const SHORT_KEYS: &[Shortcut] = &[
    ("Drag", "Select a region"),
    ("Space", "Move controls"),
    ("M", "Capture mode"),
    ("Click", "Window or display"),
    ("Space + drag", "Slide region"),
    ("Alt · Z", "Hold or toggle loupe"),
    ("Wheel", "Loupe 4×–16×"),
    ("Arrows", "Aim by 1 px"),
    ("Shift + arrows", "Aim by 10 px"),
    ("C", "Copy hex color"),
    ("H", "Recent screenshots"),
    ("Shift+Print", "Edit last"),
    ("Super+Shift+E", "Edit last"),
    ("E · A", "Edit first"),
    ("Tab", "Change ratio"),
    ("R", "Recall region"),
    ("W", "Choose window"),
    ("D", "Select display"),
    ("Ctrl+A", "Capture display"),
    ("Enter twice", "Set corners"),
    ("Enter", "Capture selection"),
    ("Ctrl+Shift+A", "Ask Agent"),
    ("Esc", "Cancel"),
];

const KEYS: &[Shortcut] = &[
    ("Drag", "Select a region"),
    ("Space", "Move controls to the other edge"),
    ("M", "Choose a capture mode"),
    ("Click", "Capture window or display"),
    ("Space + drag", "Slide the whole region"),
    ("Hold Alt · Z", "Show or toggle the loupe"),
    ("Wheel", "Zoom 4×–16× or hide below 4×"),
    ("Arrows", "Nudge 1 pixel and show loupe"),
    ("Shift + arrows", "Nudge 10 pixels"),
    ("C", "Copy hex color and close"),
    ("H", "Edit a recent screenshot"),
    ("Shift+Print", "Edit the last screenshot"),
    ("Super+Shift+E", "Edit the last screenshot"),
    ("E · A", "Edit before saving"),
    ("Tab", "Cycle aspect ratio"),
    ("R", "Restore region or draw one"),
    ("W", "Choose window with arrows"),
    ("D", "Select the display"),
    ("Ctrl+A", "Capture the display"),
    ("Enter twice", "Set both corners in Region"),
    ("Enter", "Capture the selection"),
    ("Ctrl+Shift+A", "Ask Agent"),
    ("Esc", "Cancel"),
];
