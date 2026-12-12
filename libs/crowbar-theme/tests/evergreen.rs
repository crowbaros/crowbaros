// SPDX-License-Identifier: MIT
#![cfg(feature = "validation")]

use crowbar_theme::{
    Appearance, review,
    validation::{Attribution, LocalCatalog, resolve_bundle},
};
use image::ImageReader;
use std::{fs, io::Cursor, path::Path};

const DARK: [&str; 5] = ["cloudbreak", "heartwood", "tributary", "stillwater", "hemlock"];
const DAYLIGHT: [&str; 5] = ["stillwater", "hemlock", "cloudbreak", "heartwood", "tributary"];

fn check_rights(credit: &Attribution) {
    assert_eq!(credit.author.as_deref(), Some("CrowbarOS contributors"));
    assert_eq!(credit.license.as_deref(), Some("MIT"));
    assert!(credit.credits.is_some());
}

#[test]
fn evergreen_resolves_and_exports_offline_with_reviewed_colors_and_original_art() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("collection/evergreen");
    let catalog = LocalCatalog::new();
    let family = resolve_bundle(&root, &catalog).unwrap();
    assert_eq!(family.name, "Evergreen");
    let report = &family.report;
    assert_eq!(report.schema_version, 2);
    assert_eq!(report.id, "evergreen");
    assert_eq!(report.version.as_deref(), Some("1.0.0"));
    assert_eq!(report.default_variant, "dark");
    assert_eq!(report.variants, ["dark", "daylight"]);
    assert!(report.extends.is_none());
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert!(report.export_restrictions.is_empty());
    check_rights(&family.attribution);

    for (id, tone, order, accent, success) in [
        ("dark", Appearance::Dark, DARK, 0xc0daa3, 0x49beaf),
        ("daylight", Appearance::Light, DAYLIGHT, 0x47692e, 0x005355),
    ] {
        let variant = &family.variants[id];
        assert_eq!(variant.appearance, tone);
        assert_eq!(variant.wallpapers, order);
        assert_eq!(variant.default_wallpaper.as_deref(), Some(order[0]));
        let colors = &variant.colors;
        assert_eq!((colors.accent, colors.success), (accent, success));
        assert_ne!(colors.focus, colors.accent);
        let pairs = review::checks(colors);
        assert_eq!(pairs.len(), 76);
        for pair in pairs {
            assert!(pair.passes(), "{id} · {pair}");
        }
    }

    let draft = family.flatten(&DARK).unwrap();
    let manifest = fs::read(root.join("theme.json")).unwrap();
    assert_eq!(
        draft.manifest,
        serde_json::from_slice::<serde_json::Value>(&manifest).unwrap()
    );
    assert_eq!(family.wallpapers.len(), DARK.len());
    assert_eq!(draft.wallpapers.len(), DARK.len());
    for id in DARK {
        let original = &family.wallpapers[id];
        check_rights(&original.attribution);
        assert_eq!(original.file, format!("{id}.webp"));
        let bytes = draft.wallpapers[&original.file];
        assert!(bytes == original.bytes, "artwork differs for {id}");
        let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().unwrap();
        assert_eq!(reader.into_dimensions().unwrap(), (2560, 1440));
    }

    let palettes = family.flatten(&[]).unwrap();
    assert!(palettes.wallpapers.is_empty());
    let export = tempfile::tempdir().unwrap();
    fs::write(export.path().join("theme.json"), palettes.manifest.to_string()).unwrap();
    let copy = resolve_bundle(export.path(), &catalog).unwrap();
    assert_eq!(copy.report, family.report);
    for (id, variant) in &family.variants {
        let bare = &copy.variants[id];
        assert_eq!(bare.colors, variant.colors);
        assert_eq!(bare.appearance, variant.appearance);
        assert!(bare.wallpapers.is_empty());
        assert!(bare.default_wallpaper.is_none());
    }
}
