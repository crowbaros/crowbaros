// SPDX-License-Identifier: MIT

use super::{
    Frame, Study, draw,
    ridge::{self, Ridge},
    sky::Sky,
};

const SUN_X: f32 = 0.569;

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut study = Study::new(frame, 702);
    let mut sky = Sky::new(
        &mut study,
        [(0.0, 0x372736), (0.19, 0x9a4850), (0.39, 0xf87b49), (0.54, 0xffbb70)],
        0xff933f,
        (SUN_X, 0.465),
        0.085,
        Some((0.432, 0.124)),
    )?;
    let mut ridge = |points: &[f64], roughness, colors| Ridge::new(frame, &mut study, points, roughness, colors, SUN_X);
    let mut layers = [
        ridge(
            &[0.39, 0.48, 0.44, 0.48, 0.42, 0.49, 0.51, 0.52, 0.48, 0.42, 0.45, 0.35],
            0.013,
            [0xcf5941, 0xffac61, 0xffc675],
        )?,
        ridge(
            &[0.49, 0.43, 0.50, 0.47, 0.55, 0.56, 0.6, 0.55, 0.51, 0.46, 0.49, 0.46],
            0.012,
            [0xa53b36, 0xff8651, 0xffab4d],
        )?,
        ridge(
            &[0.35, 0.43, 0.46, 0.55, 0.59, 0.58, 0.62, 0.65, 0.59, 0.58, 0.55],
            0.009,
            [0x722e34, 0xda5540, 0xff8b43],
        )?,
        ridge(
            &[0.63, 0.65, 0.69, 0.66, 0.68, 0.66, 0.63, 0.58, 0.55, 0.455, 0.42],
            0.01,
            [0x4b2330, 0xa63f38, 0xfa7840],
        )?,
        ridge(
            &[0.48, 0.52, 0.6, 0.62, 0.67, 0.75, 0.76, 0.78, 0.75, 0.74, 0.74],
            0.006,
            [0x331d29, 0x672831, 0xe15439],
        )?,
        ridge(
            &[0.79, 0.85, 0.83, 0.84, 0.82, 0.8, 0.765, 0.71, 0.69, 0.61, 0.59],
            0.004,
            [0x211920, 0x432027, 0xbb4231],
        )?,
        ridge(
            &[0.72, 0.76, 0.84, 0.86, 0.92, 0.94, 0.97, 0.97, 0.98],
            0.003,
            [0x19151b, 0x20171e, 0x6d2e2b],
        )?,
    ];
    draw(frame, study, |row, y, line| {
        ridge::paint(frame, row, y, line, &mut layers, |line| sky.paint(frame, row, y, line))
    })
}
