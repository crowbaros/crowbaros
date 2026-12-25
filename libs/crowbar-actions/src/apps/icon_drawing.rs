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
/// time and memory. Dashes, filters and masks are refused, as is what reuses
/// other parts of a drawing, since a small file of those can cost more than a
/// machine has. Ask this of an SVG from a place nobody vouches for before it is
/// drawn.
pub fn is_plain_svg(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    has_plain_elements(text)
        && parsed_svg(text).is_some_and(|tree| {
            let mut cost = Cost::default();
            cost.add_group(tree.root(), tree.size()).is_some()
        })
}

fn has_plain_elements(text: &str) -> bool {
    const MOST_ELEMENTS: usize = 1000;
    const DEEPEST: usize = 64;
    let Ok(drawing) = usvg::roxmltree::Document::parse(text) else {
        return false;
    };
    let mut open_ends = Vec::new();
    let (mut elements, mut outlines) = (0, 0);
    drawing
        .descendants()
        .filter(usvg::roxmltree::Node::is_element)
        .all(|element| {
            elements += 1;
            let at = element.range();
            while open_ends.last().is_some_and(|end| *end <= at.start) {
                open_ends.pop();
            }
            open_ends.push(at.end);
            let is_known = match element.tag_name().name() {
                "svg" => element == drawing.root_element(),
                "clipPath" => {
                    outlines += 1;
                    outlines == 1
                }
                "style" => element
                    .descendants()
                    .filter_map(|node| node.text())
                    .all(selects_by_one_element),
                "g" | "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" | "defs"
                | "linearGradient" | "radialGradient" | "stop" | "title" | "desc" | "metadata" => true,
                _ => false,
            };
            is_known && elements <= MOST_ELEMENTS && open_ends.len() <= DEEPEST
        })
}

fn selects_by_one_element(sheet: &str) -> bool {
    sheet.split('}').all(|rule| {
        let mut parts: Vec<&str> = rule.split('{').map(str::trim).collect();
        parts.pop();
        parts.iter().all(|part| match part.strip_prefix('@') {
            Some(at_rule) => !at_rule.contains(';'),
            None => part.split(',').all(|selector| {
                !selector
                    .trim()
                    .contains(|c: char| c.is_whitespace() || ">+~/".contains(c))
            }),
        })
    })
}

#[derive(Default)]
struct Cost {
    segments: usize,
    layers: f32,
}

impl Cost {
    fn add_group(&mut self, group: &usvg::Group, canvas: usvg::Size) -> Option<()> {
        const MOST_LAYERS: f32 = 200.;
        const WIDEST_LAYER: f32 = 5.;
        if !group.filters().is_empty() || group.mask().is_some() || group.blend_mode() != usvg::BlendMode::Normal {
            return None;
        }
        if group.should_isolate() {
            let layer = group.abs_layer_bounding_box();
            let of_canvas = |side: f32| (side / canvas.width().max(canvas.height())).min(WIDEST_LAYER);
            self.layers += of_canvas(layer.width()) * of_canvas(layer.height());
        }
        if let Some(outline) = group.clip_path() {
            self.add_group(outline.root(), canvas)?;
        }
        for child in group.children() {
            match child {
                usvg::Node::Group(group) => self.add_group(group, canvas)?,
                usvg::Node::Path(path) => self.add_path(path)?,
                usvg::Node::Image(_) | usvg::Node::Text(_) => return None,
            }
        }
        (self.layers <= MOST_LAYERS).then_some(())
    }

    fn add_path(&mut self, path: &usvg::Path) -> Option<()> {
        const MOST_SEGMENTS: usize = 50_000;
        const OF_A_STROKE: usize = 10;
        if path.stroke().is_some_and(|stroke| stroke.dasharray().is_some()) {
            return None;
        }
        self.segments += path.data().len() * if path.stroke().is_some() { OF_A_STROKE } else { 1 };
        (self.segments <= MOST_SEGMENTS).then_some(())
    }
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

fn parsed_svg(text: &str) -> Option<usvg::Tree> {
    let options = usvg::Options {
        resources_dir: None,
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    usvg::Tree::from_str(text, &options).ok()
}

fn draw_svg(bytes: &[u8], edge: u32) -> Option<Vec<u8>> {
    // Text only, so no compressed SVG unpacks to more than was read.
    let tree = parsed_svg(std::str::from_utf8(bytes).ok()?)?;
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
            "<style> .a, .b { fill: red } @media (prefers-color-scheme: dark) { .a { fill: #fff } }</style>".into(),
            format!(r#"<g opacity=".5" style="fill:red;stroke-width:2">{shape}</g>"#).repeat(150),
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

    #[test]
    fn what_makes_a_small_drawing_cost_much_is_refused_however_it_is_written() {
        let line = |attributes: &str| format!(r##"<path d="M0 0L8 8" stroke="#f00" {attributes}/>"##);
        let dashes = "stroke-dasharray:.00004";
        let blurs = "blur(9) ".repeat(20);
        let many = format!("M0 0{}", "L8 8L0 0".repeat(1000));
        let outline = format!(r#"<clipPath id="c"><path d="{many}"/></clipPath>"#);
        let clipped = r#"<g clip-path="url(#c)"><rect width="8" height="8"/></g>"#;
        let wide = r#"<rect x="-90" y="-90" width="200" height="200"/>"#;
        for refused in [
            line(r#"stroke-dasharray=".00004""#),
            line(&format!(r#"style="{dashes}""#)),
            format!("<style>path{{{dashes}}}</style>{}", line("")),
            format!("<style><![CDATA[path{{{dashes}}}]]></style>{}", line("")),
            format!(r#"<g stroke-dasharray="1">{}</g>"#, line("")),
            line(&format!(r#"filter="{blurs}""#)),
            line(&format!(r#"style="filter:{blurs}""#)),
            format!("<style>path{{filter:{blurs}}}</style>{}", line("")),
            line(r#"style="mix-blend-mode:multiply""#),
            format!("<style>{}path{{fill:red}}</style>{}", "g ".repeat(12), line("")),
            format!(
                "<style>@media x;{}path{{fill:red}}</style>{}",
                "g ".repeat(12),
                line("")
            ),
            format!("<style>{}path{{fill:red}}</style>{}", "g/**/".repeat(12), line("")),
            format!("{}{}{}", "<g>".repeat(64), line(""), "</g>".repeat(64)),
            format!("{outline}{}", clipped.repeat(100)),
            format!(r#"<path d="{many}"/>"#).repeat(30),
            format!(r#"<g opacity=".9">{wide}</g>"#).repeat(20),
        ] {
            assert!(!is_plain_svg(svg(&refused).as_bytes()), "{refused:.120}");
        }
        for plain in [
            format!("{outline}{}", clipped.repeat(10)),
            line(r#"stroke-dasharray="none""#),
        ] {
            assert!(is_plain_svg(svg(&plain).as_bytes()), "{plain:.120}");
        }
    }
}
