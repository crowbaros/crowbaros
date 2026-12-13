// SPDX-License-Identifier: MIT

use super::{Frame, HEIGHT, Pixel, Rgb, Study, filled, hex, rgb};

fn glints(frame: &Frame<'_>, sky: &[Pixel], scale: f32) -> Option<Vec<Rgb>> {
    let depth = (19.0 * scale).round().max(1.0) as usize;
    let mut peak = filled(frame.width, [0_u8; 3])?;
    for line in sky.rchunks_exact(frame.width).take(depth) {
        frame.check()?;
        for (p, pixel) in peak.iter_mut().zip(line) {
            for c in 0..3 {
                p[c] = p[c].max(pixel[c].saturating_sub(101));
            }
        }
    }
    let offset = (3.0 * scale).round() as usize % frame.width;
    let mut highlights = filled(frame.width, Rgb::default())?;
    for (col, value) in highlights.iter_mut().enumerate() {
        let rolled = peak[(col + frame.width - offset) % frame.width];
        let channel = |c: usize| f32::from(peak[col][c]).max(0.35 * f32::from(rolled[c]));
        *value = rgb(1, 0, 0) * channel(0) + rgb(0, 1, 0) * channel(1) + rgb(0, 0, 1) * channel(2);
    }
    Some(highlights)
}

pub(super) fn reflect<'a>(
    frame: &'a Frame<'a>,
    study: Study<'_>,
    pixels: &mut [Pixel],
    shore: f32,
) -> Option<Study<'a>> {
    let scale = frame.full_height / HEIGHT;
    let depth = (HEIGHT - shore) * scale;
    let water = Frame {
        height: depth.round().max(1.0) as usize,
        full_height: depth,
        ..*frame
    };
    let mut study = study.on_frame(&water);
    let mut wave = study.field([(36, 77, 1.0), (91, 205, 0.5)])?;
    let mut swell = study.field([(16, 42, 1.0)])?;
    let first = (shore * scale - (frame.full_height - frame.height as f32) * 0.5).round() as usize;
    if first > 0 && first < frame.height {
        let (sky, river) = pixels.split_at_mut(first * frame.width);
        let highlights = glints(frame, sky, scale)?;
        for (row, line) in river.chunks_exact_mut(frame.width).enumerate() {
            frame.check()?;
            let at = row.min(water.height - 1);
            let waves = wave.row(at)?;
            let swell = swell.row(at)?;
            let d = row as f32 / depth;
            let attenuation = (-2.6 * d).exp();
            let reflected = first as f32 - 3.0 * scale - row as f32 * 0.83;
            for (col, pixel) in line.iter_mut().enumerate() {
                let wave = waves[col];
                let horizontal = (swell[col] + 0.25 * wave) * (1.5 + 12.0 * d) * scale;
                let vertical = wave * (6.0 + 80.0 * d) * scale;
                let x = ((col as f32 + horizontal) as usize).min(frame.width - 1);
                let y = ((reflected + vertical) as usize).min(first - 1);
                let mirror = Rgb::read(&sky[y * frame.width + x]);
                let broken = (wave - 0.33).clamp(0.0, 1.6) * attenuation;
                let color = mirror * (0.78 - 0.60 * d)
                    + rgb(1, 1, 1) * (wave * 3.0 + 1.0)
                    + hex(0x10112c) * (0.3 + d * 0.32)
                    + highlights[x] * (broken * 0.84);
                *pixel = (color * (1.0 - 0.29 * d)).pixel(0.0);
            }
        }
    }
    Some(study.on_frame(frame))
}
