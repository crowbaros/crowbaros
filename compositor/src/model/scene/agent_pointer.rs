//! The picture of the Agent's pointer: a black arrowhead with a notched back,
//! a near-white outline, and a glow in the theme's focus color, made lighter
//! where that color is too dark to glow.
//!
//! All three come from the distance to one polygon, so the picture is drawn at
//! the size it is shown and is as sharp at every scale. The arrow's tip is its
//! outline's, as the tip of the person's pointer is.

use crate::{
    geometry::Rect,
    image::{Image, over, scaled},
};

/// Width and height of the picture, glow included, in logical pixels.
const SIDE: i32 = 44;
/// From the picture's top and left edges to the pixel at the arrow's tip, in
/// logical pixels.
const HOTSPOT: i32 = 12;
const ARROW: u32 = 0xff00_0000;
const OUTLINE: u32 = 0xfff5_fafc;
/// How far the arrow's edge is outside [`CORNERS`], which rounds it.
const ROUNDING: f32 = 1.6;
const OUTLINE_WIDTH: f32 = 1.5;
/// How far the glow reaches outside the outline.
const GLOW_REACH: f32 = 10.;
/// How opaque the glow is where it meets the outline.
const GLOW_STRENGTH: f32 = 0.7;
/// The least lightness of the glow's color, as the sum of its largest and
/// smallest channel: 45%.
const GLOW_LIGHTNESS: u32 = 230;
/// The arrow before it is rounded, from the outline's tip, in logical pixels:
/// its tip, its right wing, the curve of its notch, and its lower wing.
const CORNERS: [(f32, f32); 8] = [
    (2.2, 2.2),
    (16.4, 7.6),
    (11.7, 9.2),
    (10.3, 9.8),
    (9.8, 10.3),
    (9.2, 11.7),
    (7.6, 16.4),
    (2.2, 2.2),
];

/// Where the picture goes at a scale in 120ths, for its tip to mark the pixel
/// `tip`.
pub(crate) fn placed(tip: (i32, i32), scale_120: u32) -> Rect {
    let side = ((i64::from(SIDE) * i64::from(scale_120) + 60) / 120) as i32;
    let hotspot = hotspot(side);
    Rect::new(tip.0.saturating_sub(hotspot), tip.1.saturating_sub(hotspot), side, side)
}

/// The tip, in logical units, of a picture placed in them.
pub(crate) fn tip(picture: Rect) -> (i32, i32) {
    (picture.x.saturating_add(HOTSPOT), picture.y.saturating_add(HOTSPOT))
}

fn hotspot(side: i32) -> i32 {
    (HOTSPOT * side + SIDE / 2) / SIDE
}

/// The glow's color for a theme's focus color: the same hue and saturation, no
/// darker than [`GLOW_LIGHTNESS`].
fn glow_colour(accent: u32) -> u32 {
    let [_, channels @ ..] = accent.to_be_bytes().map(u32::from);
    let lightness = channels.iter().max().unwrap_or(&0) + channels.iter().min().unwrap_or(&0);
    let [red, green, blue] = channels.map(|channel| match lightness {
        0 => GLOW_LIGHTNESS / 2,
        1..GLOW_LIGHTNESS => channel * GLOW_LIGHTNESS / lightness,
        _ => channel,
    });
    0xff00_0000 | red << 16 | green << 8 | blue
}

/// The picture `side` pixels wide and high, its glow tinted with `accent`.
pub(crate) fn image(side: i32, accent: u32) -> Image {
    let mut image = Image::new(side, side);
    let scale = side as f32 / SIDE as f32;
    let tip = hotspot(side) as f32;
    let tint = glow_colour(accent);
    for (index, pixel) in image.pixels.iter_mut().enumerate() {
        let at = |pixel: i32| ((pixel as f32 + 0.5) - tip) / scale;
        let (x, y) = (at(index as i32 % side), at(index as i32 / side));
        let arrow = distance(x, y) - ROUNDING;
        let outline = arrow - OUTLINE_WIDTH;
        let coverage = |distance: f32| (0.5 - distance * scale).clamp(0., 1.);
        *pixel = scaled(tint, glow(outline));
        *pixel = over(scaled(OUTLINE, coverage(outline)), *pixel);
        *pixel = over(scaled(ARROW, coverage(arrow)), *pixel);
    }
    image
}

/// How opaque the glow is at a distance outside the outline.
fn glow(distance: f32) -> f32 {
    let left = (1. - distance.max(0.) / GLOW_REACH).max(0.);
    GLOW_STRENGTH * left * left
}

/// The distance from a point to [`CORNERS`], below zero inside.
fn distance(x: f32, y: f32) -> f32 {
    let mut nearest = f32::INFINITY;
    let mut inside = false;
    for edge in CORNERS.windows(2) {
        let ((ax, ay), (bx, by)) = (edge[0], edge[1]);
        let (dx, dy) = (bx - ax, by - ay);
        let along = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
        let (nx, ny) = (x - ax - along * dx, y - ay - along * dy);
        nearest = nearest.min(nx * nx + ny * ny);
        if (ay > y) != (by > y) && x < ax + (y - ay) / dy * dx {
            inside = !inside;
        }
    }
    if inside { -nearest.sqrt() } else { nearest.sqrt() }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCENTS: [u32; 6] = [
        0xff49_d7e8,
        0xff00_3c48,
        0xffe5_e5e5,
        0xffff_0000,
        0xffff_ffff,
        0xff00_0000,
    ];

    fn scales() -> impl Iterator<Item = u32> {
        (120..=360).step_by(6)
    }

    fn alpha(image: &Image, x: i32, y: i32) -> u32 {
        image.pixel(x, y).unwrap() >> 24
    }

    #[test]
    fn the_outlines_tip_is_on_the_pixel_the_pointer_marks_at_every_scale() {
        for marked in [(517, 303), (0, 0), (3, 700), (-40, -1)] {
            for scale in scales() {
                let rect = placed(marked, scale);
                let image = image(rect.width, 0xffff_0000);
                let (x, y) = (marked.0 - rect.x, marked.1 - rect.y);
                assert_eq!(image.pixel(x, y), Some(OUTLINE), "{scale}");
                let past = image.pixel(x - 1, y - 1).unwrap();
                assert_eq!(past & 0x0000_ffff, 0, "{scale}: the glow alone is past the tip");
                assert!(past >> 24 < 255, "{scale}");
            }
            let logical = placed(marked, 120);
            assert_eq!(tip(logical), marked);
            assert_eq!((logical.width, logical.height), (SIDE, SIDE));
        }
    }

    #[test]
    fn the_arrows_back_is_notched_between_its_wings_at_every_scale() {
        for scale in scales() {
            let side = placed((0, 0), scale).width;
            let image = image(side, 0xff49_d7e8);
            let at = |x: f32, y: f32| {
                let pixel = |at: f32| hotspot(side) + (at * side as f32 / SIDE as f32) as i32;
                image.pixel(pixel(x), pixel(y)).unwrap()
            };
            assert_eq!([at(8.5, 8.5), at(15., 7.5), at(7.5, 15.)], [ARROW; 3], "{scale}");
            assert!(at(14., 14.) >> 24 < 255, "{scale}: the notch");
        }
    }

    #[test]
    fn the_glow_keeps_the_themes_hue_and_is_never_too_dark_to_glow() {
        let spread = |[_, channels @ ..]: [u8; 4]| {
            let (most, least) = (channels.iter().max().unwrap(), channels.iter().min().unwrap());
            (u32::from(*most), u32::from(*least))
        };
        let channels = || (0..=255u32).step_by(15);
        for (red, green, blue) in
            channels().flat_map(|r| channels().flat_map(move |g| channels().map(move |b| (r, g, b))))
        {
            let accent = red << 16 | green << 8 | blue;
            let glow = glow_colour(accent);
            let ((most, least), (lit, unlit)) = (spread(accent.to_be_bytes()), spread(glow.to_be_bytes()));
            assert_eq!(glow >> 24, 255);
            assert!(lit + unlit + 2 >= GLOW_LIGHTNESS, "{accent:06x} {glow:08x}");
            if most + least >= GLOW_LIGHTNESS {
                assert_eq!(glow & 0x00ff_ffff, accent);
            } else {
                for (channel, lifted) in [red, green, blue].iter().zip(&glow.to_be_bytes()[1..]) {
                    let kept = f64::from(*channel) * f64::from(lit) - f64::from(*lifted) * f64::from(most);
                    assert!(kept.abs() <= 256., "{accent:06x} {glow:08x}");
                }
            }
        }
        assert_eq!(glow_colour(0xff00_3c48), 0xff00_bfe6);
    }

    #[test]
    fn the_glow_only_fades_from_the_outline_and_is_gone_before_the_pictures_edge() {
        for scale in scales() {
            let side = placed((0, 0), scale).width;
            let image = image(side, 0xff49_d7e8);
            for at in 0..side {
                for (x, y) in [(at, 0), (at, side - 1), (0, at), (side - 1, at)] {
                    assert_eq!(image.pixel(x, y), Some(0), "{scale} at {x},{y}");
                }
                let row: Vec<u32> = (0..side).map(|x| alpha(&image, x, at)).collect();
                let column: Vec<u32> = (0..side).map(|y| alpha(&image, at, y)).collect();
                for line in [row, column] {
                    if let Some(arrow) = line.iter().position(|alpha| *alpha == 255) {
                        assert!(line[..=arrow].is_sorted(), "{scale} line {at}: {line:?}");
                        assert!(line[..arrow].iter().any(|alpha| (1..128).contains(alpha)), "{scale}");
                    }
                }
            }
        }
        let steps: Vec<f32> = (0..=120).map(|tenth| glow(tenth as f32 / 10.)).collect();
        assert!(steps.is_sorted_by(|near, far| near >= far));
        assert_eq!((steps[0], steps[100]), (GLOW_STRENGTH, 0.));
    }

    #[test]
    fn the_accent_tints_the_glow_and_never_the_arrow_or_its_outline() {
        for scale in scales() {
            let side = placed((0, 0), scale).width;
            let pictures = ACCENTS.map(|accent| image(side, accent));
            for (index, first) in pictures[0].pixels.iter().enumerate() {
                let [solid, untinted @ ..] = first.to_be_bytes();
                for picture in &pictures {
                    let [alpha, colour @ ..] = picture.pixels[index].to_be_bytes();
                    assert_eq!(alpha, solid);
                    assert!(colour.iter().all(|channel| *channel <= alpha), "{scale}");
                    if alpha == 255 {
                        let near = colour.iter().zip(&untinted).all(|(a, b)| a.abs_diff(*b) <= 2);
                        assert!(near, "{scale} {first:08x} {:08x}", picture.pixels[index]);
                    }
                }
            }
            for solid in [ARROW, OUTLINE] {
                assert!(pictures[0].pixels.contains(&solid), "{scale} {solid:08x}");
            }
        }
    }

    #[test]
    fn the_arrow_grows_with_the_scale_and_its_edges_stay_one_pixel_thick() {
        let measured = |scale| {
            let side = placed((0, 0), scale).width;
            let image = image(side, 0xff49_d7e8);
            let count = |wanted: &dyn Fn(u32) -> bool| image.pixels.iter().filter(|pixel| wanted(**pixel)).count();
            let grown = side as f32 / SIDE as f32;
            let black = count(&|pixel| pixel == ARROW) as f32 / (grown * grown);
            let edges = count(&|pixel| pixel >> 24 == 255 && !matches!(pixel, ARROW | OUTLINE)) as f32 / grown;
            (black, edges)
        };
        let (black, edges) = measured(120);
        for scale in scales() {
            let (area, length) = measured(scale);
            assert!(area > black * 0.95, "{scale}: {area} of {black}");
            assert!((0.8..1.2).contains(&(length / edges)), "{scale}: {length} of {edges}");
        }
    }
}
