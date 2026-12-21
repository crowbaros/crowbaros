// SPDX-License-Identifier: MIT
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use image::{GenericImageView, Pixel, RgbaImage};
use tiny_skia::{
    FillRule, LineCap, LineJoin, Mask, Paint, Path, PathBuilder, PixmapMut, Point, Rect, Stroke, Transform,
};

use super::document::{Arrow, Mark, Picture, Redaction, Shape, Spotlight, between};
use super::lettering::{Font, font_size};

impl Picture {
    pub fn render(&self) -> Result<Arc<RgbaImage>> {
        let c = self.crop;
        let extent = self.extent();
        ensure!(c.fits_inside(extent.width, extent.height), "Crop outside the image");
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
        let mut overlay = image
            .pixels()
            .any(|p| p[3] != 255)
            .then(|| RgbaImage::new(c.width, c.height));
        let canvas = overlay.as_mut().unwrap_or_else(|| Arc::make_mut(&mut image));
        let mut pixmap =
            PixmapMut::from_bytes(canvas.as_mut(), c.width, c.height).context("Invalid image dimensions")?;
        let offset = Point::from_xy(c.x as f32, c.y as f32);
        if self
            .layers
            .iter()
            .any(|mark| matches!(mark.shape, Shape::Spotlight(_)) && mark.drawable())
        {
            let mut shadow = Mask::new(c.width, c.height).context("Invalid spotlight dimensions")?;
            for mark in &self.layers {
                if let Shape::Spotlight(style) = mark.shape
                    && mark.drawable()
                    && let Some(rect) = between(mark.start - offset, mark.end - offset)
                    && let Some(ring) = spotlight(rect, style)
                {
                    shadow.fill_path(&ring, FillRule::Winding, true, Transform::identity());
                }
            }
            shadow.invert();
            let area = Rect::from_xywh(0., 0., c.width as f32, c.height as f32).context("Empty image")?;
            pixmap.fill_rect(area, &paint(0x080d12, 155), Transform::identity(), Some(&shadow));
        }
        for mark in &self.layers {
            if mark.drawable() {
                draw(&mut pixmap, mark, offset, self.font)?;
            }
        }
        if let Some(mut overlay) = overlay {
            for (ink, &original) in overlay.pixels_mut().zip(image.pixels()) {
                match ink[3] {
                    0 => *ink = original,
                    255 => {}
                    alpha => {
                        let alpha = u32::from(alpha);
                        for channel in &mut ink.0[..3] {
                            *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
                        }
                        let mut blended = original;
                        blended.blend(ink);
                        *ink = blended;
                    }
                }
            }
            return Ok(Arc::new(overlay));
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

fn draw(canvas: &mut PixmapMut<'_>, mark: &Mark, offset: Point, font: Font) -> Result<()> {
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
            let ring = spotlight(area()?, *style).context("Empty spotlight")?;
            stroke(canvas, &ring, &ink, mark.width);
        }
        Shape::Redact(style) => {
            let bounds = area()?.round_out().context("Empty redaction")?;
            let mut black = paint(0, 255);
            black.anti_alias = false;
            canvas.fill_rect(bounds.to_rect(), &black, transform, None);
            if *style != Redaction::Solid {
                redaction_pattern(canvas, bounds, *style)?;
            }
        }
        Shape::Number(number) => {
            if let Some(circle) = PathBuilder::from_circle(a.x, a.y, mark.radius()) {
                let foreground = contrast(mark.color);
                canvas.fill_path(&circle, &ink, FillRule::Winding, transform, None);
                stroke(canvas, &circle, &paint(foreground, 225), 1.5);
                let text = number.to_string();
                let size = mark.radius() * if *number < 100 { 1.1 } else { 0.8 };
                let glyphs = font.lettering(&text, size, foreground, None)?;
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
        Shape::Text { text, pill, wrap } => {
            let pad = mark.width.max(3.);
            let glyphs = font.lettering(
                text,
                font_size(mark.width),
                mark.color,
                Some((*wrap - 2. * pad).max(1.)),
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

fn redaction_pattern(canvas: &mut PixmapMut<'_>, bounds: tiny_skia::IntRect, style: Redaction) -> Result<()> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    use tiny_skia::{FilterQuality, IntRect, Pattern, PixmapRef, SpreadMode};

    let extent = IntRect::from_xywh(0, 0, canvas.width(), canvas.height()).context("Invalid canvas")?;
    let Some(area) = bounds.intersect(&extent) else {
        return Ok(());
    };
    let mut tiles = RgbaImage::from_fn(area.width().div_ceil(10) + 1, area.height().div_ceil(10) + 1, |x, y| {
        let mut hasher = DefaultHasher::new();
        (x * 10, y * 10).hash(&mut hasher);
        let gray = 38 + (hasher.finish() % 110) as u8;
        image::Rgba([gray, gray, gray, 255])
    });
    let quality = if style == Redaction::Blur {
        tiles = image::imageops::blur(&tiles, 0.8);
        FilterQuality::Bilinear
    } else {
        FilterQuality::Nearest
    };
    let pixels = PixmapRef::from_bytes(&tiles, tiles.width(), tiles.height()).context("Invalid redaction pattern")?;
    let placement = Transform::from_scale(10., 10.).post_translate(area.x() as f32, area.y() as f32);
    let fill = Paint {
        anti_alias: false,
        shader: Pattern::new(pixels, SpreadMode::Pad, quality, 1., placement),
        ..Default::default()
    };
    canvas.fill_rect(area.to_rect(), &fill, Transform::identity(), None);
    Ok(())
}

fn contrast(color: u32) -> u32 {
    if crowbar_theme::contrast_ratio(color, 0) > crowbar_theme::contrast_ratio(color, 0xffffff) {
        0
    } else {
        0xffffff
    }
}
