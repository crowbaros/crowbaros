// SPDX-License-Identifier: MIT
#![cfg(feature = "validation")]

use crowbar_theme::{
    Appearance, review,
    validation::{Attribution, LocalCatalog, ResolvedBundle, ValidationError, resolve_bundle},
};
use std::{error::Error, fs, io::Cursor, path::Path, sync::LazyLock};

const DARK: [&str; 5] = ["soundings", "first-light", "pressure", "drift", "frostline"];
const DAYLIGHT: [&str; 5] = ["first-light", "drift", "pressure", "soundings", "frostline"];

static GLACIER: LazyLock<Result<ResolvedBundle, ValidationError>> = LazyLock::new(|| {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("collection/glacier");
    resolve_bundle(&path, &LocalCatalog::new())
});

#[test]
fn glacier_resolves_offline_with_a_distinct_starting_image_in_each_tone() {
    let family = GLACIER.as_ref().unwrap();
    let report = &family.report;
    assert_eq!(report.schema_version, 2);
    assert_eq!(report.id, "glacier");
    assert_eq!(family.name, "Glacier");
    assert_eq!(report.version.as_deref(), Some("1.0.0"));
    assert_eq!(report.default_variant, "dark");
    assert_eq!(report.variants, ["dark", "daylight"]);
    assert!(report.extends.is_none());
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    for (id, tone, order) in [
        ("dark", Appearance::Dark, DARK),
        ("daylight", Appearance::Light, DAYLIGHT),
    ] {
        let variant = &family.variants[id];
        assert_eq!(variant.appearance, tone);
        assert_eq!(variant.wallpapers, order);
        assert_eq!(variant.default_wallpaper.as_deref(), Some(order[0]));
    }
}

#[test]
fn both_palettes_pass_every_shared_scene_check() {
    let family = GLACIER.as_ref().unwrap();
    for (id, variant) in &family.variants {
        let pairs = review::checks(&variant.colors);
        assert_eq!(pairs.len(), 76);
        for pair in pairs {
            assert!(pair.passes(), "{id} {pair}");
        }
        assert_ne!(variant.colors.focus, variant.colors.accent);
        let [_, _, reduced_effects, missing_blur, _] = review::overlays(&variant.colors);
        for fallback in [reduced_effects, missing_blur] {
            assert!(fallback.opaque, "{id} {}", fallback.name);
            assert_eq!(fallback.on_light.background, fallback.on_dark.background);
        }
    }
}

fn check_rights(credit: &Attribution) {
    assert_eq!(credit.author.as_deref(), Some("CrowbarOS contributors"));
    assert_eq!(credit.license.as_deref(), Some("MIT"));
    assert!(credit.credits.is_some());
}

fn flat_copy(family: &ResolvedBundle, included: &[&str]) -> Result<ResolvedBundle, Box<dyn Error>> {
    let draft = family.flatten(included)?;
    let folder = tempfile::tempdir()?;
    let wallpapers = folder.path().join("wallpapers");
    if !draft.wallpapers.is_empty() {
        fs::create_dir(&wallpapers)?;
    }
    fs::write(folder.path().join("theme.json"), draft.manifest.to_string())?;
    for (file, bytes) in draft.wallpapers {
        fs::write(wallpapers.join(file), bytes)?;
    }
    Ok(resolve_bundle(folder.path(), &LocalCatalog::new())?)
}

#[test]
fn both_variants_work_with_their_solid_canvas_alone() {
    let family = GLACIER.as_ref().unwrap();
    let copy = flat_copy(family, &[]).unwrap();
    assert!(copy.wallpapers.is_empty());
    for (id, original) in &family.variants {
        let variant = &copy.variants[id];
        assert_eq!(variant.colors, original.colors);
        assert_eq!(variant.appearance, original.appearance);
        assert!(variant.wallpapers.is_empty());
        assert!(variant.default_wallpaper.is_none());
    }
}

#[test]
fn a_flat_copy_keeps_the_palettes_credits_and_all_five_original_webps() {
    let family = GLACIER.as_ref().unwrap();
    assert!(family.report.export_restrictions.is_empty());
    check_rights(&family.attribution);
    assert_eq!(family.wallpapers.len(), DARK.len());
    let copy = flat_copy(family, &DARK).unwrap();
    assert_eq!(copy.report, family.report);
    assert_eq!(copy.variants, family.variants);
    assert_eq!(copy.attribution.credits, family.attribution.credits);
    check_rights(&copy.attribution);
    for id in DARK {
        let art = &copy.wallpapers[id];
        check_rights(&art.attribution);
        assert_eq!(art.attribution.credits, family.wallpapers[id].attribution.credits);
        assert_eq!(art.file, format!("{id}.webp"));
        assert!(art.bytes == family.wallpapers[id].bytes, "{id}");
        let reader = image::ImageReader::new(Cursor::new(&art.bytes))
            .with_guessed_format()
            .unwrap();
        assert_eq!(reader.format(), Some(image::ImageFormat::WebP));
        assert_eq!(reader.into_dimensions().unwrap(), (2560, 1440));
    }
}
