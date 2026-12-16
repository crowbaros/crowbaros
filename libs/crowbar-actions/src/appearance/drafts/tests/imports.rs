// SPDX-License-Identifier: MIT

use super::*;
use crate::appearance::{ThemeTrial, drafts::open_draft, tests::ONE_ORANGE_PIXEL_PNG};
use std::os::unix::fs::PermissionsExt;

const CURRENT: &str = include_str!("omarchy/colors.toml");
const LEGACY: &str = include_str!("omarchy/legacy.toml");

#[test]
fn omarchy_keeps_the_palette_credits_and_two_pictures_in_an_editable_private_copy() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let root = home.path().join("palette");
    let art = root.join("backgrounds");
    fs::create_dir_all(art.join("loops")).unwrap();
    fs::write(root.join("colors.toml"), CURRENT).unwrap();
    fs::write(art.join("2-bay.png"), ONE_ORANGE_PIXEL_PNG).unwrap();
    fs::write(art.join("1-shore.png"), ONE_BLUE_PIXEL_PNG).unwrap();
    fs::write(root.join("neovim.lua"), "error('unread')").unwrap();
    let marker = home.path().join("ran");
    for path in [root.join("install.sh"), art.join("setup.sh")] {
        fs::write(&path, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let run = |act, args| run_json("theme", act, args, &paths).unwrap();
    let before = run("list", json!({})).1;
    let (action, draft) = run(
        "create",
        json!({"name":"Delta","import":{"format":"omarchy","path":root}}),
    );
    assert!(!marker.exists());
    assert_eq!(draft["pictures"], 2);
    assert_eq!(draft["selected"], 0);
    assert_eq!(draft["accent"], "#8edced");
    let report = &draft["import"];
    assert!(report["source"].as_str().unwrap().contains("Estuary"));
    for value in ["Harbor Studio", "Sunrise collective", "CC-BY-4.0"] {
        assert!(report["credits"].as_str().unwrap().contains(value));
    }
    let message = format_human(action, &draft);
    for value in ["Omarchy", "colors.toml", "Focus", "splash_accent", "scripts", "private"] {
        assert!(message.contains(value), "{message}");
    }
    assert!(!draft.to_string().contains(home.path().to_str().unwrap()));
    assert_eq!(run("list", json!({})).1, before);
    assert_eq!(fs::read_to_string(root.join("colors.toml")).unwrap(), CURRENT);
    fs::remove_dir_all(root).unwrap();
    let saved = open_draft(&paths, "delta").unwrap();
    let colors = saved.colors();
    assert_eq!(
        (colors.canvas, colors.text, colors.accent),
        (0x101820, 0xf3f8fc, 0x8edced)
    );
    assert_eq!((colors.surface, colors.muted), (0x19242e, 0xbbcdda));
    assert_eq!(colors.inks().selection, 0x375774);
    assert_eq!(
        colors.ansi,
        [
            0x101820, 0xff9988, 0x90e4ac, 0xffd280, 0xa6ceff, 0xd9baff, 0x8edced, 0xf3f8fc, 0x8296a2, 0xffa9a1,
            0xb3ffc7, 0xfff7bd, 0xa6deff, 0xfbdfff, 0xacfafa, 0xfefefe
        ]
    );
    let review = saved.saved().unwrap().review(saved.variant).unwrap();
    let trial = ThemeTrial::stage_draft(&paths, &review).unwrap();
    assert_eq!(trial.design().colors, colors);
    assert_eq!(&trial.pixels().unwrap()[32..], &[10, 100, 200, 255]);
    let edit = json!({"id":"delta","expected_revision":1,"select":1,
        "color":{"action":"set","role":"accent","value":"#51bb89"}});
    let (_, edited) = run("edit", edit);
    assert_eq!(edited["import"], *report);
    assert!(ThemeTrial::stage_draft(&paths, &review).is_err());
    let inspected = run("drafts", json!({"colors":"delta"})).1;
    assert_eq!(inspected["drafts"][0]["import"], *report);
    assert_eq!(inspected["colors"]["roles"]["accent"]["value"], "#51bb89");
    assert_eq!(run("list", json!({})).1, before);
    run("save", json!({"id":"delta","expected_revision":2}));
    let store = paths.theme_store();
    let theme = store.get_theme("delta").unwrap();
    assert_eq!(theme.colors.accent, 0x51bb89);
    assert_eq!(theme.credits.as_deref(), report["credits"].as_str());
    assert_eq!(theme.backgrounds.len(), 2);
    let first = store
        .resolve_background_path(&theme, Some(&theme.backgrounds[0]))
        .unwrap();
    assert_eq!(fs::read(first).unwrap(), ONE_ORANGE_PIXEL_PNG);
    assert_eq!(run("list", json!({})).1["active"], before["active"]);
    assert!(!store.appearance_directory().join("active.json").exists());
}

#[test]
fn a_numbered_omarchy_palette_without_backgrounds_has_a_deterministic_light_draft() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let file = home.path().join("colors.toml");
    fs::write(&file, LEGACY).unwrap();
    let mut reports = Vec::new();
    for i in 0..70 {
        fs::write(home.path().join(format!("unrelated-{i}")), "ignored").unwrap();
    }
    for name in ["Paper", "Sand"] {
        let (_, info) = run_json(
            "theme",
            "create",
            json!({"name":name,"import":{"format":"omarchy","path":file}}),
            &paths,
        )
        .unwrap();
        assert_eq!(info["variant"], "light");
        assert_eq!(info["accent"], "#195595");
        assert_eq!(info["pictures"], 0);
        assert!(info["selected"].is_null());
        let report = &info["import"];
        assert!(report["inferred"].as_str().unwrap().contains("Accent"));
        assert!(report["skipped"].as_str().unwrap().contains("No backgrounds"));
        assert!(report["skipped"].as_str().unwrap().contains("cursor"));
        let draft = open_draft(&paths, info["id"].as_str().unwrap()).unwrap();
        let colors = draft.colors();
        assert_eq!(
            colors.ansi,
            [
                0xfaf7ed, 0x971003, 0x015425, 0x613410, 0x195595, 0x726193, 0x005781, 0x181c1a, 0x686865, 0x812322,
                0x284113, 0x633011, 0x336699, 0x702368, 0x056764, 0x141010
            ]
        );
        assert_eq!(colors.inks().selection, 0xbac8d2);
        reports.push((colors, report.clone()));
    }
    assert_eq!(reports[0], reports[1]);
}
