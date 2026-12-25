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
        accessibility::{ContrastMode, display_colors},
        builtin,
        color::Rgb,
        contrast_ratio, review,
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
        let shown = display_colors(theme.appearance, &design);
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
        assert_eq!(design, original);
    }
}

#[test]
fn linked_controls_syntax_and_terminal_follow_an_accent_except_for_the_roles_set_by_hand() {
    use crowbar_theme::{
        Appearance::Dark,
        color::Rgb,
        editing::{ColorPlan, Link, Role},
        extract::Study,
    };
    let source = Study::Natural.palette(0x49d7e8, Dark);
    let mut plan = ColorPlan::default();
    let swatch = Rgb::from_color(0x201f22);
    assert_eq!(plan.resolve(&source), source);
    assert_eq!(plan.follows(Role::Keyword), Some(Role::Focus));
    plan.set(Role::Keyword, Rgb::from_color(source.focus));
    assert_eq!(plan.follows(Role::Keyword), None);
    plan.set(Role::Accent, swatch);
    let changed = plan.resolve(&source);
    assert_eq!(changed.accent, swatch.rgb());
    assert_eq!(changed.on_accent, 0xffffff);
    assert_ne!(changed.focus, source.focus);
    assert_ne!(changed.inks().hover, source.inks().hover);
    assert_ne!(changed.inks().pressed, source.inks().pressed);
    assert_eq!(changed.selection_tint(), changed.focus);
    assert_eq!(changed.inks().keyword, source.focus);
    assert_eq!(plan.link(Role::Accent), Link::Custom);
    plan.relink(Role::Keyword);
    assert_eq!(plan.resolve(&source).inks().keyword, changed.focus);
    plan.set(Role::Accent, Rgb::from_color(0xffd28f));
    let amber = plan.resolve(&source);
    assert_eq!((amber.ansi[6], amber.ansi[14]), (0xffd28f, 0xffd28f));
    let signed = Rgb::from_color(0xfbaaff);
    plan.set(Role::Ansi6, signed);
    plan.relink(Role::Accent);
    assert_eq!(plan.link(Role::Accent), Link::Linked);
    assert_eq!(plan.resolve(&source).ansi[6], signed.rgb());
    plan.relink(Role::Ansi6);
    assert_eq!(plan.resolve(&source), source);
    assert!(plan.is_empty());
}

#[test]
fn a_themes_own_details_open_as_choices_that_can_be_linked_again() {
    use crowbar_theme::{
        builtin,
        color::Rgb,
        editing::{ColorPlan, Link, Role},
    };
    let nord = builtin::nord().colors;
    let mut authored = nord.clone();
    authored.details.comment = Some(Rgb::from_color(0xa9c5f0));
    let mut base = authored.clone();
    let mut plan = ColorPlan::from_palette(&mut base);
    assert_eq!(plan.link(Role::Comment), Link::Custom);
    assert_eq!(plan.resolve(&base), authored);
    plan.relink(Role::Comment);
    assert_eq!(plan.resolve(&base), nord);
}

#[test]
fn every_role_with_a_source_can_follow_it_again_in_an_opened_theme() {
    use crowbar_theme::{
        builtin, contrast_ratio,
        editing::{ColorPlan, Link, Role},
        ensure_contrast,
    };
    for theme in builtin::builtin_themes() {
        let authored = theme.colors;
        for (role, source) in [
            (Role::Ansi1, Role::Danger),
            (Role::Ansi2, Role::Success),
            (Role::Ansi3, Role::Warning),
            (Role::Ansi6, Role::Accent),
            (Role::Ansi7, Role::Text),
            (Role::Ansi8, Role::Muted),
            (Role::Ansi9, Role::Danger),
            (Role::Ansi10, Role::Success),
            (Role::Ansi11, Role::Warning),
            (Role::Ansi14, Role::Accent),
            (Role::Ansi15, Role::Text),
        ] {
            let mut base = authored.clone();
            let mut plan = ColorPlan::from_palette(&mut base);
            plan.relink(role);
            assert_eq!(plan.follows(role), Some(source));
            assert_eq!(
                role.rgb(&plan.resolve(&base)),
                ensure_contrast(source.rgb(&authored), authored.canvas, 4.5),
                "{} {role}",
                theme.id
            );
        }
        let mut base = authored.clone();
        let mut plan = ColorPlan::from_palette(&mut base);
        assert_eq!(plan.link(Role::Focus), Link::Custom, "{}", theme.id);
        plan.relink(Role::Focus);
        plan.relink(Role::OnAccent);
        let linked = plan.resolve(&base);
        assert_ne!(linked.focus, authored.focus, "{}", theme.id);
        assert_eq!(linked.inks().keyword, linked.focus);
        assert!([0, 0xffffff].contains(&linked.on_accent));
        assert!(contrast_ratio(linked.on_accent, linked.accent) >= 4.5);
    }
}

fn any_role() -> impl proptest::strategy::Strategy<Value = crowbar_theme::editing::Role> {
    proptest::sample::select(crowbar_theme::editing::Role::ALL)
}

proptest::proptest! {
    #[test]
    fn a_role_nobody_set_still_follows_its_source_however_often_the_theme_is_saved(
        accent in 0..=0xffffff_u32, dark in proptest::prelude::any::<bool>(),
        study in proptest::sample::select(crowbar_theme::extract::Study::ALL.to_vec()),
        edits in proptest::collection::vec((any_role(), 0..=0xffffff_u32), 1..8),
    ) {
        use crowbar_theme::{Appearance, color::Rgb, editing::{ColorPlan, Link, Role}};
        let tone = if dark { Appearance::Dark } else { Appearance::Light };
        let mut saved = study.palette(accent, tone);
        let mut set = Vec::new();
        for (role, color) in edits {
            let mut base = saved.clone();
            let mut plan = ColorPlan::from_palette(&mut base);
            proptest::prop_assert_eq!(plan.resolve(&base), saved);
            for &other in Role::ALL {
                proptest::prop_assert!(set.contains(&other) || plan.link(other) == Link::Linked, "{}", other);
            }
            plan.set(role, Rgb::from_color(color));
            set.push(role);
            saved = plan.resolve(&base);
        }
    }

    #[test]
    fn any_palette_opens_as_it_is_and_a_relinked_role_stays_linked_once_saved(
        inks in proptest::array::uniform32(0..=0xffffff_u32), details in 0..=0xff_u32, role in any_role(),
    ) {
        use crowbar_theme::{builtin, color::Rgb, editing::{ColorPlan, Link, Role}};
        let mut palette = ColorPlan::default();
        for (index, (&role, ink)) in Role::ALL.iter().zip(inks.into_iter().cycle()).enumerate() {
            if !(12..20).contains(&index) || details & (1 << (index - 12)) != 0 {
                palette.set(role, Rgb::from_color(ink));
            }
        }
        let authored = palette.resolve(&builtin::nord().colors);
        let mut base = authored.clone();
        let mut plan = ColorPlan::from_palette(&mut base);
        proptest::prop_assert_eq!(plan.resolve(&base), authored);
        plan.relink(role);
        let mut saved = plan.resolve(&base);
        proptest::prop_assert_eq!(ColorPlan::from_palette(&mut saved).link(role), Link::Linked);
    }
}

#[test]
fn a_color_set_by_hand_outlives_a_later_accent_and_an_automatic_one_follows_it() {
    use crowbar_theme::{
        Appearance,
        color::Rgb,
        editing::{ColorPlan, Link, Role},
        extract::Study,
    };
    for tone in Appearance::ALL {
        for study in Study::ALL {
            for sample in [0x49d7e8, 0x6b3a12, 0xffffff, 0, 0xfe00aa] {
                let mut colors = study.palette(sample, tone);
                assert!(
                    ColorPlan::from_palette(&mut colors).is_empty(),
                    "{study:?} {sample:06x}"
                );
            }
        }
    }
    let base = Study::Natural.palette(0x49d7e8, Appearance::Dark);
    let mut plan = ColorPlan::default();
    let chosen = [Role::Ansi6, Role::Focus, Role::OnAccent];
    for role in chosen {
        plan.set(role, Rgb::from_color(0xe9f8fa));
    }
    let mut saved = plan.resolve(&base);
    let mut plan = ColorPlan::from_palette(&mut saved);
    assert!(plan.since_opened().is_empty());
    assert_eq!(plan.link(Role::Ansi14), Link::Linked);
    plan.set(Role::Accent, Rgb::from_color(0xffcc66));
    let edited = plan.resolve(&saved);
    for role in chosen {
        assert_eq!(role.rgb(&edited), 0xe9f8fa, "{role}");
    }
    assert_eq!(edited.ansi[14], 0xffcc66);
    let fresh = plan.since_opened();
    assert_eq!(fresh.link(Role::Accent), Link::Custom);
    assert!(chosen.iter().all(|&role| fresh.link(role) == Link::Linked));
}

#[test]
fn a_counterpart_keeps_the_hues_and_reads_well_in_the_other_tone() {
    use crowbar_theme::{
        accessibility::{ContrastMode, display_colors},
        builtin, contrast_ratio,
        editing::{counterpart, measurements, rgb_to_oklch},
    };
    for theme in builtin::builtin_themes() {
        let other = counterpart(&theme.colors, theme.appearance);
        let tone = theme.appearance.opposite();
        let dark = contrast_ratio(0xffffff, other.canvas) > contrast_ratio(0, other.canvas);
        assert_eq!(dark, tone.is_dark(), "{}", theme.id);
        assert_ne!(
            display_colors(tone, &other).contrast,
            ContrastMode::Adjusted,
            "{}",
            theme.id
        );
        for pair in measurements(&other) {
            assert!(pair.contrast.passes(), "{} {}", theme.id, pair.contrast);
        }
        for (before, after) in [
            (theme.colors.danger, other.danger),
            (theme.colors.success, other.success),
            (theme.colors.ansi[4], other.ansi[4]),
        ] {
            let ([_, was, from], [_, chroma, to]) = (rgb_to_oklch(before), rgb_to_oklch(after));
            let turn = (from - to).abs().min(360. - (from - to).abs());
            assert!(
                was < 0.03 || chroma < 0.03 || turn < 20.,
                "{} {before:06x} {after:06x}",
                theme.id
            );
        }
    }
}

proptest::proptest! {
    #[test]
    fn any_palette_has_a_readable_counterpart(
        inks in proptest::array::uniform8(0..=0xffffff_u32), dark in proptest::prelude::any::<bool>(),
    ) {
        use crowbar_theme::{Appearance, accessibility::display_colors, builtin, editing::counterpart};
        let tone = if dark { Appearance::Dark } else { Appearance::Light };
        let mut colors = builtin::nullkeel(tone).colors;
        [colors.canvas, colors.surface, colors.text, colors.muted, colors.accent, colors.focus, colors.danger, colors.line] = inks;
        let other = counterpart(&colors, tone);
        proptest::prop_assert_eq!(display_colors(tone.opposite(), &other).colors, other);
    }
}

#[test]
fn correcting_text_also_corrects_what_the_linked_focus_then_changes() {
    use crowbar_theme::{
        Appearance::Dark,
        color::Rgb,
        editing::{ColorPlan, Role, measurements},
        extract::Study,
    };
    let base = Study::Natural.palette(0x49d7e8, Dark);
    let mut plan = ColorPlan::default();
    plan.set(Role::Text, Rgb::from_color(base.canvas));
    let fixed = plan.correction(Dark, &base).unwrap().resolve(&base);
    for pair in measurements(&fixed) {
        assert!(pair.contrast.passes(), "{}", pair.contrast);
    }
}

proptest::proptest! {
    #[test]
    fn a_correction_repairs_every_pair_of_any_palette(
        accent in 0..=0xffffff_u32, dark in proptest::prelude::any::<bool>(),
        study in proptest::sample::select(crowbar_theme::extract::Study::ALL.to_vec()),
        edits in proptest::collection::vec((any_role(), 0..=0xffffff_u32), 1..8),
    ) {
        use crowbar_theme::{Appearance, color::Rgb, editing::{ColorPlan, measurements}};
        let tone = if dark { Appearance::Dark } else { Appearance::Light };
        let base = study.palette(accent, tone);
        let mut plan = ColorPlan::default();
        for (role, rgb) in edits {
            plan.set(role, Rgb::from_color(rgb));
        }
        let before = measurements(&plan.resolve(&base));
        let fixed = plan.correction(tone, &base);
        proptest::prop_assert_eq!(fixed.is_none(), before.iter().all(|pair| pair.contrast.passes()));
        if let Some(fixed) = fixed {
            for pair in measurements(&fixed.resolve(&base)) {
                proptest::prop_assert!(pair.contrast.passes(), "{}", pair.contrast);
            }
        }
    }
}

#[test]
fn a_correction_of_surfaces_no_ink_can_serve_keeps_their_hue_and_the_rest_of_the_theme() {
    use crowbar_theme::{
        Appearance,
        accessibility::{display_colors, readable},
        builtin,
        color::Rgb,
        editing::{ColorPlan, Role, measurements, rgb_to_oklch},
    };
    for (theme, canvas) in [
        (builtin::gruvbox_dark(), 0x7fb0d0),
        (builtin::nullkeel_dark(), 0x007aca),
        (builtin::nullkeel_light(), 0x2a6a8a),
    ] {
        let tone = theme.appearance;
        let mut base = theme.colors.clone();
        let mut plan = ColorPlan::from_palette(&mut base);
        plan.set(Role::Canvas, Rgb::from_color(canvas));
        let edited = plan.resolve(&base);
        assert_eq!(readable(&edited), None, "{}", theme.id);
        assert_eq!(display_colors(tone, &edited).colors, builtin::nullkeel(tone).colors);
        let fixed = plan.correction(tone, &base).unwrap().resolve(&base);
        assert!(measurements(&fixed).iter().all(|pair| pair.contrast.passes()));
        assert_eq!(readable(&fixed).as_ref(), Some(&fixed), "{}", theme.id);
        let ([was, _, from], [now, chroma, to]) = (rgb_to_oklch(canvas), rgb_to_oklch(fixed.canvas));
        assert!(
            chroma > 0.02 && (from - to).abs() < 4.,
            "{} {:06x}",
            theme.id,
            fixed.canvas
        );
        assert_eq!(now < was, tone == Appearance::Dark);
        assert_eq!(
            (fixed.surface, fixed.surface_elevated),
            (theme.colors.surface, theme.colors.surface_elevated),
            "{}",
            theme.id
        );
    }
}

#[test]
fn measured_pairs_use_composited_pixels_and_a_correction_is_a_separate_choice() {
    use crowbar_theme::{
        Appearance::Dark,
        color::Rgb,
        editing::{ColorPlan, Link, Role, Vision, measurements},
        extract::Study,
        review,
    };
    let base = Study::Natural.palette(0x49d7e8, Dark);
    let mut plan = ColorPlan::default();
    assert!(measurements(&base).iter().all(|pair| pair.contrast.passes()));
    assert!(plan.correction(Dark, &base).is_none());
    plan.set(Role::Text, Rgb::from_color(base.canvas));
    plan.set(Role::Hover, Rgb::from_color(base.on_accent));
    plan.set(Role::String, Rgb::from_color(base.surface));
    plan.set(Role::Ansi4, Rgb::from_color(base.canvas));
    plan.set(Role::Selection, Rgb::from_color(0xff8800));
    let before = plan.resolve(&base);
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
    let proposal = plan.correction(Dark, &base).unwrap();
    assert_eq!(plan.resolve(&base), before);
    assert_eq!(proposal.link(Role::Keyword), Link::Linked);
    let after = proposal.resolve(&base);
    assert!(measurements(&after).iter().all(|pair| pair.contrast.passes()));
    assert!(proposal.correction(Dark, &base).is_none());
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
            plan.set(Role::Accent, Rgb::from_color(rgb));
            let shown = plan.resolve(&base);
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
fn a_selection_matching_its_ground_keeps_the_authored_tint_and_a_visible_text_edge() {
    use crowbar_theme::{
        accessibility::{ContrastMode, display_colors},
        builtin,
        color::Rgb,
        contrast_ratio,
        editing::{ColorPlan, Role, measurements},
        review,
    };
    for theme in [builtin::nullkeel_dark(), builtin::nullkeel_light()] {
        let tone = theme.appearance;
        let base = theme.colors;
        for ground in [base.canvas, base.surface, base.surface_elevated] {
            let mut plan = ColorPlan::default();
            plan.set(Role::Selection, Rgb::from_color(ground));
            let draft = plan.resolve(&base);
            let shown = display_colors(tone, &draft);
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
            let fixed = plan.correction(tone, &base).unwrap().resolve(&base);
            assert!(measurements(&fixed).iter().all(|pair| pair.contrast.passes()));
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
