// SPDX-License-Identifier: MIT

use super::{
    ColorPlan, ColorPlane, ContrastTargets, MAX_CHROMA, Role, SrgbGamut, Vision, formats::Hue, max_srgb_chroma,
    measurements, oklch_to_rgb, rgb_to_oklch,
};
use crate::{Appearance, builtin, color::Rgb, contrast_ratio, from_rgb};
use proptest::prelude::*;

proptest! {
    #[test]
    fn every_srgb_swatch_survives_oklch(rgb in 0u32..=0xffffff) {
        let [l, c, h] = rgb_to_oklch(rgb);
        prop_assert!((0.0..=1.0).contains(&l));
        prop_assert!((0.0..=MAX_CHROMA).contains(&c));
        prop_assert!((0.0..360.0).contains(&h));
        let result = oklch_to_rgb(l, c, h);
        prop_assert_eq!(result.rgb, rgb);
        prop_assert!(!result.gamut_mapped);
        let cursor = SrgbGamut::new(l, h).clamp(c);
        prop_assert_eq!(oklch_to_rgb(l, cursor, h).rgb, rgb);
    }

    #[test]
    fn automatic_fills_use_the_candidate_ink_or_surface(
        rgb in 0u32..=0xffffff, accent in 0u32..=0xffffff, ink in 0u32..=0xffffff,
        dark in any::<bool>(), variant in 0..Vision::ALL.len(),
        role in prop::sample::select(&[Role::OnAccent, Role::Canvas, Role::Surface, Role::Elevated]),
    ) {
        let vision = Vision::ALL[variant];
        let mut colors = if dark { builtin::nullkeel_dark().colors } else { builtin::nullkeel_light().colors };
        colors.accent = accent;
        colors.on_accent = ink;
        colors.details.hover = None;
        colors.details.pressed = None;
        let targets = ContrastTargets::role(&colors, role, vision);
        role.write(&mut colors, Rgb::from_color(rgb));
        let expected = measurements(&colors).into_iter()
            .filter(|pair| pair.uses(role))
            .all(|pair| pair.simulate(vision).passes());
        prop_assert_eq!(targets.passes(rgb), expected);
    }

    #[test]
    fn the_edge_bounds_a_continuous_selectable_interval(
        l in 0.0001..0.9999f64, h in prop_oneof![0.0..360.0f64, 264.0..264.25f64], t in 0.0..=1.0f64,
    ) {
        let max = max_srgb_chroma(l, h);
        let hue = Hue::new(h);
        let fits = |c| hue.linear(l, c).iter().all(|v| (0.0..=1.0).contains(v));
        prop_assert!((0.0..MAX_CHROMA).contains(&max));
        prop_assert!(fits(max * t));
        prop_assert!(fits(max));
        prop_assert!(!fits(max + 1e-8));
        let outer = SrgbGamut::new(l, h).clamp(MAX_CHROMA);
        prop_assert!(outer >= max && fits(outer));
        prop_assert!(!fits(outer + 1e-8));
        let above = outer + 1e-8 + (MAX_CHROMA - outer) * t;
        prop_assert!(!fits(above));
        prop_assert_eq!(oklch_to_rgb(l, MAX_CHROMA, h).rgb, oklch_to_rgb(l, outer, h).rgb);
    }

    #[test]
    fn clamping_preserves_every_valid_chroma_and_finds_the_nearest_edge(
        l in 0.0001..0.9999f64, h in prop_oneof![0.0..360.0f64, 264.0..264.25f64],
        c in 0.0..=MAX_CHROMA, t in 0.0..0.99999f64,
    ) {
        let gamut = SrgbGamut::new(l, h);
        let hue = Hue::new(h);
        let fits = |c| hue.linear(l, c).iter().all(|v| (0.0..=1.0).contains(v));
        let nearest = gamut.clamp(c);
        prop_assert_eq!(gamut.contains(c), fits(c));
        prop_assert!(fits(nearest));
        prop_assert_eq!(gamut.clamp(nearest).to_bits(), nearest.to_bits());
        if fits(c) {
            prop_assert_eq!(nearest.to_bits(), c.to_bits());
        } else {
            let closer = (nearest - c).abs() * t;
            prop_assert!(!fits(c - closer) && !fits(c + closer));
        }
    }
}

#[test]
fn the_first_edge_bounds_a_continuous_interval_near_saturated_blue() {
    for h in [264.05, 264.12, 264.2] {
        let hue = Hue::new(h);
        for y in 1..100 {
            let l = f64::from(y) / 100.;
            let max = max_srgb_chroma(l, h);
            for x in 0..=100 {
                let c = max * f64::from(x) / 100.;
                assert!(
                    hue.linear(l, c).iter().all(|v| (-1e-12..=1.000000000001).contains(v)),
                    "{l} {h} {c}"
                );
            }
        }
    }
}

#[test]
fn the_gamut_mask_includes_the_second_interval_near_blue() {
    let degrees = 264.15;
    let hue = Hue::new(degrees);
    let plane = ColorPlane::render(401, 101, degrees, &ContrastTargets::default());
    let mut beyond = 0;
    for y in 1..100 {
        let l = 1. - y as f64 / 100.;
        let first = max_srgb_chroma(l, degrees);
        for x in 0..401 {
            let c = MAX_CHROMA * x as f64 / 400.;
            let fits = hue.linear(l, c).iter().all(|v| (0.0..=1.0).contains(v));
            let i = y * 401 + x;
            assert_eq!(plane.in_gamut[i], fits, "{l} {c}");
            if fits && c > first {
                beyond += 1;
                let [r, g, b, _] = plane.rgba.as_chunks::<4>().0[i];
                assert_eq!(from_rgb(r, g, b), oklch_to_rgb(l, c, degrees).rgb);
            }
        }
    }
    assert!(beyond > 0);
}

#[test]
fn contrast_follows_the_blue_interval_as_it_narrows_or_widens_between_rows() {
    let targets = ContrastTargets::against([(0x808080, 4.5)], Vision::Standard);
    for (hue, width, height, row, failing, passing) in [
        (264.084, 401, 101, 77, 158..=159, 152..=152),
        (264.068, 720, 320, 246, 284..=284, 280..=281),
    ] {
        let plane = ColorPlane::for_display(width, height, hue, &targets);
        let above = row * usize::from(width);
        let below = above + usize::from(width);
        for x in failing {
            let i = above + x;
            assert!(plane.in_gamut[i] && !plane.passes[i] && !plane.boundary[i]);
        }
        let mut line = false;
        for x in passing {
            let i = below + x;
            assert!(plane.in_gamut[i] && plane.passes[i]);
            line |= plane.boundary[i];
        }
        assert!(line, "{hue}");
    }
}

#[test]
fn each_plane_pixel_and_boundary_agree_with_wcag_in_both_directions() {
    let backgrounds = [(0x030508, 4.5), (0xf4f7f9, 3.)];
    for vision in Vision::ALL {
        for hue in [0., 120., 230., 264.15, 359.] {
            let targets = ContrastTargets::against(backgrounds, vision);
            let plane = ColorPlane::render(89, 77, hue, &targets);
            assert_eq!(plane.rgba.len(), 89 * 77 * 4);
            assert!(plane.boundary.contains(&true));
            for (i, &[r, g, b, alpha]) in plane.rgba.as_chunks::<4>().0.iter().enumerate() {
                let (x, y) = (i % 89, i / 89);
                let l = 1. - y as f64 / 76.;
                let c = MAX_CHROMA * x as f64 / 88.;
                let gamut = SrgbGamut::new(l, hue);
                let rgb = from_rgb(r, g, b);
                assert_eq!(alpha, 255);
                assert_eq!(plane.in_gamut[i], gamut.contains(c));
                assert_eq!(rgb, oklch_to_rgb(l, gamut.clamp(c), hue).rgb);
                assert_eq!(
                    plane.passes[i],
                    backgrounds
                        .into_iter()
                        .all(|(bg, minimum)| { contrast_ratio(vision.show(rgb), vision.show(bg)) >= minimum })
                );
                let neighbors = [
                    x.checked_sub(1).map(|_| i - 1),
                    (x < 88).then_some(i + 1),
                    y.checked_sub(1).map(|_| i - 89),
                    (y < 76).then_some(i + 89),
                ];
                let beside_failure = neighbors
                    .into_iter()
                    .flatten()
                    .any(|j| plane.in_gamut[j] && !plane.passes[j]);
                assert_eq!(
                    plane.boundary[i],
                    plane.in_gamut[i] && plane.passes[i] && beside_failure
                );
            }
        }
    }
}

#[test]
fn role_targets_match_actual_ink_ground_and_composited_selection_measurements() {
    for mut colors in [builtin::nullkeel_dark().colors, builtin::nullkeel_light().colors] {
        for tint in [None, Some(Rgb::from_color(0xee9988))] {
            colors.details.selection = tint;
            for &role in Role::ALL {
                for vision in Vision::ALL {
                    let targets = ContrastTargets::role(&colors, role, vision);
                    for rgb in [role.rgb(&colors), 0x112233, 0xfefffd, 0x32bca2, 0x809473, 0xb528e3] {
                        let mut trial = colors.clone();
                        role.write(&mut trial, Rgb::from_color(rgb));
                        let expected = measurements(&trial)
                            .into_iter()
                            .filter(|pair| pair.uses(role))
                            .all(|pair| pair.simulate(vision).passes());
                        assert_eq!(targets.passes(rgb), expected, "{role:?} {vision:?} {rgb:06x}");
                    }
                }
            }
        }
    }
}

#[test]
fn accent_targets_include_all_three_surfaces_and_unconstrained_planes_have_no_line() {
    let mut colors = builtin::nullkeel_dark().colors;
    for rgb in [0x49d7e8, 0x102030, 0x687993, 0xffbf80] {
        let passes = |colors: &crate::ThemeColors| ContrastTargets::accent(colors).passes(rgb);
        let expected = [colors.canvas, colors.surface, colors.surface_elevated]
            .into_iter()
            .all(|bg| contrast_ratio(rgb, bg) >= 4.5);
        assert_eq!(passes(&colors), expected);
        colors.surface_elevated = rgb;
        assert!(!passes(&colors));
    }
    for (w, h) in [(20, 16), (0, 0), (1, 1), (1, 30), (30, 1)] {
        let plane = ColorPlane::render(w, h, 93., &ContrastTargets::default());
        assert_eq!(plane.rgba.len(), usize::from(w * h) * 4);
        assert!(!plane.boundary.contains(&true));
        assert!(!plane.passes.contains(&false));
    }
}

fn check_accent_targets(plan: &ColorPlan, tone: Appearance, original: Option<&crate::ThemeColors>) {
    use crate::extract::Study;
    let sample = Rgb::from_color(original.map_or(0x49d7e8, |colors| colors.accent));
    let original = original.map(|base| (tone, base));
    let resolve = |plan: &ColorPlan| plan.palette(tone, Study::Natural, sample, original);
    for vision in Vision::ALL {
        let targets = plan.contrast_targets(tone, Role::Accent, vision, Study::Natural, sample, original);
        for candidate in [
            resolve(plan).accent,
            0x003c42,
            0xf5faff,
            0x80ccea,
            0x989330,
            0xd62885,
            0x777777,
        ] {
            let mut trial = plan.clone();
            trial.set(tone, Role::Accent, Rgb::from_color(candidate)).unwrap();
            let colors = resolve(&trial);
            let passes = measurements(&colors)
                .into_iter()
                .filter(|pair| pair.uses(Role::Accent))
                .all(|pair| pair.simulate(vision).passes());
            assert_eq!(targets.passes(candidate), passes, "{vision:?} {candidate:06x}");
            assert_eq!(
                targets,
                trial.contrast_targets(tone, Role::Accent, vision, Study::Natural, sample, original)
            );
        }
    }
}

#[test]
fn linked_ink_tracks_the_candidate_even_after_an_unreadable_dark_accent() {
    use Appearance::Dark;
    let mut plan = ColorPlan::default();
    let base = builtin::nullkeel_dark().colors;
    let resolve = |plan: &ColorPlan| plan.resolve(Dark, base.clone());
    plan.set(Dark, Role::Accent, Rgb::from_color(0x003c42)).unwrap();
    check_accent_targets(&plan, Dark, Some(&base));
    plan.lock(Role::OnAccent, &resolve(&plan));
    check_accent_targets(&plan, Dark, Some(&base));
}

#[test]
fn a_companion_can_inherit_button_text_or_follow_its_own_accent() {
    for source in [Appearance::Dark, Appearance::Light] {
        let mut plan = ColorPlan::default();
        let tone = plan.companion(source);
        check_accent_targets(&plan, tone, None);
        plan.set(source, Role::OnAccent, Rgb::from_color(0xed178b)).unwrap();
        check_accent_targets(&plan, tone, None);
    }
}

#[test]
fn the_guide_recalculates_automatic_button_fills_for_new_button_text() {
    let mut colors = builtin::nullkeel_light().colors;
    colors.accent = 0x74474c;
    colors.on_accent = 0x350200;
    colors.details.hover = None;
    colors.details.pressed = None;
    let targets = ContrastTargets::role(&colors, Role::OnAccent, Vision::Standard);
    colors.on_accent = 0x91df85;
    assert!(
        measurements(&colors)
            .into_iter()
            .filter(|p| p.uses(Role::OnAccent))
            .all(|p| p.contrast.passes())
    );
    assert!(targets.passes(colors.on_accent));
    assert_eq!(
        targets,
        ContrastTargets::role(&colors, Role::OnAccent, Vision::Standard)
    );
}

#[test]
fn selected_rows_follow_the_focus_tint_derived_from_custom_accent_and_text() {
    use Appearance::Dark;
    let base = builtin::nullkeel_dark().colors;
    let resolve = |plan: &ColorPlan| plan.resolve(Dark, base.clone());
    for (accent, text) in [(0xa2385d, 0x1fcd3c), (0x640132, 0x27c542)] {
        let mut plan = ColorPlan::default();
        plan.set(Dark, Role::Accent, Rgb::from_color(accent)).unwrap();
        let mut trial = plan.clone();
        trial.set(Dark, Role::Text, Rgb::from_color(text)).unwrap();
        for vision in Vision::ALL {
            let targets = plan.role_targets(Dark, Role::Text, vision, base.clone());
            let actual = measurements(&resolve(&trial))
                .into_iter()
                .filter(|pair| pair.uses(Role::Text))
                .all(|pair| pair.simulate(vision).passes());
            assert_eq!(targets.passes(text), actual, "{vision:?} {accent:06x} {text:06x}");
            assert_eq!(targets, trial.role_targets(Dark, Role::Text, vision, base.clone()));
            let plane = ColorPlane::render(19, 13, 140., &targets);
            for (pixel, &passes) in plane.rgba.as_chunks::<4>().0.iter().zip(&plane.passes) {
                let [r, g, b, _] = *pixel;
                assert_eq!(passes, targets.passes(from_rgb(r, g, b)));
            }
        }
    }
}

#[test]
fn the_guide_tracks_linked_focus_and_terminal_colors_through_a_surface_drag() {
    use Appearance::Dark;
    use Role::{Canvas, Elevated, Surface};
    use Vision::{Protanopia, Standard};
    let base = builtin::nullkeel_dark().colors;
    let resolve = |plan: &ColorPlan| plan.resolve(Dark, base.clone());
    for (role, vision, accent, text, first, candidate) in [
        (Canvas, Standard, 0xe8ee07, 0xb09dcb, 0x4fc067, 0x080d12),
        (Surface, Protanopia, 0xe8ee07, 0xb09dcb, 0x21feef, 0x17212b),
        (Elevated, Standard, 0xc5af06, 0x71d4fa, 0x57644f, 0x1f2d3a),
    ] {
        let mut plan = ColorPlan::default();
        for (key, rgb) in [(Role::Accent, accent), (Role::Text, text), (role, first)] {
            plan.set(Dark, key, Rgb::from_color(rgb)).unwrap();
        }
        let targets = plan.role_targets(Dark, role, vision, base.clone());
        plan.set(Dark, role, Rgb::from_color(candidate)).unwrap();
        assert!(
            measurements(&resolve(&plan))
                .into_iter()
                .filter(|p| p.uses(role))
                .all(|p| p.simulate(vision).passes())
        );
        assert!(targets.passes(candidate), "{role:?} {candidate:06x}");
        assert_eq!(targets, plan.role_targets(Dark, role, vision, base.clone()));
    }
}

proptest! {
    #[test]
    fn surface_contrast_changes_only_with_the_render_inputs(
        first in 0u32..=0xffffff, candidate in 0u32..=0xffffff, accent in 0u32..=0xffffff,
        ink in 0u32..=0xffffff, variant in 0..Vision::ALL.len(), dark in any::<bool>(), lock in any::<bool>(),
        role in prop::sample::select(&[Role::Canvas, Role::Surface, Role::Elevated, Role::Selection]),
        source in prop::sample::select(&[Role::Text, Role::Danger, Role::Muted, Role::Warning, Role::Success]),
    ) {
        let (tone, base) = if dark {
            (Appearance::Dark, builtin::nullkeel_dark().colors)
        } else {
            (Appearance::Light, builtin::nullkeel_light().colors)
        };
        let vision = Vision::ALL[variant];
        let resolve = |plan: &ColorPlan| plan.resolve(tone, base.clone());
        let mut plan = ColorPlan::default();
        for (key, rgb) in [(Role::Accent, accent), (source, ink), (role, first)] {
            plan.set(tone, key, Rgb::from_color(rgb)).unwrap();
        }
        if lock {
            plan.lock(Role::Focus, &resolve(&plan));
            plan.lock(Role::Ansi6, &resolve(&plan));
        }
        let targets = plan.role_targets(tone, role, vision, base.clone());
        plan.set(tone, role, Rgb::from_color(candidate)).unwrap();
        let expected = measurements(&resolve(&plan)).into_iter()
            .filter(|pair| pair.uses(role))
            .all(|pair| pair.simulate(vision).passes());
        prop_assert_eq!(targets.passes(candidate), expected);
        prop_assert_eq!(targets, plan.role_targets(tone, role, vision, base.clone()));
    }
}
