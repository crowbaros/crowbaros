//! `crowbar_agent_ops_v1` clipboard/selection pipe reads and PNG bounding.

use super::{connect_thread_ops, map_wire_send_error};
use crate::fulcrum::{
    CLIPBOARD_TEXT_CAP, ClipboardPayload, ClipboardRead, FulcrumError, SelectionPayload, downscale_rgba_if_needed,
    encode_base64, encode_png_with,
};
use fulcrum_wire::{
    ArgReader, NewId,
    protocol::crowbar_agent_v1::{crowbar_agent_clipboard_read_v1, crowbar_agent_ops_v1},
};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{OFlags, fcntl_getfl, fcntl_setfl},
    io::read,
};
use std::{
    io::Cursor,
    os::fd::OwnedFd,
    path::Path,
    time::{Duration, Instant},
};

/// Maximum raw PNG bytes accepted from a clipboard pipe before decoding and
/// downscaling (16 MiB).
const CLIPBOARD_IMAGE_RAW_CAP: usize = 16 * 1024 * 1024;
/// Maximum encoded PNG bytes returned for a clipboard image read (4 MiB).
const CLIPBOARD_IMAGE_CAP: usize = 4 * 1024 * 1024;
/// Maximum longest-edge dimension (in pixels) for delivered clipboard PNGs.
const MAX_CLIPBOARD_IMAGE_EDGE: u32 = 1920;
/// Defensive upper bounds on decoded PNG dimensions and memory.
const MAX_IMAGE_DECODE_DIM: u32 = 16_384;
const MAX_IMAGE_DECODE_BYTES: usize = 64 * 1024 * 1024;
/// Maximum total time spent draining clipboard/selection pipe descriptors.
const CLIPBOARD_PIPE_TIMEOUT: Duration = Duration::from_secs(2);
pub(super) const PNG_MIME: &str = "image/png";
pub(super) const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

fn map_clipboard_source(source: Option<&str>) -> Result<u32, FulcrumError> {
    match source {
        None | Some("" | "person") => Ok(crowbar_agent_ops_v1::clipboard_source::PERSON),
        Some("agent") => Ok(crowbar_agent_ops_v1::clipboard_source::AGENT),
        Some(other) => Err(FulcrumError::InvalidRequest(format!(
            "Unsupported clipboard source {other:?}; expected person or agent."
        ))),
    }
}

fn map_clipboard_refusal(reason: u32, message: String) -> FulcrumError {
    use crowbar_agent_clipboard_read_v1::reason as r;
    match reason {
        r::LOCKED => FulcrumError::Locked,
        r::NOT_SHARED => FulcrumError::NotShared,
        r::INVALID_REQUEST => FulcrumError::InvalidRequest(message),
        _ => FulcrumError::Unavailable(message),
    }
}

struct ClipboardDescriptors {
    clipboard: Option<(String, OwnedFd)>,
    selection: Option<(String, OwnedFd)>,
}

fn request_clipboard_descriptors(
    socket_path: &Path,
    kind: u32,
    source: u32,
    token: Option<&str>,
    deadline: Instant,
) -> Result<ClipboardDescriptors, FulcrumError> {
    let (mut raw, ops_id) = connect_thread_ops(socket_path, deadline)?;
    let read_id = raw.alloc_id();
    raw.send(
        ops_id,
        crowbar_agent_ops_v1::Request::ReadClipboard {
            id: NewId(read_id),
            kind,
            source,
            token: token.filter(|s| !s.is_empty()).map(str::to_string),
        },
        deadline,
    )
    .map_err(map_wire_send_error)?;

    let mut clipboard = None;
    let mut selection = None;
    loop {
        let Some(msg) = raw
            .next_event(deadline)
            .map_err(|e| FulcrumError::Unavailable(e.to_string()))?
        else {
            let _ = raw.send(
                read_id,
                crowbar_agent_clipboard_read_v1::Request::Destroy,
                Instant::now() + Duration::from_millis(50),
            );
            return Err(FulcrumError::Unavailable(
                "Timed out waiting for Fulcrum clipboard read.".to_string(),
            ));
        };
        if msg.header.object != read_id {
            continue;
        }
        let mut reader = ArgReader::new(&msg.body, raw.fds());
        let event = crowbar_agent_clipboard_read_v1::Event::decode(msg.header.opcode, &mut reader)
            .map_err(|e| FulcrumError::Unavailable(format!("Malformed clipboard reply from Fulcrum: {e}")))?;
        match event {
            crowbar_agent_clipboard_read_v1::Event::Clipboard { mime_type, fd } => {
                clipboard = Some((mime_type, fd));
            }
            crowbar_agent_clipboard_read_v1::Event::ClipboardEmpty => {
                clipboard = None;
            }
            crowbar_agent_clipboard_read_v1::Event::Selection { mime_type, fd } => {
                selection = Some((mime_type, fd));
            }
            crowbar_agent_clipboard_read_v1::Event::SelectionEmpty => {
                selection = None;
            }
            crowbar_agent_clipboard_read_v1::Event::Done => {
                let _ = raw.send(
                    read_id,
                    crowbar_agent_clipboard_read_v1::Request::Destroy,
                    Instant::now() + Duration::from_millis(50),
                );
                return Ok(ClipboardDescriptors { clipboard, selection });
            }
            crowbar_agent_clipboard_read_v1::Event::Refused { reason, message } => {
                let _ = raw.send(
                    read_id,
                    crowbar_agent_clipboard_read_v1::Request::Destroy,
                    Instant::now() + Duration::from_millis(50),
                );
                return Err(map_clipboard_refusal(reason, message));
            }
        }
    }
}

struct PipeSlot {
    fd: Option<OwnedFd>,
    cap: usize,
    bytes: Vec<u8>,
    exceeded: bool,
    failed: Option<String>,
}

impl PipeSlot {
    fn new(fd: OwnedFd, cap: usize) -> Self {
        if let Ok(flags) = fcntl_getfl(&fd) {
            let _ = fcntl_setfl(&fd, flags | OFlags::NONBLOCK);
        }
        Self {
            fd: Some(fd),
            cap,
            bytes: Vec::new(),
            exceeded: false,
            failed: None,
        }
    }

    fn drain_once(&mut self) {
        let Some(fd) = self.fd.as_ref() else {
            return;
        };
        let mut buf = [0u8; 8192];
        loop {
            match read(fd, &mut buf) {
                Ok(0) => {
                    self.fd = None;
                    return;
                }
                Ok(n) => {
                    let remaining = self.cap.saturating_sub(self.bytes.len());
                    if n <= remaining {
                        self.bytes.extend_from_slice(&buf[..n]);
                    } else {
                        self.bytes.extend_from_slice(&buf[..remaining]);
                        self.exceeded = true;
                        self.fd = None;
                        return;
                    }
                }
                Err(rustix::io::Errno::AGAIN | rustix::io::Errno::INTR) => return,
                Err(err) => {
                    self.failed = Some(format!("clipboard read failed: {err}"));
                    self.fd = None;
                    return;
                }
            }
        }
    }
}

/// Drains up to two clipboard/selection pipes concurrently so an app owning
/// both selections cannot deadlock on a full kernel pipe buffer.
fn drain_pipe_slots(slots: &mut [Option<PipeSlot>], deadline: Instant) {
    loop {
        let mut active_indices = Vec::new();
        for (idx, slot) in slots.iter_mut().enumerate() {
            if let Some(s) = slot.as_mut()
                && s.fd.is_some()
            {
                s.drain_once();
                if s.fd.is_some() {
                    active_indices.push(idx);
                }
            }
        }
        if active_indices.is_empty() {
            return;
        }
        let now = Instant::now();
        if now >= deadline {
            for idx in active_indices {
                if let Some(s) = slots[idx].as_mut() {
                    s.fd = None;
                    s.failed = Some("clipboard source did not respond in time".to_string());
                }
            }
            return;
        }
        let wait = (deadline - now).min(Duration::from_millis(50));
        let ts = Timespec {
            tv_sec: wait.as_secs() as i64,
            tv_nsec: i64::from(wait.subsec_nanos()),
        };
        let mut poll_fds: Vec<PollFd<'_>> = active_indices
            .iter()
            .filter_map(|&idx| {
                slots[idx]
                    .as_ref()
                    .and_then(|s| s.fd.as_ref())
                    .map(|fd| PollFd::new(fd, PollFlags::IN))
            })
            .collect();
        let _ = poll(&mut poll_fds, Some(&ts));
    }
}

/// Reads clipboard (and optionally primary selection) over a thread's
/// `crowbar_agent_ops_v1`, draining the raw descriptors and bounding text/PNG
/// payloads inside Lever.
pub(crate) fn read_clipboard_on_socket(
    socket_path: &Path,
    include_selection: bool,
    token: Option<&str>,
    source: Option<&str>,
    timeout: Duration,
) -> Result<ClipboardRead, FulcrumError> {
    let source_enum = map_clipboard_source(source)?;
    let kind = if include_selection {
        crowbar_agent_ops_v1::clipboard_kind::CLIPBOARD_AND_SELECTION
    } else {
        crowbar_agent_ops_v1::clipboard_kind::CLIPBOARD
    };
    let deadline = Instant::now() + timeout;
    let descs = request_clipboard_descriptors(socket_path, kind, source_enum, token, deadline)?;

    let clip_mime = descs.clipboard.as_ref().map(|(m, _)| m.clone());
    let sel_mime = descs.selection.as_ref().map(|(m, _)| m.clone());

    let clip_slot = descs.clipboard.map(|(mime, fd)| {
        let cap = if mime == PNG_MIME {
            CLIPBOARD_IMAGE_RAW_CAP
        } else {
            CLIPBOARD_TEXT_CAP + 4
        };
        PipeSlot::new(fd, cap)
    });
    let sel_slot = descs.selection.map(|(_, fd)| PipeSlot::new(fd, CLIPBOARD_TEXT_CAP + 4));

    let pipe_deadline = deadline.min(Instant::now() + CLIPBOARD_PIPE_TIMEOUT);
    let mut slots = [clip_slot, sel_slot];
    drain_pipe_slots(&mut slots, pipe_deadline);

    let clipboard = match (clip_mime, slots[0].take()) {
        (Some(mime), Some(slot)) => {
            if let Some(err) = slot.failed {
                return Err(FulcrumError::Unavailable(err));
            }
            if mime == PNG_MIME {
                if slot.exceeded {
                    return Err(FulcrumError::Unavailable(
                        "clipboard image exceeds the 16 MiB raw limit".to_string(),
                    ));
                }
                if slot.bytes.is_empty() {
                    ClipboardPayload::Empty
                } else {
                    let bounded = decode_and_bound_png(&slot.bytes).map_err(FulcrumError::Unavailable)?;
                    let bytes = bounded.len();
                    ClipboardPayload::Image {
                        mime,
                        data_base64: encode_base64(&bounded),
                        bytes,
                    }
                }
            } else if slot.bytes.is_empty() {
                ClipboardPayload::Empty
            } else {
                let (text, truncated) = truncate_utf8(slot.bytes, CLIPBOARD_TEXT_CAP, slot.exceeded)
                    .map_err(|e| FulcrumError::Unavailable(e.to_string()))?;
                let bytes = text.len();
                ClipboardPayload::Text {
                    mime,
                    text,
                    bytes,
                    truncated,
                }
            }
        }
        _ => ClipboardPayload::Empty,
    };

    let selection = if include_selection {
        let sel = match (sel_mime, slots[1].take()) {
            (Some(mime), Some(slot)) if slot.failed.is_none() && !slot.bytes.is_empty() => {
                match truncate_utf8(slot.bytes, CLIPBOARD_TEXT_CAP, slot.exceeded) {
                    Ok((text, truncated)) => {
                        let bytes = text.len();
                        SelectionPayload::Text {
                            mime,
                            text,
                            bytes,
                            truncated,
                        }
                    }
                    Err(_) => SelectionPayload::Empty,
                }
            }
            _ => SelectionPayload::Empty,
        };
        Some(sel)
    } else {
        None
    };

    Ok(ClipboardRead { clipboard, selection })
}

/// Reads primary selection over a thread's `crowbar_agent_ops_v1`.
pub(crate) fn read_selection_on_socket(
    socket_path: &Path,
    token: Option<&str>,
    source: Option<&str>,
    timeout: Duration,
) -> Result<SelectionPayload, FulcrumError> {
    let source_enum = map_clipboard_source(source)?;
    let deadline = Instant::now() + timeout;
    let descs = request_clipboard_descriptors(
        socket_path,
        crowbar_agent_ops_v1::clipboard_kind::PRIMARY_SELECTION,
        source_enum,
        token,
        deadline,
    )?;

    let Some((mime, fd)) = descs.selection else {
        return Ok(SelectionPayload::Empty);
    };
    let pipe_deadline = deadline.min(Instant::now() + CLIPBOARD_PIPE_TIMEOUT);
    let mut slots = [Some(PipeSlot::new(fd, CLIPBOARD_TEXT_CAP + 4))];
    drain_pipe_slots(&mut slots, pipe_deadline);
    let slot = slots[0]
        .take()
        .ok_or_else(|| FulcrumError::Unavailable("clipboard read slot missing".to_string()))?;
    if let Some(err) = slot.failed {
        return Err(FulcrumError::Unavailable(err));
    }
    if slot.bytes.is_empty() {
        return Ok(SelectionPayload::Empty);
    }
    let (text, truncated) = truncate_utf8(slot.bytes, CLIPBOARD_TEXT_CAP, slot.exceeded)
        .map_err(|e| FulcrumError::Unavailable(e.to_string()))?;
    let bytes = text.len();
    Ok(SelectionPayload::Text {
        mime,
        text,
        bytes,
        truncated,
    })
}

pub(super) fn truncate_utf8(bytes: Vec<u8>, cap: usize, exceeded: bool) -> Result<(String, bool), &'static str> {
    if !exceeded && bytes.len() <= cap {
        return String::from_utf8(bytes)
            .map(|text| (text, false))
            .map_err(|_| "text is not valid UTF-8");
    }
    let slice = &bytes[..bytes.len().min(cap)];
    match std::str::from_utf8(slice) {
        Ok(text) => Ok((text.to_string(), true)),
        Err(err) if err.error_len().is_none() => {
            let valid = std::str::from_utf8(&slice[..err.valid_up_to()]).map_err(|_| "text is not valid UTF-8")?;
            Ok((valid.to_string(), true))
        }
        Err(_) => Err("text is not valid UTF-8"),
    }
}

/// Decodes and validates PNG clipboard bytes with bounded memory/dimensions,
/// verifies the trailing `IEND` chunk, downscales any image whose longest edge
/// exceeds [`MAX_CLIPBOARD_IMAGE_EDGE`] (1920px), and verifies the final PNG
/// fits within [`CLIPBOARD_IMAGE_CAP`] (4 MiB). Supports RGB/RGBA, indexed
/// palette, and Grayscale/GrayscaleAlpha PNGs.
pub(crate) fn decode_and_bound_png(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if !bytes.starts_with(&PNG_MAGIC) {
        return Err("clipboard image is not valid PNG data".to_string());
    }
    let mut decoder = png::Decoder::new_with_limits(
        Cursor::new(bytes),
        png::Limits {
            bytes: MAX_IMAGE_DECODE_BYTES,
        },
    );
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::STRIP_16 | png::Transformations::ALPHA,
    );
    let mut reader = decoder
        .read_info()
        .map_err(|err| format!("clipboard image is not valid PNG data: {err}"))?;
    let info = reader.info();
    let (width, height) = (info.width, info.height);
    if width == 0 || height == 0 {
        return Err("clipboard PNG has zero dimensions".to_string());
    }
    if width > MAX_IMAGE_DECODE_DIM || height > MAX_IMAGE_DECODE_DIM {
        return Err(format!(
            "clipboard PNG dimensions {width}x{height} exceed decode limits"
        ));
    }
    let rgba_bytes = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "clipboard PNG size overflow".to_string())?;
    if rgba_bytes > MAX_IMAGE_DECODE_BYTES as u64 {
        return Err("clipboard PNG RGBA buffer exceeds limit".to_string());
    }
    let buf_size = reader
        .output_buffer_size()
        .ok_or_else(|| "clipboard PNG buffer size overflow".to_string())?;
    if buf_size > MAX_IMAGE_DECODE_BYTES {
        return Err("clipboard PNG decoded buffer exceeds limit".to_string());
    }
    let mut decoded = vec![0u8; buf_size];
    let frame = reader
        .next_frame(&mut decoded)
        .map_err(|err| format!("clipboard PNG frame decode failed: {err}"))?;
    if frame.width != width || frame.height != height {
        return Err(format!(
            "clipboard PNG frame dimensions {}x{} do not match header {width}x{height}",
            frame.width, frame.height
        ));
    }
    if frame.bit_depth != png::BitDepth::Eight {
        return Err("clipboard PNG could not be normalized to 8-bit channels".to_string());
    }
    reader
        .finish()
        .map_err(|err| format!("clipboard PNG is truncated or malformed: {err}"))?;

    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| "clipboard PNG size overflow".to_string())?;
    let expected = match frame.color_type {
        png::ColorType::Rgba => pixel_count
            .checked_mul(4)
            .ok_or_else(|| "clipboard PNG size overflow".to_string())?,
        png::ColorType::GrayscaleAlpha => pixel_count
            .checked_mul(2)
            .ok_or_else(|| "clipboard PNG size overflow".to_string())?,
        _ => return Err("clipboard PNG could not be normalized to RGBA8".to_string()),
    };
    if frame.buffer_size() < expected {
        return Err("clipboard PNG frame is truncated".to_string());
    }

    let longest = width.max(height);
    if longest <= MAX_CLIPBOARD_IMAGE_EDGE && bytes.len() <= CLIPBOARD_IMAGE_CAP {
        return Ok(bytes.to_vec());
    }

    let rgba = match frame.color_type {
        png::ColorType::Rgba => {
            decoded.truncate(expected);
            decoded
        }
        png::ColorType::GrayscaleAlpha => {
            let mut expanded = Vec::with_capacity(pixel_count * 4);
            for &[g, a] in decoded[..expected].as_chunks::<2>().0 {
                expanded.extend_from_slice(&[g, g, g, a]);
            }
            expanded
        }
        _ => unreachable!(),
    };

    let (dst_w, dst_h, out_rgba) = downscale_rgba_if_needed(width, height, rgba, MAX_CLIPBOARD_IMAGE_EDGE);

    let mut encoded = encode_rgba_png_with(&out_rgba, dst_w, dst_h, png::Compression::Fast)?;
    if encoded.len() > CLIPBOARD_IMAGE_CAP {
        encoded = encode_rgba_png_with(&out_rgba, dst_w, dst_h, png::Compression::High)?;
    }
    if encoded.len() > CLIPBOARD_IMAGE_CAP {
        return Err("clipboard image exceeds the 4 MiB cap after downscaling".to_string());
    }
    Ok(encoded)
}

pub(super) fn encode_rgba_png_with(
    rgba: &[u8],
    width: u32,
    height: u32,
    compression: png::Compression,
) -> Result<Vec<u8>, String> {
    encode_png_with(width, height, rgba, png::ColorType::Rgba, compression, None)
}
