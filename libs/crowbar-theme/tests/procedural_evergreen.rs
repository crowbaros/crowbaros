// SPDX-License-Identifier: MIT

#![cfg(feature = "procedural")]

use crowbar_theme::procedural::{render, supports};

fn draw(file: &str, width: u32, height: u32) -> Vec<u8> {
    let Some(pixels) = render("evergreen", file, width, height, &|| false) else {
        panic!("could not draw {file} at {width} × {height}");
    };
    assert_eq!(pixels.len(), (width * height * 4) as usize);
    assert!(pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 255), "{file} opacity");
    pixels
}

#[test]
fn the_center_of_each_study_keeps_its_authored_landmarks_and_repeats_its_grain() {
    for (file, samples) in [
        (
            "heartwood.webp",
            [
                (1260, 200, [68, 116, 100]),
                (1280, 400, [143, 179, 145]),
                (1290, 700, [34, 73, 65]),
                (1249, 1271, [13, 39, 35]),
            ],
        ),
        (
            "hemlock.webp",
            [
                (1260, 200, [239, 239, 220]),
                (1272, 744, [47, 76, 50]),
                (1280, 750, [77, 101, 75]),
                (1289, 1380, [210, 219, 202]),
            ],
        ),
        (
            "cloudbreak.webp",
            [
                (1260, 200, [186, 187, 150]),
                (1280, 400, [232, 225, 179]),
                (1260, 939, [114, 134, 113]),
                (1249, 1271, [7, 26, 24]),
            ],
        ),
        (
            "stillwater.webp",
            [
                (1260, 200, [229, 228, 206]),
                (1270, 808, [138, 157, 143]),
                (1260, 939, [174, 183, 165]),
                (1249, 1271, [141, 164, 147]),
            ],
        ),
        (
            "tributary.webp",
            [
                (1260, 200, [34, 56, 53]),
                (1290, 700, [20, 55, 48]),
                (1270, 808, [164, 217, 226]),
                (1260, 939, [15, 37, 36]),
            ],
        ),
    ] {
        assert!(supports("evergreen", file), "{file} is unavailable");
        let pixels = draw(file, 64, 1440);
        assert!(pixels == draw(file, 64, 1440), "{file} changed on a second draw");
        for (x, y, expected) in samples {
            let start = (y * 64 + x - 1248) * 4;
            let actual = &pixels[start..start + 3];
            assert!(
                actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 6),
                "{file} at ({x}, {y}) gave {actual:?}"
            );
        }
    }
}
