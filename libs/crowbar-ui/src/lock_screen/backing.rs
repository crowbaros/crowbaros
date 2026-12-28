// SPDX-License-Identifier: MIT

use super::geometry::{Area, Geometry};
use crate::{SampleWallpaper, UiPalette, placed_picture};
use crowbar_theme::{
    accessibility::ContrastMode,
    color::{from_rgb, mix},
    contrast_ratio,
    lock_screen::ClockDim,
    relative_luminance, rgb_components,
    wallpaper::{Fit, Ground, Veil},
};
use gpui::{Div, RenderImage, div, prelude::*, px};
use std::sync::Arc;

const LARGE_TEXT: f64 = 3.;
const TEXT: f64 = 4.5;
const HIGH: f64 = 7.;
const ROUNDING: f64 = 1.04;
const PREFER_THEME: f32 = 14.;
const GROUND_STEPS: u16 = 64;
const MOST_NODES: f32 = 160.;
const NODE: f32 = 6.;
const AROUND_TEXT: f32 = 2.;
const CELL: f32 = 0.3;
const SOFT: f32 = 1.3;

/// The ink of the clock and the date over a wallpaper, and the soft shade that lets them be read.
#[derive(Clone)]
pub struct Backing {
    pub ink: u32,
    shade: Option<Shade>,
}

#[derive(Clone)]
struct Shade {
    area: Area,
    image: Arc<RenderImage>,
}

#[derive(Clone, Copy)]
struct Tone {
    ink: u32,
    luminance: f64,
    light: bool,
}

impl Tone {
    fn new(ink: u32, light: bool, most: f64) -> Self {
        let (extreme, shade) = if light { (0xff_ffff, 0) } else { (0, 0xff_ffff) };
        let ink = if contrast_ratio(ink, shade) >= most * ROUNDING {
            ink
        } else {
            extreme
        };
        Self {
            ink,
            luminance: relative_luminance(ink),
            light,
        }
    }

    fn reads(self, behind: [u8; 3], strength: u8, least: f64) -> bool {
        let under = relative_luminance(shaded(behind, self.light, strength));
        let (over, under) = if self.light {
            (self.luminance, under)
        } else {
            (under, self.luminance)
        };
        over + 0.05 >= least * ROUNDING * (under + 0.05)
    }

    fn strength(self, view: &View, area: Area, least: f64) -> u8 {
        let mut strength = 0;
        view.colors(area, self.light, |color| {
            if self.reads(color, strength, least) {
                return;
            }
            let (mut fails, mut enough) = (strength, u8::MAX);
            while enough - fails > 1 {
                let middle = fails.midpoint(enough);
                if self.reads(color, middle, least) {
                    enough = middle;
                } else {
                    fails = middle;
                }
            }
            strength = enough;
        });
        strength
    }
}

fn dimmed(ink: u32, toward: u32, dim: ClockDim, least: f64) -> u32 {
    if dim.percent() == 0 {
        return ink;
    }
    let target = (contrast_ratio(ink, toward) * (1. - f64::from(dim.percent()) / 100.)).max(least);
    let at = |amount: u8| mix(ink, toward, f64::from(amount) / 255.);
    let (mut enough, mut faint) = (0_u8, u8::MAX);
    while faint - enough > 1 {
        let middle = enough.midpoint(faint);
        if contrast_ratio(at(middle), toward) >= target {
            enough = middle;
        } else {
            faint = middle;
        }
    }
    at(enough)
}

fn shaded(color: [u8; 3], light_ink: bool, strength: u8) -> u32 {
    let (strength, rest) = (u32::from(strength), u32::from(u8::MAX - strength));
    let toward = if light_ink { 0 } else { 255 };
    let [r, g, b] = color.map(|c| ((u32::from(c) * rest + toward * strength + 127) / 255) as u8);
    from_rgb(r, g, b)
}

struct View<'a> {
    wallpaper: &'a SampleWallpaper,
    canvas: [u8; 3],
    display: (f32, f32),
}

fn veiled(color: [u8; 3], veil: Option<Veil>) -> [u8; 3] {
    let Some(veil) = veil else { return color };
    let over: [u8; 3] = rgb_components(veil.color.rgb()).into();
    std::array::from_fn(|i| {
        let (under, over) = (f32::from(color[i]), f32::from(over[i]));
        (under + (over - under) * veil.opacity).round() as u8
    })
}

impl View<'_> {
    fn colors(&self, area: Area, highest: bool, mut each: impl FnMut([u8; 3])) {
        let veil = self.wallpaper.veil;
        if let Some(ground) = self.wallpaper.ground {
            for step in 0..=GROUND_STEPS {
                let along = f32::from(step) / f32::from(GROUND_STEPS);
                let at = (area.y + area.height * along) / self.display.1;
                each(veiled(on_ground(ground, at.clamp(0., 1.)), veil));
            }
            return;
        }
        let picture = self.wallpaper.image.as_ref();
        let Some(texels) = picture.and_then(|(image, own)| Texels::of(image, *own)) else {
            each(veiled(self.canvas, veil));
            return;
        };
        let scale = self.wallpaper.across() / self.display.0;
        let area = area.scaled(scale);
        let display = (self.display.0 * scale, self.display.1 * scale);
        let fit = self.wallpaper.fit;
        let at = fit.place(texels.own, display);
        let inside =
            at.x <= area.x && at.y <= area.y && at.x + at.width >= area.right() && at.y + at.height >= area.bottom();
        if !inside && fit != Fit::Fill {
            each(veiled(self.canvas, veil));
        }
        let span = |from: f32, to: f32, start: f32, length: f32, count: usize| {
            let texel = |place: f32| (place - start) / length * count as f32;
            let first = (texel(from) - 1.5).floor().clamp(0., count as f32) as usize;
            let last = (texel(to) + 1.5).ceil().clamp(0., count as f32) as usize;
            first..last
        };
        let columns = span(area.x, area.right(), at.x, at.width, texels.width);
        let rows = span(area.y, area.bottom(), at.y, at.height, texels.height);
        let mut last = None;
        for row in rows {
            for column in columns.clone() {
                let color = texels.near(column, row, self.canvas, highest);
                if last.replace(color) != Some(color) {
                    each(veiled(color, veil));
                }
            }
        }
    }
}

fn on_ground(ground: Ground, at: f32) -> [u8; 3] {
    let (top, bottom): ([u8; 3], [u8; 3]) = (
        rgb_components(ground.top.rgb()).into(),
        rgb_components(ground.bottom.rgb()).into(),
    );
    std::array::from_fn(|i| {
        let (top, bottom) = (f32::from(top[i]), f32::from(bottom[i]));
        (top + (bottom - top) * at).round() as u8
    })
}

struct Texels<'a> {
    bgra: &'a [[u8; 4]],
    width: usize,
    height: usize,
    own: (f32, f32),
}

impl<'a> Texels<'a> {
    fn of(image: &'a RenderImage, own: (u32, u32)) -> Option<Self> {
        let size = image.size(0);
        let (width, height) = (size.width.0 as usize, size.height.0 as usize);
        let (bgra, _) = image.as_bytes(0)?.as_chunks::<4>();
        (width > 0 && height > 0 && bgra.len() == width * height).then_some(Self {
            bgra,
            width,
            height,
            own: (own.0 as f32, own.1 as f32),
        })
    }

    fn near(&self, column: usize, row: usize, canvas: [u8; 3], highest: bool) -> [u8; 3] {
        let (right, below) = ((column + 1).min(self.width - 1), (row + 1).min(self.height - 1));
        let around = [(column, row), (right, row), (column, below), (right, below)]
            .map(|(column, row)| self.bgra[row * self.width + column]);
        let opaque = around.iter().all(|texel| texel[3] == u8::MAX);
        if opaque && highest {
            let [b, g, r, _] = around[0];
            return [r, g, b];
        }
        std::array::from_fn(|channel| {
            let ends = |of: usize| {
                let values = around.map(|texel| texel[of]);
                let [first, rest @ ..] = values;
                rest.into_iter()
                    .fold((first, first), |(low, high), value| (low.min(value), high.max(value)))
            };
            let (low, high) = ends(2 - channel);
            if opaque {
                return low;
            }
            let (thin, thick) = ends(3);
            let over = |color: u8, alpha: u8| {
                let (color, alpha) = (u32::from(color), u32::from(alpha));
                ((color * alpha + u32::from(canvas[channel]) * (255 - alpha) + 127) / 255) as u8
            };
            let corners = [(low, thin), (low, thick), (high, thin), (high, thick)].map(|(c, a)| over(c, a));
            let [first, rest @ ..] = corners;
            rest.into_iter().fold(
                first,
                |one, other| if highest { one.max(other) } else { one.min(other) },
            )
        })
    }
}

impl Backing {
    /// The theme's own text color, for its plain canvas.
    pub fn plain(palette: &UiPalette, dim: ClockDim) -> Self {
        let least = if palette.contrast == ContrastMode::High {
            HIGH
        } else {
            TEXT
        };
        Self {
            ink: dimmed(palette.text, palette.canvas, dim, least),
            shade: None,
        }
    }

    /// Read the wallpaper behind the clock and the date, and choose the ink that needs the least
    /// shade there. It is the theme's text color unless another needs clearly less. The shade is as
    /// strong as each part of the wallpaper needs. This reads every pixel behind the words, so it
    /// belongs off the frame path.
    pub fn behind(geometry: &Geometry, wallpaper: &SampleWallpaper, palette: &UiPalette, dim: ClockDim) -> Self {
        let (time, date) = if palette.contrast == ContrastMode::High {
            (HIGH, HIGH)
        } else {
            (LARGE_TEXT, TEXT)
        };
        let view = View {
            wallpaper,
            canvas: rgb_components(palette.canvas).into(),
            display: geometry.display,
        };
        let cell = (geometry.time.size * CELL).max(NODE);
        let words: Vec<_> = [
            Some((geometry.time.ink(), time)),
            geometry.date.map(|line| (line.ink(), date)),
        ]
        .into_iter()
        .flatten()
        .flat_map(|(area, least)| cells(around(area, AROUND_TEXT), cell).map(move |part| (part, least)))
        .collect();
        let light = relative_luminance(palette.text) >= relative_luminance(palette.canvas);
        let needs = |tone: Tone| -> Vec<(Area, u8)> {
            words
                .iter()
                .map(|(area, least)| (*area, tone.strength(&view, *area, *least)))
                .collect()
        };
        let mean =
            |needs: &[(Area, u8)]| needs.iter().map(|need| f32::from(need.1)).sum::<f32>() / needs.len().max(1) as f32;
        let own = Tone::new(palette.text, light, date);
        let mut chosen = (own, needs(own));
        if mean(&chosen.1) > 0. {
            let other = Tone::new(palette.canvas, !light, date);
            let others = needs(other);
            if mean(&others) == 0. || mean(&others) + PREFER_THEME < mean(&chosen.1) {
                chosen = (other, others);
            }
        }
        let (tone, normal) = chosen;
        let toward = if tone.light { 0 } else { 0xff_ffff };
        let mut least = date * ROUNDING;
        if !tone.light && dim.percent() > 0 {
            for ((area, ratio), (_, strength)) in words.iter().zip(&normal) {
                view.colors(*area, false, |color| {
                    let behind = shaded(color, false, *strength);
                    least = least.max(contrast_ratio(behind, toward) * ratio * ROUNDING);
                });
            }
        }
        let ink = dimmed(tone.ink, toward, dim, least);
        let shade = if !tone.light || ink == tone.ink {
            normal
        } else {
            needs(Tone::new(ink, tone.light, date))
        };
        Self {
            ink,
            shade: Shade::over(&shade, geometry.time.size, tone.light),
        }
    }

    /// The picture of the shade, which leaves the texture atlas only when it is dropped from it.
    pub fn image(&self) -> Option<&Arc<RenderImage>> {
        self.shade.as_ref().map(|shade| &shade.image)
    }

    pub(super) fn layer(&self, scale: f32) -> Option<Div> {
        let shade = self.shade.as_ref()?;
        let area = shade.area.scaled(scale);
        let size = shade.image.size(0);
        let nodes = (size.width.0 as u32, size.height.0 as u32);
        let display = (nodes.0 as f32, nodes.1 as f32);
        let picture = placed_picture(
            shade.image.clone(),
            nodes,
            Fit::Fill,
            display,
            (area.width, area.height),
        );
        Some(
            div()
                .debug_selector(|| "Lock shade".into())
                .absolute()
                .left(px(area.x))
                .top(px(area.y))
                .w(px(area.width))
                .h(px(area.height))
                .child(picture),
        )
    }
}

fn around(area: Area, by: f32) -> Area {
    Area {
        x: area.x - by,
        y: area.y - by,
        width: area.width + 2. * by,
        height: area.height + 2. * by,
    }
}

fn cells(area: Area, edge: f32) -> impl Iterator<Item = Area> {
    let count = |length: f32| (length / edge).ceil().max(1.) as u16;
    let (columns, rows) = (count(area.width), count(area.height));
    let (width, height) = (area.width / f32::from(columns), area.height / f32::from(rows));
    (0..rows).flat_map(move |row| {
        (0..columns).map(move |column| Area {
            x: area.x + width * f32::from(column),
            y: area.y + height * f32::from(row),
            width,
            height,
        })
    })
}

fn fading(area: Area, (x, y): (f32, f32), soft: f32, strength: u8) -> u8 {
    let beside = (area.x - x).max(x - area.right()).max(0.);
    let above = (area.y - y).max(y - area.bottom()).max(0.);
    let away = (beside.hypot(above) / soft).min(1.);
    (f32::from(strength) * (1. - away * away * (3. - 2. * away))).round() as u8
}

impl Shade {
    fn over(needs: &[(Area, u8)], text: f32, light_ink: bool) -> Option<Self> {
        let needs: Vec<_> = needs.iter().filter(|need| need.1 > 0).copied().collect();
        let words = needs.iter().map(|need| need.0).reduce(|one, other| {
            let (x, y) = (one.x.min(other.x), one.y.min(other.y));
            Area {
                x,
                y,
                width: one.right().max(other.right()) - x,
                height: one.bottom().max(other.bottom()) - y,
            }
        })?;
        let soft = (text * SOFT).clamp(48., 200.);
        let node = NODE.max((words.width.max(words.height) + 2. * soft) / (MOST_NODES - 8.));
        let whole = around(words, soft + 2.5 * node);
        let count = |length: f32| (length / node).ceil() as u32 + 1;
        let (columns, rows) = (count(whole.width), count(whole.height));
        let place = |start: f32, length: f32, at: u32, of: u32| start + length * at as f32 / (of - 1) as f32;
        let color = if light_ink { 0 } else { u8::MAX };
        let mut rgba = Vec::with_capacity(columns as usize * rows as usize * 4);
        for row in 0..rows {
            let y = place(whole.y, whole.height, row, rows);
            for column in 0..columns {
                let x = place(whole.x, whole.width, column, columns);
                let strength = needs
                    .iter()
                    .map(|(area, strength)| fading(around(*area, 1.5 * node), (x, y), soft, *strength));
                rgba.extend_from_slice(&[color, color, color, strength.max().unwrap_or(0)]);
            }
        }
        Some(Self {
            area: whole,
            image: crate::render_image_from_rgba(columns, rows, rgba)?,
        })
    }
}

#[cfg(test)]
mod tests;
