// SPDX-License-Identifier: MIT

use crowbar_protocol::launcher::ICON_EDGE;
use resvg::{tiny_skia, usvg};
use std::io;

/// The largest PNG icon decoded, on either side, in pixels.
pub const MAX_ICON_SOURCE_EDGE: u32 = 1024;
/// The sizes an icon is drawn at, in pixels on a side.
pub const DRAWN_EDGES: std::ops::RangeInclusive<u32> = 16..=256;

/// Draws a PNG, or an SVG when the flag says so, into a square
/// [`ICON_EDGE`] pixels on a side, centred, keeping its shape, as straight
/// RGBA. A compressed SVG is refused, and nothing an SVG links to is read.
pub fn draw_icon(bytes: &[u8], svg: bool) -> Option<Vec<u8>> {
    draw_icon_at(bytes, svg, ICON_EDGE)
}

/// Draws as [`draw_icon`] does, into a square `edge` pixels on a side. None
/// for an edge outside [`DRAWN_EDGES`].
pub fn draw_icon_at(bytes: &[u8], svg: bool, edge: u32) -> Option<Vec<u8>> {
    if !DRAWN_EDGES.contains(&edge) {
        return None;
    }
    if svg {
        draw_svg(bytes, edge)
    } else {
        draw_png(bytes, edge)
    }
}

/// Whether an SVG is made of nothing but shapes, plain and gradient colours,
/// and one outline to clip them to, few enough that drawing it takes little
/// time and memory. What reuses other parts of a drawing, as `use`, `mask` and
/// `pattern` do, can make a small file cost more than a machine has. Ask this
/// of an SVG from a place nobody vouches for before it is drawn.
pub fn is_plain_svg(bytes: &[u8]) -> bool {
    const MOST_ELEMENTS: usize = 1000;
    let Some(drawing) = std::str::from_utf8(bytes)
        .ok()
        .and_then(|text| usvg::roxmltree::Document::parse(text).ok())
    else {
        return false;
    };
    let (mut elements, mut outlines) = (0, 0);
    drawing
        .descendants()
        .filter(usvg::roxmltree::Node::is_element)
        .all(|element| {
            elements += 1;
            let is_known = match element.tag_name().name() {
                "svg" => element == drawing.root_element(),
                "clipPath" => {
                    outlines += 1;
                    outlines == 1
                }
                "g" | "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" | "defs"
                | "linearGradient" | "radialGradient" | "stop" | "style" | "title" | "desc" | "metadata" => true,
                _ => false,
            };
            is_known && elements <= MOST_ELEMENTS
        })
}

fn draw_png(bytes: &[u8], edge: u32) -> Option<Vec<u8>> {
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
    let scale = edge as f32 / width.max(height) as f32;
    let (w, h) = (
        ((width as f32 * scale).round() as u32).clamp(1, edge),
        ((height as f32 * scale).round() as u32).clamp(1, edge),
    );
    let scaled = image::imageops::resize(&source, w, h, image::imageops::FilterType::Lanczos3);
    let mut square = image::RgbaImage::new(edge, edge);
    image::imageops::overlay(
        &mut square,
        &scaled,
        i64::from((edge - w) / 2),
        i64::from((edge - h) / 2),
    );
    Some(square.into_raw())
}

fn draw_svg(bytes: &[u8], edge: u32) -> Option<Vec<u8>> {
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
    let scale = edge as f32 / size.width().max(size.height());
    let offset = |side: f32| (edge as f32 - side * scale) / 2.;
    let mut pixmap = tiny_skia::Pixmap::new(edge, edge)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn svg(inside: &str) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:x="http://www.w3.org/1999/xlink" width="8" height="8">{inside}</svg>"#
        )
    }

    #[test]
    fn a_plain_svg_reuses_no_part_of_itself_and_is_short() {
        let shape = r#"<path d="M0 0h8v8H0z" fill="url(#a)"/>"#;
        let gradient = r##"<defs><linearGradient id="a"><stop stop-color="#f00"/></linearGradient></defs>"##;
        let outline = r#"<clipPath id="c"><rect width="8" height="8"/></clipPath>"#;
        for plain in [
            shape.to_string(),
            format!("<style>.a{{fill:red}}</style>{gradient}<g clip-path=\"url(#c)\">{shape}</g>{outline}"),
            shape.repeat(999),
        ] {
            assert!(is_plain_svg(svg(&plain).as_bytes()), "{plain:.120}");
        }
        let doubled: String = (1..24)
            .map(|n| {
                format!(
                    r##"<g id="g{n}"><use x:href="#g{0}"/><use x:href="#g{0}"/></g>"##,
                    n - 1
                )
            })
            .collect();
        for refused in [
            format!(r#"<g id="g0">{shape}</g>{doubled}"#),
            format!("<mask>{shape}</mask>"),
            format!("<pattern>{shape}</pattern>"),
            format!("<filter/>{shape}"),
            r#"<x:use/>"#.into(),
            r#"<image x:href="/etc/passwd"/>"#.into(),
            svg(shape),
            outline.repeat(2),
            shape.repeat(1000),
        ] {
            assert!(!is_plain_svg(svg(&refused).as_bytes()), "{refused:.120}");
        }
        let entity = format!("<!DOCTYPE svg [<!ENTITY a \"{0}\">]>{0}", svg(shape));
        assert!(!is_plain_svg(entity.as_bytes()));
        assert!(!is_plain_svg(b"\x1f\x8b"));
    }
}
