// SPDX-License-Identifier: MIT

use crowbar_theme::{
    Appearance, ThemeColors, builtin_theme, builtin_themes, contrast_ratio,
    editing::{oklch_to_rgb, rgb_to_oklch},
};
use proptest::prelude::*;
use std::path::Path;

fn apart(a: u32, b: u32) -> f64 {
    let point = |rgb| {
        let [lightness, chroma, hue] = rgb_to_oklch(rgb);
        let (sin, cos) = hue.to_radians().sin_cos();
        [lightness, chroma * cos, chroma * sin]
    };
    let (a, b) = (point(a), point(b));
    a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt()
}

fn gray(rgb: u32) -> bool {
    rgb_to_oklch(rgb)[1] < 0.02
}

#[test]
fn the_agents_color_is_readable_and_its_own_in_every_shipped_theme() {
    let mut all: Vec<_> = builtin_themes()
        .into_iter()
        .map(|theme| (theme.id, theme.colors))
        .collect();
    let collection = Path::new(env!("CARGO_MANIFEST_DIR")).join("collection");
    let mut packages = 0;
    for entry in std::fs::read_dir(collection).unwrap() {
        let Ok(text) = std::fs::read(entry.unwrap().path().join("theme.json")) else {
            continue;
        };
        packages += 1;
        let manifest: serde_json::Value = serde_json::from_slice(&text).unwrap();
        for (name, variant) in manifest["variants"].as_object().unwrap() {
            let colors = serde_json::from_value(variant["colors"].clone()).unwrap();
            all.push((format!("{} {name}", manifest["id"]), colors));
        }
    }
    assert!(packages >= 15, "{packages}");
    all.push(("studio".into(), ThemeColors::studio_neutral()));
    for tone in Appearance::ALL {
        for studio in [false, true] {
            let colors = ThemeColors::high_contrast(tone, studio);
            all.push((format!("high contrast {tone:?} {studio}"), colors));
        }
    }
    for (name, c) in all {
        let agent = c.agent();
        for (role, surface) in [
            ("canvas", c.canvas),
            ("surface", c.surface),
            ("raised", c.surface_elevated),
        ] {
            let ratio = contrast_ratio(agent, surface);
            assert!(ratio >= 3., "{name} {agent:06x} on {role}: {ratio:.2}");
        }
        assert!(contrast_ratio(agent, c.canvas) >= 4.5, "{name} {agent:06x}");
        let neutral = gray(c.accent) && gray(c.focus);
        assert_eq!(gray(agent), neutral, "{name} {agent:06x}");
        let least = if neutral { 0.09 } else { 0.15 };
        for (role, other) in [("accent", c.accent), ("focus", c.focus), ("line", c.line)] {
            let distance = apart(agent, other);
            assert!(
                distance >= least,
                "{name} {agent:06x} {role} {other:06x}: {distance:.3}"
            );
        }
    }
}

#[test]
fn the_design_systems_palettes_have_the_agents_tokens_it_lists() {
    let design = include_str!("../../../DESIGN.md");
    for (token, colors) in [
        ("dark-agent", builtin_theme("nullkeel-dark").unwrap().colors),
        ("light-agent", builtin_theme("nullkeel-light").unwrap().colors),
        ("paper-agent", builtin_theme("warm-paper").unwrap().colors),
        ("studio-agent", ThemeColors::studio_neutral()),
    ] {
        let line = format!("  {token}: \"#{:06X}\"\n", colors.agent());
        assert!(design.contains(&line), "{line}");
    }
}

#[test]
fn a_gray_accent_or_a_raised_surface_moves_the_color_instead_of_hiding_it() {
    let mut mono = builtin_theme("nullkeel-mono").unwrap().colors;
    mono.accent = 0xb5b5b5;
    assert!(gray(mono.agent()));
    assert!(apart(mono.agent(), mono.accent) >= 0.09, "{:06x}", mono.agent());
    let mut dark = builtin_theme("nullkeel-dark").unwrap().colors;
    dark.surface_elevated = 0x585858;
    assert!(
        contrast_ratio(dark.agent(), dark.surface_elevated) >= 3.,
        "{:06x}",
        dark.agent()
    );
}

#[test]
fn a_palette_with_no_clear_color_left_gets_the_readable_one_farthest_from_the_others() {
    let c = ThemeColors {
        canvas: 0,
        surface: 0xffffff,
        surface_elevated: 0xffffff,
        accent: 0x767676,
        focus: 0x7a7a7a,
        line: 0x7e7e7e,
        ..ThemeColors::studio_neutral()
    };
    let agent = c.agent();
    assert!(readable(&c, agent), "{agent:06x}");
    assert!((0.04..0.09).contains(&apart(agent, c.line)), "{agent:06x}");
}

#[test]
fn a_single_gray_that_meets_every_bound_is_found() {
    for ([canvas, surface], [accent, line], agent) in [
        ([0x111111, 0xdbdbdb], [0xffffff, 0x464646], 0x7c7c7c),
        ([0x7f7f7f, 0x909090], [0x000000, 0x202020], 0x060606),
    ] {
        let c = ThemeColors {
            canvas,
            surface,
            surface_elevated: if surface == 0x909090 { 0x989898 } else { surface },
            accent,
            focus: accent,
            line,
            ..ThemeColors::studio_neutral()
        };
        assert_eq!(c.agent(), agent, "{:06x}", c.agent());
    }
}

fn readable(c: &ThemeColors, rgb: u32) -> bool {
    contrast_ratio(rgb, c.canvas) >= 4.5
        && contrast_ratio(rgb, c.surface) >= 3.
        && contrast_ratio(rgb, c.surface_elevated) >= 3.
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn a_personal_accent_or_focus_never_takes_the_agents_color(
        theme in 0..builtin_themes().len(),
        accent in (0.35..0.95_f64, prop_oneof![Just(0.), 0.03..0.3_f64], 0.0..360.0_f64),
        focus in proptest::option::of((0.35..0.95_f64, prop_oneof![Just(0.), 0.03..0.3_f64], 0.0..360.0_f64)),
    ) {
        let mut c = builtin_themes().swap_remove(theme).colors;
        let rgb = |(lightness, chroma, hue)| oklch_to_rgb(lightness, chroma, hue).rgb;
        [c.accent, c.focus] = [rgb(accent), focus.map_or(c.focus, rgb)];
        let agent = c.agent();
        prop_assert!(readable(&c, agent), "{agent:06x}");
        if !(gray(c.accent) && gray(c.focus)) {
            for other in [c.accent, c.focus, c.line] {
                prop_assert!(apart(agent, other) >= 0.15, "{agent:06x} {other:06x}");
            }
        }
    }

    #[test]
    fn a_gray_palette_keeps_a_gray_as_clear_of_the_others_as_there_is_room_for(
        theme in prop_oneof![Just("nullkeel-mono"), Just("nullkeel-dark"), Just("nullkeel-light")],
        accent in 0..=255_u32,
        focus in 0..=255_u32,
    ) {
        let mut c = builtin_theme(theme).unwrap().colors;
        c.accent = accent * 0x010101;
        c.focus = focus * 0x010101;
        let agent = c.agent();
        prop_assert!(gray(agent) && readable(&c, agent), "{agent:06x}");
        let clear = |rgb| [c.accent, c.focus, c.line].map(|other| apart(rgb, other)).into_iter().fold(1., f64::min);
        let room = (0..=255)
            .map(|gray| gray * 0x010101)
            .filter(|rgb| readable(&c, *rgb))
            .map(clear)
            .fold(0., f64::max);
        prop_assert!(clear(agent) >= 0.09_f64.min(room), "{agent:06x} {room:.3}");
    }

    #[test]
    fn any_palette_has_an_agents_color_that_gives_way_in_the_order_the_design_says(
        grounds in proptest::array::uniform3(0..=0xffffff_u32),
        inks in proptest::array::uniform3(0..=0xffffff_u32),
    ) {
        let [canvas, surface, surface_elevated] = grounds;
        let [accent, focus, line] = inks;
        let c = ThemeColors {
            canvas, surface, surface_elevated, accent, focus, line, ..ThemeColors::studio_neutral()
        };
        let agent = c.agent();
        prop_assert!(contrast_ratio(agent, canvas) >= 4.5);
        let room = (0..=255).map(|gray| gray * 0x010101).any(|rgb| readable(&c, rgb));
        prop_assert!(!room || readable(&c, agent), "{agent:06x} {c:?}");
    }
}
