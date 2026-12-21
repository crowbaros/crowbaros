// SPDX-License-Identifier: MIT
mod close;
mod export;
mod ink;
mod overlay;
mod ui;
mod view;

use crate::*;
use chrono::{Local, Locale, NaiveDate};
use image::RgbaImage;
use skrifa::{
    FontRef, MetadataProvider,
    instance::{LocationRef, Size as FontSize},
};
use std::fmt::Write;
use std::sync::Arc;

pub(crate) const TOOLBAR_HEIGHT: f32 = 44.;
const ROOMY_TOOLBAR: f32 = 900.;
const MAX_ITEMS: usize = 256;

#[derive(Clone)]
enum Mark {
    Ink(Arc<Signature>),
    Text(String),
    Date(String),
}

struct Signature {
    pixels: RgbaImage,
    preview: Arc<RenderImage>,
}

impl Signature {
    fn new(pixels: RgbaImage) -> Result<Arc<Self>, String> {
        let preview = crowbar_ui::render_image_from_rgba(pixels.width(), pixels.height(), pixels.as_raw().clone())
            .ok_or("Invalid signature dimensions.")?;
        Ok(Arc::new(Self { pixels, preview }))
    }
}

fn font() -> Result<FontRef<'static>, String> {
    FontRef::new(crowbar_ui::MANROPE_REGULAR_TTF).map_err(|_| "Cannot open the document font.".into())
}

fn text_width(text: &str) -> Result<f32, String> {
    if text.trim().is_empty() || text.len() > 512 || text.chars().any(char::is_control) {
        return Err("Enter one line of text up to 512 bytes.".into());
    }
    let face = font()?;
    let map = face.charmap();
    let metrics = face.glyph_metrics(FontSize::new(1.), LocationRef::default());
    let mut width = 0.;
    for ch in text.chars() {
        let advance = map
            .map(ch)
            .and_then(|id| metrics.advance_width(id))
            .ok_or_else(|| format!("The document font cannot display “{ch}”."))?;
        width += advance;
    }
    Ok(width.max(0.5))
}

fn format_date(date: NaiveDate, locale: &str) -> String {
    let name = locale.split(['.', '@']).next().unwrap_or_default().replace('-', "_");
    let mut stamp = String::new();
    if let Ok(locale) = name.parse::<Locale>()
        && write!(stamp, "{}", date.format_localized("%x", locale)).is_ok()
        && text_width(&stamp).is_ok()
    {
        return stamp;
    }
    date.to_string()
}

fn today() -> String {
    let locale = ["LC_ALL", "LC_TIME", "LANG"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|v| !v.is_empty())
        .unwrap_or_default();
    format_date(Local::now().date_naive(), &locale)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Area {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl Area {
    fn valid(self) -> bool {
        self.x >= 0.
            && self.y >= 0.
            && self.width > 0.
            && self.height > 0.
            && self.x + self.width <= 1.
            && self.y + self.height <= 1.
    }

    fn moved(mut self, x: f32, y: f32) -> Self {
        if x.is_finite() && y.is_finite() {
            self.x = x.clamp(0., 1. - self.width);
            self.y = y.clamp(0., 1. - self.height);
        }
        self
    }

    fn scaled(mut self, scale: f32) -> Self {
        if !scale.is_finite() {
            return self;
        }
        let largest = ((1. - self.x) / self.width).min((1. - self.y) / self.height);
        let scale = scale.clamp((0.025 / self.width.max(self.height)).min(largest), largest);
        self.width = (self.width * scale).min(1. - self.x);
        self.height = (self.height * scale).min(1. - self.y);
        self
    }
}

#[derive(Clone)]
struct Item {
    page: usize,
    area: Area,
    mark: Mark,
}

impl Mark {
    fn aspect(&self) -> Result<f32, String> {
        match self {
            Self::Ink(ink) => Ok(ink.pixels.width() as f32 / ink.pixels.height() as f32),
            Self::Text(value) | Self::Date(value) => Ok(text_width(value)? / 1.4),
        }
    }

    fn area(&self, page_aspect: f32, center: (f32, f32), desired_height: Option<f32>) -> Result<Area, String> {
        let aspect = self.aspect()? / page_aspect;
        let preferred = match self {
            Self::Ink(_) => (0.24 / aspect).min(0.16),
            _ => 0.035 * page_aspect,
        };
        let height = desired_height.unwrap_or(preferred).min(0.9).min(0.94 / aspect);
        let width = height * aspect;
        let area = Area {
            x: 0.,
            y: 0.,
            width,
            height,
        }
        .moved(center.0 - width / 2., center.1 - height / 2.);
        if !area.valid() {
            return Err("Wait for the page to load.".into());
        }
        Ok(area)
    }
}

#[derive(Default)]
pub(crate) struct Editor {
    pub(crate) active: bool,
    draft: crowbar_ui::DraftGuard,
    replacing: bool,
    items: Vec<Item>,
    selected: Option<usize>,
    drag: Option<view::Drag>,
    anchor: Option<(usize, f32, f32)>,
    directory: Option<PathBuf>,
    library: Vec<PathBuf>,
    current: usize,
    signature: Option<Arc<Signature>>,
    managing: bool,
    candidate: Option<Arc<Signature>>,
    photo: Option<Arc<RgbaImage>>,
    threshold: u8,
    processing: Option<u8>,
    remove_pending: bool,
    controls: crowbar_ui::FocusPool<&'static str>,
}

impl Editor {
    pub(super) fn protects_document(&self) -> bool {
        self.active
            || self.draft.confirming_close
            || self.processing.is_some()
            || (!self.items.is_empty() && self.draft.is_dirty())
    }
}

#[cfg(test)]
mod tests;
