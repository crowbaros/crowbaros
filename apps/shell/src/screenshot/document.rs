// SPDX-License-Identifier: MIT
use std::{collections::VecDeque, sync::Arc};

use image::RgbaImage;
use tiny_skia::{Point, Rect};

use super::band::{Band, Grid};
use crate::capture::PixelRect;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Arrow {
    #[default]
    Standard,
    Pointed,
    Curved,
    Double,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Spotlight {
    #[default]
    Ellipse,
    Rectangle,
    Rounded,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Shape {
    Arrow(Arrow),
    Line,
    Pen(Arc<Vec<Point>>),
    Highlighter(Arc<Vec<Point>>),
    Rectangle { filled: bool },
    Ellipse { filled: bool },
    Redact { mosaic: bool },
    Spotlight(Spotlight),
    Number(u32),
    Text { text: Arc<str>, pill: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Mark {
    pub shape: Shape,
    pub start: Point,
    pub end: Point,
    pub color: u32,
    pub width: f32,
}

pub(super) fn between(a: Point, b: Point) -> Option<Rect> {
    Rect::from_ltrb(a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y))
}

fn near_segment(p: Point, a: Point, b: Point, radius: f32) -> bool {
    let distance = b - a;
    let fraction = ((p - a).dot(distance) / distance.dot(distance).max(0.01)).clamp(0., 1.);
    (a + distance * Point::from_xy(fraction, fraction)).distance(p) <= radius
}

impl Mark {
    pub(super) fn bounds(&self) -> Option<Rect> {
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

    pub(super) fn radius(&self) -> f32 {
        self.width * 3. + 6.
    }

    pub(super) fn bend(&self) -> Point {
        let delta = self.end - self.start;
        Point::from_xy(
            self.start.x.midpoint(self.end.x) + delta.y * 0.3,
            self.start.y.midpoint(self.end.y) - delta.x * 0.3,
        )
    }

    pub(super) fn thickness(&self) -> f32 {
        if matches!(self.shape, Shape::Highlighter(_)) {
            self.width * 5.
        } else {
            self.width
        }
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
            _ => self.bounds().is_some_and(|rect| {
                (rect.left() - radius..=rect.right() + radius).contains(&p.x)
                    && (rect.top() - radius..=rect.bottom() + radius).contains(&p.y)
            }),
        }
    }

    pub(super) fn translate(&mut self, delta: Point) {
        self.transform(|p| p + delta);
    }

    pub(super) fn scale(&mut self, origin: Point, factor: Point) {
        self.transform(|p| origin + (p - origin) * factor);
        if matches!(self.shape, Shape::Number(_) | Shape::Text { .. }) {
            self.width = (self.width * factor.x.abs()).clamp(1., 24.);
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

    pub(super) fn set_end(&mut self, point: Point, shift: bool, center: bool) {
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

    pub(super) fn drawable(&self) -> bool {
        match self.shape {
            Shape::Pen(_) | Shape::Highlighter(_) | Shape::Number(_) | Shape::Text { .. } => true,
            Shape::Line | Shape::Arrow(_) => self.start.distance(self.end) >= 1.,
            _ => self.bounds().is_some_and(|b| !b.is_empty()),
        }
    }
}

#[derive(Clone)]
pub(super) struct Picture {
    pub source: Arc<RgbaImage>,
    pub crop: PixelRect,
    pub layers: Vec<Mark>,
    pub grid: Option<Arc<Grid>>,
}

impl Picture {
    pub(super) fn new(source: Arc<RgbaImage>) -> Self {
        let (width, height) = source.dimensions();
        Self {
            source,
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

    pub(super) fn hit(&self, point: Point, tolerance: f32) -> Option<usize> {
        self.layers.iter().rposition(|layer| layer.hit(point, tolerance))
    }

    pub(super) fn splice(&mut self, band: Band) -> bool {
        let grid = self.grid.get_or_insert_with(|| Arc::new(Grid::new(&self.source)));
        if !Arc::make_mut(grid).splice(band, &mut self.crop) {
            return false;
        }
        self.layers.retain_mut(|mark| mark.splice(band));
        true
    }

    pub(super) fn next_number(&self) -> u32 {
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

    pub(super) fn recrop(&self, a: Point, b: Point) -> Option<PixelRect> {
        let area = between(a, b)?;
        let crop = self.crop;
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

#[derive(Clone)]
pub(super) struct Document {
    pub picture: Picture,
    undo: VecDeque<Picture>,
    redo: Vec<Picture>,
}

impl Document {
    pub(super) fn new(source: Arc<RgbaImage>) -> Self {
        Self {
            picture: Picture::new(source),
            undo: VecDeque::new(),
            redo: Vec::new(),
        }
    }

    pub(super) fn commit(&mut self, picture: Picture) {
        if self.undo.len() == 64 {
            self.undo.pop_front();
        }
        self.undo.push_back(std::mem::replace(&mut self.picture, picture));
        self.redo.clear();
    }

    pub(super) fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub(super) fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub(super) fn undo(&mut self) {
        if let Some(picture) = self.undo.pop_back() {
            self.redo.push(std::mem::replace(&mut self.picture, picture));
        }
    }

    pub(super) fn redo(&mut self) {
        if let Some(picture) = self.redo.pop() {
            self.undo.push_back(std::mem::replace(&mut self.picture, picture));
        }
    }
}
