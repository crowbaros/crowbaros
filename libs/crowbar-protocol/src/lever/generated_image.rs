use serde::{Deserialize, Serialize};

pub const THUMBNAIL_MAX_EDGE: u32 = 240;
pub const MAX_THUMBNAIL_PNG_BYTES: usize = 256 * 1024;
pub const MAX_THUMBNAIL_BASE64_BYTES: usize = MAX_THUMBNAIL_PNG_BYTES.div_ceil(3) * 4;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GeneratedImageSource {
    Provider(String),
    Harness(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeneratedImageWire {
    pub id: String,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub source: GeneratedImageSource,
    pub model: String,
    pub thumbnail_base64: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GeneratedImageTarget {
    Viewer,
    Files,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenGeneratedImage {
    pub thread: String,
    pub id: String,
    pub target: GeneratedImageTarget,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GeneratedImageLaunchStatus {
    Opened,
    Missing,
    Changed,
    Unavailable,
}
