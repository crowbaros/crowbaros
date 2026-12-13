// SPDX-License-Identifier: MIT

use super::{
    Frame, Patch, Random, Study, bloom,
    color::{Rgb, bell, clamp, ramp, rgb, smooth, unit},
    shape,
};

const CX: f32 = 0.594;
const CY: f32 = 0.36;

fn sparks(frame: &Frame<'_>, rng: &mut Random) -> Option<Patch> {
    let mut sparks = Patch::new(frame, 0.46..0.73, 0.2..0.4)?;
    let bounds = sparks.bounds(frame);
    for _ in 0..720 {
        frame.check()?;
        let rise = (rng.exponential() * 0.026).min(0.125);
        let span = rng.normal64() * 0.026;
        let start = 0.594 + rng.normal64() * 0.007;
        let t = rng.uniform();
        let x = start + span * t;
        let y = 0.36 - rise * 4.0 * t * (1.0 - t);
        let energy = (70.0 + 185.0 * rng.uniform()) as u8;
        let a = sparks.local(frame.project(x, y));
        let b = sparks.local(frame.project(x + span * 0.012, y - rise * (1.0 - 2.0 * t) * 0.048));
        let width = if energy > 225 { 2.0 } else { 1.0 };
        shape::stroke(
            &bounds,
            &mut sparks.values,
            a,
            b,
            ((width * frame.full_height / 1440.0).round() as i32).max(1),
            energy,
        )?;
    }
    Some(sparks)
}

fn mountains(frame: &Frame<'_>, study: &mut Study<'_>) -> Option<[Vec<f32>; 3]> {
    let mut ridges = [
        study.profile(10, 7, 0.53)?,
        study.profile(11, 7, 0.53)?,
        study.profile(12, 7, 0.53)?,
    ];
    for (index, profile) in ridges.iter_mut().enumerate() {
        let i = index as f32;
        let tilt = if index == 0 { 0.1 } else { -0.08 };
        for (col, ridge) in profile.iter_mut().enumerate() {
            let x = frame.x(col);
            *ridge = 0.51 + 0.046 * i + 0.021 * *ridge + (0.028 * (13.0 * x + i * 1.7).sin() + tilt * (x - 0.5));
        }
    }
    Some(ridges)
}

fn crater(frame: &Frame<'_>, study: &mut Study<'_>) -> Option<Vec<f32>> {
    let mut profile = study.profile(42, 6, 0.59)?;
    for (col, lip) in profile.iter_mut().enumerate() {
        let distance = frame.x(col) - CX;
        let slope = 0.414 * (1.0 - (-3.05 * (distance.abs() - 0.016).max(0.0)).exp());
        *lip = CY
            + slope
            + *lip * (0.0031 + 0.029 * slope)
            + slope * (0.056 * (41.0 * distance).sin() + 0.042 * (29.0 * distance).cos());
    }
    Some(profile)
}

fn channels(base: f32) -> [(f32, f32, f32); 8] {
    let t = clamp(base / 0.295);
    [
        (-0.74, 0.76, 0.0008),
        (-0.54, 0.91, 0.0016),
        (-0.42, 1.32, 0.0032),
        (-0.33, 0.81, 0.0009),
        (-0.15, 0.62, 0.0012),
        (0.084, 0.93, 0.0016),
        (0.31, 0.66, 0.0008),
        (0.44, 0.46, 0.0014),
    ]
    .map(|(angle, length, width)| {
        let center = angle * base * (0.76 + 0.24 * t) - 0.009 * t * (t * 16.0 + angle * 18.0).sin();
        (center, width, smooth(length, length * 0.7, t))
    })
}

struct Point {
    x: f32,
    y: f32,
    radial: f32,
    haze: f32,
    wind: f32,
    grain: f32,
    erosion: f32,
}

impl Point {
    fn sky(&self, sky: Rgb, clouds: f32, smoke: f32, sparks: Rgb, ridges: [f32; 3]) -> Rgb {
        let mut sky = sky + rgb(9, 8, 7) * (self.haze * 0.75 + clouds);
        let rise = (CY - self.y).max(0.0);
        let drift = self.x - CX + 1.2 * rise.powf(1.35) + (0.01 + 0.065 * rise) * self.wind;
        let mass = drift.abs() / (0.025 + 0.37 * rise) + 0.27 * smoke + 0.15 * clouds;
        let plume = smooth(1.66, 0.5, mass) * smooth(CY + 0.02, CY - 0.03, self.y);
        let ash = rgb(17, 17, 23) * (1.24 + 0.19 * smoke + 0.1 * self.wind)
            + rgb(90, 28, 13) * (bell(rise / 0.19) * (0.66 + 0.3 * smoke + 0.2 * self.wind));
        sky = sky.mix(ash, plume);
        sky += rgb(91, 11, 0) * (bell(self.radial / 0.19) * (0.9 + 0.17 * smoke));
        sky += rgb(206, 45, 1) * (bell(self.radial / 0.085) * (0.87 + 0.29 * smoke));
        sky += rgb(255, 91, 12) * bell(self.radial / 0.031) + sparks;
        let colors = [rgb(144, 87, 84), rgb(91, 60, 70), rgb(54, 43, 57)];
        for (index, ridge) in ridges.into_iter().enumerate() {
            let i = index as f32;
            let mist = smooth(0.455 + i * 0.055, 0.635 + i * 0.041, self.y + 0.008 * self.haze);
            let rocks = colors[index].mix(rgb(238, 127, 84), mist * 0.68);
            sky = sky.mix(rocks, smooth(-0.001, 0.001, self.y - ridge));
        }
        sky
    }

    fn cone(&self, profile: &[f32]) -> Rgb {
        let base = self.y - CY;
        let bearing = (self.x - CX) / (base + 0.03).max(0.028);
        let flutes = bearing + 0.025 * self.erosion + 0.04 * self.wind;
        let pos = clamp((flutes + 2.0) * 0.25) * (profile.len() - 1) as f32;
        let i = pos as usize;
        let rock = profile[i] + (profile[(i + 1).min(profile.len() - 1)] - profile[i]) * pos.fract();
        let face = 0.28
            + 0.1 * self.erosion
            + 0.14 * rock
            + 0.04 * self.grain
            + smooth(0.2, 1.2, bearing) * (0.34 + 0.19 * rock + 0.11 * self.wind);
        rgb(38, 32, 41) * face
            + rgb(7, 7, 12)
            + rgb(53, 11, 2) * (bell(self.radial / 0.126) * (0.7 + 0.29 * rock))
            + rgb(111, 56, 43) * (smooth(0.15, 0.36, base + 0.013 * self.haze) * 0.42)
    }

    fn stream(&self, lip: f32, channels: &[(f32, f32, f32)]) -> f32 {
        let distance = self.x - CX;
        let mut stream = 0.0_f32;
        if self.y > lip - 0.004 {
            let offset = distance + 0.004 * self.wind + 0.0021 * self.erosion;
            for &(center, width, flow) in channels {
                stream = stream.max(bell((offset - center) / width) * flow);
            }
            stream *= smooth(-0.004, 0.002, self.y - lip);
        }
        stream + 1.4 * bell((self.y - lip) / 0.005) * bell(distance / 0.022)
    }

    fn plain(&self, shore: f32, bed: f32) -> (Rgb, f32) {
        let z = self.y - 0.653;
        let bend = 56.0 * z - 0.14 - 14.0 * z * z;
        let meander = 0.47 - 0.77 * z + (0.023 + z * 0.39) * bend.sin();
        let bank = (self.x - meander + 0.006 * self.haze + 0.005 * self.erosion + 0.004 * bed).abs();
        let width = (0.006 + 0.124 * z).max(0.004) * (1.0 + 1.4 * bend.cos().powi(2));
        let mut flow = smooth(1.1, 0.53, bank / width);
        flow *= 1.0 - 0.86 * smooth(1.06, 1.91, 0.61 * self.grain + 0.54 * bed + 0.45 * self.erosion);
        let braid = bank / width + 0.22 * self.wind + bed * 0.097;
        flow += 0.73 * bell((braid - 1.51) / 0.17) * smooth(-0.35, 0.89, self.haze);
        let light = bell(bank / (width + 0.065)) * (0.71 + 0.31 * bed + 0.19 * self.grain);
        let plain = rgb(19, 15, 19) * (0.78 + 0.21 * self.haze + 0.11 * self.grain)
            + rgb(39, 20, 19) * bell((self.y - shore) / 0.073)
            + rgb(32, 5, 0) * light;
        (plain, flow)
    }

    fn foreground(&self, mut canvas: Rgb, crests: [f32; 3]) -> [u8; 4] {
        let mut transmission = 1.0;
        for (index, perturbation) in crests.into_iter().enumerate() {
            let side = if index == 1 { -1.0 } else { 1.0 };
            let crest = 0.807 + index as f32 * 0.105 - side * 0.5 * (self.x - 0.5) + perturbation * 0.016;
            let opacity = smooth(-0.001, 0.001, self.y - crest);
            if opacity <= 0.0 {
                continue;
            }
            let i = index as u8;
            let mut ridge = rgb(15 - 5 * i, 14 - 4 * i, 22 - 7 * i) * (1.09 + 0.11 * self.wind + 0.11 * self.grain);
            let rim = bell((self.y - crest) / 0.032) * bell((self.x - 0.46) / 0.135);
            ridge +=
                rgb(25, 5, 1) * (rim * smooth(0.925, 0.79, self.y) * (0.61 + 0.32 * self.grain + 0.22 * self.erosion));
            canvas = canvas.mix(ridge, opacity);
            transmission *= 1.0 - opacity;
        }
        canvas.layer(transmission)
    }
}

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut study = Study::new(frame, 9102);
    let mut haze = study.noise(8, 6, 0.57, 5.0)?;
    let mut clouds = study.noise(5, 7, 0.57, 2.0)?;
    let mut wind = study.noise(7, 7, 0.61, 1.0)?;
    let mut smoke = study.noise(16, 6, 0.6, 1.0)?;
    let droplets = sparks(frame, &mut study.rng)?;
    let glow = droplets.glow(frame, 0.004)?;
    let ridges = mountains(frame, &mut study)?;
    let lip = crater(frame, &mut study)?;
    let mut grain = study.noise(81, 4, 0.66, 1.0)?;
    let mut erosion = study.noise(22, 6, 0.64, 1.0)?;
    let width = frame.full_width.round();
    let flutes = study.profile_at(66, 5, 0.64, width as usize, width)?;
    let shore = study.profile(8, 7, 0.61)?;
    let mut bed = study.noise(63, 5, 0.62, 4.0)?;
    let crests = [
        study.profile(8, 9, 0.6)?,
        study.profile(8, 9, 0.6)?,
        study.profile(8, 9, 0.6)?,
    ];

    let mut pixels = frame.output()?;
    let mut streams = frame.plane(0)?;
    for row in 0..frame.height {
        frame.check()?;
        let y = frame.y(row);
        let sky = ramp(
            y,
            &[
                (0.0, rgb(21, 23, 36)),
                (0.28, rgb(58, 57, 78)),
                (0.46, rgb(152, 102, 105)),
                (0.57, rgb(255, 148, 90)),
                (0.68, rgb(245, 142, 88)),
            ],
        );
        let channels = channels(y - CY);
        let haze = haze.row(row)?;
        let clouds = clouds.row(row)?;
        let wind = wind.row(row)?;
        let smoke = smoke.row(row)?;
        let grain = grain.row(row)?;
        let erosion = erosion.row(row)?;
        let bed = bed.row(row)?;
        for col in 0..frame.width {
            let i = row * frame.width + col;
            let x = frame.x(col);
            let point = Point {
                x,
                y,
                radial: ((x - CX) * 1.62).hypot(y - CY),
                haze: haze[col],
                wind: wind[col],
                grain: grain[col],
                erosion: erosion[col],
            };
            let shore = 0.653 + 0.007 * shore[col];
            let valley = smooth(-0.014, 0.016, y - shore);
            let mut canvas = Rgb::default();
            let mut stream = 0.0;
            if valley < 1.0 {
                let cone = smooth(-0.0008, 0.0008, y - lip[col]);
                if cone < 1.0 {
                    let sparks = droplets.index(col, row).map_or_else(Rgb::default, |k| {
                        rgb(240, 113, 29) * unit(droplets.values[k]) + rgb(172, 46, 3) * unit(glow[k])
                    });
                    canvas = point.sky(sky, clouds[col], smoke[col], sparks, ridges.each_ref().map(|p| p[col]));
                }
                if cone > 0.0 {
                    canvas = canvas.mix(point.cone(&flutes), cone);
                }
                stream = point.stream(lip[col], &channels);
            }
            if valley > 0.0 {
                let (plain, flow) = point.plain(shore, bed[col]);
                canvas = canvas.mix(plain, valley);
                stream = stream * (1.0 - valley) + flow * valley;
            }
            stream *= clamp(0.84 + 0.32 * point.grain + 0.22 * point.erosion);
            streams[i] = (255.0 * stream) as u8;
            canvas += rgb(201, 21, 1) * smooth(0.0, 0.7, stream) + rgb(65, 92, 11) * (stream * stream);
            pixels.extend_from_slice(&point.foreground(canvas, crests.each_ref().map(|p| p[col])));
        }
    }
    let mut halo = frame.copy_mask(&streams)?;
    bloom(frame, &mut streams, 0.006)?;
    bloom(frame, &mut halo, 0.036)?;
    for (row, line) in pixels.chunks_exact_mut(frame.width * 4).enumerate() {
        frame.check()?;
        for (col, pixel) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let i = row * frame.width + col;
            let glow = rgb(150, 37, 3) * unit(streams[i]) + rgb(180, 25, 2) * unit(halo[i]);
            let color = Rgb::read(pixel) + glow * unit(pixel[3]);
            *pixel = color.pixel(study.rng.normal());
        }
    }
    Some(pixels)
}
