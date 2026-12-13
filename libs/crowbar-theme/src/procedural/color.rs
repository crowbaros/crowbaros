// SPDX-License-Identifier: MIT

use std::ops::{Add, AddAssign, Mul};

#[derive(Clone, Copy, Default)]
pub(super) struct Rgb(f32, f32, f32);

pub(super) fn rgb(r: u8, g: u8, b: u8) -> Rgb {
    Rgb(f32::from(r), f32::from(g), f32::from(b))
}

impl Rgb {
    pub(super) fn radiance(self) -> [u8; 4] {
        let scale = (self.0.max(self.1).max(self.2) / 255.0).ceil().max(1.0);
        let mut pixel = (self * scale.recip()).pixel(0.0);
        pixel[3] = scale as u8;
        pixel
    }

    pub(super) fn layer(self, transmission: f32) -> [u8; 4] {
        let mut pixel = self.pixel(0.0);
        pixel[3] = (transmission * 255.0 + 0.5) as u8;
        pixel
    }

    pub(super) fn read(pixel: &[u8; 4]) -> Self {
        rgb(pixel[0], pixel[1], pixel[2])
    }

    pub(super) fn tint(self, red: f32, green: f32, blue: f32) -> Self {
        Self(self.0 * red, self.1 * green, self.2 * blue)
    }

    pub(super) fn rgb16(self) -> [u16; 3] {
        [self.0, self.1, self.2].map(|c| (c * 257.0 + 0.5) as u16)
    }

    pub(super) fn read16(pixel: [u16; 3]) -> Self {
        let [r, g, b] = pixel.map(|c| f32::from(c) / 257.0);
        Self(r, g, b)
    }

    pub(super) fn mix(self, other: Self, t: f32) -> Self {
        Self(
            self.0 + (other.0 - self.0) * t,
            self.1 + (other.1 - self.1) * t,
            self.2 + (other.2 - self.2) * t,
        )
    }

    pub(super) fn pixel(self, grain: f32) -> [u8; 4] {
        let noise = grain * 1.6;
        let channel = |c: f32| (c + noise + 0.5) as u8;
        [channel(self.0), channel(self.1), channel(self.2), 255]
    }
}

pub(super) fn unit(value: u8) -> f32 {
    f32::from(value) / 255.0
}

impl Add for Rgb {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self(self.0 + other.0, self.1 + other.1, self.2 + other.2)
    }
}

impl AddAssign for Rgb {
    fn add_assign(&mut self, other: Self) {
        *self = *self + other;
    }
}

impl Mul<f32> for Rgb {
    type Output = Self;

    fn mul(self, factor: f32) -> Self {
        Self(self.0 * factor, self.1 * factor, self.2 * factor)
    }
}

pub(super) fn clamp(t: f32) -> f32 {
    t.clamp(0.0, 1.0)
}

pub(super) fn smooth(a: f32, b: f32, t: f32) -> f32 {
    let t = clamp((t - a) / (b - a));
    t * t * (3.0 - 2.0 * t)
}

pub(super) fn bell(t: f32) -> f32 {
    (-t * t).exp()
}

pub(super) fn ramp(t: f32, stops: &[(f32, Rgb)]) -> Rgb {
    let (mut start, mut a) = stops[0];
    for &(end, b) in &stops[1..] {
        if t <= end {
            return a.mix(b, clamp((t - start) / (end - start)));
        }
        (start, a) = (end, b);
    }
    a
}
