//! The scale a display starts at when the layout of displays does not name
//! it (see `layout.rs`): picked from its density, so that a person can read
//! a dense display without editing a file.
//!
//! A display's density is its pixels over its physical size, which the
//! kernel reads from its EDID. A scale of 1 suits a density of about 110
//! pixels an inch on a monitor, and about 135 on a laptop's panel, which is
//! looked at from closer. A display under 20 inches counts as a panel. The
//! scale is the density over that, to the nearest quarter, from 1 to 3.
//!
//! A display that reports no size gets 1, and so does one whose size cannot
//! be its own: under 4 inches, or of another shape than its pixels, as an
//! EDID that gives only the aspect ratio is.

use crate::model::output::SCALE_ONE;

const MM_PER_INCH: f64 = 25.4;
/// The density a scale of 1 suits on a monitor, in pixels an inch.
const MONITOR_DENSITY: f64 = 110.0;
/// The density a scale of 1 suits on a laptop's panel, looked at from
/// closer.
const PANEL_DENSITY: f64 = 135.0;
/// The diagonal under which a display counts as a panel.
const PANEL_INCHES: f64 = 20.0;
/// The smallest diagonal believed.
const SMALLEST_INCHES: f64 = 4.0;
/// How far the shape of the physical size may be from the shape of the
/// pixels, as a ratio of the two.
const SHAPE_SLACK: f64 = 1.2;

pub(crate) fn shape_matches(pixels: (i32, i32), mm: (u32, u32)) -> Option<bool> {
    let (width_mm, height_mm) = (f64::from(mm.0), f64::from(mm.1));
    if mm.0 == 0 || mm.1 == 0 || width_mm.hypot(height_mm) / MM_PER_INCH < SMALLEST_INCHES {
        return None;
    }
    if pixels.0 <= 0 || pixels.1 <= 0 {
        return Some(false);
    }
    let ratio = f64::from(pixels.0) / f64::from(pixels.1);
    let near = |ratio: f64| ratio.max(1.0 / ratio) <= SHAPE_SLACK;
    Some(near(ratio / (width_mm / height_mm)) || near(ratio / (height_mm / width_mm)))
}

/// The scale, in 120ths, a display of `pixels` starts at, given its
/// physical size in millimetres, where (0, 0) is none reported.
pub(crate) fn default_scale_120(pixels: (i32, i32), mm: (u32, u32)) -> u32 {
    if shape_matches(pixels, mm) != Some(true) {
        return SCALE_ONE;
    }
    let (width, height) = (f64::from(pixels.0), f64::from(pixels.1));
    let inches = f64::from(mm.0).hypot(f64::from(mm.1)) / MM_PER_INCH;
    let density = width.hypot(height) / inches;
    let suits = if inches < PANEL_INCHES {
        PANEL_DENSITY
    } else {
        MONITOR_DENSITY
    };
    let quarters = (density / suits * 4.0).round().clamp(4.0, 12.0);
    quarters as u32 * (SCALE_ONE / 4)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ordinary_1080p_monitor_starts_at_1() {
        assert_eq!(default_scale_120((1920, 1080), (531, 299)), 120);
        assert_eq!(default_scale_120((1920, 1080), (598, 336)), 120);
    }

    #[test]
    fn a_4k_27_inch_monitor_starts_at_one_and_a_half() {
        assert_eq!(default_scale_120((3840, 2160), (597, 336)), 180);
    }

    #[test]
    fn a_dense_laptop_panel_starts_above_1() {
        assert_eq!(default_scale_120((2256, 1504), (285, 190)), 180);
        assert_eq!(default_scale_120((2560, 1600), (286, 179)), 210);
        assert_eq!(default_scale_120((3840, 2160), (344, 194)), 240);
    }

    #[test]
    fn an_ordinary_laptop_panel_starts_at_1() {
        assert_eq!(default_scale_120((1920, 1080), (344, 194)), 120);
    }

    #[test]
    fn a_display_that_reports_no_size_starts_at_1() {
        assert_eq!(default_scale_120((3840, 2160), (0, 0)), 120);
        assert_eq!(default_scale_120((3840, 2160), (597, 0)), 120);
    }

    #[test]
    fn a_size_that_cannot_be_the_displays_own_starts_at_1() {
        assert_eq!(default_scale_120((3840, 2160), (16, 9)), 120);
        assert_eq!(default_scale_120((3840, 2160), (300, 300)), 120);
    }

    #[test]
    fn a_display_on_its_side_starts_as_it_would_upright() {
        assert_eq!(default_scale_120((2160, 3840), (597, 336)), 180);
        assert_eq!(default_scale_120((2160, 3840), (336, 597)), 180);
    }

    #[test]
    fn the_scale_is_never_above_3() {
        assert_eq!(default_scale_120((7680, 4320), (288, 162)), 360);
    }

    #[test]
    fn a_large_monitor_of_middling_density_is_in_quarter_steps() {
        assert_eq!(default_scale_120((5120, 2160), (925, 390)), 150);
        assert_eq!(default_scale_120((5120, 2880), (597, 336)), 240);
    }

    #[test]
    fn default_scale_is_always_accepted_by_set_output_scale() {
        let cases = [
            ((0, 0), (0, 0)),
            ((-100, 1080), (500, 300)),
            ((1920, 1080), (0, 0)),
            ((1920, 1080), (10, 10)),
            ((640, 480), (2000, 1500)),
            ((1920, 1080), (531, 299)),
            ((2256, 1504), (285, 190)),
            ((2560, 1600), (286, 179)),
            ((3840, 2160), (597, 336)),
            ((2160, 3840), (597, 336)),
            ((5120, 2160), (925, 390)),
            ((7680, 4320), (288, 162)),
            ((i32::MAX, i32::MAX), (u32::MAX, u32::MAX)),
        ];
        for (pixels, mm) in cases {
            let scale = default_scale_120(pixels, mm);
            assert!(
                (SCALE_ONE..=3 * SCALE_ONE).contains(&scale) && scale.is_multiple_of(30),
                "unexpected default scale {scale} for {pixels:?} {mm:?}"
            );
        }
    }
}
