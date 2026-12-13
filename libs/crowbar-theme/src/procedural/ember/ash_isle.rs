// SPDX-License-Identifier: MIT

use super::super::ASPECT;
use super::{
    Frame, Study,
    color::{bell, ramp, rgb, smooth},
};

const HORIZON: f32 = 0.628;
const SUN_X: f32 = 0.565;
const SUN_Y: f32 = 0.403;

const CONTOUR: [(f32, f32); 27] = [
    (0.19, 0.67),
    (0.22, 0.624),
    (0.25, 0.616),
    (0.268, 0.599),
    (0.292, 0.588),
    (0.323, 0.549),
    (0.341, 0.539),
    (0.349, 0.516),
    (0.364, 0.504),
    (0.381, 0.457),
    (0.388, 0.454),
    (0.394, 0.463),
    (0.402, 0.452),
    (0.415, 0.49),
    (0.428, 0.503),
    (0.438, 0.57),
    (0.443, 0.586),
    (0.456, 0.62),
    (0.46, 0.64),
    (0.474, 0.62),
    (0.478, 0.567),
    (0.483, 0.553),
    (0.486, 0.56),
    (0.495, 0.619),
    (0.51, 0.643),
    (0.529, 0.62),
    (0.562, 0.67),
];

fn outline(x: f32) -> f32 {
    let i = CONTOUR.partition_point(|&(at, _)| at < x);
    if i == 0 || i == CONTOUR.len() {
        return 0.67;
    }
    let (start, a) = CONTOUR[i - 1];
    let (end, b) = CONTOUR[i];
    a + (b - a) * ((x - start) / (end - start))
}

fn coast(study: &mut Study<'_>, frame: &Frame<'_>, center: f32, height: f32) -> Option<Vec<f32>> {
    let mut coast = study.profile(22, 6, 0.55)?;
    for (col, value) in coast.iter_mut().enumerate() {
        *value = HORIZON - height * (frame.x(col) - center).powi(2) * 5.0 + 0.008 * *value;
    }
    Some(coast)
}

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut study = Study::new(frame, 9104);
    let mut veil = study.noise(8, 5, 0.54, 6.0)?;
    let mut cloud = study.noise(3, 6, 0.46, 2.0)?;
    let mut wave = study.noise(162, 4, 0.64, 23.0)?;
    let mut flecks = study.noise(375, 3, 0.67, 12.0)?;
    let mut mist = study.noise(19, 5, 0.55, 9.0)?;
    let coasts = [
        coast(&mut study, frame, 0.14, 0.066)?,
        coast(&mut study, frame, 0.91, 0.045)?,
    ];
    let mut erosion = study.noise(75, 4, 0.67, 0.38)?;
    let columns = study.profile(279, 4, 0.74)?;
    let profile = study.profile(126, 5, 0.6)?;
    let mut basalt = study.noise(23, 4, 0.6, 0.22)?;
    let mut pixels = frame.output()?;
    for row in 0..frame.height {
        frame.check()?;
        let y = frame.y(row);
        let sky = ramp(
            y,
            &[
                (0.0, rgb(191, 190, 192)),
                (0.31, rgb(224, 221, 217)),
                (0.58, rgb(248, 240, 230)),
                (HORIZON, rgb(243, 234, 221)),
                (0.72, rgb(226, 219, 211)),
                (1.0, rgb(166, 164, 165)),
            ],
        );
        let sun = rgb(239, 60, 18).mix(rgb(250, 111, 65), smooth(-0.04, 0.04, y - SUN_Y));
        let d = y - HORIZON;
        let water = smooth(-0.0008, 0.0008, d);
        let veil = veil.row(row)?;
        let cloud = cloud.row(row)?;
        let wave = wave.row(row)?;
        let flecks = flecks.row(row)?;
        let mist = mist.row(row)?;
        let erosion = erosion.row(row)?;
        let basalt = basalt.row(row)?;
        for col in 0..frame.width {
            let x = frame.x(col);
            let wave = wave[col];
            let flecks = flecks[col];
            let mist = mist[col];
            let erosion = erosion[col];
            let columns = columns[col];
            let basalt = basalt[col];
            let sketch = 4.3 * veil[col] + 2.7 * cloud[col] + water * (2.5 + 7.0 * d) * (wave + 0.75 * flecks);
            let mut canvas = sky + rgb(1, 1, 1) * sketch + rgb(7, 6, 3) * bell((x - 0.58) / 0.23);
            if (y - SUN_Y).abs() < 0.046 {
                let disc = ((x - SUN_X) * ASPECT).hypot(y - SUN_Y);
                canvas = canvas.mix(sun, smooth(0.046, 0.0445, disc));
            }
            if water > 0.0 {
                let glitter = bell((x - SUN_X + 0.007 * wave) / (0.015 + 0.024 * d.abs()));
                canvas = canvas.mix(
                    rgb(252, 97, 45),
                    water * glitter * smooth(0.46, 1.65, wave - 0.6 * flecks) * bell(d / 0.21),
                );
            }
            for coast in &coasts {
                let land = smooth(-0.0009, 0.0009, y - coast[col]) * smooth(0.0, 0.055, -d + mist * 0.008);
                canvas = canvas.mix(rgb(115, 109, 114), land * 0.16);
            }
            let rock_x =
                x + water * (0.0023 + 0.073 * d) * (wave + 0.4 * flecks) + (0.00039 * erosion + 0.00058 * mist);
            let rock_y = HORIZON - d.abs() + water * (0.0025 + 0.095 * d) * (wave + flecks);
            let outline = outline(rock_x) + (profile[col] * 0.0031 + columns * 0.001);
            if rock_y - outline <= -0.001 {
                pixels.extend_from_slice(&canvas.pixel(study.rng.normal()));
                continue;
            }
            let arch = ((rock_x - 0.397) / 0.021).hypot((rock_y - 0.632) / 0.069)
                + (0.011 * erosion + 0.017 * columns + 0.081 * (74.0 * rock_y + 99.0 * rock_x).sin());
            let mut mask = smooth(-0.001, 0.001, rock_y - outline) * smooth(0.98, 1.04, arch);
            let mut rock =
                rgb(24, 25, 29) * (0.91 + 0.14 * columns + 0.12 * erosion + 0.11 * cloud[col] + 0.22 * basalt);
            let face = smooth(0.332, 0.421, rock_x)
                * smooth(0.608, 0.516, rock_y + 0.025 * columns)
                * smooth(-1.1, 1.1, columns + 0.7 * basalt + 0.48 * erosion);
            rock += rgb(57, 31, 17) * (face * smooth(0.38, 0.436, rock_x));
            mask *= 1.0 - 0.37 * bell((rock_y - HORIZON + 0.004 * mist) / 0.018);
            mask *= 1.0 - water * (0.43 + 0.57 * smooth(0.0, 0.18, d));
            pixels.extend_from_slice(&canvas.mix(rock, mask).pixel(study.rng.normal()));
        }
    }
    Some(pixels)
}
