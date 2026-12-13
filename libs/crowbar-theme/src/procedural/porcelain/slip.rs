// SPDX-License-Identifier: MIT

use super::{Frame, Random, Rgb, Wash, band, bell, draw, ease, gray, hex};

struct Fold {
    size: f32,
    dark: Rgb,
    light: Rgb,
}

impl Fold {
    fn new(i: usize) -> Self {
        let pigment = ease((i as f32 - 3.6) / 5.6);
        Self {
            size: (3.31 * 0.765_f64.powi(i as i32)) as f32,
            dark: hex(0x597478).mix(hex(0x051225), pigment),
            light: hex(0xfff3e3).mix(hex(0x4c8593), pigment),
        }
    }
}

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut rng = Random::new(95331);
    let wash = Wash::new(frame, &mut rng, 24, 12)?;
    let flecks = Wash::new(frame, &mut rng, 120, 86)?;
    let folds: [Fold; 11] = std::array::from_fn(Fold::new);
    draw(frame, rng, |_, _, px, py| {
        let glaze = 0.008 * wash.at(px, py) + 0.011 * flecks.at(px, py);
        let x = (px - 1450.0) / 1180.0;
        let y = (py - 815.0) / 871.0 + 0.405 * x;
        let radius = x.hypot(y);
        let theta = y.atan2(x);
        let mut color = Rgb::default();
        let mut remaining = 1.0;
        for (i, fold) in folds.iter().enumerate().rev() {
            if radius > 3.0 * fold.size {
                continue;
            }
            let angle = theta + 0.39 * i as f32 - 1.16;
            let edge = fold.size * (1.0 + 0.13 * (3.0 * angle).cos() + 0.105 * (2.0 * angle + 0.7).cos());
            let distance = (edge - radius) * 800.0;
            let inside = distance / (fold.size * 344.0);
            let coverage = ease(distance + 0.5);
            if coverage > 0.0 {
                let shine = 0.43 + 0.42 * (theta + 1.94).cos() + 0.11 * (3.0 * angle + 0.9).sin();
                let luster = 0.56 + 0.36 * shine + 0.14 * bell(inside * 3.6) - 0.56 * ease(inside);
                let mut ceramic = fold.dark.mix(fold.light, luster + glaze)
                    + gray(22.0 * bell((distance - 3.0) / 4.0) - 14.0 * bell((distance - 11.0) / 4.0));
                if i == 7 {
                    let gold = hex(0x865328).mix(hex(0xffefbc), 0.57 + 0.38 * (5.0 * theta + 2.4).sin());
                    ceramic = ceramic.mix(gold, band(distance, 10.0, 14.0, 1.6));
                }
                color += ceramic * (remaining * coverage);
                if coverage >= 1.0 {
                    break;
                }
            }
            remaining *= (1.0 - coverage) * (1.0 - 0.38 * (-inside.abs() * 5.3).exp());
        }
        hex(0x091e33).mix(color, ease(radius / 0.164))
    })
}
