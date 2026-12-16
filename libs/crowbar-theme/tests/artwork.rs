// SPDX-License-Identifier: MIT

use crowbar_theme::{
    artwork::{Generator, MAX_RECIPE_BYTES, Recipe, Settings},
    builtin,
};
use serde_json::json;

fn study(generator: Generator) -> Recipe {
    Recipe::new(
        Settings {
            generator,
            seed: 104729,
            ..Settings::default()
        },
        &builtin::nord().colors,
    )
}

#[test]
fn recipes_have_only_bounded_declarative_choices_and_palette_inks() {
    let recipe = study(Generator::Waves);
    let bytes = recipe.encode().unwrap();
    assert!(bytes.len() < 384);
    assert_eq!(Recipe::decode(&bytes).unwrap(), recipe);
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(value["version"], 1);
    assert_eq!(
        value["settings"],
        json!({
            "generator": "waves",
            "seed":104729,
            "composition":"right",
            "contrast":"medium",
            "complexity":"medium"
        })
    );
    for (key, invalid) in [
        ("seed", json!(-1)),
        ("seed", json!(4294967296_u64)),
        ("seed", json!(2.5)),
        ("generator", json!("unknown")),
        ("generator", json!({"waves":null})),
        ("composition", json!({"left":null})),
        ("contrast", json!({"low":null})),
        ("complexity", json!({"high":null})),
        ("contrast", json!(3)),
        ("complexity", json!([])),
        ("composition", json!("diagonal")),
        ("url", json!("https://example.org/")),
    ] {
        let mut broken = value.clone();
        broken["settings"][key] = invalid;
        assert!(Recipe::decode(broken.to_string().as_bytes()).is_err(), "{key}");
    }
    for (key, invalid) in [
        ("version", json!(2)),
        ("colors", json!({})),
        ("shader", json!("program")),
        ("file", json!("photo.png")),
    ] {
        let mut broken = value.clone();
        broken[key] = invalid;
        assert!(Recipe::decode(broken.to_string().as_bytes()).is_err(), "{key}");
    }
    let duplicate = String::from_utf8(bytes.clone())
        .unwrap()
        .replacen('{', "{\"version\":1,", 1);
    assert!(Recipe::decode(duplicate.as_bytes()).is_err());
    let mut padded = bytes;
    padded.resize(MAX_RECIPE_BYTES as usize, b' ');
    assert_eq!(Recipe::decode(&padded).unwrap(), recipe);
    padded.push(b' ');
    assert!(Recipe::decode(&padded).is_err());
}

#[cfg(feature = "procedural")]
#[test]
fn every_generator_responds_to_each_setting_and_reopens_pixel_for_pixel() {
    use crowbar_theme::artwork::{Composition, Level};
    use sha2::{Digest, Sha256};
    let mut prints = Vec::new();
    let fingerprint = |recipe: Recipe| {
        let bytes = recipe.render(160, 90, &|| false).unwrap();
        assert_eq!(bytes.len(), 160 * 90 * 4);
        assert!(bytes.as_chunks::<4>().0.iter().all(|px| px[3] == 255));
        format!("{:x}", Sha256::digest(bytes))
    };
    for style in Generator::ALL {
        let recipe = study(style);
        let reference = fingerprint(recipe);
        assert!(!prints.contains(&reference));
        assert_eq!(
            reference,
            fingerprint(Recipe::decode(&recipe.encode().unwrap()).unwrap())
        );
        let base = recipe.settings;
        for settings in [
            Settings { seed: 104730, ..base },
            Settings { seed: u32::MAX, ..base },
            Settings {
                composition: Composition::Left,
                ..base
            },
            Settings {
                composition: Composition::Center,
                ..base
            },
            Settings {
                contrast: Level::Low,
                ..base
            },
            Settings {
                contrast: Level::High,
                ..base
            },
            Settings {
                complexity: Level::Low,
                ..base
            },
            Settings {
                complexity: Level::High,
                ..base
            },
        ] {
            let mut edit = recipe;
            edit.settings = settings;
            assert_ne!(reference, fingerprint(edit), "{settings:?}");
        }
        let mut palette = builtin::nord().colors;
        palette.accent = 0xd7643e;
        assert_ne!(reference, fingerprint(Recipe::new(base, &palette)), "{style:?}");
        prints.push(reference);
    }
    assert_eq!(
        prints,
        [
            "1736bfa9ba64e8ed5e37791e46e54b837be73caabf28402db4f73db6f194757d",
            "0e45f5dac87edc1f01a957f4f5bff7090dd1fb8d41c53ff2b069ae4659829929",
            "8c0d6490179b867437591372823427843d907ec9ebab11daf76c046814d29f5a",
            "65a05b3b1184f6ac2bf0c2ac4d9e09f1b8d6afa0dfb6c6fbf3548c3c73b384ba",
            "7c91ca3b085247894c252b1be213fb32b348689439555fcdede5b21dd463fac3",
            "80d63e645658bd822200b8920cd1a9e522f5598581fa106a16128b125fdc3196",
            "74e1b8c417c579d2494c9f6a647c9e4eb422e588f235662f6c295c16041fb089"
        ]
    );
}

#[cfg(feature = "procedural")]
#[test]
fn a_study_has_a_static_frame_budget_and_cancels_during_every_painter() {
    use std::cell::Cell;
    for style in Generator::ALL {
        let recipe = study(style);
        for (w, h) in [(0, 1), (1, 0), (4097, 1), (1, 4097), (2048, 2049), (u32::MAX, u32::MAX)] {
            assert!(recipe.render(w, h, &|| panic!("size check ran late")).is_none());
        }
        assert!(recipe.render(2560, 1440, &|| true).is_none());
        let checks = Cell::new(0);
        assert!(
            recipe
                .render(320, 180, &|| {
                    checks.set(checks.get() + 1);
                    checks.get() == 9
                })
                .is_none()
        );
        assert_eq!(checks.get(), 9);
        assert_eq!(recipe.render(1, 1, &|| false).unwrap().len(), 4);
    }
}

#[test]
fn recipe_fields_require_names_a_supported_version_and_six_digit_hex_swatches() {
    let recipe = study(Generator::Landscape);
    let original = serde_json::to_value(recipe).unwrap();
    let settings = &original["settings"];
    let colors = &original["colors"];
    let mut invalid = vec![
        json!([1, settings, colors]),
        json!({"version":1,"settings":["landscape",104729,"right","medium","medium"],"colors":colors}),
        json!({"version":1,"settings":settings,"colors":["#123456","#fffaaa","#222222","#00ff00","#ff0000","#0000ff"]}),
        json!({"version":2,"settings":settings,"colors":colors}),
    ];
    for color in ["abc123", " #123456", "#abc", "#000011\n"] {
        let mut value = original.clone();
        value["colors"]["blue"] = json!(color);
        invalid.push(value);
    }
    for value in &invalid {
        assert!(
            Recipe::decode(value.to_string().as_bytes()).is_err(),
            "accepted {value}"
        );
        assert!(
            serde_json::from_value::<Recipe>(value.clone()).is_err(),
            "deserialized {value}"
        );
    }
    let duplicate = original
        .to_string()
        .replacen("\"seed\":104729", "\"seed\":1,\"seed\":104729", 1);
    assert_ne!(duplicate, original.to_string());
    assert!(Recipe::decode(duplicate.as_bytes()).is_err());
    let mut uppercase = original.clone();
    uppercase["colors"]["accent"] = json!(colors["accent"].as_str().unwrap().to_ascii_uppercase());
    assert_eq!(Recipe::decode(uppercase.to_string().as_bytes()).unwrap(), recipe);
}
