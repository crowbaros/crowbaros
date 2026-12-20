// SPDX-License-Identifier: MIT
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const VIEWER_PROGRAM: &str = "crowbaros-viewer";
pub const HEADLESS: &str = "--headless";
pub const INSPECT: &str = "inspect-in-viewer";
pub const MAX_REPLY: usize = 255 * 1024;
pub const MAX_VARIANTS: usize = 12;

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Read {
    Info(InfoArgs),
    Frame(FrameArgs),
    Page(PageArgs),
    Text(TextArgs),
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
