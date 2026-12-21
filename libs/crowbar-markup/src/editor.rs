// SPDX-License-Identifier: MIT
use std::{sync::Arc, time::Instant};

use tiny_skia::{Point, Rect};

use super::band::Band;
use super::document::{Adjustment, Arrow, Document, Mark, Picture, Redaction, Shape, Spotlight};
use crate::PixelRect;

pub const COLORS: [u32; 8] = [
    0xff375f, 0xff9f0a, 0xffd60a, 0x30d158, 0x0a84ff, 0xbf5af2, 0x000000, 0xffffff,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Arrow,
    Line,
    Pen,
    Highlighter,
    Number,
    Rectangle,
    Ellipse,
    Spotlight,
    Redact,
    Text,
    Crop,
    Cut,
    Sample,
}

pub const TOOLS: [Tool; 14] = [
    Tool::Select,
    Tool::Arrow,
    Tool::Line,
    Tool::Pen,
    Tool::Highlighter,
    Tool::Number,
    Tool::Rectangle,
    Tool::Ellipse,
    Tool::Spotlight,
    Tool::Redact,
    Tool::Text,
    Tool::Crop,
    Tool::Cut,
    Tool::Sample,
];

pub fn color_for_key(key: &str) -> Option<u32> {
    let n = key.parse::<usize>().ok()?;
    COLORS.get(n.checked_sub(1)?).copied()
}

impl Tool {
    pub fn for_key(key: &str) -> Option<Self> {
        TOOLS.into_iter().find(|tool| key == tool.details().1)
    }

    pub fn details(self) -> (&'static str, &'static str) {
        match self {
            Self::Select => ("Select", "v"),
            Self::Arrow => ("Arrow", "a"),
            Self::Line => ("Line", "l"),
            Self::Pen => ("Pen", "f"),
            Self::Highlighter => ("Highlight", "h"),
            Self::Number => ("Number", "c"),
            Self::Rectangle => ("Rectangle", "r"),
            Self::Ellipse => ("Ellipse", "e"),
            Self::Spotlight => ("Spotlight", "s"),
            Self::Redact => ("Redact", "d"),
            Self::Text => ("Text", "t"),
            Self::Crop => ("Crop", "k"),
            Self::Cut => ("Cut", "x"),
            Self::Sample => ("Sample", "i"),
        }
    }
}

pub struct Label<I> {
    pub input: I,
    pub point: Point,
    pub index: Option<usize>,
    pub width: f32,
    pub color: u32,
    pub pill: bool,
    pub wrap: f32,
}

#[derive(Clone, Copy)]
pub struct Canvas {
    pub center: Point,
    pub area: Point,
}

#[derive(Clone, Copy)]
pub struct Viewport {
    pub origin: Point,
    pub scale: f32,
    pub crop: PixelRect,
}

pub fn times(mut v: Point, factor: f32) -> Point {
    v.scale(factor);
    v
}

impl Viewport {
    pub fn image(self, position: Point) -> Point {
        let distance = times(position - self.origin, self.scale.recip());
        Point::from_xy(self.crop.x as f32 + distance.x, self.crop.y as f32 + distance.y)
    }

    pub fn screen(self, p: Point) -> Point {
        self.origin + times(p - Point::from_xy(self.crop.x as f32, self.crop.y as f32), self.scale)
    }

    pub fn size(self) -> Point {
        times(
            Point::from_xy(self.crop.width as f32, self.crop.height as f32),
            self.scale,
        )
    }

    pub fn contains(self, pos: Point) -> bool {
        let p = pos - self.origin;
        let size = self.size();
        (0.0..size.x).contains(&p.x) && (0.0..size.y).contains(&p.y)
    }
}

enum Drag {
    Draw,
    Move(usize),
    Resize { index: usize, origin: Point },
    Endpoint { index: usize, start: bool },
    Crop,
    Edge(Point),
    Cut,
    Pan(Point),
}

struct Gesture {
    kind: Drag,
    start: Point,
    end: Point,
    draft: Picture,
}

impl Gesture {
    fn crop(&self) -> Option<PixelRect> {
        match self.kind {
            Drag::Crop => Picture::recrop(self.start, self.end, self.draft.crop),
            Drag::Edge(side) => {
                let crop = self.draft.crop;
                let delta = self.end - self.start;
                let mut a = Point::from_xy(crop.x as f32, crop.y as f32);
                let mut b = a + Point::from_xy(crop.width as f32, crop.height as f32);
                if side.x < 0. {
                    a.x += delta.x;
                }
                if side.x > 0. {
                    b.x += delta.x;
                }
                if side.y < 0. {
                    a.y += delta.y;
                }
                if side.y > 0. {
                    b.y += delta.y;
                }
                if a.x >= b.x || a.y >= b.y {
                    return None;
                }
                Picture::recrop(a, b, self.draft.extent())
            }
            _ => None,
        }
    }
}

pub struct Editor<I = ()> {
    pub document: Document,
    pub tool: Tool,
    pub selected: Option<usize>,
    pub color: u32,
    sampled: Option<u32>,
    before_sample: Tool,
    pub width: f32,
    pub arrow: Arrow,
    pub spotlight: Spotlight,
    pub redaction: Redaction,
    pub filled: bool,
    pub pill: bool,
    pub insert: bool,
    pub label: Option<Label<I>>,
    pub zoom: f32,
    pan: Point,
    gesture: Option<Gesture>,
}

impl<I> Editor<I> {
    pub fn new(document: Document) -> Self {
        Self {
            width: 4. * document.scale,
            document,
            tool: Tool::Select,
            selected: None,
            color: COLORS[0],
            sampled: None,
            before_sample: Tool::Select,
            arrow: Arrow::Standard,
            spotlight: Spotlight::Ellipse,
            redaction: Redaction::Solid,
            filled: false,
            pill: true,
            insert: false,
            label: None,
            zoom: 1.,
            pan: Point::zero(),
            gesture: None,
        }
    }

    pub fn begin_text(&mut self, at: Point, index: Option<usize>, input: impl FnOnce(&str) -> I) {
        let (text, color, width, pill, wrap) = if let Some(index) = index {
            let Some(mark) = self.document.picture.layers.get(index) else {
                return;
            };
            let Shape::Text { text, pill, wrap } = &mark.shape else {
                return;
            };
            (text.as_ref(), mark.color, mark.width, *pill, *wrap)
        } else {
            ("", self.color, self.width, self.pill, self.picture().crop.width as f32)
        };
        self.selected = None;
        self.label = Some(Label {
            input: input(text),
            point: at,
            index,
            color,
            width,
            pill,
            wrap,
        });
    }

    pub fn finish_text(&mut self, text: &str) -> Result<(), &'static str> {
        let Some(label) = &self.label else { return Ok(()) };
        if let Some(index) = label.index
            && !self
                .document
                .picture
                .layers
                .get(index)
                .is_some_and(|mark| matches!(mark.shape, Shape::Text { .. }))
        {
            return Err("The label is no longer on the picture.");
        }
        let text = text.trim();
        let mut picture = self.document.picture.clone();
        if text.is_empty() {
            if let Some(index) = label.index {
                picture.layers.remove(index);
            }
        } else {
            let crop = picture.crop;
            let wrap = label.wrap;
            let size = picture.font.text_extent(text, label.width, wrap)?;
            let start = if label.index.is_some() {
                label.point
            } else {
                Point::from_xy(
                    label
                        .point
                        .x
                        .min((crop.x + crop.width) as f32 - size.x)
                        .max(crop.x as f32),
                    label
                        .point
                        .y
                        .min((crop.y + crop.height) as f32 - size.y)
                        .max(crop.y as f32),
                )
            };
            let mark = Mark {
                shape: Shape::Text {
                    text: text.into(),
                    pill: label.pill,
                    wrap,
                },
                start,
                end: start + size,
                width: label.width,
                color: label.color,
            };
            if let Some(index) = label.index {
                picture.layers[index] = mark;
            } else {
                picture.layers.push(mark);
            }
        }
        if picture.layers != self.document.picture.layers {
            self.document.commit(picture);
        }
        self.label = None;
        self.choose(Tool::Select);
        Ok(())
    }

    pub fn picture(&self) -> &Picture {
        self.gesture.as_ref().map_or(&self.document.picture, |g| &g.draft)
    }

    pub fn viewport(&self, canvas: Canvas) -> Viewport {
        let crop = self.document.picture.crop;
        let size = Point::from_xy(crop.width as f32, crop.height as f32);
        let area = canvas.area;
        let scale = (area.x / size.x).min(area.y / size.y).min(2.) * self.zoom;
        let drawn = times(size, scale);
        let limit = times(drawn + area, 0.5) - Point::from_xy(32., 32.);
        let pan = Point::from_xy(
            self.pan.x.clamp(-limit.x.max(0.), limit.x.max(0.)),
            self.pan.y.clamp(-limit.y.max(0.), limit.y.max(0.)),
        );
        let origin = canvas.center - times(drawn, 0.5) + pan;
        Viewport { origin, scale, crop }
    }

    pub fn clamp_pan(&mut self, canvas: Canvas) {
        let viewport = self.viewport(canvas);
        self.pan = viewport.origin + times(viewport.size(), 0.5) - canvas.center;
    }

    pub fn pan_by(&mut self, canvas: Canvas, delta: Point) {
        self.clamp_pan(canvas);
        self.pan += delta;
        self.clamp_pan(canvas);
    }

    pub fn zoom_centered(&mut self, canvas: Canvas, factor: f32) {
        self.zoom_at(canvas, canvas.center, factor);
    }

    pub fn zoom_at(&mut self, canvas: Canvas, at: Point, factor: f32) {
        let before = self.viewport(canvas).image(at);
        self.zoom = (self.zoom * factor).clamp(0.25, 16.);
        self.pan = Point::zero();
        self.pan_by(canvas, at - self.viewport(canvas).screen(before));
    }

    pub fn fit(&mut self) {
        self.zoom = 1.;
        self.pan = Point::zero();
    }

    pub fn choose(&mut self, tool: Tool) {
        self.document.finish_adjustment();
        self.insert = tool == Tool::Cut && self.tool == Tool::Cut && !self.insert;
        if tool == self.tool {
            match tool {
                Tool::Arrow => {
                    self.arrow = match self.arrow {
                        Arrow::Standard => Arrow::Pointed,
                        Arrow::Pointed => Arrow::Curved,
                        Arrow::Curved => Arrow::Double,
                        Arrow::Double => Arrow::Standard,
                    }
                }
                Tool::Rectangle | Tool::Ellipse => self.filled = !self.filled,
                Tool::Text => self.pill = !self.pill,
                Tool::Spotlight => {
                    self.spotlight = match self.spotlight {
                        Spotlight::Ellipse => Spotlight::Rectangle,
                        Spotlight::Rectangle => Spotlight::Rounded,
                        Spotlight::Rounded => Spotlight::Ellipse,
                    }
                }
                Tool::Redact => {
                    self.redaction = match self.redaction {
                        Redaction::Solid => Redaction::Mosaic,
                        Redaction::Mosaic | Redaction::Blur => Redaction::Solid,
                    }
                }
                _ => {}
            }
        }
        if tool == Tool::Sample && self.tool != Tool::Sample {
            self.before_sample = self.tool;
        }
        self.tool = tool;
        if tool != Tool::Sample {
            self.selected = None;
        }
        self.gesture = None;
    }

    pub fn selected_ink_layer(&self) -> Option<usize> {
        self.selected
            .filter(|&index| !matches!(self.picture().layers[index].shape, Shape::Redact(_)))
    }

    pub fn current_color(&self) -> u32 {
        if let Some(label) = &self.label {
            return label.color;
        }
        self.selected_ink_layer()
            .map_or(self.color, |index| self.picture().layers[index].color)
    }

    pub fn custom_color(&self) -> Option<u32> {
        let color = self.current_color();
        if COLORS.contains(&color) {
            self.sampled
        } else {
            Some(color)
        }
    }

    pub fn sample(&mut self, color: u32) {
        if !COLORS.contains(&color) {
            self.sampled = Some(color);
        }
        self.color(color);
        self.tool = self.before_sample;
    }

    pub fn color(&mut self, color: u32) {
        if let Some(label) = &mut self.label {
            label.color = color;
            return;
        }
        self.color = color;
        if let Some(index) = self.selected_ink_layer() {
            let mut picture = self.document.picture.clone();
            if picture.layers[index].color != color {
                picture.layers[index].color = color;
                self.document.commit(picture);
            }
        }
    }

    pub fn change_size(&mut self, up: bool, wheel: Option<Instant>) {
        if let Some(index) = self.selected {
            let mut picture = self.document.picture.clone();
            let mark = &mut picture.layers[index];
            let Some(rect) = mark.bounds() else { return };
            let center = Point::from_xy(rect.left().midpoint(rect.right()), rect.top().midpoint(rect.bottom()));
            let factor = if up { 1.1 } else { 1. / 1.1 };
            if (up && rect.width().max(rect.height()) < 32_768.) || (!up && rect.width().max(rect.height()) > 3.) {
                mark.scale(center, Point::from_xy(factor, factor), picture.font);
                if *mark == self.document.picture.layers[index] {
                    return;
                }
                if let Some(at) = wheel {
                    self.document.adjust(picture, Adjustment::Wheel { index, at });
                } else {
                    self.document.commit(picture);
                }
            }
        } else {
            let unit = self.document.scale;
            let width = self.label.as_mut().map_or(&mut self.width, |label| &mut label.width);
            *width = (*width + if up { unit } else { -unit }).clamp(1., 48.);
        }
    }

    pub fn delete(&mut self) {
        if let Some(index) = self.selected.take() {
            let mut picture = self.document.picture.clone();
            picture.layers.remove(index);
            self.document.commit(picture);
        }
    }

    pub fn duplicate(&mut self) {
        if let Some(index) = self.selected {
            let mut picture = self.document.picture.clone();
            let mut layer = picture.layers[index].clone();
            if let Shape::Number(number) = &mut layer.shape {
                *number = picture.next_number();
            }
            layer.translate(times(Point::from_xy(12., 12.), self.document.scale));
            self.selected = Some(picture.layers.len());
            picture.layers.push(layer);
            self.document.commit(picture);
        }
    }

    pub fn nudge(&mut self, canvas: Canvas, delta: Point, held: bool) {
        if let Some(index) = self.selected {
            let mut picture = self.document.picture.clone();
            picture.layers[index].translate(delta);
            self.document.adjust(picture, Adjustment::Nudge { index, delta, held });
        } else {
            self.pan_by(canvas, delta);
        }
    }

    pub fn history(&mut self, redo: bool) {
        self.label = None;
        self.gesture = None;
        self.selected = None;
        let crop = self.document.picture.crop;
        if redo {
            self.document.redo();
        } else {
            self.document.undo();
        }
        if self.document.picture.crop != crop {
            self.fit();
        }
    }

    pub fn handles(&self) -> Vec<Point> {
        let Some(mark) = self.selected.and_then(|idx| self.picture().layers.get(idx)) else {
            return Vec::new();
        };
        if matches!(mark.shape, Shape::Line | Shape::Arrow(_)) {
            return vec![mark.start, mark.end];
        }
        let Some(r) = mark.bounds() else { return Vec::new() };
        vec![
            Point::from_xy(r.left(), r.top()),
            Point::from_xy(r.right(), r.bottom()),
            Point::from_xy(r.right(), r.top()),
            Point::from_xy(r.left(), r.bottom()),
        ]
    }

    fn handle_at(&self, point: Point, tolerance: f32) -> Option<Drag> {
        let index = self.selected?;
        let handles = self.handles();
        let which = handles.iter().position(|handle| point.distance(*handle) <= tolerance)?;
        Some(if handles.len() == 2 {
            Drag::Endpoint {
                index,
                start: which == 0,
            }
        } else {
            Drag::Resize {
                index,
                origin: handles[which ^ 1],
            }
        })
    }

    fn grab(&mut self, point: Point, tolerance: f32) -> Option<Drag> {
        match self.tool {
            Tool::Number => self.document.picture.number_at(point, tolerance).map(Drag::Move),
            Tool::Select => {
                if let Some(handle) = self.handle_at(point, tolerance) {
                    return Some(handle);
                }
                self.selected = self.document.picture.hit(point, tolerance);
                self.selected.map(Drag::Move)
            }
            _ => None,
        }
    }

    pub fn begin(&mut self, point: Point, tolerance: f32) {
        self.document.finish_adjustment();
        let mut draft = self.document.picture.clone();
        let kind = if let Some(drag) = self.grab(point, tolerance) {
            drag
        } else {
            match self.tool {
                Tool::Select => return,
                Tool::Crop => Drag::Crop,
                Tool::Cut => Drag::Cut,
                Tool::Sample | Tool::Text => return,
                tool => {
                    let shape = match tool {
                        Tool::Line => Shape::Line,
                        Tool::Arrow => Shape::Arrow(self.arrow),
                        Tool::Pen => Shape::Pen(Arc::new(vec![point])),
                        Tool::Highlighter => Shape::Highlighter(Arc::new(vec![point])),
                        Tool::Rectangle => Shape::Rectangle { filled: self.filled },
                        Tool::Ellipse => Shape::Ellipse { filled: self.filled },
                        Tool::Redact => Shape::Redact(self.redaction),
                        Tool::Spotlight => Shape::Spotlight(self.spotlight),
                        Tool::Number => Shape::Number(draft.next_number()),
                        _ => return,
                    };
                    draft.layers.push(Mark {
                        shape,
                        start: point,
                        end: point,
                        color: self.color,
                        width: self.width,
                    });
                    Drag::Draw
                }
            }
        };
        self.gesture = Some(Gesture {
            kind,
            start: point,
            end: point,
            draft,
        });
    }

    pub fn pan_from(&mut self, position: Point) {
        self.gesture = Some(Gesture {
            kind: Drag::Pan(self.pan),
            start: position,
            end: position,
            draft: self.document.picture.clone(),
        });
    }

    pub fn dragging(&self) -> bool {
        self.gesture.is_some()
    }

    pub fn panning(&self) -> bool {
        matches!(self.gesture.as_ref().map(|g| &g.kind), Some(Drag::Pan(_)))
    }

    pub fn crop_handles(&self, viewport: Viewport) -> Vec<(Point, Point)> {
        if self.tool != Tool::Select || self.selected.is_some() || self.dragging() {
            return Vec::new();
        }
        let half = times(viewport.size(), 0.5);
        let center = viewport.origin + half;
        let offset = half + Point::from_xy(7., 7.);
        [
            (-1., -1.),
            (0., -1.),
            (1., -1.),
            (1., 0.),
            (1., 1.),
            (0., 1.),
            (-1., 1.),
            (-1., 0.),
        ]
        .into_iter()
        .map(|(x, y)| {
            let side = Point::from_xy(x, y);
            (center + side * offset, side)
        })
        .collect()
    }

    pub fn begin_recrop(&mut self, viewport: Viewport, position: Point) -> bool {
        let Some((_, side)) = self
            .crop_handles(viewport)
            .into_iter()
            .find(|(p, _)| p.distance(position) <= 6.)
        else {
            return false;
        };
        let start = viewport.image(position);
        self.gesture = Some(Gesture {
            kind: Drag::Edge(side),
            start,
            end: start,
            draft: self.document.picture.clone(),
        });
        true
    }

    pub fn band(&self) -> Option<Band> {
        let g = self.gesture.as_ref()?;
        if !matches!(g.kind, Drag::Cut) {
            return None;
        }
        Band::new(g.draft.crop, g.start, g.end, self.insert)
    }

    pub fn crop_box(&self) -> Option<Rect> {
        let crop = self.gesture.as_ref()?.crop()?;
        Rect::from_xywh(crop.x as f32, crop.y as f32, crop.width as f32, crop.height as f32)
    }

    pub fn motion(&mut self, point: Point, shift: bool, alt: bool) -> bool {
        let Some(g) = &mut self.gesture else { return false };
        let previous = std::mem::replace(&mut g.end, point);
        match g.kind {
            Drag::Pan(_) => {
                self.pan += point - previous;
                return false;
            }
            Drag::Crop | Drag::Edge(_) | Drag::Cut => return false,
            Drag::Draw => {
                if let Some(layer) = g.draft.layers.last_mut() {
                    layer.start = g.start;
                    layer.set_end(point, shift, alt);
                }
            }
            Drag::Move(index) => {
                let mut layer = self.document.picture.layers[index].clone();
                layer.translate(point - g.start);
                g.draft.layers[index] = layer;
            }
            Drag::Resize { index, origin } => {
                let mut layer = self.document.picture.layers[index].clone();
                let start = g.start - origin;
                let end = point - origin;
                let ratio = |a: f32, b: f32| if a.abs() < 1. { 1. } else { (b / a).clamp(0.05, 32.) };
                let mut factor = Point::from_xy(ratio(start.x, end.x), ratio(start.y, end.y));
                if shift || matches!(layer.shape, Shape::Number(_) | Shape::Text { .. }) {
                    factor.y = factor.x;
                }
                layer.scale(origin, factor, g.draft.font);
                g.draft.layers[index] = layer;
            }
            Drag::Endpoint { index, start } => {
                if start {
                    g.draft.layers[index].start = point;
                } else {
                    g.draft.layers[index].end = point;
                }
            }
        }
        true
    }

    pub fn finish(&mut self) {
        let Some(mut g) = self.gesture.take() else { return };
        match g.kind {
            Drag::Pan(_) => return,
            Drag::Cut => {
                let Some(band) = Band::new(g.draft.crop, g.start, g.end, self.insert) else {
                    return;
                };
                if !g.draft.splice(band) {
                    return;
                }
                self.fit();
                self.choose(Tool::Select);
            }
            Drag::Crop | Drag::Edge(_) => {
                let Some(crop) = g.crop() else {
                    return;
                };
                if crop == g.draft.crop {
                    return;
                }
                g.draft.crop = crop;
                self.fit();
                self.choose(Tool::Select);
            }
            Drag::Draw if !g.draft.layers.last().is_some_and(Mark::drawable) => return,
            Drag::Endpoint { index, .. } | Drag::Resize { index, .. } if !g.draft.layers[index].drawable() => return,
            _ if g.draft.layers == self.document.picture.layers => return,
            _ => {}
        }
        self.document.commit(g.draft);
    }

    pub fn cancel(&mut self) {
        if let Some(Gesture {
            kind: Drag::Pan(origin),
            ..
        }) = self.gesture.take()
        {
            self.pan = origin;
        }
        self.choose(Tool::Select);
    }
}
