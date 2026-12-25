// SPDX-License-Identifier: MIT

use crowbar_theme::style::{Border, Corners, Density, Size, Style, StyleEdits, StyleField, StyleSettings};

const STYLES: [Style; 4] = [Style::Crowbar, Style::Sharp, Style::Soft, Style::Minimal];
const DENSITIES: [Density; 3] = [Density::Compact, Density::Comfortable, Density::Spacious];

#[test]
fn four_styles_keep_a_shape_of_their_own_at_every_density() {
    for density in DENSITIES {
        let shapes = STYLES.map(|style| {
            let look = StyleSettings {
                style,
                density,
                ..Default::default()
            }
            .resolve();
            (look.frame_border, look.corners, look.shadow)
        });
        assert_eq!(shapes, [(1, 8, 0), (2, 0, 0), (0, 14, 12), (0, 4, 0)]);
    }
    let default = StyleSettings::default();
    assert_eq!((default.style, default.density), (Style::Crowbar, Density::Comfortable));
}

#[test]
fn density_scales_the_spacing_the_bar_and_the_dock_together() {
    for style in STYLES {
        let looks = DENSITIES.map(|density| {
            let look = StyleSettings {
                style,
                density,
                ..Default::default()
            }
            .resolve();
            [
                look.gap,
                look.bar_height,
                look.dock_icon,
                look.dock_slot(),
                look.dock_row(),
                look.dock_height(),
            ]
        });
        assert_eq!(looks[1], [4, 24, 20, 36, 32, 48]);
        for pair in looks.windows(2) {
            assert!(
                pair[0].iter().zip(pair[1]).all(|(small, large)| *small < large),
                "{pair:?}"
            );
        }
    }
}

#[test]
fn fine_tuning_wins_over_the_style_and_the_density_it_starts_from() {
    let mut settings = StyleSettings {
        style: Style::Soft,
        density: Density::Compact,
        corners: Corners::Square,
        frame_border: Border::Bold,
        bar_and_dock: Size::Large,
    };
    for style in STYLES {
        settings.style = style;
        let look = settings.resolve();
        assert_eq!((look.bar_height, look.dock_icon, look.gap), (28, 26, 2));
        assert_eq!((look.frame_border, look.corners), (2, 0));
    }
    settings.bar_and_dock = Size::Inherit;
    assert_eq!((settings.resolve().bar_height, settings.resolve().dock_icon), (20, 16));
}

#[test]
fn every_combination_stays_within_what_the_compositor_draws() {
    for style in STYLES {
        for density in DENSITIES {
            for corners in [Corners::Inherit, Corners::Square, Corners::Rounded, Corners::Soft] {
                for frame_border in [Border::Inherit, Border::None, Border::Thin, Border::Bold] {
                    for bar_and_dock in [Size::Inherit, Size::Small, Size::Medium, Size::Large] {
                        let look = StyleSettings {
                            style,
                            density,
                            corners,
                            frame_border,
                            bar_and_dock,
                        }
                        .resolve();
                        assert!(look.frame_border <= 2 && look.corners <= 14 && look.shadow <= 12);
                        assert!((20..=28).contains(&look.bar_height) && look.dock_height() <= 54);
                    }
                }
            }
        }
    }
}

#[test]
fn a_style_edit_names_only_known_controls_and_changes_nothing_else() {
    for key in StyleField::ALL.map(|field| serde_json::to_value(field).unwrap()) {
        let key = key.as_str().unwrap().replace('-', "_");
        for value in ["unbounded", "glass", "classic"] {
            assert!(serde_json::from_value::<StyleEdits>(serde_json::json!({ key.clone(): value })).is_err());
        }
        assert!(serde_json::from_value::<StyleEdits>(serde_json::json!({ key: null })).is_err());
    }
    for key in ["opacity", "effects", "shadow", "bar_height", "dock_icons"] {
        assert!(serde_json::from_value::<StyleEdits>(serde_json::json!({ key: "medium" })).is_err());
    }
    let edits: StyleEdits = serde_json::from_value(serde_json::json!({"style": "sharp", "corners": "soft"})).unwrap();
    let mut settings = StyleSettings {
        density: Density::Spacious,
        ..Default::default()
    };
    edits.apply(&mut settings);
    assert_eq!(
        settings,
        StyleSettings {
            style: Style::Sharp,
            corners: Corners::Soft,
            density: Density::Spacious,
            ..Default::default()
        }
    );
    assert_eq!(
        StyleField::ALL.map(|field| field.value(settings))[..3],
        ["Sharp", "Spacious", "Soft"]
    );
}

#[test]
fn the_defaults_speak_the_shell_control_contract() {
    let request: serde_json::Value = serde_json::from_str(include_str!(
        "../../../compositor/tests/fixtures/shell-control/set_frame_style.request.json"
    ))
    .unwrap();
    let cursor = crowbar_theme::cursor::Cursor::default();
    assert_eq!(request["cursor_family"], serde_json::to_value(cursor.family).unwrap());
    assert_eq!(request["cursor_size"], cursor.size.pixels());
    assert_eq!(
        request["icons"],
        serde_json::to_value(crowbar_theme::icons::Treatment::default()).unwrap()
    );
    assert_eq!((&request["border"], &request["radius"]), (&1.into(), &10.into()));
    assert_eq!((&request["shadow"], &request["opacity"]), (&8.into(), &100.into()));
}
