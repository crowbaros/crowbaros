// SPDX-License-Identifier: MIT

#![cfg(feature = "procedural")]

use crowbar_theme::{
    ThemeStore,
    procedural::{MAX_EDGE, render, supports},
};
use std::{cell::Cell, path::Path};

const FILES: [&str; 5] = ["lightwell.webp", "quarry.webp", "lathe.webp", "fold.webp", "index.webp"];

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
fn both_graphite_variants_resolve_only_exact_family_and_file_pairs() {
    let config = tempfile::tempdir().unwrap();
    let system = Path::new(env!("CARGO_MANIFEST_DIR"));
    let store = ThemeStore::new(config.path().to_owned(), system.to_owned());
    for id in ["graphite", "graphite-daylight"] {
        let entry = store.get_theme(id).unwrap();
        assert_eq!(entry.backgrounds.len(), FILES.len());
        for file in entry.backgrounds {
            assert!(FILES.contains(&file.as_str()) && supports("graphite", &file), "{file}");
        }
    }
    for (family, file) in [
        ("Graphite", "fold.webp"),
        ("graphite-daylight", "quarry.webp"),
        ("unknown", "fold.webp"),
        ("graphite", "wallpapers/fold.webp"),
        ("graphite", "fold"),
        ("graphite", "ash-isle.webp"),
    ] {
        assert!(!supports(family, file));
        assert!(render(family, file, 32, 18, &|| panic!("unknown artwork ran")).is_none());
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
            (20, 67, [24, 28, 32]),
            (113, 36, [104, 109, 113]),
            (172, 64, [198, 198, 195]),
            (217, 91, [213, 212, 208]),
            (221, 102, [69, 75, 80]),
            (227, 118, [19, 22, 26]),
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

#[test]
fn lightwell_crops_keep_the_clouds_and_concrete_under_fresh_grain() {
    let file = "lightwell.webp";
    let full = draw(file, 320, 180);
    for (width, height) in [(320, 90), (100, 180)] {
        let crop = draw(file, width, height);
        let (w, h) = (width as usize, height as usize);
        let mut grain = 0;
        let mut patches = vec![0_i32; w * h / 100];
        for (i, pixel) in crop.as_chunks::<4>().0.iter().enumerate() {
            let (x, y) = (i % w, i / w);
            let j = ((y + (180 - h) / 2) * 320 + x + (320 - w) / 2) * 4;
            let delta = i32::from(pixel[0]) - i32::from(full[j]);
            grain += delta.abs();
            patches[y / 10 * (w / 10) + x / 10] += delta;
        }
        let area = (width * height) as i32;
        let lighting = patches.into_iter().map(i32::abs).sum::<i32>();
        assert!(grain > area, "the crop copied individual pixels");
        assert!(lighting < area, "the light over the concrete shifted");
    }
}

#[test]
fn fold_draws_fine_grain_above_the_authoring_resolution() {
    let pixels = draw("fold.webp", MAX_EDGE, 1);
    let metal = &pixels.as_chunks::<4>().0[..6400];
    let changes = metal
        .windows(2)
        .filter(|pair| pair[0][1].abs_diff(pair[1][1]) >= 2)
        .count();
    assert!(changes > metal.len() / 3, "the brushed metal lost its grain");
}

#[test]
fn graphite_uses_only_the_visible_area_even_at_extreme_aspect_ratios() {
    for file in FILES {
        for (w, h) in [(1, 1), (1, MAX_EDGE), (MAX_EDGE, 1)] {
            draw(file, w, h);
        }
        for (w, h) in [
            (0, 1),
            (1, 0),
            (1, MAX_EDGE + 1),
            (MAX_EDGE + 1, 1),
            (MAX_EDGE, 2049),
            (2049, MAX_EDGE),
            (u32::MAX, u32::MAX),
        ] {
            assert!(render("graphite", file, w, h, &|| panic!("invalid size ran")).is_none());
        }
    }
}

#[test]
fn cancelling_during_preparation_or_shading_discards_every_study() {
    for file in FILES {
        let calls = Cell::new(0);
        let paint = |stop| {
            calls.set(0);
            render("graphite", file, 73, 96, &|| {
                calls.set(calls.get() + 1);
                calls.get() == stop
            })
        };
        assert!(paint(0).is_some());
        let total = calls.get();
        assert!(total > 96);
        for stop in [1, 12, total - 48] {
            assert!(paint(stop).is_none(), "{file} ignored cancellation");
            assert_eq!(calls.get(), stop);
        }
    }
}
