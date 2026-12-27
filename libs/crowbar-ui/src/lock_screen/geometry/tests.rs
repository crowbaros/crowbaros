// SPDX-License-Identifier: MIT

use super::*;
use crowbar_theme::lock_screen::LockScreenLayout::{Centered, Left, Minimal, Split};
use gpui::{Font, FontRun, FontWeight, PlatformTextSystem, RenderGlyphParams, font, px};
use proptest::prelude::*;

fn apart(one: Area, other: Area) -> bool {
    one.right() <= other.x || other.right() <= one.x || one.bottom() <= other.y || other.bottom() <= one.y
}

proptest! {
    #[test]
    fn every_part_is_whole_on_the_display_and_clear_of_the_others(
        display in (213_f32..5200., 133_f32..3000.),
        layout in proptest::sample::select(LockScreenLayout::ALL.to_vec()),
        format in proptest::sample::select(TimeFormat::ALL.to_vec()),
    ) {
        let at = Geometry::new(layout, display, format);
        let parts: Vec<_> = [Some(at.time.area), at.date.map(|line| line.area), Some(at.card.area)]
            .into_iter()
            .flatten()
            .collect();
        for (index, part) in parts.iter().enumerate() {
            prop_assert!(part.x >= 4. && part.right() <= display.0 - 4., "{part:?}");
            prop_assert!(part.y >= 4. && part.bottom() <= display.1 - 4., "{part:?}");
            for other in &parts[index + 1..] {
                prop_assert!(apart(*part, *other), "{part:?} {other:?}");
            }
        }
        prop_assert!(at.card.inside() >= 160. && at.card.field >= 32.);
        prop_assert!(at.time.size >= 22. && at.date.is_none_or(|line| line.size >= 12.));
        prop_assert_eq!(at.card.avatar > 0., layout != Minimal && display.1 >= 180.);
    }

    #[test]
    fn a_preview_keeps_every_proportion(
        by in 0.05_f32..1.,
        layout in proptest::sample::select(LockScreenLayout::ALL.to_vec()),
    ) {
        let whole = Geometry::new(layout, (1920., 1080.), TimeFormat::TwelveHour);
        let small = whole.scaled(by);
        let near = |one: f32, other: f32| (one * by - other).abs() < 0.01;
        prop_assert!(near(whole.card.area.right(), small.card.area.right()));
        prop_assert!(near(whole.card.height(), small.card.area.height));
        prop_assert!(near(whole.card.inside(), small.card.inside()));
        prop_assert!(near(whole.time.size, small.time.size) && near(whole.display.1, small.display.1));
    }
}

#[test]
fn each_layout_has_its_own_composition() {
    let display = (1920., 1080.);
    let of = |layout| Geometry::new(layout, display, TimeFormat::TwelveHour);
    let middle = |area: Area| area.x + area.width / 2.;
    for layout in [Centered, Minimal] {
        let at = of(layout);
        assert_eq!(
            (at.along, middle(at.time.area), middle(at.card.area)),
            (Along::Middle, 960., 960.)
        );
    }
    let (centered, left, split, minimal) = (of(Centered), of(Left), of(Split), of(Minimal));
    assert_eq!(left.date.unwrap().area.x, left.card.area.x);
    assert_eq!(split.date.unwrap().area.x, left.card.area.x);
    assert!(left.card.area.right() < 960.);
    assert_eq!(split.time.area.x, left.time.area.x);
    assert!(split.card.area.x > 1300. && split.card.area.y > 700. && split.time.area.bottom() < 400.);
    assert!(minimal.time.size < centered.time.size * 0.6);
    assert!(minimal.card.area.height < split.card.area.height && split.card.area.height < centered.card.area.height);
    assert_eq!(minimal.card.avatar, 0.);
}

#[test]
fn a_short_time_at_an_edge_takes_less_room_and_moves_nothing() {
    for layout in LockScreenLayout::ALL {
        let whole = Geometry::new(layout, (1920., 1080.), TimeFormat::TwelveHour);
        assert_eq!(whole.saying("10:09 AM"), whole);
        let short = whole.saying("9:41 AM");
        let mut widened = short;
        widened.time.area.width = whole.time.area.width;
        assert_eq!(widened, whole);
        assert_eq!(
            short.time.area.width < whole.time.area.width,
            matches!(layout, Left | Split)
        );
        let day = Geometry::new(layout, (1920., 1080.), TimeFormat::TwentyFourHour);
        assert_eq!(day.saying("09:41"), day);
    }
}

#[test]
fn the_clock_keeps_room_for_every_time_and_date_at_every_weight() {
    let text = gpui_wgpu::CosmicTextSystem::new_without_system_fonts(crate::FONT_UI);
    let faces = [
        crate::MANROPE_REGULAR_TTF,
        include_bytes!("../../../fonts/Manrope-SemiBold.ttf"),
    ];
    text.add_fonts(faces.map(std::borrow::Cow::Borrowed).to_vec()).unwrap();
    let pairs = |hour: std::ops::Range<u32>, tail: &str| -> Vec<String> {
        hour.flat_map(|hour| (0..60).map(move |minute| (hour, minute)))
            .map(|(hour, minute)| format!("{hour}:{minute:02}{tail}"))
            .collect()
    };
    let two_digits = |text: String| if text.len() < 5 { format!("0{text}") } else { text };
    let days = [
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
    ];
    let months = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let dates = days.iter().flat_map(|day| {
        months
            .iter()
            .flat_map(move |month| (1..=31).map(move |number| format!("{day}, {month} {number}")))
    });
    let id = |weight| {
        let face = Font {
            weight,
            ..font(crate::FONT_UI)
        };
        text.font_id(&face).unwrap()
    };
    let regular = id(FontWeight::NORMAL);
    for letter in "0123456789:,ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz".chars() {
        let bounds = text
            .glyph_raster_bounds(&RenderGlyphParams {
                font_id: regular,
                glyph_id: text.glyph_for_char(regular, letter).unwrap(),
                font_size: px(1000.),
                subpixel_variant: Default::default(),
                scale_factor: 1.,
                is_emoji: false,
                subpixel_rendering: false,
                dilation: 0,
            })
            .unwrap();
        let (top, bottom) = (bounds.top().0 as f32 / 1000., bounds.bottom().0 as f32 / 1000.);
        assert!(top >= -TALLEST && bottom <= LOWEST, "{letter}: {top} to {bottom}");
    }
    for weight in [FontWeight::NORMAL, FontWeight::SEMIBOLD] {
        let face = id(weight);
        let widest = |lines: Vec<String>| {
            lines
                .into_iter()
                .map(|line| {
                    let runs = [FontRun {
                        len: line.len(),
                        font_id: face,
                    }];
                    f32::from(text.layout_line(&line, px(100.), &runs).width) / 100.
                })
                .fold(0., f32::max)
        };
        for (reached, kept) in [
            (
                widest([pairs(1..13, " AM"), pairs(1..13, " PM")].concat()),
                TIME_12_HOUR,
            ),
            (
                widest([pairs(1..10, " AM"), pairs(1..10, " PM")].concat()),
                TIME_ONE_DIGIT,
            ),
            (
                widest(pairs(0..24, "").into_iter().map(two_digits).collect()),
                TIME_24_HOUR,
            ),
            (widest(dates.clone().collect()), DATE),
        ] {
            assert!(
                reached <= kept && reached > kept * 0.93,
                "{weight:?}: {reached} of {kept}"
            );
        }
    }
}
