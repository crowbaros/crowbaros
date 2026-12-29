// SPDX-License-Identifier: MIT
//! The shell's quote intake socket: apps, extensions, and `crowbar quote` send
//! rich quotes (text, images, and source metadata) to the shell so it opens the
//! floating Quote popover and enriches active-window coordinates from Fulcrum.
//!
//! Peers run as the person's account and connect to `/run/crowbar-quote/socket`
//! (or the path in [`SOCKET_ENV`]). Each end first states version 1 in a frame
//! of its own ([`crowbar_ipc::frames`]). The peer sends one [`QuoteRequest`]
//! frame and the shell answers with one [`QuoteReply`] frame.
//!
//! An app asks for the Agent's surface itself on the same socket, with an
//! [`agent::AgentRequest`].

pub mod agent;
mod message;

pub use message::{Passage, blockquote, compose_message};

use crowbar_ipc::frames::{FrameError, FramedStream, VERSION_1};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Environment variable naming the shell's quote intake socket.
pub const SOCKET_ENV: &str = "CROWBAR_QUOTE_SOCKET";

/// Default quote intake socket path on Base when [`SOCKET_ENV`] is unset.
pub const DEFAULT_SOCKET_PATH: &str = "/run/crowbar-quote/socket";

/// Maximum UTF-8 text length accepted in a single quote submission (64 KiB).
pub const MAX_TEXT_BYTES: usize = 64 * 1024;

/// Maximum number of images attached to a single quote submission.
pub const MAX_IMAGES: usize = crate::lever::MAX_SEND_IMAGES;

/// Maximum decoded byte size per attached image (2 MiB).
pub const MAX_IMAGE_BYTES: usize = 2 * 1024 * 1024;

/// Maximum encoded base64 length accepted for a single 2 MiB image.
pub const MAX_IMAGE_BASE64_BYTES: usize = MAX_IMAGE_BYTES.div_ceil(3) * 4 + 64;

/// Maximum frame length on the quote intake socket (24 MiB, fitting up to 6
/// base64-encoded 2 MiB images alongside text and metadata).
pub const MAX_FRAME: usize = 24 * 1024 * 1024;

/// Provenance length bound (in characters) applied by the shell to `metadata.app`.
pub const MAX_APP_CHARS: usize = 128;

/// Provenance length bound (in characters) applied by the shell to `metadata.title`.
pub const MAX_TITLE_CHARS: usize = 256;

/// Provenance length bound (in characters) applied by the shell to `metadata.url`.
pub const MAX_URL_CHARS: usize = 2048;

/// Provenance length bound (in characters) applied by the shell to `metadata.file_path`.
pub const MAX_PATH_CHARS: usize = 2048;

/// Provenance length bound (in characters) applied by the shell to `metadata.window_id`.
pub const MAX_WINDOW_ID_CHARS: usize = 64;

/// Provenance length bound (in characters) applied by the shell to an image's `label`.
pub const MAX_LABEL_CHARS: usize = 128;

/// Default end-to-end client timeout for submitting a quote.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(6);

/// Time for the person to accept a visual offer before the sender releases it.
pub const OFFER_TIMEOUT: Duration = Duration::from_secs(120);

/// An image attached to an external quote submission.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuoteImage {
    /// Image MIME type (e.g. `"image/png"`, `"image/jpeg"`, `"image/webp"`).
    pub mime_type: String,
    /// Standard base64-encoded image bytes.
    pub data_base64: String,
    /// Optional short label such as a filename or `<img alt>` text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

const MAX_TIMESTAMP_MS: u64 = (1 << 53) - 1;

/// Source bounds in the displayed orientation, before attachment scaling.
/// PDFs use the rendered page raster. Screenshots use one frozen display.
/// Cuts can remove pixels inside these bounds. Inserted space contributes none.
/// The origin is the upper left, with the right and bottom edges excluded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuoteRegion {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl QuoteRegion {
    fn valid(self) -> bool {
        self.width > 0
            && self.height > 0
            && self.x.checked_add(self.width).is_some()
            && self.y.checked_add(self.height).is_some()
    }
}

fn valid_span(start: Option<u64>, end: Option<u64>) -> bool {
    match (start, end) {
        (None, None) => true,
        (None, Some(_)) => false,
        (Some(start), None) => start <= MAX_TIMESTAMP_MS,
        (Some(start), Some(end)) => start <= end && end <= MAX_TIMESTAMP_MS,
    }
}

/// The sender can provide this one snapshot on the same connection after a click.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuoteOffer {
    VisibleImage,
    Frame,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum ImageChoice {
    Attach,
}

/// Optional provenance metadata accompanying an external quote submission.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuoteMetadata {
    /// Source application ID or name (e.g. `"chromium"`, `"google-chrome"`, `"com.crowbaros.Editor"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// Page, document, or window title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Source URL (for example, a Chromium page URL).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Source file path (for example, from Editor, Viewer, Files, or CLI).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
    /// 1-based start line within `file_path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_start: Option<u32>,
    /// 1-based inclusive end line within `file_path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_end: Option<u32>,
    /// 1-based page number (for example, in a PDF).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    /// Playback position or span start in milliseconds, exactly representable in JSON clients.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp_ms: Option<u64>,
    /// End of a media span, at or after its required start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp_end_ms: Option<u64>,
    /// Selected pixels in the image, PDF page or video frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<QuoteRegion>,
    /// An optional source snapshot available only by explicit request in the popover.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer: Option<QuoteOffer>,
    /// Optional Fulcrum window ID; when absent, the shell enriches from the active window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_id: Option<String>,
    /// Optional Fulcrum workspace number; when absent, the shell enriches from the active window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<u32>,
}

/// An initial choice for the popover, subject to the shell's current destination list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuoteDestination {
    pub thread: String,
}

impl QuoteDestination {
    pub fn validate(&self) -> Result<(), String> {
        if self.thread.is_empty()
            || self.thread.len() > 256
            || self.thread.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Err("Choose a thread ID of up to 256 bytes without spaces or control characters.".into());
        }
        Ok(())
    }
}

/// Request sent by a client to the shell's quote intake socket.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum QuoteRequest {
    /// Submit text and/or images with optional provenance metadata to open the floating Quote popover.
    Submit {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        destination: Option<QuoteDestination>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<QuoteImage>,
        #[serde(default)]
        metadata: QuoteMetadata,
    },
}

/// Reason category for a [`QuoteReply::Error`] refusal from the shell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuoteErrorKind {
    /// The quote request or one of its images was invalid.
    #[default]
    Invalid,
    /// The shell could not accept the quote right now (locked, busy, timed out, or shutting down).
    Unavailable,
}

/// Reply returned by the shell's quote intake socket.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case", deny_unknown_fields)]
pub enum QuoteReply {
    /// The shell accepted the quote and opened the floating Quote popover.
    Ok,
    /// The shell refused the quote with a typed category and human-readable explanation.
    Error {
        #[serde(default)]
        kind: QuoteErrorKind,
        message: String,
    },
}

/// Failure category returned by [`submit_to`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuoteSubmitError {
    /// Request failed client-side protocol validation before connecting.
    Validation(String),
    /// Socket connection, handshake, or frame I/O failed.
    Transport(String),
    /// The shell received the request and explicitly refused it.
    Rejected { kind: QuoteErrorKind, message: String },
}

impl fmt::Display for QuoteSubmitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Validation(msg) | Self::Transport(msg) | Self::Rejected { message: msg, .. } => f.write_str(msg),
        }
    }
}

impl std::error::Error for QuoteSubmitError {}

/// Returns the quote intake socket path from [`SOCKET_ENV`], falling back to
/// [`DEFAULT_SOCKET_PATH`].
pub fn socket_path() -> PathBuf {
    std::env::var_os(SOCKET_ENV)
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from(DEFAULT_SOCKET_PATH), PathBuf::from)
}

/// Returns whether `mime` is one of the image MIME types accepted on the quote
/// intake socket.
pub fn is_supported_image_mime(mime: &str) -> bool {
    matches!(
        mime.trim().to_ascii_lowercase().as_str(),
        "image/png" | "image/jpeg" | "image/webp"
    )
}

fn validate_image(image: &QuoteImage, number: usize) -> Result<(), String> {
    if !is_supported_image_mime(&image.mime_type) {
        return Err(format!(
            "Image {} has unsupported MIME type {:?} (expected image/png, image/jpeg, or image/webp)",
            number, image.mime_type
        ));
    }
    let b64 = image.data_base64.trim();
    if b64.is_empty() {
        return Err(format!("Image {number} has empty data"));
    }
    if b64.len() > MAX_IMAGE_BASE64_BYTES {
        return Err(format!(
            "Image {} exceeds the {} MiB limit",
            number,
            MAX_IMAGE_BYTES / (1024 * 1024)
        ));
    }
    Ok(())
}

/// Validates a [`QuoteRequest`] against protocol bounds before sending or
/// forwarding it into the shell's UI loop.
pub fn validate_request(request: &QuoteRequest) -> Result<(), String> {
    let QuoteRequest::Submit {
        text,
        images,
        metadata,
        destination,
    } = request;
    if let Some(hint) = destination {
        hint.validate()?;
    }
    let has_text = text.as_deref().is_some_and(|t| !t.trim().is_empty());
    if !has_text && images.is_empty() {
        return Err("Quote must include non-empty text or at least one image".to_string());
    }
    if let Some(t) = text
        && t.len() > MAX_TEXT_BYTES
    {
        return Err(format!("Quoted text exceeds the {} KiB limit", MAX_TEXT_BYTES / 1024));
    }
    if metadata.offer.is_some() && !images.is_empty() {
        return Err("A quote with attached images cannot also offer a snapshot.".into());
    }
    if images.len() > MAX_IMAGES {
        return Err(format!("Quote cannot attach more than {MAX_IMAGES} images"));
    }
    for (idx, image) in images.iter().enumerate() {
        validate_image(image, idx + 1)?;
    }
    let has_file = metadata.file_path.as_deref().is_some_and(|p| !p.trim().is_empty());
    if (metadata.line_start.is_some() || metadata.line_end.is_some()) && !has_file {
        return Err("Line range requires a non-empty file_path".to_string());
    }
    if metadata.line_start == Some(0) || metadata.line_end == Some(0) {
        return Err("Line numbers must be 1 or greater".to_string());
    }
    if metadata.line_end.is_some() && metadata.line_start.is_none() {
        return Err("line_end requires line_start".to_string());
    }
    if let (Some(start), Some(end)) = (metadata.line_start, metadata.line_end)
        && end < start
    {
        return Err(format!("Invalid line range {start}-{end}"));
    }
    if !valid_span(metadata.timestamp_ms, metadata.timestamp_end_ms) {
        return Err("Use a valid media position or an ordered span in milliseconds.".into());
    }
    if metadata.region.is_some_and(|region| !region.valid()) {
        return Err("Choose a nonempty region with valid pixel coordinates.".into());
    }
    if metadata.page == Some(0) {
        return Err("Page number must be 1 or greater".to_string());
    }
    if metadata.workspace == Some(0) {
        return Err("Workspace number must be 1 or greater".to_string());
    }
    Ok(())
}

/// Validates and sends a [`QuoteRequest`] to the shell's quote intake socket
/// at `path`, returning `Ok(())` when the shell accepts it.
pub fn submit_to(path: &Path, request: &QuoteRequest, timeout: Duration) -> Result<(), QuoteSubmitError> {
    let QuoteRequest::Submit { metadata, .. } = request;
    if metadata.offer.is_some() {
        return Err(QuoteSubmitError::Validation(
            "An image offer needs a snapshot provider.".into(),
        ));
    }
    submit(path, request, timeout).map(drop)
}

/// Opens a text quote, then waits for the person's choice. Closing the popover or
/// timing out drops the snapshot without encoding or transmitting any pixels.
pub fn offer_to(
    path: &Path,
    mut request: QuoteRequest,
    offer: QuoteOffer,
    snapshot: impl FnOnce() -> Result<QuoteImage, String>,
) -> Result<(), QuoteSubmitError> {
    let QuoteRequest::Submit { metadata, .. } = &mut request;
    metadata.offer = Some(offer);
    let mut stream = submit(path, &request, DEFAULT_TIMEOUT)?;
    let deadline = Instant::now() + OFFER_TIMEOUT;
    match stream.read_frame_before::<ImageChoice>(deadline) {
        Ok(ImageChoice::Attach) => {}
        Err(FrameError::Closed | FrameError::TimedOut) => return Ok(()),
        Err(error) => return Err(QuoteSubmitError::Transport(error.to_string())),
    }
    let image = snapshot().map_err(QuoteSubmitError::Validation)?;
    validate_image(&image, 1).map_err(QuoteSubmitError::Validation)?;
    stream
        .write_frame_before(&image, Instant::now() + DEFAULT_TIMEOUT)
        .map_err(|e| QuoteSubmitError::Transport(e.to_string()))
}

/// Requests the snapshot offered on this connection once, after the person opts in.
pub fn attach(mut stream: FramedStream) -> Result<QuoteImage, FrameError> {
    let deadline = Instant::now() + DEFAULT_TIMEOUT;
    stream.write_frame_before(&ImageChoice::Attach, deadline)?;
    let image: QuoteImage = stream.read_frame_before(deadline)?;
    validate_image(&image, 1)
        .map_err(|msg| FrameError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, msg)))?;
    Ok(image)
}

fn submit(path: &Path, request: &QuoteRequest, timeout: Duration) -> Result<FramedStream, QuoteSubmitError> {
    validate_request(request).map_err(QuoteSubmitError::Validation)?;
    match exchange(path, request, timeout)? {
        (stream, QuoteReply::Ok) => Ok(stream),
        (_, QuoteReply::Error { kind, message }) => Err(QuoteSubmitError::Rejected { kind, message }),
    }
}

fn exchange<T: DeserializeOwned>(
    path: &Path,
    request: &impl Serialize,
    timeout: Duration,
) -> Result<(FramedStream, T), QuoteSubmitError> {
    let deadline = Instant::now() + timeout;
    let mut stream = FramedStream::connect_before(path, MAX_FRAME, deadline).map_err(|e| {
        QuoteSubmitError::Transport(format!(
            "Could not connect to quote intake socket {}: {e}",
            path.display()
        ))
    })?;
    stream
        .handshake_before(VERSION_1, deadline)
        .map_err(|e| QuoteSubmitError::Transport(format!("Quote intake handshake failed: {e}")))?;
    stream
        .write_frame_before(request, deadline)
        .map_err(|e| QuoteSubmitError::Transport(format!("Failed to send quote request: {e}")))?;
    let reply = stream
        .read_frame_before(deadline)
        .map_err(|e| QuoteSubmitError::Transport(format!("Failed to read quote reply: {e}")))?;
    Ok((stream, reply))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_ipc::frames::{read_frame, read_frame_bytes, states_version, version_frame, write_frame};
    use serde_json::json;
    use std::io::Write;
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temp_sock(label: &str) -> PathBuf {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "crowbar-protocol-quote-{}-{label}-{id}.sock",
            std::process::id()
        ))
    }

    #[test]
    fn destination_is_bounded_and_separate_from_provenance() {
        for id in ["", "a b", "a\nb", &"x".repeat(257), "thread-123"] {
            let value = json!({"op":"submit","text":"pick","metadata":{},"destination":{"thread":id}});
            let request: QuoteRequest = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(validate_request(&request).is_ok(), id == "thread-123");
            assert_eq!(serde_json::to_value(&request).unwrap(), value);
        }
    }

    #[test]
    fn visual_provenance_round_trips_without_changing_plain_quotes() {
        let plain = json!({"op":"submit","text":"notes","metadata":{}});
        let mut request = serde_json::from_value::<QuoteRequest>(plain.clone()).unwrap();
        assert_eq!(serde_json::to_value(&request).unwrap(), plain);
        let QuoteRequest::Submit { metadata, .. } = &mut request;
        metadata.timestamp_ms = Some(0);
        metadata.timestamp_end_ms = Some(450);
        metadata.region = Some(QuoteRegion {
            x: u32::MAX - 10_000,
            y: 70_000,
            width: 10_000,
            height: 10_000,
        });
        validate_request(&request).unwrap();
        let mut encoded = serde_json::to_value(&request).unwrap();
        assert_eq!(encoded["metadata"]["region"]["width"], 10_000);
        assert_eq!(
            serde_json::from_value::<QuoteRequest>(encoded.clone()).unwrap(),
            request
        );
        encoded["metadata"]["region"]["other"] = true.into();
        assert!(serde_json::from_value::<QuoteRequest>(encoded).is_err());
    }

    #[test]
    fn invalid_visual_provenance_never_reaches_the_socket() {
        for metadata in [
            json!({"timestamp_end_ms": 0}),
            json!({"timestamp_ms": 20, "timestamp_end_ms": 19}),
            json!({"timestamp_ms": u64::MAX}),
            json!({"timestamp_ms": 0, "timestamp_end_ms": u64::MAX}),
            json!({"region":{"x":0,"y":0,"width":0,"height":8}}),
            json!({"region":{"x":0,"y":0,"width":8,"height":0}}),
            json!({"region":{"x":u32::MAX,"y":0,"width":1,"height":1}}),
            json!({"region":{"x":0,"y":1,"width":1,"height":u32::MAX}}),
        ] {
            let request = serde_json::from_value(json!({"op":"submit","text":"check","metadata":metadata})).unwrap();
            assert!(
                matches!(
                    submit_to(Path::new("unused"), &request, DEFAULT_TIMEOUT),
                    Err(QuoteSubmitError::Validation(_))
                ),
                "{metadata}"
            );
        }
    }

    proptest::proptest! {
        #[test]
        fn regions_round_trip_and_must_have_nonempty_representable_bounds(x: u32, y: u32, width: u32, height: u32) {
            let region = QuoteRegion { x, y, width, height };
            let value = json!({"op":"submit","text":"detail","metadata":{"region": region}});
            let decoded = serde_json::from_value::<QuoteRequest>(value.clone()).unwrap();
            let fits = width != 0 && height != 0 && width <= u32::MAX - x && height <= u32::MAX - y;
            proptest::prop_assert_eq!(validate_request(&decoded).is_ok(), fits);
            proptest::prop_assert_eq!(serde_json::to_value(&decoded).unwrap(), value);
        }
    }

    #[test]
    fn wire_messages_round_trip_and_reject_unknown_fields() {
        let req = QuoteRequest::Submit {
            destination: None,
            text: Some("hello world".into()),
            images: vec![QuoteImage {
                mime_type: "image/png".into(),
                data_base64: "iVBORw0KGgo=".into(),
                label: Some("diagram.png".into()),
            }],
            metadata: QuoteMetadata {
                app: Some("chromium".into()),
                title: Some("Rust Docs".into()),
                url: Some("https://example.org/docs".into()),
                file_path: Some("/tmp/example.rs".into()),
                line_start: Some(10),
                line_end: Some(20),
                page: Some(3),
                window_id: Some("0x1".into()),
                workspace: Some(2),
                ..Default::default()
            },
        };
        let encoded = serde_json::to_value(&req).unwrap();
        assert_eq!(encoded["op"], "submit");
        assert_eq!(serde_json::from_value::<QuoteRequest>(encoded).unwrap(), req);

        assert_eq!(serde_json::to_value(QuoteReply::Ok).unwrap(), json!({"reply": "ok"}));
        assert_eq!(
            serde_json::to_value(QuoteReply::Error {
                kind: QuoteErrorKind::Unavailable,
                message: "Desktop is locked".into()
            })
            .unwrap(),
            json!({"reply": "error", "kind": "unavailable", "message": "Desktop is locked"})
        );
        assert_eq!(
            serde_json::from_value::<QuoteReply>(json!({"reply": "error", "message": "Bad image"})).unwrap(),
            QuoteReply::Error {
                kind: QuoteErrorKind::Invalid,
                message: "Bad image".into(),
            }
        );

        for bad in [
            json!({"op": "submit", "extra": 1}),
            json!({"op": "unknown"}),
            json!({"op": "submit", "metadata": {"bogus": true}}),
            json!({"op": "submit", "images": [{"mime_type": "image/png", "data_base64": "AA==", "extra": 1}]}),
        ] {
            assert!(serde_json::from_value::<QuoteRequest>(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn validation_enforces_content_image_and_range_bounds() {
        assert!(
            validate_request(&QuoteRequest::Submit {
                destination: None,
                text: Some("   ".into()),
                images: vec![],
                metadata: QuoteMetadata::default(),
            })
            .is_err()
        );
        assert!(
            validate_request(&QuoteRequest::Submit {
                destination: None,
                text: Some("x".repeat(MAX_TEXT_BYTES + 1)),
                images: vec![],
                metadata: QuoteMetadata::default(),
            })
            .is_err()
        );
        let one_img = QuoteImage {
            mime_type: "image/png".into(),
            data_base64: "AA==".into(),
            label: None,
        };
        assert!(
            validate_request(&QuoteRequest::Submit {
                destination: None,
                text: None,
                images: vec![one_img.clone(); MAX_IMAGES + 1],
                metadata: QuoteMetadata::default(),
            })
            .is_err()
        );
        assert!(
            validate_request(&QuoteRequest::Submit {
                destination: None,
                text: None,
                images: vec![QuoteImage {
                    mime_type: "image/gif".into(),
                    data_base64: "AA==".into(),
                    label: None,
                }],
                metadata: QuoteMetadata::default(),
            })
            .is_err()
        );
        assert!(
            validate_request(&QuoteRequest::Submit {
                destination: None,
                text: Some("ok".into()),
                images: vec![],
                metadata: QuoteMetadata {
                    file_path: Some("/tmp/a.rs".into()),
                    line_start: Some(20),
                    line_end: Some(10),
                    ..Default::default()
                },
            })
            .is_err()
        );
        assert!(
            validate_request(&QuoteRequest::Submit {
                destination: None,
                text: Some("ok".into()),
                images: vec![],
                metadata: QuoteMetadata {
                    line_start: Some(5),
                    line_end: Some(10),
                    ..Default::default()
                },
            })
            .is_err()
        );
        assert!(
            validate_request(&QuoteRequest::Submit {
                destination: None,
                text: Some("ok".into()),
                images: vec![],
                metadata: QuoteMetadata {
                    page: Some(0),
                    ..Default::default()
                },
            })
            .is_err()
        );
        assert!(
            validate_request(&QuoteRequest::Submit {
                destination: None,
                text: Some("ok".into()),
                images: vec![],
                metadata: QuoteMetadata {
                    workspace: Some(0),
                    ..Default::default()
                },
            })
            .is_err()
        );
        assert!(
            validate_request(&QuoteRequest::Submit {
                destination: None,
                text: None,
                images: vec![one_img],
                metadata: QuoteMetadata {
                    file_path: Some("/tmp/doc.pdf".into()),
                    line_start: Some(5),
                    line_end: Some(8),
                    page: Some(1),
                    workspace: Some(2),
                    ..Default::default()
                },
            })
            .is_ok()
        );
    }

    #[test]
    fn a_snapshot_is_produced_only_after_a_positive_choice_on_the_original_connection() {
        for accept in [false, true] {
            let path = temp_sock("offer");
            let listener = UnixListener::bind(&path).unwrap();
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                assert!(states_version(&read_frame_bytes(&mut stream, 64).unwrap(), VERSION_1));
                stream.write_all(&version_frame(VERSION_1)).unwrap();
                let QuoteRequest::Submit { images, metadata, .. } = read_frame(&mut stream, MAX_FRAME).unwrap();
                assert!(images.is_empty());
                assert_eq!(metadata.offer, Some(QuoteOffer::VisibleImage));
                write_frame(&mut stream, &QuoteReply::Ok).unwrap();
                if accept {
                    let image = attach(FramedStream::from_stream(stream, MAX_FRAME)).unwrap();
                    assert_eq!(image.data_base64, "AQID");
                }
            });
            let mut called = false;
            let request = QuoteRequest::Submit {
                destination: None,
                text: Some("/work/photo.png".into()),
                images: Vec::new(),
                metadata: QuoteMetadata::default(),
            };
            offer_to(&path, request, QuoteOffer::VisibleImage, || {
                called = true;
                Ok(QuoteImage {
                    mime_type: "image/png".into(),
                    data_base64: "AQID".into(),
                    label: None,
                })
            })
            .unwrap();
            server.join().unwrap();
            assert_eq!(called, accept);
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn submit_to_completes_version_handshake_and_reads_reply() {
        let path = temp_sock("roundtrip");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let hello = read_frame_bytes(&mut stream, 64).unwrap();
            assert!(states_version(&hello, VERSION_1));
            stream.write_all(&version_frame(VERSION_1)).unwrap();
            let req: QuoteRequest = read_frame(&mut stream, MAX_FRAME).unwrap();
            write_frame(&mut stream, &QuoteReply::Ok).unwrap();
            req
        });

        let sent = QuoteRequest::Submit {
            destination: None,
            text: Some("quoted line".into()),
            images: vec![],
            metadata: QuoteMetadata {
                app: Some("chromium".into()),
                url: Some("https://example.org".into()),
                ..Default::default()
            },
        };
        submit_to(&path, &sent, Duration::from_secs(2)).unwrap();
        let received = server.join().unwrap();
        assert_eq!(received, sent);
        let _ = std::fs::remove_file(&path);
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;

    /// Contract: A rectangle is valid exactly when each exclusive edge fits in u32 and exceeds its origin.
    /// Domain: Every combination of four u32 values. No assumptions.
    #[kani::proof]
    fn region_bounds() {
        let r = QuoteRegion {
            x: kani::any(),
            y: kani::any(),
            width: kani::any(),
            height: kani::any(),
        };
        let right = u64::from(r.x) + u64::from(r.width);
        let bottom = u64::from(r.y) + u64::from(r.height);
        let limit = u64::from(u32::MAX);
        assert_eq!(
            r.valid(),
            right > u64::from(r.x) && right <= limit && bottom > u64::from(r.y) && bottom <= limit
        );
    }

    /// Contract: An end needs a start, all present times are exact JSON integers and spans never run backwards.
    /// Domain: Every pair of optional u64 timestamps. No assumptions.
    #[kani::proof]
    fn media_span_bounds() {
        let start: Option<u64> = kani::any();
        let end: Option<u64> = kani::any();
        let limit = 9_007_199_254_740_991;
        let expected =
            start.is_none_or(|n| n <= limit) && end.is_none_or(|n| n <= limit && start.is_some_and(|s| s <= n));
        assert_eq!(valid_span(start, end), expected);
    }
}
