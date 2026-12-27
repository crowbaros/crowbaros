use super::GeneratedImageLaunchStatus;
use serde::{Deserialize, Serialize};

/// The largest thumbnail Lever keeps of a picture the Agent looked at. A turn
/// can hold many, so this is well under a generated image's allowance.
pub const MAX_VIEWED_THUMBNAIL_PNG_BYTES: usize = 64 * 1024;
/// The longest edge of the larger copy.
pub const VIEWED_COPY_MAX_EDGE: u32 = 1920;
/// The largest PNG kept as the larger copy, the same limit a sent image has.
pub const MAX_VIEWED_COPY_PNG_BYTES: usize = 2 * 1024 * 1024;

/// One picture the Agent looked at, on the act that looked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewedImageWire {
    /// The same for identical pictures in one thread, and for no others.
    pub id: String,
    /// Identifies the original in this thread even when a tool returned a re-encoded picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_id: Option<String>,
    /// The file's name without its folder. Absent when a tool returned the picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub width: u32,
    pub height: u32,
    /// Empty when the kept thumbnail can no longer be read.
    pub thumbnail_base64: String,
}

/// Names one viewed picture of a thread. It never carries a path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewedImageRequest {
    pub thread: String,
    pub id: String,
}

/// What Lever has of the larger copy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum ViewedImageCopy {
    /// A PNG within [`VIEWED_COPY_MAX_EDGE`] and [`MAX_VIEWED_COPY_PNG_BYTES`].
    Kept {
        width: u32,
        height: u32,
        data_base64: String,
    },
    /// The thumbnail is all that remains.
    Removed,
    /// Lever could not answer for this picture.
    Unavailable,
}

/// Answers [`ViewedImageRequest`] with the larger copy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewedImageReply {
    pub thread: String,
    pub id: String,
    pub copy: ViewedImageCopy,
    /// The original file is still there, unchanged, and can open in Viewer.
    pub original: bool,
}

/// Answers a request to open the original in Viewer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewedImageLaunch {
    pub thread: String,
    pub id: String,
    pub status: GeneratedImageLaunchStatus,
}
