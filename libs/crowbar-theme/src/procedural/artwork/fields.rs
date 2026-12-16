// SPDX-License-Identifier: MIT

use super::{Rgb, Study, clamp, falloff, noise, smooth, wave};

impl Study {
    pub(super) fn gradient(&self, x: f32, y: f32) -> Rgb {
        let u = x + self.tilt * y;
        let v = y - self.tilt * x;
        let bow = v + 0.32 * u * u - 0.1 * wave(u * 0.56 + self.phase);
        let mut color = self.paper.mix(self.sky, 0.48 * falloff(u + 0.55, (bow - 0.1) * 2.4));
        color = color.mix(self.plum, 0.68 * falloff((u - 0.2) * 1.4, (v - 0.32) * 2.8));
        let folds = 1 + self.detail;
        for i in 0..folds {
            let k = i as f32;
            let edge = bow + 0.11 * k + 0.055 * wave(0.6 * u + k * 0.27 + self.phase);
            let glow = falloff((u + 0.21 * k) * 1.9, edge * (3.5 + k * 2.));
            let opacity = 0.95 - 0.55 * smooth(-0.055, 0.055, edge);
            color = color.mix(self.accent.mix(self.sky, 0.28 * k), opacity * glow);
        }
        color.mix(self.gold, 0.48 * falloff((u + 0.3) * 3., (bow - 0.115) * 8.))
    }

    pub(super) fn contours(&self, x: f32, y: f32) -> Rgb {
        let u = (x + 0.15 * y) / self.size;
        let v = y - self.tilt * x;
        let rough = |f, n| noise(self.seed ^ n, u * f + 0.37, v * f + 0.12);
        let bend = 0.25 * rough(3.2, 103) + 0.062 * rough(7.5, 71) + 0.018 * rough(17., 53);
        let r = ((u * 0.73 + bend).powi(2) + (v + bend * 0.7).powi(2)).sqrt();
        let altitude = 0.9 - r + 0.14 * rough(2.6, 13) + 0.018 * rough(11., 29);
        let level = altitude * [20., 33., 49.][self.detail];
        let highlight = level.floor().rem_euclid(5.) < 1.;
        let line = (level - level.round()).abs();
        let softness = (self.pixel * [26., 42., 62.][self.detail]).clamp(0.014, 0.48);
        let thickness = if highlight { 0.059 } else { 0.024 };
        let mask = smooth(thickness + softness, thickness - softness, line) * clamp(thickness * 2. / softness);
        let base = self.sky.mix(self.accent, smooth(0.24, 0.9, altitude));
        let slope = 0.55 * smooth(-0.1, 1., altitude) + 0.04 * level.floor().rem_euclid(5.);
        let color = self.paper.mix(base, slope);
        let line_color = if highlight {
            self.gold
        } else {
            self.accent.mix(self.ink, 0.34)
        };
        color.mix(line_color, (0.1 + 0.8 * smooth(-0.15, 0.7, altitude)) * mask)
    }

    pub(super) fn grain(&self, x: f32, y: f32, grain: f32) -> Rgb {
        let u = (x + y * self.tilt) / self.size;
        let v = y - self.tilt * x;
        let depth = [2., 4., 7.][self.detail];
        let r = (u * u + v * v).sqrt();
        let mist = noise(self.seed, u * depth, v * depth);
        let strata = noise(self.seed ^ 87, u * 9., (v + 0.4 * u * u) * depth * 4.);
        let fade = smooth(0.68, 0., r + 0.15 * mist);
        let horizon = v + 0.23 * u - 0.095 * wave(u * 0.82 + self.phase) + 0.12 * mist + 0.055 * strata;
        let light = falloff(u * 2.7, (horizon + 0.055) * 7.5);
        let disk = smooth(0.19, 0.16, r + 0.028 * mist + 0.018 * strata);
        let hue = self.sky.mix(self.plum, smooth(-0.19, 0.24, horizon));
        let dust = smooth(-0.48, 0.4, grain + 0.38 * strata);
        let core = self.gold.mix(self.accent, smooth(-0.08, 0.1, horizon + 0.15 * grain));
        let color = hue.mix(core, clamp(disk + light * 0.8));
        let scatter = (0.25 + 0.72 * fade) * (dust - 0.5);
        let amount = 0.045 + 0.47 * fade + 0.3 * disk + 0.24 * light + 0.15 * mist + scatter;
        self.paper.mix(color, clamp(amount))
    }
}
