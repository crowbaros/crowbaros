// SPDX-License-Identifier: MIT

mod ash_isle;
mod caldera;
mod lava_glass;
mod open_vein;

use super::{Frame, Painter, bloom::bloom, color, field::Study, random::Random, relief, shape};

pub(super) fn painter(file: &str) -> Option<Painter> {
    match file {
        "open-vein.webp" => Some(open_vein::paint),
        "caldera.webp" => Some(caldera::paint),
        "lava-glass.webp" => Some(lava_glass::paint),
        "ash-isle.webp" => Some(ash_isle::paint),
        _ => None,
    }
}
