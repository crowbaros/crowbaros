// SPDX-License-Identifier: MIT

use crowbar_theme::{
    personalization::Source,
    style::{Density, Style, StyleSettings},
};

#[test]
fn six_styles_keep_their_shape_at_every_density_and_glass_can_fall_back_without_losing_the_choice() {
    for (style, border, radius, shadow, opacity) in [
        (Style::Crowbar, 1, 8, 0, 100),
        (Style::Minimal, 0, 4, 0, 100),
        (Style::Glass, 1, 10, 8, 90),
        (Style::Sharp, 1, 0, 0, 100),
        (Style::Soft, 0, 14, 12, 100),
        (Style::Classic, 2, 2, 4, 100),
    ] {
        for (density, gap, icon, title) in [
            (Density::Compact, 2, 16, 24),
            (Density::Comfortable, 4, 20, 28),
            (Density::Spacious, 6, 24, 32),
        ] {
            let choice = StyleSettings {
                style,
                density,
                ..Default::default()
            };
            let preview = choice.resolve(true);
            assert_eq!(
                (preview.frame_border, preview.corners, preview.shadow),
                (border, radius, shadow)
            );
            assert_eq!(
                (preview.gap, preview.dock_icon, preview.title_height),
                (gap, icon, title)
            );
            assert_eq!(preview.opacity.value, opacity);
            let solid = choice.resolve(false);
            assert_eq!(solid.opacity.value, 100);
            assert_eq!(solid.opacity.choice, opacity);
            assert_eq!(solid.opacity.source == Source::Fallback, style == Style::Glass);
            assert_eq!(solid.opacity.choice_source, Source::Style);
            assert_eq!(choice.resolve(true), preview);
        }
    }
    let default = StyleSettings::default();
    assert_eq!((default.style, default.density), (Style::Crowbar, Density::Comfortable));
    assert_eq!(default.resolve(true).bar_height, 24);
}

#[test]
fn individual_controls_override_the_starting_style_and_stay_within_the_bar_and_dock() {
    use crowbar_theme::style::{Border, Corners, Opacity, Shadow, Size};
    let mut settings = StyleSettings {
        style: Style::Soft,
        density: Density::Compact,
        bar_height: Size::Medium,
        dock_icons: Size::Large,
        frame_border: Border::Bold,
        corners: Corners::Square,
        shadow: Shadow::None,
        opacity: Opacity::Tinted,
    };
    for style in [Style::Soft, Style::Classic, Style::Glass] {
        settings.style = style;
        let metrics = settings.resolve(true);
        assert_eq!((metrics.bar_height, metrics.dock_icon, metrics.gap), (22, 24, 2));
        assert_eq!((metrics.frame_border, metrics.corners, metrics.shadow), (2, 0, 0));
        assert_eq!(metrics.opacity.value, 96);
        assert_eq!(metrics.opacity.source, Source::Locked);
        let fallback = settings.resolve(false);
        assert_eq!((fallback.opacity.value, fallback.opacity.choice), (100, 96));
        assert_eq!(fallback.opacity.choice_source, Source::Locked);
    }
    settings.opacity = Opacity::Inherit;
    assert_eq!(settings.resolve(true).opacity.value, 90);
    settings.dock_icons = Size::Inherit;
    assert_eq!(settings.resolve(true).dock_icon, 16);
    let mut invalid = serde_json::to_value(settings).unwrap();
    for key in [
        "bar_height",
        "dock_icons",
        "frame_border",
        "corners",
        "opacity",
        "shadow",
        "auto_hide",
    ] {
        let original = invalid.clone();
        invalid[key] = "unbounded".into();
        assert!(serde_json::from_value::<StyleSettings>(invalid).is_err(), "{key}");
        invalid = original;
    }
}
