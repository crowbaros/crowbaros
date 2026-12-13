// SPDX-License-Identifier: MIT

#![cfg(feature = "procedural")]

use crowbar_theme::procedural::{render, supports};

fn draw(file: &str, width: u32, height: u32) -> Vec<u8> {
    assert!(supports("graphite", file));
    let Some(pixels) = render("graphite", file, width, height, &|| false) else {
        panic!("could not draw {file} at {width} × {height}");
    };
    assert_eq!(pixels.len(), (width * height * 4) as usize);
    assert!(pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 255), "{file} opacity");
    pixels
}

fn check_study(file: &str, samples: &[(usize, usize, [u8; 3])]) {
    let pixels = draw(file, 320, 180);
    assert!(pixels == draw(file, 320, 180), "{file} lost its grain on a second draw");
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
fn graphite_fold_keeps_the_bright_crease_and_brushed_metal() {
    check_study(
        "fold.webp",
        &[
            (65, 57, [145, 149, 152]),
            (171, 101, [238, 237, 231]),
            (179, 92, [143, 147, 150]),
            (206, 100, [197, 198, 195]),
        ],
    );
    if let Some(other) = render("afterglow", "fold.webp", 320, 180, &|| false) {
        assert!(other != draw("fold.webp", 320, 180));
    }
}

#[test]
fn index_sets_the_ice_inlay_into_the_dial() {
    check_study(
        "index.webp",
        &[
            (56, 28, [30, 34, 39]),
            (160, 87, [36, 41, 45]),
            (169, 70, [72, 214, 231]),
            (160, 116, [74, 80, 85]),
        ],
    );
}

#[test]
fn lathe_turns_the_tool_marks_through_two_opposing_glints() {
    check_study(
        "lathe.webp",
        &[
            (23, 23, [20, 24, 28]),
            (154, 103, [19, 22, 26]),
            (179, 130, [84, 90, 94]),
            (248, 97, [197, 197, 195]),
            (125, 160, [202, 202, 199]),
        ],
    );
}

#[test]
fn lightwell_keeps_the_piers_opening_and_stair_in_the_cast_shadow() {
    check_study(
        "lightwell.webp",
        &[
            (20, 67, [28, 31, 35]),
            (113, 36, [91, 97, 101]),
            (172, 64, [198, 198, 196]),
            (217, 91, [216, 215, 211]),
            (221, 102, [75, 81, 86]),
            (227, 118, [20, 23, 27]),
        ],
    );
}

#[test]
fn quarry_reflects_the_sun_and_the_cut_in_the_rippled_lake() {
    check_study(
        "quarry.webp",
        &[
            (24, 25, [168, 171, 172]),
            (141, 47, [255, 254, 249]),
            (125, 99, [38, 43, 47]),
            (220, 108, [26, 30, 34]),
            (239, 134, [86, 92, 96]),
            (138, 155, [135, 140, 143]),
            (264, 164, [50, 55, 59]),
        ],
    );
}
