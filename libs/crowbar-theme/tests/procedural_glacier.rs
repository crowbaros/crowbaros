// SPDX-License-Identifier: MIT

#![cfg(feature = "procedural")]

use crowbar_theme::{
    ThemeStore,
    procedural::{MAX_EDGE, render, supports},
};
use std::{cell::Cell, path::Path};

const FILES: [&str; 5] = [
    "soundings.webp",
    "first-light.webp",
    "pressure.webp",
    "drift.webp",
    "frostline.webp",
];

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
        640,
        1440,
        &[
            (1280, 144, [242, 248, 252]),
            (1280, 700, [235, 249, 253]),
            (1280, 720, [183, 235, 245]),
            (1522, 739, [168, 223, 236]),
            (1589, 749, [159, 214, 231]),
            (1280, 800, [102, 205, 223]),
            (1280, 840, [168, 219, 232]),
            (1280, 890, [238, 255, 255]),
            (1280, 1368, [205, 232, 241]),
        ],
    );
}

#[test]
fn drift_keeps_the_floe_on_the_same_scanlines_in_a_centered_ultrawide_crop() {
    let full = draw("drift.webp", 1280, 720);
    let wide = draw("drift.webp", 1280, 360);
    let center = &full[1280 * 180 * 4..1280 * 540 * 4];
    let largest = center.iter().zip(wide).map(|(a, b)| a.abs_diff(b)).max().unwrap();
    assert!(
        largest <= 12,
        "the floe shifted across the crop by {largest} color levels"
    );
}

#[test]
fn soundings_keeps_the_peak_waterline_and_submerged_faces_in_portrait() {
    check_landmarks(
        "soundings.webp",
        912,
        1440,
        &[
            (1280, 72, [10, 28, 54]),
            (1474, 301, [17, 110, 160]),
            (1280, 385, [230, 251, 253]),
            (836, 541, [194, 228, 237]),
            (1280, 576, [122, 217, 230]),
            (1280, 648, [170, 235, 243]),
            (1280, 720, [22, 162, 202]),
            (1280, 936, [5, 73, 123]),
            (1280, 1296, [4, 15, 32]),
        ],
    );
}

#[test]
fn first_light_keeps_the_sun_mountain_shading_and_fjord_glitter() {
    check_landmarks(
        "first-light.webp",
        384,
        1440,
        &[
            (1280, 72, [126, 169, 197]),
            (1100, 502, [255, 253, 242]),
            (1450, 546, [150, 174, 197]),
            (1459, 739, [195, 214, 226]),
            (1100, 966, [219, 217, 202]),
            (1300, 1032, [231, 232, 213]),
            (1089, 1402, [90, 132, 144]),
        ],
    );
}

#[test]
fn both_glacier_variants_share_the_exact_family_and_wallpaper_names() {
    let config = tempfile::tempdir().unwrap();
    let system = Path::new(env!("CARGO_MANIFEST_DIR"));
    let store = ThemeStore::new(config.path().to_owned(), system.to_owned());
    for id in ["glacier", "glacier-daylight"] {
        let entry = store.get_theme(id).unwrap();
        assert_eq!(entry.backgrounds.len(), FILES.len());
        for file in FILES {
            assert!(entry.backgrounds.iter().any(|name| name == file));
            assert!(supports("glacier", file), "{id} lacks a painter for {file}");
        }
    }
    for (family, file) in [
        ("Glacier", "soundings.webp"),
        ("glacier-daylight", "first-light.webp"),
        ("unknown", "drift.webp"),
        ("glacier", "first_light.webp"),
        ("glacier", "pressure"),
        ("glacier", "wallpapers/soundings.webp"),
        ("glacier", "../drift.webp"),
        ("glacier", "frostline.webp\0"),
        ("glacier", "open-vein.webp"),
    ] {
        assert!(!supports(family, file));
        assert!(render(family, file, 32, 18, &|| panic!("unknown artwork ran")).is_none());
    }
}

#[test]
fn wide_and_tall_frames_keep_the_center_of_each_scene_under_fresh_grain() {
    for file in FILES {
        let full = draw(file, 320, 180);
        for (width, height) in [(320, 90), (100, 180)] {
            let crop = draw(file, width, height);
            let (w, h) = (width as usize, height as usize);
            let mut difference = 0;
            for (i, pixel) in crop.as_chunks::<4>().0.iter().enumerate() {
                let x = i % w + (320 - w) / 2;
                let y = i / w + (180 - h) / 2;
                let offset = (y * 320 + x) * 4;
                for (&a, &b) in pixel.iter().zip(&full[offset..offset + 3]) {
                    difference += u32::from(a.abs_diff(b));
                }
            }
            assert!(
                (width * height * 3..width * height * 6).contains(&difference),
                "{file} at {width} × {height} differed by {difference}"
            );
        }
    }
}

#[test]
fn each_study_rejects_invalid_sizes_and_draws_one_pixel_and_narrow_displays() {
    for file in FILES {
        for (width, height) in [
            (0, 1),
            (1, 0),
            (MAX_EDGE + 1, 1),
            (1, MAX_EDGE + 1),
            (MAX_EDGE, 2049),
            (2049, MAX_EDGE),
            (u32::MAX, u32::MAX),
        ] {
            assert!(render("glacier", file, width, height, &|| panic!("invalid size ran")).is_none());
        }
        draw(file, 1, 1);
        for (width, height) in [(MAX_EDGE, 1), (1, MAX_EDGE)] {
            let line = draw(file, width, height);
            let grain = line
                .as_chunks::<4>()
                .0
                .windows(2)
                .filter(|pair| pair[0][1].abs_diff(pair[1][1]) >= 2)
                .count();
            assert!(
                grain > MAX_EDGE as usize / 4,
                "{file} lost its grain at {width} × {height}"
            );
        }
    }
}

#[test]
fn cancellation_before_allocation_during_drawing_and_at_completion_discards_the_frame() {
    for file in FILES {
        let calls = Cell::new(0);
        let paint = |width, height, stop| {
            calls.set(0);
            render("glacier", file, width, height, &|| {
                calls.set(calls.get() + 1);
                calls.get() == stop
            })
        };
        assert!(paint(95, 54, 0).is_some());
        let total = calls.get();
        assert!(total > 54);
        for (width, height, stop) in [
            (MAX_EDGE, 2048, 1),
            (2048, MAX_EDGE, 1),
            (7680, 4320, 50),
            (95, 54, total / 2),
            (95, 54, total - 2),
            (95, 54, total),
        ] {
            assert!(paint(width, height, stop).is_none(), "{file} ignored cancellation");
            assert_eq!(calls.get(), stop, "{file} at {width} × {height}");
        }
    }
}
