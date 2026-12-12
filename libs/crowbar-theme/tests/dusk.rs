// SPDX-License-Identifier: MIT

#![cfg(feature = "validation")]

use crowbar_theme::{
    Appearance, ThemeColors, contrast_ratio,
    review::{self, Syntax},
    rgb_to_hsl,
    validation::{LocalCatalog, resolve_bundle},
};
use std::{io::Cursor, path::Path};

#[test]
fn dusk_resolves_offline_with_readable_inks_and_credited_art() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("collection/dusk");
    let family = resolve_bundle(&path, &LocalCatalog::new()).unwrap();
    assert_eq!(family.report.id, "dusk");
    assert_eq!(family.name, "Dusk");
    assert_eq!(family.report.schema_version, 2);
    assert_eq!(family.report.default_variant, "dark");
    assert!(family.report.warnings.is_empty(), "{:?}", family.report.warnings);
    assert!(family.report.export_restrictions.is_empty());
    assert_eq!(family.variants.len(), 2);

    let dark = [
        "lilac-exchange",
        "hillside-local",
        "rain-delay",
        "rooftop-choir",
        "clear-channel",
    ];
    let daylight = [
        "rooftop-choir",
        "hillside-local",
        "lilac-exchange",
        "rain-delay",
        "clear-channel",
    ];
    for (name, appearance, art) in [
        ("dark", Appearance::Dark, dark),
        ("daylight", Appearance::Light, daylight),
    ] {
        let variant = &family.variants[name];
        assert_eq!(variant.appearance, appearance);
        assert_eq!(variant.wallpapers, art);
        assert_eq!(variant.default_wallpaper.as_deref(), Some(art[0]));
        for pair in review::checks(&variant.colors) {
            assert!(pair.passes(), "Dusk {name} · {pair}");
        }
        check_selected_code(name, &variant.colors);
        check_signal_hues(name, &variant.colors);
    }

    assert_eq!(family.wallpapers.len(), dark.len());
    let draft = family.flatten(&dark).unwrap();
    assert_eq!(draft.wallpapers.len(), dark.len());
    let original: serde_json::Value = serde_json::from_str(include_str!("../collection/dusk/theme.json")).unwrap();
    assert_eq!(draft.manifest, original);
    for credit in std::iter::once(&family.attribution).chain(family.wallpapers.values().map(|art| &art.attribution)) {
        assert_eq!(credit.author.as_deref(), Some("CrowbarOS contributors"));
        assert_eq!(credit.license.as_deref(), Some("MIT"));
        assert!(credit.credits.is_some());
    }
    for id in dark {
        let art = &family.wallpapers[id];
        assert_eq!(art.file, format!("{id}.webp"));
        assert!(draft.wallpapers[&art.file] == art.bytes, "Export changed {id}");
        let reader = image::ImageReader::with_format(Cursor::new(&art.bytes), image::ImageFormat::WebP);
        assert_eq!(reader.into_dimensions().unwrap(), (2560, 1440));
    }
}

fn check_selected_code(name: &str, colors: &ThemeColors) {
    for ground in [colors.canvas, colors.surface, colors.surface_elevated] {
        let selection = review::selection(colors, ground);
        for token in [
            Syntax::Plain,
            Syntax::Comment,
            Syntax::Keyword,
            Syntax::Literal,
            Syntax::Number,
            Syntax::Punctuation,
        ] {
            let (role, ink) = token.ink(colors);
            let ratio = contrast_ratio(ink, selection);
            assert!(ratio >= 4.5, "{name} · {role} on selected #{ground:06x} · {ratio}");
        }
    }
}

fn check_signal_hues(name: &str, colors: &ThemeColors) {
    let signals = [
        colors.accent,
        colors.focus,
        colors.danger,
        colors.warning,
        colors.success,
    ];
    for (i, &color) in signals.iter().enumerate() {
        for &other in &signals[..i] {
            let delta = (rgb_to_hsl(color).0 - rgb_to_hsl(other).0).abs();
            assert!(
                delta.min(360.0 - delta) >= 30.0,
                "{name} · #{color:06x} and #{other:06x}"
            );
        }
    }
}
