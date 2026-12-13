// SPDX-License-Identifier: MIT

use super::{Frame, bloom::bloom, random::Random, render, supports};
use std::cell::Cell;

#[test]
fn only_exact_pairs_name_a_painter() {
    for (family, file) in [
        ("Ember", "open-vein.webp"),
        ("ember-dark", "open-vein.webp"),
        ("ember", "open-vein"),
        ("ember", "wallpapers/open-vein.webp"),
        ("ember", "../open-vein.webp"),
        ("ember", "open-vein.webp\0"),
        ("ember", "ember.py"),
        ("", ""),
    ] {
        assert!(!supports(family, file));
        assert!(render(family, file, 32, 18, &|| panic!("unknown painter ran")).is_none());
    }
}

#[test]
fn frame_budget_precedes_work_and_includes_hidpi_and_ultrawide_outputs() {
    for (width, height) in [
        (0, 1),
        (1, 0),
        (16385, 1),
        (1, 16385),
        (16384, 2049),
        (8192, 4097),
        (u32::MAX, u32::MAX),
    ] {
        assert!(
            render("ember", "open-vein.webp", width, height, &|| panic!(
                "invalid frame ran"
            ))
            .is_none()
        );
    }
    for (width, height) in [
        (1, 1),
        (3840, 2160),
        (5120, 2880),
        (5120, 1440),
        (2160, 3840),
        (7680, 4320),
        (16384, 2048),
        (2048, 16384),
        (8192, 4096),
    ] {
        let checks = Cell::new(0);
        assert!(
            render("ember", "open-vein.webp", width, height, &|| {
                checks.set(checks.get() + 1);
                true
            })
            .is_none()
        );
        assert_eq!(checks.get(), 1);
    }
}

#[test]
fn an_unallocatable_profile_returns_no_frame() {
    let frame = Frame::new(64, 36, &|| false).unwrap();
    let mut study = super::field::Study::new(&frame, 1);
    assert!(study.profile_at(1, 1, 0.5, usize::MAX, frame.full_width).is_none());
    assert!(study.profile(usize::MAX, 1, 0.5).is_none());
}

#[test]
fn cover_preserves_physical_pixel_centers() {
    let full = Frame::new(3840, 2160, &|| false).unwrap();
    let wide = Frame::new(3840, 1200, &|| false).unwrap();
    let tall = Frame::new(1200, 2160, &|| false).unwrap();
    for i in [0, 1, 599, 600, 1199] {
        assert_eq!(wide.y(i).to_bits(), full.y(i + 480).to_bits());
        assert_eq!(tall.x(i).to_bits(), full.x(i + 1320).to_bits());
        assert_eq!(wide.x(i).to_bits(), full.x(i).to_bits());
        assert_eq!(tall.y(i).to_bits(), full.y(i).to_bits());
    }
    let single = Frame::new(1, 1, &|| false).unwrap();
    assert_eq!(single.x(0).to_bits(), 0.5_f32.to_bits());
    assert_eq!(single.y(0).to_bits(), 0.5_f32.to_bits());
}

#[test]
fn authored_noise_and_spark_sequences_start_at_their_seeds() {
    for (seed, first) in [
        (9101, 0x3e86bb6f),
        (9102, 0x401064a3),
        (9103, 0x3d5ad7df),
        (9104, 0x3dce95b2),
        (9105, 0xbf34b174),
    ] {
        assert_eq!(Random::new(seed).normal().to_bits(), first);
    }
    let mut rng = Random::new(9102);
    for _ in 0..4 {
        rng.normal();
    }
    assert!((rng.uniform() - 0.9992611413348271).abs() < 1e-12);
    assert!((rng.normal64() - 0.01925420250515383).abs() < 1e-12);
    assert!((rng.exponential() - 1.0383376565434006).abs() < 1e-12);
}

#[test]
fn bloom_clamps_to_each_edge_and_can_stop_in_the_vertical_pass() {
    for (w, h) in [(1, 2048), (2048, 1), (31, 17)] {
        let frame = Frame::new(w, h, &|| false).unwrap();
        let mut mask = frame.plane(217).unwrap();
        bloom(&frame, &mut mask, 0.052).unwrap();
        assert!(mask.iter().all(|&v| v == 217));
    }
    let checks = Cell::new(0);
    let cancelled = || {
        checks.set(checks.get() + 1);
        checks.get() == 35
    };
    let frame = Frame::new(128, 32, &cancelled).unwrap();
    assert!(bloom(&frame, &mut vec![0; 128 * 32], 0.038).is_none());
    assert_eq!(checks.get(), 35);
}

#[test]
fn an_unallocatable_relief_row_stops_before_sampling() {
    let mut frame = Frame::new(1, 1, &|| false).unwrap();
    frame.width = usize::MAX;
    assert!(super::relief::shade::<u8>(&frame, |_, _| unreachable!(), |_, _, _, _, _| unreachable!()).is_none());
}
