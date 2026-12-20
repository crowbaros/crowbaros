// SPDX-License-Identifier: MIT
use super::*;
use crowbar_fs::{ensure_dir, refuse_symlink_ancestors};
use image::{Rgba, imageops};
use std::{
    fs,
    io::Read,
    os::unix::fs::{MetadataExt, PermissionsExt},
};

const MAX_LIBRARY: usize = 32;
const EDGE: u32 = 1536;
const MAX_PIXELS: u32 = 512 * 1024;
const MAX_BYTES: u64 = 4 * 1024 * 1024;
const INVALID: &str = "Choose a transparent PNG or a clear photo of ink on white paper.";

pub(super) fn directory() -> Result<PathBuf, String> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::home_dir()
                .filter(|p| p.is_absolute())
                .map(|p| p.join(".local/share"))
        })
        .map(|p| p.join(crowbar_actions::viewer::VIEWER_PROGRAM).join("signatures"))
        .ok_or_else(|| "Cannot locate the signature library.".into())
}

fn private(dir: &Path) -> Result<(), String> {
    refuse_symlink_ancestors(dir)
        .and_then(|()| ensure_dir(dir, 0o700))
        .and_then(|()| fs::set_permissions(dir, fs::Permissions::from_mode(0o700)))
        .map_err(|e| format!("Cannot secure the signature library. {e}"))
}

fn private_png(meta: &fs::Metadata) -> bool {
    meta.is_file() && meta.mode() & 0o077 == 0 && meta.nlink() == 1 && meta.len() <= MAX_BYTES
}

pub(super) fn entries(dir: &Path) -> Result<Vec<PathBuf>, String> {
    if !dir.try_exists().map_err(|e| e.to_string())? {
        return Ok(Vec::new());
    }
    private(dir)?;
    let mut list = Vec::new();
    for (i, entry) in fs::read_dir(dir).map_err(|e| e.to_string())?.enumerate() {
        if i >= 256 {
            return Err("Too many files in the signature folder.".into());
        }
        let entry = entry.map_err(|e| e.to_string())?;
        if entry.path().extension().is_some_and(|e| e.eq_ignore_ascii_case("png"))
            && entry.metadata().is_ok_and(|meta| private_png(&meta))
        {
            list.push(entry.path());
        }
    }
    list.sort();
    list.truncate(MAX_LIBRARY);
    Ok(list)
}

pub(super) fn save(dir: &Path, image: &RgbaImage) -> Result<PathBuf, String> {
    private(dir)?;
    if entries(dir)?.len() >= MAX_LIBRARY {
        return Err("Remove a signature before adding another.".into());
    }
    let mut file = tempfile::Builder::new()
        .prefix("ink-")
        .suffix(".png")
        .tempfile_in(dir)
        .map_err(|e| e.to_string())?;
    image
        .write_to(&mut file, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    file.as_file().sync_all().map_err(|e| e.to_string())?;
    file.keep().map(|(_, path)| path).map_err(|e| e.error.to_string())
}

pub(super) fn load(path: &Path) -> Result<Arc<Signature>, String> {
    let dir = path.parent().ok_or(INVALID)?;
    private(dir)?;
    let (file, meta) =
        crowbar_fs::open_regular_beneath_nofollow(dir, Path::new(path.file_name().ok_or(INVALID)?), Some(MAX_BYTES))
            .map_err(|e| e.to_string())?;
    if !private_png(&meta) {
        return Err("Choose a private signature PNG.".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES || !matches!(image::guess_format(&bytes), Ok(image::ImageFormat::Png)) {
        return Err(INVALID.into());
    }
    let (width, height) = image_document::header_dimensions(&bytes)?;
    if width > EDGE || height > EDGE || width * height > MAX_PIXELS {
        return Err(INVALID.into());
    }
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_BYTES * 4);
    reader.limits(limits);
    let mut pixels = reader.decode().map_err(|e| e.to_string())?.into_rgba8();
    clear_hidden(&mut pixels);
    Signature::new(pixels)
}

fn clear_hidden(pixels: &mut RgbaImage) {
    for pixel in pixels.pixels_mut() {
        if pixel[3] == 0 {
            *pixel = Rgba([0; 4]);
        }
    }
}

pub(super) fn import(path: &Path) -> Result<RgbaImage, String> {
    if path.extension().is_some_and(|s| s.eq_ignore_ascii_case("svg")) {
        return Err(INVALID.into());
    }
    let photo = image_document::load_image(path)?;
    let mut pixels = RgbaImage::from_raw(photo.width, photo.height, photo.rgba).ok_or(INVALID)?;
    clear_hidden(&mut pixels);
    let scale = (f64::from(EDGE) / f64::from(photo.width.max(photo.height)))
        .min((f64::from(MAX_PIXELS) / f64::from(photo.width * photo.height)).sqrt());
    if scale < 1. {
        pixels = imageops::resize(
            &pixels,
            (f64::from(photo.width) * scale).floor().max(1.) as u32,
            (f64::from(photo.height) * scale).floor().max(1.) as u32,
            imageops::FilterType::Triangle,
        );
    }
    Ok(pixels)
}

pub(super) fn prepare(photo: &RgbaImage, threshold: u8) -> Result<Arc<Signature>, String> {
    let mut output = photo.clone();
    let mut bounds = None::<(u32, u32, u32, u32)>;
    for (x, y, pixel) in output.enumerate_pixels_mut() {
        let [r, g, b, a] = pixel.0;
        if threshold != 0 {
            let luma = (u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114) / 1000;
            let alpha = u16::from(threshold.saturating_sub(luma as u8)) * u16::from(a) / u16::from(threshold);
            *pixel = Rgba([0, 0, 0, alpha as u8]);
        }
        if pixel[3] != 0 {
            bounds = Some(match bounds {
                Some((l, t, r, b)) => (l.min(x), t.min(y), r.max(x), b.max(y)),
                None => (x, y, x, y),
            });
        }
    }
    let (l, t, r, b) = bounds.ok_or(if threshold == 0 {
        "This image is fully transparent. Choose another signature."
    } else {
        "No ink found. Raise the paper threshold or choose another image."
    })?;
    Signature::new(imageops::crop_imm(&output, l, t, r - l + 1, b - t + 1).to_image())
}
