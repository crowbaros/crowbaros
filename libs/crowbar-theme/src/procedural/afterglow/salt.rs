// SPDX-License-Identifier: MIT

use super::{ASPECT, Frame, Study, clamp, columns, draw, hex, ramp};

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let dunes = columns(frame, |x| {
        [
            0.57 + 0.126 * (4.7 * x - 0.62).sin(),
            0.72 + 0.123 * (4.06 * x + 0.8).sin(),
            0.76 + 0.19 * (3.82 * x - 0.6).sin(),
        ]
    })?;
    let sand = [
        [(0.0, hex(0xffda9e)), (0.245, hex(0xdf8549))],
        [(0.0, hex(0xb85631)), (0.32, hex(0xf7a455))],
        [(0.0, hex(0xffe0a7)), (0.3, hex(0xed934e))],
    ];
    let sky = [(0.0, hex(0xe8b895)), (0.45, hex(0xffe2bc)), (0.72, hex(0xfff5de))];
    draw(frame, Study::new(frame, 824), |_, y, line| {
        for (col, pixel) in line.iter_mut().enumerate() {
            let x = frame.x(col);
            let mut color = ramp(y + x * 0.08, &sky);
            let distance = ((x - 0.389) * ASPECT).hypot(y - 0.399);
            color = color.mix(hex(0xfff9e6), clamp(0.5 + frame.full_height * (0.047 - distance)));
            for (crest, stops) in dunes[col].into_iter().zip(&sand) {
                let depth = y - crest;
                color = color.mix(ramp(depth, stops), clamp(depth * frame.full_height + 0.5));
            }
            *pixel = color;
        }
        Some(())
    })
}
