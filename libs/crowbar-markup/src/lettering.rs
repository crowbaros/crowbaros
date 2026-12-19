// SPDX-License-Identifier: MIT
use std::{cell::RefCell, sync::Arc};

use anyhow::{Context, Result};
use cosmic_text::{Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, fontdb};
use tiny_skia::{ColorU8, Pixmap, Point};

pub fn font_size(width: f32) -> f32 {
    width * 5.5
}

/// A bundled label face supplied by the host application.
#[derive(Clone, Copy)]
pub struct Font {
    pub family: &'static str,
    pub bytes: &'static [u8],
}

impl PartialEq for Font {
    fn eq(&self, other: &Self) -> bool {
        self.family == other.family && std::ptr::eq(self.bytes, other.bytes)
    }
}

thread_local! {
    static FONTS: RefCell<Option<(Font, FontSystem)>> = const { RefCell::new(None) };
}

impl Font {
    fn with_fonts<T>(self, f: impl FnOnce(&mut FontSystem) -> T) -> T {
        FONTS.with_borrow_mut(|cache| {
            if let Some((font, system)) = cache
                && *font == self
            {
                return f(system);
            }
            let mut db = fontdb::Database::new();
            db.load_font_source(fontdb::Source::Binary(Arc::new(self.bytes)));
            let system = FontSystem::new_with_locale_and_db("en-US".into(), db);
            f(&mut cache.insert((self, system)).1)
        })
    }

    pub fn text_extent(self, text: &str, width: f32, wrap: f32) -> Result<Point, &'static str> {
        let padding = width.max(3.) * 2.;
        let (_, w, h) = self.layout(text, font_size(width), Some((wrap - padding).max(1.)))?;
        Ok(Point::from_xy(w as f32 + padding, h as f32 + padding))
    }

    fn layout(self, text: &str, size: f32, wrap: Option<f32>) -> Result<(Buffer, u32, u32), &'static str> {
        let buffer = self.with_fonts(|fonts| {
            let mut buffer = Buffer::new(fonts, Metrics::new(size, size * 1.25));
            buffer.set_size(wrap, None);
            buffer.set_text(
                text,
                &Attrs::new().family(Family::Name(self.family)),
                Shaping::Advanced,
                None,
            );
            buffer.shape_until_scroll(fonts, false);
            buffer
        });
        let mut width = 1f32;
        let mut height = 1f32;
        for line in buffer.layout_runs() {
            if line.glyphs.iter().any(|g| g.glyph_id == 0) {
                return Err("The label font cannot draw one of these characters.");
            }
            width = width.max(line.line_w);
            height = height.max(line.line_top + line.line_height);
        }
        let (w, h) = (width.ceil() as u32, height.ceil() as u32);
        if u64::from(w) * u64::from(h) > 16_777_216 {
            return Err("Label too large. Shorten it and try again.");
        }
        Ok((buffer, w, h))
    }

    pub(crate) fn lettering(self, text: &str, size: f32, color: u32, wrap: Option<f32>) -> Result<Pixmap> {
        let (mut buffer, w, h) = self.layout(text, size, wrap).map_err(anyhow::Error::msg)?;
        let mut glyphs = Pixmap::new(w, h).context("Invalid label size")?;
        let [_, r, g, b] = color.to_be_bytes();
        self.with_fonts(|fonts| {
            buffer.draw(fonts, &mut SwashCache::new(), Color::rgb(r, g, b), |x, y, _, _, ink| {
                if (x as u32) < w && (y as u32) < h {
                    let pixel = &mut glyphs.pixels_mut()[(y as u32 * w + x as u32) as usize];
                    *pixel = ColorU8::from_rgba(r, g, b, ink.a().max(pixel.alpha())).premultiply();
                }
            });
        });
        Ok(glyphs)
    }
}
