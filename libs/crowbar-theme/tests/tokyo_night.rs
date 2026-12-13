// SPDX-License-Identifier: MIT
#![cfg(feature = "validation")]

use crowbar_theme::{
    Appearance, ThemeStore, builtin_theme, contrast_ratio, hex, mix, parse_hex,
    review::{self, Syntax},
    validation::{LocalCatalog, ResolvedBundle, ValidationError, resolve_bundle},
};
use image::{ImageFormat, ImageReader};
use serde_json::Value;
use std::{error::Error, fs, io::Cursor, path::Path, sync::LazyLock};

const FAMILY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/collection/tokyo-night");
const ART: [&str; 2] = ["last-local", "first-local"];
const NOTICES: [(&str, &str); 2] = [
    ("LICENSE-Enkia.txt", "Copyright (c) 2018-present Enkia"),
    ("LICENSE-CrowbarOS.txt", "Copyright (c) 2026 CrowbarOS contributors"),
];

static TOKYO: LazyLock<Result<ResolvedBundle, ValidationError>> =
    LazyLock::new(|| resolve_bundle(Path::new(FAMILY), &LocalCatalog::new()));

#[test]
fn legacy_selections_keep_the_shipped_palette_and_backgrounds() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../base/desktop/themes");
    let embedded = builtin_theme("tokyo-night").unwrap();
    let imported = resolve_bundle(&base.join("tokyo-night"), &LocalCatalog::new()).unwrap();
    assert_eq!(imported.report.id, embedded.id);
    assert_eq!(imported.report.default_variant, "dark");
    let dark = &imported.variants["dark"];
    assert_eq!(dark.colors, embedded.colors);
    assert_eq!(dark.colors.ansi[2], 0x9ece6a);
    assert_eq!(dark.wallpapers, ["signal-feather.png", "nightwatch.png"]);
    assert_eq!(dark.wallpapers, embedded.backgrounds);
    let temp = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(temp.path().to_owned(), base);
    for (choice, expected) in [(None, "signal-feather.png"), (Some("nightwatch.png"), "nightwatch.png")] {
        store.apply_theme("tokyo-night", choice, Some(false)).unwrap();
        let saved = store.load_active();
        assert_eq!(saved.theme_id, "tokyo-night");
        assert_eq!(saved.colors, embedded.colors);
        assert_eq!(saved.background.as_deref(), Some(expected));
    }
}

#[test]
fn the_three_authored_variants_resolve_offline_and_only_low_contrast_ansi_slots_change() {
    let family = TOKYO.as_ref().unwrap();
    let source: Value = serde_json::from_str(include_str!("../collection/tokyo-night/source/upstream.json")).unwrap();
    assert_eq!(source["commit"], "7c0f11eaef322f293621ca7befe462214b7ea468");
    assert_eq!(source["version"], "1.1.2");
    assert_eq!(source["author"], "Enkia");
    assert_eq!(source["license"], "MIT");
    let report = &family.report;
    assert_eq!(report.schema_version, 2);
    assert_eq!(report.id, "tokyo-night");
    assert_eq!(family.name, "Tokyo Night");
    assert_eq!(report.version.as_deref(), Some("1.0.0"));
    assert!(report.extends.is_none());
    assert_eq!(report.default_variant, "night");
    assert_eq!(report.variants, ["light", "night", "storm"]);
    for (id, name, tone, order) in [
        ("night", "Tokyo Night", Appearance::Dark, ART),
        ("storm", "Tokyo Night Storm", Appearance::Dark, ART),
        (
            "light",
            "Tokyo Night Light",
            Appearance::Light,
            ["first-local", "last-local"],
        ),
    ] {
        let variant = &family.variants[id];
        let upstream = &source["variants"][id];
        assert_eq!(upstream["name"], name);
        assert_eq!(variant.appearance, tone);
        assert_eq!(variant.wallpapers, order);
        assert_eq!(variant.default_wallpaper.as_deref(), Some(order[0]));
        let c = &variant.colors;
        let colors = &upstream["colors"];
        let tokens = &upstream["tokenColors"];
        assert_eq!(hex(c.canvas), colors["editor.background"]);
        if tone.is_dark() {
            assert_eq!(hex(c.text), tokens["Variables"]);
            assert_eq!(hex(c.muted), colors["editor.foreground"]);
            assert_eq!(hex(c.focus), tokens["Regular Expressions"]);
            assert_eq!(hex(c.warning), tokens["Number, Boolean, Undefined, Null"]);
            if id == "night" {
                assert_eq!(hex(c.surface), colors["editor.lineHighlightBackground"]);
                assert_eq!(hex(c.surface_elevated), colors["toolbar.activeBackground"]);
                assert_eq!(hex(c.line), colors["editorInlayHint.foreground"]);
                assert_eq!(hex(c.on_accent), colors["sideBar.background"]);
            } else {
                assert_eq!(hex(c.surface), colors["input.background"]);
                assert_eq!(hex(c.surface_elevated), colors["sideBar.background"]);
                assert_eq!(hex(c.line), tokens["Comment Doc"]);
                assert_eq!(hex(c.on_accent), colors["input.background"]);
            }
        } else {
            assert_eq!(hex(c.surface), colors["charts.lines"]);
            assert_eq!(hex(c.surface_elevated), colors["button.foreground"]);
            assert_eq!(hex(c.text), colors["editor.foreground"]);
            assert_eq!(hex(c.muted), tokens["Plain Punctuation"]);
            assert_eq!(hex(c.line), colors["activityBar.inactiveForeground"]);
            assert_eq!(hex(c.on_accent), colors["button.foreground"]);
            assert_eq!(hex(c.focus), upstream["tokenColorCustomizations.property.readonly"]);
            assert_eq!(hex(c.warning), upstream["semanticTokenColors.parameter"]);
        }
        assert_eq!(hex(c.success), tokens["String, Symbols"]);
        assert_eq!(c.accent, c.ansi[4]);
        if tone.is_dark() {
            let tint = if id == "night" { 0.15 } else { 0.25 };
            assert_eq!(c.danger, mix(c.ansi[1], 0xffffff, tint));
        } else {
            assert_eq!(c.danger, 0x85353e);
            assert!(
                upstream["otherSwatches"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|color| *color == hex(c.danger))
            );
        }
        let ansi = upstream["terminal.ansi"].as_array().unwrap();
        assert_eq!(ansi.len(), c.ansi.len());
        for (slot, ink) in c.ansi.iter().enumerate() {
            let authored = parse_hex(ansi[slot].as_str().unwrap()).unwrap();
            if contrast_ratio(authored, c.canvas) >= 4.5 {
                assert_eq!(*ink, authored, "{id} ANSI {slot}");
                continue;
            }
            let replacement = match (id, slot) {
                ("night", 0 | 8) => "textPreformat.foreground",
                ("storm", 0 | 8) => "debugTokenExpression.value",
                ("night" | "storm", 7) => "editor.foreground",
                ("light", 7 | 15) => "editorInlayHint.foreground",
                _ => panic!("Unexpected low contrast in {id} ANSI {slot}"),
            };
            assert_eq!(hex(*ink), colors[replacement]);
        }
    }
}

#[test]
fn destructive_actions_stay_readable_on_focus_hover_and_selected_rows() {
    for (id, variant) in &TOKYO.as_ref().unwrap().variants {
        let c = &variant.colors;
        let hover = if variant.appearance.is_dark() {
            0.10_f32
        } else {
            0.07_f32
        };
        for ground in [
            mix(c.canvas, c.danger, f64::from(0.14_f32)),
            mix(c.surface_elevated, c.text, f64::from(hover)),
            review::selection(c, c.canvas),
            review::selection(c, c.surface),
            review::selection(c, c.surface_elevated),
        ] {
            let ratio = contrast_ratio(c.danger, ground);
            assert!(ratio >= 4.5, "{id} · danger on #{ground:06x} · {ratio}");
        }
    }
}

#[test]
fn syntax_focus_and_terminal_text_pass_the_shared_review_in_each_tone() {
    let family = TOKYO.as_ref().unwrap();
    assert!(family.report.warnings.is_empty(), "{:?}", family.report.warnings);
    for (id, variant) in &family.variants {
        let c = &variant.colors;
        assert_ne!(c.accent, c.focus);
        let pairs = review::checks(c);
        assert_eq!(pairs.len(), 76);
        for pair in pairs {
            assert!(pair.passes(), "{id} · {pair}");
        }
        for ground in [c.canvas, c.surface, c.surface_elevated] {
            let row = review::selection(c, ground);
            for token in [
                Syntax::Plain,
                Syntax::Comment,
                Syntax::Keyword,
                Syntax::Literal,
                Syntax::Number,
                Syntax::Punctuation,
            ] {
                let (role, ink) = token.ink(c);
                let ratio = contrast_ratio(ink, row);
                assert!(ratio >= 4.5, "{id} · {role} on selected #{ground:06x} · {ratio}");
            }
        }
        let [_, motion, effects, blur, high] = review::overlays(c);
        assert!(motion.instant && effects.instant && high.instant);
        for fallback in [effects, blur, high] {
            assert!(fallback.opaque);
            assert_eq!(fallback.on_dark.background, fallback.on_light.background);
        }
    }
}

fn standalone(family: &ResolvedBundle, included: &[&str]) -> Result<ResolvedBundle, Box<dyn Error>> {
    let draft = family.flatten(included)?;
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    fs::write(root.join("theme.json"), draft.manifest.to_string())?;
    for (notice, copyright) in NOTICES {
        let text = fs::read_to_string(Path::new(FAMILY).join(notice))?;
        assert!(text.contains(copyright));
        assert!(text.contains("Permission is hereby granted"));
        assert!(text.contains("THE SOFTWARE IS PROVIDED"));
        fs::write(root.join(notice), text)?;
    }
    if !draft.wallpapers.is_empty() {
        fs::create_dir(root.join("wallpapers"))?;
        for (file, bytes) in draft.wallpapers {
            fs::write(root.join("wallpapers").join(file), bytes)?;
        }
    }
    let copy = resolve_bundle(root, &LocalCatalog::new())?;
    assert_eq!(copy.report, family.report);
    assert_eq!(copy.attribution.license.as_deref(), Some("MIT"));
    assert_eq!(copy.attribution.author.as_deref(), Some("Enkia and CrowbarOS"));
    assert_eq!(copy.attribution.credits, family.attribution.credits);
    let credits = copy.attribution.credits.as_deref().ok_or("missing design credits")?;
    assert!(NOTICES.iter().all(|(name, _)| credits.contains(name)));
    Ok(copy)
}

#[test]
fn both_original_webps_can_travel_with_credits_and_the_two_mit_notices() {
    let family = TOKYO.as_ref().unwrap();
    assert!(family.report.export_restrictions.is_empty());
    assert_eq!(family.wallpapers.len(), ART.len());
    let copy = standalone(family, &ART).unwrap();
    assert_eq!(copy.variants, family.variants);
    assert_eq!(copy.wallpapers.len(), ART.len());
    for id in ART {
        let art = &copy.wallpapers[id];
        assert_eq!(art.file, format!("{id}.webp"));
        assert_eq!(art.attribution.author.as_deref(), Some("CrowbarOS contributors"));
        assert_eq!(art.attribution.license.as_deref(), Some("MIT"));
        assert_eq!(art.attribution.credits, family.wallpapers[id].attribution.credits);
        assert!(
            art.attribution
                .credits
                .as_deref()
                .unwrap()
                .contains("LICENSE-CrowbarOS.txt")
        );
        assert!(art.bytes == family.wallpapers[id].bytes);
        let reader = ImageReader::new(Cursor::new(&art.bytes)).with_guessed_format().unwrap();
        assert_eq!(reader.format(), Some(ImageFormat::WebP));
        assert_eq!(reader.into_dimensions().unwrap(), (2560, 1440));
    }
}

#[test]
fn each_palette_can_open_on_its_solid_canvas_without_an_art_directory() {
    let family = TOKYO.as_ref().unwrap();
    let copy = standalone(family, &[]).unwrap();
    assert!(copy.wallpapers.is_empty());
    for (id, variant) in copy.variants {
        assert_eq!(variant.colors, family.variants[&id].colors);
        assert_eq!(variant.appearance, family.variants[&id].appearance);
        assert!(variant.wallpapers.is_empty());
        assert!(variant.default_wallpaper.is_none());
    }
}
