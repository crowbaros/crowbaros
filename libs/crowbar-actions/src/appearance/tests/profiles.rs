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
fn a_catalog_change_under_the_same_name_is_visible_before_apply() {
    for (label, file) in [("Theme colors", "theme.json"), ("Wallpaper", "backgrounds/second.png")] {
        let fx = fixture("profile-edition");
        apply_theme(&fx.paths, "fixture", Some("second.png")).unwrap();
        save(&fx, "Evening");
        let store = fx.paths.theme_store();
        let path = store.user_themes_dir().join("fixture").join(file);
        if file == "theme.json" {
            let mut theme = store.get_theme("fixture").unwrap();
            theme.colors.canvas ^= 1;
            fs::write(path, serde_json::to_vec(&theme).unwrap()).unwrap();
        } else {
            fs::write(path, ONE_BLUE_PIXEL_PNG).unwrap();
        }
        let before = revision(&fx);
        let comparison = profiles::compare(
            &fx.paths,
            &ProfileCompareArgs {
                from: None,
                to: "Evening".into(),
            },
        )
        .unwrap();
        assert!(!comparison.to.is_current);
        assert!(comparison.to.review.is_some());
        assert!(
            comparison
                .differences
                .iter()
                .any(|d| d.label == label && d.from != d.to),
            "{label} missing in {:?}",
            comparison.differences
        );
        assert_eq!(revision(&fx), before);
        let saved = profiles::apply(
            &fx.paths,
            &ProfileApplyArgs {
                name: "Evening".into(),
                review: comparison.to.review,
            },
        )
        .unwrap();
        assert_eq!(saved.appearance.revision, comparison.revision + 1);
        if file == "theme.json" {
            assert_ne!(saved.revision.choice().colors(), before.choice().colors());
        } else {
            assert_eq!(wallpaper_pixels(&fx).unwrap(), [10, 100, 200, 255]);
        }
    }
}

#[test]
fn profiles_resolve_same_named_artwork_in_their_own_theme() {
    let fx = fixture("profile-filenames");
    apply_theme(&fx.paths, "fixture", Some("second.png")).unwrap();
    save(&fx, "Evening");
    let path = fx.root.join("second.png");
    fs::write(&path, ONE_BLUE_PIXEL_PNG).unwrap();
    let store = fx.paths.theme_store();
    let fixture = store.get_theme("fixture").unwrap();
    store
        .save_custom_theme("Winter", fixture.colors, fixture.appearance, &[path])
        .unwrap();
    apply_theme(&fx.paths, "winter", Some("second.png")).unwrap();
    save(&fx, "Morning");
    let comparison = profiles::compare(
        &fx.paths,
        &ProfileCompareArgs {
            from: Some("Evening".into()),
            to: "Morning".into(),
        },
    )
    .unwrap();
    assert!(comparison.differences.iter().any(|d| {
        d.label == "Wallpaper" && d.from.contains("second.png") && d.to.contains("second.png") && d.from != d.to
    }));
}

#[test]
fn two_editions_with_the_same_id_preserve_the_reviewed_palette_and_picture() {
    let fx = fixture("profile-overlay");
    let store = fx.paths.theme_store();
    let installed = Theme::Light.builtin();
    let name = "hoarfrost.png";
    fs::write(fx.root.join("art").join(name), ONE_ORANGE_PIXEL_PNG).unwrap();
    apply_theme(&fx.paths, &installed.id, Some(name)).unwrap();
    save(&fx, "Installed");
    let mut copy = installed.clone();
    copy.colors = crowbar_theme::builtin::nord().colors;
    let folder = store.user_themes_dir().join(&copy.id);
    fs::create_dir_all(folder.join("backgrounds")).unwrap();
    fs::write(folder.join("theme.json"), serde_json::to_vec(&copy).unwrap()).unwrap();
    fs::write(folder.join("backgrounds").join(name), ONE_BLUE_PIXEL_PNG).unwrap();
    let personal = store.get_theme(&copy.id).unwrap();
    apply_theme(&fx.paths, &personal.id, Some(name)).unwrap();
    save(&fx, "Personal");
    let catalog = files(&folder);
    for (target, design, rgba) in [
        ("Installed", &installed, [200, 100, 10, 255]),
        ("Personal", &personal, [10, 100, 200, 255]),
    ] {
        let comparison = profiles::compare(
            &fx.paths,
            &ProfileCompareArgs {
                from: None,
                to: target.into(),
            },
        )
        .unwrap();
        assert_eq!(comparison.to.unavailable, None);
        assert!(!comparison.to.is_current);
        assert!(comparison.differences.iter().any(|d| d.label == "Wallpaper"));
        let saved = profiles::apply(
            &fx.paths,
            &ProfileApplyArgs {
                name: target.into(),
                review: comparison.to.review,
            },
        )
        .unwrap();
        assert!(saved.revision.choice().matches_theme(design));
        assert_eq!(wallpaper_pixels(&fx).unwrap(), rgba);
        assert_eq!(saved.appearance.selected_background.as_deref(), Some(name));
        assert_eq!(files(&folder), catalog);
    }
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[37; 4]).unwrap();
    let pinned = profiles::apply(
        &fx.paths,
        &ProfileApplyArgs {
            name: "Installed".into(),
            review: None,
        },
    )
    .unwrap();
    assert_eq!(wallpaper_pixels(&fx).unwrap(), [37; 4]);
    let unpinned = follow_theme_wallpaper(&fx.paths, &pinned.revision).unwrap();
    assert!(unpinned.revision.choice().matches_theme(&installed));
    assert_eq!(wallpaper_pixels(&fx).unwrap(), [200, 100, 10, 255]);
    assert_eq!(files(&folder), catalog);
}

#[test]
fn settings_can_follow_a_restored_installed_theme_beneath_a_personal_copy() {
    let fx = fixture("profile-installed-pin");
    let store = fx.paths.theme_store();
    let personal = store.user_themes_dir().join("fixture");
    let installed = fx.root.join("system-themes/fixture");
    fs::rename(&personal, &installed).unwrap();
    apply_theme(&fx.paths, "fixture", Some("second.png")).unwrap();
    let original = store.get_theme("fixture").unwrap();
    assert!(original.builtin);
    save(&fx, "Installed");
    fs::create_dir_all(personal.join("backgrounds")).unwrap();
    fs::copy(installed.join("theme.json"), personal.join("theme.json")).unwrap();
    fs::write(personal.join("backgrounds/second.png"), ONE_BLUE_PIXEL_PNG).unwrap();
    apply_theme(&fx.paths, "fixture", Some("second.png")).unwrap();
    assert!(!store.get_theme("fixture").unwrap().builtin);
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[84; 4]).unwrap();
    let applied = profiles::apply(
        &fx.paths,
        &ProfileApplyArgs {
            name: "Installed".into(),
            review: None,
        },
    )
    .unwrap();
    let expected = applied.revision;
    assert!(expected.choice().matches_theme(&original));
    assert_eq!(wallpaper_pixels(&fx).unwrap(), [84; 4]);
    let follow = PhotoEdit::follow(&fx.paths, &expected).unwrap();
    let PhotoEdit::FollowTheme {
        theme,
        background,
        digest,
    } = &follow
    else {
        panic!("Expected the installed theme picture");
    };
    assert_eq!(theme.as_ref(), &original);
    assert_eq!(
        preview_background(&fx.paths, theme, background).unwrap().digest,
        *digest
    );
    let (_, preview) = super::super::themes::preview_pixels(&fx.paths, theme, background, Some(*digest)).unwrap();
    assert_eq!(preview, *digest);
    let mut draft = expected.preferences().clone();
    draft.high_contrast = !draft.high_contrast;
    let saved = save_checked(
        &fx.paths,
        &draft,
        &expected,
        AppearanceEdits {
            photo: Some(follow),
            ..Default::default()
        },
        &NoAnimations,
    )
    .unwrap();
    assert_eq!(saved.appearance.high_contrast, draft.high_contrast);
    assert!(saved.revision.choice().matches_theme(&original));
    assert_eq!(wallpaper_pixels(&fx).unwrap(), [200, 100, 10, 255]);
}

#[test]
fn a_pin_keeps_its_picture_while_the_profile_changes_the_wallpaper_to_follow() {
    let fx = fixture("profile-follow");
    let choose = |wallpaper| {
        set(
            &fx.paths,
            &AppearanceSetArgs {
                wallpaper: Some(wallpaper),
                ..Default::default()
            },
        )
        .unwrap();
    };
    apply_theme(&fx.paths, "plain", None).unwrap();
    choose(Wallpaper::Nightwatch);
    save(&fx, "Night");
    choose(Wallpaper::SignalFeather);
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[76; 4]).unwrap();
    let pinned = wallpaper_pixels(&fx);
    let apply = || {
        let comparison = profiles::compare(
            &fx.paths,
            &ProfileCompareArgs {
                from: None,
                to: "Night".into(),
            },
        )
        .unwrap();
        assert!(comparison.to.wallpaper.contains("Nightwatch"));
        assert!(comparison.differences.iter().any(|d| d.label == "Wallpaper"));
        let saved = profiles::apply(
            &fx.paths,
            &ProfileApplyArgs {
                name: "Night".into(),
                review: comparison.to.review,
            },
        )
        .unwrap();
        assert_eq!(wallpaper_pixels(&fx), pinned);
        assert!(saved.appearance.wallpaper_pinned);
        assert_eq!(saved.appearance.wallpaper, Wallpaper::Nightwatch);
        saved
    };
    let applied = apply().appearance.revision;
    run_json(
        "theme",
        "undo",
        json!({"revision":applied,"expected_revision":applied}),
        &fx.paths,
    )
    .unwrap();
    assert_eq!(get(&fx.paths).unwrap().wallpaper, Wallpaper::SignalFeather);
    assert_eq!(wallpaper_pixels(&fx), pinned);
    let restored = follow_theme_wallpaper(&fx.paths, &apply().revision).unwrap();
    assert!(!restored.appearance.wallpaper_pinned);
    assert_eq!(restored.appearance.wallpaper, Wallpaper::Nightwatch);
}

#[test]
fn a_built_in_wallpaper_under_a_pin_has_one_name_and_stays_built_in_after_follow() {
    let fx = fixture("profile-preset-pin");
    let choose = |wallpaper| {
        set(
            &fx.paths,
            &AppearanceSetArgs {
                wallpaper: Some(wallpaper),
                ..Default::default()
            },
        )
        .unwrap();
    };
    let compare = |name: &str| {
        profiles::compare(
            &fx.paths,
            &ProfileCompareArgs {
                from: None,
                to: name.into(),
            },
        )
        .unwrap()
    };
    choose(Wallpaper::Nightwatch);
    save(&fx, "Night");
    choose(Wallpaper::SignalFeather);
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[66; 4]).unwrap();
    save(&fx, "Day");
    let day = compare("Day");
    assert!(day.to.is_current);
    assert_eq!(day.from.wallpaper, day.to.wallpaper);
    assert!(day.differences.is_empty());
    let night = compare("Night");
    let saved = profiles::apply(
        &fx.paths,
        &ProfileApplyArgs {
            name: "Night".into(),
            review: night.to.review,
        },
    )
    .unwrap();
    assert_eq!(saved.appearance.wallpaper, Wallpaper::Nightwatch);
    assert_eq!(saved.appearance.background.as_deref(), Some("nightwatch.png"));
    assert!(saved.appearance.wallpaper_pinned);
    assert!(compare("Night").differences.is_empty());
    let restored = follow_theme_wallpaper(&fx.paths, &saved.revision).unwrap();
    assert_eq!(restored.appearance.wallpaper_origin, WallpaperKind::BuiltIn);
    assert_eq!(restored.appearance.wallpaper, Wallpaper::Nightwatch);
}

#[test]
fn a_missing_desktop_wallpaper_blocks_the_preview_before_an_unrecoverable_apply() {
    let fx = fixture("profile-missing");
    apply_theme(&fx.paths, "fixture", Some("first.png")).unwrap();
    save(&fx, "Art");
    set(
        &fx.paths,
        &AppearanceSetArgs {
            wallpaper: Some(Wallpaper::Nightwatch),
            ..Default::default()
        },
    )
    .unwrap();
    fs::remove_file(fx.paths.theme_store().wallpaper_path(Wallpaper::Nightwatch)).unwrap();
    let before = files(&fx.root);
    let preview = profiles::compare(
        &fx.paths,
        &ProfileCompareArgs {
            from: None,
            to: "Art".into(),
        },
    )
    .unwrap();
    assert!(
        preview
            .to
            .unavailable
            .as_deref()
            .is_some_and(|message| message.contains("undo"))
    );
    assert!(preview.to.review.is_none());
    assert_eq!(files(&fx.root), before);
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
fn a_following_app_names_the_design_on_each_side_even_when_a_variant_is_missing() {
    let fx = fixture("profile-app-labels");
    run_json(
        "appearance",
        "set",
        json!({"apps":{"editor":"always-light"}}),
        &fx.paths,
    )
    .unwrap();
    save(&fx, "Light");
    apply_theme(&fx.paths, "nord", None).unwrap();
    let preview = profiles::compare(
        &fx.paths,
        &ProfileCompareArgs {
            from: None,
            to: "Light".into(),
        },
    )
    .unwrap();
    let diff = preview.differences.iter().find(|d| d.label == "Editor");
    assert!(
        diff.is_some_and(|d| d.from == "Nord" && d.to == "Nullkeel Light"),
        "{:?}",
        preview.differences
    );
}

#[test]
fn a_preset_visited_between_uses_of_the_same_theme_picture_needs_no_apply() {
    let fx = fixture("profile-preset-since");
    apply_theme(&fx.paths, "fixture", Some("first.png")).unwrap();
    save(&fx, "Work");
    set(
        &fx.paths,
        &AppearanceSetArgs {
            wallpaper: Some(Wallpaper::Nightwatch),
            ..Default::default()
        },
    )
    .unwrap();
    apply_theme(&fx.paths, "fixture", Some("first.png")).unwrap();
    for pinned in [false, true] {
        if pinned {
            set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[22; 4]).unwrap();
        }
        let original = revision(&fx);
        assert_eq!(original.choice().preferences().wallpaper, Wallpaper::Nightwatch);
        let comparison = profiles::compare(
            &fx.paths,
            &ProfileCompareArgs {
                from: None,
                to: "Work".into(),
            },
        )
        .unwrap();
        assert!(comparison.differences.is_empty(), "{:?}", comparison.differences);
        assert!(comparison.to.is_current);
        let saved = profiles::apply(
            &fx.paths,
            &ProfileApplyArgs {
                name: "Work".into(),
                review: comparison.to.review,
            },
        )
        .unwrap();
        assert_eq!(saved.revision, original);
    }
}

#[test]
fn a_design_without_artwork_and_the_preset_can_share_one_wallpaper() {
    let fx = fixture("profile-shared-preset");
    save(&fx, "Dark");
    apply_theme(&fx.paths, "plain", None).unwrap();
    for pinned in [false, true] {
        if pinned {
            set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[33; 4]).unwrap();
        }
        let comparison = profiles::compare(
            &fx.paths,
            &ProfileCompareArgs {
                from: None,
                to: "Dark".into(),
            },
        )
        .unwrap();
        assert!(!comparison.to.is_current);
        assert_eq!(comparison.from.wallpaper, comparison.to.wallpaper);
        assert!(
            !comparison.differences.iter().any(|d| d.label == "Wallpaper"),
            "{:?}",
            comparison.differences
        );
    }
}

#[test]
fn a_profile_that_keeps_the_current_picture_has_no_difference_when_current() {
    let fx = fixture("profile-kept-picture");
    apply_theme(&fx.paths, "fixture", Some("first.png")).unwrap();
    set(
        &fx.paths,
        &AppearanceSetArgs {
            theme: Some(Theme::Light),
            ..Default::default()
        },
    )
    .unwrap();
    save(&fx, "Kept");
    apply_theme(&fx.paths, "fixture", Some("first.png")).unwrap();
    let comparison = profiles::compare(
        &fx.paths,
        &ProfileCompareArgs {
            from: None,
            to: "Kept".into(),
        },
    )
    .unwrap();
    assert!(!comparison.to.is_current);
    assert!(
        !comparison.differences.iter().any(|d| d.label == "Wallpaper"),
        "{:?}",
        comparison.differences
    );
    set(
        &fx.paths,
        &AppearanceSetArgs {
            theme: Some(Theme::Light),
            ..Default::default()
        },
    )
    .unwrap();
    set(
        &fx.paths,
        &AppearanceSetArgs {
            wallpaper: Some(Wallpaper::SignalFeather),
            ..Default::default()
        },
    )
    .unwrap();
    let comparison = profiles::compare(
        &fx.paths,
        &ProfileCompareArgs {
            from: None,
            to: "Kept".into(),
        },
    )
    .unwrap();
    assert!(comparison.to.is_current);
    assert!(comparison.differences.is_empty(), "{:?}", comparison.differences);
    set(
        &fx.paths,
        &AppearanceSetArgs {
            theme: Some(Theme::Dark),
            ..Default::default()
        },
    )
    .unwrap();
    let comparison = profiles::compare(
        &fx.paths,
        &ProfileCompareArgs {
            from: None,
            to: "Kept".into(),
        },
    )
    .unwrap();
    assert!(!comparison.to.is_current);
    assert!(
        !comparison.differences.iter().any(|d| d.label == "Wallpaper"),
        "{:?}",
        comparison.differences
    );
}

#[test]
fn pinned_profiles_distinguish_builtin_and_bundled_wallpaper_sources() {
    let fx = fixture("profile-pinned-origins");
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[44; 4]).unwrap();
    save(&fx, "Builtin");
    apply_theme(&fx.paths, "nullkeel-dark", Some("signal-feather.png")).unwrap();
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[44; 4]).unwrap();
    let builtin = profiles::compare(
        &fx.paths,
        &ProfileCompareArgs {
            from: None,
            to: "Builtin".into(),
        },
    )
    .unwrap();
    assert!(!builtin.to.is_current, "{builtin:?}");
    let applied = profiles::apply(
        &fx.paths,
        &ProfileApplyArgs {
            name: "Builtin".into(),
            review: builtin.to.review,
        },
    )
    .unwrap();
    let restored = follow_theme_wallpaper(&fx.paths, &applied.revision).unwrap();
    assert_eq!(restored.appearance.wallpaper_origin, WallpaperKind::BuiltIn);

    let fx = fixture("profile-pinned-bundled");
    apply_theme(&fx.paths, "nullkeel-dark", Some("signal-feather.png")).unwrap();
    save(&fx, "Bundled");
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[55; 4]).unwrap();
    let bundled = profiles::compare(
        &fx.paths,
        &ProfileCompareArgs {
            from: None,
            to: "Bundled".into(),
        },
    )
    .unwrap();
    assert!(bundled.to.is_current, "{bundled:?}");
    assert!(bundled.differences.is_empty(), "{bundled:?}");

    let fx = fixture("profile-pinned-built-in-to-bundled");
    apply_theme(&fx.paths, "nullkeel-dark", Some("signal-feather.png")).unwrap();
    save(&fx, "Bundled");
    set(
        &fx.paths,
        &AppearanceSetArgs {
            wallpaper: Some(Wallpaper::SignalFeather),
            ..Default::default()
        },
    )
    .unwrap();
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[66; 4]).unwrap();
    let bundled = profiles::compare(
        &fx.paths,
        &ProfileCompareArgs {
            from: None,
            to: "Bundled".into(),
        },
    )
    .unwrap();
    assert!(!bundled.to.is_current, "{bundled:?}");
    let applied = profiles::apply(
        &fx.paths,
        &ProfileApplyArgs {
            name: "Bundled".into(),
            review: bundled.to.review,
        },
    )
    .unwrap();
    let restored = follow_theme_wallpaper(&fx.paths, &applied.revision).unwrap();
    assert_eq!(restored.appearance.wallpaper_origin, WallpaperKind::Bundled);
}

#[test]
fn a_pinned_profile_keeps_its_catalog_wallpaper_when_the_displayed_choice_differs() {
    let fx = fixture("profile-pinned-wallpaper-choice");
    set(
        &fx.paths,
        &AppearanceSetArgs {
            theme: Some(Theme::Light),
            wallpaper: Some(Wallpaper::QuietSignal),
            ..Default::default()
        },
    )
    .unwrap();
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[11; 4]).unwrap();
    set(
        &fx.paths,
        &AppearanceSetArgs {
            theme: Some(Theme::WarmPaper),
            ..Default::default()
        },
    )
    .unwrap();
    save(&fx, "Work");

    let comparison = profiles::compare(
        &fx.paths,
        &ProfileCompareArgs {
            from: None,
            to: "Work".into(),
        },
    )
    .unwrap();
    assert!(comparison.to.is_current, "{comparison:?}");
    assert!(comparison.differences.is_empty(), "{comparison:?}");
}

#[test]
fn applying_a_profile_with_unchanged_unpinned_catalog_pixels_does_not_record_a_wallpaper_change() {
    let fx = fixture("profile-unpinned-history");
    apply_theme(&fx.paths, "fixture", Some("first.png")).unwrap();
    save(&fx, "Work");
    run_json("appearance", "set", json!({"visuals":{"density":"compact"}}), &fx.paths).unwrap();

    let comparison = profiles::compare(
        &fx.paths,
        &ProfileCompareArgs {
            from: None,
            to: "Work".into(),
        },
    )
    .unwrap();
    assert_eq!(
        comparison
            .differences
            .iter()
            .map(|d| d.label.as_str())
            .collect::<Vec<_>>(),
        ["Density"]
    );
    profiles::apply(
        &fx.paths,
        &ProfileApplyArgs {
            name: "Work".into(),
            review: comparison.to.review,
        },
    )
    .unwrap();
    assert_eq!(
        fx.paths.theme_store().appearance_history().unwrap()[0].fields,
        [AppearanceField::Visual(crowbar_theme::style::StyleField::Density)]
    );
}

#[test]
fn the_same_picture_from_two_sources_names_the_origin_of_each() {
    let fx = fixture("same-artwork");
    save(&fx, "Initial");
    apply_theme(&fx.paths, "nullkeel-dark", Some("signal-feather.png")).unwrap();
    let preview = profiles::compare(
        &fx.paths,
        &ProfileCompareArgs {
            from: None,
            to: "Initial".into(),
        },
    )
    .unwrap();
    let diff = preview.differences.iter().find(|d| d.label == "Wallpaper");
    assert!(
        diff.is_some_and(|d| d.from.contains("Nullkeel") && d.to.contains("Built")),
        "{:?}",
        preview.differences
    );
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

#[test]
fn applying_a_profile_under_a_pin_does_not_record_an_unchanged_catalog_wallpaper() {
    let fx = fixture("profile-pin-history");
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[1, 2, 3, 255]).unwrap();
    apply_theme(&fx.paths, "fixture", None).unwrap();
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[11, 22, 33, 255]).unwrap();
    save(&fx, "Work");
    run_json("appearance", "set", json!({"visuals":{"density":"compact"}}), &fx.paths).unwrap();
    set_personal_wallpaper(&fx.paths, &revision(&fx), 1, 1, &[44, 55, 66, 255]).unwrap();
    let pinned = revision(&fx);

    let comparison = profiles::compare(
        &fx.paths,
        &ProfileCompareArgs {
            from: None,
            to: "Work".into(),
        },
    )
    .unwrap();
    assert_eq!(
        comparison
            .differences
            .iter()
            .map(|d| d.label.as_str())
            .collect::<Vec<_>>(),
        ["Density"]
    );
    let applied = profiles::apply(
        &fx.paths,
        &ProfileApplyArgs {
            name: "Work".into(),
            review: comparison.to.review,
        },
    )
    .unwrap();
    assert_eq!(
        fx.paths.theme_store().appearance_history().unwrap()[0].fields,
        [AppearanceField::Visual(crowbar_theme::style::StyleField::Density)]
    );

    let undone = run_json(
        "theme",
        "undo",
        json!({
            "revision": pinned.choice().revision(),
            "expected_revision": applied.appearance.revision
        }),
        &fx.paths,
    )
    .unwrap()
    .1;
    assert_eq!(undone["status"], "applied");
    assert_eq!(wallpaper_pixels(&fx), Some(vec![11, 22, 33, 255]));
}
