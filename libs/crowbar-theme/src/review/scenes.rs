// SPDX-License-Identifier: MIT
use super::{Status, Syntax};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frame {
    Active,
    Inactive,
    Shell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sample {
    Text(&'static str),
    Muted(&'static str),
    Hover(&'static str),
    Disabled(&'static str),
    Button(&'static str),
    Primary(&'static str),
    Selected(&'static str),
    Focused(&'static str),
    Status(Status, &'static str),
    Code(&'static [(Syntax, &'static str)]),
    ActiveCode(&'static [(Syntax, &'static str)]),
    Terminal(&'static str),
    TerminalSelection(&'static str),
    Ansi,
    LightPage(&'static str),
    DarkPage(&'static str),
    Meter(&'static str, u8),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Scene {
    pub title: &'static str,
    pub frame: Frame,
    pub rows: &'static [Sample],
}

const fn scene(title: &'static str, frame: Frame, rows: &'static [Sample]) -> Scene {
    Scene { title, frame, rows }
}

use Frame::{Active, Inactive, Shell};
use Sample::*;
use Status::{Danger, Success, Warning};
use Syntax::{Comment, Keyword, Literal, Number, Plain, Punctuation};

pub const NOTIFICATION: &str = "Export complete";

/// Fixed content independent of the person's files, clock, windows and threads.
pub const SCENES: &[Scene] = &[
    scene(
        "Files",
        Active,
        &[
            Muted("Documents / Field notes"),
            Hover("Harbor soundings.csv"),
            Selected("North breakwater inspection and maintenance schedule for the next spring tides.pdf"),
            Focused("Tide tables.txt"),
            Disabled("Paste"),
        ],
    ),
    scene(
        "Editor",
        Active,
        &[
            Muted("harbor.rs  ·  Unsaved"),
            Code(&[(Comment, "// First reading after sunrise")]),
            Code(&[
                (Keyword, "let"),
                (Plain, " "),
                (Plain, "station"),
                (Plain, " "),
                (Punctuation, "="),
                (Plain, " "),
                (Literal, "\"North pier\""),
                (Punctuation, ";"),
            ]),
            ActiveCode(&[
                (Keyword, "let"),
                (Plain, " "),
                (Plain, "depth"),
                (Plain, " "),
                (Punctuation, "="),
                (Plain, " "),
                (Number, "12.5"),
                (Punctuation, ";"),
            ]),
            Status(Warning, "Warning · Unused variable"),
        ],
    ),
    scene(
        "Terminal",
        Inactive,
        &[
            Terminal("$ wc -l readings.csv"),
            TerminalSelection("128 readings.csv"),
            Ansi,
        ],
    ),
    scene(
        "Studio Settings",
        Active,
        &[
            Selected("Appearance"),
            Text("Reduced motion preference  ·  On"),
            Muted("Changes will take effect when you save."),
            Button("Undo"),
            Primary("Save changes"),
        ],
    ),
    scene(
        "Notifications",
        Shell,
        &[
            Status(Success, NOTIFICATION),
            Text("Saved 12 maps in the field notes folder for the next harbor inspection."),
            Status(Danger, "Copy failed"),
            Text("Free up space and try again."),
            Button("Dismiss"),
        ],
    ),
    scene(
        "Agent drawer",
        Shell,
        &[
            Muted("You  ·  Check the tide tables for missing days."),
            Text("Agent  ·  I found one gap in the March readings."),
            Terminal("readings.csv  ·  128 rows"),
            Status(Warning, "Needs attention · March 12 is missing"),
            Text("Working · Checking the remaining months"),
            Button("Stop"),
        ],
    ),
    scene(
        "Bar",
        Shell,
        &[
            Text("1     2     3     4          09:41"),
            Selected("2  ·  Field notes"),
            Muted("Agent working"),
        ],
    ),
    scene(
        "Dock",
        Shell,
        &[
            Text("Files     Editor     Terminal"),
            Hover("Viewer  ·  2 windows"),
            Muted("Calculator  ·  Minimized"),
        ],
    ),
    scene(
        "Launcher",
        Shell,
        &[
            Focused("Search  ·  calc"),
            Selected("Calculator"),
            Text("Open a new window"),
        ],
    ),
    scene(
        "Viewer",
        Inactive,
        &[
            Muted("Tide tables.pdf  ·  2 of 8"),
            LightPage("High water\nNorth pier     06:14     3.2 m\nSouth pier     06:42     3.8 m"),
            Text("Zoom  ·  125%"),
        ],
    ),
    scene(
        "Monitor",
        Active,
        &[
            Meter("CPU", 32),
            Meter("Memory", 78),
            Muted("Processes  ·  42 running"),
            Selected("Editor  ·  96 MiB"),
        ],
    ),
    scene(
        "Calculator",
        Inactive,
        &[Muted("Standard"), Terminal("128 ÷ 4"), Text("32"), Button("Clear")],
    ),
    scene(
        "Software",
        Active,
        &[
            Text("Updates  ·  3 available"),
            Meter("Download paused", 64),
            Status(Danger, "Connection lost"),
            Button("Retry the download when the connection returns"),
        ],
    ),
    scene(
        "Theme Studio",
        Active,
        &[
            Text("Create a theme"),
            Selected("Harbor blue"),
            Muted("2 wallpapers"),
            Disabled("Save draft"),
        ],
    ),
    scene(
        "Lever Settings",
        Inactive,
        &[
            Text("Harnesses"),
            Selected("OpenCode  ·  Default"),
            Status(Success, "Ready"),
            Button("Add harness"),
        ],
    ),
    scene(
        "Chromium",
        Active,
        &[
            Focused("example.org/harbor"),
            LightPage("Harbor report\nThe footbridge reopens at low tide."),
            Muted("Page loaded"),
        ],
    ),
    scene(
        "mpv",
        Inactive,
        &[
            Muted("Night crossing.mp4"),
            DarkPage("The last light on the water"),
            Meter("Paused  ·  01:24 / 04:00", 35),
        ],
    ),
];
