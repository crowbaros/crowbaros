// SPDX-License-Identifier: MIT

mod grove;
mod lake;
mod ridge;

use super::{
    Frame, HEIGHT, Random, Rgb, WIDTH, Wash, bell, draw, ease, gray, hex, index,
    ink::{Ink, Pen, Point, cubic, transform},
    uniform,
};
use ridge::{Hills, Profile};

const SUN: (f32, f32) = (1070.0, 390.0);
const LAKE: f32 = 865.0;

struct Landscape<'a> {
    sky: Wash,
    clouds: Wash,
    mist: Wash,
    haze: Wash,
    hills: Hills,
    shore: Vec<f32>,
    pines: [Pen<'a>; 2],
    island: Wash,
}

impl<'a> Landscape<'a> {
    fn new(frame: &'a Frame<'a>, rng: &mut Random) -> Option<Self> {
        let sky = Wash::new(frame, rng, 8, 21)?;
        let clouds = Wash::new(frame, rng, 18, 55)?;
        let mist = Wash::new(frame, rng, 6, 34)?;
        let haze = Wash::new(frame, rng, 13, 74)?;
        let hills = Hills::new(frame, rng)?;
        let shore = Profile::new(
            frame,
            rng,
            [758, 829, 891, 933, 992, 989, 996, 941, 823, 761, 635],
            0.53,
        )?;
        Some(Self {
            sky,
            clouds,
            mist,
            haze,
            hills,
            shore: shore.columns(frame)?,
            pines: grove::paint(frame, rng, &shore)?,
            island: Wash::new(frame, rng, 77, 38)?,
        })
    }

    fn sample(&self, col: usize, row: usize, x: f32, y: f32) -> Rgb {
        let mist = 0.64 * self.mist.at(x, y) + 0.31 * self.haze.at(x, y);
        let island = hex(0x1b3c49) + gray(4.0 * self.island.at(x, y) + 4.0 * mist);
        let cover = ease(y - self.shore[col] + 0.5);
        if cover >= 1.0 {
            return island;
        }
        let sun = (x - SUN.0).hypot(y - SUN.1);
        let sky = hex(0xa8bcc0).mix(hex(0xffedce), ease((y + 296.0) / 981.0));
        let light = sky.mix(hex(0xffdeb4), 0.72 * bell(sun / 464.0))
            + gray(4.0 * self.sky.at(x, y) + 2.0 * self.clouds.at(x, y));
        let sky = light.mix(hex(0xfffae0), ease(119.0 - sun));
        let hills = self.hills.shade(sky, col, x, y, mist);
        let trees = self.pines.iter().fold(hills, |color, pen| pen.overlay(col, row, color));
        trees.mix(island, cover)
    }
}

pub(super) fn paint(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut rng = Random::new(44373);
    let land = Landscape::new(frame, &mut rng)?;
    let swell = Wash::new(frame, &mut rng, 12, 275)?;
    let waves = Wash::new(frame, &mut rng, 26, 848)?;
    let ripples = Wash::new(frame, &mut rng, 43, 1340)?;
    let (water, birds) = lake::paint(frame, &mut rng)?;
    draw(frame, rng, |col, row, x, y| {
        if y <= LAKE {
            return birds.overlay(col, row, water.overlay(col, row, land.sample(col, row, x, y)));
        }
        let wave = 0.37 * swell.at(x, y) + 0.26 * waves.at(x, y) + 0.37 * ripples.at(x, y);
        let distance = y - LAKE;
        let reflected = LAKE - distance * (0.8 + 0.22 * wave);
        let source =
            (reflected * (frame.full_height / HEIGHT) - (frame.full_height - frame.height as f32) * 0.5) as usize;
        let source = source.min(frame.height - 1);
        let reflection = land.sample(col, source, x, frame.y(source) * HEIGHT);
        let mut lake = hex(0xe9decc).mix(hex(0x82999d), ease(distance / 705.0));
        lake = lake.mix(reflection, 0.78 * bell(distance / 356.0));
        let glitter = bell((x - SUN.0) / (87.0 + 0.18 * distance));
        lake = lake.mix(hex(0xffedc6), 0.64 * glitter) + gray(wave * (5.0 + 14.0 * glitter));
        lake = lake.mix(hex(0xfffeed), ease(wave * 5.0 - 2.5) * glitter);
        if distance < 3.0 {
            lake = land.sample(col, row, x, y).mix(lake, ease(distance / 3.0));
        }
        water.overlay(col, row, lake)
    })
}
