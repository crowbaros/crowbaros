//! Capture frame cropping, pixel conversion, downscaling, and budgeted PNG/JPEG encoding.

use super::capture_session::{EncodedCapture, LogicalCrop, RawFrame};
use crate::fulcrum::{downscale_rgba_if_needed, encode_base64, encode_png_with};
use fulcrum_wire::protocol::wayland::wl_shm;

/// Longest edge of an encoded capture sent to a Model (pixels).
pub(crate) const MAX_CAPTURE_EDGE: u32 = 1920;
/// Lossless PNG byte budget (512 KiB). Captures at or below this size are
/// always sent as lossless PNG; captures still over this budget after balanced
/// PNG compression are sent as lossy JPEG (ADR 0047, #538).
pub(crate) const CAPTURE_LOSSLESS_BUDGET_BYTES: usize = 512 * 1024;
/// Lossy JPEG quality (0-100) used when a capture exceeds [`CAPTURE_LOSSLESS_BUDGET_BYTES`].
pub(crate) const CAPTURE_JPEG_QUALITY: u8 = 80;
/// Maximum encoded image byte size accepted for a capture (6 MiB).
pub(crate) const MAX_CAPTURE_IMAGE_BYTES: usize = 6 * 1024 * 1024;

/// Converts a raw Wayland SHM capture frame (`ARGB8888` premultiplied or
/// `XRGB8888`) into straight `RGBA8`, optionally crops a logical `zoom` region
/// at native resolution, proportionally downscales to at most
/// [`MAX_CAPTURE_EDGE`] (1920px) on the longest edge, strips the alpha channel
/// when every pixel is opaque, encodes lossless PNG up to
/// [`CAPTURE_LOSSLESS_BUDGET_BYTES`] (512 KiB), and falls back to lossy JPEG
/// (quality 80) only when still above the budget.
pub(crate) fn encode_capture_frame(frame: &RawFrame, crop: Option<LogicalCrop>) -> Result<EncodedCapture, String> {
    encode_capture_frame_with_budget(frame, crop, CAPTURE_LOSSLESS_BUDGET_BYTES)
}

/// Same as [`encode_capture_frame`] with an explicit lossless PNG byte budget
/// (used by tests to exercise both sides of the budget deterministically).
pub(crate) fn encode_capture_frame_with_budget(
    frame: &RawFrame,
    crop: Option<LogicalCrop>,
    budget_bytes: usize,
) -> Result<EncodedCapture, String> {
    let expected = (frame.width as usize)
        .checked_mul(frame.height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| "Capture dimensions overflow".to_string())?;
    if frame.width == 0 || frame.height == 0 || frame.pixels.len() < expected {
        return Err("Capture frame buffer is incomplete".to_string());
    }

    let (crop_x, crop_y, crop_w, crop_h) = if let Some(c) = crop {
        if c.x < 0
            || c.y < 0
            || c.width <= 0
            || c.height <= 0
            || c.logical_width == 0
            || c.logical_height == 0
            || i64::from(c.x) + i64::from(c.width) > i64::from(c.logical_width)
            || i64::from(c.y) + i64::from(c.height) > i64::from(c.logical_height)
        {
            return Err("Requested zoom region is outside the window bounds.".to_string());
        }
        let sx = f64::from(frame.width) / f64::from(c.logical_width);
        let sy = f64::from(frame.height) / f64::from(c.logical_height);
        let x0 = ((f64::from(c.x) * sx).floor() as u32).min(frame.width.saturating_sub(1));
        let y0 = ((f64::from(c.y) * sy).floor() as u32).min(frame.height.saturating_sub(1));
        let x1 = (((i64::from(c.x) + i64::from(c.width)) as f64 * sx).ceil() as u32)
            .clamp(x0.saturating_add(1), frame.width);
        let y1 = (((i64::from(c.y) + i64::from(c.height)) as f64 * sy).ceil() as u32)
            .clamp(y0.saturating_add(1), frame.height);
        (x0, y0, x1 - x0, y1 - y0)
    } else {
        (0, 0, frame.width, frame.height)
    };

    let is_xrgb = frame.format == wl_shm::format::XRGB8888;
    let src_stride = frame.width as usize * 4;
    let mut rgba = Vec::with_capacity((crop_w as usize) * (crop_h as usize) * 4);
    for row in crop_y..crop_y + crop_h {
        let row_start = row as usize * src_stride + crop_x as usize * 4;
        let row_slice = &frame.pixels[row_start..row_start + crop_w as usize * 4];
        for px in row_slice.as_chunks::<4>().0 {
            let b = px[0];
            let g = px[1];
            let r = px[2];
            if is_xrgb {
                rgba.extend_from_slice(&[r, g, b, 255]);
            } else {
                let a = px[3];
                if a == 255 {
                    rgba.extend_from_slice(&[r, g, b, 255]);
                } else if a == 0 {
                    rgba.extend_from_slice(&[0, 0, 0, 0]);
                } else {
                    let a32 = u32::from(a);
                    let half = a32 / 2;
                    let ur = ((u32::from(r) * 255 + half) / a32).min(255) as u8;
                    let ug = ((u32::from(g) * 255 + half) / a32).min(255) as u8;
                    let ub = ((u32::from(b) * 255 + half) / a32).min(255) as u8;
                    rgba.extend_from_slice(&[ur, ug, ub, a]);
                }
            }
        }
    }

    let (out_w, out_h, out_rgba) = downscale_rgba_if_needed(crop_w, crop_h, rgba, MAX_CAPTURE_EDGE);
    let (mime, image_bytes) = encode_image_budgeted(out_w, out_h, &out_rgba, budget_bytes)?;
    let bytes = image_bytes.len();
    let data_base64 = encode_base64(&image_bytes);
    Ok(EncodedCapture {
        width: out_w,
        height: out_h,
        mime: mime.to_string(),
        bytes,
        data_base64,
    })
}

fn pack_opaque_rgb(rgba: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity((rgba.len() / 4) * 3);
    for px in rgba.as_chunks::<4>().0 {
        rgb.extend_from_slice(&px[0..3]);
    }
    rgb
}

/// Flattens straight RGBA onto CrowbarOS's dark canvas (`#080d12`) for lossy
/// JPEG fallback when a transparent capture exceeds the lossless budget.
fn flatten_rgba_to_rgb(rgba: &[u8]) -> Vec<u8> {
    const BG_R: u32 = 0x08;
    const BG_G: u32 = 0x0d;
    const BG_B: u32 = 0x12;
    let mut rgb = Vec::with_capacity((rgba.len() / 4) * 3);
    for px in rgba.as_chunks::<4>().0 {
        let a = u32::from(px[3]);
        if a == 255 {
            rgb.extend_from_slice(&px[0..3]);
        } else if a == 0 {
            rgb.extend_from_slice(&[BG_R as u8, BG_G as u8, BG_B as u8]);
        } else {
            let inv = 255 - a;
            let r = ((u32::from(px[0]) * a + BG_R * inv + 127) / 255) as u8;
            let g = ((u32::from(px[1]) * a + BG_G * inv + 127) / 255) as u8;
            let b = ((u32::from(px[2]) * a + BG_B * inv + 127) / 255) as u8;
            rgb.extend_from_slice(&[r, g, b]);
        }
    }
    rgb
}

fn encode_jpeg(width: u32, height: u32, rgb: &[u8], quality: u8) -> Result<Vec<u8>, String> {
    let w = u16::try_from(width).map_err(|_| format!("Capture width {width} exceeds JPEG limit"))?;
    let h = u16::try_from(height).map_err(|_| format!("Capture height {height} exceeds JPEG limit"))?;
    let mut out = Vec::new();
    let mut encoder = jpeg_encoder::Encoder::new(&mut out, quality);
    encoder.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_2_0);
    encoder
        .encode(rgb, w, h, jpeg_encoder::ColorType::Rgb)
        .map_err(|e| format!("JPEG image encoding failed: {e}"))?;
    Ok(out)
}

/// Encodes `rgba` as lossless PNG (3-channel RGB when every pixel is opaque,
/// 4-channel RGBA when any pixel has alpha < 255), trying balanced adaptive
/// PNG compression if fast PNG exceeds `budget_bytes`, and switching to lossy
/// JPEG (`image/jpeg`, quality 80) only when lossless PNG still exceeds
/// `budget_bytes`.
fn encode_image_budgeted(
    width: u32,
    height: u32,
    rgba: &[u8],
    budget_bytes: usize,
) -> Result<(&'static str, Vec<u8>), String> {
    let is_opaque = rgba.as_chunks::<4>().0.iter().all(|px| px[3] == 255);
    let rgb_owned;
    let (color, png_pixels): (png::ColorType, &[u8]) = if is_opaque {
        rgb_owned = pack_opaque_rgb(rgba);
        (png::ColorType::Rgb, &rgb_owned)
    } else {
        rgb_owned = Vec::new();
        (png::ColorType::Rgba, rgba)
    };

    let mut png_bytes = encode_png_with(
        width,
        height,
        png_pixels,
        color,
        png::Compression::Fast,
        Some(png::Filter::Sub),
    )?;
    if png_bytes.len() > budget_bytes {
        let balanced = encode_png_with(
            width,
            height,
            png_pixels,
            color,
            png::Compression::Balanced,
            Some(png::Filter::Adaptive),
        )?;
        if balanced.len() < png_bytes.len() {
            png_bytes = balanced;
        }
    }

    if png_bytes.len() <= budget_bytes {
        if png_bytes.len() > MAX_CAPTURE_IMAGE_BYTES {
            return Err(format!(
                "Encoded capture PNG exceeds {} byte limit ({} bytes).",
                MAX_CAPTURE_IMAGE_BYTES,
                png_bytes.len()
            ));
        }
        return Ok(("image/png", png_bytes));
    }

    let jpeg_rgb = if is_opaque {
        rgb_owned
    } else {
        flatten_rgba_to_rgb(rgba)
    };
    let jpeg_bytes = encode_jpeg(width, height, &jpeg_rgb, CAPTURE_JPEG_QUALITY)?;
    if jpeg_bytes.len() >= png_bytes.len() && png_bytes.len() <= MAX_CAPTURE_IMAGE_BYTES {
        return Ok(("image/png", png_bytes));
    }
    if jpeg_bytes.len() > MAX_CAPTURE_IMAGE_BYTES {
        return Err(format!(
            "Encoded capture JPEG exceeds {} byte limit ({} bytes).",
            MAX_CAPTURE_IMAGE_BYTES,
            jpeg_bytes.len()
        ));
    }
    Ok(("image/jpeg", jpeg_bytes))
}
