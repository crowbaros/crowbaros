// SPDX-License-Identifier: MIT

#![cfg(feature = "procedural")]

use crowbar_theme::{
    ThemeStore,
    procedural::{MAX_EDGE, render, supports},
};
use std::{cell::Cell, path::Path};

const FILES: [&str; 5] = [
    "lilac-exchange.webp",
    "hillside-local.webp",
    "rain-delay.webp",
    "rooftop-choir.webp",
    "clear-channel.webp",
];

fn draw(file: &str, width: u32, height: u32) -> Vec<u8> {
    assert!(supports("dusk", file), "missing painter for {file}");
    let Some(pixels) = render("dusk", file, width, height, &|| false) else {
        panic!("could not draw {file} at {width} × {height}");
    };
    assert_eq!(pixels.len(), (width * height * 4) as usize);
    assert!(pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 255), "{file} opacity");
    pixels
}

fn study(file: &str, samples: &[(usize, usize, [u8; 3])]) -> Vec<u8> {
    let pixels = draw(file, 640, 360);
    assert!(pixels == draw(file, 640, 360), "{file} changed on a second draw");
    for &(x, y, expected) in samples {
        let start = (y * 640 + x) * 4;
        let actual = &pixels[start..start + 3];
        assert!(
            actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 8),
            "{file} at ({x}, {y}) gave {actual:?}, expected {expected:?}"
        );
    }
    pixels
}

#[test]
fn rooftop_choir_keeps_seven_swifts_above_the_water_tower() {
    let pixels = study(
        "rooftop-choir.webp",
        &[
            (105, 35, [196, 187, 215]),
            (246, 182, [78, 74, 115]),
            (82, 313, [97, 92, 132]),
            (305, 309, [153, 136, 170]),
            (609, 310, [202, 191, 211]),
        ],
    );
    for (x, y) in [
        (305, 164),
        (314, 145),
        (338, 150),
        (356, 126),
        (379, 140),
        (402, 123),
        (412, 110),
    ] {
        assert!(
            (y - 3..=y + 2).any(|row| (x - 3..=x + 3).any(|col| pixels[(row * 640 + col) * 4] < 170)),
            "missing swift at ({x}, {y})"
        );
    }
}

#[test]
fn lilac_exchange_places_the_stepped_tower_beside_the_crescent_and_reflects_the_sky() {
    let pixels = study(
        "lilac-exchange.webp",
        &[
            (72, 37, [58, 58, 106]),
            (318, 120, [254, 245, 221]),
            (310, 115, [169, 142, 188]),
            (478, 120, [158, 129, 181]),
            (379, 174, [229, 172, 189]),
            (390, 183, [43, 41, 71]),
            (261, 221, [109, 82, 122]),
            (251, 288, [68, 53, 88]),
        ],
    );
    let red = |x: usize, y: usize| pixels[(640 * y + x) * 4];
    assert!(red(392, 290) < red(260, 290));
}

#[test]
fn clear_channel_frames_the_ice_and_frost_beacon_under_the_viaduct() {
    let pixels = study(
        "clear-channel.webp",
        &[
            (73, 135, [36, 34, 66]),
            (129, 141, [34, 31, 61]),
            (307, 165, [116, 105, 158]),
            (442, 256, [45, 43, 73]),
        ],
    );
    let color = |x: usize, y: usize| &pixels[(640 * y + x) * 4..][..3];
    let light = color(384, 240);
    assert!(light[0] > 115 && light[1] > 200 && light[2] > 220, "{light:?}");
    assert!((268..285).any(|y| (378..394).any(|x| {
        let p = color(x, y);
        p[1] > 95 && p[2] > 125 && p[0] < p[1] / 2
    })));
}

#[test]
fn hillside_local_suspends_two_lit_cars_above_a_wooded_valley() {
    let pixels = study(
        "hillside-local.webp",
        &[
            (74, 99, [186, 150, 186]),
            (253, 110, [198, 156, 185]),
            (453, 149, [254, 229, 204]),
            (80, 300, [18, 23, 47]),
        ],
    );
    for (x, y) in [(245, 126), (381, 131)] {
        let range = &pixels.as_chunks::<4>().0[640 * y + x - 7..640 * y + x + 7];
        assert!(
            range.iter().any(|p| p[0] > 215 && p[1] > 165),
            "missing lamp at ({x}, {y})"
        );
        assert!(
            range.iter().any(|p| p[0] < 110 && p[1] < 100),
            "missing car at ({x}, {y})"
        );
    }
    let valley = &pixels.as_chunks::<4>().0[640 * 260..640 * 285];
    assert!(valley.iter().filter(|p| p[0] > 135 && p[0] > p[2]).count() > 25);
}

#[test]
fn rain_delay_refracts_the_rose_and_lilac_streetlights_in_separate_drops() {
    let pixels = study(
        "rain-delay.webp",
        &[
            (64, 44, [29, 29, 57]),
            (135, 292, [101, 66, 97]),
            (383, 127, [128, 106, 173]),
            (510, 330, [90, 79, 114]),
            (592, 346, [33, 34, 62]),
        ],
    );
    for (x, y, channel) in [(91, 153, 0), (170, 213, 0), (517, 133, 2)] {
        let mut low = 255;
        let mut high = 0;
        for row in y - 5..=y + 5 {
            for col in x - 5..=x + 5 {
                let value = pixels[(640 * row + col) * 4 + channel];
                low = low.min(value);
                high = high.max(value);
            }
        }
        assert!(
            low < 75 && high > 185,
            "missing refraction at ({x}, {y}), range {low}..{high}"
        );
    }
}

#[test]
fn dusk_and_daylight_share_only_the_five_exact_bundled_filenames() {
    let config = tempfile::tempdir().unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let store = ThemeStore::new(config.path().to_owned(), root.to_owned());
    for name in ["dusk", "dusk-daylight"] {
        let entry = store.get_theme(name).unwrap();
        assert_eq!(entry.backgrounds.len(), FILES.len());
        for file in FILES {
            assert!(entry.backgrounds.iter().any(|item| item == file));
            assert!(supports("dusk", file), "{name} lacks {file}");
        }
    }
    for (family, file) in [
        ("Dusk", "lilac-exchange.webp"),
        ("dusk-daylight", "rooftop-choir.webp"),
        ("unknown", "hillside-local.webp"),
        ("dusk", "clear-channel"),
        ("dusk", "wallpapers/clear-channel.webp"),
        ("dusk", "rain-delay.webp\0"),
        ("dusk", "open-vein.webp"),
    ] {
        assert!(!supports(family, file));
        assert!(render(family, file, 32, 18, &|| panic!("unknown artwork ran")).is_none());
    }
}

#[test]
fn centered_crops_keep_the_city_in_place_and_draw_fresh_grain() {
    for file in FILES {
        let full = draw(file, 320, 180);
        for (width, height) in [(320, 90), (100, 180), (320, 2)] {
            let crop = draw(file, width, height);
            let mut difference = 0;
            for (i, pixel) in crop.as_chunks::<4>().0.iter().enumerate() {
                let col = i as u32 % width + (320 - width) / 2;
                let row = i as u32 / width + (180 - height) / 2;
                let offset = ((320 * row + col) * 4) as usize;
                for (a, b) in pixel.iter().zip(&full[offset..offset + 4]) {
                    difference += u32::from(a.abs_diff(*b));
                }
            }
            let area = width * height;
            assert!(
                (4 * area..7 * area).contains(&difference),
                "{file} at {width} × {height} differed by {difference}"
            );
        }
    }
}

#[test]
fn invalid_sizes_stop_before_rendering_and_even_a_single_pixel_can_show_the_center() {
    for file in FILES {
        for (w, h) in [
            (0, 1),
            (1, 0),
            (MAX_EDGE + 1, 1),
            (1, MAX_EDGE + 1),
            (MAX_EDGE, 2049),
            (2049, MAX_EDGE),
            (8192, 4097),
            (u32::MAX, u32::MAX),
        ] {
            assert!(render("dusk", file, w, h, &|| panic!("invalid frame ran")).is_none());
        }
        draw(file, 1, 1);
        draw(file, 1, MAX_EDGE);
        let line = draw(file, MAX_EDGE, 1);
        let changes = line
            .as_chunks::<4>()
            .0
            .windows(2)
            .filter(|p| p[0][0].abs_diff(p[1][0]) >= 2)
            .count();
        assert!(changes > MAX_EDGE as usize / 3, "{file} lost native grain");
    }
}

#[test]
fn cancellation_before_allocation_during_painting_and_at_the_last_row_discards_every_study() {
    for file in FILES {
        let count = Cell::new(0);
        let paint = |w, h, stop| {
            count.set(0);
            render("dusk", file, w, h, &|| {
                count.set(count.get() + 1);
                count.get() == stop
            })
        };
        assert!(paint(96, 54, 0).is_some());
        let total = count.get();
        assert!(total > 54);
        for (w, h, stop) in [
            (MAX_EDGE, 2048, 1),
            (2048, MAX_EDGE, 1),
            (7680, 4320, 100),
            (96, 54, total / 2),
            (96, 54, total - 1),
        ] {
            assert!(paint(w, h, stop).is_none(), "{file} ignored cancellation");
            assert_eq!(count.get(), stop, "{file} at {w} × {h}");
        }
    }
}

#[test]
fn a_rain_trail_curves_smoothly_between_physical_rows_above_the_authoring_resolution() {
    let pixels = draw("rain-delay.webp", 3840, 48);
    let trail = |row: usize| &pixels.as_chunks::<4>().0[row * 3840 + 1035..row * 3840 + 1050];
    for row in 10..35 {
        let change: u32 = trail(row)
            .iter()
            .zip(trail(row + 1))
            .map(|(a, b)| u32::from(a[1].abs_diff(b[1])))
            .sum();
        assert!(change < 150, "the streak stepped at row {row} by {change} levels");
    }
}

#[test]
fn the_rooftop_keeps_its_ink_at_the_left_and_bottom_of_the_scene() {
    let pixels = draw("rooftop-choir.webp", 640, 360);
    let ink = |index: usize| u32::from(pixels[index * 4]);
    let bottom = (4..158).map(|x| ink(359 * 640 + x)).sum::<u32>() / 154;
    let left = (337..357).map(|y| ink(y * 640)).sum::<u32>() / 20;
    assert!(bottom.abs_diff(78) <= 1, "bottom edge was {bottom}");
    assert!(left.abs_diff(78) <= 1, "left edge was {left}");
}
