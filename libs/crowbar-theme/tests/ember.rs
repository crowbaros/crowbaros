// SPDX-License-Identifier: MIT

#![cfg(feature = "validation")]

use crowbar_theme::{
    Appearance, ThemeColors, contrast_ratio, review, rgb_to_hsl,
    validation::{Attribution, LocalCatalog, resolve_bundle},
};
use image::{ImageFormat, ImageReader};
use std::{io::Cursor, path::Path};

fn check_rights(attribution: &Attribution) {
    assert_eq!(attribution.author.as_deref(), Some("CrowbarOS contributors"));
    assert_eq!(attribution.license.as_deref(), Some("MIT"));
    assert!(attribution.credits.as_ref().is_some_and(|s| s.contains("Ember")));
}

fn check_palette(name: &str, colors: &ThemeColors) {
    for color in [colors.line, colors.accent] {
        let (hue, _, _) = rgb_to_hsl(color);
        assert!((10.0..25.0).contains(&hue), "{name} red-orange edges and actions");
    }
    let (danger, _, _) = rgb_to_hsl(colors.danger);
    assert!((320.0..345.0).contains(&danger), "{name} raspberry error");
    assert!(
        contrast_ratio(colors.danger, colors.canvas) > contrast_ratio(colors.accent, colors.canvas),
        "{name} errors stand out more strongly against the canvas than actions"
    );
    for pair in review::checks(colors) {
        assert!(pair.passes(), "Ember {name} · {pair}");
    }
}

#[test]
fn ember_resolves_offline_and_exports_both_palettes_and_all_five_studies() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("collection/ember");
    let family = resolve_bundle(&root, &LocalCatalog::new()).unwrap();
    assert_eq!(family.report.schema_version, 2);
    assert_eq!(family.report.id, "ember");
    assert_eq!(family.report.default_variant, "dark");
    assert!(family.report.warnings.is_empty(), "{:?}", family.report.warnings);
    assert!(family.report.export_restrictions.is_empty());
    check_rights(&family.attribution);

    let dark = ["open-vein", "caldera", "lava-glass", "ash-isle", "blue-vent"];
    let daylight = ["ash-isle", "caldera", "open-vein", "lava-glass", "blue-vent"];
    assert_eq!(family.variants.len(), 2);
    for (name, appearance, order) in [
        ("dark", Appearance::Dark, dark),
        ("daylight", Appearance::Light, daylight),
    ] {
        let variant = &family.variants[name];
        assert_eq!(variant.appearance, appearance);
        assert_eq!(variant.wallpapers, order);
        assert_eq!(variant.default_wallpaper.as_deref(), Some(order[0]));
        check_palette(name, &variant.colors);
    }

    let draft = family.flatten(&dark).unwrap();
    let manifest: serde_json::Value = serde_json::from_str(include_str!("../collection/ember/theme.json")).unwrap();
    assert_eq!(draft.manifest, manifest);
    assert_eq!(family.wallpapers.len(), dark.len());
    assert_eq!(draft.wallpapers.len(), dark.len());
    for id in dark {
        let art = &family.wallpapers[id];
        check_rights(&art.attribution);
        assert_eq!(art.file, format!("{id}.webp"));
        let image = ImageReader::with_format(Cursor::new(&art.bytes), ImageFormat::WebP);
        assert_eq!(image.into_dimensions().unwrap(), (2560, 1440), "{id}");
        assert_eq!(draft.wallpapers[&art.file], art.bytes);
    }
}
