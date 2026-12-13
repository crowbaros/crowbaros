// SPDX-License-Identifier: MIT

use super::{
    Drawing, Frame, Study, WIDTH, background, district::district, drawing::detail, filter, finish, glow, hex, rgb,
    shade,
};

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut study = Study::new(frame, 91104);
    let mut sky = study.field([(8, 65, 1.24)])?;
    let stops = [
        (0.0, 0xa59fce),
        (640.0, 0xd8cce7),
        (1050.0, 0xffe0d1),
        (1440.0, 0xeee5f1),
    ];
    let mut pixels = background(frame, stops, |row, y, base, line| {
        let noise = sky.row(row)?;
        for (col, p) in line.iter_mut().enumerate() {
            let x = frame.x(col) * WIDTH - 0.5;
            let warmth = glow(x, y, 1650.0, 958.0, 986.0, 492.0) * 0.64;
            *p = (base.mix(hex(0xfff6ed), warmth) + rgb(1, 1, 1) * noise[col]).pixel(0.0);
        }
        Some(())
    })?;
    let picture = pixels.as_chunks_mut::<4>().0;
    district(
        &mut Drawing::new(frame, picture),
        &mut study.rng,
        1440,
        &[353.0, 375.0, 325.0, 351.0, 457.0, 384.0, 475.0, 399.0],
        89,
        0xd8cada,
        0.0,
    )?;
    filter(frame, picture, 3.0, None)?;
    shade(frame, picture, |_, y, base| {
        base.mix(hex(0xfff1e7), ((y - 923.0) / 243.0).clamp(0.26, 0.85))
    })?;
    district(
        &mut Drawing::new(frame, picture),
        &mut study.rng,
        1440,
        &[260.0, 288.0, 171.0, 241.0, 175.0, 162.0, 285.0, 326.0],
        146,
        0xb3abc9,
        0.0,
    )?;
    filter(frame, picture, 2.0, None)?;
    shade(frame, picture, |_, y, base| {
        base.mix(hex(0xddcfdd), ((y - 1100.0) / 237.0).clamp(0.0, 0.86))
    })?;
    detail(frame, picture, 410.0..1440.0, rooftop)?;
    finish(frame, study, pixels)
}

const INK: u32 = 0x4e4a73;

fn rooftop(draw: &mut Drawing<'_>) -> Option<()> {
    for x in [1890, 1960, 2128, 2200] {
        draw.line((x, 1818), (x, 2244), 19, INK)?;
    }
    for y in [1847, 1995] {
        draw.line((1898, y), (2191, y + 150), 6, INK)?;
        draw.line((2194, y), (1896, y + 150), 6, INK)?;
        draw.line((1893, y), (2192, y), 6, INK)?;
    }
    draw.rect(2020, 1804, 2058, 2234, INK)?;
    draw.rect(1840, 1493, 2240, 1837, INK)?;
    draw.rect(2080, 1494, 2240, 1824, 0x9480a0)?;
    for x in (1858..2240).step_by(21) {
        draw.line((x, 1494), (x, 1826), 3, 0x685d82)?;
    }
    for y in [1511, 1583, 1673, 1752, 1816] {
        draw.line((1836, y), (2243, y), 7, 0x48466a)?;
    }
    draw.panel([(1813, 1497), (2038, 1390), (2266, 1497)], INK)?;
    draw.panel([(2038, 1390), (2265, 1496), (2146, 1496)], 0x786b8b)?;
    draw.line((2037, 1394), (2037, 1366), 7, INK)?;
    draw.line((2025, 1366), (2052, 1366), 7, INK)?;
    draw.rect(1817, 1833, 2262, 1851, 0x454364)?;
    for x in [1792, 1824] {
        draw.line((x, 1540), (x, 2244), 5, INK)?;
    }
    for y in (1550..2234).step_by(29) {
        draw.line((1793, y), (1825, y), 4, INK)?;
    }
    for y in (1560..1833).step_by(130) {
        draw.line((1823, y), (1854, y), 5, INK)?;
    }
    draw.panel(
        [(0, 2376), (2226, 2126), (2900, 2328), (2900, 2880), (0, 2880)],
        0x605b83,
    )?;
    draw.panel([(2226, 2126), (2900, 2328), (2900, 2880), (2226, 2880)], 0x9988aa)?;
    draw.line((0, 2389), (2224, 2139), 29, INK)?;
    draw.line((2224, 2139), (2913, 2346), 29, INK)?;
    draw.line((2226, 2126), (2910, 2333), 7, 0xecbdba)?;
    draw.panel([(0, 2656), (1383, 2471), (1383, 2880), (0, 2880)], INK)?;
    draw.line((0, 2656), (1383, 2471), 8, 0x74678a)?;
    for (x, y, span, tilt, wing) in [
        (1221.0, 658.0, 38.0, -0.41, 0.23),
        (1256.0, 583.0, 51.0, -0.13, 0.29),
        (1352.0, 600.0, 34.0, 0.12, 0.08),
        (1425.0, 506.0, 68.0, 0.43, 0.26),
        (1515.0, 559.0, 35.0, -0.34, 0.25),
        (1610.0, 491.0, 41.0, 0.04, 0.05),
        (1649.0, 439.0, 27.0, -0.21, 0.4),
    ] {
        swift(draw, x, y, span, tilt, wing)?;
    }
    Some(())
}

fn swift(draw: &mut Drawing<'_>, x: f64, y: f64, span: f64, tilt: f64, wing: f64) -> Option<()> {
    let mut outline = [(0.0, 0.0); 64];
    for direction in [1.0, -1.0] {
        let tip = 0.5 * direction;
        let lift = wing * (1.0 + 0.14 * direction);
        let mut points = [(0.0, 0.0); 32];
        points[..3].copy_from_slice(&[(0.0, -0.11), (0.024 * direction, -0.104), (0.038 * direction, -0.077)]);
        for i in 0..14 {
            let t = 0.09 + f64::from(i) * 0.91 / 13.0;
            points[3 + i as usize] = (tip * t, -0.04 - lift * (1.0 - (1.0 - t).powf(2.6)) + t * 0.05);
        }
        for i in 0..12 {
            let t = 1.0 - f64::from(i) * 0.86 / 11.0;
            points[17 + i as usize] = (tip * t, 0.09 - (lift + 0.08) * (1.0 - (1.0 - t).powf(1.75)));
        }
        points[29..].copy_from_slice(&[(direction * 0.036, 0.1), (direction * 0.058, 0.21), (0.0, 0.15)]);
        for (i, (u, v)) in points.into_iter().enumerate() {
            let slot = if direction > 0.0 { i } else { 63 - i };
            outline[slot] = (2.0 * (x + span * (u - v * tilt)), 2.0 * (y + span * (v + u * tilt)));
        }
    }
    draw.silhouette(&outline, INK)
}
