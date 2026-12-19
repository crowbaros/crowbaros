// SPDX-License-Identifier: MIT

use crate::{
    color::{Rgb, linear_rgb},
    from_rgb, hex, hsl_to_rgb, parse_hex, rgb_components, rgb_to_hsl,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorFormat {
    Hex,
    Rgb,
    Hsl,
    Oklch,
}

/// An opaque sRGB color and whether it needed a smaller chroma to fit the display gamut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Swatch {
    pub rgb: u32,
    pub gamut_mapped: bool,
}

impl ColorFormat {
    pub const ALL: [Self; 4] = [Self::Hex, Self::Rgb, Self::Hsl, Self::Oklch];

    pub fn label(self) -> &'static str {
        match self {
            Self::Hex => "HEX",
            Self::Rgb => "RGB",
            Self::Hsl => "HSL",
            Self::Oklch => "OKLCH",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Hex => "Use six hex digits, like #49d7e8.",
            Self::Rgb => "Use three whole numbers from 0 to 255.",
            Self::Hsl => "Use hue 0–360, saturation and lightness 0–100%.",
            Self::Oklch => "Use lightness 0–1 or %, chroma 0–0.4 and hue 0–360.",
        }
    }

    pub fn format(self, rgb: u32) -> String {
        match self {
            Self::Hex => hex(rgb),
            Self::Rgb => {
                let (r, g, b) = rgb_components(rgb);
                format!("{r} {g} {b}")
            }
            Self::Hsl => {
                let (h, s, l) = rgb_to_hsl(rgb);
                format!("{} {}% {}%", decimal(h, 3), decimal(s * 100., 3), decimal(l * 100., 3))
            }
            Self::Oklch => {
                let [l, c, h] = oklch(rgb);
                format!("{} {} {}", decimal(l, 5), decimal(c, 6), decimal(h, 3))
            }
        }
    }

    pub fn parse(self, input: &str) -> Result<Swatch, &'static str> {
        let input = input.trim();
        let error = self.hint();
        if input.len() > 96 {
            return Err(error);
        }
        let triple = || components(self.label(), input).ok_or(error);
        let number = |s: &str, limit| bounded(s, limit).ok_or(error);
        let percent = |s: &str| number(s.strip_suffix('%').unwrap_or(s), 100.).map(|n| n / 100.);
        let rgb = match self {
            Self::Hex => parse_hex(input).map_err(|_| error)?,
            Self::Rgb => {
                let [r, g, b] = triple()?.map(|v| v.parse::<u8>().map_err(|_| error));
                from_rgb(r?, g?, b?)
            }
            Self::Hsl => {
                let [h, s, l] = triple()?;
                hsl_to_rgb(number(h, 360.)?, percent(s)?, percent(l)?)
            }
            Self::Oklch => {
                let [l, c, h] = triple()?;
                let l = if l.ends_with('%') { percent(l)? } else { number(l, 1.)? };
                return Ok(from_oklch(l, number(c, MAX_CHROMA)?, number(h, 360.)?));
            }
        };
        Ok(Swatch {
            rgb,
            gamut_mapped: false,
        })
    }
}

fn components<'a>(label: &str, input: &'a str) -> Option<[&'a str; 3]> {
    let values = if let Some((name, rest)) = input.split_once('(') {
        if !label.eq_ignore_ascii_case(name.trim()) {
            return None;
        }
        rest.strip_suffix(')')?
    } else {
        input
    };
    fn three<'a>(mut parts: impl Iterator<Item = &'a str>) -> Option<[&'a str; 3]> {
        let channels = [parts.next()?, parts.next()?, parts.next()?];
        parts.next().is_none().then_some(channels)
    }
    if values.contains(',') {
        three(values.split(',').map(str::trim))
    } else {
        three(values.split_whitespace())
    }
}

fn bounded(input: &str, upper: f64) -> Option<f64> {
    let n = input.parse::<f64>().ok()?;
    (0.0..=upper).contains(&n).then_some(n)
}

fn decimal(n: f64, digits: usize) -> String {
    format!("{n:.digits$}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

pub(super) fn srgb(linear: [f64; 3]) -> u32 {
    let [r, g, b] = linear.map(|v| {
        let v = v.clamp(0., 1.);
        let encoded = if v <= 0.0031308 {
            12.92 * v
        } else {
            1.055 * v.powf(1. / 2.4) - 0.055
        };
        (encoded * 255.).round() as u8
    });
    from_rgb(r, g, b)
}

/// OKLCH lightness, chroma and hue in degrees. Gray has no hue and returns zero.
pub fn oklch(rgb: u32) -> [f64; 3] {
    let [r, g, b] = linear_rgb(rgb);
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    let lightness = 0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s;
    let a = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s;
    let b = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s;
    let chroma = a.hypot(b);
    if chroma < 1e-7 {
        [lightness, 0., 0.]
    } else {
        [lightness, chroma, b.atan2(a).to_degrees().rem_euclid(360.)]
    }
}

/// The horizontal extent of the OKLCH editor.
pub const MAX_CHROMA: f64 = 0.4;

pub(super) struct Hue([f64; 3]);

impl Hue {
    pub(super) fn new(degrees: f64) -> Self {
        let (sin, cos) = degrees.to_radians().sin_cos();
        Self([
            0.3963377774 * cos + 0.2158037573 * sin,
            -0.1055613458 * cos - 0.0638541728 * sin,
            -0.0894841775 * cos - 1.291485548 * sin,
        ])
    }

    pub(super) fn linear(&self, lightness: f64, chroma: f64) -> [f64; 3] {
        Self::channels(self.0.map(|slope| (lightness + chroma * slope).powi(3)))
    }

    fn channels([l, m, s]: [f64; 3]) -> [f64; 3] {
        [
            4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
            -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
            -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
        ]
    }

    pub(super) fn gamut(&self, lightness: f64) -> SrgbGamut {
        if lightness <= 0. || lightness >= 1. {
            return SrgbGamut(vec![(0., 0.)]);
        }
        let mut stops = vec![0., MAX_CHROMA];
        stops.extend(self.channel_extrema(lightness).filter(|&c| c > 0. && c < MAX_CHROMA));
        stops.sort_unstable_by(f64::total_cmp);
        let mut ranges = Vec::new();
        for &[lo, hi] in stops.array_windows() {
            let Some((start, end)) = self.monotone_range(lightness, lo, hi) else {
                continue;
            };
            if let Some((_, last)) = ranges.last_mut()
                && start <= *last
            {
                *last = end;
            } else {
                ranges.push((start, end));
            }
        }
        SrgbGamut(ranges)
    }

    fn monotone_range(&self, lightness: f64, mut start: f64, mut end: f64) -> Option<(f64, f64)> {
        for i in 0..3 {
            let channel = |c| self.linear(lightness, c)[i];
            let (low, high) = if channel(start) < channel(end) {
                (&mut start, &mut end)
            } else {
                (&mut end, &mut start)
            };
            if channel(*low) > 1. || channel(*high) < 0. {
                return None;
            }
            if channel(*low) < 0. {
                *low = edge(*high, *low, |c| channel(c) >= 0.);
            }
            if channel(*high) > 1. {
                *high = edge(*low, *high, |c| channel(c) <= 1.);
            }
        }
        Some((start, end))
    }

    fn channel_extrema(&self, lightness: f64) -> impl Iterator<Item = f64> {
        let cubic = Self::channels(self.0.map(|s| s.powi(3)));
        let square = Self::channels(self.0.map(|s| s * s));
        let linear = Self::channels(self.0);
        (0..3).flat_map(move |i| {
            let (a, b, c) = (cubic[i], square[i], linear[i]);
            let q = -b - (b * b - a * c).sqrt().copysign(b);
            [lightness * q / a, lightness * c / q]
        })
    }
}

fn edge(mut inside: f64, mut outside: f64, fits: impl Fn(f64) -> bool) -> f64 {
    for _ in 0..40 {
        let mid = f64::midpoint(inside, outside);
        if fits(mid) {
            inside = mid;
        } else {
            outside = mid;
        }
    }
    inside
}

/// The selectable chroma intervals at one lightness and hue. Near blue, sRGB can
/// include a second interval beyond a gap where the red channel is negative.
pub struct SrgbGamut(Vec<(f64, f64)>);

impl SrgbGamut {
    pub fn new(lightness: f64, hue: f64) -> Self {
        Hue::new(hue).gamut(lightness)
    }

    pub fn contains(&self, chroma: f64) -> bool {
        self.0.iter().any(|&(lo, hi)| (lo..=hi).contains(&chroma))
    }

    pub(super) fn subpixel_columns(&self, width: usize) -> impl Iterator<Item = usize> {
        let scale = width.saturating_sub(1) as f64 / MAX_CHROMA;
        self.0.iter().filter_map(move |&(lo, hi)| {
            let (left, right) = (lo * scale, hi * scale);
            (left.ceil() > right.floor()).then(|| f64::midpoint(left, right).round() as usize)
        })
    }

    fn neighbors(&self, chroma: f64) -> (f64, f64) {
        let mut previous = 0.;
        for &(start, end) in &self.0 {
            if chroma < start {
                return (previous, start);
            }
            if chroma <= end {
                return (chroma, chroma);
            }
            previous = end;
        }
        (previous, previous)
    }

    /// The nearest displayable chroma, preserving both lightness and hue.
    pub fn clamp(&self, chroma: f64) -> f64 {
        let (lo, hi) = self.neighbors(chroma);
        if chroma - lo <= hi - chroma { lo } else { hi }
    }

    /// Step across any gap in the direction of travel.
    pub fn step(&self, chroma: f64, delta: f64) -> f64 {
        let (lo, hi) = self.neighbors(chroma + delta);
        if delta > 0. { hi } else { lo }
    }
}

/// Chroma at the first sRGB edge from neutral for lightness in 0–1 and hue in degrees.
/// Use `SrgbGamut` to include disconnected colors near blue.
pub fn max_srgb_chroma(lightness: f64, hue: f64) -> f64 {
    SrgbGamut::new(lightness, hue).0.first().map_or(0., |&(_, end)| end)
}

/// Convert OKLCH to sRGB, allowing for rounding of the editor's decimal channels.
pub fn from_oklch(lightness: f64, chroma: f64, hue: f64) -> Swatch {
    let hue = Hue::new(hue);
    let linear = hue.linear(lightness, chroma);
    let fits = linear.iter().all(|v| (-0.00004..=1.00004).contains(v));
    Swatch {
        rgb: srgb(if fits {
            linear
        } else {
            hue.linear(lightness, hue.gamut(lightness).neighbors(chroma).0)
        }),
        gamut_mapped: !fits,
    }
}

/// Nine sRGB tones at even OKLCH lightness intervals, preserving hue.
pub fn ramp(rgb: u32) -> [u32; 9] {
    let [_, chroma, hue] = oklch(rgb);
    std::array::from_fn(|i| from_oklch((i + 1) as f64 / 10., chroma, hue).rgb)
}

pub(super) fn retone(rgb: u32, target: u32) -> Rgb {
    let [_, chroma, hue] = oklch(rgb);
    Rgb::from_color(from_oklch(oklch(target)[0], chroma, hue).rgb)
}
