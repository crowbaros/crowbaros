// SPDX-License-Identifier: MIT

use super::super::{Field, Frame, Rgb, Study, clamp, glow, hex, noise, ramp, terrain::ridge, x, y};
use super::mountains::{Mountains, Slopes};

pub(super) struct Sky<'a> {
    clouds: Field<'a>,
    haze: Field<'a>,
    afar: Vec<f32>,
    slopes: Slopes<'a>,
    mountains: [Mountains<'a>; 2],
    peninsula: Vec<f32>,
    edge: Vec<f32>,
    point: Vec<f32>,
}

impl<'a> Sky<'a> {
    pub(super) fn new(frame: &Frame<'_>, slopes: Slopes<'a>, study: &mut Study<'a>) -> Option<Self> {
        let clouds = noise(study, 4, 65, 4)?;
        let haze = noise(study, 6, 18, 4)?;
        let afar = ridge(
            frame,
            &mut study.rng,
            [(0, 421), (762, 651), (1232, 679), (1670, 507), (2560, 489)],
            21.0,
        )?;
        let mountains = [
            Mountains::new(
                frame,
                &slopes,
                study,
                [
                    (0, 419),
                    (348, 410),
                    (496, 514),
                    (610, 485),
                    (907, 740),
                    (1072, 761),
                    (1310, 641),
                    (1496, 392),
                    (1580, 436),
                    (1730, 351),
                    (1900, 603),
                    (2560, 392),
                ],
                855.0,
                [0x5f80a5, 0x809ebd, 0xadd0e5, 0xf7e7db, 0xfff7ed],
                22.0,
            )?,
            Mountains::new(
                frame,
                &slopes,
                study,
                [
                    (0, 395),
                    (122, 489),
                    (349, 574),
                    (471, 665),
                    (683, 751),
                    (912, 862),
                    (1216, 861),
                    (1630, 615),
                    (1780, 395),
                    (1837, 417),
                    (2022, 275),
                    (2180, 429),
                    (2360, 356),
                    (2560, 447),
                ],
                848.0,
                [0x244973, 0x37648f, 0x7099bd, 0xcde4ee, 0xfff2e0],
                18.0,
            )?,
        ];
        let peninsula = ridge(
            frame,
            &mut study.rng,
            [
                (0, 400),
                (135, 549),
                (273, 539),
                (433, 677),
                (835, 783),
                (1062, 870),
                (1540, 887),
                (2080, 732),
                (2560, 645),
            ],
            13.0,
        )?;
        let edge = ridge(
            frame,
            &mut study.rng,
            [
                (0, 553),
                (190, 710),
                (317, 715),
                (667, 849),
                (1131, 905),
                (1742, 900),
                (2115, 772),
                (2560, 609),
            ],
            12.0,
        )?;
        let point = ridge(
            frame,
            &mut study.rng,
            [(0, 685), (127, 754), (198, 807), (467, 870)],
            8.0,
        )?;
        Some(Self {
            clouds,
            haze,
            afar,
            slopes,
            mountains,
            peninsula,
            edge,
            point,
        })
    }

    pub(super) fn draw(&mut self, frame: &Frame<'_>, row: usize, line: &mut [Rgb]) -> Option<()> {
        let y = y(frame, row);
        let clouds = self.clouds.row(row)?;
        let haze = self.haze.row(row)?;
        let sky = ramp(y / 850.0, &[0x568cb5, 0xacd5e7, 0xe2ebef, 0xffead8, 0xfff7ea]);
        for (col, pixel) in line.iter_mut().enumerate() {
            let x = x(frame, col);
            let light = (clouds[col] + 0.8 * haze[col] - 0.67) * 0.3 * glow(x, y, 1467.0, 412.0, 1303.0, 245.0);
            let distance = (x - 1100.0).hypot(y - 502.0);
            *pixel = sky
                .mix(hex(0xfff0e5), clamp(light))
                .mix(hex(0xffdfbd), 0.87 * glow(x, y, 1100.0, 507.0, 576.0, 288.0))
                .mix(hex(0xfffaca), 0.57 * glow(x, y, 1100.0, 502.0, 218.0, 163.0))
                .mix(hex(0xfffff5), clamp(65.0 - distance));
            if y > self.afar[col] {
                *pixel = pixel.mix(hex(0xafbdce), 0.68);
            }
        }
        self.mountains[0].draw(&mut self.slopes, row, y, line)?;
        for (col, pixel) in line.iter_mut().enumerate() {
            *pixel = pixel.mix(
                hex(0xfff3dd),
                0.64 * glow(x(frame, col), y, 1089.0, 687.0, 462.0, 145.0),
            );
        }
        self.mountains[1].draw(&mut self.slopes, row, y, line)?;
        let hills = ramp((y - 450.0) / 393.0, &[0x27476d, 0x40678f, 0x89b0ca, 0xc5dce9]);
        let coast = ramp((y - 527.0) / 350.0, &[0x0d2846, 0x143356, 0x204166, 0x386285]);
        for (col, pixel) in line.iter_mut().enumerate() {
            *pixel = pixel.mix(hex(0xfff5ec), 0.71 * glow(x(frame, col), y, 1052.0, 802.0, 814.0, 74.0));
            if y > self.peninsula[col] {
                *pixel = pixel.mix(hills, 0.8);
            }
            if y > self.edge[col] {
                *pixel = coast;
            }
            if y > self.point[col] {
                *pixel = hex(0x102d4c);
            }
        }
        Some(())
    }
}
