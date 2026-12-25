// SPDX-License-Identifier: MIT

use crowbar_theme::editing::{MAX_CHROMA, SrgbGamut, chroma_reach, oklch_to_rgb, rgb_to_oklch};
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
    requested_chroma: f64,
}

impl Selection {
    pub(super) fn sync(self, rgb: u32) -> Self {
        if self.rgb == rgb {
            return self;
        }
        let [lightness, chroma, hue] = rgb_to_oklch(rgb);
        let hue = if chroma < 1e-7 { self.hue } else { hue };
        let chroma = SrgbGamut::new(lightness, hue).clamp(chroma);
        Self {
            rgb,
            lightness,
            chroma,
            hue,
            requested_chroma: chroma,
        }
    }

    fn at_chroma(self, chroma: f64) -> Self {
        Self {
            rgb: oklch_to_rgb(self.lightness, chroma, self.hue).rgb,
            chroma,
            ..self
        }
    }

    fn clamped(mut self) -> Self {
        self.hue = self.hue.clamp(0., 360.);
        self.lightness = self.lightness.clamp(0., 1.);
        self.at_chroma(SrgbGamut::new(self.lightness, self.hue).clamp(self.requested_chroma))
    }

    pub(super) fn step(mut self, part: Part, key: &str, modifiers: Modifiers) -> Option<Self> {
        if modifiers.modified() && modifiers != Modifiers::shift() {
            return None;
        }
        let step = if modifiers.shift { 10. } else { 1. };
        match (part, key) {
            (Part::Plane, "left" | "right") => {
                let delta = if key == "left" { -0.002 } else { 0.002 };
                let gamut = SrgbGamut::new(self.lightness, self.hue);
                self.requested_chroma = gamut.step(self.chroma, delta * step);
                return Some(self.at_chroma(self.requested_chroma));
            }
            (Part::Plane, "down") => self.lightness -= 0.01 * step,
            (Part::Plane, "up") => self.lightness += 0.01 * step,
            (Part::Plane, "home") => self.requested_chroma = 0.,
            (Part::Plane, "end") => self.requested_chroma = MAX_CHROMA,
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
            Part::Plane => (
                (self.chroma / chroma_reach(self.hue)).min(1.) as f32,
                (1. - self.lightness) as f32,
            ),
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
                requested_chroma: x.clamp(0., 1.) * chroma_reach(self.start.hue),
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
