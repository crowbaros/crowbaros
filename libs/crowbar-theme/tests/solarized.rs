// SPDX-License-Identifier: MIT
#![cfg(feature = "validation")]

use crowbar_theme::{
    ActiveTheme, Appearance, contrast_ratio, hex, parse_hex, relative_luminance, render_foot_ini,
    review::{self, Syntax},
    rgb_to_hsl, slugify,
    validation::{LocalCatalog, ResolvedBundle, resolve_bundle},
};
use image::{ImageFormat, ImageReader};
use serde_json::Value;
use std::{fs, io::Cursor, path::Path, sync::LazyLock};

const ART: [&str; 2] = ["totality", "photosphere"];
const NOTICES: &str = include_str!("../collection/solarized/NOTICES");
static SOURCE: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../collection/solarized/source/solarized.json"))
        .unwrap_or_else(|error| panic!("Invalid Solarized source palette · {error}"))
});
static FAMILY: LazyLock<ResolvedBundle> = LazyLock::new(|| {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("collection/solarized");
    resolve_bundle(&path, &LocalCatalog::new()).unwrap_or_else(|error| panic!("Invalid Solarized family · {error}"))
});

#[test]
fn both_authored_tones_resolve_offline_with_their_original_background_pairs() {
    let report = &FAMILY.report;
    assert_eq!(report.schema_version, 2);
    assert_eq!(report.id, "solarized");
    assert_eq!(FAMILY.name, "Solarized");
    assert_eq!(report.version.as_deref(), Some("1.0.0"));
    assert!(report.extends.is_none());
    assert_eq!(report.default_variant, "dark");
    assert_eq!(report.variants, ["dark", "light"]);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    let swatches = SOURCE["ansi"].as_array().unwrap();
    for (id, tone, order) in [
        ("dark", Appearance::Dark, ART),
        ("light", Appearance::Light, [ART[1], ART[0]]),
    ] {
        let original = &SOURCE["variants"][id];
        let variant = &FAMILY.variants[id];
        assert_eq!(variant.appearance, tone);
        let name = format!("{} {}", FAMILY.name, tone.label());
        assert_eq!(original["name"], name);
        assert_eq!(slugify(&name), format!("{}-{id}", report.id));
        assert_eq!(variant.wallpapers, order);
        assert_eq!(variant.default_wallpaper.as_deref(), Some(order[0]));
        for (role, color) in [
            ("background", variant.colors.canvas),
            ("highlight", variant.colors.surface),
        ] {
            let swatch = swatches.iter().find(|s| s["name"] == original[role]).unwrap();
            assert_eq!(swatch["srgb"], hex(color));
        }
    }
}

#[test]
fn terminal_inks_keep_the_eight_hues_and_the_order_of_the_eight_neutrals() {
    let swatches = SOURCE["ansi"].as_array().unwrap();
    let names = swatches.iter().map(|s| s["name"].as_str().unwrap()).collect::<Vec<_>>();
    assert_eq!(
        names,
        [
            "base02", "red", "green", "yellow", "blue", "magenta", "cyan", "base2", "base03", "orange", "base01",
            "base00", "base0", "violet", "base1", "base3"
        ]
    );
    for (id, variant) in &FAMILY.variants {
        let colors = &variant.colors;
        let foot = render_foot_ini(&ActiveTheme {
            theme_id: format!("solarized-{id}"),
            appearance: variant.appearance,
            colors: colors.clone(),
            ..ActiveTheme::fallback()
        });
        assert!(foot.contains(&format!("initial-color-theme={id}\n")));
        for (slot, (&ink, swatch)) in colors.ansi.iter().zip(swatches).enumerate() {
            let group = if slot < 8 { "regular" } else { "bright" };
            assert!(foot.contains(&format!("{group}{}={ink:06x}\n", slot % 8)));
            if !names[slot].starts_with("base") {
                let authored = parse_hex(swatch["srgb"].as_str().unwrap()).unwrap();
                let delta = (rgb_to_hsl(ink).0 - rgb_to_hsl(authored).0).abs();
                assert!(delta < 0.5, "{id} slot {slot} shifted by {delta} degrees");
                if contrast_ratio(authored, colors.canvas) >= 4.5 {
                    assert_eq!(ink, authored, "{id} slot {slot}");
                }
            }
        }
        let neutrals = [8, 0, 10, 11, 12, 14, 7, 15].map(|i| relative_luminance(colors.ansi[i]));
        assert!(neutrals.windows(2).all(|pair| pair[0] < pair[1]), "{id}");
    }
}

#[test]
fn both_variants_pass_the_review_and_keep_selected_status_and_code_readable() {
    for (id, variant) in &FAMILY.variants {
        let c = &variant.colors;
        let pairs = review::checks(c);
        assert_eq!(pairs.len(), 76);
        for pair in pairs {
            assert!(pair.passes(), "{id} · {pair}");
        }
        assert_ne!(c.focus, c.accent);
        for (a, b) in [(c.danger, c.warning), (c.warning, c.success), (c.success, c.danger)] {
            let delta = (rgb_to_hsl(a).0 - rgb_to_hsl(b).0).abs();
            assert!(delta.min(360.0 - delta) >= 40.0, "{id} · {} and {}", hex(a), hex(b));
        }
        let [_, motion, effects, blur, contrast] = review::overlays(c);
        assert!(motion.instant && effects.instant && contrast.instant);
        for fallback in [effects, blur, contrast] {
            assert!(fallback.opaque);
            assert_eq!(fallback.on_light.background, fallback.on_dark.background);
        }
        for ground in [c.canvas, c.surface, c.surface_elevated] {
            let selected = review::selection(c, ground);
            assert!(
                contrast_ratio(c.danger, selected) >= 4.5,
                "{id} · danger on {}",
                hex(selected)
            );
            for token in [
                Syntax::Plain,
                Syntax::Comment,
                Syntax::Keyword,
                Syntax::Literal,
                Syntax::Number,
                Syntax::Punctuation,
            ] {
                let (name, ink) = token.ink(c);
                assert!(
                    contrast_ratio(ink, selected) >= 4.5,
                    "{id} · {name} on {}",
                    hex(selected)
                );
            }
        }
    }
}

#[test]
fn a_flat_draft_preserves_the_credits_and_the_exact_webps() {
    let family = &*FAMILY;
    assert!(family.report.export_restrictions.is_empty());
    assert_eq!(SOURCE["release"], "v1.0.0beta2");
    assert_eq!(SOURCE["author"], "Ethan Schoonover");
    assert_eq!(SOURCE["license"], "MIT");
    assert_eq!(family.attribution.author.as_deref(), SOURCE["author"].as_str());
    assert!(NOTICES.contains("Copyright (c) 2011 Ethan Schoonover"));
    assert_eq!(
        NOTICES.matches("Permission is hereby granted, free of charge").count(),
        2
    );
    assert!(NOTICES.ends_with(include_str!("../../../LICENSE")));
    let credits = family.attribution.credits.as_deref().unwrap();
    assert!(credits.contains(SOURCE["release"].as_str().unwrap()));
    for credit in std::iter::once(&family.attribution).chain(family.wallpapers.values().map(|art| &art.attribution)) {
        assert_eq!(credit.license.as_deref(), Some("MIT"));
        assert!(credit.credits.as_deref().unwrap().contains("Include NOTICES"));
    }
    let draft = family.flatten(&ART).unwrap();
    let original: Value = serde_json::from_str(include_str!("../collection/solarized/theme.json")).unwrap();
    assert_eq!(draft.manifest, original);
    assert_eq!(draft.wallpapers.len(), ART.len());
    for id in ART {
        let art = &family.wallpapers[id];
        assert_eq!(art.attribution.author.as_deref(), Some("CrowbarOS contributors"));
        assert_eq!(art.file, format!("{id}.webp"));
        assert!(art.bytes == draft.wallpapers[&art.file]);
        let reader = ImageReader::new(Cursor::new(&art.bytes)).with_guessed_format().unwrap();
        assert_eq!(reader.format(), Some(ImageFormat::WebP));
        assert_eq!(reader.into_dimensions().unwrap(), (2560, 1440));
    }
}

#[test]
fn either_variant_can_stand_alone_with_its_own_image_or_just_the_canvas() {
    for (id, variant) in &FAMILY.variants {
        let default = [variant.wallpapers[0].as_str()];
        for allowed in [default.as_slice(), &[]] {
            let mut draft = FAMILY.flatten(allowed).unwrap();
            draft.manifest["default_variant"] = Value::String(id.clone());
            draft.manifest["variants"]
                .as_object_mut()
                .unwrap()
                .retain(|key, _| key == id);
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path();
            fs::write(path.join("theme.json"), draft.manifest.to_string()).unwrap();
            fs::write(path.join("NOTICES"), NOTICES).unwrap();
            if !draft.wallpapers.is_empty() {
                fs::create_dir(path.join("wallpapers")).unwrap();
                for (file, bytes) in draft.wallpapers {
                    fs::write(path.join("wallpapers").join(file), bytes).unwrap();
                }
            }
            let copy = resolve_bundle(path, &LocalCatalog::new()).unwrap();
            assert!(copy.report.warnings.is_empty() && copy.report.export_restrictions.is_empty());
            assert_eq!(copy.attribution.credits, FAMILY.attribution.credits);
            assert_eq!(copy.variants.len(), 1);
            assert_eq!(copy.variants[id].colors, variant.colors);
            assert_eq!(copy.variants[id].appearance, variant.appearance);
            assert_eq!(copy.variants[id].wallpapers, allowed);
            assert_eq!(copy.variants[id].default_wallpaper.as_deref(), allowed.first().copied());
            assert_eq!(copy.wallpapers.len(), allowed.len());
        }
    }
}
