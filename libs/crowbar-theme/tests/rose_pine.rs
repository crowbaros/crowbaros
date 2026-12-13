// SPDX-License-Identifier: MIT
#![cfg(feature = "validation")]

use crowbar_theme::{
    Appearance, contrast_ratio, hex, mix, parse_hex, review, rgb_components,
    validation::{LocalCatalog, ResolvedBundle, resolve_bundle},
};
use image::{ImageFormat, ImageReader};
use serde_json::Value;
use std::{fs, io::Cursor, path::Path, sync::LazyLock};

const ART: [&str; 2] = ["alpine-nocturne", "first-bloom"];
const NOTICES: &str = include_str!("../collection/rose-pine/NOTICES");
const UPSTREAM: &str = include_str!("../collection/rose-pine/source/upstream.json");
static FAMILY: LazyLock<ResolvedBundle> = LazyLock::new(|| {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("collection/rose-pine");
    resolve_bundle(&path, &LocalCatalog::new()).unwrap_or_else(|error| panic!("Invalid Rosé Pine bundle · {error}"))
});

#[test]
fn rose_pine_resolves_the_three_authored_variants_offline() {
    let report = &FAMILY.report;
    assert_eq!(report.schema_version, 2);
    assert_eq!(report.id, "rose-pine");
    assert_eq!(FAMILY.name, "Rosé Pine");
    assert_eq!(report.version.as_deref(), Some("1.0.0"));
    assert!(report.extends.is_none());
    assert_eq!(report.default_variant, "main");
    assert_eq!(report.variants, ["dawn", "main", "moon"]);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);

    let reference: Value = serde_json::from_str(UPSTREAM).unwrap();
    for (key, label, appearance, order) in [
        ("main", "Rosé Pine", Appearance::Dark, ART),
        ("moon", "Rosé Pine Moon", Appearance::Dark, ART),
        ("dawn", "Rosé Pine Dawn", Appearance::Light, [ART[1], ART[0]]),
    ] {
        let variant = &FAMILY.variants[key];
        assert_eq!(variant.appearance, appearance);
        assert_eq!(variant.wallpapers, order);
        assert_eq!(variant.default_wallpaper.as_deref(), Some(order[0]));

        let source = &reference[key];
        assert_eq!(source["name"], label);
        let authored = &source["colors"];
        assert_eq!(authored.as_object().unwrap().len(), 15);
        assert_eq!(source["alpha"].as_object().unwrap().len(), 3);
        let c = &variant.colors;
        assert_eq!(authored["base"], hex(c.canvas));
        assert_eq!(authored["surface"], hex(c.surface));
        assert_eq!(authored["overlay"], hex(c.surface_elevated));
        assert_eq!(
            authored["text"],
            hex(if appearance.is_dark() { c.text } else { c.muted })
        );
        let ansi = source["ansi"].as_array().unwrap();
        assert_eq!(ansi.len(), 16);
        for (i, ink) in ansi.iter().enumerate() {
            let original = parse_hex(ink.as_str().unwrap()).unwrap();
            assert_eq!(
                c.ansi[i] == original,
                contrast_ratio(original, c.canvas) >= 4.5,
                "{label} · ANSI {i}"
            );
        }
    }
}

#[test]
fn keywords_use_the_cool_ink_and_plain_text_keeps_its_violet_cast() {
    let source: Value = serde_json::from_str(UPSTREAM).unwrap();
    for (id, variant) in &FAMILY.variants {
        let c = &variant.colors;
        let keyword = review::Syntax::Keyword.ink(c).1;
        let plain = review::Syntax::Plain.ink(c).1;
        let (red, green, _) = rgb_components(keyword);
        let (plain_red, plain_green, _) = rgb_components(plain);
        assert!(
            green > red && plain_green < plain_red,
            "{id} · {} and {}",
            hex(keyword),
            hex(plain)
        );
        let expected = if variant.appearance.is_dark() {
            parse_hex(source[id]["ansi"][10].as_str().unwrap()).unwrap()
        } else {
            mix(
                parse_hex(source[id]["colors"]["pine"].as_str().unwrap()).unwrap(),
                0,
                0.45,
            )
        };
        assert_eq!(keyword, expected, "{id}");
    }
}

#[test]
fn muted_text_and_selected_rows_stay_distinct_on_every_surface() {
    for (id, variant) in &FAMILY.variants {
        let c = &variant.colors;
        let pairs = review::checks(c);
        assert_eq!(pairs.len(), 76);
        for pair in pairs {
            assert!(pair.passes(), "{id} · {pair}");
        }
        assert_ne!(c.muted, c.text);
        assert_ne!(c.focus, c.accent);
        let surfaces = [c.canvas, c.surface, c.surface_elevated];
        for ground in surfaces {
            let fill = review::selection(c, ground);
            assert!(contrast_ratio(fill, ground) >= 1.25, "{id} · fill on #{ground:06x}");
            for surface in surfaces {
                assert!(
                    contrast_ratio(fill, surface) >= 1.10,
                    "{id} · #{fill:06x} against #{surface:06x}"
                );
            }
            for ink in [c.text, c.muted, c.focus, c.danger, c.warning, c.success] {
                assert!(contrast_ratio(ink, fill) >= 4.5, "{id} · #{ink:06x} on #{fill:06x}");
            }
        }
    }
}

#[test]
fn both_prints_flatten_with_credits_and_the_bundle_carries_all_three_mit_notices() {
    let mit = include_str!("../../../LICENSE");
    for owner in ["mvllow", "Rosé Pine", "2026 CrowbarOS contributors"] {
        assert!(NOTICES.contains(&mit.replace("2026 CrowbarOS contributors", owner)));
    }
    assert!(FAMILY.report.export_restrictions.is_empty());
    assert_eq!(FAMILY.attribution.author.as_deref(), Some("Rosé Pine"));
    assert_eq!(FAMILY.attribution.license.as_deref(), Some("MIT"));
    let credits = FAMILY.attribution.credits.as_ref().unwrap();
    for credit in ["mvllow", "Rosé Pine", "CrowbarOS contributors", "NOTICES"] {
        assert!(credits.contains(credit));
    }

    let flat = FAMILY.flatten(&ART).unwrap();
    assert_eq!(
        flat.manifest,
        serde_json::from_str::<Value>(include_str!("../collection/rose-pine/theme.json")).unwrap()
    );
    assert_eq!(flat.wallpapers.len(), ART.len());
    for (id, title) in ART.into_iter().zip(["Alpine Nocturne", "First Bloom"]) {
        let art = &FAMILY.wallpapers[id];
        assert_eq!(art.attribution.author.as_deref(), Some("CrowbarOS contributors"));
        assert_eq!(art.attribution.license.as_deref(), Some("MIT"));
        let credit = art.attribution.credits.as_ref().unwrap();
        assert!(credit.contains(title) && credit.contains("NOTICES"));
        assert_eq!(art.file, format!("{id}.webp"));
        let bytes = flat.wallpapers[&art.file];
        assert!(bytes == art.bytes, "{id} · export changed the print");
        let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().unwrap();
        assert_eq!(reader.format(), Some(ImageFormat::WebP));
        assert_eq!(reader.into_dimensions().unwrap(), (2560, 1440));
    }
}

#[test]
fn each_palette_opens_alone_without_a_wallpaper_directory() {
    let flat = FAMILY.flatten(&[]).unwrap();
    assert!(flat.wallpapers.is_empty());
    let reference: Value = serde_json::from_str(UPSTREAM).unwrap();
    for (id, original) in &FAMILY.variants {
        let mut manifest = flat.manifest.clone();
        manifest["variants"].as_object_mut().unwrap().retain(|key, _| key == id);
        manifest["default_variant"] = id.as_str().into();
        manifest["id"] = format!("rose-pine-{id}").into();
        manifest["name"] = reference[id]["name"].clone();
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("theme.json"), manifest.to_string()).unwrap();
        fs::write(dir.path().join("NOTICES"), NOTICES).unwrap();
        let copy = resolve_bundle(dir.path(), &LocalCatalog::new()).unwrap();
        assert_eq!(copy.name, reference[id]["name"]);
        assert!(copy.report.warnings.is_empty());
        assert!(copy.report.export_restrictions.is_empty());
        assert_eq!(copy.attribution.credits, FAMILY.attribution.credits);
        let bare = &copy.variants[id];
        assert_eq!(bare.appearance, original.appearance);
        assert_eq!(bare.colors, original.colors);
        assert!(bare.wallpapers.is_empty());
        assert!(bare.default_wallpaper.is_none());
    }
}
