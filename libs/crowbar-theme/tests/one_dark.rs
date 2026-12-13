// SPDX-License-Identifier: MIT
#![cfg(feature = "validation")]

use crowbar_theme::{
    Appearance, contrast_ratio, hex, hsl_to_rgb, parse_hex,
    review::{self, Syntax},
    validation::{LocalCatalog, ResolvedBundle, ValidationError, resolve_bundle},
};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::BTreeMap, fs, io::Cursor, path::Path, sync::LazyLock};

const ART: [&str; 2] = ["nightside", "dayside"];
const NOTICES: &str = include_str!("../collection/one-dark/LICENSES.txt");

static FAMILY: LazyLock<Result<ResolvedBundle, ValidationError>> = LazyLock::new(|| {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("collection/one-dark");
    resolve_bundle(&root, &LocalCatalog::new())
});

#[derive(Deserialize)]
struct Source {
    name: String,
    swatches: BTreeMap<String, (f64, f64, f64, String)>,
}

#[derive(Deserialize)]
struct Role(String, Option<f64>, Option<f64>);

#[derive(Deserialize)]
struct Mapping {
    roles: BTreeMap<String, Role>,
    ansi: [Role; 16],
}

#[derive(Deserialize)]
struct Reference {
    atom: BTreeMap<String, Source>,
    crowbaros: Mapping,
}

#[test]
fn both_standalone_variants_follow_the_recorded_atom_swatches_and_lightness_changes() {
    let family = FAMILY.as_ref().unwrap();
    let reference: Reference =
        serde_json::from_str(include_str!("../collection/one-dark/source/palette.json")).unwrap();
    let report = &family.report;
    assert_eq!(report.schema_version, 2);
    assert_eq!(report.id, "one-dark");
    assert_eq!(family.name, "One Dark");
    assert_eq!(report.version.as_deref(), Some("1.0.0"));
    assert_eq!(report.default_variant, "dark");
    assert_eq!(report.variants, ["dark", "light"]);
    assert!(report.extends.is_none());
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);

    for (tone, order, canvas) in [
        (Appearance::Dark, ART, 0x282c34),
        (Appearance::Light, [ART[1], ART[0]], 0xfafafa),
    ] {
        let id = tone.as_str();
        let variant = &family.variants[id];
        assert_eq!(variant.appearance, tone);
        assert_eq!(variant.colors.canvas, canvas);
        assert_eq!(variant.wallpapers, order);
        assert_eq!(variant.default_wallpaper.as_deref(), Some(order[0]));
        let source = &reference.atom[id];
        assert_eq!(source.name, format!("One {} Syntax", tone.label()));
        assert_eq!(source.swatches.len(), 22);
        let mapped = |Role(name, dark, light): &Role| {
            let (h, s, _, ref rgb) = source.swatches[name];
            let lightness = if tone.is_dark() { dark } else { light };
            match lightness {
                Some(l) => hsl_to_rgb(h, s / 100.0, l / 100.0),
                None => parse_hex(rgb).unwrap(),
            }
        };
        let colors = serde_json::to_value(&variant.colors).unwrap();
        assert_eq!(reference.crowbaros.roles.len() + 1, colors.as_object().unwrap().len());
        for (name, role) in &reference.crowbaros.roles {
            assert_eq!(colors[name], hex(mapped(role)), "{id} {name}");
        }
        assert_eq!(variant.colors.ansi, reference.crowbaros.ansi.each_ref().map(mapped));
    }
}

#[test]
fn both_palettes_pass_review_and_keep_code_readable_on_selected_rows() {
    let family = FAMILY.as_ref().unwrap();
    for (id, variant) in &family.variants {
        let c = &variant.colors;
        let checks = review::checks(c);
        assert_eq!(checks.len(), 76);
        for pair in checks {
            assert!(pair.passes(), "{id} {pair}");
        }
        assert_ne!(c.focus, c.accent);
        for (token, ink) in [
            (Syntax::Plain, c.text),
            (Syntax::Comment, c.muted),
            (Syntax::Keyword, c.focus),
            (Syntax::Literal, c.success),
            (Syntax::Number, c.warning),
            (Syntax::Punctuation, c.muted),
        ] {
            assert_eq!(token.ink(c).1, ink);
            for ground in [c.canvas, c.surface, c.surface_elevated] {
                let ratio = contrast_ratio(ink, review::selection(c, ground));
                assert!(ratio >= 4.5, "{id} {token:?} on selected #{ground:06x} at {ratio}");
            }
        }
        for ground in [c.canvas, c.surface, c.surface_elevated] {
            let ratio = contrast_ratio(c.danger, review::selection(c, ground));
            assert!(ratio >= 4.5, "{id} danger on selected #{ground:06x} at {ratio}");
        }
        let [_, motion, effects, blur, contrast] = review::overlays(c);
        assert!(motion.instant && effects.instant && contrast.instant);
        for fallback in [effects, blur, contrast] {
            assert!(fallback.opaque);
            assert_eq!(fallback.on_light.background, fallback.on_dark.background);
        }
    }
}

#[test]
fn flat_copies_with_both_notices_reopen_offline_with_or_without_art() {
    let family = FAMILY.as_ref().unwrap();
    let original: Value = serde_json::from_str(include_str!("../collection/one-dark/theme.json")).unwrap();
    assert!(family.report.export_restrictions.is_empty());
    assert_eq!(
        family.attribution.author.as_deref(),
        Some("simurai and Atom contributors")
    );
    assert_eq!(family.attribution.license.as_deref(), Some("MIT"));
    assert!(original["credits"].as_str().unwrap().contains("LICENSES.txt"));
    assert!(NOTICES.contains("Copyright (c) 2016 GitHub Inc."));
    assert!(NOTICES.ends_with(include_str!("../../../LICENSE")));
    assert_eq!(NOTICES.matches("Permission is hereby granted").count(), 2);

    for allowed in [&ART[..], &[]] {
        let draft = family.flatten(allowed).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        fs::write(root.join("LICENSES.txt"), NOTICES).unwrap();
        fs::write(root.join("theme.json"), draft.manifest.to_string()).unwrap();
        if !allowed.is_empty() {
            assert_eq!(draft.manifest, original);
            fs::create_dir(root.join("wallpapers")).unwrap();
        }
        for (name, bytes) in draft.wallpapers {
            fs::write(root.join("wallpapers").join(name), bytes).unwrap();
        }
        let copy = resolve_bundle(root, &LocalCatalog::new()).unwrap();
        assert_eq!(copy.report, family.report);
        assert_eq!(copy.attribution.credits, family.attribution.credits);
        assert_eq!(copy.wallpapers.len(), allowed.len());
        for (id, variant) in &copy.variants {
            let source = &family.variants[id];
            if allowed.is_empty() {
                assert_eq!(variant.colors, source.colors);
                assert_eq!(variant.appearance, source.appearance);
                assert!(variant.wallpapers.is_empty());
                assert!(variant.default_wallpaper.is_none());
            } else {
                assert_eq!(variant, source);
            }
        }
        for &id in allowed {
            let art = &copy.wallpapers[id];
            assert_eq!(art.file, format!("{id}.webp"));
            assert_eq!(art.attribution.author.as_deref(), Some("CrowbarOS contributors"));
            assert_eq!(art.attribution.license.as_deref(), Some("MIT"));
            assert!(art.attribution.credits.as_ref().unwrap().contains("LICENSES.txt"));
            assert!(art.bytes == family.wallpapers[id].bytes, "{id}");
            let reader = image::ImageReader::new(Cursor::new(&art.bytes))
                .with_guessed_format()
                .unwrap();
            assert_eq!(reader.format(), Some(image::ImageFormat::WebP));
            assert_eq!(reader.into_dimensions().unwrap(), (2560, 1440));
        }
    }
}
