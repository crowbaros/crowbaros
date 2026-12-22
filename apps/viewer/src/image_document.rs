// SPDX-License-Identifier: MIT
//! Bounded, window-independent image loading and view state.

use chrono::NaiveDateTime;
use crowbar_actions::time_format::{self, TimeFormat};
use image::{ImageDecoder, ImageFormat, ImageReader};
use std::fs::File;
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, atomic::AtomicBool};

pub(crate) const MAX_PIXELS: u64 = 40_000_000;
pub(crate) const MAX_SIDE: u32 = 16_384;
const INLINE_BYTES: u64 = 8 << 20;
const HEADER_BYTES: u64 = 256 << 10;
const MAX_DECODE_BYTES: u64 = 160 << 20;
const MAX_EXIF_BYTES: usize = 256 << 10;

#[derive(Debug)]
pub(crate) struct LoadedImage {
    pub(crate) original: Option<crate::large_image::Original>,
    pub(crate) native_format: Option<ImageFormat>,
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// Straight-alpha RGBA8 pixels, with the file's EXIF orientation applied.
    pub(crate) rgba: Vec<u8>,
    pub(crate) metadata: Vec<(String, String)>,
    pub(crate) animation: Option<crate::animation::Animation>,
}

/// Open first and then inspect the descriptor, so replacing a regular path with
/// a FIFO cannot block the worker, and a symlink to a device cannot be decoded.
fn open_regular(path: &Path) -> Result<(File, u64), String> {
    crowbar_fs::open_regular_nonblock(path, None)
        .map(|(file, metadata)| (file, metadata.len()))
        .map_err(|e| match e {
            crowbar_fs::ReadError::NotRegularFile => "Viewer opens regular files only.".into(),
            other => format!("Cannot open image: {other}"),
        })
}

pub(crate) fn check_dimensions(width: u32, height: u32) -> Result<(), String> {
    if width == 0
        || height == 0
        || width > MAX_SIDE
        || height > MAX_SIDE
        || u64::from(width) * u64::from(height) > MAX_PIXELS
    {
        Err("This raster exceeds the working memory budget. Select a smaller area.".into())
    } else {
        Ok(())
    }
}

fn limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    limits
}

struct BoundedReader<'a> {
    reader: ImageReader<Cursor<&'a [u8]>>,
    format: ImageFormat,
}

fn reader(bytes: &[u8]) -> Result<BoundedReader<'_>, String> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| format!("Cannot read image header: {e}"))?;
    let format = reader
        .format()
        .filter(|f| {
            matches!(
                f,
                ImageFormat::Png
                    | ImageFormat::Jpeg
                    | ImageFormat::WebP
                    | ImageFormat::Bmp
                    | ImageFormat::Tiff
                    | ImageFormat::Gif
            )
        })
        .ok_or_else(|| {
            "Supported images are PNG, JPEG, GIF, WebP, BMP, TIFF, SVG, HEIC, AVIF, and JPEG XL.".to_string()
        })?;
    reader.limits(limits());
    Ok(BoundedReader { reader, format })
}

/// Inspect at most 256 KiB; this function never decodes a pixel buffer.
pub(crate) fn header_dimensions(bytes: &[u8]) -> Result<(u32, u32), String> {
    let head = &bytes[..bytes.len().min(HEADER_BYTES as usize)];
    let dimensions = reader(head)?
        .reader
        .into_dimensions()
        .map_err(|e| format!("Cannot safely read image dimensions from its header: {e}"))?;
    check_dimensions(dimensions.0, dimensions.1)?;
    Ok(dimensions)
}

pub(crate) fn load_image(path: &Path) -> Result<LoadedImage, String> {
    load_image_until(path, Arc::default())
}

pub(crate) fn load_image_until(path: &Path, cancelled: Arc<AtomicBool>) -> Result<LoadedImage, String> {
    let (mut file, size) = open_regular(path)?;
    if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("svg")) {
        let source = crate::large_image::Original::drawing(file, size, &cancelled)?;
        return overview(source, "SVG".into(), None, size, &cancelled);
    }

    let mut head = Vec::new();
    (&mut file)
        .take(HEADER_BYTES)
        .read_to_end(&mut head)
        .map_err(|e| e.to_string())?;
    if let Some(image) = load_animation(&file, &head, size, cancelled.clone())? {
        return Ok(image);
    }
    let modern = crate::modern::sniff(&head);
    let native_format = if modern.is_none() {
        Some(reader(&head)?.format)
    } else {
        None
    };
    let dimensions = native_format.and_then(|_| header_dimensions(&head).ok());
    if native_format == Some(ImageFormat::Bmp)
        && let Some(dimensions) = dimensions
        && (head.get(30..34) != Some(&[0; 4]) || head.get(14..18) == Some(&12u32.to_le_bytes()))
    {
        let input = crate::image_input::Input::new(&file, cancelled).map_err(|e| e.to_string())?;
        let mut reader = ImageReader::with_format(BufReader::new(input.clone()), ImageFormat::Bmp);
        reader.limits(limits());
        let decoder = reader
            .into_decoder()
            .map_err(|e| format!("Cannot decode bitmap: {e}"))?;
        let image = decode(decoder, ImageFormat::Bmp, dimensions, size, false)?;
        input.verify().map_err(|e| e.to_string())?;
        return Ok(image);
    }
    if size <= INLINE_BYTES
        && (modern.is_some()
            || dimensions.is_some_and(|(w, h)| u64::from(w) * u64::from(h) <= crate::vips::REGION_PIXELS))
    {
        file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        (&mut file)
            .take(INLINE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 != size {
            return Err("The picture changed while opening.".into());
        }
        if let Some(format) = modern {
            match load_modern(&bytes, format, &cancelled) {
                Ok(image) => return Ok(image),
                Err(error) if cancelled.load(std::sync::atomic::Ordering::Acquire) => return Err(error),
                Err(_) => {}
            }
        } else if let Some(dimensions) = dimensions {
            return decode_raster(&bytes, dimensions);
        }
    }
    let format = match (modern, native_format) {
        (Some(format), _) => format.name().to_owned(),
        (_, Some(format)) => format!("{format:?}"),
        _ => return Err("Cannot identify the picture format.".into()),
    };
    let source = crate::large_image::Original::open(file, native_format, &cancelled)
        .map_err(|why| format!("Cannot open {format}. {why}"))?;
    let mut loaded = overview(source, format, native_format, size, &cancelled)?;
    if matches!(
        native_format,
        Some(ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::Tiff | ImageFormat::WebP)
    ) && let Ok(exif) = exif::Reader::new().read_from_container(&mut Cursor::new(&head))
    {
        append_fields(&exif, &mut loaded.metadata);
    }
    Ok(loaded)
}

fn overview(
    source: crate::large_image::Original,
    format: String,
    native_format: Option<ImageFormat>,
    size: u64,
    cancelled: &Arc<AtomicBool>,
) -> Result<LoadedImage, String> {
    let (width, height) = source.dimensions();
    let overview = source
        .overview(cancelled)
        .map_err(|why| format!("Cannot open {format}. {why}"))?;
    Ok(LoadedImage {
        original: (overview.dimensions() != (width, height)).then_some(source),
        native_format,
        width: overview.width(),
        height: overview.height(),
        rgba: overview.into_raw(),
        metadata: vec![
            ("Dimensions".into(), format!("{width} × {height}")),
            ("Format".into(), format),
            ("File size".into(), format!("{size} bytes")),
        ],
        animation: None,
    })
}

fn load_modern(bytes: &[u8], format: crate::modern::Format, cancelled: &AtomicBool) -> Result<LoadedImage, String> {
    let png = crate::modern::decode_to_png(bytes, format, cancelled)?;
    let dimensions = header_dimensions(&png)?;
    let mut loaded = decode_raster(&png, dimensions)?;
    loaded.native_format = None;
    for (key, value) in &mut loaded.metadata {
        match key.as_str() {
            "Format" => *value = format.name().into(),
            "File size" => *value = format!("{} bytes", bytes.len()),
            _ => {}
        }
    }
    Ok(loaded)
}

fn decode_raster(bytes: &[u8], dimensions: (u32, u32)) -> Result<LoadedImage, String> {
    let BoundedReader { reader, format } = reader(bytes)?;
    let decoder = reader.into_decoder().map_err(|e| format!("Cannot decode image: {e}"))?;
    let animated = format == ImageFormat::Png
        && image::codecs::png::PngDecoder::new(Cursor::new(bytes))
            .and_then(|decoder| decoder.is_apng())
            .unwrap_or(false);
    decode(decoder, format, dimensions, bytes.len() as u64, animated)
}

fn decode(
    mut decoder: impl ImageDecoder,
    format: ImageFormat,
    dimensions: (u32, u32),
    size: u64,
    animated: bool,
) -> Result<LoadedImage, String> {
    check_dimensions(decoder.dimensions().0, decoder.dimensions().1)?;
    if decoder.dimensions() != dimensions || decoder.total_bytes() > MAX_DECODE_BYTES {
        return Err("The image changed while opening or exceeds the decode memory limit.".into());
    }
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut metadata = vec![
        ("Format".into(), format!("{format:?}")),
        ("File size".into(), format!("{size} bytes")),
        ("Color".into(), format!("{:?}", decoder.color_type())),
    ];
    if animated {
        metadata.push(("Animation".into(), "Yes".into()));
    }
    if let Ok(Some(exif_bytes)) = decoder.exif_metadata() {
        append_exif(&exif_bytes, &mut metadata);
    }
    let mut decoded = image::DynamicImage::from_decoder(decoder).map_err(|e| format!("Cannot decode image: {e}"))?;
    decoded.apply_orientation(orientation);
    let rgba = decoded.into_rgba8();
    metadata.insert(
        0,
        ("Dimensions".into(), format!("{} × {}", rgba.width(), rgba.height())),
    );
    Ok(LoadedImage {
        original: None,
        native_format: Some(format),
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
        metadata,
        animation: None,
    })
}

impl LoadedImage {
    pub(crate) fn dimensions(&self) -> (u32, u32) {
        self.original
            .as_ref()
            .map_or((self.width, self.height), crate::large_image::Original::dimensions)
    }

    pub(crate) fn frame(&self, index: usize) -> &[u8] {
        if self.animation.as_ref().map_or(0, |animation| animation.index) == index {
            &self.rgba
        } else {
            &[]
        }
    }

    pub(crate) fn at_frame(
        self: Arc<Self>,
        target: impl Into<crate::animation::Target>,
        cancelled: Arc<AtomicBool>,
    ) -> Result<Arc<Self>, String> {
        let Some(animation) = &self.animation else {
            return Ok(self);
        };
        let target = target.into();
        if target == crate::animation::Target::Index(animation.index) {
            return Ok(self);
        }
        let complete = animation.summary.complete;
        let (animation, rgba) = animation.frame(target, cancelled)?;
        let mut metadata = self.metadata.clone();
        if !complete {
            animation_metadata(&animation, &mut metadata);
        }
        Ok(Arc::new(Self {
            original: crate::large_image::Original::animation(&animation),
            native_format: self.native_format,
            width: self.width,
            height: self.height,
            metadata,
            rgba,
            animation: Some(animation),
        }))
    }
}

fn animation_metadata(animation: &crate::animation::Animation, metadata: &mut Vec<(String, String)>) {
    let summary = animation.summary;
    if summary.complete {
        metadata.push(("Frames".into(), summary.count.to_string()));
        metadata.push(("Duration".into(), format!("{:.2} s", summary.duration.as_secs_f64())));
    }
}

fn load_animation(
    file: &File,
    head: &[u8],
    file_bytes: u64,
    cancelled: Arc<AtomicBool>,
) -> Result<Option<LoadedImage>, String> {
    use crate::animation::Kind;
    let (kind, dimensions, format) = match image::guess_format(head) {
        Ok(ImageFormat::Gif) if head.len() >= 10 => {
            let width = u16::from_le_bytes([head[6], head[7]]);
            let height = u16::from_le_bytes([head[8], head[9]]);
            (Kind::Gif, (u32::from(width), u32::from(height)), ImageFormat::Gif)
        }
        Ok(ImageFormat::WebP) if head.len() >= 30 && &head[12..16] == b"VP8X" && head[20] & 2 != 0 => {
            let width = u32::from_le_bytes([head[24], head[25], head[26], 0]) + 1;
            let height = u32::from_le_bytes([head[27], head[28], head[29], 0]) + 1;
            (Kind::WebP, (width, height), ImageFormat::WebP)
        }
        _ => return Ok(None),
    };
    let Some((animation, rgba)) = crate::animation::decode(file, kind, limits(), cancelled)? else {
        return Ok(None);
    };
    let summary = animation.summary;
    if summary.dimensions != dimensions {
        return Err("The image changed while opening.".into());
    }
    let mut metadata = vec![
        ("Dimensions".into(), format!("{} × {}", dimensions.0, dimensions.1)),
        (
            "Format".into(),
            if kind == Kind::Gif {
                "Animated GIF"
            } else {
                "Animated WebP"
            }
            .into(),
        ),
        ("File size".into(), format!("{file_bytes} bytes")),
    ];
    animation_metadata(&animation, &mut metadata);
    Ok(Some(LoadedImage {
        original: crate::large_image::Original::animation(&animation),
        native_format: Some(format),
        width: animation.dimensions().0,
        height: animation.dimensions().1,
        rgba,
        metadata,
        animation: Some(animation),
    }))
}

pub(crate) const TAKEN: &str = "Taken";

/// When a photo was taken, as the Information panel shows it. A camera's odd text stays as it is.
pub(crate) fn taken(recorded: &str, format: TimeFormat) -> String {
    NaiveDateTime::parse_from_str(recorded, "%Y-%m-%d %H:%M:%S").map_or_else(
        |_| recorded.to_owned(),
        |at| {
            let time = time_format::clock_with_seconds(format, &at);
            format!("{} · {time}", at.format("%b %-d, %Y"))
        },
    )
}

fn append_exif(bytes: &[u8], metadata: &mut Vec<(String, String)>) {
    if bytes.len() > MAX_EXIF_BYTES {
        return;
    }
    let Ok(exif) = exif::Reader::new().read_raw(bytes.to_vec()) else {
        return;
    };
    append_fields(&exif, metadata);
}

fn append_fields(exif: &exif::Exif, metadata: &mut Vec<(String, String)>) {
    // Allowlist bounded EXIF fields instead of dumping arbitrary tags or binary maker notes.
    for (tag, label) in [
        (exif::Tag::Make, "Camera make"),
        (exif::Tag::Model, "Camera model"),
        (exif::Tag::DateTimeOriginal, TAKEN),
        (exif::Tag::ExposureTime, "Exposure"),
        (exif::Tag::FNumber, "Aperture"),
        (exif::Tag::PhotographicSensitivity, "ISO"),
        (exif::Tag::FocalLength, "Focal length"),
        (exif::Tag::LensModel, "Lens"),
    ] {
        if let Some(field) = exif.get_field(tag, exif::In::PRIMARY) {
            let value: String = field
                .display_value()
                .with_unit(exif)
                .to_string()
                .chars()
                .take(256)
                .collect();
            metadata.push((label.into(), value));
        }
    }
}

pub(crate) fn is_image_path(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "svg"
        ) || crate::modern::is_modern_extension(&ext.to_ascii_lowercase())
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ViewState {
    pub(crate) zoom: f32,
    pub(crate) quarter_turns: u8,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            quarter_turns: 0,
        }
    }
}

impl ViewState {
    pub(crate) fn actual_size(&mut self) {
        self.zoom = 1.0;
    }

    pub(crate) fn zoom_by(&mut self, factor: f32) {
        if factor.is_finite() && factor > 0.0 {
            self.zoom = (self.zoom * factor).clamp(1. / u32::MAX as f32, 16.0);
        }
    }

    pub(crate) fn percentage(&self) -> String {
        if self.zoom < 0.01 {
            "<1%".into()
        } else {
            format!("{:.0}%", self.zoom * 100.)
        }
    }

    pub(crate) fn rotate_clockwise(&mut self) {
        self.quarter_turns = (self.quarter_turns + 1) % 4;
    }

    pub(crate) fn rotate_counterclockwise(&mut self) {
        self.quarter_turns = (self.quarter_turns + 3) % 4;
    }

    pub(crate) fn displayed_dimensions(&self, image: (u32, u32)) -> (f32, f32) {
        let (width, height) = if self.quarter_turns.is_multiple_of(2) {
            image
        } else {
            (image.1, image.0)
        };
        (width as f32 * self.zoom, height as f32 * self.zoom)
    }

    pub(crate) fn fit(&mut self, image: (u32, u32), viewport: (f32, f32)) {
        if image.0 == 0
            || image.1 == 0
            || !viewport.0.is_finite()
            || !viewport.1.is_finite()
            || viewport.0 <= 0.0
            || viewport.1 <= 0.0
        {
            return;
        }
        self.zoom = 1.0;
        let (width, height) = self.displayed_dimensions(image);
        self.zoom = (viewport.0 / width).min(viewport.1 / height).min(16.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::{fs, io::Write};

    #[test]
    fn animated_images_must_still_match_the_inspected_dimensions() {
        let mut bytes = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
            for pixel in [[255, 0, 0, 255], [0, 255, 0, 255]] {
                let data = image::RgbaImage::from_pixel(4, 3, image::Rgba(pixel));
                encoder.encode_frame(image::Frame::new(data)).unwrap();
            }
        }
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&bytes).unwrap();
        let load = |head: &[u8]| load_animation(&file, head, bytes.len() as u64, Arc::default());
        assert!(load(&bytes).unwrap().unwrap().animation.is_some());
        let mut changed = bytes.clone();
        changed[6..10].copy_from_slice(&[3, 0, 4, 0]);
        assert!(load(&changed).unwrap_err().contains("changed"));
    }

    #[test]
    fn dimension_gate_rejects_zero_area_and_overflow_sized_headers() {
        assert!(check_dimensions(0, 12).is_err());
        assert!(check_dimensions(u32::MAX, u32::MAX).is_err());
        assert!(check_dimensions(10_000, 5_000).is_err());
        assert!(check_dimensions(16_385, 1).is_err());
        assert!(check_dimensions(8_000, 5_000).is_ok());
    }

    #[test]
    fn dimensions_are_read_without_decoding_pixel_data() {
        let mut bmp = vec![0u8; 54];
        bmp[..2].copy_from_slice(b"BM");
        bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
        bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
        bmp[18..22].copy_from_slice(&120u32.to_le_bytes());
        bmp[22..26].copy_from_slice(&80u32.to_le_bytes());
        bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
        bmp[28..30].copy_from_slice(&24u16.to_le_bytes());
        assert_eq!(header_dimensions(&bmp).unwrap(), (120, 80));
        bmp[18..22].copy_from_slice(&12_000u32.to_le_bytes());
        bmp[22..26].copy_from_slice(&12_000u32.to_le_bytes());
        assert!(header_dimensions(&bmp).unwrap_err().contains("memory"));
    }

    #[test]
    fn regular_png_decodes_and_special_files_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.png");
        let pixels = image::RgbaImage::from_pixel(3, 2, image::Rgba([10, 20, 30, 255]));
        pixels.save(&path).unwrap();
        let loaded = load_image(&path).unwrap();
        assert_eq!((loaded.width, loaded.height), (3, 2));
        assert_eq!(&loaded.rgba[..4], &[10, 20, 30, 255]);
        assert!(load_image(dir.path()).is_err());
        let link = dir.path().join("device.png");
        symlink("/dev/zero", &link).unwrap();
        assert!(load_image(&link).unwrap_err().contains("regular files"));
        let fifo = dir.path().join("pipe.png");
        assert_eq!(
            rustix::fs::mkfifoat(rustix::fs::CWD, &fifo, rustix::fs::Mode::from_raw_mode(0o600)),
            Ok(())
        );
        assert!(load_image(&fifo).unwrap_err().contains("regular files"));
    }

    #[test]
    fn a_padded_picture_and_a_wide_canvas_open_without_copying_the_source() {
        let dir = tempfile::tempdir().unwrap();
        for (width, height) in [(3, 2), (32_770, 5)] {
            let path = dir.path().join("padded.png");
            let picture =
                image::RgbaImage::from_fn(width, height, |x, y| image::Rgba([(x % 256) as u8, y as u8, 50, 125]));
            picture.save(&path).unwrap();
            let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
            file.set_len((65 << 20) + 1).unwrap();
            let image = load_image(&path).unwrap();
            assert!(
                image
                    .metadata
                    .contains(&("Dimensions".into(), format!("{width} × {height}")))
            );
            assert!(image.rgba.len() <= 2048 * 2048 * 4);
            assert_eq!(file.metadata().unwrap().len(), (65 << 20) + 1);
        }
    }

    #[test]
    fn a_sparse_file_with_only_a_bitmap_signature_is_refused() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(b"BM").unwrap();
        file.as_file().set_len(1 << 30).unwrap();
        assert!(load_image(file.path()).is_err());
    }

    #[test]
    fn a_picture_with_an_unknown_format_lists_the_supported_modern_formats() {
        let message = header_dimensions(b"unknown").unwrap_err();
        for format in ["HEIC", "AVIF", "JPEG XL"] {
            assert!(message.contains(format), "{message}");
        }
    }

    #[test]
    fn a_modern_name_on_ordinary_contents_opens_by_its_contents() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("really-a-png.heic");
        image::RgbaImage::from_pixel(3, 2, image::Rgba([1, 2, 3, 255]))
            .save_with_format(&path, image::ImageFormat::Png)
            .unwrap();
        let loaded = load_image(&path).unwrap();
        assert_eq!((loaded.width, loaded.height), (3, 2));
        assert!(loaded.metadata.iter().any(|(k, v)| k == "Format" && v == "Png"));
        assert!(is_image_path(&path) && is_image_path(Path::new("a.AVIF")) && is_image_path(Path::new("b.jxl")));
    }

    #[test]
    fn a_translucent_avif_keeps_its_rotation_and_alpha() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("translucent.avif");
        fs::write(&path, include_bytes!("testdata/rotated-alpha.avif")).unwrap();
        let picture = load_image(&path).unwrap();
        assert_eq!((picture.width, picture.height), (12, 16));
        assert!(
            picture
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .all(|[r, g, b, alpha]| { *r > 240 && *g < 12 && *b < 12 && alpha.abs_diff(127) <= 1 })
        );
    }

    #[test]
    fn a_mislabeled_avif_requires_a_png_copy_for_theme_studio() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("not-a-jpeg.jpg");
        fs::write(&path, include_bytes!("testdata/tiny.avif")).unwrap();
        let picture = load_image(&path).unwrap();
        assert!(!crate::handoff::accepts_original(&path, &picture));
    }

    #[test]
    fn a_damaged_modern_picture_is_refused_with_its_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broken.avif");
        let mut bytes = b"\0\0\0\x14ftypavif\0\0\0\0mif1".to_vec();
        bytes.extend_from_slice(&[0; 32]);
        fs::write(&path, bytes).unwrap();
        let error = load_image(&path).unwrap_err();
        assert!(error.contains("AVIF"), "{error}");
    }

    #[test]
    fn cancelling_an_inline_modern_picture_stops_before_fallback() {
        let input = tempfile::NamedTempFile::new().unwrap();
        fs::write(input.path(), include_bytes!("testdata/tiny.avif")).unwrap();
        let error = load_image_until(input.path(), Arc::new(true.into())).unwrap_err();
        assert!(error.contains("cancelled"), "{error}");
    }

    fn padded_modern(path: &Path, bytes: &[u8]) {
        let mut file = File::create(path).unwrap();
        if bytes.starts_with(&[0xff, 0x0a]) {
            file.write_all(b"\0\0\0\x0cJXL \r\n\x87\n\0\0\0\x14ftypjxl \0\0\0\0jxl ")
                .unwrap();
            file.write_all(&(bytes.len() as u32 + 8).to_be_bytes()).unwrap();
            file.write_all(b"jxlc").unwrap();
        }
        file.write_all(bytes).unwrap();
        let padding = 65u32 << 20;
        file.write_all(&padding.to_be_bytes()).unwrap();
        file.write_all(b"free").unwrap();
        let end = file.stream_position().unwrap() + u64::from(padding) - 8;
        file.set_len(end).unwrap();
    }

    #[test]
    fn modern_pictures_open_with_a_bounded_raster_independent_of_file_size() {
        let dir = tempfile::tempdir().unwrap();
        for (name, bytes, format) in [
            ("tiny.heic", &include_bytes!("testdata/tiny.heic")[..], "HEIC"),
            ("tiny.avif", &include_bytes!("testdata/tiny.avif")[..], "AVIF"),
            ("tiny.jxl", &include_bytes!("testdata/tiny.jxl")[..], "JPEG XL"),
        ] {
            let path = dir.path().join(name);
            fs::write(&path, bytes).unwrap();
            let loaded = load_image(&path).unwrap();
            assert_eq!((loaded.width, loaded.height), (16, 12), "{name}");
            assert!(
                loaded.metadata.iter().any(|(k, v)| k == "Format" && v == format),
                "{name}"
            );
            assert!(
                loaded
                    .metadata
                    .iter()
                    .any(|(k, v)| k == "File size" && *v == format!("{} bytes", bytes.len()))
            );
            padded_modern(&path, bytes);
            let large = load_image(&path).unwrap_or_else(|error| panic!("{name}: {error}"));
            assert_eq!(large.dimensions(), (16, 12), "{name}");
            assert!(large.metadata.contains(&("Format".to_owned(), format.to_owned())));
            assert!(
                large.rgba[..4]
                    .iter()
                    .zip(&loaded.rgba)
                    .all(|(a, b)| a.abs_diff(*b) <= 12),
                "{name}"
            );
        }
        let wide = dir.path().join("wide.jxl");
        fs::write(&wide, include_bytes!("testdata/wide.jxl")).unwrap();
        let image = load_image(&wide).unwrap();
        assert_eq!(image.dimensions(), (16_385, 2));
        assert_eq!((image.width, image.height), (2048, 1));

        let padded_width = dir.path().join("padded.jxl");
        padded_modern(&padded_width, include_bytes!("testdata/wide.jxl"));
        let padded = load_image(&padded_width).unwrap();
        assert_eq!(padded.dimensions(), image.dimensions());
        let last = crowbar_markup::PixelRect {
            x: 16_384,
            y: 1,
            width: 1,
            height: 1,
        };
        let detail = |image: LoadedImage| image.original.unwrap().region(last, (1, 1), &Arc::default()).unwrap();
        assert_eq!(detail(padded), detail(image));

        let fifo = dir.path().join("pipe.avif");
        assert_eq!(
            rustix::fs::mkfifoat(rustix::fs::CWD, &fifo, rustix::fs::Mode::from_raw_mode(0o600)),
            Ok(())
        );
        assert!(load_image(&fifo).unwrap_err().contains("regular files"));
        let link = dir.path().join("device.jxl");
        symlink("/dev/zero", &link).unwrap();
        assert!(load_image(&link).unwrap_err().contains("regular files"));
    }

    #[test]
    fn raster_formats_decode_through_the_same_bounded_path() {
        let dir = tempfile::tempdir().unwrap();
        let pixels = image::RgbImage::from_pixel(3, 2, image::Rgb([40, 80, 120]));
        for extension in ["jpg", "webp", "bmp", "tiff"] {
            let path = dir.path().join(format!("sample.{extension}"));
            pixels.save(&path).unwrap();
            let loaded = load_image(&path).unwrap();
            assert_eq!((loaded.width, loaded.height), (3, 2), "{extension}");
            assert_eq!(loaded.rgba.len(), 3 * 2 * 4);
        }
    }

    #[test]
    fn the_same_photo_keeps_its_camera_and_orientation_across_the_inline_threshold() {
        use image::ImageEncoder as _;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("portrait.jpg");
        let mut raw = b"II\x2a\x00\x08\x00\x00\x00\x02\x00".to_vec();
        for (tag, kind, count, value) in [(0x010fu16, 2u16, 6u32, 38u32), (0x0112, 3, 1, 6)] {
            raw.extend_from_slice(&tag.to_le_bytes());
            raw.extend_from_slice(&kind.to_le_bytes());
            raw.extend_from_slice(&count.to_le_bytes());
            raw.extend_from_slice(&value.to_le_bytes());
        }
        raw.extend_from_slice(&0u32.to_le_bytes());
        raw.extend_from_slice(b"Maker\0");
        let mut file = File::create(&path).unwrap();
        let pixels = image::RgbImage::from_fn(2304, 32, |x, y| {
            image::Rgb([if x < 1152 { 255 } else { 0 }, if y < 16 { 255 } else { 0 }, 30])
        });
        let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut file);
        encoder.set_exif_metadata(raw).unwrap();
        encoder.encode_image(&pixels).unwrap();
        let small = load_image(&path).unwrap();
        file.set_len(65 << 20).unwrap();
        let large = load_image(&path).unwrap();
        for photo in [&small, &large] {
            assert_eq!(photo.dimensions(), (32, 2304));
            assert!(
                photo
                    .metadata
                    .iter()
                    .any(|(k, v)| k == "Camera make" && v.contains("Maker")),
                "{:?}",
                photo.metadata
            );
        }
        let area = crowbar_markup::PixelRect {
            x: 0,
            y: 0,
            width: 32,
            height: 2304,
        };
        let native = large
            .original
            .unwrap()
            .region(area, (32, 2304), &Arc::default())
            .unwrap();
        for (x, y) in [(4, 4), (27, 4), (4, 2299), (27, 2299)] {
            let offset = ((y * 32 + x) * 4) as usize;
            let actual = native[(x, y)].0;
            assert!(
                actual
                    .iter()
                    .zip(&small.rgba[offset..])
                    .all(|(a, b)| a.abs_diff(*b) <= 3)
            );
        }
    }

    #[test]
    fn a_photo_time_follows_the_format_and_odd_text_stays_as_the_camera_wrote_it() {
        let shown = |format| taken("2026-12-19 15:05:09", format);
        assert_eq!(shown(TimeFormat::TwelveHour), "Dec 19, 2026 · 3:05:09 PM");
        assert_eq!(shown(TimeFormat::TwentyFourHour), "Dec 19, 2026 · 15:05:09");
        for odd in ["", "0000-00-00 00:00:00", "2026-12-19", "yesterday"] {
            assert_eq!(taken(odd, TimeFormat::TwelveHour), odd);
        }
    }

    #[test]
    fn exif_inspector_extracts_camera_and_ignores_malformed_metadata() {
        let mut raw = b"II\x2a\x00\x08\x00\x00\x00\x01\x00".to_vec();
        raw.extend_from_slice(&0x010fu16.to_le_bytes());
        raw.extend_from_slice(&2u16.to_le_bytes());
        raw.extend_from_slice(&6u32.to_le_bytes());
        raw.extend_from_slice(&26u32.to_le_bytes());
        raw.extend_from_slice(&0u32.to_le_bytes());
        raw.extend_from_slice(b"Maker\0");
        let mut metadata = Vec::new();
        append_exif(&raw, &mut metadata);
        assert_eq!(metadata[0].0, "Camera make");
        assert!(metadata[0].1.contains("Maker"));
        append_exif(b"invalid", &mut metadata);
        append_exif(&vec![0; MAX_EXIF_BYTES + 1], &mut metadata);
        assert_eq!(metadata.len(), 1);
    }

    #[test]
    fn large_vector_ignores_comments_and_renders_detail_at_the_native_offset() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vector.svg");
        let mut out = File::create(&path).unwrap();
        out.write_all(br#"<svg xmlns="http://www.w3.org/2000/svg" width="40000" height="5000"><!--"#)
            .unwrap();
        std::io::copy(&mut std::io::repeat(b'x').take(5 << 20), &mut out).unwrap();
        out.write_all(br##"--><rect x="39999" y="4999" width="1" height="1" fill="#ff1100"/></svg>"##)
            .unwrap();
        drop(out);
        let loaded = load_image(&path).unwrap();
        assert_eq!(loaded.dimensions(), (40_000, 5000));
        let source = loaded.original.unwrap();
        let rect = crowbar_markup::PixelRect {
            x: 39_998,
            y: 4998,
            width: 2,
            height: 2,
        };
        let detail = source.region(rect, (2, 2), &Arc::default()).unwrap();
        assert_eq!(detail[(0, 0)].0, [0; 4]);
        assert_eq!(detail[(1, 1)].0, [255, 17, 0, 255]);
        assert!(load_image_until(&path, Arc::new(AtomicBool::new(true))).is_err());
    }

    #[test]
    fn a_compressed_bitmap_reads_its_rows_even_when_the_file_has_large_trailing_padding() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("runs.bmp");
        let mut bytes = [0u8; 66];
        bytes[0..2].copy_from_slice(b"BM");
        for (at, value) in [
            (2, 66u32),
            (10, 62),
            (14, 40),
            (18, 3),
            (22, 1),
            (30, 1),
            (34, 4),
            (46, 2),
        ] {
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        bytes[26] = 1;
        bytes[28] = 8;
        bytes[58..].copy_from_slice(&[10, 20, 30, 0, 3, 1, 0, 1]);
        let mut file = File::create(&path).unwrap();
        file.write_all(&bytes).unwrap();
        for size in [66, (65 << 20) + 1] {
            file.set_len(size).unwrap();
            let image = load_image(&path).unwrap();
            assert_eq!(image.dimensions(), (3, 1));
            assert_eq!(image.rgba, [30, 20, 10, 255].repeat(3));
        }
    }

    #[test]
    fn a_large_uncompressed_bitmap_reads_rows_in_both_orders_without_loading_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("scan.bmp");
        let width = 40_001i32;
        let stride = (width as u32 * 3).next_multiple_of(4);
        for height in [-1000i32, 1000] {
            let mut header = [0u8; 54];
            let length = 54 + stride * height.unsigned_abs();
            header[..2].copy_from_slice(b"BM");
            header[2..6].copy_from_slice(&length.to_le_bytes());
            header[10..14].copy_from_slice(&54u32.to_le_bytes());
            header[14..18].copy_from_slice(&40u32.to_le_bytes());
            header[18..22].copy_from_slice(&width.to_le_bytes());
            header[22..26].copy_from_slice(&height.to_le_bytes());
            header[26..28].copy_from_slice(&1u16.to_le_bytes());
            header[28..30].copy_from_slice(&24u16.to_le_bytes());
            let mut file = File::create(&path).unwrap();
            file.write_all(&header).unwrap();
            file.set_len(length.into()).unwrap();
            let row = if height < 0 { 999 } else { 0 };
            file.seek(SeekFrom::Start(u64::from(54 + row * stride + 120_000)))
                .unwrap();
            file.write_all(&[22, 49, 250]).unwrap();
            let loaded = load_image(&path).unwrap();
            assert_eq!(loaded.dimensions(), (40_001, 1000));
            let rect = crowbar_markup::PixelRect {
                x: 39_999,
                y: 999,
                width: 2,
                height: 1,
            };
            let detail = loaded.original.unwrap().region(rect, (2, 1), &Arc::default()).unwrap();
            assert_eq!(detail[(0, 0)].0, [0, 0, 0, 255]);
            assert_eq!(detail[(1, 0)].0, [250, 49, 22, 255]);
            file.set_len(60).unwrap();
            assert!(load_image(&path).is_err());
        }
    }

    fn load_svg(bytes: &[u8]) -> Result<LoadedImage, String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("drawing.svg");
        fs::write(&path, bytes).unwrap();
        load_image(&path)
    }

    #[test]
    fn svg_is_bounded_and_does_not_read_image_references() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="2"><rect width="4" height="2" fill="#ff0000" fill-opacity="0.5"/></svg>"##;
        let loaded = load_svg(svg).unwrap();
        assert_eq!((loaded.width, loaded.height), (4, 2));
        assert_eq!(loaded.rgba[0], 255);
        assert!((127..=128).contains(&loaded.rgba[3]));
        assert!(
            load_svg(br#"<!DOCTYPE svg [<!ENTITY title "example">]><svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"/>"#)
                .unwrap_err()
                .contains("document type")
        );
        let large = load_svg(br#"<svg xmlns="http://www.w3.org/2000/svg" width="20000" height="20000"/>"#).unwrap();
        assert_eq!(large.dimensions(), (20_000, 20_000));
        assert_eq!((large.width, large.height), (2048, 2048));
        assert!(load_svg(br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><image href="/dev/zero" width="4" height="4"/></svg>"#).unwrap_err().contains("linked or embedded"));
    }

    #[test]
    fn svg_refuses_unbounded_intermediate_layers_before_rendering() {
        let cases = [
            r#"<defs><filter id="f" x="-100000" y="-100000" width="200000" height="200000" filterUnits="userSpaceOnUse"><feFlood flood-color="red"/></filter></defs><rect width="4" height="4" filter="url(#f)"/>"#,
            r#"<defs><mask id="m"><rect width="4" height="4" fill="white"/></mask></defs><rect width="4" height="4" mask="url(#m)"/>"#,
            r#"<defs><clipPath id="c"><rect width="4" height="4"/></clipPath></defs><rect width="4" height="4" clip-path="url(#c)"/>"#,
            r#"<g opacity="0.5"><rect width="4" height="4"/></g>"#,
            r#"<style>.faded { opacity: 0.5 }</style><g class="faded"><rect width="4" height="4"/></g>"#,
            r#"<defs><pattern id="p" patternUnits="userSpaceOnUse" width="100000" height="100000"><rect width="4" height="4"/></pattern></defs><rect width="4" height="4" fill="url(#p)"/>"#,
        ];
        for body in cases {
            let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4">{body}</svg>"#);
            assert!(load_svg(svg.as_bytes()).is_err(), "accepted {body}");
        }
    }

    #[test]
    fn svg_keeps_simple_vectors_gradients_and_bundled_text() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="40"><defs><linearGradient id="g"><stop stop-color="#ff0000"/><stop offset="1" stop-color="#0000ff"/></linearGradient></defs><path d="M0 0H20V20H0Z" fill="url(#g)"/><text x="22" y="24" font-size="16">Viewer</text></svg>"##;
        let loaded = load_svg(svg).unwrap();
        assert_eq!((loaded.width, loaded.height), (100, 40));
        assert!(loaded.rgba.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0));
        assert!(
            loaded
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .enumerate()
                .any(|(index, pixel)| index % 100 > 22 && pixel[3] > 0),
            "text must remain visible"
        );
    }

    #[test]
    fn panorama_fit_and_first_zoom_step_do_not_jump_to_one_percent() {
        let mut state = ViewState::default();
        state.fit((500_000, 6_000), (750., 620.));
        assert_eq!(state.displayed_dimensions((500_000, 6_000)).0, 750.);
        state.zoom_by(1.25);
        assert!((state.displayed_dimensions((500_000, 6_000)).0 - 937.5).abs() < 0.001);
    }

    #[test]
    fn zoom_fit_rotation_and_invalid_input_preserve_valid_geometry() {
        let mut state = ViewState::default();
        state.fit((800, 400), (200.0, 200.0));
        assert_eq!(state.displayed_dimensions((800, 400)), (200.0, 100.0));
        state.rotate_clockwise();
        assert_eq!(state.displayed_dimensions((800, 400)), (100.0, 200.0));
        state.actual_size();
        state.zoom_by(f32::INFINITY);
        state.zoom_by(-1.0);
        assert_eq!(state.zoom, 1.0);
        state.zoom_by(100.0);
        assert_eq!(state.zoom, 16.0);
        for _ in 0..3 {
            state.rotate_clockwise();
        }
        assert_eq!(state.quarter_turns, 0);
        for turns in 0..8u8 {
            let mut both = ViewState {
                zoom: 1.0,
                quarter_turns: turns % 4,
            };
            both.rotate_clockwise();
            both.rotate_counterclockwise();
            assert_eq!(both.quarter_turns, turns % 4);
            both.rotate_counterclockwise();
            assert_eq!(both.quarter_turns, (turns + 3) % 4);
        }
        state.fit((0, 400), (200.0, 200.0));
        assert_eq!(state.zoom, 16.0);
    }
}
