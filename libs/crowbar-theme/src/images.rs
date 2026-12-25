// SPDX-License-Identifier: MIT
//! Person-side bounded image loading. Never used by the shell.
mod catalog;
use crate::wallpaper;
pub use catalog::CatalogImages;
use image::{DynamicImage, ImageBuffer, ImageDecoder, ImageReader, Rgba, RgbaImage, imageops, metadata::Orientation};
use std::{io::Cursor, path::Path};

/// Maximum number of bytes in a source image before decoding.
pub const MAX_FILE: u64 = 64 * 1024 * 1024;

/// Longest filename a picture is kept under, in bytes. It leaves room for what the Trash adds.
pub const MAX_NAME: usize = 240;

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
    let name = fitted_name(stem, &format!(".{extension}"));
    if crate::validate_filename(&name).is_ok() && !name.chars().any(char::is_control) {
        Ok(name)
    } else {
        Ok(format!("picture.{extension}"))
    }
}

/// Join a name and its ending, with the name cut where the whole would be longer than
/// [`MAX_NAME`].
pub fn fitted_name(stem: &str, ending: &str) -> String {
    let room = MAX_NAME.saturating_sub(ending.len());
    if stem.len() <= room {
        return format!("{stem}{ending}");
    }
    let cut = stem[..stem.floor_char_boundary(room)].trim_end_matches(['.', ' ']);
    format!("{cut}{ending}")
}

/// Verify a wallpaper that the shell will load from its own assets.
pub fn validate(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() as u64 > MAX_FILE {
        return Err("Image exceeds 64 MiB.".into());
    }
    decode(bytes).map(drop)
}

/// The width and height of a source image as it is shown, or of the picture that stored pixels
/// were made from. No pixels are decoded.
pub fn size(bytes: &[u8]) -> Result<(u32, u32), String> {
    if let Ok((info, _)) = wallpaper::decode(bytes) {
        return Ok(info.own_size());
    }
    let (decoder, orientation) = open(bytes)?;
    let (width, height) = decoder.dimensions();
    Ok(if is_turned(orientation) {
        (height, width)
    } else {
        (width, height)
    })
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
    thumbnail_of(&DynamicImage::ImageRgba8(image))
}

/// Reduce a shared catalog image without copying its full pixel buffer.
pub fn thumbnail_of(image: &DynamicImage) -> RgbaImage {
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
            imageops::FilterType::Triangle,
        )
        .into_rgba8())
}

/// Decode a source image or stored wallpaper and shrink it, keeping its shape, until it
/// just covers `width` by `height`. It never grows, and no edge exceeds twice `width`.
///
/// `admit` receives the size of the decoded pixels in bytes before they are allocated.
/// What it returns is dropped once they are gone.
pub fn cover<G>(bytes: &[u8], width: u32, height: u32, admit: impl FnOnce(u64) -> G) -> Result<RgbaImage, String> {
    if let Ok((info, pixels)) = wallpaper::decode(bytes) {
        let stored = ImageBuffer::<Rgba<u8>, _>::from_raw(info.width, info.height, pixels)
            .ok_or_else(|| "Invalid saved wallpaper dimensions.".to_owned())?;
        let (width, height) = covering((info.width, info.height), (width, height));
        return Ok(imageops::thumbnail(&stored, width, height));
    }
    let (decoder, orientation) = open(bytes)?;
    let turned = is_turned(orientation);
    let _admitted = admit(decoder.total_bytes());
    let turn = |(across, down)| if turned { (down, across) } else { (across, down) };
    let (across, down) = turn(covering(turn(decoder.dimensions()), (width, height)));
    let decoded = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    let mut small = decoded.thumbnail_exact(across, down);
    small.apply_orientation(orientation);
    Ok(small.into_rgba8())
}

fn covering((width, height): (u32, u32), (across, down): (u32, u32)) -> (u32, u32) {
    let [w, h, across, down] = [width, height, across, down].map(u64::from);
    let (mut fit_w, mut fit_h) = if w <= across || h <= down {
        (w, h)
    } else if w * down <= h * across {
        (across, (h * across).div_ceil(w))
    } else {
        ((w * down).div_ceil(h), down)
    };
    let (longest, limit) = (fit_w.max(fit_h), across * 2);
    if longest > limit {
        fit_w = (fit_w * limit / longest).max(1);
        fit_h = (fit_h * limit / longest).max(1);
    }
    (fit_w as u32, fit_h as u32)
}

pub(super) fn decode(bytes: impl AsRef<[u8]>) -> Result<DynamicImage, String> {
    let (decoder, orientation) = open(bytes.as_ref())?;
    let mut decoded = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    decoded.apply_orientation(orientation);
    Ok(decoded)
}

fn is_turned(orientation: Orientation) -> bool {
    matches!(
        orientation,
        Orientation::Rotate90 | Orientation::Rotate270 | Orientation::Rotate90FlipH | Orientation::Rotate270FlipH
    )
}

fn open(bytes: &[u8]) -> Result<(impl ImageDecoder, Orientation), String> {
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
    Ok((decoder, orientation))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Appearance, ThemeStore, extract};
    use proptest::prelude::*;
    proptest! {
        #[test]
        fn a_small_picture_covers_its_card_without_growing(
            (width, height) in (1_u32..=16384, 1_u32..=16384),
            card in prop_oneof![Just((384_u32, 216_u32)), Just((768, 432))],
        ) {
            let (w, h) = covering((width, height), card);
            let longest = card.0 * 2;
            prop_assert!((1..=width).contains(&w) && (1..=height).contains(&h));
            prop_assert!(w.max(h) <= longest);
            let covers = w >= card.0.min(width) && h >= card.1.min(height);
            prop_assert!(covers || w.max(h) == longest);
            let exact = f64::from(width) / f64::from(height);
            let least = (f64::from(w) - 1.0) / (f64::from(h) + 1.0);
            let most = (f64::from(w) + 1.0) / (f64::from(h) - 1.0).max(f64::EPSILON);
            prop_assert!((least..=most).contains(&exact));
        }
    }

    proptest! {
        #[test]
        fn a_name_of_any_length_is_kept_in_a_filename_that_the_trash_can_take(
            stem in "[a-zA-Z0-9 é漢🦀_-][a-zA-Z0-9 é漢🦀._-]{0,300}",
            number in 2_u32..=9999,
        ) {
            let ending = format!("-{number}.jpeg");
            let name = fitted_name(&stem, &ending);
            prop_assert!(name.len() <= MAX_NAME);
            let kept = name.strip_suffix(&ending).unwrap();
            prop_assert!(stem.starts_with(kept));
            prop_assert_eq!(kept == stem, stem.len() + ending.len() <= MAX_NAME);
            prop_assert!(kept == stem || !kept.ends_with(['.', ' ']));
            let png = [&b"\x89PNG\r\n\x1a\n"[..], &[0; 8]].concat();
            let picked = picture_name(Path::new(&format!("{stem}.jpg")), &png).unwrap();
            prop_assert!(crate::validate_filename(&picked).is_ok() && picked.len() <= MAX_NAME);
            if !stem.contains("..") && !stem.ends_with('.') {
                prop_assert!(stem.starts_with(picked.strip_suffix(".png").unwrap()), "{}", picked);
            }
        }
    }

    #[test]
    fn a_turned_photo_is_covered_upright_and_admitted_before_it_is_decoded() {
        use image::{ImageEncoder, codecs::jpeg::JpegEncoder};
        let photo = image::RgbImage::from_fn(900, 600, |x, _| image::Rgb([if x < 450 { 250 } else { 5 }; 3]));
        let mut bytes = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut bytes, 95);
        let turned_right = [
            b"II*\0\x08\0\0\0\x01\0".as_slice(),
            &[0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0],
            &[0; 4],
        ];
        encoder.set_exif_metadata(turned_right.concat()).unwrap();
        encoder
            .write_image(photo.as_raw(), 900, 600, image::ExtendedColorType::Rgb8)
            .unwrap();
        let mut admitted = 0;
        let small = cover(&bytes, 384, 216, |size| admitted = size).unwrap();
        assert_eq!(small.dimensions(), (384, 576));
        assert_eq!(size(&bytes).unwrap(), (600, 900));
        assert_eq!(admitted, 900 * 600 * 3);
        assert!(small.get_pixel(190, 20).0[0] > 230 && small.get_pixel(190, 550).0[0] < 30);
    }

    #[test]
    fn stored_pixels_and_their_source_shrink_alike() {
        let source = RgbaImage::from_fn(900, 500, |x, y| image::Rgba([(x % 251) as u8, (y % 241) as u8, 9, 200]));
        let mut encoded = Cursor::new(Vec::new());
        source.write_to(&mut encoded, image::ImageFormat::Png).unwrap();
        let stored = wallpaper::encode(900, 500, [4; 16], source.as_raw()).unwrap();
        let small = cover(&stored, 384, 216, |_| ()).unwrap();
        assert_eq!(small.dimensions(), (389, 216));
        assert!(small == cover(encoded.get_ref(), 384, 216, |_| ()).unwrap());
        assert!(cover(&stored[..stored.len() - 1], 384, 216, |_| ()).is_err());
    }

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
