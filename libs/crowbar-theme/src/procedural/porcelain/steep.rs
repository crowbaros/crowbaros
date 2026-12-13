// SPDX-License-Identifier: MIT

use super::{
    Frame, Random, Rgb, Wash, band, bell, draw, ease, gray, hex,
    ink::{Ink, Pen},
    uniform,
};

const CENTER: (f32, f32) = (1344.0, 694.0);

fn bubbles<'a>(frame: &'a Frame<'a>, rng: &mut Random) -> Option<Pen<'a>> {
    let mut pen = Pen::new(frame, 1216.0..1472.0, 566.0..822.0)?;
    for _ in 0..56 {
        frame.check()?;
        let angle = 0.93 + 0.18 * rng.normal64();
        let radius = 121.0 - 5.0 * rng.exponential();
        let size = uniform(rng, 0.66, 3.1);
        let x = f64::from(CENTER.0) + radius * angle.cos();
        let y = f64::from(CENTER.1) + radius * angle.sin();
        pen.oval((x, y), (size, size), Ink::new(0x6c3616, 0.64))?;
        pen.oval(
            (x - size * 0.27, y - size * 0.27),
            (size * 0.57, size * 0.56),
            Ink::new(0xffe1a3, 0.84),
        )?;
    }
    Some(pen)
}

fn place_setting(linen: Rgb, x: f32, y: f32) -> Rgb {
    let radius = x.hypot(y);
    let shade = ease((298.0 - (x - 64.0).hypot(y - 46.0)) / 48.0) + 0.25 * bell((radius - 253.0) / 56.0);
    let mut color = linen.mix(hex(0x48352b), shade * 0.37);
    if radius >= 400.0 {
        return color;
    }
    let light = (y.atan2(x) - 0.62).cos();
    let porcelain = hex(0xfffdf5);
    let value = 0.73 + 0.22 * light + 0.17 * bell((radius - 199.0) / 52.0) - 0.14 * bell((radius - 162.0) / 6.0)
        + 0.2 * bell((radius - 264.0) / 6.0)
        - 0.24 * bell((radius - 272.0) / 3.0);
    let rings = band(radius, 247.0, 250.0, 1.0) + band(radius, 257.0, 258.5, 1.0);
    let saucer = hex(0xaaafa7).mix(porcelain, value).mix(hex(0x153962), rings * 0.84);
    color = color.mix(saucer, ease(272.0 - radius));

    let shadow = ease((147.0 - (x - 104.0).hypot(y - 82.0)) / 24.0).max(ease((162.0 - radius) / 33.0));
    color = color.mix(hex(0x4b3e33), 0.42 * shadow + 0.21 * bell((radius - 132.0) / 20.0));
    let dx = 0.956 * x + 0.294 * y;
    let dy = 0.956 * y - 0.294 * x;
    let handle = (dx - 150.0).hypot(dy * 1.46);
    let cast = (dx - 172.0).hypot((dy - 30.0) * 1.46);
    color = color.mix(hex(0x473723), 0.26 * bell((cast - 56.0) / 23.0));
    let ceramic = hex(0xa7a095).mix(porcelain, 0.1 + 0.94 * bell((handle - 59.0) / 11.0));
    color = color.mix(ceramic, band(handle, 49.0, 70.0, 1.0));
    if radius >= 146.0 {
        return color;
    }
    let value = 0.41 + 0.46 * light + 0.19 * bell((radius - 136.0) / 3.0);
    let china = hex(0x928a7e)
        .mix(porcelain, value)
        .mix(porcelain, 0.95 * bell((radius - 141.0) / 3.8));
    color = color.mix(china, ease(146.0 - radius));
    let infusion = ease((0.74 * x + 0.58 * y + 80.0) / 207.0);
    let mut tea = hex(0x54270f).mix(hex(0xd9872b), infusion)
        + gray(29.0 * bell((radius - 122.0) / 6.0) - 38.0 * bell((radius - 129.0) / 2.0));
    tea = tea.mix(hex(0xffe4ae), bell((radius - 126.0) / 1.4) * ease(-light));
    let reflection = band(dx, -100.0, -26.0, 9.0) * band(dy, -94.0, -17.0, 7.0) * (1.0 - band(dx, -72.0, -64.0, 5.0));
    color.mix(tea.mix(hex(0xfffbea), reflection * 0.28), ease(130.0 - radius))
}

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut rng = Random::new(75687);
    let cloth = Wash::new(frame, &mut rng, 9, 6)?;
    let weave = Wash::new(frame, &mut rng, 186, 159)?;
    let pen = bubbles(frame, &mut rng)?;
    draw(frame, rng, |col, row, px, py| {
        let x = px - CENTER.0;
        let y = py - CENTER.1;
        let linen = 0.16
            + 0.84 * bell((x + 482.0) / 1790.0) * bell((y + 268.0) / 1254.0)
            + 0.02 * cloth.at(px, py)
            + 0.012 * weave.at(px, py);
        let color = place_setting(hex(0xc2b29d).mix(hex(0xf8efdc), linen), x, y);
        pen.overlay(col, row, color)
    })
}
