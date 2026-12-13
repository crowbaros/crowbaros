// SPDX-License-Identifier: MIT

#![cfg(feature = "procedural")]

use crowbar_theme::{
    ThemeStore,
    procedural::{MAX_EDGE, render, supports},
};
use std::{cell::Cell, path::Path};

const FILES: [&str; 5] = [
    "sunlit-clay.webp",
    "paper-skiff.webp",
    "slip.webp",
    "steep.webp",
    "inlay.webp",
];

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

#[test]
fn the_two_variants_share_exact_porcelain_filenames() {
    let config = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(
        config.path().to_owned(),
        Path::new(env!("CARGO_MANIFEST_DIR")).to_owned(),
    );
    for id in ["porcelain", "porcelain-dark"] {
        let entry = store.get_theme(id).unwrap();
        assert_eq!(entry.backgrounds.len(), FILES.len());
        for file in FILES {
            assert!(entry.backgrounds.iter().any(|name| name == file));
            assert!(supports("porcelain", file), "{id} lacks a painter for {file}");
        }
    }
    for (family, file) in [
        ("Porcelain", "steep.webp"),
        ("porcelain-dark", "inlay.webp"),
        ("unknown", "slip.webp"),
        ("porcelain", "open-vein.webp"),
        ("porcelain", "wallpapers/inlay.webp"),
        ("porcelain", "../steep.webp"),
        ("porcelain", "paper-skiff"),
        ("porcelain", "sunlit-clay.webp\0"),
    ] {
        assert!(!supports(family, file));
        assert!(render(family, file, 1, 1, &|| panic!("unrecognized artwork ran")).is_none());
    }
}

#[test]
fn wide_and_portrait_crops_keep_the_scene_under_fresh_grain() {
    for file in FILES {
        let full = draw(file, 320, 180);
        for (w, h) in [(320, 90), (100, 180)] {
            let crop = draw(file, w, h);
            let mut difference = 0_u32;
            for (i, pixel) in crop.as_chunks::<4>().0.iter().enumerate() {
                let x = i as u32 % w + (320 - w) / 2;
                let y = i as u32 / w + (180 - h) / 2;
                let offset = ((y * 320 + x) * 4) as usize;
                for (a, b) in pixel.iter().zip(&full[offset..offset + 4]) {
                    difference += u32::from(a.abs_diff(*b));
                }
            }
            assert!(
                (w * h * 4..w * h * 9).contains(&difference),
                "{file} at {w} × {h} differed by {difference}"
            );
        }
    }
}

#[test]
fn extreme_aspects_draw_only_the_visible_pixels_and_invalid_sizes_do_no_work() {
    for file in FILES {
        for (width, height) in [(1, 1), (1, MAX_EDGE), (MAX_EDGE, 1)] {
            draw(file, width, height);
        }
        for (width, height) in [
            (0, 1),
            (1, 0),
            (MAX_EDGE + 1, 1),
            (1, MAX_EDGE + 1),
            (MAX_EDGE, 2049),
            (2049, MAX_EDGE),
            (8192, 4097),
            (u32::MAX, u32::MAX),
        ] {
            assert!(render("porcelain", file, width, height, &|| panic!("invalid frame ran")).is_none());
        }
    }
}

#[test]
fn cancelling_preparation_geometry_or_shading_discards_the_frame() {
    for file in FILES {
        let checks = Cell::new(0);
        let paint = |width, height, stop| {
            checks.set(0);
            render("porcelain", file, width, height, &|| {
                checks.set(checks.get() + 1);
                checks.get() == stop
            })
        };
        assert!(paint(73, 96, 0).is_some());
        let total = checks.get();
        assert!(total > 96);
        for (width, height, stop) in [
            (MAX_EDGE, 2048, 1),
            (2048, MAX_EDGE, 1),
            (3840, 2160, 100),
            (73, 96, total / 2),
            (73, 96, total - 12),
        ] {
            assert!(paint(width, height, stop).is_none(), "{file} ignored cancellation");
            assert_eq!(checks.get(), stop, "{file} at {width} × {height}");
        }
    }
}

#[test]
fn inlay_samples_new_grain_above_the_authoring_resolution() {
    let pixels = draw("inlay.webp", 7680, 1);
    let wall = &pixels.as_chunks::<4>().0[..2200];
    let changes = wall.windows(2).filter(|p| p[0][0].abs_diff(p[1][0]) >= 2).count();
    assert!(changes > wall.len() / 3, "the wall lost its fine grain");
}
