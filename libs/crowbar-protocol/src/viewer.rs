// SPDX-License-Identifier: MIT
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

pub const VIEWER_PROGRAM: &str = "crowbaros-viewer";
pub const HEADLESS: &str = "--headless";
/// Before one path, opens that video with Trim on.
pub const TRIM: &str = "--trim";
pub const INSPECT: &str = "inspect-in-viewer";
pub const MAX_REPLY: usize = 255 * 1024;
pub const MAX_VARIANTS: usize = 12;
/// The most stills one [`Read::Stills`] gives.
pub const MAX_STILLS: u8 = 4;
/// The longest edge of a still or a preview, in pixels.
pub const MAX_STILL_EDGE: u32 = 1920;
/// How long Viewer takes over [`Read::Stills`] before it answers with what it has.
pub const STILLS_LIMIT: Duration = Duration::from_secs(20);
/// The longest reply to [`Read::Stills`].
pub const MAX_STILLS_REPLY: usize = MAX_STILLS as usize * crate::quote::MAX_IMAGE_BASE64_BYTES + 4096;
/// The longest reply to [`Read::Preview`].
pub const MAX_PREVIEW_REPLY: usize = crate::quote::MAX_IMAGE_BASE64_BYTES + 4096;

const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "f4v", "lrf", "lrv", "mov", "qt", "moov", "qtvr", "mkv", "avi", "divx", "avf", "webm", "m4v", "mpeg", "mpg",
    "mpe", "vob", "vdr", "ogv", "3gp", "3gpp", "mts", "m2ts", "m2t", "ts", "wmv",
];

/// Whether Viewer opens the file as a video, by its name's extension.
pub fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            VIDEO_EXTENSIONS
                .iter()
                .any(|video| video.eq_ignore_ascii_case(extension))
        })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InfoArgs {
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrameArgs {
    pub path: String,
    pub at: String,
    pub output: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageArgs {
    pub path: String,
    pub page: u32,
    pub dpi: Option<u32>,
    pub region: Option<[u32; 4]>,
    pub output: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextArgs {
    pub path: String,
    pub page: Option<u32>,
    pub search: Option<String>,
}

/// Pictures from a video, for a program that shows or hands on the video.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StillsArgs {
    pub path: String,
    /// How many, spread evenly from the first frame to the last.
    pub count: u8,
    /// The most pixels along the longer edge of each.
    pub edge: u32,
}

/// A picture made smaller, for a program that shows it beside other things.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewArgs {
    pub path: String,
    /// The most pixels along the longer edge.
    pub edge: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Read {
    Info(InfoArgs),
    Frame(FrameArgs),
    Page(PageArgs),
    Text(TextArgs),
    Stills(StillsArgs),
    Preview(PreviewArgs),
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Report {
    Image {
        width: u32,
        height: u32,
        metadata: BTreeMap<String, String>,
        animated: bool,
    },
    Pdf {
        pages: usize,
        metadata: BTreeMap<String, String>,
        outline: Vec<Bookmark>,
    },
    Media {
        duration_ms: Option<u64>,
        streams: Vec<Stream>,
        chapters: Vec<Chapter>,
        resume_ms: Option<u64>,
    },
    Png {
        output: String,
        width: u32,
        height: u32,
    },
    Text {
        pages: Vec<PageText>,
    },
    Search {
        matches: Vec<Hit>,
    },
    Stills(Stills),
    Preview(Preview),
}

/// What [`Read::Stills`] found. A still that could not be made in time is
/// left out, so there can be none.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stills {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    pub stills: Vec<Still>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Still {
    pub at_ms: u64,
    pub png_base64: String,
}

/// What [`Read::Preview`] found: a picture turned the way Viewer shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preview {
    /// The size of the picture in the file, turned the same way.
    pub width: u32,
    pub height: u32,
    pub png_base64: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Bookmark {
    pub title: String,
    pub page: Option<usize>,
    pub depth: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Stream {
    pub index: u32,
    pub codec_type: String,
    pub codec_name: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Chapter {
    pub start_ms: u64,
    pub end_ms: u64,
    pub title: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PageText {
    pub page: usize,
    pub text: String,
    pub words: Vec<Word>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Word {
    pub text: String,
    pub bounds: [f32; 4],
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Hit {
    pub page: usize,
    pub text: String,
    pub bounds: Vec<[f32; 4]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Target {
    Agent,
    Person,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    #[default]
    SideBySide,
    Swipe,
    Onion,
    Grid,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::SideBySide => "side-by-side",
            Self::Swipe => "swipe",
            Self::Onion => "onion",
            Self::Grid => "grid",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenArgs {
    pub paths: Vec<String>,
    pub page: Option<u32>,
    pub at: Option<String>,
    #[serde(rename = "for", skip_serializing_if = "Option::is_none")]
    pub target: Option<Target>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompareArgs {
    pub paths: Vec<String>,
    #[serde(default)]
    pub mode: Mode,
    pub thread: Option<String>,
    #[serde(rename = "for", skip_serializing_if = "Option::is_none")]
    pub target: Option<Target>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JumpArgs {
    pub window: String,
    pub page: Option<u32>,
    pub at: Option<String>,
    pub highlight: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoundJump {
    pub citation: JumpArgs,
    pub instance: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Presentation {
    Open(OpenArgs),
    Compare(CompareArgs),
    Jump(BoundJump),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Presented {
    Started { target: Target },
    Jumped { window: String },
    Offered { inspect: Presentation },
}
