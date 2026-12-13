// SPDX-License-Identifier: MIT
#![cfg(feature = "validation")]

use crowbar_theme::{
    Appearance, ThemeColors, ThemeStore, builtin, contrast_ratio, hsl_to_rgb, mix, parse_hex, review, rgb_to_hsl,
    validation::{Attribution, LocalCatalog, ResolvedBundle, ValidationError, resolve_bundle},
};
use image::{ImageFormat, ImageReader};
use serde::Deserialize;
use std::{collections::BTreeMap, error::Error, fs, io::Cursor, path::Path, sync::LazyLock};

const ART: [&str; 2] = ["long-night", "short-day"];
const LEGACY: [&str; 2] = ["signal-feather.png", "quiet-signal.png"];
const NOTICES: &str = include_str!("../collection/nord/NOTICES");

static NORD: LazyLock<Result<ResolvedBundle, ValidationError>> = LazyLock::new(|| {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("collection/nord");
    resolve_bundle(&path, &LocalCatalog::new())
});

#[test]
fn the_shipped_selection_keeps_both_backgrounds_in_order_and_the_original_palette() {
    let family = NORD.as_ref().unwrap();
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../base/desktop/themes");
    let import = resolve_bundle(&base.join("nord"), &LocalCatalog::new()).unwrap();
    let embedded = builtin::nord();
    assert_eq!(import.report.schema_version, 1);
    assert_eq!(import.report.id, "nord");
    assert_eq!(import.report.id, family.report.id);
    assert_eq!(import.name, family.name);
    assert_eq!(import.report.default_variant, "dark");
    let dark = &import.variants["dark"];
    assert_eq!(dark.appearance, Appearance::Dark);
    assert_eq!(dark.colors, embedded.colors);
    assert_eq!(embedded.backgrounds, LEGACY);
    assert_eq!(dark.wallpapers, LEGACY);
    assert_eq!(dark.default_wallpaper.as_deref(), Some(LEGACY[0]));

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), base);
    for name in LEGACY {
        let saved = store.apply_theme("nord", Some(name), None).unwrap();
        assert_eq!(saved.colors, dark.colors);
        assert_eq!(store.load_identity().unwrap().selected_background(), Some(name));
        let restored = store.apply_theme("nord", None, None).unwrap();
        assert_eq!(restored.theme_id, "nord");
        assert_eq!(restored.background.as_deref(), Some(name));
    }
    let foot = fs::read_to_string(store.xdg_config_dir().join("foot/theme.ini")).unwrap();
    for (slot, color) in dark.colors.ansi.iter().enumerate() {
        let bank = if slot < 8 { "regular" } else { "bright" };
        let setting = format!("{bank}{}={color:06x}", slot % 8);
        assert!(foot.lines().any(|line| line == setting), "{setting}");
    }
}

#[test]
fn nord_resolves_offline_and_both_tones_pass_every_scene_check() {
    let family = NORD.as_ref().unwrap();
    let report = &family.report;
    assert_eq!(report.schema_version, 2);
    assert_eq!(report.id, "nord");
    assert_eq!(family.name, "Nord");
    assert_eq!(report.version.as_deref(), Some("1.0.0"));
    assert!(report.extends.is_none());
    assert_eq!(report.variants, ["dark", "light"]);
    assert_eq!(report.default_variant, "dark");
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    for (id, tone, order) in [
        ("dark", Appearance::Dark, ART),
        ("light", Appearance::Light, ["short-day", "long-night"]),
    ] {
        let variant = &family.variants[id];
        assert_eq!(variant.appearance, tone);
        assert_eq!(variant.wallpapers, order);
        assert_eq!(variant.default_wallpaper.as_deref(), Some(order[0]));
        let colors = &variant.colors;
        let pairs = review::checks(colors);
        assert_eq!(pairs.len(), 76);
        for pair in pairs {
            assert!(pair.passes(), "{id} · {pair}");
        }
        assert_ne!(colors.focus, colors.accent);
        for ground in [colors.canvas, colors.surface, colors.surface_elevated] {
            let selected = review::selection(colors, ground);
            for ink in [
                colors.accent,
                colors.focus,
                colors.danger,
                colors.warning,
                colors.success,
            ] {
                assert!(
                    contrast_ratio(ink, selected) >= 4.5,
                    "{id} · #{ink:06x} on selected #{ground:06x}"
                );
            }
        }
        let [_, motion, effects, blur, contrast] = review::overlays(colors);
        assert!(motion.instant);
        for fallback in [effects, blur, contrast] {
            assert!(fallback.opaque);
            assert_eq!(fallback.on_dark.background, fallback.on_light.background);
        }
    }
}

#[derive(Deserialize)]
struct Reference {
    name: String,
    author: String,
    license: String,
    swatches: BTreeMap<String, String>,
    ansi: [String; 16],
}

#[test]
fn both_role_maps_follow_the_nord_swatches_and_alacritty_order() {
    let family = NORD.as_ref().unwrap();
    let source: Reference = serde_json::from_str(include_str!("../collection/nord/source/nord.json")).unwrap();
    assert_eq!(source.name, family.name);
    assert_eq!(family.attribution.author.as_ref(), Some(&source.author));
    assert_eq!(family.attribution.license.as_ref(), Some(&source.license));
    assert_eq!(source.swatches.len(), 16);
    let color = |name: &str| parse_hex(&source.swatches[name]).unwrap();
    let nord: [u32; 16] = std::array::from_fn(|index| color(&format!("nord{index}")));
    assert_eq!(family.variants["dark"].colors.canvas, nord[0]);
    assert_eq!(family.variants["light"].colors.text, nord[0]);
    assert_eq!([nord[10], nord[12]], [0x5e81ac, 0xd08770]);
    let mut ansi = source.ansi.map(|name| color(&name));
    assert_eq!(builtin::nord().colors.ansi, ansi);
    ansi[0] = mix(nord[1], nord[4], 0.60);
    ansi[8] = mix(nord[3], nord[4], 0.67);
    for slot in [1, 9] {
        ansi[slot] = mix(nord[11], nord[4], 0.38);
    }
    for slot in [5, 13] {
        ansi[slot] = mix(nord[15], nord[4], 0.08);
    }

    let dark = ThemeColors {
        canvas: nord[0],
        surface: mix(nord[0], nord[1], 0.50),
        surface_elevated: nord[1],
        text: nord[6],
        muted: nord[4],
        line: mix(nord[3], nord[4], 0.42),
        accent: mix(nord[8], 0xffffff, 0.49),
        on_accent: nord[0],
        focus: mix(nord[9], 0xffffff, 0.95),
        danger: mix(nord[11], 0xffffff, 0.74),
        warning: mix(nord[13], 0xffffff, 0.26),
        success: mix(nord[14], 0xffffff, 0.47),
        ansi,
    };
    assert_eq!(family.variants["dark"].colors, dark);

    let shade = |index: usize, factor| {
        let (h, s, l) = rgb_to_hsl(nord[index]);
        hsl_to_rgb(h, s, l * factor)
    };
    let red = shade(11, 0.65);
    let green = shade(14, 0.40);
    let yellow = shade(13, 0.32);
    let blue = shade(9, 0.55);
    let magenta = shade(15, 0.60);
    let cyan = shade(8, 0.40);
    let light = ThemeColors {
        canvas: nord[6],
        surface: nord[5],
        surface_elevated: nord[4],
        text: nord[0],
        muted: nord[2],
        line: mix(nord[3], nord[4], 0.28),
        accent: cyan,
        on_accent: nord[6],
        focus: shade(9, 0.28),
        danger: red,
        warning: yellow,
        success: green,
        ansi: [
            nord[1],
            red,
            green,
            yellow,
            blue,
            magenta,
            cyan,
            nord[2],
            nord[3],
            red,
            green,
            yellow,
            blue,
            magenta,
            shade(7, 0.45),
            nord[0],
        ],
    };
    assert_eq!(family.variants["light"].colors, light);
}

fn check_rights(credit: &Attribution, author: &str) {
    assert_eq!(credit.author.as_deref(), Some(author));
    assert_eq!(credit.license.as_deref(), Some("MIT"));
    assert!(credit.credits.as_deref().is_some_and(|text| text.contains("NOTICES")));
}

fn standalone(family: &ResolvedBundle, art: &[&str]) -> Result<ResolvedBundle, Box<dyn Error>> {
    let flat = family.flatten(art)?;
    let folder = tempfile::tempdir()?;
    fs::write(folder.path().join("theme.json"), flat.manifest.to_string())?;
    fs::write(folder.path().join("NOTICES"), NOTICES)?;
    let images = folder.path().join("wallpapers");
    if !flat.wallpapers.is_empty() {
        fs::create_dir(&images)?;
    }
    for (name, bytes) in flat.wallpapers {
        fs::write(images.join(name), bytes)?;
    }
    let copy = resolve_bundle(folder.path(), &LocalCatalog::new())?;
    assert_eq!(copy.report, family.report);
    assert_eq!(copy.name, family.name);
    assert_eq!(copy.attribution.credits, family.attribution.credits);
    check_rights(&copy.attribution, "Sven Greb");
    Ok(copy)
}

#[test]
fn copies_with_art_keep_the_credits_and_both_permission_notices() {
    let family = NORD.as_ref().unwrap();
    assert!(family.report.export_restrictions.is_empty());
    assert!(NOTICES.contains("Copyright (c) 2016-present Sven Greb"));
    assert!(NOTICES.ends_with(include_str!("../../../LICENSE")));
    assert_eq!(NOTICES.matches("Permission is hereby granted").count(), 2);
    check_rights(&family.attribution, "Sven Greb");
    let copy = standalone(family, &ART).unwrap();
    assert_eq!(copy.variants, family.variants);
    assert_eq!(family.wallpapers.len(), ART.len());
    assert_eq!(copy.wallpapers.len(), ART.len());
    for id in ART {
        let original = &family.wallpapers[id];
        let image = &copy.wallpapers[id];
        check_rights(&image.attribution, "CrowbarOS contributors");
        assert_eq!(image.attribution.credits, original.attribution.credits);
        assert_eq!(image.file, format!("{id}.webp"));
        assert!(image.bytes == original.bytes, "{id}");
        let reader = ImageReader::new(Cursor::new(&image.bytes))
            .with_guessed_format()
            .unwrap();
        assert_eq!(reader.format(), Some(ImageFormat::WebP));
        assert_eq!(reader.into_dimensions().unwrap(), (2560, 1440));
    }
}

#[test]
fn either_palette_can_stand_alone_on_its_solid_canvas() {
    let family = NORD.as_ref().unwrap();
    let copy = standalone(family, &[]).unwrap();
    assert!(copy.wallpapers.is_empty());
    for (id, variant) in &copy.variants {
        assert_eq!(variant.colors, family.variants[id].colors);
        assert_eq!(variant.appearance, family.variants[id].appearance);
        assert!(variant.wallpapers.is_empty());
        assert_eq!(variant.default_wallpaper, None);
    }
}
