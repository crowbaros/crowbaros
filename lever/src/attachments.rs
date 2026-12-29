//! Persisted image and document attachments sent by the person with a message or quote.

pub(crate) mod previews;

use crate::fulcrum::{decode_base64, downscale_rgba_bilinear, encode_base64, encode_png_with};
use crate::harness::{PromptDocument, PromptImage};
use crate::sys;
use crowbar_protocol::lever::{
    DocumentAttachmentWire, GeneratedImageResult, GeneratedImageSource, ImageAttachmentWire, MAX_ATTACHMENT_PNG_BYTES,
    MAX_DOCUMENT_BYTES, MAX_SEND_DOCUMENTS, MAX_SEND_IMAGES, MAX_THUMBNAIL_PNG_BYTES, MAX_VIDEO_STILL_PNG_BYTES,
    MAX_VIEWED_COPY_PNG_BYTES, MAX_VIEWED_THUMBNAIL_PNG_BYTES, SendDocument, SendImage, THUMBNAIL_MAX_EDGE,
    VIDEO_STILL_MAX_EDGE, VIEWED_COPY_MAX_EDGE,
};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Cursor, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

const MIME_SNIFF_BYTES: usize = 8192;
const STREAM_COPY_BUF_BYTES: usize = 8192;

pub(crate) const MAX_ATTACHMENT_EDGE: u32 = 1920;
const MAX_DECODED_PIXELS: usize = 16 * 1024 * 1024;
const MAX_LABEL_CHARS: usize = 128;

#[derive(Clone, Debug)]
pub(crate) struct PreparedImage {
    pub(crate) id: String,
    pub(crate) mime_type: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) label: Option<String>,
    pub(crate) png_bytes: Vec<u8>,
    pub(crate) data_base64: String,
    pub(crate) thumbnail_base64: String,
}

impl PreparedImage {
    pub(crate) fn to_wire(&self) -> ImageAttachmentWire {
        ImageAttachmentWire {
            id: self.id.clone(),
            mime_type: self.mime_type.clone(),
            width: self.width,
            height: self.height,
            label: self.label.clone(),
            thumbnail_base64: Some(self.thumbnail_base64.clone()),
        }
    }

    pub(crate) fn to_prompt_image(&self) -> PromptImage {
        PromptImage {
            mime_type: self.mime_type.clone(),
            data_base64: self.data_base64.clone(),
        }
    }
}

pub(crate) fn is_plain_thread_id(thread: &str) -> bool {
    !thread.is_empty()
        && thread.len() <= 128
        && !thread.starts_with('.')
        && thread
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub(crate) fn is_plain_attachment_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn fit_edge(width: u32, height: u32, max_edge: u32) -> (u32, u32) {
    let longest = width.max(height);
    if longest <= max_edge || longest == 0 {
        return (width, height);
    }
    let scale = f64::from(max_edge) / f64::from(longest);
    let new_w = ((f64::from(width) * scale).round() as u32).max(1);
    let new_h = ((f64::from(height) * scale).round() as u32).max(1);
    (new_w, new_h)
}

pub(crate) fn generated_thumbnail_png(
    image: image::DynamicImage,
    orientation: image::metadata::Orientation,
) -> Result<Vec<u8>, String> {
    let (width, height) = (image.width(), image.height());
    if orientation == image::metadata::Orientation::NoTransforms
        && let Some(rgba) = image.as_rgba8()
    {
        return thumbnail_png(width, height, rgba);
    }
    let (thumb_w, thumb_h) = fit_edge(width, height, THUMBNAIL_MAX_EDGE);
    let mut small = if (thumb_w, thumb_h) == (width, height) {
        image
    } else {
        image.thumbnail_exact(thumb_w, thumb_h)
    };
    small.apply_orientation(orientation);
    encode_thumbnail_png(small.width(), small.height(), &small.into_rgba8())
}

fn thumbnail_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let (thumb_w, thumb_h) = fit_edge(width, height, THUMBNAIL_MAX_EDGE);
    let scaled;
    let pixels = if (thumb_w, thumb_h) == (width, height) {
        rgba
    } else {
        scaled = downscale_rgba_bilinear(rgba, width, height, thumb_w, thumb_h);
        &scaled
    };
    encode_thumbnail_png(thumb_w, thumb_h, pixels)
}

fn encode_thumbnail_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let png = encode_png_with(width, height, rgba, png::ColorType::Rgba, png::Compression::Fast, None)?;
    if png.len() > MAX_THUMBNAIL_PNG_BYTES {
        return Err("The image preview is too large.".into());
    }
    Ok(png)
}

pub(crate) struct GeneratedImage {
    pub(crate) metadata: GeneratedImageResult,
    pub(crate) source: GeneratedImageSource,
    pub(crate) thumbnail: Vec<u8>,
}

/// A picture's file as Lever last read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PictureFile {
    pub(crate) path: String,
    pub(crate) sha256: String,
    pub(crate) bytes: u64,
}

/// A video's file as Lever found it, by what tells it from one that takes its
/// place. A video is never read to tell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VideoFile {
    pub(crate) path: String,
    pub(crate) identity: String,
}

impl VideoFile {
    /// What stays the same for as long as a file is neither replaced nor
    /// written to. The number of its device is left out: on Btrfs it can change
    /// each time the volume is mounted.
    pub(crate) fn identity_of(stat: &fs::Metadata) -> String {
        format!(
            "{}:{}:{}.{:09}",
            stat.ino(),
            stat.len(),
            stat.mtime(),
            stat.mtime_nsec()
        )
    }
}

/// A picture from a video, as Lever keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StillPicture {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) png: Vec<u8>,
}

/// The still Lever keeps of a picture from a video.
pub(crate) fn still_picture(image: &image::DynamicImage) -> Result<StillPicture, String> {
    let png = png_within(image, VIDEO_STILL_MAX_EDGE, MAX_VIDEO_STILL_PNG_BYTES)?;
    let reader = png::Decoder::new(Cursor::new(&png))
        .read_info()
        .map_err(|e| e.to_string())?;
    let (width, height) = (reader.info().width, reader.info().height);
    Ok(StillPicture { width, height, png })
}

/// A picture the Agent looked at, as Lever keeps it.
#[derive(Clone)]
pub(crate) struct ViewedPicture {
    pub(crate) sha256: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) thumbnail: Vec<u8>,
    pub(crate) copy: Vec<u8>,
    pub(crate) name: Option<String>,
    pub(crate) original: Option<PictureFile>,
}

/// The thumbnail and the larger copy Lever keeps of a picture, upright.
pub(crate) fn viewed_pngs(
    image: image::DynamicImage,
    orientation: image::metadata::Orientation,
) -> Result<(Vec<u8>, Vec<u8>), String> {
    let (width, height) = fit_edge(image.width(), image.height(), VIEWED_COPY_MAX_EDGE);
    let mut upright = if (width, height) == (image.width(), image.height()) {
        image
    } else {
        image.thumbnail_exact(width, height)
    };
    upright.apply_orientation(orientation);
    Ok((
        png_within(&upright, THUMBNAIL_MAX_EDGE, MAX_VIEWED_THUMBNAIL_PNG_BYTES)?,
        png_within(&upright, VIEWED_COPY_MAX_EDGE, MAX_VIEWED_COPY_PNG_BYTES)?,
    ))
}

fn png_within(image: &image::DynamicImage, max_edge: u32, max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut edge = max_edge.min(image.width().max(image.height()));
    loop {
        let (width, height) = fit_edge(image.width(), image.height(), edge);
        let scaled;
        let picture = if (width, height) == (image.width(), image.height()) {
            image
        } else {
            scaled = image.thumbnail_exact(width, height);
            &scaled
        };
        let rgba = picture.to_rgba8();
        let (color, pixels) = if rgba.pixels().all(|pixel| pixel.0[3] == u8::MAX) {
            (png::ColorType::Rgb, picture.to_rgb8().into_raw())
        } else {
            (png::ColorType::Rgba, rgba.into_raw())
        };
        let mut smallest = usize::MAX;
        for compression in [png::Compression::Fast, png::Compression::High] {
            let png = encode_png_with(width, height, &pixels, color, compression, None)?;
            if png.len() <= max_bytes {
                return Ok(png);
            }
            smallest = smallest.min(png.len());
        }
        if edge <= 1 {
            return Err("The picture does not fit its size limit.".into());
        }
        let share = (max_bytes as f64 / smallest as f64).sqrt() * 0.95;
        edge = ((f64::from(edge) * share) as u32).clamp(1, edge - 1);
    }
}

pub(crate) fn sanitize_label(label: Option<&str>) -> Option<String> {
    let raw = label?.trim();
    if raw.is_empty() {
        return None;
    }
    let cleaned: String = raw.chars().filter(|c| !c.is_control()).take(MAX_LABEL_CHARS).collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn decode_png_rgba(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::STRIP_16 | png::Transformations::ALPHA,
    );
    let mut reader = decoder
        .read_info()
        .map_err(|e| format!("Attached image is not a valid PNG: {e}"))?;
    let info = reader.info();
    let width = info.width;
    let height = info.height;
    if width == 0 || height == 0 {
        return Err("Attached image has zero dimensions.".into());
    }
    let pixels = (width as usize).saturating_mul(height as usize);
    if pixels > MAX_DECODED_PIXELS {
        return Err("Attached image dimensions are too large.".into());
    }
    let buf_size = reader
        .output_buffer_size()
        .ok_or_else(|| "Attached image dimensions overflowed.".to_string())?;
    let mut buf = vec![0u8; buf_size];
    let frame = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("Could not decode attached PNG image: {e}"))?;
    let raw = &buf[..frame.buffer_size()];
    let rgba = match frame.color_type {
        png::ColorType::Rgba => raw.to_vec(),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity(pixels * 4);
            for chunk in raw.as_chunks::<3>().0 {
                out.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity(pixels * 4);
            for chunk in raw.as_chunks::<2>().0 {
                out.extend_from_slice(&[chunk[0], chunk[0], chunk[0], chunk[1]]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity(pixels * 4);
            for &g in raw {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        png::ColorType::Indexed => return Err("Unsupported indexed PNG color type.".into()),
    };
    if rgba.len() != pixels * 4 {
        return Err("Decoded PNG buffer size did not match image dimensions.".into());
    }
    Ok((width, height, rgba))
}

pub(crate) fn prepare_send_images(images: &[SendImage]) -> Result<Vec<PreparedImage>, String> {
    if images.len() > MAX_SEND_IMAGES {
        return Err(format!(
            "At most {MAX_SEND_IMAGES} images may be attached to one message."
        ));
    }
    let mut out = Vec::with_capacity(images.len());
    for image in images {
        if image.mime_type != "image/png" {
            return Err(format!(
                "Unsupported attached image type '{}': expected image/png.",
                image.mime_type
            ));
        }
        let raw_bytes =
            decode_base64(&image.data_base64).ok_or_else(|| "Attached image data is not valid base64.".to_string())?;
        if raw_bytes.is_empty() {
            return Err("Attached image is empty.".into());
        }
        if raw_bytes.len() > MAX_ATTACHMENT_PNG_BYTES {
            return Err("Attached image exceeds the 2 MiB size limit.".into());
        }
        let (src_w, src_h, src_rgba) = decode_png_rgba(&raw_bytes)?;
        let (width, height, rgba, png_bytes) = if src_w > MAX_ATTACHMENT_EDGE || src_h > MAX_ATTACHMENT_EDGE {
            let (dst_w, dst_h) = fit_edge(src_w, src_h, MAX_ATTACHMENT_EDGE);
            let scaled = downscale_rgba_bilinear(&src_rgba, src_w, src_h, dst_w, dst_h);
            let mut encoded = encode_png_with(
                dst_w,
                dst_h,
                &scaled,
                png::ColorType::Rgba,
                png::Compression::Fast,
                None,
            )?;
            if encoded.len() > MAX_ATTACHMENT_PNG_BYTES {
                encoded = encode_png_with(
                    dst_w,
                    dst_h,
                    &scaled,
                    png::ColorType::Rgba,
                    png::Compression::High,
                    None,
                )?;
            }
            if encoded.len() > MAX_ATTACHMENT_PNG_BYTES {
                return Err("Attached image exceeds the 2 MiB size limit after downscaling.".into());
            }
            (dst_w, dst_h, scaled, encoded)
        } else {
            (src_w, src_h, src_rgba, raw_bytes)
        };
        let thumb_png = thumbnail_png(width, height, &rgba)?;
        let data_base64 = encode_base64(&png_bytes);
        let thumbnail_base64 = encode_base64(&thumb_png);
        out.push(PreparedImage {
            id: format!("img-{}", sys::random_hex(6)),
            mime_type: "image/png".to_string(),
            width,
            height,
            label: sanitize_label(image.label.as_deref()),
            png_bytes,
            data_base64,
            thumbnail_base64,
        });
    }
    Ok(out)
}

pub(crate) fn save_attachments(dir: &Path, images: &[PreparedImage]) -> Result<Vec<PathBuf>, String> {
    if images.is_empty() {
        return Ok(Vec::new());
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| format!("could not create attachments directory {}: {e}", dir.display()))?;
    let mut paths = Vec::with_capacity(images.len());
    for image in images {
        if !is_plain_attachment_id(&image.id) {
            for written in &paths {
                let _ = fs::remove_file(written);
            }
            return Err("Invalid attachment id.".into());
        }
        let path = dir.join(format!("{}.png", image.id));
        let tmp = dir.join(format!(".{}.png.tmp", image.id));
        let write_result = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .and_then(|mut file| {
                file.write_all(&image.png_bytes)?;
                file.flush()
            })
            .and_then(|()| fs::rename(&tmp, &path));
        if let Err(e) = write_result {
            let _ = fs::remove_file(&tmp);
            for written in &paths {
                let _ = fs::remove_file(written);
            }
            return Err(format!("could not write attachment {}: {e}", path.display()));
        }
        paths.push(path);
    }
    Ok(paths)
}

pub(crate) fn remove_attachments(dir: &Path, images: &[ImageAttachmentWire]) {
    for image in images {
        if is_plain_attachment_id(&image.id) {
            let _ = fs::remove_file(dir.join(format!("{}.png", image.id)));
        }
    }
}

pub(crate) fn read_attachment(dir: &Path, id: &str) -> Result<(String, u32, u32, String), String> {
    if !is_plain_attachment_id(id) {
        return Err("Invalid attachment id.".into());
    }
    let path = std::path::absolute(dir.join(format!("{id}.png"))).map_err(|e| e.to_string())?;
    let relative = path.strip_prefix("/").map_err(|e| e.to_string())?;
    let limit = MAX_ATTACHMENT_PNG_BYTES as u64;
    let (file, _) = crowbar_fs::open_regular_beneath_nofollow(Path::new("/"), relative, Some(limit))
        .map_err(|e| format!("Attachment not found: {e}"))?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_ATTACHMENT_PNG_BYTES {
        return Err("The attachment exceeds the 2 MiB size limit.".into());
    }
    let decoder = png::Decoder::new(Cursor::new(&bytes));
    let reader = decoder
        .read_info()
        .map_err(|e| format!("Stored attachment is unreadable: {e}"))?;
    let info = reader.info();
    Ok(("image/png".to_string(), info.width, info.height, encode_base64(&bytes)))
}

pub(crate) fn load_prompt_image(dir: &Path, id: &str) -> Option<(PromptImage, PathBuf)> {
    if !is_plain_attachment_id(id) {
        return None;
    }
    let path = dir.join(format!("{id}.png"));
    let bytes = fs::read(&path).ok()?;
    Some((
        PromptImage {
            mime_type: "image/png".to_string(),
            data_base64: encode_base64(&bytes),
        },
        path,
    ))
}

pub(crate) fn format_attached_image_path(label: Option<&str>, mime_type: &str, path: &Path) -> String {
    let desc = match label {
        Some(l) if !l.is_empty() => format!("Attached image ({l}, {mime_type})"),
        _ => format!("Attached image ({mime_type})"),
    };
    format!("[{desc} saved at {}]", path.display())
}

#[derive(Clone, Debug)]
pub(crate) struct PreparedDocument {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) source_path: PathBuf,
    pub(crate) mime_type: String,
    pub(crate) size: u64,
}

impl PreparedDocument {
    pub(crate) fn to_wire(&self, snapshot_path: Option<&Path>) -> DocumentAttachmentWire {
        DocumentAttachmentWire {
            id: self.id.clone(),
            name: self.name.clone(),
            mime_type: self.mime_type.clone(),
            size: self.size,
            path: snapshot_path.map(|p| p.to_string_lossy().into_owned()),
        }
    }
}

fn open_regular_source(path: &Path) -> Result<(File, u64), String> {
    let pre = fs::metadata(path).map_err(|err| match err.kind() {
        io::ErrorKind::NotFound => format!("Attached document '{}' was not found.", path.display()),
        io::ErrorKind::PermissionDenied => format!("Permission denied reading '{}'.", path.display()),
        _ => format!("Could not read attached document '{}': {err}", path.display()),
    })?;
    if !pre.is_file() {
        return Err(format!("Attached path '{}' is not a regular file.", path.display()));
    }
    if pre.len() > MAX_DOCUMENT_BYTES {
        return Err("Attached document exceeds the 25 MiB size limit.".to_string());
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
        .map_err(|err| match err.kind() {
            io::ErrorKind::NotFound => format!("Attached document '{}' was not found.", path.display()),
            io::ErrorKind::PermissionDenied => format!("Permission denied reading '{}'.", path.display()),
            _ => format!("Could not read attached document '{}': {err}", path.display()),
        })?;
    let meta = file
        .metadata()
        .map_err(|err| format!("Could not inspect attached document '{}': {err}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("Attached path '{}' is not a regular file.", path.display()));
    }
    if meta.len() > MAX_DOCUMENT_BYTES {
        return Err("Attached document exceeds the 25 MiB size limit.".to_string());
    }
    Ok((file, meta.len()))
}

pub(crate) fn sanitize_document_name(name: Option<&str>, path: &Path) -> String {
    let raw = name
        .and_then(|n| {
            let trimmed = n.trim();
            (!trimmed.is_empty()).then_some(trimmed)
        })
        .or_else(|| path.file_name().and_then(|n| n.to_str()))
        .unwrap_or("document");
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && *c != '/' && *c != '\\')
        .take(MAX_LABEL_CHARS)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        "document".to_string()
    } else {
        trimmed.to_string()
    }
}

fn safe_document_extension(name: &str) -> Option<String> {
    let ext = Path::new(name).extension()?.to_str()?;
    if (1..=16).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
        Some(ext.to_ascii_lowercase())
    } else {
        None
    }
}

pub(crate) fn document_snapshot_path(dir: &Path, id: &str, name: &str) -> Option<PathBuf> {
    if !is_plain_attachment_id(id) {
        return None;
    }
    let filename = match safe_document_extension(name) {
        Some(ext) => format!("{id}.{ext}"),
        None => id.to_string(),
    };
    Some(dir.join(filename))
}

fn detect_document_mime(name: &str, bytes: &[u8]) -> String {
    let ext = safe_document_extension(name);
    if bytes.starts_with(b"%PDF-") {
        return "application/pdf".to_string();
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return "image/png".to_string();
    }
    if bytes.starts_with(b"\xFF\xD8\xFF") {
        return "image/jpeg".to_string();
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return "image/webp".to_string();
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return "image/gif".to_string();
    }
    if bytes.starts_with(b"PK\x03\x04") {
        return match ext.as_deref() {
            Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            Some("pptx") => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            Some("odt") => "application/vnd.oasis.opendocument.text",
            Some("ods") => "application/vnd.oasis.opendocument.spreadsheet",
            Some("odp") => "application/vnd.oasis.opendocument.presentation",
            Some("epub") => "application/epub+zip",
            _ => "application/zip",
        }
        .to_string();
    }
    if bytes.starts_with(b"\x1F\x8B") {
        return "application/gzip".to_string();
    }
    if let Some(ext) = ext.as_deref() {
        let mapped = match ext {
            "pdf" => Some("application/pdf"),
            "md" | "markdown" => Some("text/markdown"),
            "txt" | "log" | "env" | "cfg" | "conf" | "ini" => Some("text/plain"),
            "json" | "jsonl" => Some("application/json"),
            "csv" => Some("text/csv"),
            "tsv" => Some("text/tab-separated-values"),
            "html" | "htm" => Some("text/html"),
            "xml" => Some("application/xml"),
            "svg" => Some("image/svg+xml"),
            "yaml" | "yml" => Some("application/yaml"),
            "toml" => Some("application/toml"),
            "rs" => Some("text/x-rust"),
            "py" => Some("text/x-python"),
            "js" | "mjs" | "cjs" => Some("text/javascript"),
            "ts" | "tsx" => Some("text/typescript"),
            "c" | "h" => Some("text/x-c"),
            "cc" | "cpp" | "cxx" | "hpp" => Some("text/x-c++"),
            "go" => Some("text/x-go"),
            "java" => Some("text/x-java"),
            "sh" | "bash" | "zsh" => Some("text/x-shellscript"),
            "css" => Some("text/css"),
            "sql" => Some("application/sql"),
            "rtf" => Some("application/rtf"),
            "doc" => Some("application/msword"),
            "xls" => Some("application/vnd.ms-excel"),
            "ppt" => Some("application/vnd.ms-powerpoint"),
            "docx" => Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
            "xlsx" => Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
            "pptx" => Some("application/vnd.openxmlformats-officedocument.presentationml.presentation"),
            "zip" => Some("application/zip"),
            "tar" => Some("application/x-tar"),
            "gz" => Some("application/gzip"),
            "xz" => Some("application/x-xz"),
            "zst" => Some("application/zstd"),
            "7z" => Some("application/x-7z-compressed"),
            "wasm" => Some("application/wasm"),
            _ => None,
        };
        if let Some(mime) = mapped {
            return mime.to_string();
        }
    }
    if !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok() {
        "text/plain".to_string()
    } else {
        "application/octet-stream".to_string()
    }
}

pub(crate) fn prepare_send_documents(documents: &[SendDocument]) -> Result<Vec<PreparedDocument>, String> {
    if documents.len() > MAX_SEND_DOCUMENTS {
        return Err(format!(
            "At most {MAX_SEND_DOCUMENTS} documents may be attached to one message."
        ));
    }
    let mut out = Vec::with_capacity(documents.len());
    for doc in documents {
        if doc.path.is_empty() || doc.path.contains('\0') {
            return Err("Attached document path is invalid.".into());
        }
        let path = Path::new(&doc.path);
        if !path.is_absolute() {
            return Err("Attached document path must be absolute.".into());
        }
        let (mut file, size) = open_regular_source(path)?;
        let mut sample = Vec::with_capacity(MIME_SNIFF_BYTES.min(size as usize));
        Read::take(&mut file, MIME_SNIFF_BYTES as u64)
            .read_to_end(&mut sample)
            .map_err(|err| format!("Could not read attached document '{}': {err}", path.display()))?;
        let name = sanitize_document_name(doc.name.as_deref(), path);
        let mime_type = detect_document_mime(&name, &sample);
        out.push(PreparedDocument {
            id: format!("doc-{}", sys::random_hex(6)),
            name,
            source_path: path.to_path_buf(),
            mime_type,
            size,
        });
    }
    Ok(out)
}

fn stream_copy_bounded(src: &mut File, dst: &mut File, limit: u64) -> Result<(u64, Vec<u8>), String> {
    let mut buf = [0u8; STREAM_COPY_BUF_BYTES];
    let mut sniff = Vec::new();
    let mut total: u64 = 0;
    loop {
        let n = src
            .read(&mut buf)
            .map_err(|e| format!("could not read attached document: {e}"))?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > limit {
            return Err("Attached document exceeds the 25 MiB size limit.".to_string());
        }
        if sniff.len() < MIME_SNIFF_BYTES {
            let take = (MIME_SNIFF_BYTES - sniff.len()).min(n);
            sniff.extend_from_slice(&buf[..take]);
        }
        dst.write_all(&buf[..n])
            .map_err(|e| format!("could not write document attachment: {e}"))?;
    }
    dst.flush()
        .map_err(|e| format!("could not flush document attachment: {e}"))?;
    Ok((total, sniff))
}

pub(crate) fn save_document_attachments(
    dir: &Path,
    documents: &[PreparedDocument],
) -> Result<Vec<DocumentAttachmentWire>, String> {
    if documents.is_empty() {
        return Ok(Vec::new());
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| format!("could not create attachments directory {}: {e}", dir.display()))?;
    let mut written_paths = Vec::with_capacity(documents.len());
    let mut wires = Vec::with_capacity(documents.len());
    for doc in documents {
        let Some(path) = document_snapshot_path(dir, &doc.id, &doc.name) else {
            for written in &written_paths {
                let _ = fs::remove_file(written);
            }
            return Err("Invalid attachment id.".into());
        };
        let tmp = dir.join(format!(".{}.tmp", doc.id));
        let copy_result = (|| -> Result<(u64, Vec<u8>), String> {
            let (mut src, _) = open_regular_source(&doc.source_path)?;
            let mut dst = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)
                .map_err(|e| format!("could not write document attachment {}: {e}", path.display()))?;
            let (written, sniff) = stream_copy_bounded(&mut src, &mut dst, MAX_DOCUMENT_BYTES)?;
            drop(dst);
            fs::rename(&tmp, &path)
                .map_err(|e| format!("could not write document attachment {}: {e}", path.display()))?;
            Ok((written, sniff))
        })();
        match copy_result {
            Ok((written, sniff)) => {
                let mut wire = doc.to_wire(Some(&path));
                wire.size = written;
                wire.mime_type = detect_document_mime(&doc.name, &sniff);
                wires.push(wire);
                written_paths.push(path);
            }
            Err(err) => {
                let _ = fs::remove_file(&tmp);
                for written in &written_paths {
                    let _ = fs::remove_file(written);
                }
                return Err(err);
            }
        }
    }
    Ok(wires)
}

pub(crate) fn remove_document_attachments(dir: &Path, documents: &[DocumentAttachmentWire]) {
    for doc in documents {
        if let Some(path) = document_snapshot_path(dir, &doc.id, &doc.name) {
            let _ = fs::remove_file(path);
        }
    }
}

pub(crate) fn load_prompt_document(dir: &Path, doc: &DocumentAttachmentWire) -> Option<PromptDocument> {
    let path = document_snapshot_path(dir, &doc.id, &doc.name)?;
    if !path.is_file() {
        return None;
    }
    Some(PromptDocument {
        name: doc.name.clone(),
        mime_type: doc.mime_type.clone(),
        size: doc.size,
        path,
    })
}

pub(crate) fn format_attached_document_path(name: &str, mime_type: &str, size: u64, path: &Path) -> String {
    format!(
        "[Attached document ({name}, {mime_type}, {size} bytes) saved at {}]",
        path.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_png(width: u32, height: u32) -> Vec<u8> {
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                rgba.extend_from_slice(&[(x % 256) as u8, (y % 256) as u8, 128, 255]);
            }
        }
        encode_png_with(width, height, &rgba, png::ColorType::Rgba, png::Compression::Fast, None).unwrap()
    }

    #[test]
    fn previews_fit_without_enlargement_or_losing_a_thin_dimension() {
        let edge = THUMBNAIL_MAX_EDGE;
        for long in 1..=crowbar_protocol::lever::MAX_IMAGE_DIMENSION {
            for short in [1, (long / 3).max(1), long.div_ceil(2), edge.min(long), long] {
                let (width, height) = fit_edge(long, short, edge);
                assert_eq!((height, width), fit_edge(short, long, edge));
                assert_eq!(width, long.min(edge));
                assert!((1..=short.min(edge)).contains(&height));
                let error = (height * long).abs_diff(width * short);
                assert!(error <= long / 2 || (height == 1 && width * short < long));
            }
        }
    }

    #[test]
    fn even_incompressible_pixels_fit_the_png_budget_with_transparency_intact() {
        let size = THUMBNAIL_MAX_EDGE;
        let mut state = 19u64;
        let rgba = (0..size * size * 4)
            .map(|_| {
                state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                (state >> 32) as u8
            })
            .collect::<Vec<_>>();
        let png = thumbnail_png(size, size, &rgba).unwrap();
        assert!(png.len() <= MAX_THUMBNAIL_PNG_BYTES);
        assert_eq!(decode_png_rgba(&png).unwrap(), (size, size, rgba));
    }

    #[test]
    fn prepares_downscales_and_roundtrips_attachment_on_disk() {
        let png = sample_png(480, 240);
        let prepared = prepare_send_images(&[SendImage {
            mime_type: "image/png".into(),
            data_base64: encode_base64(&png),
            label: Some("Chromium · Rust docs".into()),
        }])
        .unwrap();
        assert_eq!(prepared.len(), 1);
        let img = &prepared[0];
        assert_eq!((img.width, img.height), (480, 240));
        assert_eq!(img.label.as_deref(), Some("Chromium · Rust docs"));

        let thumb_bytes = decode_base64(&img.thumbnail_base64).unwrap();
        let (tw, th, _) = decode_png_rgba(&thumb_bytes).unwrap();
        assert_eq!((tw, th), (240, 120));

        let dir = std::env::temp_dir().join(format!("crowbar-att-test-{}", sys::random_hex(4)));
        let paths = save_attachments(&dir, &prepared).unwrap();
        assert_eq!(paths.len(), 1);
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(fs::metadata(&paths[0]).unwrap().permissions().mode() & 0o777, 0o600);
        let (mime, rw, rh, b64) = read_attachment(&dir, &img.id).unwrap();
        assert_eq!(mime, "image/png");
        assert_eq!((rw, rh), (480, 240));
        assert_eq!(b64, img.data_base64);
        assert!(read_attachment(&dir, "../escape").is_err());
        std::os::unix::fs::symlink(&paths[0], dir.join("linked.png")).unwrap();
        assert!(read_attachment(&dir, "linked").is_err());
        std::os::unix::fs::symlink(&dir, dir.join("redirect")).unwrap();
        assert!(read_attachment(&dir.join("redirect"), &img.id).is_err());
        File::options()
            .write(true)
            .open(&paths[0])
            .unwrap()
            .set_len(MAX_ATTACHMENT_PNG_BYTES as u64 + 1)
            .unwrap();
        assert!(read_attachment(&dir, &img.id).is_err());

        remove_attachments(&dir, &[img.to_wire()]);
        assert!(!paths[0].exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn downscales_images_above_max_attachment_edge() {
        let png = sample_png(2400, 1200);
        let prepared = prepare_send_images(&[SendImage {
            mime_type: "image/png".into(),
            data_base64: encode_base64(&png),
            label: None,
        }])
        .unwrap();
        assert_eq!((prepared[0].width, prepared[0].height), (1920, 960));
        let (dw, dh, _) = decode_png_rgba(&prepared[0].png_bytes).unwrap();
        assert_eq!((dw, dh), (1920, 960));
    }

    #[test]
    fn rejects_too_many_images_or_non_png() {
        let png = encode_base64(&sample_png(4, 4));
        let too_many: Vec<SendImage> = (0..=MAX_SEND_IMAGES)
            .map(|_| SendImage {
                mime_type: "image/png".into(),
                data_base64: png.clone(),
                label: None,
            })
            .collect();
        assert!(prepare_send_images(&too_many).is_err());

        assert!(
            prepare_send_images(&[SendImage {
                mime_type: "image/gif".into(),
                data_base64: png,
                label: None,
            }])
            .is_err()
        );
    }

    #[test]
    fn prepares_snapshots_and_cleans_up_documents_of_any_type() {
        let base = std::env::temp_dir().join(format!("crowbar-doc-test-{}", sys::random_hex(4)));
        let src_dir = base.join("src");
        let att_dir = base.join("att");
        fs::create_dir_all(&src_dir).unwrap();

        let pdf_path = src_dir.join("Quarterly Report.pdf");
        fs::write(&pdf_path, b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n").unwrap();
        let md_path = src_dir.join("notes.md");
        fs::write(&md_path, b"# Notes\nHello\n").unwrap();
        let custom_text = src_dir.join("weird.customext");
        fs::write(&custom_text, b"plain utf-8 text without known extension").unwrap();
        let custom_bin = src_dir.join("blob.binext");
        fs::write(&custom_bin, [0x00, 0xFF, 0x10, 0x80]).unwrap();

        let prepared = prepare_send_documents(&[
            SendDocument {
                path: pdf_path.to_string_lossy().into_owned(),
                name: None,
            },
            SendDocument {
                path: md_path.to_string_lossy().into_owned(),
                name: Some("custom-notes.md".into()),
            },
            SendDocument {
                path: custom_text.to_string_lossy().into_owned(),
                name: None,
            },
            SendDocument {
                path: custom_bin.to_string_lossy().into_owned(),
                name: None,
            },
        ])
        .unwrap();

        assert_eq!(prepared.len(), 4);
        assert_eq!(prepared[0].name, "Quarterly Report.pdf");
        assert_eq!(prepared[0].mime_type, "application/pdf");
        assert_eq!(prepared[1].name, "custom-notes.md");
        assert_eq!(prepared[1].mime_type, "text/markdown");
        assert_eq!(prepared[2].name, "weird.customext");
        assert_eq!(prepared[2].mime_type, "text/plain");
        assert_eq!(prepared[3].name, "blob.binext");
        assert_eq!(prepared[3].mime_type, "application/octet-stream");

        let wires = save_document_attachments(&att_dir, &prepared).unwrap();
        assert_eq!(wires.len(), 4);
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(fs::metadata(&att_dir).unwrap().permissions().mode() & 0o777, 0o700);
        for wire in &wires {
            let snap = PathBuf::from(wire.path.as_deref().unwrap());
            assert!(snap.is_file());
            assert_eq!(fs::metadata(&snap).unwrap().permissions().mode() & 0o777, 0o600);
            let loaded = load_prompt_document(&att_dir, wire).unwrap();
            assert_eq!(loaded.name, wire.name);
            assert_eq!(loaded.mime_type, wire.mime_type);
            assert_eq!(loaded.size, wire.size);
            assert_eq!(loaded.path, snap);
        }

        remove_document_attachments(&att_dir, &wires);
        for wire in &wires {
            let snap = PathBuf::from(wire.path.as_deref().unwrap());
            assert!(!snap.exists());
        }
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn rejects_non_regular_missing_or_too_many_documents() {
        let base = std::env::temp_dir().join(format!("crowbar-doc-err-{}", sys::random_hex(4)));
        let subdir = base.join("folder");
        fs::create_dir_all(&subdir).unwrap();
        let file = base.join("ok.txt");
        fs::write(&file, b"ok").unwrap();

        assert!(
            prepare_send_documents(&[SendDocument {
                path: subdir.to_string_lossy().into_owned(),
                name: None,
            }])
            .is_err()
        );
        assert!(
            prepare_send_documents(&[SendDocument {
                path: base.join("missing.txt").to_string_lossy().into_owned(),
                name: None,
            }])
            .is_err()
        );
        let too_many: Vec<SendDocument> = (0..=MAX_SEND_DOCUMENTS)
            .map(|_| SendDocument {
                path: file.to_string_lossy().into_owned(),
                name: None,
            })
            .collect();
        assert!(prepare_send_documents(&too_many).is_err());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn a_viewed_picture_fits_its_limits_and_stands_upright_whatever_it_holds() {
        use image::metadata::Orientation;
        let mut state = 23u64;
        let mut noise = |width: u32, height: u32, opaque: bool| {
            let mut pixels = vec![0u8; (width * height * 4) as usize];
            for pixel in pixels.as_chunks_mut::<4>().0 {
                state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                pixel.copy_from_slice(&((state >> 24) as u32).to_le_bytes());
                if opaque {
                    pixel[3] = u8::MAX;
                }
            }
            image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(width, height, pixels).unwrap())
        };
        for (width, height, opaque) in [
            (1, 1, true),
            (240, 240, false),
            (240, 239, true),
            (1300, 700, true),
            (2100, 900, false),
            (4000, 3, true),
        ] {
            for orientation in [Orientation::NoTransforms, Orientation::Rotate90] {
                let (thumbnail, copy) = viewed_pngs(noise(width, height, opaque), orientation).unwrap();
                for (png, max_bytes, max_edge) in [
                    (&thumbnail, MAX_VIEWED_THUMBNAIL_PNG_BYTES, THUMBNAIL_MAX_EDGE),
                    (&copy, MAX_VIEWED_COPY_PNG_BYTES, VIEWED_COPY_MAX_EDGE),
                ] {
                    assert!(png.len() <= max_bytes);
                    let kept = image::load_from_memory_with_format(png, image::ImageFormat::Png).unwrap();
                    assert!(kept.width().max(kept.height()) <= max_edge);
                    assert_eq!(kept.color().has_alpha(), !opaque);
                    let turned = orientation == Orientation::Rotate90;
                    let (across, along) = if turned { (height, width) } else { (width, height) };
                    assert_eq!(kept.width() > kept.height(), across > along);
                }
                assert!(copy.len() >= thumbnail.len());
            }
        }
    }
}
