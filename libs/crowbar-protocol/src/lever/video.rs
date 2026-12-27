use super::{GeneratedImageLaunchStatus, ViewedImageWire};
use serde::{Deserialize, Serialize};

/// The most embeds Lever keeps a row for in one turn, its subagents' messages
/// included. Any others stay as the reply wrote them.
pub const MAX_TURN_VIDEOS: usize = 8;
/// The longest edge of a kept still.
pub const VIDEO_STILL_MAX_EDGE: u32 = 640;
/// The largest PNG kept as a still.
pub const MAX_VIDEO_STILL_PNG_BYTES: usize = 256 * 1024;

/// A picture from a video, to show in the video's place.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VideoStill {
    pub width: u32,
    pub height: u32,
    /// A PNG within [`VIDEO_STILL_MAX_EDGE`] and [`MAX_VIDEO_STILL_PNG_BYTES`].
    pub png_base64: String,
}

/// A local picture at a reply embed. The larger copy is read by viewed image ID.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum ReplyPicture {
    Pending,
    Unavailable,
    Kept(ViewedImageWire),
}

/// One local video or picture that a reply embeds, on the turn or the subagent message
/// that embeds it. It never carries a path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VideoWire {
    pub id: String,
    /// Where the embed begins, in bytes of the whole text that holds it: the
    /// start of the [`VideoEmbed`](crate::video_embed::VideoEmbed) it stands for.
    pub at: u64,
    /// The file's name without its folder.
    pub name: String,
    /// Absent until the still is made, and for good when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub still: Option<VideoStill>,
    /// Present only for pictures, including those that could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<ReplyPicture>,
}

/// Names one embedded video of a thread. It never carries a path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VideoRequest {
    pub thread: String,
    pub id: String,
}

/// Answers a request to open the video in Viewer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoLaunch {
    pub thread: String,
    pub id: String,
    pub status: GeneratedImageLaunchStatus,
}
