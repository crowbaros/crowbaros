// SPDX-License-Identifier: MIT

use super::{Column, Rgb, Study, clamp, falloff, noise, random, smooth, wave};

impl Study {
    pub(super) fn ridges(&self, x: f32) -> [f32; 7] {
        let count = 3 + self.detail * 2;
        let mut lines = [0.; 7];
        for (i, line) in lines.iter_mut().take(count).enumerate() {
            let k = i as f32 / (count - 1) as f32;
            let seed = self.seed.wrapping_add(i as u32);
            let pitch = 2.8 + 2. * random(seed, 1, 2);
            let mut h = 0.0;
            let mut scale = pitch;
            let mut amplitude = 0.16;
            for octave in 0..(6 + self.detail) {
                let a = x * scale + self.phase;
                let j = a.floor() as i32;
                let t = a - a.floor();
                let value = random(seed, j, octave as i32) * (1. - t) + random(seed, j + 1, octave as i32) * t;
                h += (value - 0.5) * amplitude;
                scale *= 2.12;
                amplitude *= 0.55;
            }
            let slope = 0.09 * wave(x * 0.64 + self.phase + i as f32 * 0.37);
            let low = self.horizon + 0.095 + (0.77 - self.horizon) * k;
            *line = low + h + slope * (0.42 + 0.6 * k) - 0.22 * x.abs().min(0.86);
        }
        lines
    }

    pub(super) fn landscape(&self, column: &Column, y: f32) -> Rgb {
        let x = column.x;
        let v = y - self.horizon;
        let day = smooth(-0.56, 0.22, v);
        let sun = self.gold.mix(self.light, 0.24);
        let high = self.paper.mix(self.sky, 0.085 + 0.34 * day);
        let mut color = high.mix(self.accent, 0.39 * day);
        let glow = falloff(x * 1.88, (v - 0.05) * 3.8);
        color = color.mix(self.plum, 0.24 * day + 0.16 * glow);
        color = color.mix(sun, 0.62 * glow);
        let rim = (x * x + v * v).sqrt() - 0.108 * self.size;
        let disk = sun.mix(self.light, 0.52 * smooth(0.1, -0.1, v));
        color = color.mix(disk, self.cover(rim));
        let cloud = noise(self.seed, x * 4.4, v * 53.);
        color = color.mix(self.ink, 0.105 * day * smooth(0.07, 0.47, cloud));
        let count = 3 + self.detail * 2;
        let drift = 0.036 * wave(x * 0.83 + self.phase) + 0.017 * cloud;
        for (i, &ridge) in column.lines.iter().take(count).enumerate() {
            let k = i as f32 / (count - 1) as f32;
            let base = self.horizon + 0.1 + (0.77 - self.horizon) * k;
            let fog = smooth(-0.08, 0.1, y - base + drift) * (1. - k);
            let stone = self.sky.mix(self.accent, 0.14 + 0.68 * k);
            let face = stone.mix(self.plum, 0.24 * (1. - k)).mix(sun, glow * 0.32);
            let depth = 0.49 * (1. - k) + 0.21 * fog + 0.035;
            color = color.mix(self.paper.mix(face, depth), self.cover(ridge - y));
        }
        color
    }

    pub(super) fn crests(&self, x: f32) -> [f32; 7] {
        let mut lines = [0.; 7];
        for (i, sample) in lines.iter_mut().take(3 + 2 * self.detail).enumerate() {
            let k = i as f32 / (2 + self.detail * 2) as f32;
            let phase = self.phase + 0.24 * k;
            let rise = wave(x * (0.55 + self.tilt * 0.35) + phase);
            let ripple = wave(x * 1.17 + 0.6 - k * 0.16 + self.phase);
            *sample = self.horizon + 0.34 * k + self.size * (0.156 * rise + 0.064 * ripple);
        }
        lines
    }

    pub(super) fn waves(&self, column: &Column, y: f32) -> Rgb {
        let x = column.x;
        let light = falloff(x * 1.22, (y - self.horizon - 0.1) * 1.6);
        let mut color = self.paper.mix(self.sky, 0.16 * light);
        let count = 3 + 2 * self.detail;
        for (i, &edge) in column.lines.iter().take(count).enumerate() {
            let k = i as f32 / (count - 1) as f32;
            let d = y - edge;
            let height = 0.27 - 0.09 * k;
            if d < -self.pixel || d > height {
                continue;
            }
            let t = clamp(d / height);
            let hue = self
                .plum
                .mix(self.accent, smooth(0., 0.65, k))
                .mix(self.sky, smooth(0.62, 1., k));
            let sheen = 0.68 + 0.32 * wave(x * 0.59 + 0.07 + self.phase - 0.21 * k);
            let silk = hue.mix(self.paper, 0.95 * smooth(0., 0.68, t));
            let lip = 0.85 * self.keyline(d, 0.0026) + 0.25 * falloff(0., t * 38.);
            let face = silk.mix(self.ink, lip);
            let fade = (1. - t) * (0.22 + 0.76 * light) * (0.35 + 0.65 * sheen);
            color = color.mix(face, fade * self.cover(-d));
        }
        color
    }
}
