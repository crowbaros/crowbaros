// SPDX-License-Identifier: MIT

use super::{
    Drawing, Frame, HEIGHT, Pixel, Rgb, Study, WIDTH, background, bell, clamp, district::district, drawing::detail,
    filter, finish, glow, hex, rgb, ridge::ridge, river::reflect, shade,
};

const SHORE: i32 = 914;
const X: i32 = 1535;
const Y: i32 = 1051;
const ICE: u32 = 0x49d7e8;
const FROST: u32 = 0xd8e5ec;

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut study = Study::new(frame, 91105);
    let mut noise = study.field([(11, 88, 2.4)])?;
    let stops = [(0.0, 0x121637), (470.0, 0x494579), (746.0, 0x8375ab), (920.0, 0xbd8fab)];
    let mut pixels = background(frame, stops, |row, y, base, line| {
        let streaks = noise.row(row)?;
        for (col, pixel) in line.iter_mut().enumerate() {
            let x = frame.x(col) * WIDTH - 0.5;
            let sky = base + rgb(1, 1, 1) * streaks[col];
            *pixel = sky
                .mix(hex(0xffd4aa), glow(x, y, 1520.0, 931.0, 451.0, 89.0) * 0.52)
                .pixel(0.0);
        }
        Some(())
    })?;
    let picture = pixels.as_chunks_mut::<4>().0;
    let rng = &mut study.rng;
    ridge(
        frame,
        rng,
        picture,
        &[840.0, 811.0, 873.0, 919.0, 892.0, 833.0, 789.0, 843.0],
        [0x635985, 0x9581a4],
        14.0,
        |_, _, bank| bank,
    )?;
    let mut draw = Drawing::new(frame, picture);
    district(
        &mut draw,
        rng,
        SHORE,
        &[95.0, 45.0, 86.0, 65.0, 42.0, 77.0, 39.0, 104.0, 67.0],
        18,
        0x38365e,
        0.69,
    )?;
    draw.rect(0, SHORE - 9, 2560, SHORE, 0x1e2240)?;
    let lamps: [i32; 460] = std::array::from_fn(|_| rng.integer(0, 2560));
    for x in lamps {
        draw.rect(x, SHORE - 10, x + rng.integer(1, 4), SHORE - 10, 0xffbf8c)?;
    }
    detail(frame, picture, 0.0..915.0, viaduct)?;
    filter(frame, picture, 5.0, Some(1.4))?;
    let mut study = reflect(frame, study, picture, SHORE as f32)?;
    shade(frame, picture, |x, y, base| {
        base.mix(hex(0x101730), ((y - SHORE as f32) / 467.0).clamp(0.0, 0.53))
            .mix(
                hex(0x0b102b),
                glow(x, y, X as f32, (Y - 52) as f32, 471.0, 127.0) * 0.69,
            )
            .mix(hex(0x0b102b), glow(x, y, X as f32, (Y + 6) as f32, 90.0, 8.0) * 0.97)
    })?;
    buoy(&mut Drawing::new(frame, picture))?;
    beacon(frame, picture, &mut study)?;
    finish(frame, study, pixels)
}

fn buoy(draw: &mut Drawing<'_>) -> Option<()> {
    draw.panel([(X - 41, Y - 14), (X + 41, Y - 14), (X + 34, Y), (X - 33, Y)], 0x111327)?;
    draw.panel(
        [(X - 16, Y - 13), (X - 6, Y - 80), (X + 6, Y - 80), (X + 16, Y - 13)],
        0x111327,
    )?;
    draw.rect(X - 12, Y - 82, X + 12, Y - 76, 0x0e1129)?;
    for side in [-1, 1] {
        draw.line((X + side * 26, Y - 14), (X + side * 10, Y - 80), 4, 0x111327)?;
        draw.line((X + side * 11, Y - 70), (X - side * 19, Y - 30), 3, 0x111327)?;
    }
    draw.rect(X - 38, Y - 15, X + 38, Y - 14, 0x457388)?;
    draw.rect(X - 10, Y - 100, X + 10, Y - 97, 0x181832)
}

fn beacon(frame: &Frame<'_>, pixels: &mut [Pixel], study: &mut Study<'_>) -> Option<()> {
    let mut ripples = study.field([(59, 491, 1.0)])?;
    let mut path = study.field([(37, 291, 17.0)])?;
    for (row, line) in pixels.chunks_exact_mut(frame.width).enumerate() {
        frame.check()?;
        let dy = frame.y(row) * HEIGHT - 0.5 - Y as f32;
        if dy < -200.0 {
            continue;
        }
        let ripples = ripples.row(row)?;
        let shift = path.row(row)?;
        let fade = (-dy.max(0.0) / 164.0).exp();
        for (col, pixel) in line.iter_mut().enumerate() {
            let dx = frame.x(col) * WIDTH - 0.5 - X as f32;
            let mut color = Rgb::read(pixel)
                + hex(0x0f506a) * glow(dx, dy, 0.0, -91.0, 34.0, 34.0)
                + hex(0x10455c) * glow(dx, dy, 0.0, -91.0, 109.0, 4.0);
            if dy >= 0.0 {
                let path = bell((dx + shift[col]) / (20.0 + 0.06 * dy));
                color += hex(ICE) * (path * clamp(ripples[col] - 0.16) * fade);
            }
            *pixel = color.pixel(0.0);
        }
    }
    let mut draw = Drawing::new(frame, pixels);
    draw.rect(X - 7, Y - 97, X + 7, Y - 85, ICE)?;
    draw.rect(X - 2, Y - 96, X + 2, Y - 86, FROST)
}

fn deck(x: f64) -> f64 {
    56.0 + 0.16 * x
}

fn viaduct(draw: &mut Drawing<'_>) -> Option<()> {
    let shore = f64::from(SHORE);
    let width = f64::from(WIDTH);
    let mut outline = Vec::new();
    outline.try_reserve_exact(4 + 3 * 246).ok()?;
    for (shift, lift, color) in [
        (130.0, 0.725, 0x191931),
        (85.0, 0.74, 0x101329),
        (45.0, 0.75, 0x18182f),
        (0.0, 0.78, 0x302b4a),
        (0.0, 0.814, 0x191b37),
        (0.0, 0.832, 0x252343),
    ] {
        draw.frame.check()?;
        outline.clear();
        outline.extend([
            (-200.0, 2.0 * deck(-100.0)),
            (2.0 * width + 200.0, 2.0 * deck(width + 100.0)),
            (2.0 * width + 200.0, 2.0 * shore),
        ]);
        for (start, end) in [(2260.0, 3080.0), (610.0, 2120.0), (-1780.0, 356.0)] {
            for i in 0..246 {
                let angle = std::f64::consts::PI * f64::from(i) / 245.0;
                let x = start + (end - start) * (0.5 + 0.5 * angle.cos());
                let y = shore - lift * (shore - deck(x)) * angle.sin();
                outline.push((2.0 * (x + shift), 2.0 * y));
            }
        }
        outline.push((-200.0, 2.0 * shore));
        draw.silhouette(&outline, color)?;
    }
    for (x, end) in [(356, 610), (2120, 2260)] {
        let center = f64::from(x + end);
        let trim = f64::from(end - x) * 0.52;
        let top = 2.0 * deck(center * 0.5) + 49.0;
        let left = (center - trim, top - 0.16 * trim);
        let right = (center + trim, top + 0.16 * trim);
        draw.panel([left, right, (right.0, 2.0 * shore), (left.0, 2.0 * shore)], 0x211e3c)?;
        draw.line(right, (right.0, 2.0 * shore), 5, 0x383055)?;
        draw.line(left, (left.0, 2.0 * shore), 8, 0x16172d)?;
        let base = 2 * (SHORE - 42);
        draw.rect(2 * x - 34, base, 2 * (end + 25), 2 * SHORE, 0x131529)?;
        draw.line((2 * x - 34, base), (2 * (end + 25), base), 4, 0x423960)?;
    }
    for (y, size, color) in [
        (42.0, 9, 0x383155),
        (31.0, 29, 0x171933),
        (0.0, 8, 0x464065),
        (-27.0, 4, 0x101127),
    ] {
        draw.line(
            (0.0, 2.0 * (deck(0.0) + y)),
            (2.0 * width, 2.0 * (deck(width) + y)),
            size,
            color,
        )?;
    }
    let mut x = 0.0;
    for i in 0..206 {
        x += 24.0 * (1.0 - x / 4840.0);
        let y = deck(x);
        let post = (2.0 * x, 2.0 * y);
        draw.line(post, (2.0 * x, 2.0 * (y - 27.0)), 4, 0x181831)?;
        if i % 20 == 0 {
            draw.frame.check()?;
            let top = 2.0 * (y - 155.0 * (1.0 - x / 4840.0));
            let x = 2.0 * x;
            draw.line(post, (x, top), 7, 0x171832)?;
            draw.line((x - 14.0, top), (x + 14.0, top), 6, 0x171832)?;
            draw.ellipse((x - 7.0, top - 18.0), (x + 7.0, top - 2.0), 0xffd3b8)?;
            draw.line((x - 13.0, top - 18.0), (x + 13.0, top - 18.0), 6, 0x171832)?;
        }
    }
    Some(())
}
