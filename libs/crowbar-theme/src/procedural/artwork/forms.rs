// SPDX-License-Identifier: MIT

use super::{Rgb, Study, clamp, falloff, random, smooth};

impl Study {
    pub(super) fn geometry(&self, x: f32, y: f32) -> Rgb {
        let u = (x + self.tilt * y * 0.38) / self.size;
        let v = (y - self.tilt * x * 0.38) / self.size;
        let circle = |a: f32, b: f32| ((u - a).powi(2) + (v - b).powi(2)).sqrt();
        let r = circle(0., 0.);
        let mut color = self.paper.mix(self.sky, 0.13 * falloff(x, y * 1.5));
        let radius = 0.232 + self.phase * 0.047;
        let offset = 0.09 + 0.12 * self.phase;
        for i in 0..=self.detail {
            let orbit = radius + 0.038 + 0.025 * i as f32;
            color = color.mix(self.accent, 0.68 * self.keyline(r - orbit, 0.0016));
        }
        let disc = self.gold.mix(self.plum, smooth(-radius, radius, v));
        color = color.mix(disc, self.cover(r - radius));
        let arch = ((u + offset).powi(2) + (v - 0.06).min(0.).powi(2)).sqrt();
        let screen = self.cover((arch - 0.145).max(v - 0.37));
        let glaze = self.accent.mix(self.sky, smooth(-0.07, 0.34, v));
        color = color.mix(glaze, screen * 0.84);
        let angle = 0.72 + 0.47 * self.phase;
        let fold = v + angle * u - 0.16;
        let cut = self.cover(-fold) * self.cover(r - radius);
        color = color.mix(self.sky.mix(self.paper, 0.57), cut);
        let shade = self.cover((v - 0.37).max(-fold).max(u.abs() - 0.36));
        color = color.mix(self.plum.mix(self.paper, 0.49), shade * (0.58 + 0.35 * screen));
        let n = [3., 8., 14.][self.detail];
        let stripe = (fold / 0.012).round().clamp(1., n);
        let line = self.keyline(fold - 0.012 * stripe, 0.002);
        let inside = self.cover(circle(0.15, 0.13) - 0.21);
        color = color.mix(self.ink, 0.51 * line * inside);
        let satellite = circle(0.335, -0.094 - 0.06 * self.phase);
        color.mix(self.accent, self.cover(satellite - 0.033))
    }

    pub(super) fn patterns(&self, x: f32, y: f32) -> Rgb {
        let pitch = [0.153, 0.101, 0.069][self.detail] * self.size;
        let u = (x + self.tilt * y) / pitch + 0.5;
        let v = (y - self.tilt * x) / pitch + 0.5;
        let choice = random(self.seed, u.floor() as i32, v.floor() as i32);
        let (a, b) = (u - u.floor(), v - v.floor());
        let a = if choice > 0.5 { 1. - a } else { a };
        let distance = ((a * a + b * b).min((1. - a).powi(2) + (1. - b).powi(2))).sqrt();
        let d = (distance - 0.5).abs() * pitch;
        let weight = falloff(x * 1.48, y * 1.55);
        let tint = self.accent.mix(self.sky, clamp(0.4 + self.tilt + y));
        let color = if choice < 0.08 {
            self.gold
        } else if choice > 0.82 {
            self.plum
        } else {
            tint
        };
        let ribbon = self.cover(d - 0.105 * pitch);
        let border = self.keyline(d - 0.17 * pitch, 0.025 * pitch);
        let mask = 0.13 + weight * (0.63 + 0.24 * choice);
        let bg = self.paper.mix(self.sky, 0.17 * weight);
        bg.mix(color, mask * (0.85 * ribbon + 0.76 * border))
    }
}
