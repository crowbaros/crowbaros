// SPDX-License-Identifier: MIT

#![cfg(feature = "validation")]

use crowbar_theme::{
    Appearance, ThemeStore, builtin_theme, contrast_ratio, mix, parse_hex,
    review::{self, Syntax},
    validation::{LocalCatalog, ResolvedBundle, ValidationError, resolve_bundle},
};
use serde::Deserialize;
use std::{collections::BTreeMap, fs, io::Cursor, path::Path, sync::LazyLock};

const PRINTS: [&str; 2] = ["hearth", "bracken"];
const NOTICES: &str = include_str!("../collection/gruvbox/NOTICES.txt");

static GRUVBOX: LazyLock<Result<ResolvedBundle, ValidationError>> = LazyLock::new(|| {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("collection/gruvbox");
    resolve_bundle(&root, &LocalCatalog::new())
});

#[derive(Deserialize)]
struct Source {
    swatches: BTreeMap<String, (String, u8)>,
    dark: Mode,
    light: Mode,
}

#[derive(Deserialize)]
struct Mode {
    bg0: BTreeMap<String, String>,
    ansi: [String; 16],
}

#[test]
fn both_modes_keep_the_three_authored_backgrounds_and_map_the_terminal_inks() {
    let family = GRUVBOX.as_ref().unwrap();
    assert_eq!(family.report.schema_version, 2);
    assert_eq!(family.report.id, "gruvbox");
    assert_eq!(family.name, "Gruvbox");
    assert_eq!(family.report.version.as_deref(), Some("1.0.0"));
    assert_eq!(family.report.default_variant, "dark");
    assert!(family.report.extends.is_none());
    assert!(family.report.warnings.is_empty(), "{:?}", family.report.warnings);
    assert_eq!(family.variants.len(), 6);
    let source: Source = serde_json::from_str(include_str!("../collection/gruvbox/source/upstream.json")).unwrap();
    assert_eq!(source.swatches.len(), 39);
    let swatch = |name: &str| parse_hex(&source.swatches[name].0).unwrap();

    for (tone, mode, art, neutrals, endpoint, amounts) in [
        (
            Appearance::Dark,
            &source.dark,
            PRINTS,
            ["light4", "light2", "light3"],
            0xffffff,
            [0, 45, 10, 0, 25, 25, 10, 0, 0, 20, 0, 0, 0, 0, 0, 0],
        ),
        (
            Appearance::Light,
            &source.light,
            ["bracken", "hearth"],
            ["dark0", "dark2", "dark3"],
            0,
            [0, 5, 35, 40, 20, 20, 35, 0, 0, 0, 35, 45, 0, 0, 30, 0],
        ),
    ] {
        for (contrast, suffix) in [("medium", ""), ("hard", "-hard"), ("soft", "-soft")] {
            let id = format!("{}{suffix}", tone.as_str());
            let variant = &family.variants[&id];
            assert_eq!(variant.appearance, tone);
            assert_eq!(variant.wallpapers, art);
            assert_eq!(variant.default_wallpaper.as_deref(), Some(art[0]));

            let mut ansi = mode
                .ansi
                .each_ref()
                .map(|name| swatch(if name == "bg0" { &mode.bg0[contrast] } else { name }));
            if id == "dark" {
                assert_eq!(builtin_theme("gruvbox-dark").unwrap().colors.ansi, ansi);
            }
            assert_eq!(variant.colors.canvas, ansi[0], "{id}");
            assert_eq!(variant.colors.text, ansi[15], "{id}");
            for (index, neutral) in [0, 7, 8].into_iter().zip(neutrals) {
                ansi[index] = swatch(neutral);
            }
            for (ink, percent) in ansi.iter_mut().zip(amounts) {
                *ink = mix(*ink, endpoint, f64::from(percent) / 100.0);
            }
            assert_eq!(variant.colors.ansi, ansi, "{id}");
            let danger = if tone.is_dark() {
                mix(swatch("bright_red"), 0xffffff, 0.60)
            } else {
                swatch("faded_red")
            };
            assert_eq!(variant.colors.danger, danger, "{id}");
        }
    }
}

#[test]
fn saved_gruvbox_dark_keeps_its_palette_and_both_background_choices() {
    let family = GRUVBOX.as_ref().unwrap();
    let builtin = builtin_theme("gruvbox-dark").unwrap();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../base/desktop/themes/gruvbox-dark");
    let shipped = resolve_bundle(&path, &LocalCatalog::new()).unwrap();
    let legacy = &shipped.variants["dark"];
    assert_eq!(
        shipped.report.id,
        format!("{}-{}", family.report.id, family.report.default_variant)
    );
    assert_eq!(shipped.report.schema_version, 1);
    assert_eq!(shipped.name, "Gruvbox Dark");
    assert_eq!(legacy.appearance, Appearance::Dark);
    assert_eq!(legacy.default_wallpaper.as_deref(), Some("nightwatch.png"));
    assert_eq!(legacy.colors, builtin.colors);
    assert_eq!(legacy.wallpapers, ["nightwatch.png", "quiet-signal.png"]);
    assert_eq!(legacy.wallpapers, builtin.backgrounds);

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    for background in &legacy.wallpapers {
        store.apply_theme(&builtin.id, Some(background), Some(false)).unwrap();
        let studio = store.apply_theme(&builtin.id, None, Some(true)).unwrap();
        assert!(studio.studio);
        assert_eq!(studio.background.as_deref(), Some(background.as_str()));
        store.apply_theme(&builtin.id, None, Some(false)).unwrap();
        let saved = store.load_identity().unwrap();
        assert_eq!(saved.theme_id, "gruvbox-dark");
        assert_eq!(saved.selected_background(), Some(background.as_str()));
        assert_eq!(store.load_active().colors, legacy.colors);
    }
}

#[test]
fn destructive_actions_stay_readable_on_focus_hover_and_selected_rows() {
    for (id, variant) in &GRUVBOX.as_ref().unwrap().variants {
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
fn six_palettes_pass_the_review_scenes_and_selected_syntax() {
    for (id, variant) in &GRUVBOX.as_ref().unwrap().variants {
        let c = &variant.colors;
        let checks = review::checks(c);
        assert_eq!(checks.len(), 76);
        for pair in checks {
            assert!(pair.passes(), "Gruvbox {id} · {pair}");
        }
        assert_ne!(c.accent, c.focus);
        for ground in [c.canvas, c.surface, c.surface_elevated] {
            let selection = review::selection(c, ground);
            for syntax in [
                Syntax::Plain,
                Syntax::Comment,
                Syntax::Keyword,
                Syntax::Literal,
                Syntax::Number,
                Syntax::Punctuation,
            ] {
                let (role, ink) = syntax.ink(c);
                let ratio = contrast_ratio(ink, selection);
                assert!(ratio >= 4.5, "{id} · selected {role} on #{ground:06x} · {ratio}");
            }
        }
    }
}

#[test]
fn a_standalone_copy_keeps_credits_and_works_with_or_without_the_prints() {
    let family = GRUVBOX.as_ref().unwrap();
    assert!(family.report.export_restrictions.is_empty());
    assert_eq!(
        family.attribution.author.as_deref(),
        Some("Pavel Pertsev and CrowbarOS")
    );
    assert_eq!(family.attribution.license.as_deref(), Some("MIT"));
    let credits = family.attribution.credits.as_deref().unwrap();
    assert!(credits.contains("morhetz/gruvbox v3.0.1-rc.0") && credits.contains("NOTICES.txt"));
    assert!(NOTICES.contains("Pavel Pertsev") && NOTICES.contains("[MIT/X11]"));
    assert!(NOTICES.contains("a7f043a00c3b4e667560ffa618568eb99e711bbf/colors/gruvbox.vim"));
    assert!(NOTICES.contains(include_str!("../../../LICENSE")));
    assert_eq!(family.wallpapers.len(), PRINTS.len());

    for included in [&PRINTS[..], &[]] {
        let draft = family.flatten(included).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::write(root.join("theme.json"), draft.manifest.to_string()).unwrap();
        fs::write(root.join("NOTICES.txt"), NOTICES).unwrap();
        if !included.is_empty() {
            fs::create_dir(root.join("wallpapers")).unwrap();
        }
        assert_eq!(draft.wallpapers.len(), included.len());
        for (file, bytes) in draft.wallpapers {
            fs::write(root.join("wallpapers").join(file), bytes).unwrap();
        }
        let copy = resolve_bundle(root, &LocalCatalog::new()).unwrap();
        assert_eq!(copy.report, family.report);
        assert_eq!(copy.attribution.credits, family.attribution.credits);
        assert_eq!(copy.attribution.license, family.attribution.license);
        assert_eq!(copy.attribution.author, family.attribution.author);
        if included.is_empty() {
            for (id, variant) in &copy.variants {
                assert_eq!(variant.colors, family.variants[id].colors);
                assert_eq!(variant.appearance, family.variants[id].appearance);
                assert!(variant.wallpapers.is_empty());
                assert!(variant.default_wallpaper.is_none());
            }
        } else {
            assert_eq!(copy.variants, family.variants);
            for id in PRINTS {
                let art = &copy.wallpapers[id];
                assert_eq!(art.file, format!("{id}.webp"));
                assert!(art.bytes == family.wallpapers[id].bytes, "{id}");
                assert_eq!(art.attribution.license.as_deref(), Some("MIT"));
                assert_eq!(art.attribution.author.as_deref(), Some("CrowbarOS contributors"));
                let credits = art.attribution.credits.as_ref().unwrap();
                assert!(credits.to_lowercase().contains(id) && credits.contains("NOTICES.txt"));
                assert_eq!(art.attribution.credits, family.wallpapers[id].attribution.credits);
                let reader = image::ImageReader::with_format(Cursor::new(&art.bytes), image::ImageFormat::WebP);
                assert_eq!(reader.into_dimensions().unwrap(), (2560, 1440));
            }
        }
    }
}
