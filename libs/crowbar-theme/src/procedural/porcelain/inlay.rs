// SPDX-License-Identifier: MIT

use super::{Frame, Random, Rgb, WIDTH, Wash, band, bell, clamp, draw, ease, gray, hex};

fn lamp(mut color: Rgb, x: f32, y: f32) -> Rgb {
    if x.abs() < 34.5 && y < 0.0 {
        color = color.mix(hex(0x10141b), band(x, -5.0, 5.0, 1.0) * ease(-y));
        let collar = hex(0x47392c).mix(hex(0xccb18c), bell((x + 19.0) / 11.0))
            + gray(7.0 * (y * 1.8).sin() * band(y, -308.0, -286.0, 1.0));
        color = color.mix(collar, band(x, -34.0, 34.0, 1.0) * band(y, -322.0, -252.0, 1.0));
    }
    if x.abs() < 290.0 && y.abs() < 46.0 {
        let opening = (x / 290.0).hypot(y / 46.0);
        color = color.mix(hex(0x865935), ease((1.0 - opening) * 77.0));
        let inside =
            hex(0xf5bb76).mix(hex(0xfff7d3), bell(opening * 1.06)) + gray(-36.0 * bell((opening - 0.98) / 0.06));
        color = color.mix(inside, ease((0.97 - opening) * 79.0));
    }
    color += hex(0xffc475) * (0.21 * bell(x / 231.0) * bell((y - 27.0) / 78.0));

    let dome = clamp((y + 266.0) / 266.0);
    let width = 290.0 * (1.0 - (1.0 - dome).powi(2)).sqrt();
    if x.abs() >= width || y >= 0.5 {
        return color;
    }
    let u = (x / width.max(1.0)).clamp(-1.0, 1.0);
    let z = (1.0 - u * u).sqrt();
    let rib = (34.0 * u.asin()).cos();
    let mut light = 0.14 + 0.72 * bell((u + 0.53) / 0.49) + 0.21 * (1.0 - z);
    light += (0.045 + light * 0.067) * rib;
    light *= 1.0 - 0.58 * dome;
    let rim = y + 46.0 * z;
    let glaze = hex(0x081321).mix(hex(0x6c879a), light) + gray(26.0 * bell((rim + 1.0) / 3.0) + 8.0 * bell(rim / 26.0));
    let glaze = glaze.mix(hex(0x49d7e8), band(rim, -18.0, -13.0, 1.0));
    color.mix(glaze, ease(width - x.abs()) * ease(-rim + 0.5))
}

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut rng = Random::new(25937);
    let wall = Wash::new(frame, &mut rng, 18, 13)?;
    let plaster = Wash::new(frame, &mut rng, 101, 99)?;
    let wood = Wash::new(frame, &mut rng, 17, 483)?;
    draw(frame, rng, |_, _, px, py| {
        let x = px - WIDTH * 0.5;
        let y = py - 615.0;
        let mut color = hex(0x0a111b).mix(hex(0x253142), bell((x + 257.0) / 1113.0) * bell((y + 194.0) / 1263.0));
        let cone = bell(x / (212.0 + 0.66 * y.max(0.0))) * ease((y + 58.0) / 239.0);
        color = color.mix(hex(0xe4b47b), 0.49 * cone * bell((y - 199.0) / 501.0));
        color += gray(2.5 * wall.at(px, py) + 1.4 * plaster.at(px, py));
        if y > 394.0 {
            let halo = (x / 590.0).hypot((y - 521.0) / 166.0);
            let table = (hex(0x19181a) + gray(1.4 * wood.at(px, py))).mix(hex(0xedb977), 0.69 * bell(halo.powf(1.32)));
            color = color.mix(table, ease((y - 394.0) / 5.0));
        }
        lamp(color, x, y)
    })
}
