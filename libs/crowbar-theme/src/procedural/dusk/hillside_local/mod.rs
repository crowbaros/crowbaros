// SPDX-License-Identifier: MIT

mod cables;

use super::{
    Drawing, Frame, HEIGHT, Pixel, Random, Rgb, Study, WIDTH, clamp,
    district::district,
    drawing::detail,
    filter, finish, glow, hex, rgb,
    ridge::{Ridge, ridge},
    sky::sky,
};

fn sunset(x: f32, y: f32, base: Rgb) -> Rgb {
    base.mix(hex(0xffd4bb), glow(x, y, 1830.0, 598.0, 504.0, 165.0) * 0.49)
}

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let stops = [(0.0, 0x433f74), (324.0, 0xa18cc4), (602.0, 0xe49dad), (747.0, 0xffc7aa)];
    let (mut study, mut pixels) = sky(frame, 91102, 712.0, 1670.0, stops, |x, y, base| {
        let sun = ((x - 1822.0).powi(2) + (y - 595.0).powi(2)).sqrt();
        let disc = base
            .mix(hex(0xffe3bc), 0.85 * (-sun / 122.0).exp())
            .mix(hex(0xfff6dc), clamp(61.0 - sun));
        sunset(x, y, disc)
    })?;
    let picture = pixels.as_chunks_mut::<4>().0;
    let rng = &mut study.rng;
    ridge(
        frame,
        rng,
        picture,
        &[470.0, 563.0, 668.0, 643.0, 563.0, 643.0, 631.0, 609.0, 620.0],
        [0xb588a8, 0xedb6bf],
        23.0,
        sunset,
    )?;
    ridge(
        frame,
        rng,
        picture,
        &[587.0, 661.0, 615.0, 768.0, 748.0, 736.0, 685.0, 620.0],
        [0x8976a1, 0xd9b1c4],
        17.0,
        sunset,
    )?;
    ridge(
        frame,
        rng,
        picture,
        &[680.0, 800.0, 695.0, 828.0, 804.0, 900.0, 760.0, 722.0, 671.0],
        [0x605c8c, 0xc1a1bc],
        12.0,
        sunset,
    )?;
    district(
        &mut Drawing::new(frame, picture),
        rng,
        973,
        &[118.0, 72.0, 44.0, 84.0, 123.0, 43.0, 60.0],
        14,
        0x766a94,
        0.45,
    )?;
    inlet(frame, picture, &mut study)?;
    let rng = &mut study.rng;
    let west = ridge(
        frame,
        rng,
        picture,
        &[701.0, 746.0, 871.0, 932.0, 1008.0, 1017.0, 1195.0, 1500.0],
        [0x3c416c, 0x7b7098],
        9.0,
        |_, _, bank| bank,
    )?;
    let east = ridge(
        frame,
        rng,
        picture,
        &[1480.0, 1310.0, 1155.0, 1100.0, 1034.0, 993.0, 902.0, 825.0],
        [0x444366, 0x887999],
        11.0,
        |_, _, bank| bank,
    )?;
    lamps(&mut Drawing::new(frame, picture), rng, &west, &east)?;
    filter(frame, picture, 3.0, Some(1.5))?;
    let far = ridge(
        frame,
        rng,
        picture,
        &[866.0, 916.0, 955.0, 1084.0, 1172.0, 1270.0, 1278.0, 1220.0, 1125.0],
        [0x292c50, 0x57537c],
        13.0,
        |_, _, bank| bank,
    )?;
    pines(&mut Drawing::new(frame, picture), rng, &far, 0x292c50, 33)?;
    let near = ridge(
        frame,
        rng,
        picture,
        &[963.0, 1069.0, 1190.0, 1266.0, 1374.0, 1425.0, 1375.0, 1255.0],
        [0x181b36, 0x10152b],
        17.0,
        |_, _, bank| bank,
    )?;
    pines(&mut Drawing::new(frame, picture), rng, &near, 0x181b36, 97)?;
    detail(frame, picture, 120.0..575.0, cables::draw)?;
    finish(frame, study, pixels)
}

fn inlet(frame: &Frame<'_>, pixels: &mut [Pixel], study: &mut Study<'_>) -> Option<()> {
    let mut noise = study.field([(84, 622, 3.0)])?;
    for (row, line) in pixels.chunks_exact_mut(frame.width).enumerate() {
        frame.check()?;
        let y = frame.y(row) * HEIGHT - 0.5;
        let inlet = noise.row(row)?;
        for (col, pixel) in line.iter_mut().enumerate() {
            let x = frame.x(col) * WIDTH - 0.5;
            let color = if y < 973.0 {
                Rgb::read(pixel).mix(hex(0xe8bcca), glow(x, y, 1580.0, 979.0, 1300.0, 87.0) * 0.65)
            } else {
                hex(0x726996) + hex(0x74595b) * glow(x, y, 1810.0, 1020.0, 702.0, 180.0) + rgb(1, 1, 1) * inlet[col]
            };
            *pixel = color.pixel(0.0);
        }
    }
    Some(())
}

fn lamps(draw: &mut Drawing<'_>, rng: &mut Random, west: &Ridge, east: &Ridge) -> Option<()> {
    for _ in 0..64 {
        draw.frame.check()?;
        let x = f64::from(rng.integer(0, 2560));
        let y = 1110.0 - 0.14 * (x - 1410.0).abs() + rng.normal64() * 46.0;
        for _ in 0..28 {
            let a = x + rng.normal64() * 47.0;
            let b = y + rng.normal64() * 8.0;
            if a <= 0.0 || a >= f64::from(WIDTH) || b <= 0.0 || b >= f64::from(HEIGHT) {
                continue;
            }
            let (col, row) = (a as usize, b.floor() as f32);
            let red = east.red_at(col, row).or_else(|| west.red_at(col, row));
            if red.is_some_and(|red| red < 115.0) {
                let end = (a + 1.0 + rng.uniform() * 3.0) as i32;
                let color = [0xffbd8a, 0xffd8ae, 0xdca7ab][rng.integer(0, 3) as usize];
                draw.rect(a as i32, b as i32, end, b as i32 + 1, color)?;
            }
        }
    }
    Some(())
}

fn pines(draw: &mut Drawing<'_>, rng: &mut Random, ridge: &Ridge, color: u32, size: usize) -> Option<()> {
    for x in (0..WIDTH as usize).step_by((size / 11).max(3)) {
        draw.frame.check()?;
        let height = (size as f64 * (0.22 + 0.94 * rng.uniform())) as i32;
        let y = ridge.crest[x] + size as f32 * 0.13 - height as f32;
        if y >= HEIGHT {
            continue;
        }
        let (x, y, h) = (x as f64, f64::from(y), f64::from(height));
        draw.line((x, y), (x, y + h), (height / 26).max(1), color)?;
        for tier in 3..=20 {
            let width = f64::from(tier) * h * (0.005 + 0.007 * rng.uniform());
            let top = y + f64::from(tier) * h / 20.0;
            let tip = (x, top - 0.19 * h);
            let stem = (x, top - 0.04 * h);
            draw.panel([tip, (x - width, top), stem], color)?;
            draw.panel([tip, stem, (x + width, top + 0.02 * h)], color)?;
        }
    }
    Some(())
}
