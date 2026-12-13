// SPDX-License-Identifier: MIT

#![cfg(feature = "procedural")]

use crowbar_theme::procedural::{render, supports};

fn draw(file: &str, width: u32, height: u32) -> Vec<u8> {
    assert!(supports("dusk", file), "missing painter for {file}");
    let Some(pixels) = render("dusk", file, width, height, &|| false) else {
        panic!("could not draw {file} at {width} × {height}");
    };
    assert_eq!(pixels.len(), (width * height * 4) as usize);
    assert!(pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 255), "{file} opacity");
    pixels
}

fn study(file: &str, samples: &[(usize, usize, [u8; 3])]) -> Vec<u8> {
    let pixels = draw(file, 640, 360);
    assert!(pixels == draw(file, 640, 360), "{file} changed on a second draw");
    for &(x, y, expected) in samples {
        let start = (y * 640 + x) * 4;
        let actual = &pixels[start..start + 3];
        assert!(
            actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 8),
            "{file} at ({x}, {y}) gave {actual:?}, expected {expected:?}"
        );
    }
    pixels
}

#[test]
fn rooftop_choir_keeps_seven_swifts_above_the_water_tower() {
    let pixels = study(
        "rooftop-choir.webp",
        &[
            (105, 35, [196, 187, 215]),
            (246, 182, [78, 74, 115]),
            (82, 313, [97, 92, 132]),
            (305, 309, [153, 136, 170]),
            (609, 310, [202, 191, 211]),
        ],
    );
    for (x, y) in [
        (305, 164),
        (314, 145),
        (338, 150),
        (356, 126),
        (379, 140),
        (402, 123),
        (412, 110),
    ] {
        assert!(
            (y - 3..=y + 2).any(|row| (x - 3..=x + 3).any(|col| pixels[(row * 640 + col) * 4] < 170)),
            "missing swift at ({x}, {y})"
        );
    }
}

#[test]
fn lilac_exchange_places_the_stepped_tower_beside_the_crescent_and_reflects_the_sky() {
    let pixels = study(
        "lilac-exchange.webp",
        &[
            (72, 37, [58, 58, 106]),
            (318, 120, [254, 245, 221]),
            (310, 115, [169, 142, 188]),
            (478, 120, [158, 129, 181]),
            (379, 174, [229, 172, 189]),
            (390, 183, [43, 41, 71]),
            (261, 221, [109, 82, 122]),
            (251, 288, [68, 53, 88]),
        ],
    );
    let red = |x: usize, y: usize| pixels[(640 * y + x) * 4];
    assert!(red(392, 290) < red(260, 290));
}
