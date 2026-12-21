// SPDX-License-Identifier: MIT
use std::{
    collections::VecDeque,
    sync::Arc,
    time::{Duration, Instant},
};

use image::RgbaImage;
use tiny_skia::{Point, Rect};

use super::band::{Band, Grid};
use super::lettering::Font;
use crate::PixelRect;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Arrow {
    #[default]
    Standard,
    Pointed,
    Curved,
    Double,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Spotlight {
    #[default]
    Ellipse,
    Rectangle,
    Rounded,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Redaction {
    #[default]
    Solid,
    Blur,
    Mosaic,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Arrow(Arrow),
    Line,
    Pen(Arc<Vec<Point>>),
    Highlighter(Arc<Vec<Point>>),
    Rectangle { filled: bool },
    Ellipse { filled: bool },
    Redact(Redaction),
    Spotlight(Spotlight),
    Number(u32),
    Text { text: Arc<str>, pill: bool, wrap: f32 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub shape: Shape,
    pub start: Point,
    pub end: Point,
    pub color: u32,
    pub width: f32,
}

pub(crate) fn between(a: Point, b: Point) -> Option<Rect> {
    Rect::from_ltrb(a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y))
}

fn near_segment(p: Point, a: Point, b: Point, radius: f32) -> bool {
    let distance = b - a;
    let fraction = ((p - a).dot(distance) / distance.dot(distance).max(0.01)).clamp(0., 1.);
    (a + distance * Point::from_xy(fraction, fraction)).distance(p) <= radius
}

impl Mark {
    pub fn bounds(&self) -> Option<Rect> {
        match &self.shape {
            Shape::Pen(points) | Shape::Highlighter(points) => Rect::from_points(points),
            Shape::Number(_) => {
                let r = self.radius();
                Rect::from_xywh(self.start.x - r, self.start.y - r, 2. * r, 2. * r)
            }
            Shape::Arrow(Arrow::Curved) => Rect::from_points(&[self.start, self.bend(), self.end]),
            _ => between(self.start, self.end),
        }
    }

    pub fn radius(&self) -> f32 {
        self.width * 4.5
    }

    pub(crate) fn bend(&self) -> Point {
        let delta = self.end - self.start;
        Point::from_xy(
            self.start.x.midpoint(self.end.x) + delta.y * 0.3,
            self.start.y.midpoint(self.end.y) - delta.x * 0.3,
        )
    }

    pub(crate) fn thickness(&self) -> f32 {
        if matches!(self.shape, Shape::Highlighter(_)) {
            self.width * 5.
        } else {
            self.width
        }
    }

    fn contains(&self, p: Point, margin: f32) -> bool {
        let Some(rect) = self.bounds() else { return false };
        let dx = (p.x - rect.left().midpoint(rect.right())).abs();
        let dy = (p.y - rect.top().midpoint(rect.bottom())).abs();
        let rx = rect.width() / 2. + margin;
        let ry = rect.height() / 2. + margin;
        if dx > rx || dy > ry {
            return false;
        }
        match self.shape {
            Shape::Ellipse { .. } | Shape::Spotlight(Spotlight::Ellipse) => (dx / rx).powi(2) + (dy / ry).powi(2) <= 1.,
            Shape::Spotlight(Spotlight::Rounded) => {
                let r = ((rect.width().min(rect.height()) / 4.).min(18.) + margin).max(0.);
                (dx - rx + r).max(0.).hypot((dy - ry + r).max(0.)) <= r
            }
            _ => true,
        }
    }

    fn hollow(&self) -> bool {
        matches!(
            self.shape,
            Shape::Ellipse { filled: false } | Shape::Rectangle { filled: false } | Shape::Spotlight(_)
        )
    }

    fn hit(&self, p: Point, tolerance: f32) -> bool {
        let radius = tolerance + self.thickness() / 2.;
        match &self.shape {
            Shape::Pen(points) | Shape::Highlighter(points) => {
                self.start.distance(p) <= radius
                    || points.windows(2).any(|pair| near_segment(p, pair[0], pair[1], radius))
            }
            Shape::Arrow(Arrow::Curved) => {
                let mut a = self.start;
                (1..=16).any(|step| {
                    let t = step as f32 / 16.;
                    let b = self.start * Point::from_xy((1. - t).powi(2), (1. - t).powi(2))
                        + self.bend() * Point::from_xy(2. * t * (1. - t), 2. * t * (1. - t))
                        + self.end * Point::from_xy(t * t, t * t);
                    let hit = near_segment(p, a, b, radius);
                    a = b;
                    hit
                })
            }
            Shape::Line | Shape::Arrow(_) => near_segment(p, self.start, self.end, radius),
            Shape::Number(_) => self.start.distance(p) <= self.radius() + tolerance,
            _ => self.contains(p, radius),
        }
    }

    pub fn translate(&mut self, delta: Point) {
        self.transform(|p| p + delta);
    }

    pub fn scale(&mut self, origin: Point, factor: Point, font: Font) {
        let width = (self.width * factor.x.abs()).clamp(1., 48.);
        let ratio = width / self.width;
        match &mut self.shape {
            Shape::Text { text, wrap, .. } => {
                let next_wrap = (*wrap * ratio).max(1.);
                let Ok(size) = font.text_extent(text, width, next_wrap) else {
                    return;
                };
                let old = self.end - self.start;
                let scale = Point::from_xy(size.x / old.x, size.y / old.y);
                self.start = origin + (self.start - origin) * scale;
                self.end = self.start + size;
                *wrap = next_wrap;
                self.width = width;
            }
            Shape::Number(_) => {
                self.start = origin + (self.start - origin) * Point::from_xy(ratio, ratio);
                self.end = self.start;
                self.width = width;
            }
            _ => self.transform(|p| origin + (p - origin) * factor),
        }
    }

    fn splice(&mut self, band: Band) -> bool {
        if matches!(self.shape, Shape::Number(_) | Shape::Text { .. }) {
            if band.removes(self.start) {
                return false;
            }
            self.translate(band.map(self.start) - self.start);
        } else {
            self.transform(|p| band.map(p));
        }
        self.drawable()
    }

    fn transform(&mut self, map: impl Fn(Point) -> Point) {
        self.start = map(self.start);
        self.end = map(self.end);
        if let Shape::Pen(points) | Shape::Highlighter(points) = &mut self.shape {
            for point in Arc::make_mut(points) {
                *point = map(*point);
            }
        }
    }

    pub(crate) fn set_end(&mut self, point: Point, shift: bool, center: bool) {
        if matches!(self.shape, Shape::Number(_)) {
            return;
        }
        if let Shape::Pen(points) | Shape::Highlighter(points) = &mut self.shape {
            if self.end.distance(point) >= 0.5 {
                Arc::make_mut(points).push(point);
                self.end = point;
            }
            return;
        }
        let delta = point - self.start;
        let segment = matches!(self.shape, Shape::Arrow(_) | Shape::Line);
        let delta = if shift && segment {
            let unit = std::f32::consts::FRAC_PI_4;
            let angle = (delta.y.atan2(delta.x) / unit).round() * unit;
            Point::from_xy(delta.length() * angle.cos(), delta.length() * angle.sin())
        } else if shift {
            let side = delta.x.abs().max(delta.y.abs());
            Point::from_xy(side.copysign(delta.x), side.copysign(delta.y))
        } else {
            delta
        };
        self.end = self.start + delta;
        if center && !segment {
            self.start -= delta;
        }
    }

    pub fn drawable(&self) -> bool {
        match self.shape {
            Shape::Pen(_) | Shape::Highlighter(_) | Shape::Number(_) => true,
            Shape::Line | Shape::Arrow(_) => self.start.distance(self.end) >= 1.,
            _ => self.bounds().is_some_and(|b| !b.is_empty()),
        }
    }
}

/// Retained source indices after cutting or inserting bands. Inserted space has no source index.
pub struct SourceGrid<'a> {
    pub columns: &'a [Option<u32>],
    pub rows: &'a [Option<u32>],
}

#[derive(Clone, PartialEq)]
pub struct Picture {
    pub source: Arc<RgbaImage>,
    pub(crate) font: Font,
    pub crop: PixelRect,
    pub layers: Vec<Mark>,
    pub(crate) grid: Option<Arc<Grid>>,
}

impl Picture {
    pub fn new(source: Arc<RgbaImage>, font: Font) -> Self {
        let (width, height) = source.dimensions();
        Self {
            source,
            font,
            crop: PixelRect {
                x: 0,
                y: 0,
                width,
                height,
            },
            layers: Vec::new(),
            grid: None,
        }
    }

    pub(crate) fn number_at(&self, point: Point, tolerance: f32) -> Option<usize> {
        self.layers
            .iter()
            .rposition(|mark| matches!(mark.shape, Shape::Number(_)) && mark.hit(point, tolerance))
    }

    pub fn hit(&self, point: Point, tolerance: f32) -> Option<usize> {
        let mut interior = None;
        for (index, layer) in self.layers.iter().enumerate().rev() {
            if !layer.hit(point, tolerance) {
                continue;
            }
            if !layer.hollow() || !layer.contains(point, -tolerance - layer.thickness() / 2.) {
                return Some(index);
            }
            interior.get_or_insert(index);
        }
        interior
    }

    pub(crate) fn splice(&mut self, band: Band) -> bool {
        let grid = self.grid.get_or_insert_with(|| Arc::new(Grid::new(&self.source)));
        if !Arc::make_mut(grid).splice(band, &mut self.crop) {
            return false;
        }
        self.layers.retain_mut(|mark| mark.splice(band));
        true
    }

    pub(crate) fn next_number(&self) -> u32 {
        self.layers
            .iter()
            .filter_map(|mark| match mark.shape {
                Shape::Number(n) => Some(n),
                _ => None,
            })
            .max()
            .unwrap_or(0)
            + 1
    }

    /// Row and column mappings for the entire edited canvas, before cropping.
    pub fn source_grid(&self) -> Option<SourceGrid<'_>> {
        self.grid.as_ref().map(|grid| SourceGrid {
            columns: &grid.columns,
            rows: &grid.rows,
        })
    }

    /// Smallest source rectangle enclosing the retained pixels of this crop.
    /// An invalid crop or one entirely within inserted space has no source bounds.
    pub fn source_bounds(&self) -> Option<PixelRect> {
        if let Some(grid) = &self.grid {
            return grid.source_bounds(self.crop);
        }
        self.crop
            .fits_inside(self.source.width(), self.source.height())
            .then_some(self.crop)
    }

    pub fn extent(&self) -> PixelRect {
        let (width, height) = self
            .grid
            .as_ref()
            .map_or_else(|| self.source.dimensions(), |grid| grid.dimensions());
        PixelRect {
            x: 0,
            y: 0,
            width,
            height,
        }
    }

    pub fn recrop(a: Point, b: Point, crop: PixelRect) -> Option<PixelRect> {
        let area = between(a, b)?;
        let clipped = area.intersect(&Rect::from_xywh(
            crop.x as f32,
            crop.y as f32,
            crop.width as f32,
            crop.height as f32,
        )?)?;
        if clipped.is_empty() {
            return None;
        }
        let rect = clipped.round_out()?;
        Some(PixelRect {
            x: rect.x() as u32,
            y: rect.y() as u32,
            width: rect.width(),
            height: rect.height(),
        })
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Adjustment {
    Nudge { index: usize, delta: Point, held: bool },
    Wheel { index: usize, at: Instant },
}

impl Adjustment {
    fn continues(self, previous: Self) -> bool {
        match (self, previous) {
            (
                Self::Nudge {
                    index,
                    delta,
                    held: true,
                },
                Self::Nudge {
                    index: old,
                    delta: last,
                    ..
                },
            ) => index == old && delta == last,
            (Self::Wheel { index, at }, Self::Wheel { index: old, at: last }) => {
                index == old && at.saturating_duration_since(last) < Duration::from_millis(300)
            }
            _ => false,
        }
    }
}

#[derive(Clone)]
pub struct Document {
    pub picture: Picture,
    pub scale: f32,
    undo: VecDeque<Picture>,
    redo: Vec<Picture>,
    adjustment: Option<Adjustment>,
}

impl Document {
    pub fn new(source: Arc<RgbaImage>, scale: f32, font: Font) -> Self {
        Self {
            scale,
            picture: Picture::new(source, font),
            undo: VecDeque::new(),
            redo: Vec::new(),
            adjustment: None,
        }
    }

    pub(crate) fn finish_adjustment(&mut self) {
        self.adjustment = None;
    }

    pub(crate) fn adjust(&mut self, picture: Picture, step: Adjustment) {
        if self.adjustment.is_some_and(|last| step.continues(last)) {
            self.picture = picture;
        } else {
            self.commit(picture);
        }
        self.adjustment = Some(step);
    }

    pub fn commit(&mut self, picture: Picture) {
        self.finish_adjustment();
        if self.undo.len() == 64 {
            self.undo.pop_front();
        }
        self.undo.push_back(std::mem::replace(&mut self.picture, picture));
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) {
        self.finish_adjustment();
        if let Some(picture) = self.undo.pop_back() {
            self.redo.push(std::mem::replace(&mut self.picture, picture));
        }
    }

    pub fn redo(&mut self) {
        self.finish_adjustment();
        if let Some(picture) = self.redo.pop() {
            self.undo.push_back(std::mem::replace(&mut self.picture, picture));
        }
    }
}
