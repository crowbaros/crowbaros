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

proptest! {
    #[test]
    fn a_personal_accent_never_takes_the_agents_color(
        theme in 0..builtin_themes().len(),
        lightness in 0.35..0.9_f64,
        chroma in 0.05..0.3_f64,
        hue in 0.0..360.0_f64,
    ) {
        let mut c = builtin_themes().swap_remove(theme).colors;
        c.accent = oklch_to_rgb(lightness, chroma, hue).rgb;
        let agent = c.agent();
        prop_assert!(contrast_ratio(agent, c.canvas) >= 4.5);
        for other in [c.accent, c.focus, c.line] {
            prop_assert!(apart(agent, other) >= 0.15, "{agent:06x} {other:06x}");
        }
    }

    #[test]
    fn any_palette_has_an_agents_color_that_meets_its_canvas(
        canvas in 0..=0xffffff_u32,
        accent in 0..=0xffffff_u32,
        focus in 0..=0xffffff_u32,
        line in 0..=0xffffff_u32,
    ) {
        let c = ThemeColors { canvas, accent, focus, line, ..ThemeColors::studio_neutral() };
        prop_assert!(contrast_ratio(c.agent(), canvas) >= 4.5);
    }
}
