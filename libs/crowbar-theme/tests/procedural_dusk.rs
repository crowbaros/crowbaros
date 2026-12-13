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

#[test]
fn clear_channel_frames_the_ice_and_frost_beacon_under_the_viaduct() {
    let pixels = study(
        "clear-channel.webp",
        &[
            (73, 135, [36, 34, 66]),
            (129, 141, [34, 31, 61]),
            (307, 165, [116, 105, 158]),
            (442, 256, [45, 43, 73]),
        ],
    );
    let color = |x: usize, y: usize| &pixels[(640 * y + x) * 4..][..3];
    let light = color(384, 240);
    assert!(light[0] > 115 && light[1] > 200 && light[2] > 220, "{light:?}");
    assert!((268..285).any(|y| (378..394).any(|x| {
        let p = color(x, y);
        p[1] > 95 && p[2] > 125 && p[0] < p[1] / 2
    })));
}

#[test]
fn hillside_local_suspends_two_lit_cars_above_a_wooded_valley() {
    let pixels = study(
        "hillside-local.webp",
        &[
            (74, 99, [186, 150, 186]),
            (253, 110, [198, 156, 185]),
            (453, 149, [254, 229, 204]),
            (80, 300, [18, 23, 47]),
        ],
    );
    for (x, y) in [(245, 126), (381, 131)] {
        let range = &pixels.as_chunks::<4>().0[640 * y + x - 7..640 * y + x + 7];
        assert!(
            range.iter().any(|p| p[0] > 215 && p[1] > 165),
            "missing lamp at ({x}, {y})"
        );
        assert!(
            range.iter().any(|p| p[0] < 110 && p[1] < 100),
            "missing car at ({x}, {y})"
        );
    }
    let valley = &pixels.as_chunks::<4>().0[640 * 260..640 * 285];
    assert!(valley.iter().filter(|p| p[0] > 135 && p[0] > p[2]).count() > 25);
}

#[test]
fn rain_delay_refracts_the_rose_and_lilac_streetlights_in_separate_drops() {
    let pixels = study(
        "rain-delay.webp",
        &[
            (64, 44, [29, 29, 57]),
            (135, 292, [101, 66, 97]),
            (383, 127, [128, 106, 173]),
            (510, 330, [90, 79, 114]),
            (592, 346, [33, 34, 62]),
        ],
    );
    for (x, y, channel) in [(91, 153, 0), (170, 213, 0), (517, 133, 2)] {
        let mut low = 255;
        let mut high = 0;
        for row in y - 5..=y + 5 {
            for col in x - 5..=x + 5 {
                let value = pixels[(640 * row + col) * 4 + channel];
                low = low.min(value);
                high = high.max(value);
            }
        }
        assert!(
            low < 75 && high > 185,
            "missing refraction at ({x}, {y}), range {low}..{high}"
        );
    }
}
