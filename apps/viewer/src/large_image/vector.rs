// SPDX-License-Identifier: MIT
use crowbar_markup::PixelRect;
use image::RgbaImage;
use resvg::{tiny_skia, usvg};
use std::{
    fs::File,
    io::{self, BufReader, Read},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use xml::reader::{ParserConfig2, XmlEvent};

const DOCUMENT_BYTES: usize = 4 << 20;
const MAX_SVG_NODES: usize = 20_000;
const MAX_SVG_SEGMENTS: usize = 200_000;
const MAX_SVG_DEPTH: usize = 128;

struct Input<'a> {
    file: File,
    deadline: Instant,
    cancelled: &'a AtomicBool,
}

impl Read for Input<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancelled.load(Ordering::Acquire) || Instant::now() > self.deadline {
            return Err(io::Error::other("Reading the drawing was stopped or took too long."));
        }
        self.file.read(buf)
    }
}

pub(super) fn read(file: File, size: u64, cancelled: &AtomicBool) -> Result<usvg::Tree, String> {
    let input = Input {
        file,
        deadline: Instant::now() + Duration::from_secs(20),
        cancelled,
    };
    if size <= DOCUMENT_BYTES as u64 {
        let mut bytes = Vec::new();
        input
            .take(size + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 != size {
            return Err("The drawing changed while opening.".into());
        }
        return parse(&bytes);
    }

    let mut reader = ParserConfig2::new()
        .allow_multiple_root_elements(false)
        .max_entity_expansion_depth(0)
        .max_attributes(128)
        .max_attribute_length(256 << 10)
        .max_data_length(DOCUMENT_BYTES)
        .max_name_length(1024)
        .create_reader(BufReader::new(input));
    let mut writer = xml::EmitterConfig::new()
        .write_document_declaration(false)
        .create_writer(Vec::new());
    let mut depth = 0;
    let mut elements = 0;
    loop {
        let event = reader.next().map_err(|e| format!("Cannot read SVG: {e}"))?;
        if reader.doctype().is_some() {
            return Err("SVG document type declarations are not supported.".into());
        }
        match event {
            XmlEvent::StartDocument { .. } | XmlEvent::ProcessingInstruction { .. } => continue,
            XmlEvent::EndDocument => break,
            XmlEvent::StartElement { .. } => {
                depth += 1;
                elements += 1;
                if depth > MAX_SVG_DEPTH || elements > MAX_SVG_NODES {
                    return Err("This SVG has too many elements or nested groups.".into());
                }
            }
            XmlEvent::EndElement { .. } => depth -= 1,
            _ => {}
        }
        if let Some(event) = event.as_writer_event() {
            writer.write(event).map_err(|e| e.to_string())?;
        }
        if writer.inner_ref().len() > DOCUMENT_BYTES {
            return Err("The drawing instructions exceed the SVG memory budget.".into());
        }
    }
    parse(&writer.into_inner())
}

pub(super) fn render(tree: &usvg::Tree, rect: PixelRect, output: (u32, u32)) -> Result<RgbaImage, String> {
    let size = tree.size().to_int_size();
    crate::vips::validate((size.width(), size.height()), rect, output)?;
    let (width, height) = output;
    let mut pixmap = tiny_skia::Pixmap::new(width, height).ok_or("Cannot allocate the drawing.")?;
    let scale_x = width as f32 / rect.width as f32;
    let scale_y = height as f32 / rect.height as f32;
    let transform = tiny_skia::Transform::from_row(
        scale_x,
        0.,
        0.,
        scale_y,
        -(rect.x as f32) * scale_x,
        -(rect.y as f32) * scale_y,
    );
    resvg::render(tree, transform, &mut pixmap.as_mut());
    for pixel in pixmap.data_mut().as_chunks_mut::<4>().0 {
        let alpha = u32::from(pixel[3]);
        if let Some(alpha) = std::num::NonZeroU32::new(alpha) {
            for channel in &mut pixel[..3] {
                *channel = ((u32::from(*channel) * 255 + alpha.get() / 2) / alpha).min(255) as u8;
            }
        }
    }
    RgbaImage::from_raw(width, height, pixmap.take()).ok_or_else(|| "Incomplete drawing.".into())
}

pub(super) fn parse(bytes: &[u8]) -> Result<usvg::Tree, String> {
    let referenced_image = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let data_seen = referenced_image.clone();
    let string_seen = referenced_image.clone();
    let mut options = resvg::usvg::Options {
        image_href_resolver: resvg::usvg::ImageHrefResolver {
            resolve_data: Box::new(move |_, _, _| {
                data_seen.store(true, std::sync::atomic::Ordering::Relaxed);
                None
            }),
            resolve_string: Box::new(move |_, _| {
                string_seen.store(true, std::sync::atomic::Ordering::Relaxed);
                None
            }),
        },
        ..Default::default()
    };
    options
        .fontdb_mut()
        .load_font_data(crowbar_ui::MANROPE_REGULAR_TTF.to_vec());
    options.font_family = "Manrope".into();
    let text = std::str::from_utf8(bytes).map_err(|_| "SVG must be UTF-8 text.")?;
    if text.contains("<!DOCTYPE") {
        return Err("SVG document type declarations are not supported.".into());
    }
    let tree = resvg::usvg::Tree::from_str(text, &options).map_err(|e| format!("Cannot read SVG: {e}"))?;
    if referenced_image.load(std::sync::atomic::Ordering::Relaxed) {
        return Err("SVGs with linked or embedded images are not supported.".into());
    }
    validate_svg_render_tree(&tree)?;
    Ok(tree)
}

fn validate_svg_render_tree(tree: &resvg::usvg::Tree) -> Result<(), String> {
    use resvg::usvg::{Node, Paint};
    let mut groups = vec![(tree.root(), 0usize)];
    let mut nodes = 0usize;
    let mut segments = 0usize;
    while let Some((group, depth)) = groups.pop() {
        if group.should_isolate() {
            return Err(
                "This SVG uses filters, masks, clipping, opacity groups, or blending that exceed Viewer's safe rendering support."
                    .into(),
            );
        }
        if depth > MAX_SVG_DEPTH {
            return Err("This SVG has too many nested groups.".into());
        }
        for node in group.children() {
            nodes += 1;
            if nodes > MAX_SVG_NODES {
                return Err("This SVG exceeds the 20,000 drawing-node limit.".into());
            }
            match node {
                Node::Group(group) => groups.push((group, depth + 1)),
                Node::Text(text) => groups.push((text.flattened(), depth + 1)),
                Node::Image(_) => return Err("SVG image references are not supported.".into()),
                Node::Path(path) => {
                    if path
                        .fill()
                        .is_some_and(|fill| matches!(fill.paint(), Paint::Pattern(_)))
                        || path
                            .stroke()
                            .is_some_and(|stroke| matches!(stroke.paint(), Paint::Pattern(_)))
                    {
                        return Err("SVG pattern fills and strokes are not supported.".into());
                    }
                    segments += path.data().segments().count();
                    if segments > MAX_SVG_SEGMENTS {
                        return Err("This SVG exceeds the 200,000 path-segment limit.".into());
                    }
                }
            }
        }
    }
    Ok(())
}
