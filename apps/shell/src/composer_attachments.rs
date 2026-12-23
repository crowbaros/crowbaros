// SPDX-License-Identifier: MIT
//! Clipboard and file-picker attachment intake for the Agent's surface composer.

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Cursor, Read as _};
use std::path::{Path, PathBuf};

use base64::Engine as _;
use crowbar_fs::ReadError;
use crowbar_protocol::launcher::{AttachmentInspected, AttachmentKind};
use crowbar_protocol::lever::{MAX_DOCUMENT_BYTES, MAX_SEND_DOCUMENTS, MAX_SEND_IMAGES};

use crate::agent::{IntakeContext, SkippedAtLimit, StagedDocument, StagedImage};

pub(crate) const PASTE_URI_MIME: &str = "text/uri-list";
pub(crate) const PASTE_IMAGE_MIMES: &[(&str, image::ImageFormat)] = &[
    ("image/png", image::ImageFormat::Png),
    ("image/jpeg", image::ImageFormat::Jpeg),
    ("image/webp", image::ImageFormat::WebP),
    ("image/gif", image::ImageFormat::Gif),
];
pub(crate) const PASTE_TEXT_MIMES: &[&str] = &["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"];
const UNSUPPORTED_IMAGE_MIMES: &[&str] = &["image/bmp", "image/tiff", "image/svg+xml"];

pub(crate) const MAX_CLIPBOARD_IMAGE_BYTES: usize = 32 * 1024 * 1024;
pub(crate) const MAX_CLIPBOARD_TEXT_BYTES: usize = 256 * 1024;
const MAX_ATTACHMENT_PNG_BYTES: usize = 2 * 1024 * 1024;
const MAX_ATTACHMENT_EDGE: u32 = 1920;
const MAX_DECODED_EDGE: u32 = 8192;
const MAX_DECODED_PIXELS: usize = 16 * 1024 * 1024;
const MAX_DECODED_ALLOC: u64 = 128 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ClipboardOfferKind {
    UriList,
    Image(image::ImageFormat),
    Text,
    UnsupportedImage,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct IntakeOutcome {
    pub(crate) images: Vec<StagedImage>,
    pub(crate) documents: Vec<StagedDocument>,
    pub(crate) notice: Option<String>,
}

pub(crate) fn file_references(paths: &[PathBuf]) -> Result<String, String> {
    let mut text = String::new();
    for path in paths {
        let path = serde_json::to_string(path).map_err(|_| "The file name cannot be shown as text.".to_owned())?;
        text.push('@');
        text.push_str(&path);
        text.push(' ');
    }
    Ok(text)
}

pub(crate) fn image_format_for_path(path: &Path) -> Option<image::ImageFormat> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some(image::ImageFormat::Png),
        "jpg" | "jpeg" => Some(image::ImageFormat::Jpeg),
        "webp" => Some(image::ImageFormat::WebP),
        "gif" => Some(image::ImageFormat::Gif),
        _ => None,
    }
}

pub(crate) fn format_byte_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * 1024;
    if bytes >= MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        let kb = bytes as f64 / KB as f64;
        if kb >= 100.0 {
            format!("{kb:.0} KB")
        } else {
            format!("{kb:.1} KB")
        }
    } else {
        format!("{bytes} B")
    }
}

pub(crate) fn next_clipboard_image_name(existing_labels: &[String]) -> String {
    let taken = |candidate: &str| {
        existing_labels
            .iter()
            .any(|label| label.eq_ignore_ascii_case(candidate))
    };
    if !taken("image.png") {
        return "image.png".to_string();
    }
    let mut n = 2usize;
    loop {
        let candidate = format!("image-{n}.png");
        if !taken(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

pub(crate) fn parse_uri_list_bytes(bytes: &[u8]) -> (Vec<PathBuf>, usize) {
    let text = String::from_utf8_lossy(bytes);
    let mut paths = Vec::new();
    let mut skipped = 0usize;
    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match crowbar_fs::parse_file_uri(OsStr::new(line)) {
            Ok(Some(path)) if path.is_absolute() => paths.push(path),
            _ => skipped += 1,
        }
    }
    (paths, skipped)
}

pub(crate) fn read_bounded(mut reader: impl io::Read, max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    reader
        .by_ref()
        .take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|error| match error.kind() {
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => "The paste timed out. Try again.",
            _ => "Couldn’t read the clipboard. Try copying again.",
        })?;
    if buf.len() > max_bytes {
        return Err("Clipboard item is too large.".to_string());
    }
    Ok(buf)
}

fn encode_png(rgba: &image::RgbaImage, fast: bool) -> Result<Vec<u8>, String> {
    use image::ImageEncoder as _;
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};

    let mut out = Vec::new();
    let compression = if fast {
        CompressionType::Fast
    } else {
        CompressionType::Best
    };
    let encoder = PngEncoder::new_with_quality(&mut out, compression, FilterType::Adaptive);
    encoder
        .write_image(
            rgba.as_raw(),
            rgba.width(),
            rgba.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| format!("Could not encode PNG image: {e}"))?;
    Ok(out)
}

/// The PNG in `data_base64` as a message holds it: as it is when a sent
/// image may be so, and otherwise shrunk until it may.
pub(crate) fn stage_png(data_base64: std::sync::Arc<str>, label: String) -> Result<StagedImage, String> {
    let format = image::ImageFormat::Png;
    let trimmed = data_base64.trim();
    let data_base64 = if trimmed.len() == data_base64.len() {
        data_base64
    } else {
        trimmed.into()
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data_base64.as_bytes())
        .map_err(|_| "Image could not be decoded.".to_string())?;
    let size = image::ImageReader::with_format(Cursor::new(&bytes), format).into_dimensions();
    match size {
        Ok((width, height))
            if (1..=MAX_ATTACHMENT_EDGE).contains(&width)
                && (1..=MAX_ATTACHMENT_EDGE).contains(&height)
                && bytes.len() <= MAX_ATTACHMENT_PNG_BYTES =>
        {
            Ok(StagedImage {
                id: 0,
                mime_type: "image/png".to_string(),
                width,
                height,
                label: Some(label),
                data_base64,
                source_path: None,
            })
        }
        _ => normalize_image_bytes(&bytes, format, label, None),
    }
}

pub(crate) fn normalize_image_bytes(
    bytes: &[u8],
    format: image::ImageFormat,
    label: String,
    source_path: Option<String>,
) -> Result<StagedImage, String> {
    if bytes.is_empty() {
        return Err("Image is empty.".to_string());
    }
    if bytes.len() > MAX_CLIPBOARD_IMAGE_BYTES {
        return Err("Image exceeds the maximum input size.".to_string());
    }
    let make_reader = || {
        let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(MAX_DECODED_EDGE);
        limits.max_image_height = Some(MAX_DECODED_EDGE);
        limits.max_alloc = Some(MAX_DECODED_ALLOC);
        reader.limits(limits);
        reader
    };
    let (orig_w, orig_h) = make_reader()
        .into_dimensions()
        .map_err(|_| "Image could not be decoded.".to_string())?;
    if orig_w == 0 || orig_h == 0 {
        return Err("Image has zero dimensions.".to_string());
    }
    if (orig_w as usize).saturating_mul(orig_h as usize) > MAX_DECODED_PIXELS {
        return Err("Image dimensions are too large.".to_string());
    }
    let decoded = make_reader()
        .decode()
        .map_err(|_| "Image could not be decoded.".to_string())?;
    let mut rgba = if orig_w > MAX_ATTACHMENT_EDGE || orig_h > MAX_ATTACHMENT_EDGE {
        let scale = f64::from(MAX_ATTACHMENT_EDGE) / f64::from(orig_w.max(orig_h));
        let dst_w = ((f64::from(orig_w) * scale).round() as u32).max(1);
        let dst_h = ((f64::from(orig_h) * scale).round() as u32).max(1);
        image::imageops::resize(
            &decoded.into_rgba8(),
            dst_w,
            dst_h,
            image::imageops::FilterType::Triangle,
        )
    } else {
        decoded.into_rgba8()
    };

    let png_bytes = if format == image::ImageFormat::Png
        && orig_w <= MAX_ATTACHMENT_EDGE
        && orig_h <= MAX_ATTACHMENT_EDGE
        && bytes.len() <= MAX_ATTACHMENT_PNG_BYTES
    {
        bytes.to_vec()
    } else {
        let mut encoded = encode_png(&rgba, true)?;
        if encoded.len() > MAX_ATTACHMENT_PNG_BYTES {
            encoded = encode_png(&rgba, false)?;
        }
        let mut edge = rgba.width().max(rgba.height());
        while encoded.len() > MAX_ATTACHMENT_PNG_BYTES && edge > 640 {
            edge = (f64::from(edge) * 0.75).round() as u32;
            let scale = f64::from(edge) / f64::from(rgba.width().max(rgba.height()));
            let dst_w = ((f64::from(rgba.width()) * scale).round() as u32).max(1);
            let dst_h = ((f64::from(rgba.height()) * scale).round() as u32).max(1);
            rgba = image::imageops::resize(&rgba, dst_w, dst_h, image::imageops::FilterType::Triangle);
            encoded = encode_png(&rgba, false)?;
        }
        if encoded.len() > MAX_ATTACHMENT_PNG_BYTES {
            return Err("Image exceeds the 2 MiB size limit.".to_string());
        }
        encoded
    };

    let (width, height) = rgba.dimensions();
    let data_base64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
    Ok(StagedImage {
        id: 0,
        mime_type: "image/png".to_string(),
        width,
        height,
        label: Some(label),
        data_base64: data_base64.into(),
        source_path,
    })
}

fn dedup_path_key(path: &Path) -> String {
    fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

fn display_name_for_path(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("file")
        .to_string()
}

#[derive(Default)]
struct SkipCounts {
    non_regular: usize,
    duplicate: usize,
    oversized_doc: usize,
    oversized_image: usize,
    oversized_raw_image: usize,
    image_cap: SkippedAtLimit,
    document_cap: SkippedAtLimit,
    unreadable: usize,
    unsupported_uri: usize,
}

impl SkipCounts {
    fn into_notice(self) -> Option<String> {
        let mut parts = Vec::new();
        if self.non_regular > 0 {
            parts.push(if self.non_regular == 1 {
                "Skipped 1 folder or special file".to_string()
            } else {
                format!("Skipped {} folders or special files", self.non_regular)
            });
        }
        if self.oversized_doc > 0 {
            parts.push(if self.oversized_doc == 1 {
                "Skipped 1 file over 25 MiB".to_string()
            } else {
                format!("Skipped {} files over 25 MiB", self.oversized_doc)
            });
        }
        if self.oversized_raw_image > 0 {
            parts.push(if self.oversized_raw_image == 1 {
                "Skipped 1 image over 32 MiB".to_string()
            } else {
                format!("Skipped {} images over 32 MiB", self.oversized_raw_image)
            });
        }
        if self.oversized_image > 0 {
            parts.push(if self.oversized_image == 1 {
                "Skipped 1 image over 2 MiB".to_string()
            } else {
                format!("Skipped {} images over 2 MiB", self.oversized_image)
            });
        }
        parts.extend(self.image_cap.notice("Image", MAX_SEND_IMAGES));
        parts.extend(self.document_cap.notice("Document", MAX_SEND_DOCUMENTS));
        if self.duplicate > 0 {
            parts.push(if self.duplicate == 1 {
                "Skipped 1 duplicate file".to_string()
            } else {
                format!("Skipped {} duplicate files", self.duplicate)
            });
        }
        if self.unsupported_uri > 0 {
            parts.push(if self.unsupported_uri == 1 {
                "Skipped 1 non-local item".to_string()
            } else {
                format!("Skipped {} non-local items", self.unsupported_uri)
            });
        }
        if self.unreadable > 0 {
            parts.push(if self.unreadable == 1 {
                "Could not read 1 file".to_string()
            } else {
                format!("Could not read {} files", self.unreadable)
            });
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

#[cfg(test)]
pub(crate) fn intake_paths(paths: &[PathBuf], ctx: &IntakeContext) -> IntakeOutcome {
    intake_paths_with_inspector(paths, 0, ctx, |_| None)
}

pub(crate) fn intake_paths_with_inspector<F>(
    paths: &[PathBuf],
    skipped_uris: usize,
    ctx: &IntakeContext,
    inspect: F,
) -> IntakeOutcome
where
    F: Fn(&Path) -> Option<AttachmentInspected>,
{
    let mut seen_images = ctx.existing_image_paths.clone();
    let mut seen_docs = ctx.existing_document_paths.clone();
    let mut img_count = ctx.existing_image_count;
    let mut doc_count = ctx.existing_document_count;
    let mut skips = SkipCounts {
        unsupported_uri: skipped_uris,
        ..SkipCounts::default()
    };
    let mut images = Vec::new();
    let mut documents = Vec::new();

    for path in paths {
        if !path.is_absolute() {
            skips.unsupported_uri += 1;
            continue;
        }
        let dedup_key = dedup_path_key(path);
        let name = display_name_for_path(path);

        if let Some(format) = image_format_for_path(path) {
            if seen_images.contains(&dedup_key) {
                skips.duplicate += 1;
                continue;
            }
            if img_count >= MAX_SEND_IMAGES {
                skips.image_cap.record(&name);
                continue;
            }
            match crowbar_fs::read_regular_bounded(path, MAX_CLIPBOARD_IMAGE_BYTES as u64) {
                Ok(bytes) => match normalize_image_bytes(&bytes, format, name, Some(dedup_key.clone())) {
                    Ok(staged) => {
                        seen_images.insert(dedup_key);
                        img_count += 1;
                        images.push(staged);
                    }
                    Err(msg) if msg.contains("2 MiB") => skips.oversized_image += 1,
                    Err(_) => skips.unreadable += 1,
                },
                Err(ReadError::NotRegularFile) => skips.non_regular += 1,
                Err(ReadError::TooLarge { .. }) => skips.oversized_raw_image += 1,
                Err(ReadError::PermissionDenied(_)) => match inspect(path) {
                    Some(inspected) => {
                        let resolved_key = inspected.canonical_path.unwrap_or(dedup_key);
                        match inspected.kind {
                            AttachmentKind::Image => {
                                if seen_images.contains(&resolved_key) {
                                    skips.duplicate += 1;
                                } else if let Some(b64) = inspected.data_base64
                                    && let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64)
                                {
                                    match normalize_image_bytes(&bytes, format, name, Some(resolved_key.clone())) {
                                        Ok(staged) => {
                                            seen_images.insert(resolved_key);
                                            img_count += 1;
                                            images.push(staged);
                                        }
                                        Err(msg) if msg.contains("2 MiB") => skips.oversized_image += 1,
                                        Err(_) => skips.unreadable += 1,
                                    }
                                } else {
                                    skips.unreadable += 1;
                                }
                            }
                            AttachmentKind::NotRegular => skips.non_regular += 1,
                            AttachmentKind::TooLarge => skips.oversized_raw_image += 1,
                            AttachmentKind::NotFound | AttachmentKind::UnsupportedImage | AttachmentKind::Document => {
                                skips.unreadable += 1;
                            }
                        }
                    }
                    None => skips.unreadable += 1,
                },
                Err(_) => skips.unreadable += 1,
            }
            continue;
        }

        if seen_docs.contains(&dedup_key) {
            skips.duplicate += 1;
            continue;
        }
        if doc_count >= MAX_SEND_DOCUMENTS {
            skips.document_cap.record(&name);
            continue;
        }
        match fs::metadata(path) {
            Ok(meta) => {
                if !meta.is_file() {
                    skips.non_regular += 1;
                    continue;
                }
                if meta.len() > MAX_DOCUMENT_BYTES {
                    skips.oversized_doc += 1;
                    continue;
                }
                seen_docs.insert(dedup_key.clone());
                doc_count += 1;
                documents.push(StagedDocument {
                    id: 0,
                    name,
                    path: path.to_string_lossy().into_owned(),
                    canonical_path: dedup_key,
                    size: Some(meta.len()),
                });
            }
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => match inspect(path) {
                Some(inspected) => {
                    let resolved_key = inspected.canonical_path.unwrap_or(dedup_key);
                    match inspected.kind {
                        AttachmentKind::Document => {
                            if seen_docs.contains(&resolved_key) {
                                skips.duplicate += 1;
                            } else {
                                seen_docs.insert(resolved_key.clone());
                                doc_count += 1;
                                documents.push(StagedDocument {
                                    id: 0,
                                    name,
                                    path: path.to_string_lossy().into_owned(),
                                    canonical_path: resolved_key,
                                    size: inspected.size,
                                });
                            }
                        }
                        AttachmentKind::NotRegular => skips.non_regular += 1,
                        AttachmentKind::TooLarge => skips.oversized_doc += 1,
                        AttachmentKind::NotFound | AttachmentKind::Image | AttachmentKind::UnsupportedImage => {
                            skips.unreadable += 1;
                        }
                    }
                }
                None => skips.unreadable += 1,
            },
            Err(_) => skips.unreadable += 1,
        }
    }

    IntakeOutcome {
        images,
        documents,
        notice: skips.into_notice(),
    }
}

pub(crate) fn intake_clipboard_image(bytes: &[u8], format: image::ImageFormat, ctx: &IntakeContext) -> IntakeOutcome {
    if ctx.existing_image_count >= MAX_SEND_IMAGES {
        return IntakeOutcome {
            images: Vec::new(),
            documents: Vec::new(),
            notice: Some(format!("Image limit reached (max {MAX_SEND_IMAGES})")),
        };
    }
    let label = next_clipboard_image_name(&ctx.existing_image_labels);
    match normalize_image_bytes(bytes, format, label, None) {
        Ok(staged) => IntakeOutcome {
            images: vec![staged],
            documents: Vec::new(),
            notice: None,
        },
        Err(err) => IntakeOutcome {
            images: Vec::new(),
            documents: Vec::new(),
            notice: Some(err),
        },
    }
}

/// Selects the highest-precedence plain-text MIME offer from available clipboard MIME types.
pub(crate) fn select_text_mime<'a>(offered: &[&'a str]) -> Option<&'a str> {
    for target in PASTE_TEXT_MIMES {
        if let Some(&mime) = offered.iter().find(|m| **m == *target) {
            return Some(mime);
        }
    }
    None
}

/// Selects the highest-precedence MIME offer for rich composer paste (`text/uri-list` > image > plain text).
pub(crate) fn select_paste_mime<'a>(offered: &[&'a str]) -> Option<(&'a str, ClipboardOfferKind)> {
    if let Some(&mime) = offered.iter().find(|m| **m == PASTE_URI_MIME) {
        return Some((mime, ClipboardOfferKind::UriList));
    }
    for (target, fmt) in PASTE_IMAGE_MIMES {
        if let Some(&mime) = offered.iter().find(|m| **m == *target) {
            return Some((mime, ClipboardOfferKind::Image(*fmt)));
        }
    }
    if let Some(mime) = select_text_mime(offered) {
        return Some((mime, ClipboardOfferKind::Text));
    }
    for target in UNSUPPORTED_IMAGE_MIMES {
        if let Some(&mime) = offered.iter().find(|m| **m == *target) {
            return Some((mime, ClipboardOfferKind::UnsupportedImage));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_png_bytes(width: u32, height: u32) -> Vec<u8> {
        let rgba = image::RgbaImage::from_fn(width, height, |x, y| {
            image::Rgba([(x % 256) as u8, (y % 256) as u8, 128, 255])
        });
        encode_png(&rgba, true).unwrap()
    }

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crowbar-shell-intake-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn mime_precedence_prefers_uri_list_over_images_and_text_and_handles_browser_copy_image() {
        assert_eq!(
            select_paste_mime(&["text/plain", "image/png", "text/uri-list"]),
            Some(("text/uri-list", ClipboardOfferKind::UriList))
        );
        assert_eq!(
            select_paste_mime(&["text/html", "image/png", "text/plain;charset=utf-8"]),
            Some(("image/png", ClipboardOfferKind::Image(image::ImageFormat::Png)))
        );
        assert_eq!(
            select_paste_mime(&["text/html", "image/webp"]),
            Some(("image/webp", ClipboardOfferKind::Image(image::ImageFormat::WebP)))
        );
        assert_eq!(
            select_paste_mime(&["text/plain;charset=utf-8", "text/plain"]),
            Some(("text/plain;charset=utf-8", ClipboardOfferKind::Text))
        );
        assert_eq!(
            select_paste_mime(&["UTF8_STRING"]),
            Some(("UTF8_STRING", ClipboardOfferKind::Text))
        );
        assert_eq!(
            select_paste_mime(&["image/bmp"]),
            Some(("image/bmp", ClipboardOfferKind::UnsupportedImage))
        );
        assert_eq!(select_paste_mime(&["application/x-custom"]), None);
    }

    #[test]
    fn clipboard_timeouts_and_interrupted_transfers_explain_how_to_retry() {
        use std::io::Read as _;

        struct Failed(io::ErrorKind);
        impl io::Read for Failed {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(self.0.into())
            }
        }

        for (kind, expected) in [
            (io::ErrorKind::TimedOut, "The paste timed out. Try again."),
            (io::ErrorKind::WouldBlock, "The paste timed out. Try again."),
            (
                io::ErrorKind::BrokenPipe,
                "Couldn’t read the clipboard. Try copying again.",
            ),
        ] {
            let transfer = (&b"first part"[..]).chain(Failed(kind));
            assert_eq!(read_bounded(transfer, 256), Err(expected.into()));
        }
    }

    #[test]
    fn parses_uri_list_ignoring_comments_and_counting_remote_entries() {
        let raw = b"# comment\r\nfile:///tmp/my%20doc.pdf\r\nhttps://example.org/x\r\nfile:///tmp/pic.png\n";
        let (paths, skipped) = parse_uri_list_bytes(raw);
        assert_eq!(
            paths,
            vec![PathBuf::from("/tmp/my doc.pdf"), PathBuf::from("/tmp/pic.png")]
        );
        assert_eq!(skipped, 1);
    }

    #[test]
    fn sequential_clipboard_image_naming_skips_taken_names() {
        assert_eq!(next_clipboard_image_name(&[]), "image.png");
        assert_eq!(next_clipboard_image_name(&["image.png".into()]), "image-2.png");
        assert_eq!(
            next_clipboard_image_name(&["IMAGE.PNG".into(), "image-2.png".into()]),
            "image-3.png"
        );
    }

    #[test]
    fn intake_paths_handles_images_documents_folders_dedup_and_caps() {
        let root = temp_dir("mixed");
        let img_path = root.join("diagram.png");
        let doc_path = root.join("notes.customext");
        let dir_path = root.join("subfolder");
        fs::write(&img_path, sample_png_bytes(64, 32)).unwrap();
        fs::write(&doc_path, b"hello document").unwrap();
        fs::create_dir(&dir_path).unwrap();

        let outcome = intake_paths(
            &[img_path.clone(), doc_path.clone(), img_path.clone(), dir_path.clone()],
            &IntakeContext::default(),
        );
        assert_eq!(outcome.images.len(), 1);
        assert_eq!(outcome.images[0].label.as_deref(), Some("diagram.png"));
        assert_eq!((outcome.images[0].width, outcome.images[0].height), (64, 32));
        assert_eq!(outcome.documents.len(), 1);
        assert_eq!(outcome.documents[0].name, "notes.customext");
        assert_eq!(outcome.documents[0].size, Some(14));
        let notice = outcome.notice.unwrap();
        assert!(notice.contains("folder"), "{notice}");
        assert!(notice.contains("duplicate"), "{notice}");

        let mut capped_ctx = IntakeContext {
            existing_image_count: MAX_SEND_IMAGES,
            existing_document_count: MAX_SEND_DOCUMENTS,
            ..IntakeContext::default()
        };
        let capped = intake_paths(&[img_path, doc_path], &capped_ctx);
        assert!(capped.images.is_empty());
        assert!(capped.documents.is_empty());
        let cap_notice = capped.notice.unwrap();
        assert!(cap_notice.contains("Image limit"), "{cap_notice}");
        assert!(cap_notice.contains("Document limit"), "{cap_notice}");
        for skipped in ["diagram.png", "notes.customext"] {
            assert!(cap_notice.contains(skipped), "{cap_notice}");
        }

        capped_ctx.existing_image_count = MAX_SEND_IMAGES;
        let clip_capped = intake_clipboard_image(&sample_png_bytes(8, 8), image::ImageFormat::Png, &capped_ctx);
        assert!(clip_capped.images.is_empty());
        assert!(clip_capped.notice.unwrap().contains("Image limit"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_png_that_may_be_sent_is_staged_as_it_is_and_any_other_is_made_to_fit() {
        let encode = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
        for (width, height) in [(1, 1), (64, 32), (MAX_ATTACHMENT_EDGE, 2), (2, MAX_ATTACHMENT_EDGE)] {
            let data: std::sync::Arc<str> = encode(&sample_png_bytes(width, height)).into();
            let staged = stage_png(data.clone(), "shot.png".into()).unwrap();
            assert!(std::sync::Arc::ptr_eq(&staged.data_base64, &data), "{width} x {height}");
            assert_eq!((staged.width, staged.height), (width, height));
            assert_eq!(staged.label.as_deref(), Some("shot.png"));
            assert_eq!((staged.mime_type.as_str(), staged.source_path), ("image/png", None));
        }
        let bare = encode(&sample_png_bytes(8, 8));
        let padded = stage_png(format!(" {bare}\n").into(), "shot.png".into()).unwrap();
        assert_eq!(*padded.data_base64, *bare);
        let mut heavy = sample_png_bytes(8, 8);
        heavy.resize(MAX_ATTACHMENT_PNG_BYTES + 1, 0);
        for bytes in [sample_png_bytes(MAX_ATTACHMENT_EDGE + 1, 2), heavy] {
            let staged = stage_png(encode(&bytes).into(), "shot.png".into()).unwrap();
            let sent = base64::engine::general_purpose::STANDARD
                .decode(staged.data_base64.as_bytes())
                .unwrap();
            assert!(sent.len() <= MAX_ATTACHMENT_PNG_BYTES);
            assert!(staged.width.max(staged.height) <= MAX_ATTACHMENT_EDGE);
            let size = image::load_from_memory(&sent).unwrap();
            assert_eq!((size.width(), size.height()), (staged.width, staged.height));
        }
        assert!(stage_png("not base64".into(), "shot.png".into()).is_err());
        assert!(stage_png(encode(b"not a picture").into(), "shot.png".into()).is_err());
    }

    #[test]
    fn normalizes_jpeg_and_gif_to_png_and_downscales_oversized_dimensions() {
        let img = image::RgbaImage::from_fn(2400, 1200, |_, _| image::Rgba([40, 80, 120, 255]));
        let mut jpeg_buf = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .into_rgb8()
            .write_to(&mut Cursor::new(&mut jpeg_buf), image::ImageFormat::Jpeg)
            .unwrap();
        let staged = normalize_image_bytes(&jpeg_buf, image::ImageFormat::Jpeg, "photo.jpg".into(), None).unwrap();
        assert_eq!(staged.mime_type, "image/png");
        assert_eq!((staged.width, staged.height), (1920, 960));
        assert_eq!(staged.label.as_deref(), Some("photo.jpg"));

        let small = image::RgbaImage::from_fn(16, 16, |_, _| image::Rgba([255, 0, 0, 255]));
        let mut gif_buf = Vec::new();
        image::DynamicImage::ImageRgba8(small)
            .write_to(&mut Cursor::new(&mut gif_buf), image::ImageFormat::Gif)
            .unwrap();
        let gif_staged = normalize_image_bytes(&gif_buf, image::ImageFormat::Gif, "anim.gif".into(), None).unwrap();
        assert_eq!(gif_staged.mime_type, "image/png");
        assert_eq!((gif_staged.width, gif_staged.height), (16, 16));
    }

    #[test]
    fn formats_byte_sizes_cleanly() {
        assert_eq!(format_byte_size(0), "0 B");
        assert_eq!(format_byte_size(512), "512 B");
        assert_eq!(format_byte_size(1536), "1.5 KB");
        assert_eq!(format_byte_size(250 * 1024), "250 KB");
        assert_eq!(format_byte_size(2 * 1024 * 1024 + 512 * 1024), "2.5 MB");
    }

    #[test]
    fn permission_denied_image_and_document_use_inspector_callback() {
        use std::os::unix::fs::PermissionsExt as _;

        let root = temp_dir("perm");
        let private_dir = root.join("private");
        fs::create_dir(&private_dir).unwrap();
        let img_path = private_dir.join("photo.png");
        let doc_path = private_dir.join("notes.pdf");
        let png = sample_png_bytes(16, 12);
        fs::write(&img_path, &png).unwrap();
        fs::write(&doc_path, b"%PDF-1.7\n").unwrap();
        fs::set_permissions(&private_dir, fs::Permissions::from_mode(0o000)).unwrap();

        let png_b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        let outcome = intake_paths_with_inspector(
            &[img_path.clone(), doc_path.clone()],
            0,
            &IntakeContext::default(),
            |p| {
                if p == img_path {
                    Some(AttachmentInspected {
                        kind: AttachmentKind::Image,
                        canonical_path: Some("/canon/photo.png".into()),
                        size: Some(png.len() as u64),
                        data_base64: Some(png_b64.clone()),
                    })
                } else if p == doc_path {
                    Some(AttachmentInspected {
                        kind: AttachmentKind::Document,
                        canonical_path: Some("/canon/notes.pdf".into()),
                        size: Some(9),
                        data_base64: None,
                    })
                } else {
                    None
                }
            },
        );

        fs::set_permissions(&private_dir, fs::Permissions::from_mode(0o700)).unwrap();
        let _ = fs::remove_dir_all(&root);

        assert_eq!(outcome.images.len(), 1);
        assert_eq!(outcome.images[0].label.as_deref(), Some("photo.png"));
        assert_eq!(outcome.images[0].source_path.as_deref(), Some("/canon/photo.png"));
        assert_eq!(outcome.documents.len(), 1);
        assert_eq!(outcome.documents[0].name, "notes.pdf");
        assert_eq!(outcome.documents[0].canonical_path, "/canon/notes.pdf");
        assert_eq!(outcome.documents[0].size, Some(9));
        assert!(outcome.notice.is_none());
    }

    #[test]
    fn references_quote_paths_without_opening_any_file() {
        let paths = [PathBuf::from("/missing dir/file"), PathBuf::from("/line\nend")];
        assert_eq!(
            file_references(&paths).unwrap(),
            r#"@"/missing dir/file" @"/line\nend" "#
        );
    }
}
