// SPDX-License-Identifier: MIT

#![cfg(feature = "procedural")]

use crowbar_theme::procedural::{render, supports};

fn draw(file: &str, width: u32, height: u32) -> Vec<u8> {
    assert!(supports("porcelain", file), "missing painter for {file}");
    let Some(pixels) = render("porcelain", file, width, height, &|| false) else {
        panic!("could not draw {file} at {width} × {height}");
    };
    assert_eq!(pixels.len(), (width * height * 4) as usize);
    assert!(pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 255), "{file} opacity");
    pixels
}

fn check_study(file: &str, samples: &[(usize, usize, [u8; 3])]) {
    let pixels = draw(file, 320, 180);
    assert!(pixels == draw(file, 320, 180), "{file} changed on a second draw");
    for &(x, y, expected) in samples {
        let start = (y * 320 + x) * 4;
        let actual = &pixels[start..start + 3];
        assert!(
            actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 2),
            "{file} at ({x}, {y}) gave {actual:?}, expected {expected:?}"
        );
    }
}

#[test]
fn inlay_lights_the_fluted_shade_ice_rim_and_table() {
    check_study(
        "inlay.webp",
        &[
            (26, 37, [30, 40, 54]),
            (141, 55, [83, 106, 124]),
            (148, 69, [72, 214, 231]),
            (159, 78, [255, 255, 225]),
            (192, 149, [142, 113, 78]),
        ],
    );
}

#[test]
fn slip_carries_the_gold_edge_between_ivory_and_blue_folds() {
    check_study(
        "slip.webp",
        &[
            (26, 37, [248, 237, 222]),
            (187, 35, [245, 226, 176]),
            (140, 63, [154, 112, 70]),
            (181, 101, [4, 25, 46]),
            (237, 102, [71, 109, 121]),
        ],
    );
}

#[test]
fn steep_keeps_the_cobalt_saucer_and_window_reflected_in_the_tea() {
    check_study(
        "steep.webp",
        &[
            (26, 37, [239, 230, 210]),
            (166, 54, [86, 110, 135]),
            (159, 78, [133, 100, 78]),
            (176, 90, [188, 113, 35]),
            (188, 88, [232, 228, 219]),
            (197, 106, [165, 151, 136]),
        ],
    );
}

#[test]
fn sunlit_clay_places_the_seeded_sprigs_vase_and_bowl_in_window_light() {
    check_study(
        "sunlit-clay.webp",
        &[
            (26, 37, [229, 220, 201]),
            (182, 55, [35, 56, 57]),
            (175, 106, [240, 240, 232]),
            (179, 111, [82, 110, 134]),
            (144, 123, [185, 136, 62]),
            (144, 132, [40, 58, 70]),
            (235, 138, [191, 178, 156]),
        ],
    );
}

#[test]
fn paper_skiff_reflects_the_wooded_shore_and_sail_below_the_misty_ridges() {
    check_study(
        "paper-skiff.webp",
        &[
            (134, 47, [255, 250, 224]),
            (29, 67, [108, 132, 139]),
            (156, 79, [178, 178, 170]),
            (8, 97, [27, 60, 73]),
            (181, 114, [255, 245, 216]),
            (266, 136, [158, 168, 164]),
            (137, 145, [219, 208, 180]),
        ],
    );
}
