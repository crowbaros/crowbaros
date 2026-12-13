// SPDX-License-Identifier: MIT

mod canopy;

use super::{Field, Frame, HEIGHT, Rgb, Study, WIDTH, bell, clamp, field, glow, grain, ink, x, y};
use canopy::Canopy;

const SEED: u32 = 2401;

struct Current {
    u: f32,
    course: f32,
    bank: f32,
}

fn current(x: f32, y: f32, course_noise: f32, creek_noise: f32, width_noise: f32) -> Current {
    let (x, y) = (x - 1280.0, y - 720.0);
    let v = 0.678 * x + 0.735 * y;
    let u = 0.735 * x - 0.678 * y + 122.0 * (v / 224.0).sin();
    let bend = -225.0 * (u / 211.0 + 0.11).sin() + 59.0 * (u / 124.0 - 1.2).sin() + 19.0 * (u / 60.0).sin();
    let course = v + bend + 16.0 * course_noise;
    let creek = y - 136.0 - 0.37 * x + 82.0 * (x / 146.0 + 0.9).sin() + 25.0 * (x / 66.0).cos() + 14.0 * creek_noise;
    let width = 48.0 + 14.0 * (u / 116.0).sin() + 6.0 * width_noise;
    let bank = (course.abs() - width).min((creek.abs() - 20.0).max(-x));
    Current { u, course, bank }
}

struct Channels<'a> {
    course: Field<'a>,
    creek: Field<'a>,
    width: Field<'a>,
}

impl<'a> Channels<'a> {
    fn new(study: &mut Study<'a>) -> Option<Self> {
        Some(Self {
            course: field(study, 12, 6, 7, 0.58)?,
            creek: field(study, 18, 8, 7, 0.54)?,
            width: field(study, 14, 8, 5, 0.54)?,
        })
    }

    fn bank(&self, x: usize, y: usize) -> f32 {
        current(
            x as f32,
            y as f32,
            self.course.sample(x, y),
            self.creek.sample(x, y),
            self.width.sample(x, y),
        )
        .bank
    }
}

struct Flow<'a> {
    width: usize,
    height: usize,
    noise: Field<'a>,
}

impl Flow<'_> {
    fn water(&self, x: f32, y: f32, current: &Current, eddies: f32) -> Rgb {
        let light = glow(x, y, 1270.0, 768.0, 556.0, 415.0);
        let fx = 0.69 * current.u + WIDTH * 0.5;
        let fy = (current.course + 5.0 * eddies) * 1.12 + HEIGHT * 0.5;
        let col = (((fx + 0.5) * (self.width as f32 / WIDTH) - 0.5) as usize).min(self.width - 1);
        let row = ((fy + 0.5) * (self.height as f32 / HEIGHT) - 0.5) as i32;
        let ripples = self.noise.sample(col, row.rem_euclid(self.height as i32) as usize);
        let depth = (-current.bank.abs() / 15.0).exp();
        let rapids = (0.29 + 0.16 * ripples + 0.23 * eddies) * light;
        let gravel = clamp((eddies - 0.58) * 0.82) * bell((current.bank + 8.0) / 13.0);
        ink(0x0a3539)
            .mix(
                ink(0x49d7e8),
                clamp(0.25 + 0.69 * light + 0.05 * ripples - 0.54 * depth),
            )
            .mix(ink(0xd8e5ec), clamp(rapids * (1.0 - depth)))
            .mix(ink(0x9ca77d), gravel * (0.22 + 0.47 * light))
    }
}

fn grow<'a>(frame: &'a Frame<'a>) -> Option<(Canopy, Study<'a>)> {
    let source = Frame::new(WIDTH as u32, HEIGHT as u32, frame.cancelled)?;
    let mut study = Study::new(&source, SEED);
    let channels = Channels::new(&mut study)?;
    let bounds = Canopy::bounds(frame);
    let mut heights = canopy::grow(&bounds, &mut study.rng, &channels)?;
    let mut study = study.on_frame(&bounds);
    let mut variation = field(&mut study, 12, 7, 5, 0.54)?;
    for (row, line) in heights.chunks_exact_mut(bounds.width).enumerate() {
        frame.check()?;
        for (z, &noise) in line.iter_mut().zip(variation.row(row)?) {
            *z *= (0.88 + 0.21 * noise).clamp(0.15, 1.2);
        }
    }
    Some((Canopy::new(frame, &bounds, heights), study.on_frame(frame)))
}

fn treetops(x: f32, y: f32, moss: f32, sun: f32, height: f32) -> Rgb {
    let tone = (0.31 + 0.11 * moss + 0.44 * glow(x, y, 1180.0, 592.0, 1323.0, 823.0)).clamp(0.09, 1.0);
    let color = ink(0x24664f).mix(ink(0x9bb482), clamp(0.44 + moss * 0.28));
    ink(0x05171a).mix(color, clamp(tone * (0.45 * sun + height / 81.0)))
}

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let (canopy, mut study) = grow(frame)?;
    let mut channels = Channels::new(&mut Study::new(frame, SEED))?;
    let mut moss = field(&mut study, 8, 5, 7, 0.54)?;
    let mut eddies = field(&mut study, 41, 33, 6, 0.71)?;
    let whole = Frame {
        width: frame.full_width.round() as usize,
        height: frame.full_height.round() as usize,
        ..*frame
    };
    let mut study = study.on_frame(&whole);
    let flow = Flow {
        width: whole.width,
        height: whole.height,
        noise: field(&mut study, 47, 212, 4, 0.69)?,
    };
    let mut study = study.on_frame(frame);
    let mut fog = field(&mut study, 5, 6, 8, 0.61)?;
    let mut pixels = frame.output()?;
    for row in 0..frame.height {
        frame.check()?;
        let y = y(frame, row);
        let course = channels.course.row(row)?;
        let creek = channels.creek.row(row)?;
        let width = channels.width.row(row)?;
        let moss = moss.row(row)?;
        let eddies = eddies.row(row)?;
        let fog = fog.row(row)?;
        for col in 0..frame.width {
            let x = x(frame, col);
            let current = current(x, y, course[col], creek[col], width[col]);
            let (height, sun) = canopy.light(col, row);
            let trees = treetops(x, y, moss[col], sun, height);
            let land = clamp((current.bank + height.min(12.0) + 4.0) / 10.0);
            let color = if land < 1.0 {
                flow.water(x, y, &current, eddies[col]).mix(trees, land)
            } else {
                trees
            };
            let mist = (0.32 + fog[col] * 0.2)
                * (glow(x, y, 537.0, 429.0, 794.0, 436.0) + glow(x, y, 2182.0, 1216.0, 753.0, 470.0));
            pixels.extend_from_slice(&grain(color.mix(ink(0xb0c9b8), clamp(mist)), &mut study.rng));
        }
    }
    Some(pixels)
}
