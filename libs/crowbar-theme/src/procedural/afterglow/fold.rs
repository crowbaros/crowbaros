// SPDX-License-Identifier: MIT

use super::{Frame, Rgb, Study, clamp, columns, draw, hex, ramp, rgb};

struct Band {
    crest: f32,
    width: f32,
    shade: f32,
}

impl Band {
    fn at(x: f32, i: f64) -> Self {
        let u = x - (0.07 * i) as f32;
        Self {
            crest: (0.18 * i - 0.24) as f32 + 0.32 * (u * 5.5 + 1.1).cos() + 0.26 * x,
            width: 0.16 + 0.09 * (7.0 * u + i as f32).sin(),
            shade: 0.48 - 0.48 * (7.0 * u + (i * 0.74) as f32).cos(),
        }
    }

    fn sandstone(&self, depth: f32, strata: f32) -> Rgb {
        let distance = depth / self.width;
        let plane = ramp(
            distance,
            &[
                (0.0, hex(0xffca8b)),
                (0.025, hex(0xfa9053)),
                (0.20, hex(0xcc5430)),
                (0.53, hex(0x6a2525)),
                (0.95, hex(0x2c1821)),
                (2.0, hex(0x17141b)),
            ],
        );
        let streak = distance * 200.0 + 0.69 * (distance * 69.0).sin() + 0.15 * strata;
        let texture = rgb(1, 1, 1) * (streak.sin() * 3.0 + (streak * 0.41).sin() * 2.0);
        (plane + texture).mix(hex(0x190f1b), self.shade)
    }
}

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut study = Study::new(frame, 392);
    let mut strata = study.field([(4, 330, 1.0)])?;
    let bands = columns(frame, |x| std::array::from_fn::<_, 7, _>(|i| Band::at(x, i as f64)))?;
    let sky = [(0.0, hex(0x2e2026)), (0.56, hex(0xe16836)), (0.95, hex(0xffbb72))];
    draw(frame, study, |row, y, line| {
        let strata = strata.row(row)?;
        for (col, pixel) in line.iter_mut().enumerate() {
            let mut color = Rgb::default();
            let mut through = 1.0;
            for band in bands[col].iter().rev() {
                let depth = y - band.crest;
                let opacity = clamp(depth * frame.full_height + 0.5);
                if opacity > 0.0 {
                    color += band.sandstone(depth, strata[col]) * (through * opacity);
                    through *= 1.0 - opacity;
                    if through <= 0.0 {
                        break;
                    }
                }
            }
            *pixel = color + ramp(y + 0.54 * frame.x(col), &sky) * through;
        }
        Some(())
    })
}
