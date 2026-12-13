// SPDX-License-Identifier: MIT

#![cfg(feature = "procedural")]

use crowbar_theme::{
    ThemeStore,
    procedural::{render, supports},
};
use std::{cell::Cell, path::Path};

fn draw(file: &str, width: u32, height: u32) -> Vec<u8> {
    let Some(pixels) = render("ember", file, width, height, &|| false) else {
        panic!("could not draw {file} at {width} × {height}");
    };
    assert_eq!(pixels.len(), (width * height * 4) as usize);
    assert!(pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 255), "{file} opacity");
    pixels
}

#[test]
fn both_installed_ember_variants_have_painters_for_their_bundled_filenames() {
    let config = tempfile::tempdir().unwrap();
    let system = Path::new(env!("CARGO_MANIFEST_DIR"));
    let store = ThemeStore::new(config.path().to_owned(), system.to_owned());
    for id in ["ember", "ember-daylight"] {
        let entry = store.get_theme(id).unwrap();
        assert_eq!(entry.backgrounds.len(), 5);
        for file in entry.backgrounds {
            assert!(supports("ember", &file), "{id} has no painter for {file}");
        }
    }
    assert!(!supports("ember-daylight", "ash-isle.webp"));
}

#[test]
fn every_ember_study_repeats_its_landmarks_and_grain() {
    for (file, samples) in [
        (
            "open-vein.webp",
            [
                (92, 63, [34, 38, 46]),
                (202, 65, [255, 155, 23]),
                (238, 64, [255, 234, 91]),
            ],
        ),
        (
            "caldera.webp",
            [
                (36, 24, [59, 58, 72]),
                (190, 65, [255, 94, 41]),
                (117, 138, [255, 134, 26]),
            ],
        ),
        (
            "lava-glass.webp",
            [
                (36, 24, [29, 27, 31]),
                (143, 119, [225, 51, 38]),
                (190, 90, [193, 37, 18]),
            ],
        ),
        (
            "ash-isle.webp",
            [
                (126, 90, [14, 15, 17]),
                (180, 72, [243, 84, 40]),
                (122, 123, [136, 132, 126]),
            ],
        ),
        (
            "blue-vent.webp",
            [
                (46, 113, [254, 70, 12]),
                (125, 84, [149, 221, 233]),
                (230, 82, [38, 35, 41]),
            ],
        ),
    ] {
        assert!(supports("ember", file));
        let pixels = draw(file, 320, 180);
        assert!(pixels == draw(file, 320, 180), "{file} changed on a second draw");
        for (x, y, expected) in samples {
            let start = (y * 320 + x) * 4;
            let actual = &pixels[start..start + 3];
            assert!(
                actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 2),
                "{file} at ({x}, {y}) gave {actual:?}"
            );
        }
        let calls = Cell::new(0);
        let cancelled = || {
            calls.set(calls.get() + 1);
            calls.get() == 100
        };
        assert!(
            render("ember", file, 3840, 2160, &cancelled).is_none(),
            "{file} ignored cancellation"
        );
        assert_eq!(calls.get(), 100);
    }
}

#[test]
fn wide_and_portrait_keep_the_island_and_round_sun_in_place_under_fresh_grain() {
    let file = "ash-isle.webp";
    let full = draw(file, 320, 180);
    for (width, height) in [(320, 92), (112, 180)] {
        let crop = draw(file, width, height);
        let mut difference = 0_u32;
        for (i, pixel) in crop.as_chunks::<4>().0.iter().enumerate() {
            let x = i as u32 % width + (320 - width) / 2;
            let y = i as u32 / width + (180 - height) / 2;
            let start = ((y * 320 + x) * 4) as usize;
            for (a, b) in pixel.iter().zip(&full[start..start + 4]) {
                difference += u32::from(a.abs_diff(*b));
            }
        }
        assert!((width * height * 3..width * height * 7).contains(&difference));
    }
}

#[test]
fn a_single_scanline_or_column_can_crop_the_subject_away() {
    draw("caldera.webp", 16_384, 1);
    draw("blue-vent.webp", 1, 2048);
    draw("open-vein.webp", 1, 1);
}
