// SPDX-License-Identifier: MIT

#![cfg(feature = "procedural")]

use crowbar_theme::{
    ThemeStore,
    procedural::{MAX_EDGE, render, supports},
};
use std::{cell::Cell, path::Path};

const FILES: [&str; 5] = [
    "last-light.webp",
    "dry-river.webp",
    "fold.webp",
    "salt.webp",
    "vesper.webp",
];

fn draw(file: &str, width: u32, height: u32) -> Vec<u8> {
    let Some(pixels) = render("afterglow", file, width, height, &|| false) else {
        panic!("could not draw {file} at {width} × {height}");
    };
    assert_eq!(pixels.len(), (width * height * 4) as usize);
    assert!(
        pixels.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255),
        "{file} opacity"
    );
    pixels
}

#[test]
fn both_afterglow_variants_use_the_exact_family_and_filenames() {
    let config = tempfile::tempdir().unwrap();
    let system = Path::new(env!("CARGO_MANIFEST_DIR"));
    let store = ThemeStore::new(config.path().to_owned(), system.to_owned());
    for id in ["afterglow", "afterglow-daylight"] {
        let entry = store.get_theme(id).unwrap();
        assert_eq!(entry.backgrounds.len(), FILES.len());
        for file in FILES {
            assert!(entry.backgrounds.iter().any(|name| name == file));
            assert!(supports("afterglow", file), "{id} lacks a painter for {file}");
        }
    }
    for (family, file) in [
        ("afterglow-daylight", "salt.webp"),
        ("Afterglow", "fold.webp"),
        ("unknown", "fold.webp"),
        ("graphite", "last-light.webp"),
        ("afterglow", "lightwell.webp"),
        ("afterglow", "wallpapers/fold.webp"),
        ("afterglow", "fold"),
    ] {
        assert!(!supports(family, file));
        assert!(render(family, file, 32, 18, &|| panic!("unknown artwork ran")).is_none());
    }
    if supports("graphite", "fold.webp") {
        let graphite = render("graphite", "fold.webp", 64, 36, &|| false).unwrap();
        assert!(graphite != draw("fold.webp", 64, 36));
    }
}

#[test]
fn the_seeded_sun_ridges_wash_sandstone_dunes_and_meteor_repeat() {
    for (file, samples) in [
        (
            "last-light.webp",
            [
                (30, 12, [99, 58, 68]),
                (183, 67, [255, 245, 204]),
                (136, 96, [226, 125, 80]),
                (180, 123, [111, 50, 53]),
            ],
        ),
        (
            "dry-river.webp",
            [
                (125, 83, [255, 245, 203]),
                (233, 78, [126, 62, 76]),
                (112, 118, [232, 158, 104]),
                (50, 160, [39, 26, 36]),
            ],
        ),
        (
            "fold.webp",
            [
                (44, 24, [78, 27, 31]),
                (117, 95, [24, 14, 26]),
                (182, 113, [157, 64, 40]),
                (217, 140, [234, 122, 72]),
            ],
        ),
        (
            "salt.webp",
            [
                (124, 71, [255, 251, 232]),
                (169, 132, [249, 202, 142]),
                (249, 118, [190, 93, 53]),
                (146, 172, [252, 216, 158]),
            ],
        ),
        (
            "vesper.webp",
            [
                (75, 42, [34, 27, 41]),
                (190, 73, [144, 174, 185]),
                (96, 128, [221, 106, 69]),
                (265, 124, [60, 37, 48]),
            ],
        ),
    ] {
        let pixels = draw(file, 320, 180);
        assert!(pixels == draw(file, 320, 180), "{file} differs on a second draw");
        for (x, y, expected) in samples {
            let offset = (320 * y + x) * 4;
            let sample = &pixels[offset..offset + 3];
            assert!(
                sample.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 2),
                "{file} at ({x}, {y}) gave {sample:?}"
            );
        }
    }
}

#[test]
fn wide_and_tall_displays_keep_the_center_of_the_scene_with_fresh_grain() {
    for file in FILES {
        let full = draw(file, 320, 180);
        for (width, height) in [(320, 90), (100, 180)] {
            let crop = draw(file, width, height);
            let mut difference = 0_u32;
            for (i, pixel) in crop.as_chunks::<4>().0.iter().enumerate() {
                let x = i as u32 % width + (320 - width) / 2;
                let y = i as u32 / width + (180 - height) / 2;
                let offset = ((y * 320 + x) * 4) as usize;
                for (a, b) in pixel.iter().zip(&full[offset..offset + 4]) {
                    difference += u32::from(a.abs_diff(*b));
                }
            }
            assert!(
                (width * height * 4..width * height * 7).contains(&difference),
                "{file} at {width} × {height} differed by {difference}"
            );
        }
    }
}

#[test]
fn subpixel_stars_keep_the_twilight_sky_dark() {
    let vesper = draw("vesper.webp", 32, 18);
    for pixel in &vesper.as_chunks::<4>().0[..32 * 4] {
        assert!(pixel[..3].iter().all(|&channel| channel < 60), "{pixel:?}");
    }
}

#[test]
fn invalid_sizes_stop_before_work_and_narrow_displays_draw_every_study() {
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
            assert!(render("afterglow", file, width, height, &|| panic!("invalid frame ran")).is_none());
        }
        for (width, height) in [(1, 1), (1, MAX_EDGE), (MAX_EDGE, 1)] {
            draw(file, width, height);
        }
    }
}

#[test]
fn each_study_honors_cancellation_before_and_during_a_render() {
    for file in FILES {
        let total = Cell::new(0);
        assert!(
            render("afterglow", file, 64, 36, &|| {
                total.set(total.get() + 1);
                false
            })
            .is_some()
        );
        assert!(total.get() >= 36);
        for (width, height, stop) in [
            (MAX_EDGE, 2048, 1),
            (2048, MAX_EDGE, 1),
            (3840, 2160, 100),
            (64, 36, total.get() - 1),
        ] {
            let checks = Cell::new(0);
            let cancelled = || {
                checks.set(checks.get() + 1);
                checks.get() == stop
            };
            assert!(render("afterglow", file, width, height, &cancelled).is_none());
            assert_eq!(checks.get(), stop, "{file} at {width} × {height}");
        }
    }
}
