// SPDX-License-Identifier: MIT

#![cfg(feature = "validation")]

use crowbar_theme::{
    Appearance, ThemeColors, contrast_ratio, mix, parse_hex,
    review::{self, Status, Syntax},
    validation::{LocalCatalog, resolve_bundle},
};
use image::{ImageDecoder, codecs::webp::WebPDecoder};
use serde_json::Value;
use std::{fs, io::Cursor, path::Path};

const FAMILY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/collection/dracula");
const ART: [&str; 2] = ["moonrise", "first-bell"];

#[test]
fn both_dracula_variants_pass_desktop_review_offline() {
    let family = resolve_bundle(Path::new(FAMILY), &LocalCatalog::new()).unwrap();
    assert_eq!(family.name, "Dracula");
    let report = &family.report;
    assert_eq!(report.schema_version, 2);
    assert_eq!(report.id, "dracula");
    assert_eq!(report.version.as_deref(), Some("1.0.0"));
    assert_eq!(report.default_variant, "classic");
    assert_eq!(report.variants, ["alucard", "classic"]);
    assert!(report.extends.is_none());
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert!(report.export_restrictions.is_empty());

    let source: Value = serde_json::from_str(include_str!("../collection/dracula/source/swatches.json")).unwrap();
    for (key, tone, art) in [
        ("classic", Appearance::Dark, ART),
        ("alucard", Appearance::Light, ["first-bell", "moonrise"]),
    ] {
        let variant = &family.variants[key];
        assert_eq!(variant.appearance, tone);
        assert_eq!(variant.wallpapers, art);
        assert_eq!(variant.default_wallpaper.as_deref(), Some(art[0]));
        let colors = &variant.colors;
        check_mapping(&source[key], tone, colors).unwrap();
        assert_ne!(colors.accent, colors.focus);
        let checks = review::checks(colors);
        assert_eq!(checks.len(), 76);
        for pair in checks {
            assert!(pair.passes(), "{key} · {pair}");
        }
        for ground in [colors.canvas, colors.surface, colors.surface_elevated] {
            let selected = review::selection(colors, ground);
            let syntax = [
                Syntax::Plain,
                Syntax::Comment,
                Syntax::Keyword,
                Syntax::Literal,
                Syntax::Number,
                Syntax::Punctuation,
            ];
            let statuses = [Status::Danger, Status::Warning, Status::Success];
            for (role, ink) in syntax
                .map(|t| t.ink(colors))
                .into_iter()
                .chain(statuses.map(|s| s.ink(colors)))
            {
                let ratio = contrast_ratio(ink, selected);
                assert!(ratio >= 4.5, "{key} · {role} on selected #{ground:06x} · {ratio}");
            }
        }
    }
}

fn check_mapping(source: &Value, tone: Appearance, colors: &ThemeColors) -> Result<(), String> {
    let color = |v: &Value| parse_hex(v.as_str().ok_or("expected a source swatch")?);
    let base = |name: &str| color(&source["base"][name]);
    let ui = |name: &str| color(&source["uiElements"][name]);
    assert_eq!(source["base"].as_object().ok_or("expected a color table")?.len(), 11);
    assert_eq!(
        source["uiElements"].as_object().ok_or("expected a color table")?.len(),
        8
    );
    let ansi = source["ansi"]
        .as_array()
        .ok_or("expected ANSI colors")?
        .iter()
        .map(color)
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(ansi.len(), 16);
    assert_eq!(colors.canvas, base("Background")?);
    assert_eq!(colors.text, base("Foreground")?);
    assert_eq!(colors.accent, base("Purple")?);
    assert_eq!(colors.on_accent, colors.canvas);
    if tone.is_dark() {
        assert_eq!(source["name"], "Dracula Theme (Classic)");
        assert_eq!(source["oss"]["name"], "Dracula");
        assert_eq!(color(&source["oss"]["Current Line"])?, base("Selection")?);
        assert_eq!(colors.surface, ui("BackgroundColorDark")?);
        assert_eq!(colors.surface_elevated, ui("BackgroundColorLight")?);
        assert_eq!(colors.muted, mix(base("Comment")?, colors.text, 0.65));
        assert_eq!(colors.line, mix(base("Comment")?, colors.text, 0.12));
        assert_eq!(colors.focus, ansi[14]);
        assert_eq!(colors.danger, mix(base("Red")?, 0xffffff, 0.55));
        assert_eq!(colors.warning, base("Orange")?);
        assert_eq!(colors.success, base("Green")?);
    } else {
        assert_eq!(source["name"], "Dracula Theme (Alucard)");
        assert_eq!(source["oss"]["name"], "Alucard");
        assert_eq!(color(&source["oss"]["Current Line"])?, base("Comment")?);
        assert_eq!(colors.surface, ui("TabDropBackgroundColor")?);
        assert_eq!(colors.surface_elevated, mix(colors.canvas, 0xffffff, 0.75));
        assert_eq!(colors.muted, mix(base("Comment")?, colors.text, 0.20));
        assert_eq!(colors.line, mix(base("Comment")?, colors.canvas, 0.22));
        assert_eq!(colors.focus, mix(base("Cyan")?, 0, 0.45));
        assert_eq!(colors.danger, mix(base("Red")?, 0, 0.22));
        assert_eq!(colors.warning, mix(base("Yellow")?, 0, 0.22));
        assert_eq!(colors.success, mix(base("Green")?, 0, 0.10));
    }
    for (index, original) in ansi.into_iter().enumerate() {
        let mapped = match (tone, index) {
            (Appearance::Dark, 0) => mix(original, colors.text, 0.54),
            (Appearance::Dark, 8) => mix(original, colors.text, 0.40),
            (Appearance::Light, 0) => mix(original, colors.text, 0.80),
            (Appearance::Light, 9 | 10) => mix(original, 0, 0.08),
            (Appearance::Light, 11) => mix(original, colors.danger, 0.35),
            (Appearance::Light, 14) => mix(original, 0, 0.06),
            _ => original,
        };
        assert_eq!(original != mapped, contrast_ratio(original, colors.canvas) < 4.5);
        assert_eq!(colors.ansi[index], mapped, "{tone:?} · ANSI {index}");
    }
    Ok(())
}

#[test]
fn standalone_drafts_keep_credits_and_fall_back_to_the_canvas_without_art() {
    let catalog = LocalCatalog::new();
    let family = resolve_bundle(Path::new(FAMILY), &catalog).unwrap();
    let notices = include_str!("../collection/dracula/NOTICES.txt");
    let license = include_str!("../../../LICENSE");
    let terms = license.splitn(3, "\n\n").nth(2).unwrap();
    assert_eq!(notices.matches("Copyright (c) 2023 Dracula Theme").count(), 2);
    assert_eq!(notices.matches(terms).count(), 3);
    assert!(notices.contains(license));
    assert_eq!(
        family.attribution.author.as_deref(),
        Some("Zeno Rocha and Lucas de França")
    );
    assert_eq!(family.attribution.license.as_deref(), Some("MIT"));
    assert!(family.attribution.credits.as_ref().unwrap().contains("NOTICES.txt"));
    assert_eq!(family.wallpapers.len(), ART.len());
    let draft = family.flatten(&ART).unwrap();
    let manifest: Value = serde_json::from_str(include_str!("../collection/dracula/theme.json")).unwrap();
    assert_eq!(draft.manifest, manifest);
    assert_eq!(draft.wallpapers.len(), ART.len());
    for id in ART {
        let art = &family.wallpapers[id];
        assert_eq!(art.attribution.author.as_deref(), Some("CrowbarOS contributors"));
        assert_eq!(art.attribution.license.as_deref(), Some("MIT"));
        assert!(art.attribution.credits.as_ref().unwrap().contains("NOTICES.txt"));
        assert_eq!(art.file, format!("{id}.webp"));
        assert!(draft.wallpapers[&art.file] == art.bytes);
        let image = WebPDecoder::new(Cursor::new(&art.bytes)).unwrap();
        assert_eq!(image.dimensions(), (2560, 1440));
        assert!(!image.has_animation());
    }
    for (key, variant) in &family.variants {
        let mut bare = family.flatten(&[]).unwrap();
        assert!(bare.wallpapers.is_empty());
        bare.manifest["variants"]
            .as_object_mut()
            .unwrap()
            .retain(|name, _| name == key);
        bare.manifest["default_variant"] = key.clone().into();
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("theme.json"), bare.manifest.to_string()).unwrap();
        fs::write(folder.path().join("NOTICES.txt"), notices).unwrap();
        let copy = resolve_bundle(folder.path(), &catalog).unwrap();
        assert!(copy.report.warnings.is_empty());
        assert!(copy.report.export_restrictions.is_empty());
        assert_eq!(copy.attribution.credits, family.attribution.credits);
        assert_eq!(copy.variants[key].appearance, variant.appearance);
        assert_eq!(copy.variants[key].colors, variant.colors);
        assert!(copy.variants[key].wallpapers.is_empty());
        assert!(copy.variants[key].default_wallpaper.is_none());
    }
}
