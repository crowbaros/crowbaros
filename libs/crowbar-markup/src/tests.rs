// SPDX-License-Identifier: MIT
use std::sync::Arc;

use image::{Rgba, RgbaImage};
use proptest::prelude::*;

use super::*;

fn editor(source: RgbaImage) -> Editor {
    let font = Font { family: "", bytes: &[] };
    Editor::new(Document::new(Arc::new(source), 1., font))
}

fn draw(editor: &mut Editor, tool: Tool, start: Point, end: Point) {
    editor.choose(tool);
    editor.begin(start, 0.);
    editor.motion(end, false, false);
    editor.finish();
}

#[test]
fn all_tool_shortcuts_select_their_original_tool() {
    let keys: String = editor::TOOLS
        .iter()
        .map(|tool| {
            let key = tool.details().1;
            assert_eq!(Tool::for_key(key), Some(*tool));
            key
        })
        .collect();
    assert_eq!(keys, "valfhcresdtkxi");
}

#[test]
fn lasso_clips_both_axes_and_rounds_partial_pixels_outward() {
    let region = Region {
        start: (5.25, -1.),
        end: (-2., 3.5),
    };
    assert_eq!(
        region.pixels((8., 6.), (12, 15)),
        Some(PixelRect {
            x: 0,
            y: 0,
            width: 8,
            height: 9
        })
    );
    for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(
            Region {
                start: (invalid, 1.),
                ..region
            }
            .pixels((8., 6.), (12, 15))
            .is_none()
        );
        assert!(region.pixels((8., invalid), (12, 15)).is_none());
    }
}

#[test]
fn rendering_an_invalid_crop_never_returns_the_uncropped_picture() {
    let mut e = editor(RgbaImage::new(16, 12));
    let picture = &mut e.document.picture;
    let full = picture.crop;
    for crop in [
        PixelRect { x: 1, ..full },
        PixelRect { y: 1, ..full },
        PixelRect { width: 0, ..full },
        PixelRect {
            height: u32::MAX,
            y: 1,
            ..full
        },
    ] {
        picture.crop = crop;
        assert!(picture.render().is_err());
    }
}

#[test]
fn crop_and_redaction_keep_source_coordinates_through_undo_and_redo() {
    let source = RgbaImage::from_fn(16, 12, |x, y| Rgba([x as u8, y as u8, 77, 255]));
    let mut e = editor(source.clone());
    draw(&mut e, Tool::Redact, Point::from_xy(8.1, 8.9), Point::from_xy(4.2, 3.7));
    draw(&mut e, Tool::Crop, Point::from_xy(12., 10.), Point::from_xy(3., 2.));
    let rendered = e.picture().render().unwrap();
    assert_eq!(rendered.dimensions(), (9, 8));
    for (x, y, pixel) in rendered.enumerate_pixels() {
        let expected = if (1..6).contains(&x) && (1..7).contains(&y) {
            Rgba([0, 0, 0, 255])
        } else {
            source[(x + 3, y + 2)]
        };
        assert_eq!(*pixel, expected);
    }
    e.history(false);
    e.history(false);
    assert_eq!(*e.picture().render().unwrap(), source);
    e.history(true);
    e.history(true);
    assert_eq!(e.picture().render().unwrap(), rendered);
}

proptest! {
    #[test]
    fn a_resized_preview_clips_drags_and_maps_back_to_the_same_screen_points(
        x in -500f32..2500., y in -500f32..1800.,
        width in 1u16..2048, height in 1u16..1536,
    ) {
        let size = Point::from_xy(f32::from(width), f32::from(height));
        let view = LassoView { logical_size: (1600., 900.), size };
        let start = view.logical(Point::from_xy(x, y));
        let end = view.logical(Point::from_xy(-1., -1.));
        let (left, top, right, bottom) = view.bounds(Region { start, end });
        prop_assert_eq!(Point::from_xy(left, top), Point::zero());
        let expected = Point::from_xy(x.clamp(0., size.x), y.clamp(0., size.y));
        prop_assert!(Point::from_xy(right, bottom).distance(expected) < 0.001);
    }

    #[test]
    fn the_crop_and_lasso_pick_the_same_pixels_inside_an_offset_crop(
        a in (-50i16..600, -50i16..400), b in (-50i16..600, -50i16..400),
    ) {
        let crop = PixelRect { x: 20, y: 10, width: 100, height: 64 };
        let local = |(x, y)| (f64::from(x) / 4., f64::from(y) / 4.);
        let image = |p| {
            let (x, y) = local(p);
            Point::from_xy(x as f32 + 20., y as f32 + 10.)
        };
        let lasso = Region { start: local(a), end: local(b) };
        let selected = lasso.pixels((100., 64.), (100, 64)).map(|r| PixelRect {
            x: r.x + crop.x, y: r.y + crop.y, ..r
        });
        prop_assert_eq!(Picture::recrop(image(a), image(b), crop), selected);
    }

    #[test]
    fn lasso_is_direction_independent_and_bounded(
        start in (-100.0f64..1100., -100.0f64..900.),
        end in (-100.0f64..1100., -100.0f64..900.),
        width in 1u32..=32768, height in 1u32..=32768,
    ) {
        let logical = (1000., 800.);
        let pixels = (width, height);
        let result = Region { start, end }.pixels(logical, pixels);
        prop_assert_eq!(result, Region { start: end, end: start }.pixels(logical, pixels));
        let overlaps = |a: f64, b: f64, limit: f64| a.min(b).max(0.) < a.max(b).min(limit);
        prop_assert_eq!(result.is_some(), overlaps(start.0, end.0, logical.0) && overlaps(start.1, end.1, logical.1));
        if let Some(r) = result {
            prop_assert!(r.width > 0 && r.height > 0);
            prop_assert!(r.x + r.width <= width && r.y + r.height <= height);
        }
    }

    #[test]
    fn cropped_viewport_round_trips_positions(
        x in 0u16..8192, y in 0u16..8192,
        u in 0u16..512, v in 0u16..256,
        scale in 0.125f32..32.,
    ) {
        let view = Viewport {
            origin: Point::from_xy(-121.25, 47.5), scale,
            crop: PixelRect { x: x.into(), y: y.into(), width: 512, height: 256 },
        };
        let at = Point::from_xy(f32::from(x + u), f32::from(y + v));
        let screen = view.screen(at);
        prop_assert!(view.contains(screen));
        prop_assert!(view.image(screen).distance(at) < 0.002);
    }

    #[test]
    fn rectangle_bounds_and_hit_testing_follow_translation(
        x in 0u16..1024, y in 0u16..1024, width in 1u16..512, height in 1u16..512,
        dx in -512i16..512, dy in -512i16..512,
    ) {
        let mut e = editor(RgbaImage::new(1, 1));
        let a = Point::from_xy(f32::from(x), f32::from(y));
        let b = Point::from_xy(f32::from(x + width), f32::from(y + height));
        let delta = Point::from_xy(f32::from(dx), f32::from(dy));
        draw(&mut e, Tool::Rectangle, b, a);
        e.document.picture.layers[0].translate(delta);
        let bounds = e.picture().layers[0].bounds().unwrap();
        prop_assert_eq!(Point::from_xy(bounds.left(), bounds.top()), a + delta);
        prop_assert_eq!(Point::from_xy(bounds.right(), bounds.bottom()), b + delta);
        prop_assert_eq!(e.picture().hit(a + delta, 0.), Some(0));
        prop_assert_eq!(e.picture().hit(b + delta + Point::from_xy(10., 10.), 0.), None);
    }

    #[test]
    fn both_redactions_replace_every_touched_pixel_independently_of_its_contents(
        x in 0u8..16, y in 0u8..16, w in 1u8..=16, h in 1u8..=16,
        rgb in any::<[u8; 3]>(), mosaic in any::<bool>(),
    ) {
        let render = |base| {
            let mut e = editor(RgbaImage::from_pixel(32, 32, base));
            e.mosaic = mosaic;
            let a = Point::from_xy(f32::from(x) + 0.125, f32::from(y) + 0.25);
            let b = Point::from_xy(f32::from(x + w) - 0.25, f32::from(y + h) - 0.125);
            draw(&mut e, Tool::Redact, a, b);
            e.picture().render().unwrap()
        };
        let base = Rgba([rgb[0], rgb[1], rgb[2], 255]);
        let image = render(base);
        let other = render(Rgba([!rgb[0], !rgb[1], !rgb[2], 255]));
        for (i, j, pixel) in image.enumerate_pixels() {
            if (x..x + w).contains(&(i as u8)) && (y..y + h).contains(&(j as u8)) {
                prop_assert_eq!(pixel[3], 255);
                prop_assert_eq!(*pixel, other[(i, j)]);
            } else {
                prop_assert_eq!(*pixel, base);
            }
        }
    }
}
