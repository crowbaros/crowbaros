// SPDX-License-Identifier: MIT
use std::{cell::RefCell, sync::Arc};

use anyhow::{Context, Result};
use cosmic_text::{Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, fontdb};
use image::{GenericImageView, RgbaImage};
use tiny_skia::{
    ColorU8, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, PixmapMut, Point, Rect, Stroke, Transform,
};

use super::document::{Arrow, Mark, Picture, Shape, Spotlight, between};

impl Picture {
    pub(super) fn render(&self) -> Result<Arc<RgbaImage>> {
        let c = self.crop;
        let mut image = if let Some(grid) = &self.grid {
            Arc::new(grid.pixels(&self.source, c))
        } else if self.source.dimensions() == (c.width, c.height) {
            self.source.clone()
        } else {
            Arc::new(self.source.view(c.x, c.y, c.width, c.height).to_image())
        };
        if self.layers.is_empty() {
            return Ok(image);
        }
        let canvas = Arc::make_mut(&mut image);
        let mut pixmap =
            PixmapMut::from_bytes(canvas.as_mut(), c.width, c.height).context("Invalid screenshot dimensions")?;
        let offset = Point::from_xy(c.x as f32, c.y as f32);
        for mark in &self.layers {
            if mark.drawable() {
                draw(&mut pixmap, mark, offset)?;
            }
        }
        if self.grid.is_some() {
            for pixel in canvas.pixels_mut().filter(|p| p[3] != 255 && p[3] != 0) {
                let alpha = u32::from(pixel[3]);
                for channel in &mut pixel.0[..3] {
                    *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
                }
            }
        }
        Ok(image)
    }
}

fn paint(color: u32, alpha: u8) -> Paint<'static> {
    let [_, r, g, b] = color.to_be_bytes();
    let mut paint = Paint::default();
    paint.set_color_rgba8(r, g, b, alpha);
    paint
}

fn stroke(canvas: &mut PixmapMut<'_>, path: &Path, ink: &Paint<'_>, width: f32) {
    let style = Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    };
    canvas.stroke_path(path, ink, &style, Transform::identity(), None);
}

fn arrow_head(canvas: &mut PixmapMut<'_>, from: Point, tip: Point, ink: &Paint<'_>, width: f32, pointed: bool) {
    let mut delta = from - tip;
    let length = (width * 4.5).min(delta.length() * 0.45);
    if !delta.normalize() {
        return;
    }
    delta.scale(length);
    let wing = Point::from_xy(-delta.y * 0.52, delta.x * 0.52);
    let left = tip + delta + wing;
    let right = tip + delta - wing;
    let mut head = PathBuilder::new();
    head.move_to(left.x, left.y);
    head.line_to(tip.x, tip.y);
    head.line_to(right.x, right.y);
    if pointed {
        head.close();
    }
    if let Some(path) = head.finish() {
        if pointed {
            canvas.fill_path(&path, ink, FillRule::Winding, Transform::identity(), None);
        }
        stroke(canvas, &path, ink, width);
    }
}

fn draw(canvas: &mut PixmapMut<'_>, mark: &Mark, offset: Point) -> Result<()> {
    let a = mark.start - offset;
    let b = mark.end - offset;
    let transform = Transform::identity();
    let ink = paint(mark.color, 255);
    let area = || between(a, b).context("Invalid annotation bounds");
    match &mark.shape {
        Shape::Arrow(_) | Shape::Line => {
            let mut line = PathBuilder::new();
            line.move_to(a.x, a.y);
            let from = if mark.shape == Shape::Arrow(Arrow::Curved) {
                let bend = mark.bend() - offset;
                line.quad_to(bend.x, bend.y, b.x, b.y);
                bend
            } else {
                line.line_to(b.x, b.y);
                a
            };
            if let Some(path) = line.finish() {
                stroke(canvas, &path, &ink, mark.width);
            }
            if let Shape::Arrow(style) = mark.shape {
                arrow_head(canvas, from, b, &ink, mark.width, style == Arrow::Pointed);
                if style == Arrow::Double {
                    arrow_head(canvas, b, a, &ink, mark.width, false);
                }
            }
        }
        Shape::Pen(points) | Shape::Highlighter(points) => {
            let alpha = if matches!(mark.shape, Shape::Highlighter(_)) {
                96
            } else {
                255
            };
            let ink = paint(mark.color, alpha);
            let mut path = PathBuilder::new();
            path.move_to(a.x, a.y);
            for pair in points.windows(2).skip(1) {
                let p = pair[0] - offset;
                let q = pair[1] - offset;
                path.quad_to(p.x, p.y, p.x.midpoint(q.x), p.y.midpoint(q.y));
            }
            if points.len() > 1 {
                path.line_to(b.x, b.y);
            }
            if points.len() == 1 {
                if let Some(dot) = PathBuilder::from_circle(a.x, a.y, mark.thickness() / 2.) {
                    canvas.fill_path(&dot, &ink, FillRule::Winding, transform, None);
                }
            } else if let Some(path) = path.finish() {
                stroke(canvas, &path, &ink, mark.thickness());
            }
        }
        Shape::Rectangle { filled } | Shape::Ellipse { filled } => {
            let path = if matches!(mark.shape, Shape::Rectangle { .. }) {
                PathBuilder::from_rect(area()?)
            } else {
                PathBuilder::from_oval(area()?).context("Empty ellipse")?
            };
            if *filled {
                canvas.fill_path(&path, &ink, FillRule::Winding, transform, None);
            } else {
                stroke(canvas, &path, &ink, mark.width);
            }
        }
        Shape::Spotlight(style) => {
            let mut shadow = PathBuilder::new();
            shadow.push_rect(
                Rect::from_xywh(0., 0., canvas.width() as f32, canvas.height() as f32).context("Empty image")?,
            );
            let ring = spotlight(area()?, *style).context("Empty spotlight")?;
            shadow.push_path(&ring);
            if let Some(path) = shadow.finish() {
                canvas.fill_path(&path, &paint(0x080d12, 155), FillRule::EvenOdd, transform, None);
            }
            stroke(canvas, &ring, &ink, mark.width);
        }
        Shape::Redact { mosaic } => {
            let bounds = area()?.round_out().context("Empty redaction")?;
            let mut black = paint(0, 255);
            black.anti_alias = false;
            canvas.fill_rect(bounds.to_rect(), &black, transform, None);
            if *mosaic {
                mosaic_fill(canvas, bounds);
            }
        }
        Shape::Number(number) => {
            if let Some(circle) = PathBuilder::from_circle(a.x, a.y, mark.radius()) {
                let foreground = contrast(mark.color);
                canvas.fill_path(&circle, &ink, FillRule::Winding, transform, None);
                stroke(canvas, &circle, &paint(foreground, 225), 1.5);
                let text = number.to_string();
                let size = mark.radius() * if *number < 100 { 1.1 } else { 0.8 };
                let glyphs = lettering(&text, size, foreground, None)?;
                let x = a.x - glyphs.width() as f32 / 2.;
                let y = a.y - glyphs.height() as f32 / 2.;
                canvas.draw_pixmap(
                    x.round() as i32,
                    y.round() as i32,
                    glyphs.as_ref(),
                    &Default::default(),
                    transform,
                    None,
                );
            }
        }
        Shape::Text { text, pill } => {
            let rect = area()?;
            let pad = mark.width.max(3.);
            let glyphs = lettering(
                text,
                font_size(mark.width),
                mark.color,
                Some((rect.width() - 2. * pad).max(1.)),
            )?;
            if *pill {
                let bg = if contrast(mark.color) == 0 { 0x14181c } else { 0xfff5dc };
                let bounds = Rect::from_xywh(
                    a.x,
                    a.y,
                    glyphs.width() as f32 + pad * 2.,
                    glyphs.height() as f32 + pad * 2.,
                )
                .context("Empty label")?;
                canvas.fill_rect(bounds, &paint(bg, 255), transform, None);
            }
            canvas.draw_pixmap(
                (a.x + pad).round() as i32,
                (a.y + pad).round() as i32,
                glyphs.as_ref(),
                &Default::default(),
                transform,
                None,
            );
        }
    }
    Ok(())
}

fn spotlight(rect: Rect, style: Spotlight) -> Option<Path> {
    match style {
        Spotlight::Ellipse => return PathBuilder::from_oval(rect),
        Spotlight::Rectangle => return Some(PathBuilder::from_rect(rect)),
        Spotlight::Rounded => {}
    }
    let r = (rect.width().min(rect.height()) / 4.).min(18.);
    let (x, y, right, bottom) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    let mut path = PathBuilder::new();
    path.move_to(x + r, y);
    path.line_to(right - r, y);
    path.quad_to(right, y, right, y + r);
    path.line_to(right, bottom - r);
    path.quad_to(right, bottom, right - r, bottom);
    path.line_to(x + r, bottom);
    path.quad_to(x, bottom, x, bottom - r);
    path.line_to(x, y + r);
    path.quad_to(x, y, x + r, y);
    path.close();
    path.finish()
}

fn mosaic_fill(canvas: &mut PixmapMut<'_>, bounds: tiny_skia::IntRect) {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let left = bounds.left().max(0);
    let top = bounds.top().max(0);
    let right = bounds.right().min(canvas.width() as i32);
    let bottom = bounds.bottom().min(canvas.height() as i32);
    let width = canvas.width() as usize;
    let pixels = canvas.pixels_mut();
    for y in (top..bottom).step_by(10) {
        for x in (left..right).step_by(10) {
            let mut hasher = DefaultHasher::new();
            (x - left, y - top).hash(&mut hasher);
            let gray = 38 + (hasher.finish() % 110) as u8;
            let ink = ColorU8::from_rgba(gray, gray, gray, 255).premultiply();
            let count = 10.min(right - x) as usize;
            for row in y..bottom.min(y + 10) {
                let i = row as usize * width + x as usize;
                pixels[i..i + count].fill(ink);
            }
        }
    }
}

fn contrast(color: u32) -> u32 {
    if crowbar_theme::contrast_ratio(color, 0) > crowbar_theme::contrast_ratio(color, 0xffffff) {
        0
    } else {
        0xffffff
    }
}

fn font_size(width: f32) -> f32 {
    width * 3. + 10.
}

thread_local! {
    static FONTS: RefCell<FontSystem> = {
        let mut db = fontdb::Database::new();
        db.load_font_source(fontdb::Source::Binary(Arc::new(crowbar_ui::MANROPE_REGULAR_TTF)));
        RefCell::new(FontSystem::new_with_locale_and_db("en-US".into(), db))
    };
}

pub(super) fn text_extent(text: &str, width: f32, wrap: f32) -> Result<Point> {
    let padding = width.max(3.) * 2.;
    let (_, w, h) = layout(text, font_size(width), Some((wrap - padding).max(1.)))?;
    Ok(Point::from_xy(w as f32 + padding, h as f32 + padding))
}

fn layout(text: &str, size: f32, wrap: Option<f32>) -> Result<(Buffer, u32, u32)> {
    let buffer = FONTS.with_borrow_mut(|fonts| {
        let mut buffer = Buffer::new(fonts, Metrics::new(size, size * 1.25));
        buffer.set_size(wrap, None);
        buffer.set_text(
            text,
            &Attrs::new().family(Family::Name(crowbar_ui::FONT_UI)),
            Shaping::Advanced,
            None,
        );
        buffer.shape_until_scroll(fonts, false);
        buffer
    });
    let mut width = 1f32;
    let mut height = 1f32;
    for line in buffer.layout_runs() {
        width = width.max(line.line_w);
        height = height.max(line.line_top + line.line_height);
    }
    let (w, h) = (width.ceil() as u32, height.ceil() as u32);
    anyhow::ensure!(u64::from(w) * u64::from(h) <= 16_777_216, "Label too large");
    Ok((buffer, w, h))
}

fn lettering(text: &str, size: f32, color: u32, wrap: Option<f32>) -> Result<Pixmap> {
    let (mut buffer, w, h) = layout(text, size, wrap)?;
    let mut glyphs = Pixmap::new(w, h).context("Invalid label size")?;
    let [_, r, g, b] = color.to_be_bytes();
    FONTS.with_borrow_mut(|fonts| {
        buffer.draw(fonts, &mut SwashCache::new(), Color::rgb(r, g, b), |x, y, _, _, ink| {
            if (x as u32) < w && (y as u32) < h {
                glyphs.pixels_mut()[(y as u32 * w + x as u32) as usize] =
                    ColorU8::from_rgba(r, g, b, ink.a()).premultiply();
            }
        });
    });
    Ok(glyphs)
}
