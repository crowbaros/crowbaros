// SPDX-License-Identifier: MIT

#![cfg(feature = "validation")]

use crowbar_theme::{
    Appearance, ThemeColors, ThemeStore, builtin_theme, contrast_ratio, mix, parse_hex, review,
    validation::{LocalCatalog, ResolvedBundle, resolve_bundle},
    wallpaper,
};
use image::{ImageFormat, ImageReader};
use serde_json::Value;
use std::{fs, io::Cursor, path::Path, sync::LazyLock};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/collection/catppuccin");
const DAY: [&str; 2] = ["first-pour", "last-pour"];
const NIGHT: [&str; 2] = ["last-pour", "first-pour"];
static FAMILY: LazyLock<ResolvedBundle> = LazyLock::new(|| {
    resolve_bundle(Path::new(ROOT), &LocalCatalog::new()).unwrap_or_else(|error| panic!("Catppuccin · {error}"))
});

#[test]
fn the_four_flavors_resolve_offline_and_pass_every_review_pair() {
    let report = &FAMILY.report;
    assert_eq!(report.schema_version, 2);
    assert_eq!(report.id, "catppuccin");
    assert_eq!(FAMILY.name, "Catppuccin");
    assert_eq!(report.version.as_deref(), Some("1.0.0"));
    assert!(report.extends.is_none());
    assert_eq!(report.default_variant, "mocha");
    assert_eq!(report.variants, ["frappe", "latte", "macchiato", "mocha"]);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    for (id, variant) in &FAMILY.variants {
        let (tone, order) = if id == "latte" {
            (Appearance::Light, DAY)
        } else {
            (Appearance::Dark, NIGHT)
        };
        assert_eq!(variant.appearance, tone);
        assert_eq!(variant.wallpapers, order);
        assert_eq!(variant.default_wallpaper.as_deref(), Some(order[0]));
        assert_ne!(variant.colors.accent, variant.colors.focus);
        let pairs = review::checks(&variant.colors);
        assert_eq!(pairs.len(), 76, "{id}");
        for pair in pairs {
            assert!(pair.passes(), "{id} · {pair}");
        }
        let c = &variant.colors;
        for ground in [c.canvas, c.surface, c.surface_elevated] {
            let selected = review::selection(c, ground);
            for ink in [c.text, c.muted, c.focus, c.warning, c.success, c.danger] {
                let ratio = contrast_ratio(ink, selected);
                assert!(ratio >= 4.5, "{id} · #{ink:06x} on #{selected:06x} · {ratio:.3}");
            }
        }
        let [_, motion, effects, blur, contrast] = review::overlays(c);
        assert!(motion.instant);
        for fallback in [effects, blur, contrast] {
            assert!(fallback.opaque);
            assert_eq!(fallback.on_dark.background, fallback.on_light.background);
        }
    }
}

#[test]
fn the_role_map_starts_from_the_authored_swatches_and_ordered_ansi_inks() {
    let source: Value = serde_json::from_str(include_str!("../collection/catppuccin/source/palette.json")).unwrap();
    assert_eq!(source["version"], "1.8.0");
    for (id, name) in [
        ("latte", "Latte"),
        ("frappe", "Frappé"),
        ("macchiato", "Macchiato"),
        ("mocha", "Mocha"),
    ] {
        let flavor = &source[id];
        assert_eq!(flavor["name"], name);
        assert_eq!(flavor["dark"], FAMILY.variants[id].appearance.is_dark());
        assert_eq!(flavor["colors"].as_object().unwrap().len(), 26);
        assert_eq!(flavor["ansi"].as_array().unwrap().len(), 16);
        let swatch = |key: &str| parse_hex(flavor["colors"][key].as_str().unwrap()).unwrap();
        let mut ansi = std::array::from_fn(|i| parse_hex(flavor["ansi"][i].as_str().unwrap()).unwrap());
        let mapped = if id == "latte" {
            let percentages = [0, 0, 29, 36, 10, 36, 22, 58, 7, 22, 43, 50, 31, 51, 37, 72];
            for (ink, percent) in ansi.iter_mut().zip(percentages) {
                *ink = mix(*ink, 0, f64::from(percent) / 100.0);
            }
            ThemeColors {
                canvas: swatch("base"),
                surface: mix(swatch("base"), 0xffffff, 0.5),
                surface_elevated: 0xffffff,
                text: swatch("text"),
                muted: mix(swatch("subtext1"), swatch("text"), 0.35),
                line: swatch("overlay2"),
                accent: mix(swatch("blue"), 0, 0.05),
                on_accent: 0xffffff,
                focus: mix(swatch("mauve"), 0, 0.50),
                danger: mix(swatch("red"), 0, 0.14),
                warning: mix(swatch("yellow"), 0, 0.44),
                success: mix(swatch("green"), 0, 0.36),
                ansi,
            }
        } else {
            ansi[0] = swatch("overlay2");
            ansi[8] = mix(swatch("overlay2"), swatch("subtext0"), 0.5);
            let mut line = swatch("overlay0");
            let mut focus = swatch("rosewater");
            if id == "frappe" {
                line = mix(line, swatch("overlay1"), 0.25);
                focus = mix(focus, 0xffffff, 0.16);
                ansi[9] = mix(ansi[9], 0xffffff, 0.20);
            }
            ThemeColors {
                canvas: swatch("base"),
                surface: swatch("crust"),
                surface_elevated: swatch("mantle"),
                text: swatch("text"),
                muted: swatch("subtext1"),
                line,
                accent: swatch("blue"),
                on_accent: swatch("crust"),
                focus,
                danger: match id {
                    "frappe" => mix(swatch("red"), 0xffffff, 0.38),
                    "macchiato" => mix(swatch("red"), 0xffffff, 0.14),
                    _ => swatch("red"),
                },
                warning: swatch("yellow"),
                success: swatch("green"),
                ansi,
            }
        };
        assert_eq!(FAMILY.variants[id].colors, mapped, "{name}");
    }
}

#[test]
fn saved_mocha_keeps_its_installed_id_palette_and_both_background_choices() {
    let id = format!("{}-{}", FAMILY.report.id, FAMILY.report.default_variant);
    assert_eq!(id, "catppuccin-mocha");
    let original = builtin_theme(&id).unwrap();
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../base/desktop/themes");
    let legacy = resolve_bundle(&base.join(&id), &LocalCatalog::new()).unwrap();
    assert_eq!(legacy.report.schema_version, 1);
    assert_eq!(legacy.report.id, id);
    assert_eq!(legacy.name, "Catppuccin Mocha");
    assert_eq!(legacy.report.default_variant, "dark");
    assert_eq!(legacy.variants["dark"].appearance, Appearance::Dark);
    assert_eq!(legacy.variants["dark"].colors, original.colors);
    assert_eq!(
        legacy.variants["dark"].default_wallpaper.as_deref(),
        Some("signal-feather.png")
    );
    assert_eq!(
        legacy.variants["dark"].wallpapers,
        ["signal-feather.png", "nightwatch.png"]
    );
    assert_eq!(legacy.variants["dark"].wallpapers, original.backgrounds);
    for (background, sequence) in original.backgrounds.iter().zip(1u8..) {
        let dir = tempfile::tempdir().unwrap();
        let store = ThemeStore::new(dir.path().to_owned(), base.clone());
        store.apply_theme(&id, Some(background), Some(false)).unwrap();
        assert_eq!(
            store.load_identity().unwrap().selected_background(),
            Some(background.as_str())
        );
        let pixels = wallpaper::Origin::Bundled
            .encode(1, 1, [sequence; 16], &[32, 45, 76, 255])
            .unwrap();
        let revision = wallpaper::decode(&pixels).unwrap().0.revision;
        let (active, prefs) = store
            .prepare_selection(&id, Some(background), Some(false), Some(revision.clone()))
            .unwrap();
        store
            .lock_appearance()
            .unwrap()
            .commit(
                &prefs,
                Some(active),
                crowbar_theme::store::WallpaperEdit::Replace(&pixels),
            )
            .unwrap();
        store
            .apply_with_wallpaper(&id, Some(background), Some(false), Some(revision.clone()))
            .unwrap();
        for studio in [true, false] {
            store.apply_theme(&id, None, Some(studio)).unwrap();
            let active = store.load_active();
            assert_eq!(active.theme_id, id);
            assert_eq!(active.background.as_ref(), Some(background));
            assert_eq!(active.studio, studio);
            let identity = store.load_identity().unwrap();
            assert_eq!(identity.theme_id, id);
            assert_eq!(identity.selected_background(), Some(background.as_str()));
            assert_eq!(identity.background_revision.as_ref(), Some(&revision));
            assert_eq!(
                store
                    .display_appearance()
                    .unwrap()
                    .wallpaper_bytes(&store)
                    .unwrap()
                    .as_ref(),
                Some(&pixels)
            );
            assert_eq!(
                active.colors,
                if studio {
                    ThemeColors::studio_neutral()
                } else {
                    original.colors.clone()
                }
            );
        }
    }
}

fn write_manifest_and_notices(out: &Path, manifest: &Value) -> std::io::Result<()> {
    fs::create_dir(out.join("notices"))?;
    for notice in ["notices/Catppuccin.txt", "notices/CrowbarOS.txt"] {
        fs::copy(Path::new(ROOT).join(notice), out.join(notice))?;
    }
    fs::write(out.join("theme.json"), manifest.to_string())
}

#[test]
fn a_flattened_family_reopens_with_both_credits_notices_and_original_webps() {
    assert!(FAMILY.report.export_restrictions.is_empty());
    assert_eq!(FAMILY.attribution.author.as_deref(), Some("Catppuccin Org"));
    assert_eq!(FAMILY.attribution.license.as_deref(), Some("MIT"));
    let credits = FAMILY.attribution.credits.as_deref().unwrap();
    assert!(credits.contains("@catppuccin/palette v1.8.0") && credits.contains("notices/"));
    let draft = FAMILY.flatten(&DAY).unwrap();
    assert_eq!(
        draft.manifest,
        serde_json::from_str::<Value>(include_str!("../collection/catppuccin/theme.json")).unwrap()
    );
    assert_eq!(draft.wallpapers.len(), DAY.len());
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path();
    write_manifest_and_notices(out, &draft.manifest).unwrap();
    let project = fs::read_to_string(out.join("notices/CrowbarOS.txt")).unwrap();
    let upstream = fs::read_to_string(out.join("notices/Catppuccin.txt")).unwrap();
    assert_eq!(project, include_str!("../../../LICENSE"));
    assert_eq!(
        upstream
            .strip_prefix("MIT License\n\nCopyright (c) 2021 Catppuccin\n\n")
            .unwrap(),
        project.splitn(3, "\n\n").nth(2).unwrap()
    );
    fs::create_dir(out.join("wallpapers")).unwrap();
    for (file, bytes) in draft.wallpapers {
        fs::write(out.join("wallpapers").join(file), bytes).unwrap();
    }
    let copy = resolve_bundle(out, &LocalCatalog::new()).unwrap();
    assert_eq!(copy.report, FAMILY.report);
    assert_eq!(copy.variants, FAMILY.variants);
    for id in DAY {
        let art = &copy.wallpapers[id];
        assert_eq!(art.attribution.author.as_deref(), Some("CrowbarOS contributors"));
        assert_eq!(art.attribution.license.as_deref(), Some("MIT"));
        assert!(
            art.attribution
                .credits
                .as_deref()
                .unwrap()
                .contains("notices/CrowbarOS.txt")
        );
        assert_eq!(art.file, format!("{id}.webp"));
        assert!(art.bytes == FAMILY.wallpapers[id].bytes, "{id}");
        let reader = ImageReader::new(Cursor::new(&art.bytes)).with_guessed_format().unwrap();
        assert_eq!(reader.format(), Some(ImageFormat::WebP));
        assert_eq!(reader.into_dimensions().unwrap(), (2560, 1440));
    }
}

#[test]
fn each_palette_works_alone_without_wallpaper_files_or_a_parent() {
    let draft = FAMILY.flatten(&[]).unwrap();
    assert!(draft.wallpapers.is_empty());
    for (id, variant) in &FAMILY.variants {
        let mut manifest = draft.manifest.clone();
        manifest["default_variant"] = Value::String(id.clone());
        manifest["variants"]
            .as_object_mut()
            .unwrap()
            .retain(|name, _| name == id);
        let dir = tempfile::tempdir().unwrap();
        write_manifest_and_notices(dir.path(), &manifest).unwrap();
        let copy = resolve_bundle(dir.path(), &LocalCatalog::new()).unwrap();
        assert!(copy.report.warnings.is_empty());
        assert_eq!(copy.attribution.author, FAMILY.attribution.author);
        assert_eq!(copy.attribution.license, FAMILY.attribution.license);
        assert_eq!(copy.attribution.credits, FAMILY.attribution.credits);
        assert!(copy.report.export_restrictions.is_empty());
        assert!(copy.wallpapers.is_empty());
        let bare = &copy.variants[id];
        assert_eq!(bare.appearance, variant.appearance);
        assert_eq!(bare.colors, variant.colors);
        assert!(bare.wallpapers.is_empty());
        assert!(bare.default_wallpaper.is_none());
    }
}
