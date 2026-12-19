// SPDX-License-Identifier: MIT

use crowbar_theme::editing::{MAX_CHROMA, max_srgb_chroma, oklch_to_rgb, rgb_to_oklch};
use gpui::{Bounds, Modifiers, Pixels, Point};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Part {
    Plane,
    Hue,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Selection {
    pub(super) rgb: u32,
    pub(super) lightness: f64,
    pub(super) chroma: f64,
    pub(super) hue: f64,
}

impl Selection {
    pub(super) fn sync(self, rgb: u32) -> Self {
        if self.rgb == rgb {
            return self;
        }
        let [lightness, chroma, hue] = rgb_to_oklch(rgb);
        Self {
            rgb,
            lightness,
            chroma,
            hue: if chroma < 1e-7 { self.hue } else { hue },
        }
    }

    fn clamped(self) -> Self {
        let hue = self.hue.clamp(0., 360.);
        let lightness = self.lightness.clamp(0., 1.);
        let chroma = self.chroma.clamp(0., max_srgb_chroma(lightness, hue));
        let rgb = oklch_to_rgb(lightness, chroma, hue).rgb;
        Self {
            rgb,
            lightness,
            chroma,
            hue,
        }
    }

    pub(super) fn step(mut self, part: Part, key: &str, modifiers: Modifiers) -> Option<Self> {
        if modifiers.modified() && modifiers != Modifiers::shift() {
            return None;
        }
        let step = if modifiers.shift { 10. } else { 1. };
        match (part, key) {
            (Part::Plane, "left") => self.chroma -= 0.002 * step,
            (Part::Plane, "right") => self.chroma += 0.002 * step,
            (Part::Plane, "down") => self.lightness -= 0.01 * step,
            (Part::Plane, "up") => self.lightness += 0.01 * step,
            (Part::Plane, "home") => self.chroma = 0.,
            (Part::Plane, "end") => self.chroma = MAX_CHROMA,
            (Part::Hue, "left" | "down") => self.hue -= step,
            (Part::Hue, "right" | "up") => self.hue += step,
            (Part::Hue, "home") => self.hue = 0.,
            (Part::Hue, "end") => self.hue = 360.,
            (Part::Hue, "pageup") => self.hue += 30.,
            (Part::Hue, "pagedown") => self.hue -= 30.,
            _ => return None,
        }
        Some(self.clamped())
    }

    pub(super) fn position(self, part: Part) -> (f32, f32) {
        match part {
            Part::Plane => ((self.chroma / MAX_CHROMA) as f32, (1. - self.lightness) as f32),
            Part::Hue => ((self.hue / 360.) as f32, 0.5),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Drag {
    pub(super) part: Part,
    pub(super) bounds: Bounds<Pixels>,
    pub(super) start: Selection,
}

impl Drag {
    pub(super) fn at(self, point: Point<Pixels>) -> Selection {
        let x = f64::from((point.x - self.bounds.left()) / self.bounds.size.width.max(gpui::px(1.)));
        let y = f64::from((point.y - self.bounds.top()) / self.bounds.size.height.max(gpui::px(1.)));
        match self.part {
            Part::Plane => Selection {
                lightness: 1. - y,
                chroma: x * MAX_CHROMA,
                ..self.start
            },
            Part::Hue => Selection {
                hue: x * 360.,
                ..self.start
            },
        }
        .clamped()
    }
}
