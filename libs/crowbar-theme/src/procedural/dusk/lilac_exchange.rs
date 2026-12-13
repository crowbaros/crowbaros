// SPDX-License-Identifier: MIT

use super::{
    Drawing, Frame, Random, Rgb, clamp, district::district, filter, finish, glow, hex, river::reflect, shade, sky::sky,
};

const SHORE: i32 = 1010;

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let stops = [(0.0, 0x202349), (325.0, 0x56538e), (618.0, 0xb18bc4), (884.0, 0xfca6a8)];
    let (mut study, mut pixels) = sky(frame, 91101, 853.0, 1070.0, stops, moonlight)?;
    let picture = pixels.as_chunks_mut::<4>().0;
    let rng = &mut study.rng;
    let mut draw = Drawing::new(frame, picture);
    for _ in 0..309 {
        let x = rng.integer(0, 2560);
        let y = rng.integer(0, 460);
        let color = [0x8585b4, 0xb6b5e0, 0xe3d6fa][rng.integer(0, 3) as usize];
        if (x - 1250).pow(2) + (y - 459).pow(2) > 2600 {
            draw.rect(x, y, x, y, color)?;
        }
    }
    district(
        &mut draw,
        rng,
        963,
        &[133.0, 258.0, 162.0, 126.0, 217.0, 290.0, 116.0, 202.0],
        20,
        0x967fa9,
        0.0,
    )?;
    district(
        &mut draw,
        rng,
        985,
        &[224.0, 168.0, 294.0, 136.0, 100.0, 365.0, 203.0, 230.0],
        33,
        0x635d91,
        0.32,
    )?;
    shade(frame, picture, |x, y, base| {
        base.mix(hex(0xffc2ae), glow(x, y, 1050.0, 914.0, 890.0, 136.0) * 0.68)
    })?;
    district(
        &mut Drawing::new(frame, picture),
        rng,
        SHORE,
        &[176.0, 232.0, 366.0, 233.0, 117.0, 205.0, 435.0, 267.0, 348.0, 180.0],
        56,
        0x3d3c68,
        0.64,
    )?;
    shade(frame, picture, |x, y, base| {
        base.mix(hex(0xe391b3), glow(x, y, 1130.0, 939.0, 1390.0, 141.0) * 0.36)
    })?;
    let mut draw = Drawing::new(frame, picture);
    exchange(&mut draw, rng)?;
    district(
        &mut draw,
        rng,
        SHORE,
        &[129.0, 318.0, 183.0, 103.0, 75.0, 145.0, 253.0, 119.0, 211.0, 112.0],
        71,
        0x222341,
        0.94,
    )?;
    district(
        &mut draw,
        rng,
        SHORE,
        &[68.0, 64.0, 38.0, 80.0, 42.0, 90.0, 49.0, 87.0],
        48,
        0x151830,
        0.63,
    )?;
    waterfront(&mut draw, rng)?;
    filter(frame, picture, 3.0, Some(0.95))?;
    shade(frame, picture, |x, y, base| {
        let haze = glow(x, y, 440.0, 1000.0, 96.0, 39.0)
            + glow(x, y, 1540.0, 1000.0, 160.0, 39.0)
            + glow(x, y, 2135.0, 1000.0, 101.0, 44.0);
        base.mix(hex(0xf997a0), 0.24 * haze)
    })?;
    let study = reflect(frame, study, picture, SHORE as f32)?;
    finish(frame, study, pixels)
}

fn moonlight(x: f32, y: f32, color: Rgb) -> Rgb {
    let moon = (x - 1250.0).powi(2) + (y - 459.0).powi(2);
    let shade = (x - 1236.0).powi(2) + (y - 446.0).powi(2);
    color
        .mix(hex(0xc894ef), glow(x, y, 1130.0, 490.0, 1300.0, 204.0) * 0.22)
        .mix(hex(0xfff3e0), 0.12 * (-moon / 8500.0).exp())
        .mix(hex(0xfff5dd), clamp(43.0 - moon.sqrt()) * clamp(shade.sqrt() - 43.0))
}

fn exchange(draw: &mut Drawing<'_>, rng: &mut Random) -> Option<()> {
    let x = 1568;
    draw.rect(x - 1, 410, x + 1, 493, 0x2d294b)?;
    draw.rect(x - 3, 438, x + 3, 490, 0x565078)?;
    draw.rect(x, 438, x + 1, 476, 0xffcdae)?;
    draw.ellipse((x - 2, 407), (x + 2, 411), 0xff8d84)?;
    for (half, top) in [(9, 476), (17, 499), (25, 531), (33, 563), (44, 632), (56, 841)] {
        draw.frame.check()?;
        draw.rect(x - half, top, x + half, SHORE, 0x292845)?;
        draw.rect(x - half, top, x - half / 3, SHORE, 0x49446b)?;
        draw.rect(x - half, top, x + half, top + 1, 0xd092a5)?;
        for col in (x - half + 3..x + half).step_by(6) {
            draw.rect(col, top + 6, col + 1, SHORE, 0x222343)?;
            if top < 575 {
                draw.rect(col, top + 4, col + 1, top + 23, 0xffd6af)?;
            }
            for y in (top + 31..(top + 220).min(SHORE)).step_by(9) {
                if rng.uniform() < 0.36 {
                    let lamp = [0x937e93, 0xdfac99, 0x64628a][rng.integer(0, 3) as usize];
                    draw.rect(col, y, col + 1, y + 2, lamp)?;
                }
            }
        }
    }
    Some(())
}

fn waterfront(draw: &mut Drawing<'_>, rng: &mut Random) -> Option<()> {
    draw.rect(0, SHORE - 9, 2560, SHORE, 0x14162e)?;
    let mut x = 0;
    let lamps: [i32; 160] = std::array::from_fn(|_| {
        x += rng.integer(9, 27);
        x
    });
    for x in lamps {
        if rng.uniform() < 0.69 {
            draw.rect(x, SHORE - 11, x + rng.integer(1, 5), SHORE - 10, 0xffc183)?;
        }
    }
    for x in [386, 437, 467, 744, 750, 1510, 1525, 1550, 2113, 2150, 2162] {
        draw.ellipse((x - 3, SHORE - 15), (x + 2, SHORE - 10), 0xffcd9d)?;
    }
    Some(())
}
