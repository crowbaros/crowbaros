// SPDX-License-Identifier: MIT
#![cfg(feature = "validation")]

use crowbar_theme::{
    Appearance, review, rgb_components,
    validation::{Attribution, LocalCatalog, ResolvedBundle, resolve_bundle},
};
use image::{ImageFormat, ImageReader};
use std::{fs, io::Cursor, path::Path, sync::LazyLock};

const WALLPAPERS: [&str; 5] = ["sunlit-clay", "paper-skiff", "slip", "steep", "inlay"];

static PORCELAIN: LazyLock<ResolvedBundle> = LazyLock::new(|| {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("collection/porcelain");
    resolve_bundle(&path, &LocalCatalog::new()).unwrap_or_else(|error| panic!("Invalid Porcelain bundle · {error}"))
});

#[test]
fn porcelain_resolves_offline_with_daylight_first_and_a_distinct_dark_default() {
    let report = &PORCELAIN.report;
    assert_eq!(report.schema_version, 2);
    assert_eq!(report.id, "porcelain");
    assert_eq!(PORCELAIN.name, "Porcelain");
    assert_eq!(report.version.as_deref(), Some("1.0.1"));
    assert!(report.extends.is_none());
    assert_eq!(report.default_variant, "daylight");
    assert_eq!(report.variants, ["dark", "daylight"]);
    for (id, appearance, order) in [
        ("daylight", Appearance::Light, WALLPAPERS),
        (
            "dark",
            Appearance::Dark,
            ["inlay", "sunlit-clay", "paper-skiff", "slip", "steep"],
        ),
    ] {
        let variant = &PORCELAIN.variants[id];
        assert_eq!(variant.appearance, appearance);
        assert_eq!(variant.wallpapers, order);
        assert_eq!(variant.default_wallpaper.as_deref(), Some(order[0]));
    }
}

#[test]
fn both_palettes_pass_the_shared_scene_checks_with_dedicated_focus_ink() {
    assert!(PORCELAIN.report.warnings.is_empty(), "{:?}", PORCELAIN.report.warnings);
    for (id, variant) in &PORCELAIN.variants {
        let colors = &variant.colors;
        assert_ne!(colors.focus, colors.accent);
        let (r, g, b) = rgb_components(colors.success);
        assert!(g > r && r > b, "{id} · use leaf green for success");
        let (r, g, b) = rgb_components(colors.accent);
        assert!(r < g && r < b, "{id} · keep the teal action distinct");
        let pairs = review::checks(colors);
        assert_eq!(pairs.len(), 76, "{id} · incomplete review");
        for pair in pairs {
            assert!(pair.passes(), "{id} · {pair}");
        }
    }
}

fn check_rights(attribution: &Attribution) {
    assert_eq!(attribution.author.as_deref(), Some("CrowbarOS contributors"));
    assert_eq!(attribution.license.as_deref(), Some("MIT"));
    assert!(attribution.credits.is_some());
}

#[test]
fn all_five_credited_webps_survive_a_standalone_export() {
    assert!(PORCELAIN.report.export_restrictions.is_empty());
    assert_eq!(PORCELAIN.wallpapers.len(), WALLPAPERS.len());
    check_rights(&PORCELAIN.attribution);
    let flat = PORCELAIN.flatten(&WALLPAPERS).unwrap();
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("theme.json"), flat.manifest.to_string()).unwrap();
    let art = dir.path().join("wallpapers");
    fs::create_dir(&art).unwrap();
    for (file, bytes) in flat.wallpapers {
        fs::write(art.join(file), bytes).unwrap();
    }
    let copy = resolve_bundle(dir.path(), &LocalCatalog::new()).unwrap();
    assert_eq!(copy.report, PORCELAIN.report);
    assert_eq!(copy.variants, PORCELAIN.variants);
    check_rights(&copy.attribution);
    assert_eq!(copy.attribution.credits, PORCELAIN.attribution.credits);
    for id in WALLPAPERS {
        let original = &PORCELAIN.wallpapers[id];
        let exported = &copy.wallpapers[id];
        check_rights(&original.attribution);
        check_rights(&exported.attribution);
        assert_eq!(exported.attribution.credits, original.attribution.credits);
        assert_eq!(exported.file, format!("{id}.webp"));
        assert!(exported.bytes == original.bytes, "{id} · artwork differs");
        let reader = ImageReader::new(Cursor::new(&exported.bytes))
            .with_guessed_format()
            .unwrap();
        assert_eq!(reader.format(), Some(ImageFormat::WebP));
        assert_eq!(reader.into_dimensions().unwrap(), (2560, 1440));
    }
}

#[test]
fn a_palette_only_export_opens_without_a_wallpapers_directory() {
    let flat = PORCELAIN.flatten(&[]).unwrap();
    assert!(flat.wallpapers.is_empty());
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("theme.json"), flat.manifest.to_string()).unwrap();
    let copy = resolve_bundle(dir.path(), &LocalCatalog::new()).unwrap();
    assert_eq!(copy.report, PORCELAIN.report);
    for (id, variant) in &copy.variants {
        assert_eq!(variant.colors, PORCELAIN.variants[id].colors);
        assert!(variant.wallpapers.is_empty());
        assert!(variant.default_wallpaper.is_none());
    }
}
