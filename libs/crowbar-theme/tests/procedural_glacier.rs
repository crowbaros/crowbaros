// SPDX-License-Identifier: MIT

#![cfg(feature = "procedural")]

use crowbar_theme::procedural::{render, supports};

fn draw(file: &str, width: u32, height: u32) -> Vec<u8> {
    assert!(supports("glacier", file), "missing painter for {file}");
    let Some(pixels) = render("glacier", file, width, height, &|| false) else {
        panic!("could not draw {file} at {width} × {height}");
    };
    assert_eq!(pixels.len(), (width * height * 4) as usize);
    assert!(pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 255), "{file} opacity");
    pixels
}

fn check_landmarks(file: &str, width: u32, height: u32, samples: &[(usize, usize, [u8; 3])]) {
    let pixels = draw(file, width, height);
    assert!(pixels == draw(file, width, height), "{file} differs on a second draw");
    for &(x, y, expected) in samples {
        let col = x - (2560 - width as usize) / 2;
        let row = y - (1440 - height as usize) / 2;
        let offset = (row * width as usize + col) * 4;
        let actual = &pixels[offset..offset + 3];
        assert!(
            actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 5),
            "{file} at ({x}, {y}) gave {actual:?}, expected {expected:?}"
        );
    }
}

#[test]
fn pressure_keeps_the_light_and_dark_folds_of_the_authored_center_band() {
    check_landmarks(
        "pressure.webp",
        2560,
        16,
        &[
            (128, 720, [23, 84, 146]),
            (384, 720, [178, 240, 243]),
            (640, 720, [42, 63, 95]),
            (1280, 720, [84, 184, 208]),
            (1792, 720, [137, 222, 231]),
            (2176, 720, [35, 60, 109]),
        ],
    );
}

#[test]
fn frostline_traces_ice_and_frost_over_beveled_slate_shelves() {
    check_landmarks(
        "frostline.webp",
        2560,
        16,
        &[
            (384, 720, [21, 37, 55]),
            (1005, 720, [73, 215, 232]),
            (1174, 720, [111, 219, 233]),
            (1317, 720, [24, 38, 48]),
            (1551, 720, [73, 215, 232]),
            (1920, 720, [9, 28, 49]),
        ],
    );
}

#[test]
fn drift_keeps_the_floe_facets_and_their_rippled_reflection_in_portrait() {
    check_landmarks(
        "drift.webp",
        16,
        1440,
        &[
            (1280, 144, [242, 248, 252]),
            (1280, 700, [235, 249, 253]),
            (1280, 720, [183, 235, 245]),
            (1280, 800, [102, 205, 223]),
            (1280, 840, [168, 219, 232]),
            (1280, 890, [238, 255, 255]),
            (1280, 1368, [205, 232, 241]),
        ],
    );
}

#[test]
fn soundings_keeps_the_peak_waterline_and_submerged_faces_in_portrait() {
    check_landmarks(
        "soundings.webp",
        16,
        1440,
        &[
            (1280, 72, [10, 28, 54]),
            (1280, 385, [230, 251, 253]),
            (1280, 576, [122, 217, 230]),
            (1280, 648, [170, 235, 243]),
            (1280, 720, [22, 162, 202]),
            (1280, 936, [5, 73, 123]),
            (1280, 1296, [4, 15, 32]),
        ],
    );
}
