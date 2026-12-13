// SPDX-License-Identifier: MIT

#![cfg(feature = "procedural")]

use crowbar_theme::{
    ThemeStore,
    procedural::{MAX_EDGE, render, supports},
};
use std::{cell::Cell, path::Path};

const FILES: [&str; 5] = [
    "cloudbreak.webp",
    "stillwater.webp",
    "heartwood.webp",
    "hemlock.webp",
    "tributary.webp",
];

#[test]
fn both_installed_variants_use_the_same_five_exact_family_and_file_pairs() {
    let config = tempfile::tempdir().unwrap();
    let system = Path::new(env!("CARGO_MANIFEST_DIR"));
    let store = ThemeStore::new(config.path().to_owned(), system.to_owned());
    for id in ["evergreen", "evergreen-daylight"] {
        let entry = store.get_theme(id).unwrap();
        assert_eq!(entry.backgrounds.len(), FILES.len());
        for file in FILES {
            assert!(entry.backgrounds.iter().any(|f| f == file), "{id} is missing {file}");
            assert!(supports("evergreen", file), "{file} is unavailable");
        }
    }
    for (id, file) in [
        ("Evergreen", "cloudbreak.webp"),
        ("evergreen-daylight", "stillwater.webp"),
        ("evergreen", "open-vein.webp"),
        ("evergreen", "hemlock"),
        ("evergreen", "Heartwood.webp"),
        ("evergreen", "../tributary.webp"),
    ] {
        assert!(!supports(id, file));
        assert!(render(id, file, 16, 9, &|| panic!("unknown painter ran")).is_none());
    }
}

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

#[test]
fn a_single_band_across_the_horizon_keeps_the_same_horizontal_landmarks() {
    for (file, x, expected) in [
        ("cloudbreak.webp", 566, [7, 29, 27]),
        ("stillwater.webp", 1447, [26, 59, 51]),
        ("heartwood.webp", 1490, [68, 117, 101]),
        ("hemlock.webp", 410, [37, 67, 47]),
        ("tributary.webp", 861, [83, 165, 168]),
    ] {
        let pixels = draw(file, 2560, 32);
        let start = (16 * 2560 + x) * 4;
        let actual = &pixels[start..start + 3];
        assert!(
            actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 6),
            "{file} at ({x}, 720) gave {actual:?}"
        );
    }
}

#[test]
fn the_smallest_frames_and_single_rows_and_columns_are_opaque() {
    for file in FILES {
        draw(file, 1, 1);
    }
    draw("cloudbreak.webp", MAX_EDGE, 1);
    draw("stillwater.webp", 1, 2);
    draw("heartwood.webp", 1, MAX_EDGE);
    draw("hemlock.webp", 1, MAX_EDGE);
    draw("tributary.webp", 1, 2048);
}

#[test]
fn invalid_dimensions_do_no_work_and_cancelled_frames_return_no_pixels() {
    for file in FILES {
        for (w, h) in [
            (0, 1),
            (1, 0),
            (MAX_EDGE + 1, 1),
            (1, MAX_EDGE + 1),
            (MAX_EDGE, 2049),
            (2049, MAX_EDGE),
            (u32::MAX, u32::MAX),
        ] {
            assert!(render("evergreen", file, w, h, &|| panic!("invalid dimensions ran")).is_none());
        }
        let calls = Cell::new(0);
        let cancel = || {
            calls.set(calls.get() + 1);
            calls.get() == 100
        };
        assert!(render("evergreen", file, 7680, 4320, &cancel).is_none());
        assert_eq!(calls.get(), 100);
    }
}

#[test]
fn cropping_a_double_scale_tributary_keeps_the_crowns_in_place_under_fresh_grain() {
    let wide = draw("tributary.webp", 5120, 64);
    let strip = draw("tributary.webp", 5120, 32);
    let offset = 16 * 5120 * 4;
    for (a, b) in strip.as_chunks::<4>().0.iter().zip(wide[offset..].as_chunks::<4>().0) {
        let mut changes = [0, 1, 2].map(|i| i16::from(a[i]) - i16::from(b[i]));
        changes.sort_unstable();
        assert!(changes[2] - changes[0] <= 1, "color shifted from {a:?} to {b:?}");
    }
}
