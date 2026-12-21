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
    let keys: String = TOOLS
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
fn choosing_ink_with_a_redaction_selected_keeps_undo_for_the_visible_edit() {
    for style in [Redaction::Solid, Redaction::Mosaic, Redaction::Blur] {
        let mut e = editor(RgbaImage::new(64, 64));
        e.redaction = style;
        draw(&mut e, Tool::Redact, Point::from_xy(8., 8.), Point::from_xy(40., 40.));
        e.choose(Tool::Select);
        e.selected = Some(0);
        let ink = e.picture().layers[0].color ^ 0xffffff;
        e.color(ink);
        assert_eq!(e.current_color(), ink);
        e.history(false);
        assert!(e.picture().layers.is_empty());
        assert_eq!(e.current_color(), ink);
    }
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
    fn a_constrained_nudge_follows_its_axis_until_the_other_edge_hits_the_display(
        start in (0u16..=4096, 0u16..=3072),
        target in (0u16..=4096, 0u16..=3072),
        horizontal in any::<bool>(),
    ) {
        let start = (f64::from(start.0), f64::from(start.1));
        let target = (f64::from(target.0), f64::from(target.1));
        let display = (4096., 3072.);
        for (aspect, ratio) in [(Aspect::Square, 1.), (Aspect::Portrait, 0.75), (Aspect::Wide, 16. / 9.)] {
            let (x, y) = aspect.nudged_end(start, target, display, horizontal);
            let dx = x - start.0;
            let dy = y - start.1;
            prop_assert!(x >= -1e-9 && x <= display.0 + 1e-9 && y >= -1e-9 && y <= display.1 + 1e-9);
            prop_assert!(dx * (target.0 - start.0) >= 0. && dy * (target.1 - start.1) >= 0.);
            prop_assert!((dx.abs() - dy.abs() * ratio).abs() < 1e-9);
            if horizontal {
                prop_assert!((x - target.0).abs() < 1e-9 || y.min(display.1 - y) < 1e-9);
            } else {
                prop_assert!((y - target.1).abs() < 1e-9 || x.min(display.0 - x) < 1e-9);
            }
        }
    }

    #[test]
    fn source_bounds_enclose_exactly_the_extremes_of_the_surviving_pixels(
        edits in prop::collection::vec((any::<bool>(), any::<bool>(), 0u32..36, 1u32..14), 0..14),
        rect in (0u32..50, 0u32..50, 1u32..48, 1u32..48),
    ) {
        let source = RgbaImage::from_fn(36, 28, |x, y| Rgba([x as u8, y as u8, 0, 255]));
        let mut picture = editor(source).document.picture;
        for (rows, insert, start, length) in edits {
            let point = |v: u32| if rows { Point::from_xy(0., v as f32) } else { Point::from_xy(v as f32, 0.) };
            if let Some(band) = Band::new(picture.crop, point(start), point(start + length), insert) {
                prop_assert!(picture.splice(band));
            }
        }
        let (x, y, width, height) = rect;
        let x = x % picture.crop.width;
        let y = y % picture.crop.height;
        picture.crop = PixelRect {
            x, y,
            width: width.min(picture.crop.width - x),
            height: height.min(picture.crop.height - y),
        };
        let pixels = picture.render().unwrap();
        if let Some(grid) = picture.source_grid() {
            for (dx,dy,pixel) in pixels.enumerate_pixels() {
                let column = grid.columns[(x+dx) as usize];
                let row = grid.rows[(y+dy) as usize];
                let source = column.zip(row).map_or(Rgba([0;4]), |(x,y)| picture.source[(x,y)]);
                prop_assert_eq!(source,*pixel);
            }
        }
        let retained = pixels.pixels().filter(|p| p[3] != 0);
        let axis = |i: usize| {
            let values = retained.clone().map(|p| u32::from(p[i]));
            let low = values.clone().min()?;
            Some((low, values.max()? - low + 1))
        };
        let expected = axis(0).zip(axis(1)).map(|((x, width), (y, height))| PixelRect { x, y, width, height });
        prop_assert_eq!(picture.source_bounds(), expected);
    }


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
    fn integer_preview_edges_include_exactly_the_native_pixels_they_cover(
        extent in 1u32..=16_384, pixels in 1u32..=u32::MAX,
        a in 0u32..16_384, b in 0u32..16_384,
    ) {
        let lo = a.min(b) % extent;
        let hi = lo + 1 + a.max(b) % (extent - lo);
        let region = Region { start: (0., f64::from(lo)), end: (1., f64::from(hi)) };
        let rect = region.pixels((1., f64::from(extent)), (1, pixels)).unwrap();
        let edge = |i| u64::from(i) * u64::from(pixels);
        prop_assert_eq!(u64::from(rect.y), edge(lo) / u64::from(extent));
        prop_assert_eq!(u64::from(rect.y + rect.height), edge(hi).div_ceil(u64::from(extent)));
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
    fn all_redactions_replace_every_touched_pixel_independently_of_its_contents(
        x in 0u8..16, y in 0u8..16, w in 1u8..=16, h in 1u8..=16,
        rgb in any::<[u8; 3]>(), alpha in any::<u8>(),
        style in prop::sample::select(vec![Redaction::Solid, Redaction::Blur, Redaction::Mosaic]),
    ) {
        let render = |base| {
            let mut e = editor(RgbaImage::from_pixel(32, 32, base));
            e.redaction = style;
            let a = Point::from_xy(f32::from(x) + 0.125, f32::from(y) + 0.25);
            let b = Point::from_xy(f32::from(x + w) - 0.25, f32::from(y + h) - 0.125);
            draw(&mut e, Tool::Redact, a, b);
            e.picture().render().unwrap()
        };
        let base = Rgba([rgb[0], rgb[1], rgb[2], alpha]);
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

#[test]
fn blur_smooths_the_opaque_pattern_and_keeps_it_editable() {
    let mut e = editor(RgbaImage::from_pixel(120, 80, Rgba([216, 42, 24, 255])));
    e.redaction = Redaction::Blur;
    draw(&mut e, Tool::Redact, Point::from_xy(120., 80.), Point::zero());
    let covered = e.picture().render().unwrap();
    let mut colors = std::collections::BTreeSet::new();
    for row in covered.rows() {
        let mut previous = None;
        for &Rgba([r, g, b, a]) in row {
            assert_eq!((r, r, 255), (g, b, a));
            assert!(previous.is_none_or(|before: u8| before.abs_diff(r) < 12));
            previous = Some(r);
            colors.insert(r);
        }
    }
    assert!(colors.len() > 12);
    e.history(false);
    assert_eq!(e.picture().render().unwrap(), e.picture().source);
    e.history(true);
    assert_eq!(e.picture().render().unwrap(), covered);
}

#[test]
fn highlights_on_transparent_artwork_export_straight_rgba_without_altering_uncovered_pixels() {
    let mut source = RgbaImage::new(64, 32);
    source[(1, 1)] = Rgba([46, 197, 77, 30]);
    let mut e = editor(source);
    e.color(0xff0000);
    draw(
        &mut e,
        Tool::Highlighter,
        Point::from_xy(10., 16.),
        Point::from_xy(54., 16.),
    );
    let image = e.picture().render().unwrap();
    assert_eq!(image[(32, 16)], Rgba([255, 0, 0, 96]));
    assert_eq!(image[(1, 1)], Rgba([46, 197, 77, 30]));
}

#[test]
fn label_edits_cannot_outlive_their_layer() {
    let mut e = editor(RgbaImage::new(80, 40));
    let mut picture = e.picture().clone();
    picture.layers.push(Mark {
        shape: Shape::Text {
            text: "Label".into(),
            pill: true,
            wrap: 80.,
        },
        start: Point::zero(),
        end: Point::from_xy(60., 20.),
        color: 0xff0000,
        width: 4.,
    });
    e.document.commit(picture);
    e.begin_text(Point::zero(), Some(0), |_| ());
    assert!(e.label.is_some());
    e.history(false);
    assert!(e.label.is_none());
    assert!(e.finish_text("").is_ok());
    assert!(e.picture().layers.is_empty());
    e.history(true);
    e.begin_text(Point::zero(), Some(0), |_| ());
    e.document.undo();
    assert!(e.finish_text("").is_err());
}

#[test]
fn a_lasso_in_an_unmeasured_view_never_selects_pixels() {
    let start = (0., 0.);
    for bad in [0., -1., f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let logical_size = (bad, 120.);
        let view = LassoView {
            logical_size,
            size: Point::from_xy(160., 120.),
        };
        assert_eq!(view.logical(Point::from_xy(10., 8.)), start);
        assert_eq!(view.screen((10., 8.)), Point::zero());
        assert_eq!(Aspect::Square.end(start, (10., 8.), logical_size), start);
        let view = LassoView {
            logical_size: (160., 120.),
            size: Point::from_xy(160., bad as f32),
        };
        assert_eq!(view.logical(Point::from_xy(10., 8.)), start);
        assert_eq!(view.screen((10., 8.)), Point::zero());
    }
}
