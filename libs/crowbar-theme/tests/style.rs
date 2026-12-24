// SPDX-License-Identifier: MIT

use crowbar_theme::style::{Border, Corners, Density, Shadow, Size, Style, StyleEdits, StyleField, StyleSettings};

#[test]
fn four_styles_keep_their_shape_at_every_density() {
    for (style, border, radius, shadow) in [
        (Style::Crowbar, 1, 8, 0),
        (Style::Sharp, 1, 0, 0),
        (Style::Soft, 0, 14, 12),
        (Style::Minimal, 0, 4, 0),
    ] {
        for (density, gap, icon, title) in [
            (Density::Compact, 2, 16, 24),
            (Density::Comfortable, 4, 20, 28),
            (Density::Spacious, 6, 24, 32),
        ] {
            let metrics = StyleSettings {
                style,
                density,
                ..Default::default()
            }
            .resolve();
            assert_eq!(
                (metrics.frame_border, metrics.corners, metrics.shadow),
                (border, radius, shadow)
            );
            assert_eq!(
                (metrics.gap, metrics.dock_icon, metrics.title_height),
                (gap, icon, title)
            );
        }
    }
    let default = StyleSettings::default();
    assert_eq!((default.style, default.density), (Style::Crowbar, Density::Comfortable));
    assert_eq!(default.resolve().bar_height, 24);
}

#[test]
fn individual_controls_override_the_starting_style_and_stay_within_the_bar_and_dock() {
    let mut settings = StyleSettings {
        style: Style::Soft,
        density: Density::Compact,
        bar_height: Size::Medium,
        dock_icons: Size::Large,
        frame_border: Border::Bold,
        corners: Corners::Square,
        shadow: Shadow::None,
    };
    for style in [Style::Soft, Style::Sharp, Style::Minimal] {
        settings.style = style;
        let metrics = settings.resolve();
        assert_eq!((metrics.bar_height, metrics.dock_icon, metrics.gap), (22, 24, 2));
        assert_eq!((metrics.frame_border, metrics.corners, metrics.shadow), (2, 0, 0));
    }
    settings.dock_icons = Size::Inherit;
    assert_eq!(settings.resolve().dock_icon, 16);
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
    for key in ["opacity", "effects", "auto_hide"] {
        assert!(serde_json::from_value::<StyleEdits>(serde_json::json!({ key: "opaque" })).is_err());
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
        StyleField::ALL.map(|field| field.value(settings))[..2],
        ["Sharp", "Spacious"]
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
