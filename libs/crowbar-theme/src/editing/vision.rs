// SPDX-License-Identifier: MIT

use super::formats::srgb;
use crate::color::linear_rgb;

/// Full-severity color vision simulations from Machado, Oliveira and Fernandes (2009).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Vision {
    #[default]
    Standard,
    Protanopia,
    Deuteranopia,
    Tritanopia,
}

impl Vision {
    pub const ALL: [Self; 4] = [Self::Standard, Self::Protanopia, Self::Deuteranopia, Self::Tritanopia];

    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "Original",
            Self::Protanopia => "Protanopia",
            Self::Deuteranopia => "Deuteranopia",
            Self::Tritanopia => "Tritanopia",
        }
    }

    pub fn show(self, rgb: u32) -> u32 {
        let matrix = match self {
            Self::Standard => return rgb,
            Self::Protanopia => [
                [0.152286, 1.052583, -0.204868],
                [0.114503, 0.786281, 0.099216],
                [-0.003882, -0.048116, 1.051998],
            ],
            Self::Deuteranopia => [
                [0.367322, 0.860646, -0.227968],
                [0.280085, 0.672501, 0.047413],
                [-0.011820, 0.042940, 0.968881],
            ],
            Self::Tritanopia => [
                [1.255528, -0.076749, -0.178779],
                [-0.078411, 0.930809, 0.147602],
                [0.004733, 0.691367, 0.303900],
            ],
        };
        let [r, g, b] = linear_rgb(rgb);
        srgb(matrix.map(|[x, y, z]| x * r + y * g + z * b))
    }
}
