// SPDX-License-Identifier: MIT

use crowbar_theme::{
    ThemeColors, builtin_theme, contrast_ratio,
    editing::{Warmth, measurements},
    mix,
    review::{self, Status, Syntax},
};

fn check_warmth(tone: crowbar_theme::Appearance, palette: &ThemeColors) {
    for locked in [true, false] {
        let choices = Warmth::ALL.map(|warmth| warmth.colors(tone, palette, locked));
        for (i, colors) in choices.iter().enumerate() {
            for pair in measurements(colors) {
                assert!(pair.contrast.passes(), "{:?} {}", Warmth::ALL[i], pair.contrast);
            }
            for other in &choices[..i] {
                assert_ne!(colors.canvas, other.canvas);
                assert_ne!(colors.surface, other.surface);
            }
        }
    }
}

#[test]
fn warmer_choices_work_without_an_installed_collection() {
    for theme in crowbar_theme::builtin::builtin_themes() {
        check_warmth(theme.appearance, &theme.colors);
    }
}

#[test]
fn warmer_choices_stay_distinct_when_contrast_requires_new_surfaces() {
    for tone in crowbar_theme::Appearance::ALL {
        let base = if tone.is_dark() {
            crowbar_theme::builtin::nord()
        } else {
            crowbar_theme::builtin::nullkeel_light()
        };
        for flat in [0, 0x777777, 0xffffff] {
            let palette = ThemeColors {
                canvas: flat,
                surface: flat,
                surface_elevated: flat,
                text: flat,
                muted: flat,
                line: flat,
                accent: flat,
                focus: flat,
                ..base.colors.clone()
            };
            check_warmth(tone, &palette);
        }
        for [canvas, surface, surface_elevated] in [[0xffffff, 0x909090, 0xffffff], [0, 0xffffff, 0x808080]] {
            let palette = ThemeColors {
                canvas,
                surface,
                surface_elevated,
                ..base.colors.clone()
            };
            check_warmth(tone, &palette);
        }
    }
}

fn check_ink(name: &str, c: &ThemeColors, gaps: &mut Vec<String>) {
    let mut check = |(role, foreground), ground, background| {
        let pair = review::Contrast {
            role,
            ground,
            foreground,
            background,
            minimum: 4.5,
        };
        if !pair.passes() {
            gaps.push(format!("{name} {pair} (#{background:06x})"));
        }
    };
    for (label, surface) in [
        ("selected canvas", c.canvas),
        ("selected surface", c.surface),
        ("selected raised surface", c.surface_elevated),
    ] {
        let selected = review::selection(c, surface);
        for syntax in [
            Syntax::Plain,
            Syntax::Keyword,
            Syntax::Literal,
            Syntax::Number,
            Syntax::Comment,
            Syntax::Punctuation,
        ] {
            check(syntax.ink(c), label, selected);
        }
        for status in [Status::Danger, Status::Warning, Status::Success] {
            check(status.ink(c), label, selected);
        }
    }
    let dark = contrast_ratio(0xffffff, c.canvas) >= contrast_ratio(0, c.canvas);
    let hover = if dark { 0.10_f32 } else { 0.07_f32 };
    check(
        Status::Danger.ink(c),
        "focused Delete button",
        mix(c.canvas, c.danger, f64::from(0.14_f32)),
    );
    check(
        Status::Danger.ink(c),
        "hovered menu item",
        mix(c.surface_elevated, c.text, f64::from(hover)),
    );
}

#[test]
fn nullkeel_and_studio_keep_selection_and_destructive_actions_readable() {
    let mut gaps = Vec::new();
    for id in [
        "nullkeel-dark",
        "nullkeel-light",
        "nullkeel-black",
        "nullkeel-paper",
        "nullkeel-mono",
        "warm-paper",
    ] {
        let theme = builtin_theme(id).unwrap();
        check_ink(id, &theme.colors, &mut gaps);
    }
    check_ink("Studio Mode", &ThemeColors::studio_neutral(), &mut gaps);
    assert!(gaps.is_empty(), "{}", gaps.join("\n"));
}

#[cfg(feature = "validation")]
mod families {
    use super::*;
    use crowbar_theme::validation::{LocalCatalog, ResolvedBundle, resolve_bundle};
    use serde_json::{Value, json};
    use std::{fs, path::Path};

    type CheckResult = Result<(), Box<dyn std::error::Error>>;

    fn remove_art(variant: &mut Value) -> CheckResult {
        let variant = variant.as_object_mut().ok_or("expected a variant object")?;
        for key in ["default_wallpaper", "wallpapers"] {
            variant.remove(key);
        }
        Ok(())
    }

    fn each_family(mut check: impl FnMut(&ResolvedBundle, &LocalCatalog)) -> CheckResult {
        let collection = Path::new(env!("CARGO_MANIFEST_DIR")).join("collection");
        let mut counts = (0, 0, 0);
        for entry in fs::read_dir(collection)? {
            let dir = entry?.path();
            if !dir.is_dir() {
                continue;
            }
            let mut manifest: Value = serde_json::from_slice(&fs::read(dir.join("theme.json"))?)?;
            assert_eq!(dir.file_name().and_then(|name| name.to_str()), manifest["id"].as_str());
            assert_eq!(manifest["license"], "MIT");
            assert!(dir.join("README.md").is_file());
            let artwork = manifest
                .as_object_mut()
                .and_then(|m| m.remove("wallpapers"))
                .ok_or("missing wallpapers")?;
            for picture in artwork.as_object().ok_or("expected wallpaper entries")?.values() {
                assert_eq!(picture["author"], "CrowbarOS contributors");
                assert_eq!(picture["license"], "MIT");
                assert!(picture["credits"].as_str().is_some_and(|v| !v.trim().is_empty()));
                assert!(
                    dir.join("wallpapers")
                        .join(picture["file"].as_str().ok_or("missing wallpaper file")?)
                        .is_file()
                );
                counts.2 += 1;
            }
            for variant in manifest["variants"]
                .as_object_mut()
                .ok_or("missing variants")?
                .values_mut()
            {
                remove_art(variant)?;
            }
            if let Some(defaults) = manifest.get_mut("defaults") {
                remove_art(defaults)?;
            }
            let root = tempfile::tempdir()?;
            fs::write(root.path().join("theme.json"), manifest.to_string())?;
            let family = resolve_bundle(root.path(), &LocalCatalog::new())?;
            assert!(family.report.warnings.is_empty(), "{:?}", family.report);
            assert!(family.wallpapers.is_empty());
            let pin = (
                family.report.id.clone(),
                family.report.version.clone().ok_or("missing family version")?,
            );
            let catalog = LocalCatalog::from([(pin, root.path().to_owned())]);
            check(&family, &catalog);
            counts.0 += 1;
            counts.1 += family.variants.len();
        }
        assert_eq!(counts, (15, 38, 51));
        Ok(())
    }

    #[test]
    fn every_palette_works_without_art_and_keeps_text_readable_across_states() {
        let mut gaps = Vec::new();
        each_family(|family, _| {
            for (key, variant) in &family.variants {
                let name = format!("{} {key}", family.name);
                let c = &variant.colors;
                let pairs = review::checks(c);
                assert_eq!(pairs.len(), 76);
                for pair in pairs {
                    assert!(pair.passes(), "{name} {pair}");
                }
                let [_, motion, effects, blur, contrast] = review::overlays(c);
                assert!(motion.instant && effects.instant && contrast.instant);
                for fallback in [effects, blur, contrast] {
                    assert!(fallback.opaque);
                    assert_eq!(fallback.on_light.background, fallback.on_dark.background);
                }
                check_ink(&name, c, &mut gaps);
                super::check_warmth(variant.appearance, c);
            }
        })
        .unwrap();
        assert!(gaps.is_empty(), "{}", gaps.join("\n"));
    }

    #[test]
    fn each_variant_can_be_a_pinned_parent_and_keep_its_credits_in_a_private_copy() {
        let mut gaps = Vec::new();
        let child = tempfile::tempdir().unwrap();
        each_family(|family, catalog| {
            let id = &family.report.id;
            let version = family.report.version.as_deref().unwrap();
            for (key, variant) in &family.variants {
                let draft = json!({
                    "schema_version": 2,
                    "id": "study",
                    "name": "Study",
                    "version": "1.0.0",
                    "author": "Studio",
                    "license": "MIT",
                    "extends": {"id": id, "version": version, "variant": key},
                    "default_variant": "custom",
                    "variants": {"custom": {}}
                });
                fs::write(child.path().join("theme.json"), draft.to_string()).unwrap();
                let copy = resolve_bundle(child.path(), catalog).unwrap();
                assert_eq!(copy.variants["custom"].colors, variant.colors);
                let flat = match copy.flatten(&[]) {
                    Ok(flat) => flat,
                    Err(error) => {
                        gaps.push(format!("{id} {key} {error}"));
                        continue;
                    }
                };
                assert_eq!(flat.manifest["license"], "MIT");
                let credits = flat.manifest["credits"].as_str().unwrap();
                assert!(credits.contains(&format!("{id}@{version} ({key})")));
                assert!(credits.contains(family.attribution.author.as_deref().unwrap()));
                assert!(credits.contains(family.attribution.credits.as_deref().unwrap()));
                assert!(credits.contains("MIT"));
                assert!(credits.chars().count() <= 128);
            }
        })
        .unwrap();
        assert!(gaps.is_empty(), "{}", gaps.join("\n"));
    }
}
