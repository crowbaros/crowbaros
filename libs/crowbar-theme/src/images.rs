// SPDX-License-Identifier: MIT
//! Person-side bounded image loading. Never used by the shell.
mod catalog;
use crate::wallpaper;
pub use catalog::CatalogImages;
use image::{ImageDecoder, ImageReader, RgbaImage};
use std::{io::Cursor, path::Path};

/// Maximum number of bytes in a source image before decoding.
pub const MAX_FILE: u64 = 64 * 1024 * 1024;

/// PNG, JPEG, WebP, GIF (first frame), BMP, and TIFF, with EXIF orientation.
/// Reject special files and bound compressed bytes, dimensions, and decoded memory.
pub fn load(path: &Path) -> Result<RgbaImage, String> {
    wallpaper_pixels(read(path)?)
}

/// Read one bounded source image for decoding or checking a staged selection.
pub fn read(path: &Path) -> Result<Vec<u8>, String> {
    crowbar_fs::read_regular_bounded(path, MAX_FILE).map_err(|e| match e {
        crowbar_fs::ReadError::NotFound(_) => "Image not found. Check the path or choose the image again.".to_string(),
        crowbar_fs::ReadError::PermissionDenied(_) => {
            "This image cannot be read. Choose a file you can open, then try again.".to_string()
        }
        crowbar_fs::ReadError::NotRegularFile => "Choose a regular image file of at most 64 MiB.".to_string(),
        crowbar_fs::ReadError::TooLarge { .. } => "Image exceeds 64 MiB.".to_string(),
        crowbar_fs::ReadError::Io(_) => {
            "Cannot open this image. Choose a readable image file, then try again.".to_string()
        }
    })
}

/// A single local filename with an extension that matches the picture's bytes.
pub fn picture_name(path: &Path, bytes: &[u8]) -> Result<String, String> {
    let format = image::guess_format(bytes).map_err(|_| "Choose a PNG, JPEG, WebP, GIF, BMP or TIFF image.")?;
    let extension = format.extensions_str().first().ok_or("Unsupported image format.")?;
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("picture");
    let name = format!("{stem}.{extension}");
    if crate::validate_filename(&name).is_ok() && !name.chars().any(char::is_control) {
        Ok(name)
    } else {
        Ok(format!("picture.{extension}"))
    }
}

/// Verify a wallpaper that the shell will load from its own assets.
pub fn validate(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() as u64 > MAX_FILE {
        return Err("Image exceeds 64 MiB.".into());
    }
    decode(bytes).map(drop)
}

/// Decode one local wallpaper thumbnail with the same input limits and orientation as the desktop.
pub fn thumbnail(bytes: Vec<u8>) -> Result<RgbaImage, String> {
    Ok(thumbnail_from_pixels(wallpaper_pixels(bytes)?))
}

/// Reduce a stored wallpaper to the same bounds as catalog thumbnails.
pub fn wallpaper_thumbnail(bytes: &[u8]) -> Result<RgbaImage, String> {
    let (info, pixels) = wallpaper::decode(bytes)?;
    let image = RgbaImage::from_raw(info.width, info.height, pixels.to_vec())
        .ok_or_else(|| "Invalid saved wallpaper dimensions.".to_owned())?;
    Ok(thumbnail_from_pixels(image))
}

/// Reduce a decoded wallpaper to the same bounds as a catalog preview.
pub fn thumbnail_from_pixels(image: RgbaImage) -> RgbaImage {
    thumbnail_of(&image::DynamicImage::ImageRgba8(image))
}

/// Reduce a shared catalog image without copying its full pixel buffer.
pub fn thumbnail_of(image: &image::DynamicImage) -> RgbaImage {
    image
        .thumbnail(image.width().min(384), image.height().min(216))
        .into_rgba8()
}

/// Decode a bounded source image and size it for the desktop.
pub fn wallpaper_pixels(bytes: Vec<u8>) -> Result<RgbaImage, String> {
    if bytes.len() as u64 > MAX_FILE {
        return Err("Image exceeds 64 MiB.".into());
    }
    let decoded = decode(bytes)?;
    let scale = (f64::from(wallpaper::MAX_EDGE) / f64::from(decoded.width().max(decoded.height())))
        .min((wallpaper::MAX_PIXELS as f64 / (f64::from(decoded.width()) * f64::from(decoded.height()))).sqrt())
        .min(1.0);
    Ok(decoded
        .resize_exact(
            (f64::from(decoded.width()) * scale).floor().max(1.0) as u32,
            (f64::from(decoded.height()) * scale).floor().max(1.0) as u32,
            image::imageops::FilterType::Triangle,
        )
        .into_rgba8())
}

pub(super) fn decode(bytes: impl AsRef<[u8]>) -> Result<image::DynamicImage, String> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(192 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|e| format!("Cannot decode image: {e}"))?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > 40_000_000 || decoder.total_bytes() > 192 * 1024 * 1024 {
        return Err("Image exceeds the 40 megapixel decode limit.".into());
    }
    let orientation = decoder.orientation().map_err(|e| e.to_string())?;
    let mut decoded = image::DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    decoded.apply_orientation(orientation);
    Ok(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Appearance, ThemeStore, extract};
    #[test]
    fn catalog_and_saved_thumbnails_agree_after_desktop_downsampling() {
        let source = RgbaImage::from_fn(5000, 40, |x, y| {
            image::Rgba([(x % 7 * 39) as u8, (y * 6) as u8, (x % 256) as u8, 255])
        });
        let mut encoded = Cursor::new(Vec::new());
        source.write_to(&mut encoded, image::ImageFormat::Png).unwrap();
        let bytes = encoded.into_inner();
        let preview = thumbnail(bytes.clone()).unwrap();
        let desktop = wallpaper_pixels(bytes).unwrap();
        assert_eq!(desktop.width(), wallpaper::MAX_EDGE);
        let record = wallpaper::encode(desktop.width(), desktop.height(), [4; 16], desktop.as_raw()).unwrap();
        let saved = wallpaper_thumbnail(&record).unwrap();
        assert_eq!(preview.dimensions(), saved.dimensions());
        assert!(preview == saved);
    }

    #[test]
    fn saved_wallpaper_thumbnails_preserve_aspect_and_require_valid_pixels() {
        for (width, height, expected) in [(1200, 600, (384, 192)), (600, 1200, (108, 216)), (3, 1, (3, 1))] {
            let pixels = [19, 81, 36, 255].repeat((width * height) as usize);
            let mut bytes = wallpaper::encode(width, height, [0x2e; 16], &pixels).unwrap();
            let small = wallpaper_thumbnail(&bytes).unwrap();
            assert_eq!(small.dimensions(), expected);
            assert_eq!(small.get_pixel(0, 0).0, [19, 81, 36, 255]);
            bytes.pop();
            assert!(wallpaper_thumbnail(&bytes).is_err());
        }
    }

    #[test]
    fn images_load_for_extraction_and_refuse_what_is_not_a_readable_image() {
        let root = std::env::temp_dir().join(format!(
            "theme-images-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let first = root.join("first.png");
        let second = root.join("second.png");
        RgbaImage::from_pixel(4, 3, image::Rgba([10, 100, 200, 255]))
            .save(&first)
            .unwrap();
        RgbaImage::from_pixel(3, 4, image::Rgba([200, 100, 10, 255]))
            .save(&second)
            .unwrap();
        let store = ThemeStore::new(root.join("config/crowbaros"), root.join("system"));
        let pixels = load(&first).unwrap();
        let colors =
            extract::palette_from_accent(extract::dominant_colors(pixels.as_raw()).unwrap()[0], Appearance::Dark);
        store
            .save_custom_theme("Fixture", colors, Appearance::Dark, &[first, second])
            .unwrap();
        let broken = root.join("broken.png");
        std::fs::write(&broken, b"not an image").unwrap();
        assert!(load(&broken).is_err());
        let missing = load(&root.join("missing.png")).unwrap_err();
        assert!(missing.contains("Check the path"));
        assert!(missing.contains("choose the image again"));
        assert!(!missing.contains("os error"));
        assert!(load(Path::new("/dev/null")).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
