// SPDX-License-Identifier: MIT

mod details;
mod vessel;

use super::{Frame, Random, Rgb, Wash, band, bell, draw, ease, gray, hex};
use vessel::{BOWL, JAR};

const SCALE: f64 = 0.89;
const LEFT: f64 = 12.0;
const TOP: f64 = 119.0;

struct Window {
    sunlight: Wash,
    wall: Wash,
    plaster: Wash,
    stone: Wash,
}

impl Window {
    fn light(&self, x: f32, y: f32) -> Rgb {
        let table = ease((y - 972.0) / 3.0);
        let pane = x + 2.8 * (y - 972.0).max(0.0);
        let slant = y - 0.5 * pane;
        let panes = (band(pane, 190.0, 2250.0, 104.0) - band(pane, 712.0, 789.0, 91.0))
            * (1.0 - band(pane, 1950.0, 2011.0, 106.0));
        let sun = panes
            * (band(slant, -808.0, -301.0, 100.0) + band(slant, -219.0, 430.0, 100.0))
            * (0.9 + 0.06 * self.sunlight.at(x, y));
        let wall = hex(0xb7b5ae).mix(hex(0xe8ddcc), bell((x - 1230.0) / 1210.0) * bell((y - 505.0) / 1130.0))
            + gray(3.0 * self.wall.at(x, y) + 1.2 * self.plaster.at(x, y) - 19.0 * bell((y - 976.0) / 54.0));
        let stone = hex(0xd1c5ae).mix(hex(0xb5aa9a), ease((y - 975.0) / 580.0)) + gray(1.5 * self.stone.at(x, y));
        wall.mix(stone, table).mix(hex(0xfff4d8), sun * (0.69 + 0.12 * table))
    }
}

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut rng = Random::new(33891);
    let window = Window {
        sunlight: Wash::new(frame, &mut rng, 5, 3)?,
        wall: Wash::new(frame, &mut rng, 6, 4)?,
        plaster: Wash::new(frame, &mut rng, 92, 51)?,
        stone: Wash::new(frame, &mut rng, 21, 157)?,
    };
    let pen = details::paint(frame, &mut rng)?;
    let jar = JAR.sections(frame)?;
    let bowl = BOWL.sections(frame)?;
    draw(frame, rng, |col, row, px, py| {
        let x = (px - LEFT as f32) / SCALE as f32;
        let y = (py - TOP as f32) / SCALE as f32;
        let mut color = window.light(px, py);
        color = JAR.shadow(color, x, y);
        color = BOWL.shadow(color, x, y);
        color = JAR.glaze(color, x, &jar[row]);
        color = BOWL.glaze(color, x, &bowl[row]);
        pen.overlay(col, row, color)
    })
}
