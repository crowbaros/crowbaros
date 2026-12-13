// SPDX-License-Identifier: MIT

use super::{Frame, HEIGHT, Rgb, Study, WIDTH, background, bell, clamp, filled, glow, hex};

pub(super) fn sky<'a>(
    frame: &'a Frame<'a>,
    seed: u32,
    horizon: f32,
    light: f32,
    stops: [(f32, u32); 4],
    finish: impl Fn(f32, f32, Rgb) -> Rgb,
) -> Option<(Study<'a>, Vec<u8>)> {
    let scale = frame.full_height / HEIGHT;
    let margin = ((frame.full_height - frame.height as f32) * 0.5).min((128.0 * scale).ceil()) as usize;
    let clouds = Frame {
        height: frame.height + 2 * margin,
        ..*frame
    };
    let mut study = Study::new(&clouds, seed);
    let mut vapor = study.field([
        (6, 21, 1.0),
        (18, 74, 0.55),
        (54, 185, 0.28),
        (140, 390, 0.16),
        (355, 800, 0.085),
    ])?;
    let compact = |sample: f32| (sample * 4096.0).round() as i16;
    let texture = if clouds.height > 16 * frame.height {
        None
    } else {
        let mut texture = clouds.plane(0_i16)?;
        for (row, line) in texture.chunks_exact_mut(frame.width).enumerate() {
            frame.check()?;
            for (value, &sample) in line.iter_mut().zip(vapor.row(row)?) {
                *value = compact(sample);
            }
        }
        Some(texture)
    };
    let mut drift = study.field([(7, 16, 13.0)])?;
    let mut upper = filled(frame.width, 0.0)?;
    let mut lower = filled(frame.width, 0.0)?;
    let mut sample = |row: usize, line: &mut [f32]| -> Option<()> {
        let offset = drift.row(row)?;
        for (col, v) in line.iter_mut().enumerate() {
            if col % 1024 == 0 {
                frame.check()?;
            }
            let x = frame.x(col) * WIDTH - 0.5;
            let shift = 0.000027 * (x - light).powi(2) + offset[col];
            let at = ((row as f32 + shift * scale) as usize).min(clouds.height - 1);
            let density = match &texture {
                Some(values) => values[at * frame.width + col],
                None => compact(vapor.sample(col, at)),
            };
            *v = f32::from(density) / 4096.0;
        }
        Some(())
    };
    let rim = (7.0 * scale).round().max(1.0) as usize;
    let pixels = background(frame, stops, |row, y, base, line| {
        sample(row + margin, &mut upper)?;
        sample((row + margin + rim).min(clouds.height - 1), &mut lower)?;
        let veil = bell((y - horizon + 200.0) / 295.0);
        for (col, pixel) in line.iter_mut().enumerate() {
            let x = frame.x(col) * WIDTH - 0.5;
            let warm = 0.71 * glow(x, y, light, horizon, 820.0, 265.0);
            let shadow = clamp((upper[col] - 0.18) * 0.3 * veil);
            let edge = (upper[col] - lower[col]).max(0.0) * clamp(upper[col]);
            let color = base
                .mix(hex(0xffd1b5), warm)
                .mix(hex(0x5c4e88), shadow)
                .mix(hex(0xffccbd), clamp(edge * 0.54 * veil));
            *pixel = finish(x, y, color).pixel(0.0);
        }
        Some(())
    })?;
    Some((study.on_frame(frame), pixels))
}
