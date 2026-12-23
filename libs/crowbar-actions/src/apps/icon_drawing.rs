// SPDX-License-Identifier: MIT

use crowbar_protocol::launcher::ICON_EDGE;
use resvg::{tiny_skia, usvg};
use std::io;

/// The largest PNG icon decoded, on either side, in pixels.
pub const MAX_ICON_SOURCE_EDGE: u32 = 1024;

/// Draws a PNG, or an SVG when the flag says so, into a square
/// [`ICON_EDGE`] pixels on a side, centred, keeping its shape, as straight
/// RGBA. A compressed SVG is refused, and nothing an SVG links to is read.
pub fn draw_icon(bytes: &[u8], svg: bool) -> Option<Vec<u8>> {
    if svg { draw_svg(bytes) } else { draw_png(bytes) }
}

fn draw_png(bytes: &[u8]) -> Option<Vec<u8>> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    let mut reader = image::ImageReader::with_format(io::Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_ICON_SOURCE_EDGE);
    limits.max_image_height = Some(MAX_ICON_SOURCE_EDGE);
    limits.max_alloc = Some(32 << 20);
    reader.limits(limits);
    let source = reader.decode().ok()?.into_rgba8();
    let (width, height) = source.dimensions();
    let scale = ICON_EDGE as f32 / width.max(height) as f32;
    let (w, h) = (
        ((width as f32 * scale).round() as u32).clamp(1, ICON_EDGE),
        ((height as f32 * scale).round() as u32).clamp(1, ICON_EDGE),
    );
    let scaled = image::imageops::resize(&source, w, h, image::imageops::FilterType::Lanczos3);
    let mut square = image::RgbaImage::new(ICON_EDGE, ICON_EDGE);
    image::imageops::overlay(
        &mut square,
        &scaled,
        i64::from((ICON_EDGE - w) / 2),
        i64::from((ICON_EDGE - h) / 2),
    );
    Some(square.into_raw())
}

fn draw_svg(bytes: &[u8]) -> Option<Vec<u8>> {
    // Text only, so no compressed SVG unpacks to more than was read.
    let text = std::str::from_utf8(bytes).ok()?;
    let options = usvg::Options {
        resources_dir: None,
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(text, &options).ok()?;
    let size = tree.size();
    let scale = ICON_EDGE as f32 / size.width().max(size.height());
    let offset = |side: f32| (ICON_EDGE as f32 - side * scale) / 2.;
    let mut pixmap = tiny_skia::Pixmap::new(ICON_EDGE, ICON_EDGE)?;
    let transform =
        tiny_skia::Transform::from_scale(scale, scale).post_translate(offset(size.width()), offset(size.height()));
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Some(
        pixmap
            .pixels()
            .iter()
            .flat_map(|pixel| {
                let c = pixel.demultiply();
                [c.red(), c.green(), c.blue(), c.alpha()]
            })
            .collect(),
    )
}
