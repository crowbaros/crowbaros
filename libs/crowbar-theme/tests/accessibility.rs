// SPDX-License-Identifier: MIT
#![cfg(test)]

use crowbar_theme::{
    Appearance, ThemeColors, ThemeStore,
    accessibility::{ContrastMode, display_colors},
    builtin, contrast_ratio, review,
    style::{Border, StyleSettings},
};
use proptest::prelude::*;

fn store(root: &tempfile::TempDir) -> ThemeStore {
    ThemeStore::new(root.path().join("crowbaros"), root.path().join("system"))
}

fn readable(c: &ThemeColors) {
    for surface in [c.canvas, c.surface, c.surface_elevated] {
        assert!(contrast_ratio(c.line, surface) >= 3.);
        assert!(contrast_ratio(c.accent, surface) >= 3.);
        for ground in [surface, review::selection(c, surface)] {
            for ink in [c.text, c.muted, c.danger, c.warning, c.success] {
                assert!(contrast_ratio(ink, ground) >= 4.5, "{ink:06x} on {ground:06x}");
            }
            assert!(contrast_ratio(c.focus, ground) >= 3.);
        }
    }
    assert!(contrast_ratio(c.on_accent, c.accent) >= 4.5);
}

#[test]
fn a_private_experiment_keeps_its_source_but_cannot_hide_the_controls_to_get_back() {
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    for (name, tone) in [("Fog", Appearance::Light), ("Midnight", Appearance::Dark)] {
        let mut colors = builtin::nullkeel_dark().colors;
        colors.canvas = 0;
        colors.surface = 0xffffff;
        colors.surface_elevated = 0x777777;
        colors.text = colors.canvas;
        colors.muted = colors.surface;
        colors.line = colors.surface_elevated;
        colors.focus = colors.canvas;
        colors.on_accent = colors.accent;
        let design = store.save_custom_theme(name, colors.clone(), tone, &[]).unwrap();
        let active = store.apply_theme(&design.id, None).unwrap();
        let saved = store.display_appearance().unwrap();
        assert!(saved.shows_edition(&design));
        assert_eq!(*saved.colors(), colors);
        assert_eq!(active.colors, saved.display_colors().colors);
        readable(&active.colors);
        assert_eq!(store.load_active(), active);
        assert_eq!(store.get_theme(&design.id).unwrap().colors, colors);
    }
}

#[test]
fn a_private_muted_label_is_checked_on_the_selected_row_after_compositing() {
    let mut colors = builtin::nullkeel_dark().colors;
    colors.muted = 0x939393;
    assert!(contrast_ratio(colors.muted, colors.surface_elevated) >= 4.5);
    assert!(contrast_ratio(colors.muted, review::selection(&colors, colors.surface_elevated)) < 4.5);
    let shown = display_colors(Appearance::Dark, &colors).colors;
    readable(&shown);
    assert_ne!(colors.muted, shown.muted);
    colors.muted = shown.muted;
    assert_eq!(shown, colors);
}

#[test]
fn a_dim_focus_on_a_selected_row_can_be_repaired_without_replacing_the_private_design() {
    let mut colors = builtin::nullkeel_dark().colors;
    colors.canvas = 0x130d10;
    colors.focus = 0x939393;
    let bg = colors.surface_elevated;
    assert!(contrast_ratio(colors.focus, bg) >= 4.5);
    assert!(contrast_ratio(colors.focus, review::selection(&colors, bg)) < 4.5);
    let live = display_colors(Appearance::Dark, &colors);
    assert_eq!(live.contrast, ContrastMode::Adjusted);
    assert_eq!(live.colors.canvas, colors.canvas);
    assert_ne!(live.colors.focus, colors.focus);
    for bg in [colors.canvas, colors.surface, colors.surface_elevated] {
        assert!(contrast_ratio(live.colors.focus, review::selection(&live.colors, bg)) >= 4.5);
    }
    colors.focus = live.colors.focus;
    assert_eq!(live.colors, colors);
}

#[test]
fn an_unreadable_palette_uses_the_defaults_of_the_same_tone() {
    for palette in [builtin::nullkeel_dark(), builtin::nullkeel_light()] {
        for fill in [0, 0xffffff] {
            let source = ThemeColors {
                details: crowbar_theme::details::Details::LINKED,
                canvas: fill,
                surface: fill,
                surface_elevated: fill,
                text: fill,
                muted: fill,
                line: fill,
                accent: fill,
                on_accent: fill,
                focus: fill,
                danger: fill,
                warning: fill,
                success: fill,
                ansi: [fill; 16],
            };
            let live = display_colors(palette.appearance, &source);
            assert_eq!(live.contrast, ContrastMode::Adjusted);
            assert_eq!(live.colors, palette.colors);
            readable(&live.colors);
        }
    }
}

const SURFACES: fn(&ThemeColors) -> [u32; 3] = |c| [c.canvas, c.surface, c.surface_elevated];

fn weakest(c: &ThemeColors, inks: &[u32], grounds: [u32; 3]) -> f64 {
    inks.iter()
        .flat_map(|&ink| grounds.map(|ground| contrast_ratio(ink, ground)))
        .fold(21., f64::min)
        .min(if inks.is_empty() {
            contrast_ratio(c.text, c.canvas)
        } else {
            21.
        })
}

#[test]
fn the_high_contrast_themes_meet_their_ratios_without_any_repair() {
    for (theme, [text, inks, line, label, terminal, row, status]) in [
        (builtin::high_contrast_dark(), [17.58, 9.49, 4.76, 16.50, 7.37, 9., 6.2]),
        (
            builtin::high_contrast_light(),
            [18.43, 10.53, 4.75, 13.16, 7.57, 8.4, 7.7],
        ),
    ] {
        let c = &theme.colors;
        let shown = display_colors(theme.appearance, c);
        assert_eq!((&shown.colors, shown.contrast), (c, ContrastMode::High));
        let rows = SURFACES(c).map(|ground| review::selection(c, ground));
        let states = [c.danger, c.warning, c.success];
        let every = [c.text, c.muted, c.accent, c.focus, c.danger, c.warning, c.success];
        for (what, measured, stated) in [
            ("text", weakest(c, &[c.text], SURFACES(c)), text),
            ("inks", weakest(c, &every, SURFACES(c)), inks),
            ("line", weakest(c, &[c.line], SURFACES(c)), line),
            ("label", contrast_ratio(c.on_accent, c.accent), label),
            ("terminal", weakest(c, &c.ansi, [c.canvas; 3]), terminal),
            (
                "selected row",
                weakest(c, &[c.text, c.muted, c.focus, c.accent], rows),
                row,
            ),
            ("selected status", weakest(c, &states, rows), status),
        ] {
            let rounded = (measured * 100.).round() / 100.;
            assert!(rounded >= stated, "{} {what}: {measured:.3}", theme.name);
        }
        for pair in review::checks(c) {
            assert!(pair.passes(), "{} {pair}", theme.name);
        }
    }
}

#[test]
fn only_the_high_contrast_themes_get_the_stronger_frame_and_a_copy_keeps_it() {
    let settings = StyleSettings {
        frame_border: Border::None,
        style: crowbar_theme::style::Style::Soft,
        ..Default::default()
    };
    for theme in builtin::builtin_themes() {
        let high = theme.id.starts_with("high-contrast-");
        let shown = display_colors(theme.appearance, &theme.colors);
        let expected = if high {
            ContrastMode::High
        } else {
            ContrastMode::Standard
        };
        assert_eq!(shown.contrast, expected, "{}", theme.id);
        assert_eq!(shown.contrast.notice(), None);
        let style = shown.contrast.surface_style(settings);
        assert_eq!((style.frame_border, style.shadow), if high { (2, 0) } else { (0, 12) });
        assert_eq!(style.corners, settings.resolve().corners);
    }
    assert_eq!(ContrastMode::Adjusted.notice(), Some("Contrast adjusted"));
    let root = tempfile::tempdir().unwrap();
    let store = store(&root);
    let mut colors = builtin::high_contrast_dark().colors;
    colors.accent = 0xffc0ee;
    let copy = store
        .save_custom_theme("My contrast", colors, Appearance::Dark, &[])
        .unwrap();
    assert_eq!(store.apply_theme(&copy.id, None).unwrap().contrast, ContrastMode::High);
}

fn palette() -> impl Strategy<Value = ThemeColors> {
    let gray = |range: std::ops::RangeInclusive<u32>| range.prop_map(|value| value * 0x010101);
    let near = (
        any::<bool>(),
        proptest::array::uniform3(gray(0..=40)),
        proptest::array::uniform7(gray(120..=255)),
        gray(90..=200),
    );
    let wild = proptest::collection::vec(0..=0xffffff_u32, 11);
    let of = |grounds: [u32; 3], inks: [u32; 7], line| {
        let [canvas, surface, surface_elevated] = grounds;
        let [text, muted, accent, focus, danger, warning, success] = inks;
        ThemeColors {
            canvas,
            surface,
            surface_elevated,
            text,
            muted,
            accent,
            focus,
            danger,
            warning,
            success,
            line,
            ..builtin::nullkeel_dark().colors
        }
    };
    prop_oneof![
        near.prop_map(move |(light, grounds, inks, line)| {
            let turn = |value: u32| if light { 0xffffff - value } else { value };
            of(grounds.map(turn), inks.map(turn), turn(line))
        }),
        wild.prop_map(move |v| of([v[0], v[1], v[2]], [v[3], v[4], v[5], v[6], v[7], v[8], v[9]], v[10])),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn high_contrast_is_exactly_what_the_colors_on_screen_reach(colors in palette(), dark in any::<bool>()) {
        let tone = if dark { Appearance::Dark } else { Appearance::Light };
        let meets = |c: &ThemeColors| {
            let inks = [c.text, c.muted, c.accent, c.focus, c.danger, c.warning, c.success];
            weakest(c, &inks, SURFACES(c)) >= 7. && weakest(c, &[c.line], SURFACES(c)) >= 4.5
        };
        let shown = display_colors(tone, &colors);
        readable(&shown.colors);
        prop_assert_eq!(shown.contrast == ContrastMode::High, meets(&shown.colors));
        prop_assert!(!meets(&colors) || shown.contrast == ContrastMode::High);
        prop_assert_eq!(shown.contrast == ContrastMode::Standard, shown.colors == colors && !meets(&colors));
        let again = display_colors(tone, &shown.colors);
        prop_assert_eq!(&again.colors, &shown.colors);
        prop_assert_eq!(again.contrast == ContrastMode::High, shown.contrast == ContrastMode::High);
    }
}
