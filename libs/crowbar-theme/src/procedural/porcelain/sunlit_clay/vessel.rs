// SPDX-License-Identifier: MIT

use super::{Frame, Rgb, SCALE, TOP, band, bell, ease, hex};
use crate::procedural::porcelain::HEIGHT;

pub(super) const JAR: Vessel = Vessel {
    center: (1625.0, 590.0),
    rim: 14.0,
    shadow: 0x8f928d,
    light: 0xfffff6,
    stripe: 0x244760,
    bands: &[(11.0, 14.0), (20.0, 21.5), (452.0, 455.0)],
    opacity: 0.76,
    profile: &[
        (0.0, 60.0),
        (8.0, 60.0),
        (36.0, 57.0),
        (72.0, 64.0),
        (101.0, 98.0),
        (150.0, 171.0),
        (210.0, 204.0),
        (267.0, 213.0),
        (336.0, 201.0),
        (399.0, 169.0),
        (452.0, 118.0),
        (462.0, 111.0),
        (472.0, 111.0),
    ],
};

pub(super) const BOWL: Vessel = Vessel {
    center: (1284.0, 972.0),
    rim: 19.0,
    shadow: 0x131f29,
    light: 0x597887,
    stripe: 0xc8ac7b,
    bands: &[(13.0, 15.0)],
    opacity: 0.85,
    profile: &[
        (0.0, 170.0),
        (12.0, 169.0),
        (64.0, 149.0),
        (99.0, 120.0),
        (123.0, 81.0),
        (130.0, 65.0),
        (136.0, 63.0),
        (143.0, 63.0),
    ],
};

pub(super) struct Vessel {
    center: (f32, f32),
    rim: f32,
    shadow: u32,
    light: u32,
    stripe: u32,
    bands: &'static [(f32, f32)],
    opacity: f32,
    profile: &'static [(f64, f64)],
}

pub(super) struct Section {
    y: f32,
    radius: f32,
    slope: f32,
}

impl Vessel {
    fn foot(&self) -> (f32, f32) {
        let (height, width) = self.profile[self.profile.len() - 1];
        (height as f32, width as f32)
    }

    fn tangent(&self, i: usize) -> f64 {
        let segment = |j| {
            let (h0, r0) = self.profile[j];
            let (h1, r1) = self.profile[j + 1];
            (h1 - h0, (r1 - r0) / (h1 - h0))
        };
        if i == 0 {
            return segment(i).1;
        }
        if i + 1 == self.profile.len() {
            return segment(i - 1).1;
        }
        let (a, left) = segment(i - 1);
        let (b, right) = segment(i);
        (b * left + a * right) / (a + b)
    }

    fn radius(&self, y: f64) -> f32 {
        let i = self
            .profile
            .partition_point(|&(height, _)| height < y)
            .clamp(1, self.profile.len() - 1)
            - 1;
        let (h0, r0) = self.profile[i];
        let (h1, r1) = self.profile[i + 1];
        let t = ((y - h0) / (h1 - h0)).clamp(0.0, 1.0);
        let radius = r0 + (r1 - r0) * t * t * (3.0 - 2.0 * t);
        let curve = t * (1.0 - t) * (h1 - h0) * ((1.0 - t) * self.tangent(i) - t * self.tangent(i + 1));
        (radius + curve) as f32
    }

    pub(super) fn sections(&self, frame: &Frame<'_>) -> Option<Vec<Section>> {
        let mut rows = Vec::new();
        rows.try_reserve_exact(frame.height).ok()?;
        for row in 0..frame.height {
            frame.check()?;
            let y = (frame.y(row) * HEIGHT - TOP as f32) / SCALE as f32 - self.center.1;
            let sample = |offset| self.radius(f64::from(y) + offset / SCALE);
            rows.push(Section {
                y,
                radius: sample(0.0),
                slope: (sample(1.0) - sample(-1.0)) * 0.5,
            });
        }
        Some(rows)
    }

    pub(super) fn shadow(&self, color: Rgb, x: f32, y: f32) -> Rgb {
        let (height, width) = self.foot();
        let x = x - self.center.0;
        let y = y - (self.center.1 + height);
        let reach = x.max(0.0);
        let offset = (y - reach * 0.12) / (width * 0.41 + reach * 0.09);
        if offset.abs() > 3.25 && y.abs() > self.rim * 16.0 {
            return color;
        }
        let cast = bell(offset * offset) * bell((reach / (5.0 * width)).powi(2)) * ease((x + width) / width);
        let contact = (x / width).hypot(y / self.rim);
        let shade = 0.34 * cast + 0.58 * bell(contact / 1.48) + 0.35 * bell((contact - 1.0) * 7.0);
        color.mix(hex(0x4a3723), shade.min(0.96))
    }

    pub(super) fn glaze(&self, color: Rgb, x: f32, section: &Section) -> Rgb {
        let Section { y, radius, slope } = *section;
        let bottom = self.foot().0;
        let x = x - self.center.0;
        if y <= -0.5 || y >= bottom + self.rim + 0.5 || x.abs() >= radius + 0.5 {
            return color;
        }
        let u = (x / radius).clamp(-1.0, 1.0);
        let z = (1.0 - u * u).sqrt();
        let line = y - self.rim * z;
        let diffuse = (0.45 * z - 0.72 * u + 0.57 * slope) / (1.0 + slope * slope).sqrt();
        let value = 0.08
            + 0.84 * ease((diffuse + 0.43) / 1.31)
            + 0.22 * bell((u - 0.9) * 7.0)
            + 0.05 * bell((u + 1.0) * 14.0)
            + 0.1 * bell((y - bottom + 40.0) / 43.0)
            - 0.21 * bell((y - bottom) / 21.0)
            + 0.006 * (line * 0.57).sin()
            + 0.005 * (line * 1.34).cos();
        let reflection =
            band(u, -0.61, -0.32, 0.065) * band(slope, 0.05, 1.03, 0.22) * (1.0 - band(u, -0.46, -0.42, 0.017));
        let ceramic = hex(self.shadow)
            .mix(hex(self.light), value)
            .mix(hex(0xfffef5), reflection * 0.53)
            .mix(hex(0x3b352b), 0.46 * bell((line - bottom) / 5.0));
        let mask = ease(radius - x.abs() + 0.5) * band(line, 0.0, bottom, 1.0);
        let stripes = self.bands.iter().map(|&(a, b)| band(line, a, b, 1.0)).sum::<f32>();
        color
            .mix(ceramic, mask)
            .mix(hex(self.stripe), stripes * mask * self.opacity)
    }
}
