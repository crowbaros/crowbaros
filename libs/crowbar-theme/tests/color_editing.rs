// SPDX-License-Identifier: MIT

use crowbar_theme::editing::ColorFormat;

#[test]
fn warmer_nord_choices_remain_distinct_with_the_same_accent_and_keep_readable_ink() {
    use crowbar_theme::{
        Appearance, builtin,
        editing::{Warmth, measurements},
        rgb_components,
    };

    let nord = builtin::nord().colors;
    for locked in [false, true] {
        let choices = Warmth::ALL.map(|style| style.colors(Appearance::Dark, &nord, locked));
        for (index, colors) in choices.iter().enumerate() {
            assert_eq!(colors.accent == nord.accent, locked);
            assert_eq!(colors.success, nord.success);
            let (r, g, b) = rgb_components(colors.canvas);
            assert!(r > b, "{colors:?}");
            assert!(
                measurements(colors).iter().all(|pair| pair.contrast.passes()),
                "{colors:?}"
            );
            for other in &choices[..index] {
                let (rr, gg, bb) = rgb_components(other.canvas);
                assert!(u32::from(r.abs_diff(rr)) + u32::from(g.abs_diff(gg)) + u32::from(b.abs_diff(bb)) >= 18);
                assert_ne!(colors.surface, other.surface);
                if !locked {
                    assert_ne!(colors.accent, other.accent);
                }
            }
        }
    }
}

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
            let swatch = format.parse(&label).unwrap();
            assert_eq!(swatch.rgb, rgb, "{rgb:06x} as {label}");
            assert!(!swatch.gamut_mapped, "{rgb:06x} as {label}");
        }
    }
}

#[test]
fn inspecting_a_saturated_srgb_color_in_oklch_does_not_report_a_gamut_correction() {
    let format = ColorFormat::Oklch;
    for rgb in [0x0659ff, 0x273aff, 0x347fff, 0xff0000, 0x00ff00, 0x0000ff] {
        let label = format.format(rgb);
        let swatch = format.parse(&label).unwrap();
        assert_eq!(swatch.rgb, rgb);
        assert!(!swatch.gamut_mapped, "{rgb:06x} as {label}");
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

#[test]
fn linked_controls_syntax_and_terminal_follow_an_accent_except_for_the_roles_kept_by_the_author() {
    use crowbar_theme::{
        Appearance::Dark,
        color::Rgb,
        editing::{ColorPlan, Link, Role},
        extract::Study,
    };
    let source = Study::Natural.palette(0x49d7e8, Dark);
    let mut plan = ColorPlan::default();
    let current = |plan: &ColorPlan| plan.resolve(Dark, source.clone());
    let swatch = Rgb::from_color(0x201f22);
    assert_eq!(current(&plan), source);
    plan.lock(Role::Keyword, &source);
    plan.set(Dark, Role::Accent, swatch).unwrap();
    let changed = current(&plan);
    assert_eq!(changed.accent, swatch.rgb());
    assert_eq!(changed.on_accent, 0xffffff);
    assert_ne!(changed.focus, source.focus);
    assert_ne!(changed.inks().hover, source.inks().hover);
    assert_ne!(changed.inks().pressed, source.inks().pressed);
    assert_eq!(changed.selection_tint(), changed.focus);
    assert_eq!(changed.inks().keyword, source.focus);
    assert_eq!(plan.link(Dark, Role::Keyword), Link::Locked);
    assert!(plan.set(Dark, Role::Keyword, swatch).is_err());
    assert!(plan.relink(Dark, Role::Keyword).is_err());
    assert_eq!(plan.link(Dark, Role::Accent), Link::Custom);
    plan.unlock(Role::Keyword);
    assert_eq!(current(&plan).inks().keyword, changed.focus);
    plan.set(Dark, Role::Accent, Rgb::from_color(0xffd28f)).unwrap();
    let amber = current(&plan);
    assert_eq!((amber.ansi[6], amber.ansi[14]), (0xffd28f, 0xffd28f));
    let signed = Rgb::from_color(0xfbaaff);
    plan.set(Dark, Role::Ansi6, signed).unwrap();
    plan.relink(Dark, Role::Accent).unwrap();
    assert_eq!(plan.link(Dark, Role::Accent), Link::Linked);
    assert_eq!(current(&plan).ansi[6], signed.rgb());
    plan.relink(Dark, Role::Ansi6).unwrap();
    assert_eq!(current(&plan), source);
    assert_eq!(plan, ColorPlan::default());
}

#[test]
fn a_companion_follows_source_edits_under_independent_choices_and_shared_locks() {
    use crowbar_theme::{
        Appearance::{Dark, Light, WarmPaper},
        color::Rgb,
        editing::{ColorPlan, Link, Role},
        extract::Study,
    };
    let study = Study::Natural;
    let sample = Rgb::from_color(0x49d7e8);
    let mut plan = ColorPlan::default();
    let resolve = |plan: &ColorPlan, tone| plan.palette(tone, study, sample, None);
    plan.set(Dark, Role::Accent, Rgb::from_color(0xff8866)).unwrap();
    plan.set(Dark, Role::Comment, Rgb::from_color(0x88ff88)).unwrap();
    let dark = resolve(&plan, Dark);
    plan.lock(Role::Line, &dark);
    let unpaired = resolve(&plan, Light);
    assert_eq!(plan.companion(Dark), Light);
    let light = resolve(&plan, Light);
    assert_ne!(light.canvas, dark.canvas);
    assert_ne!(light.accent, unpaired.accent);
    assert_eq!(light.line, dark.line);
    assert_eq!(plan.link(Light, Role::Line), Link::Locked);
    assert_ne!(light.inks().comment, unpaired.inks().comment);
    assert_eq!(plan.partner(Light), Some(Dark));
    assert_eq!(plan.partner(Dark), Some(Light));
    assert_eq!(plan.partner(WarmPaper), None);
    plan.set(Light, Role::Accent, Rgb::from_color(0x610099)).unwrap();
    plan.set(Dark, Role::Accent, Rgb::from_color(0xff5599)).unwrap();
    assert_eq!(resolve(&plan, Light).accent, 0x610099);
    plan.relink(Light, Role::Accent).unwrap();
    assert_ne!(resolve(&plan, Light).accent, light.accent);
    assert_eq!(resolve(&plan, Dark).accent, 0xff5599);
    assert_eq!(plan.companion(Light), Dark);
    plan.unlock(Role::Line);
    assert_ne!(resolve(&plan, Light).line, dark.line);
    let encoded = serde_json::to_vec(&plan).unwrap();
    assert_eq!(serde_json::from_slice::<ColorPlan>(&encoded).unwrap(), plan);
}

#[test]
fn measured_pairs_use_composited_pixels_and_a_correction_is_a_separate_lock_aware_choice() {
    use crowbar_theme::{
        Appearance::Dark,
        color::Rgb,
        editing::{ColorPlan, Link, Role, Vision, measurements},
        extract::Study,
        review,
    };
    let base = Study::Natural.palette(0x49d7e8, Dark);
    let resolve = |plan: &ColorPlan| plan.resolve(Dark, base.clone());
    let mut plan = ColorPlan::default();
    assert!(measurements(&base).iter().all(|pair| pair.contrast.passes()));
    assert!(plan.correction(Dark, resolve).is_none());
    plan.set(Dark, Role::Text, Rgb::from_color(base.canvas)).unwrap();
    plan.set(Dark, Role::Hover, Rgb::from_color(base.on_accent)).unwrap();
    plan.set(Dark, Role::String, Rgb::from_color(base.surface)).unwrap();
    plan.set(Dark, Role::Ansi4, Rgb::from_color(base.canvas)).unwrap();
    plan.set(Dark, Role::Selection, Rgb::from_color(0xff8800)).unwrap();
    plan.lock(Role::Ansi4, &resolve(&plan));
    let before = resolve(&plan);
    let pairs = measurements(&before);
    for &role in Role::ALL {
        assert!(pairs.iter().any(|pair| pair.uses(role)), "{role:?}");
    }
    let selected = pairs
        .iter()
        .find(|pair| pair.uses(Role::Selection) && pair.uses(Role::Text) && pair.uses(Role::Surface))
        .unwrap();
    assert_eq!(selected.contrast.background, review::selection(&before, before.surface));
    assert_eq!(
        selected.simulate(Vision::Protanopia).background,
        Vision::Protanopia.show(selected.contrast.background)
    );
    let proposal = plan.correction(Dark, resolve).unwrap();
    let after = resolve(&proposal);
    assert_eq!(resolve(&plan), before);
    assert_eq!(after.ansi[4], before.ansi[4]);
    assert_eq!(proposal.link(Dark, Role::Ansi4), Link::Locked);
    assert_eq!(proposal.link(Dark, Role::Keyword), Link::Linked);
    let remaining = measurements(&after)
        .into_iter()
        .filter(|pair| !pair.contrast.passes())
        .collect::<Vec<_>>();
    assert_eq!(remaining.len(), 1, "{remaining:?}");
    assert!(remaining[0].uses(Role::Ansi4));
    assert!(proposal.correction(Dark, resolve).is_none());
}

#[test]
fn even_a_dark_accent_on_dark_canvas_keeps_linked_focus_and_syntax_legible() {
    use crowbar_theme::{
        Appearance,
        color::Rgb,
        editing::{ColorPlan, Role, measurements},
        extract::Study,
    };
    for tone in Appearance::ALL {
        let base = Study::Natural.palette(0x49d7e8, tone);
        for rgb in [0, 0x14120e, 0xffffff, 0xff7722, 0x909090, 0xcc33ff] {
            let mut plan = ColorPlan::default();
            plan.set(tone, Role::Accent, Rgb::from_color(rgb)).unwrap();
            let shown = plan.resolve(tone, base.clone());
            assert_eq!(shown.accent, rgb);
            for pair in measurements(&shown) {
                if matches!(pair.ink, Role::Focus | Role::Keyword | Role::OnAccent | Role::Ansi6) {
                    assert!(pair.contrast.passes(), "{tone:?} {rgb:06x} {}", pair.contrast);
                }
            }
        }
    }
}

#[test]
fn a_companion_derives_its_terminal_and_editor_inks_after_inheriting_status_roles() {
    use crowbar_theme::{
        Appearance::{Dark, Light},
        color::Rgb,
        editing::{ColorPlan, Link, Role},
        ensure_contrast,
        extract::Study,
    };
    let sample = Rgb::from_color(0x49d7e8);
    let mut plan = ColorPlan::default();
    let palette = |plan: &ColorPlan| plan.palette(Light, Study::Natural, sample, None);
    plan.companion(Dark);
    let original = palette(&plan);
    for (role, number, bright) in [(Role::Danger, 1, 9), (Role::Success, 2, 10), (Role::Warning, 3, 11)] {
        plan.set(Dark, role, Rgb::from_color(0x9478ed)).unwrap();
        let paired = palette(&plan);
        assert_ne!(role.rgb(&paired), role.rgb(&original));
        let ink = ensure_contrast(role.rgb(&paired), paired.canvas, 4.5);
        assert_eq!(paired.ansi[number], ink, "{role:?}");
        assert_eq!(paired.ansi[bright], ink, "{role:?}");
        if role == Role::Success {
            assert_eq!(paired.inks().string, paired.success);
        }
        if role == Role::Warning {
            assert_eq!(paired.inks().number, paired.warning);
        }
    }
    plan.set(Dark, Role::Ansi3, Rgb::from_color(0x22cc65)).unwrap();
    let shadow = palette(&plan).ansi[3];
    plan.set(Dark, Role::Warning, Rgb::from_color(0xed6482)).unwrap();
    assert_eq!(palette(&plan).ansi[3], shadow);
    assert_ne!(palette(&plan).ansi[11], shadow);
    assert_eq!(plan.link(Light, Role::Ansi3), Link::Linked);
    plan.set(Light, Role::Ansi3, Rgb::from_color(0x074404)).unwrap();
    assert_eq!(palette(&plan).ansi[3], 0x074404);
    plan.relink(Light, Role::Ansi3).unwrap();
    assert_eq!(palette(&plan).ansi[3], shadow);
}

#[test]
fn correcting_other_inks_keeps_readable_labels_on_a_locked_accent() {
    use crowbar_theme::{
        Appearance::Dark,
        color::Rgb,
        editing::{ColorPlan, Link, Role, measurements},
        extract::Study,
    };
    let source = Study::Natural.palette(0x49d7e8, Dark);
    let resolve = |plan: &ColorPlan| plan.resolve(Dark, source.clone());
    let mut plan = ColorPlan::default();
    plan.set(Dark, Role::Accent, Rgb::from_color(0)).unwrap();
    plan.lock(Role::Accent, &resolve(&plan));
    plan.set(Dark, Role::Text, Rgb::from_color(source.canvas)).unwrap();
    let before = resolve(&plan);
    let correction = plan.correction(Dark, resolve).unwrap();
    let after = resolve(&correction);
    assert_eq!(after.accent, 0);
    assert_ne!(after.text, before.text);
    for (old, new) in measurements(&before).into_iter().zip(measurements(&after)) {
        assert!(
            !old.contrast.passes() || new.contrast.passes(),
            "{} became {}",
            old.contrast,
            new.contrast
        );
    }
    assert_eq!(correction.link(Dark, Role::OnAccent), Link::Linked);
    assert!(correction.correction(Dark, resolve).is_none());
}

#[test]
fn a_selection_matching_its_ground_keeps_the_authored_tint_and_a_visible_text_edge() {
    use crowbar_theme::{
        accessibility::ContrastMode,
        builtin,
        color::Rgb,
        contrast_ratio,
        editing::{ColorPlan, Link, Role, measurements},
        preferences::AppearancePreferences,
        review,
    };
    for theme in [builtin::nullkeel_dark(), builtin::nullkeel_light()] {
        let tone = theme.appearance;
        let base = theme.colors;
        let resolve = |plan: &ColorPlan| plan.resolve(tone, base.clone());
        for ground in [base.canvas, base.surface, base.surface_elevated] {
            let mut plan = ColorPlan::default();
            plan.set(tone, Role::Selection, Rgb::from_color(ground)).unwrap();
            let draft = resolve(&plan);
            let shown = AppearancePreferences::default().display_colors(tone, &draft, Default::default());
            assert_eq!(shown.contrast, ContrastMode::Adjusted);
            let c = &shown.colors;
            assert_eq!(c.selection_tint(), c.focus);
            for bg in [c.canvas, c.surface, c.surface_elevated] {
                let fill = review::selection(c, bg);
                assert_ne!(bg, fill);
                assert!(contrast_ratio(c.selection_tint(), fill) >= 3.);
                assert!(contrast_ratio(c.text, fill) >= 4.5);
            }
            let checks = measurements(&draft);
            assert_eq!(checks.len(), 80);
            assert!(
                checks
                    .iter()
                    .any(|pair| pair.ink == Role::Selection && pair.selected && !pair.contrast.passes())
            );
            let fixed = plan.correction(tone, resolve).unwrap();
            assert!(measurements(&resolve(&fixed)).iter().all(|pair| pair.contrast.passes()));
            plan.lock(Role::Selection, &draft);
            assert_eq!(plan.link(tone, Role::Selection), Link::Locked);
            assert!(plan.correction(tone, resolve).is_none());
            assert_eq!(resolve(&plan).selection_tint(), ground);
        }
    }
}

#[test]
fn an_active_line_number_needs_text_contrast_even_when_the_focus_outline_passes() {
    use crowbar_theme::{
        builtin,
        color::Rgb,
        contrast_ratio,
        editing::{Role, measurements},
    };
    let mut c = builtin::nullkeel_dark().colors;
    c.focus = 0x797979;
    c.details.keyword = Some(Rgb::from_color(c.text));
    let ratio = contrast_ratio(c.focus, c.surface);
    assert!((3.0..4.5).contains(&ratio), "{ratio}");
    let check = measurements(&c)
        .into_iter()
        .find(|m| m.ink == Role::Focus && m.ground == Role::Surface && !m.selected)
        .unwrap();
    assert!(!check.contrast.passes());
    assert!((check.contrast.minimum - 4.5).abs() < f64::EPSILON);
}
