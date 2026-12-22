// SPDX-License-Identifier: MIT

use super::*;
use crate::appearance::profiles::{self, ProfileApplyArgs, ProfileCompareArgs, ProfileSaveArgs};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

fn fixture(label: &str) -> Fixture {
    let mut fx = Fixture::new(label);
    save_own_themes(&fx);
    let art = fx.root.join("art");
    fs::create_dir(&art).unwrap();
    for wallpaper in Wallpaper::ALL {
        fs::write(art.join(wallpaper.background_filename()), ONE_BLUE_PIXEL_PNG).unwrap();
    }
    fx.paths = AppearancePaths::from(&fx.paths.theme_store().with_fixture_art(art));
    fx
}

fn files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        for item in fs::read_dir(folder).unwrap() {
            let path = item.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                files.insert(path.clone(), fs::read(path).unwrap());
            }
        }
    }
    files
}

fn save(fx: &Fixture, name: &str) {
    let current = revision(fx);
    profiles::save(
        &fx.paths,
        &ProfileSaveArgs {
            name: name.into(),
            expected_revision: Some(current.choice().revision()),
        },
    )
    .unwrap();
    assert_eq!(revision(fx), current);
}

fn resolved(mut appearance: Value) -> Value {
    for key in [
        "revision",
        "wallpaper_revision",
        "background_revision",
        "applications",
        "warnings",
    ] {
        appearance.as_object_mut().unwrap().remove(key);
    }
    appearance
}

#[test]
fn two_saved_profiles_compare_without_writes_apply_as_reviewed_and_undo_as_one_change() {
    let fx = fixture("profiles");
    let act = |thing, action, input| run_json(thing, action, input, &fx.paths).unwrap().1;
    let bundles = fx.paths.theme_store().user_themes_dir();
    let originals = files(&bundles);
    apply_theme(&fx.paths, "fixture", Some("first.png")).unwrap();
    act(
        "appearance",
        "set",
        json!({"accent":"#ff8c42","visuals":{"style":"sharp","density":"compact"},"typography":{"pairing":"modern"}}),
    );
    let blue = wallpaper_pixels(&fx);
    save(&fx, "Dusk");
    act(
        "appearance",
        "set",
        json!({
            "theme":"light","visuals":{"style":"soft","density":"spacious"},"text_size":18,
            "accent":"#4688aa", "lock_accent":true,"high_contrast":true,
            "apps":{"editor":"always-dark","foot":"installed:nord","ghostty":"leave-unchanged"}
        }),
    );
    let before = act("appearance", "get", json!({}));
    let revision = before["revision"].as_u64().unwrap();
    act(
        "profile",
        "save",
        json!({"name":"Day shift","expected_revision":revision}),
    );
    let unchanged = files(&fx.root);
    let list = act("profile", "list", json!({}));
    assert_eq!(list["profiles"][0]["name"], "Dusk");
    assert_eq!(list["profiles"][1]["name"], "Day shift");
    let review = act("profile", "compare", json!({"from":"Day shift","to":"Dusk"}));
    assert_eq!(review["revision"], revision);
    assert_eq!(resolved(review["from"]["appearance"].clone()), resolved(before.clone()));
    let choices = &review["to"]["appearance"];
    assert_eq!(choices["theme_accent"], "#ff8c42");
    assert_eq!(choices["accent"]["choice_source"], "locked");
    assert_eq!(choices["accent"]["choice"], before["accent"]["choice"]);
    for key in ["high_contrast", "reduced_motion", "text_size", "studio"] {
        assert_eq!(choices[key], before[key]);
    }
    for app in ["editor", "foot", "ghostty"] {
        assert_eq!(choices["apps"][app]["choice"], before["apps"][app]["choice"]);
    }
    let labels: Vec<_> = review["differences"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["label"].as_str().unwrap())
        .collect();
    for label in [
        "Theme",
        "Variant",
        "Style",
        "Density",
        "Wallpaper",
        "Accent",
        "Interface font",
    ] {
        assert!(labels.contains(&label), "{labels:?}");
    }
    assert_eq!(files(&fx.root), unchanged);
    let comparison = profiles::compare(
        &fx.paths,
        &ProfileCompareArgs {
            from: Some("Day shift".into()),
            to: "Dusk".into(),
        },
    )
    .unwrap();
    assert_eq!(json!(comparison), review);
    let saved = profiles::apply(
        &fx.paths,
        &ProfileApplyArgs {
            name: "Dusk".into(),
            review: comparison.to.review,
        },
    )
    .unwrap();
    assert_eq!(saved.appearance.revision, revision + 1);
    assert_eq!(get(&fx.paths).unwrap(), saved.appearance);
    assert_eq!(resolved(json!(saved.appearance)), resolved(choices.clone()));
    assert_eq!(wallpaper_pixels(&fx), blue);
    let undo = act(
        "theme",
        "undo",
        json!({"revision":revision+1,"expected_revision":revision+1}),
    );
    assert_eq!(undo["status"], "applied");
    let after = act("appearance", "get", json!({}));
    assert_eq!(after["revision"], revision + 2);
    assert_eq!(resolved(after), resolved(before));
    assert_eq!(files(&bundles), originals);
    assert_eq!(act("profile", "list", json!({}))["profiles"], list["profiles"]);
}

#[test]
fn a_renamed_theme_keeps_its_identity_but_a_stale_review_or_missing_asset_cannot_apply() {
    let fx = fixture("profile-assets");
    apply_theme(&fx.paths, "fixture", Some("second.png")).unwrap();
    save(&fx, "Evening");
    apply_theme(&fx.paths, "plain", None).unwrap();
    let store = fx.paths.theme_store();
    let dir = store.user_themes_dir().join("fixture");
    let file = dir.join("theme.json");
    let picture = dir.join("backgrounds/second.png");
    let compare = || {
        run_json("profile", "compare", json!({"to":"Evening"}), &fx.paths)
            .unwrap()
            .1["to"]
            .clone()
    };
    let apply = |review: &Value| run_json("profile", "apply", json!({"name":"Evening","review":review}), &fx.paths);
    let before = revision(&fx);
    let first = compare();
    let mut theme = store.get_theme("fixture").unwrap();
    theme.name = "Winter".into();
    fs::write(&file, serde_json::to_vec(&theme).unwrap()).unwrap();
    let renamed = compare();
    assert_eq!(renamed["renamed_from"], "Fixture");
    assert_eq!(renamed["summary"]["theme_name"], "Winter");
    assert_eq!(apply(&first["review"]).unwrap_err().kind, ErrorKind::Conflict);
    fs::write(&picture, ONE_BLUE_PIXEL_PNG).unwrap();
    assert_eq!(apply(&renamed["review"]).unwrap_err().kind, ErrorKind::Conflict);
    fs::write(&picture, b"damaged").unwrap();
    for path in [&picture, &file] {
        let snapshot = files(&fx.root);
        let missing = compare();
        assert!(missing["unavailable"].is_string(), "{missing}");
        assert!(missing["review"].is_null());
        assert!(missing["appearance"].is_null());
        assert_eq!(apply(&renamed["review"]).unwrap_err().kind, ErrorKind::Unavailable);
        assert_eq!(files(&fx.root), snapshot);
        assert_eq!(revision(&fx), before);
        fs::remove_file(path).unwrap();
    }
    assert!(compare()["unavailable"].as_str().unwrap().contains("Fixture"));
    fs::write(&file, serde_json::to_vec(&theme).unwrap()).unwrap();
    fs::write(&picture, ONE_ORANGE_PIXEL_PNG).unwrap();
    let saved = apply(&renamed["review"]).unwrap().1;
    assert_eq!(saved["theme_id"], "fixture");
    assert_eq!(revision(&fx).choice().active_without_path().theme_name, "Winter");
    assert_eq!(wallpaper_pixels(&fx).unwrap(), [200, 100, 10, 255]);
}

#[test]
fn changed_desktops_invalidate_the_review_and_a_pin_survives_an_unavailable_picture() {
    let fx = fixture("profile-pin");
    apply_theme(&fx.paths, "fixture", Some("second.png")).unwrap();
    save(&fx, "Night");
    let compare = || {
        profiles::compare(
            &fx.paths,
            &ProfileCompareArgs {
                from: None,
                to: "Night".into(),
            },
        )
        .unwrap()
        .to
    };
    let apply = |code| {
        profiles::apply(
            &fx.paths,
            &ProfileApplyArgs {
                name: "Night".into(),
                review: code,
            },
        )
    };
    apply_theme(&fx.paths, "plain", None).unwrap();
    let earlier = compare();
    let private = fx.root.join("private.png");
    fs::write(&private, ONE_BLUE_PIXEL_PNG).unwrap();
    run_json("wallpaper", "pin", json!({"path":private}), &fx.paths).unwrap();
    let before = revision(&fx);
    assert_eq!(apply(earlier.review).unwrap_err().kind, ErrorKind::Conflict);
    assert_eq!(revision(&fx), before);
    fs::remove_file(
        fx.paths
            .theme_store()
            .user_themes_dir()
            .join("fixture/backgrounds/second.png"),
    )
    .unwrap();
    let pinned = compare();
    assert!(pinned.wallpaper.contains("Pinned"));
    assert!(!json!(pinned).to_string().contains("private.png"));
    let result = apply(pinned.review).unwrap();
    assert_eq!(
        result.appearance.wallpaper_revision,
        get(&fx.paths).unwrap().wallpaper_revision
    );
    assert!(result.appearance.wallpaper_pinned);
    assert_eq!(
        result.revision.choice().wallpaper_info(),
        before.choice().wallpaper_info()
    );
}

#[test]
fn invalid_inputs_collisions_and_stale_saves_do_not_replace_the_library() {
    let fx = fixture("profile-name");
    let call = |act, input| run_json("profile", act, input, &fx.paths);
    assert_eq!(call("list", json!({})).unwrap().1["profiles"], json!([]));
    save(&fx, "Morgen");
    let original = files(&fx.root);
    for (act, input) in [
        ("list", json!({"name":"Morgen"})),
        ("save", json!({"name":" Morning"})),
        ("save", json!({"name":"Two","expected_revision":null})),
        ("compare", json!({"to":"Morgen","from":null})),
        ("compare", json!({"to":"Absent"})),
        ("apply", json!({"name":"Morgen","review":null})),
        ("apply", json!({"name":"Morgen","review":"abc"})),
        ("apply", json!({"name":"Morgen","apps":{}})),
    ] {
        assert_eq!(call(act, input).unwrap_err().kind, ErrorKind::InvalidInput);
    }
    for args in [json!({"name":"MORGEN"}), json!({"name":"Two","expected_revision":10})] {
        assert_eq!(call("save", args).unwrap_err().kind, ErrorKind::Conflict);
    }
    assert_eq!(files(&fx.root), original);
}

#[test]
fn applying_the_current_design_with_the_same_picture_does_not_add_an_undo_step() {
    let fx = fixture("matching-profile");
    for (id, file) in [("fixture", "first.png"), ("fixture", "second.png")] {
        apply_theme(&fx.paths, id, Some(file)).unwrap();
        save(&fx, file);
        let before = files(&fx.root);
        let preview = profiles::compare(
            &fx.paths,
            &ProfileCompareArgs {
                from: None,
                to: file.into(),
            },
        )
        .unwrap();
        assert!(preview.to.is_current);
        assert!(preview.differences.is_empty());
        let saved = profiles::apply(
            &fx.paths,
            &ProfileApplyArgs {
                name: file.into(),
                review: preview.to.review,
            },
        )
        .unwrap();
        assert_eq!(saved.appearance.revision, preview.revision);
        assert_eq!(files(&fx.root), before);
    }
}
