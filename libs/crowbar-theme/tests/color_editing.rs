// SPDX-License-Identifier: MIT

use crowbar_theme::editing::ColorFormat;

#[test]
fn precise_color_entry_and_round_trips_use_the_same_srgb_swatch() {
    use ColorFormat::{Hex, Hsl, Oklch, Rgb};

    for (format, entry, expected) in [
        (Hex, " #49d7E8 ", 0x49d7e8),
        (Rgb, "rgb(73, 215, 232)", 0x49d7e8),
        (Rgb, "73 215 232", 0x49d7e8),
        (Hsl, "hsl(120 100% 50%)", 0x00ff00),
        (Hsl, "240, 100, 50", 0x0000ff),
        (Oklch, "oklch(62.79554% 0.257683 29.2339)", 0xff0000),
        (Oklch, "0.5 0 0", 0x636363),
    ] {
        let swatch = format.parse(entry).unwrap();
        assert_eq!(swatch.rgb, expected, "{entry}");
        assert!(!swatch.gamut_mapped, "{entry}");
    }
    for (format, value) in [
        (Hex, "#abcd"),
        (Rgb, "256 0 0"),
        (Rgb, "0 0 0 0.25"),
        (Rgb, "1,,2,3"),
        (Rgb, "10.5 0 0"),
        (Hsl, "nan 10% 50%"),
        (Hsl, "30 101% 10%"),
        (Oklch, "0.5 -0.01 10"),
        (Oklch, "2.1 0.1 10"),
        (Oklch, "50% inf 10"),
        (Oklch, "50% 0.2 NaN"),
    ] {
        assert!(format.parse(value).is_err(), "{value}");
    }
    let vivid = Oklch.parse("0.7 0.4 40").unwrap();
    assert!(vivid.gamut_mapped);
    assert!(vivid.rgb > 0xfe0000);
    for rgb in (0..=0xffffff)
        .step_by(4093)
        .chain([0xff0000, 0x00ff00, 0x0000ff, 0xffffff, 0x808080])
    {
        for format in ColorFormat::ALL {
            let label = format.format(rgb);
            assert_eq!(format.parse(&label).unwrap().rgb, rgb, "{rgb:06x} as {label}");
        }
    }
}

#[test]
fn ramps_and_vision_simulations_are_display_only_and_use_linear_light() {
    use crowbar_theme::editing::{Vision, ramp};
    let tones = ramp(0x49d7e8);
    assert!(
        tones
            .windows(2)
            .all(|p| { crowbar_theme::relative_luminance(p[1]) > crowbar_theme::relative_luminance(p[0]) })
    );
    for grey in ramp(0x888888) {
        let (r, g, b) = crowbar_theme::rgb_components(grey);
        assert_eq!((r, g), (g, b));
    }
    assert_eq!(Vision::Standard.show(0x49d7e8), 0x49d7e8);
    assert_eq!(Vision::Protanopia.show(0xff0000), 0x6d5f00);
    assert_eq!(Vision::Deuteranopia.show(0xff0000), 0xa39000);
    assert_eq!(Vision::Tritanopia.show(0xff0000), 0xff000f);
    for mode in Vision::ALL {
        assert_eq!(mode.show(0), 0);
        assert_eq!(mode.show(0x808080), 0x808080);
        assert_eq!(mode.show(0xffffff), 0xffffff);
    }
}

#[test]
fn authored_interaction_and_syntax_inks_survive_publication_and_follow_when_omitted() {
    use crowbar_theme::{
        ThemeColors, builtin,
        color::selection_background,
        review::{self, Syntax},
    };
    let source = builtin::nullkeel_dark().colors;
    let mut record = serde_json::to_value(&source).unwrap();
    assert!(record.get("details").is_none());
    record["details"] = serde_json::json!({
        "hover":"#99eedd", "pressed":"#fffccc", "selection":"#101208",
        "keyword":"#facade", "comment":"#ffffff", "string":"#d8ee88",
        "number":"#eeeeb0", "punctuation":"#e5e5e5"
    });
    let c: ThemeColors = serde_json::from_value(record.clone()).unwrap();
    assert_eq!(serde_json::to_value(&c).unwrap(), record);
    assert_eq!(
        review::selection(&c, c.surface),
        selection_background(c.surface, 0x101208)
    );
    for (role, expected) in [
        (Syntax::Keyword, 0xfacade),
        (Syntax::Comment, 0xffffff),
        (Syntax::Literal, 0xd8ee88),
        (Syntax::Number, 0xeeeeb0),
        (Syntax::Punctuation, 0xe5e5e5),
    ] {
        assert_eq!(role.ink(&c).1, expected);
    }
    assert_eq!(Syntax::Keyword.ink(&source).1, source.focus);
    assert_eq!(
        review::selection(&source, source.surface),
        selection_background(source.surface, source.focus)
    );
    record["details"]["hover"] = serde_json::json!("#12345678");
    assert!(serde_json::from_value::<ThemeColors>(record).is_err());
}

#[test]
fn private_experiments_never_make_native_states_or_editor_inks_unreadable() {
    use crowbar_theme::{
        accessibility::ContrastMode, builtin, color::Rgb, contrast_ratio, preferences::AppearancePreferences, review,
    };
    for theme in [builtin::nullkeel_dark(), builtin::nullkeel_light()] {
        let mut design = theme.colors;
        let invisible = Some(Rgb::from_color(design.canvas));
        design.details.keyword = invisible;
        design.details.comment = invisible;
        design.details.string = invisible;
        design.details.number = invisible;
        design.details.punctuation = invisible;
        design.details.hover = Some(Rgb::from_color(design.on_accent));
        design.details.pressed = invisible;
        design.details.selection = Some(Rgb::from_color(design.text));
        let original = design.clone();
        let prefs = AppearancePreferences::default();
        let shown = prefs.display_colors(theme.appearance, &design, Default::default());
        assert_eq!(shown.contrast, ContrastMode::Adjusted);
        let c = &shown.colors;
        let inks = c.inks();
        for fill in [inks.hover, inks.pressed] {
            assert!(contrast_ratio(c.on_accent, fill) >= 4.5);
            for bg in [c.canvas, c.surface, c.surface_elevated] {
                assert!(contrast_ratio(fill, bg) >= 3.);
                assert!(contrast_ratio(c.muted, review::selection(c, bg)) >= 4.5);
                assert!(contrast_ratio(c.focus, review::selection(c, bg)) >= 3.);
            }
        }
        for color in [inks.keyword, inks.comment, inks.string, inks.number, inks.punctuation] {
            for ground in [c.canvas, c.surface] {
                assert!(contrast_ratio(color, ground) >= 4.5);
            }
        }
        let high = AppearancePreferences {
            high_contrast: true,
            ..prefs
        };
        assert_eq!(
            high.display_colors(theme.appearance, &design, Default::default())
                .colors,
            crowbar_theme::ThemeColors::high_contrast(theme.appearance, false)
        );
        assert_eq!(design, original);
    }
}
