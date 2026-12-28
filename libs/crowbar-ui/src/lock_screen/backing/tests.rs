// SPDX-License-Identifier: MIT

use super::*;
use crate::render_wallpaper;
use crowbar_protocol::launcher::TimeFormat;
use crowbar_theme::{
    ThemeColors,
    accessibility::display_colors,
    builtin_themes,
    color::Rgb,
    lock_screen::LockScreenLayout,
    wallpaper::{Adjustments, Dim, Plain, PlainWallpaper, Setup},
};
use proptest::{prelude::*, sample::select};

fn channels(color: u32) -> [f32; 3] {
    <[u8; 3]>::from(rgb_components(color)).map(f32::from)
}

fn blend(under: [f32; 3], over: [f32; 3], alpha: f32) -> [f32; 3] {
    std::array::from_fn(|i| (under[i] + (over[i] - under[i]) * alpha).round())
}

fn color([r, g, b]: [f32; 3]) -> u32 {
    from_rgb(r as u8, g as u8, b as u8)
}

fn sample(image: &RenderImage, at: (f32, f32)) -> [f32; 4] {
    let size = image.size(0);
    let (width, height) = (size.width.0 as usize, size.height.0 as usize);
    let (texels, _) = image.as_bytes(0).unwrap().as_chunks::<4>();
    let (x, y) = (at.0.clamp(0., (width - 1) as f32), at.1.clamp(0., (height - 1) as f32));
    let (left, top) = (x as usize, y as usize);
    let (right, below) = ((left + 1).min(width - 1), (top + 1).min(height - 1));
    let of = |column: usize, row: usize, channel: usize| f32::from(texels[row * width + column][channel]);
    [2, 1, 0, 3].map(|channel| {
        let mix = |one: f32, other: f32, share: f32| one + (other - one) * share;
        let (across, down) = (x.fract(), y.fract());
        mix(
            mix(of(left, top, channel), of(right, top, channel), across),
            mix(of(left, below, channel), of(right, below, channel), across),
            down,
        )
    })
}

fn shown(at: (f32, f32), geometry: &Geometry, wallpaper: &SampleWallpaper, canvas: u32, backing: &Backing) -> u32 {
    let mut behind = channels(canvas);
    if let Some(ground) = wallpaper.ground {
        behind = blend(
            channels(ground.top.rgb()),
            channels(ground.bottom.rgb()),
            at.1 / geometry.display.1,
        );
    } else if let Some((image, own)) = &wallpaper.image {
        let texels = image.size(0);
        let texels = (texels.width.0 as f32, texels.height.0 as f32);
        let own = (own.0 as f32, own.1 as f32);
        let scale = wallpaper.across() / geometry.display.0;
        let display = (geometry.display.0 * scale, geometry.display.1 * scale);
        let place = wallpaper.fit.place(own, display);
        let along = |at: f32, start: f32, length: f32, texels: f32| (at * scale - start) / length * texels - 0.5;
        let x = along(at.0, place.x, place.width, texels.0);
        let y = along(at.1, place.y, place.height, texels.1);
        if x >= -0.5 && y >= -0.5 && x <= texels.0 - 0.5 && y <= texels.1 - 0.5 {
            let [r, g, b, a] = sample(image, (x, y));
            behind = blend(behind, [r, g, b], a / 255.);
        }
    }
    if let Some(veil) = wallpaper.veil {
        behind = blend(behind, channels(veil.color.rgb()), veil.opacity);
    }
    if let Some(Shade { area, image }) = &backing.shade {
        let nodes = image.size(0);
        let along = |at: f32, start: f32, length: f32, nodes: i32| (at - start) / length * (nodes - 1) as f32;
        let x = along(at.0, area.x, area.width, nodes.width.0);
        let y = along(at.1, area.y, area.height, nodes.height.0);
        let [r, g, b, a] = sample(image, (x, y));
        behind = blend(behind, [r, g, b], a / 255.);
    }
    color(behind)
}

fn lowest(geometry: &Geometry, area: Area, wallpaper: &SampleWallpaper, canvas: u32, backing: &Backing) -> f64 {
    let (across, down) = (60_u16, 24_u16);
    (0..=down)
        .flat_map(|row| (0..=across).map(move |column| (column, row)))
        .map(|(column, row)| {
            let x = area.x + area.width * f32::from(column) / f32::from(across);
            let y = area.y + area.height * f32::from(row) / f32::from(down);
            contrast_ratio(backing.ink, shown((x, y), geometry, wallpaper, canvas, backing))
        })
        .fold(f64::MAX, f64::min)
}

fn colors() -> impl Strategy<Value = (ThemeColors, bool)> {
    let themes = builtin_themes();
    (select(themes), any::<bool>(), any::<[u32; 4]>()).prop_map(|(theme, shipped, random)| {
        let mut colors = theme.colors.clone();
        if !shipped {
            let [canvas, text, accent, surface] = random.map(|color| color & 0xff_ffff);
            colors.canvas = canvas;
            colors.text = text;
            colors.accent = accent;
            colors.surface = surface;
        }
        (colors, shipped)
    })
}

fn pictures() -> impl Strategy<Value = (Arc<RenderImage>, (u32, u32))> {
    let texel = prop_oneof![
        4 => any::<[u8; 3]>().prop_map(|[r, g, b]| [r, g, b, 255]),
        1 => any::<[u8; 4]>(),
        2 => select(vec![[0, 0, 0, 255], [255, 255, 255, 255], [255, 0, 0, 255], [0, 0, 255, 255], [0, 255, 0, 255]]),
    ];
    (
        1_u32..60,
        1_u32..40,
        proptest::collection::vec(texel, 1..12),
        1_u32..90,
        1_u32..40,
    )
        .prop_map(|(width, height, texels, run, times)| {
            let rgba = (0..width * height)
                .flat_map(|at| texels[(at / run) as usize % texels.len()])
                .collect();
            let image = render_wallpaper(width, height, rgba).unwrap();
            (image, (width * times, height * times + times / 2))
        })
}

prop_compose! {
    fn wallpapers()(
        picture in pictures(),
        plain in proptest::option::weighted(0.25, any::<[u32; 2]>()),
        fit in select(Fit::ALL.to_vec()),
        dim in 0_u8..=80,
        dimmed in any::<bool>(),
        tint in any::<bool>(),
        across in 640_f32..5000.,
    ) -> (SampleWallpaper, Adjustments) {
        let ground = plain.map(|[top, bottom]| Ground {
            top: Rgb::from_color(top & 0xff_ffff),
            bottom: Rgb::from_color(bottom & 0xff_ffff),
        });
        let adjustments = Adjustments { fit, dim: Dim::new(if dimmed { dim } else { 0 }).unwrap(), tint };
        let wallpaper = SampleWallpaper {
            image: ground.is_none().then_some(picture),
            ground,
            fit,
            display: Some(across),
            ..SampleWallpaper::default()
        };
        (wallpaper, adjustments)
    }
}

fn palette(colors: &ThemeColors) -> (UiPalette, ThemeColors) {
    let dark = relative_luminance(colors.canvas) < 0.2;
    let appearance = if dark {
        crowbar_theme::Appearance::Dark
    } else {
        crowbar_theme::Appearance::Light
    };
    let display = display_colors(appearance, colors);
    (UiPalette::from_display(&display), display.colors)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(192))]

    #[test]
    fn the_clock_and_the_date_read_on_every_pixel_behind_them(
        layout in select(LockScreenLayout::ALL.to_vec()),
        display in (213_f32..2600., 133_f32..1500.),
        (mut wallpaper, adjustments) in wallpapers(),
        (theme, _) in colors(),
        percent in 0..=ClockDim::MAX,
    ) {
        let (palette, colors) = palette(&theme);
        let plain = wallpaper.ground.map(|ground| PlainWallpaper { kind: Plain::Gradient, kept: Some(ground) });
        wallpaper.veil = Setup { adjustments, plain, ..Setup::default() }.veil(&colors);
        let geometry = Geometry::new(layout, display, TimeFormat::TwelveHour);
        let backing = Backing::behind(&geometry, &wallpaper, &palette, ClockDim::new(percent).unwrap());
        let high = palette.contrast == ContrastMode::High;
        let words = [
            Some((geometry.time.ink(), if high { 7. } else { 3. })),
            geometry.date.map(|line| (line.ink(), if high { 7. } else { 4.5 })),
        ];
        for (area, least) in words.into_iter().flatten() {
            let lowest = lowest(&geometry, area, &wallpaper, palette.canvas, &backing);
            prop_assert!(lowest >= least, "{lowest} of {least} with {:06x}", backing.ink);
        }
    }

    #[test]
    fn a_shade_fades_out_before_its_own_edge(
        display in (640_f32..2600., 500_f32..1500.),
        layout in select(LockScreenLayout::ALL.to_vec()),
    ) {
        let geometry = Geometry::new(layout, display, TimeFormat::TwelveHour);
        let area = geometry.time.area;
        let checks = (0..64 * 36_u32)
            .flat_map(|at| if (at / 64 + at) % 2 == 0 { [255; 4] } else { [0, 0, 0, 255] })
            .collect();
        let checked = SampleWallpaper {
            image: Some((render_wallpaper(64, 36, checks).unwrap(), (64, 36))),
            ..SampleWallpaper::default()
        };
        let shade = Backing::behind(&geometry, &checked, &UiPalette::default(), ClockDim::default()).shade.unwrap();
        let size = shade.image.size(0);
        let (columns, rows) = (size.width.0 as usize, size.height.0 as usize);
        let (nodes, _) = shade.image.as_bytes(0).unwrap().as_chunks::<4>();
        for (at, node) in nodes.iter().enumerate() {
            let (column, row) = (at % columns, at / columns);
            if column == 0 || row == 0 || column == columns - 1 || row == rows - 1 {
                prop_assert_eq!(node[3], 0);
            }
        }
        prop_assert!(shade.area.x < area.x && shade.area.right() > area.right());
        prop_assert!(shade.area.width < area.width.max(geometry.date.unwrap().area.width) * 1.4 + 600.);
    }
}

fn solid(color: u32, across: f32) -> SampleWallpaper {
    let (r, g, b) = rgb_components(color);
    SampleWallpaper {
        image: Some((
            render_wallpaper(32, 18, [r, g, b, 255].repeat(32 * 18)).unwrap(),
            (32, 18),
        )),
        display: Some(across),
        ..SampleWallpaper::default()
    }
}

#[test]
fn a_quiet_picture_that_reads_gets_no_shade_and_the_ink_of_the_theme_when_it_can() {
    let geometry = Geometry::new(LockScreenLayout::Centered, (1920., 1080.), TimeFormat::TwelveHour);
    for theme in builtin_themes() {
        let palette = UiPalette::from_theme(&theme);
        let own = Backing::behind(&geometry, &solid(palette.canvas, 1920.), &palette, ClockDim::default());
        assert_eq!((own.ink, own.shade.is_none()), (palette.text, true), "{}", theme.id);
        for (color, light_ink) in [(0x10_1418, true), (0xf4_f1ea, false)] {
            let backing = Backing::behind(&geometry, &solid(color, 1920.), &palette, ClockDim::default());
            assert!(backing.shade.is_none(), "{} on {color:06x}", theme.id);
            assert_eq!(
                relative_luminance(backing.ink) > 0.3,
                light_ink,
                "{} on {color:06x}",
                theme.id
            );
        }
    }
}

#[test]
fn dimming_softens_both_light_and_dark_ink_without_changing_between_them() {
    let geometry = Geometry::new(LockScreenLayout::Centered, (1920., 1080.), TimeFormat::TwelveHour);
    for theme in [
        crowbar_theme::builtin::nullkeel_dark(),
        crowbar_theme::builtin::high_contrast_light(),
    ] {
        let palette = UiPalette::from_theme(&theme);
        let least = if palette.contrast == ContrastMode::High {
            7.
        } else {
            4.5
        };
        for color in [0, 0xff_ffff] {
            let wallpaper = solid(color, 1920.);
            let mut previous = f64::MAX;
            for percent in 0..=ClockDim::MAX {
                let dim = ClockDim::new(percent).unwrap();
                let backing = Backing::behind(&geometry, &wallpaper, &palette, dim);
                let ratio = contrast_ratio(backing.ink, color);
                assert!(backing.shade.is_none());
                assert!(ratio >= least && ratio <= previous, "{percent}% on {color:06x}");
                previous = ratio;
            }
            let normal = Backing::behind(&geometry, &wallpaper, &palette, ClockDim::default());
            assert!(previous < contrast_ratio(normal.ink, color));
        }
    }
}

#[test]
fn dimming_dark_ink_never_lights_up_a_quiet_wallpaper() {
    let geometry = Geometry::new(LockScreenLayout::Centered, (1920., 1080.), TimeFormat::TwelveHour);
    let palette = UiPalette::from_theme(&crowbar_theme::builtin::nullkeel_dark());
    let dim = ClockDim::new(ClockDim::MAX).unwrap();
    for gray in [0x80_8080, 0xa0_a0a0] {
        let wallpaper = solid(gray, 1920.);
        let normal = Backing::behind(&geometry, &wallpaper, &palette, ClockDim::default());
        assert!(normal.shade.is_none());
        let softer = Backing::behind(&geometry, &wallpaper, &palette, dim);
        assert!(softer.shade.is_none(), "white backing over {gray:06x}");
        let contrast = contrast_ratio(softer.ink, gray);
        assert!(contrast >= TEXT && contrast < contrast_ratio(normal.ink, gray));
    }
}

#[test]
fn only_the_picture_behind_the_words_decides() {
    let geometry = Geometry::new(LockScreenLayout::Split, (1920., 1080.), TimeFormat::TwelveHour);
    let mut rgba = [16, 20, 28, 255].repeat(192 * 108);
    let (texels, _) = rgba.as_chunks_mut::<4>();
    for (at, texel) in texels.iter_mut().enumerate() {
        if at / 192 > 50 {
            *texel = [255; 4];
        }
    }
    let bright_below = SampleWallpaper {
        image: Some((render_wallpaper(192, 108, rgba).unwrap(), (1920, 1080))),
        ..SampleWallpaper::default()
    };
    let palette = UiPalette::default();
    let backing = Backing::behind(&geometry, &bright_below, &palette, ClockDim::default());
    assert_eq!((backing.ink, backing.shade.is_none()), (palette.text, true));
    let mut lower = Geometry::new(LockScreenLayout::Centered, (1920., 1080.), TimeFormat::TwelveHour);
    lower.time.area.y = 700.;
    lower.date.as_mut().unwrap().area.y = 860.;
    assert_ne!(
        Backing::behind(&lower, &bright_below, &palette, ClockDim::default()).ink,
        palette.text
    );
}

#[test]
fn a_calm_part_of_the_picture_keeps_its_look_beside_one_that_needs_a_shade() {
    let geometry = Geometry::new(LockScreenLayout::Left, (1920., 1080.), TimeFormat::TwelveHour);
    let words = geometry.time.area;
    let mut rgba = [244, 241, 234, 255].repeat(192 * 108);
    let (texels, _) = rgba.as_chunks_mut::<4>();
    for (at, texel) in texels.iter_mut().enumerate() {
        if at % 192 < ((words.x + 60.) / 10.) as usize {
            *texel = [40, 40, 40, 255];
        }
    }
    let half = SampleWallpaper {
        image: Some((render_wallpaper(192, 108, rgba).unwrap(), (1920, 1080))),
        ..SampleWallpaper::default()
    };
    let palette = UiPalette::from_theme(&crowbar_theme::builtin::nullkeel_light());
    let backing = Backing::behind(&geometry, &half, &palette, ClockDim::default());
    let over = |x: f32| shown((x, words.y + 40.), &geometry, &half, palette.canvas, &backing);
    assert_eq!(backing.ink, palette.text);
    assert!(relative_luminance(over(words.x + 10.)) > relative_luminance(0x28_2828) + 0.05);
    assert_eq!(over(words.right() - 20.), 0xf4_f1ea);
    assert!(backing.shade.unwrap().area.right() < words.right());
}
