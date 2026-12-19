// SPDX-License-Identifier: MIT

mod base16;
mod base24;
mod ghostty;

use super::*;
use crate::appearance::{
    ThemeTrial,
    drafts::{Draft, ImportFormat, Picture, import_palette, open_draft, save_draft},
    tests::ONE_ORANGE_PIXEL_PNG,
};
use std::{
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
};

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
    assert_eq!(report["export"], "private-pictures");
    let record = paths.config_dir().join("theme-drafts/delta/draft.json");
    let stored: serde_json::Value = serde_json::from_slice(&fs::read(record).unwrap()).unwrap();
    assert_eq!(stored["design"]["import"], *report);
    for value in ["Harbor Studio", "Sunrise collective", "CC-BY-4.0"] {
        assert!(report["credits"].as_str().unwrap().contains(value));
    }
    let message = format_human(action, &draft);
    for value in [
        "Omarchy",
        "colors.toml",
        "Focus",
        "splash_accent",
        "scripts",
        "stay private",
        "permission",
    ] {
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

fn omarchy(path: &Path) -> Result<Draft, crate::ActionError> {
    import_palette(path, Some(ImportFormat::Omarchy))
}

#[test]
fn marketplace_palettes_keep_the_direction_of_depth_and_name_their_syntax_inks() {
    use crowbar_theme::{Appearance, editing::Role, relative_luminance};
    let home = tempfile::tempdir().unwrap();
    for (slug, data, name, tone, number, comment, rising) in [
        (
            "bebop",
            include_str!("omarchy/bebop.toml"),
            "Bebop",
            Appearance::Dark,
            0xe07c3a,
            0x8c8473,
            true,
        ),
        (
            "harbor",
            include_str!("omarchy/harbor.toml"),
            "Harbor",
            Appearance::Light,
            0x9d4b25,
            0x606c68,
            true,
        ),
        (
            "coffee-day",
            include_str!("omarchy/coffee-day.toml"),
            "Coffee Day",
            Appearance::Light,
            0xb35f38,
            0x8a7a68,
            false,
        ),
    ] {
        let root = home.path().join(format!("omarchy-{slug}-theme"));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("colors.toml"), data).unwrap();
        fs::write(
            root.join("LICENSE"),
            "MIT License\n\nCopyright (c) Palette Authors\n\nOther terms",
        )
        .unwrap();
        let draft = omarchy(&root).unwrap();
        assert_eq!(draft.name, name);
        assert_eq!(draft.variant, tone);
        let c = draft.colors();
        assert_eq!(c.inks().number, number);
        assert_eq!(c.inks().comment, comment);
        assert_eq!(draft.plan.follows(tone, Role::Comment), Some("Muted"));
        let [base, panel, raised] = [c.canvas, c.surface, c.surface_elevated].map(relative_luminance);
        assert!(if rising {
            base < panel && panel < raised
        } else {
            base > panel && panel > raised
        });
        let report = serde_json::to_value(draft.import_report()).unwrap();
        assert_eq!(
            report["credits"],
            "Omarchy · MIT License · Copyright (c) Palette Authors"
        );
        assert!(report["source"].as_str().unwrap().contains(name));
        let mapping = report["mapping"]["desktop"].as_str().unwrap();
        assert!(mapping.contains("orange → Number"));
        assert!(!report["skipped"].as_str().unwrap().contains("orange"));
        assert!(report["skipped"].as_str().unwrap().contains("light_foreground"));
        assert!(report["inferred"].as_str().unwrap().contains("Comment"));
        if slug == "coffee-day" {
            assert_eq!(c.surface_elevated, 0xded2be);
            assert_eq!(c.inks().punctuation, 0x6b4227);
            assert!(mapping.contains("darker_background → Elevated"));
        }
    }
}

#[test]
fn slugs_without_a_theme_name_use_the_same_fallback_in_the_draft_and_report() {
    let home = tempfile::tempdir().unwrap();
    for slug in ["omarchy--theme", "omarchy-_-theme", "omarchy-__--_-theme"] {
        let root = home.path().join(slug);
        fs::create_dir(&root).unwrap();
        fs::write(root.join("colors.toml"), LEGACY).unwrap();
        let draft = omarchy(&root).unwrap();
        assert_eq!(draft.name, "Imported colors");
        assert_eq!(
            draft.import_report().unwrap().rows()[0].1,
            "Omarchy · Imported colors · colors.toml"
        );
    }
}

#[test]
fn explicit_mode_wins_over_a_legacy_marker_then_luminance_breaks_the_tie() {
    use crowbar_theme::Appearance;
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("colors.toml");
    let marker = home.path().join("light.mode");
    fs::write(&marker, "").unwrap();
    fs::write(&file, CURRENT).unwrap();
    assert_eq!(omarchy(&file).unwrap().variant, Appearance::Dark);
    fs::write(&file, CURRENT.replace("mode = \"dark\"", "")).unwrap();
    let light = omarchy(&file).unwrap();
    assert_eq!(light.variant, Appearance::Light);
    assert!(
        serde_json::to_string(light.import_report().unwrap())
            .unwrap()
            .contains("light.mode")
    );
    fs::remove_file(marker).unwrap();
    assert_eq!(omarchy(&file).unwrap().variant, Appearance::Dark);
}

#[test]
fn an_explicit_license_keeps_the_notice_copyright_without_repeating_the_title() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("colors.toml");
    fs::write(&file, format!("{LEGACY}\nlicense = 'MIT'")).unwrap();
    fs::write(
        home.path().join("LICENSE"),
        "MIT License\nCopyright (c) Palette Authors",
    )
    .unwrap();
    let draft = omarchy(&file).unwrap();
    let report = serde_json::to_value(draft.import_report()).unwrap();
    assert_eq!(report["credits"], "Omarchy · MIT · Copyright (c) Palette Authors");
}

#[test]
fn every_license_notice_must_be_plain_text_even_with_embedded_metadata() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("colors.toml");
    for palette in [CURRENT, LEGACY] {
        fs::write(&file, palette).unwrap();
        for bytes in [b"\xff".as_slice(), b"MIT\0License", b" \n#!/bin/sh", b"MIT\x1b[0m"] {
            fs::write(home.path().join("LICENSE"), bytes).unwrap();
            assert!(omarchy(&file).is_err(), "{bytes:?}");
        }
    }
}

#[test]
fn optional_notices_cannot_leak_paths_or_addresses_or_overflow_the_public_credit() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("colors.toml");
    let license = home.path().join("LICENSE");
    fs::write(&file, LEGACY).unwrap();
    for notice in [
        "MIT License\nCopyright (c) unused@example.org".into(),
        "MIT License\nCopyright /unused/path".into(),
        format!("MIT License\nCopyright {}", "é".repeat(112)),
    ] {
        fs::write(&license, notice).unwrap();
        let report = serde_json::to_value(omarchy(&file).unwrap().import_report()).unwrap();
        assert_eq!(report["credits"], "Omarchy · MIT License");
    }
    let linked = home.path().join("other");
    fs::write(&linked, "MIT License").unwrap();
    for name in ["LICENSE", "light.mode"] {
        let path = home.path().join(name);
        let _ = fs::remove_file(&path);
        symlink(&linked, &path).unwrap();
        assert!(omarchy(&file).is_err());
        fs::remove_file(&path).unwrap();
        fs::hard_link(&linked, &path).unwrap();
        assert!(omarchy(&file).is_err());
        fs::remove_file(path).unwrap();
    }
}

#[test]
fn named_omarchy_colors_take_precedence_over_numbered_fallbacks_and_accept_short_names() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("colors.toml");
    fs::write(&file, include_str!("omarchy/mixed.toml")).unwrap();
    let draft = omarchy(&file).unwrap();
    let colors = draft.colors();
    assert_eq!(
        (colors.canvas, colors.text, colors.accent),
        (0x101820, 0xf3f8fc, 0x4f8dcc)
    );
    assert_eq!(
        (colors.ansi[0], colors.ansi[7], colors.ansi[4]),
        (colors.canvas, colors.text, colors.accent)
    );
    assert_eq!((colors.surface, colors.muted), (0x19242e, 0xbbcdda));
    assert_eq!(colors.ansi[1], 0xff9988);
    assert_eq!(colors.ansi[5], 0xcbb9ed);
    assert_eq!(colors.ansi[8], 0x62676b);
    assert_eq!(colors.ansi[13], 0xfefaff);
    assert_eq!(colors.ansi[15], 0xfefefe);
    let report = serde_json::to_value(draft.import_report().unwrap()).unwrap();
    let skipped = report["skipped"].as_str().unwrap();
    for field in ["color0", "color1", "color4", "color7", "hook"] {
        assert!(skipped.contains(field), "{skipped}");
    }
    assert!(!report.to_string().contains("unused"));
    assert!(report["inferred"].as_str().unwrap().contains("ANSI 2"));
}

#[test]
fn invalid_oversized_and_nested_palettes_create_no_draft_and_echo_no_values() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let file = home.path().join("colors.toml");
    let refused = || {
        let args = json!({"name":"Oar","import":{"format":"omarchy","path":file}});
        let err = run_json("theme", "create", args, &paths).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
        assert!(!err.to_string().contains("unused"));
        assert!(!paths.config_dir().exists());
    };
    refused();
    for input in [
        String::new(),
        include_str!("omarchy/invalid.toml").into(),
        CURRENT.replace("#8EDCED", "unused"),
        CURRENT.replace("\"#8EDCED\"", "false"),
        CURRENT.replace("dark\"", "automatic\""),
        CURRENT.replace("Harbor Studio", "unused/folder"),
        CURRENT.replace("Harbor Studio", "unused@elsewhere"),
        CURRENT.replace("Harbor Studio", "unused\\u001b"),
        CURRENT.replace("Harbor Studio", &"a".repeat(129)),
        format!("{CURRENT}accent = '#112244'"),
        format!("{CURRENT}theme.app = 'unused'"),
        format!("{CURRENT}app = {{ value = 'unused' }}"),
        format!("{CURRENT}values = {}{}", "[".repeat(512), "]".repeat(512)),
        format!("{CURRENT}{} = 3", "x".repeat(33)),
        format!(
            "{CURRENT}{}",
            (0..129)
                .map(|i| format!("entry{i}=true\n"))
                .collect::<Vec<_>>()
                .join("")
        ),
        format!("{CURRENT}#{}", "x".repeat(256 * 1024)),
        format!("#!/bin/false\n{CURRENT}"),
        format!("{CURRENT}#\0"),
        "background='#000011'\nforeground='#eeeeee'".into(),
    ] {
        fs::write(&file, input).unwrap();
        refused();
    }
    fs::write(&file, [0xff, 0xff]).unwrap();
    refused();
    let mut data = format!("{CURRENT}#");
    data.push_str(&"x".repeat(256 * 1024 - data.len()));
    fs::write(&file, &data).unwrap();
    assert!(omarchy(&file).is_ok());
    fs::write(&file, format!("{data}x")).unwrap();
    refused();
}

#[test]
fn omarchy_checks_labels_and_mapped_colors_before_trimming_spaces() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("colors.toml");
    for value in [
        "Estuary",
        "Harbor Studio",
        "Sunrise collective",
        "CC-BY-4.0",
        "dark",
        "#8EDCED",
    ] {
        let original = format!("\"{value}\"");
        let check = |left: &str, right: &str| {
            let data = CURRENT.replace(&original, &format!("\"{left}{value}{right}\""));
            fs::write(&file, data).unwrap();
            omarchy(&file)
        };
        let plain = check("", "").unwrap();
        let spaced = check("  ", "  ").unwrap();
        assert_eq!(plain.import_report(), spaced.import_report());
        assert_eq!(plain.colors(), spaced.colors());
        for control in [r"\t", r"\n", r"\r", r"\u0085", r"\u2028", r"\u2029"] {
            assert!(check(control, "").is_err(), "{value} with a leading {control}");
            assert!(check("", control).is_err(), "{value} with a trailing {control}");
        }
    }
}

#[test]
fn import_refuses_links_and_special_permissions_and_treats_execute_bits_as_data_only() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("theme");
    let folder = root.join("backgrounds");
    fs::create_dir_all(&folder).unwrap();
    let file = root.join("colors.toml");
    let picture = folder.join("view.png");
    let notice = root.join("LICENSE");
    let marker = root.join("light.mode");
    fs::write(&file, CURRENT).unwrap();
    fs::write(&picture, ONE_BLUE_PIXEL_PNG).unwrap();
    fs::write(&notice, "MIT License").unwrap();
    fs::write(&marker, "").unwrap();
    let refused = || assert!(omarchy(&root).is_err());
    let alias = home.path().join("alias");
    symlink(&root, &alias).unwrap();
    for path in [
        alias.clone(),
        alias.join("colors.toml"),
        root.join("../theme"),
        root.join("install.sh"),
    ] {
        assert!(omarchy(&path).is_err());
    }
    fs::remove_file(&alias).unwrap();
    for path in [&file, &picture, &notice, &marker] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        let draft = omarchy(&root).unwrap();
        assert_eq!(draft.pictures().len(), 1);
        assert!(
            serde_json::to_string(draft.import_report().unwrap())
                .unwrap()
                .contains("executable")
        );
        fs::set_permissions(path, fs::Permissions::from_mode(0o4600)).unwrap();
        refused();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::hard_link(path, &alias).unwrap();
        refused();
        fs::remove_file(&alias).unwrap();
    }
    for path in [&file, &picture, &folder] {
        fs::rename(path, &alias).unwrap();
        symlink(&alias, path).unwrap();
        refused();
        fs::remove_file(path).unwrap();
        fs::rename(&alias, path).unwrap();
    }
    for name in [".hidden.png", "bad:name.png", "bad\nname.png"] {
        let bad = folder.join(name);
        fs::rename(&picture, &bad).unwrap();
        refused();
        fs::rename(&bad, &picture).unwrap();
    }
    fs::write(&picture, &ONE_BLUE_PIXEL_PNG[..16]).unwrap();
    refused();
    fs::File::create(&picture)
        .unwrap()
        .set_len(64 * 1024 * 1024 + 1)
        .unwrap();
    refused();
    fs::remove_file(&picture).unwrap();
    fs::create_dir(&picture).unwrap();
    refused();
}

#[test]
fn backgrounds_have_separate_picture_and_directory_limits_and_never_recurse() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let folder = root.join("backgrounds");
    fs::create_dir_all(folder.join("nested")).unwrap();
    fs::write(folder.join("nested/bad.png"), "unused").unwrap();
    fs::write(root.join("colors.toml"), LEGACY).unwrap();
    for i in 0..16 {
        fs::write(folder.join(format!("{i:02}.PNG")), ONE_BLUE_PIXEL_PNG).unwrap();
    }
    let extras = [
        "another.png",
        "last.png",
        "film.mp4",
        "movie.WEBM",
        "loop.MOV",
        "dusk.mkv",
        "00-wrong.jpg",
    ];
    for name in extras {
        fs::write(folder.join(name), ONE_ORANGE_PIXEL_PNG).unwrap();
    }
    let draft = omarchy(root).unwrap();
    let names = draft.pictures().iter().map(Picture::name).collect::<Vec<_>>();
    assert_eq!(names, (0..16).map(|i| format!("{i:02}.PNG")).collect::<Vec<_>>());
    let report = serde_json::to_value(draft.import_report()).unwrap();
    for label in [
        "Video wallpapers (4)",
        "Beyond 16 wallpapers (2)",
        "Mismatched extensions (1)",
        "Other background entries (1)",
    ] {
        assert!(report["skipped"].as_str().unwrap().contains(label), "{report}");
    }
    for name in extras {
        fs::remove_file(folder.join(name)).unwrap();
    }
    for i in 0..47 {
        fs::write(folder.join(format!("setting-{i}")), "unused").unwrap();
    }
    assert_eq!(omarchy(root).unwrap().pictures().len(), 16);
    fs::write(folder.join("one-more"), "unused").unwrap();
    assert!(omarchy(root).is_err());
}

#[test]
fn skipped_mismatches_still_count_against_the_combined_picture_budget() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("backgrounds");
    fs::create_dir(&folder).unwrap();
    fs::write(home.path().join("colors.toml"), LEGACY).unwrap();
    for file in ["1.jpg", "2.jpg"] {
        let path = folder.join(file);
        fs::write(&path, ONE_BLUE_PIXEL_PNG).unwrap();
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_len(64 * 1024 * 1024)
            .unwrap();
    }
    assert!(omarchy(home.path()).unwrap().pictures().is_empty());
    fs::write(folder.join("3.png"), ONE_BLUE_PIXEL_PNG).unwrap();
    assert!(omarchy(home.path()).is_err());
}

#[test]
fn cancellation_after_staging_still_leaves_no_private_draft() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let file = home.path().join("colors.toml");
    fs::write(&file, CURRENT).unwrap();
    let args = serde_json::from_value(json!({"name":"Bay","import":{"format":"omarchy","path":file}})).unwrap();
    let directory = paths.config_dir().join("theme-drafts");
    let cancelled = || directory.exists();
    assert_eq!(
        super::super::create(&paths, &args, &cancelled).unwrap_err().kind,
        ErrorKind::Conflict
    );
    assert_eq!(fs::read_dir(directory).unwrap().count(), 0);
    assert!(paths.theme_store().saved_appearance().unwrap().is_none());
}

#[test]
fn a_changed_picture_cannot_replace_the_preview_during_save() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let folder = home.path().join("backgrounds");
    fs::create_dir(&folder).unwrap();
    fs::write(home.path().join("colors.toml"), CURRENT).unwrap();
    let file = folder.join("dawn.png");
    fs::write(&file, ONE_BLUE_PIXEL_PNG).unwrap();
    let draft = omarchy(home.path()).unwrap();
    assert!(draft.saved().is_none());
    assert!(!paths.config_dir().exists());
    fs::write(&file, ONE_ORANGE_PIXEL_PNG).unwrap();
    assert_eq!(save_draft(&paths, &draft).unwrap_err().kind, ErrorKind::Conflict);
    assert!(open_draft(&paths, "estuary").is_err());
    assert!(paths.theme_store().saved_appearance().unwrap().is_none());
    fs::write(&file, ONE_BLUE_PIXEL_PNG).unwrap();
    let saved = save_draft(&paths, &draft).unwrap();
    assert!(saved.unchanged());
    assert_eq!(saved.import_report(), draft.import_report());
}

#[test]
fn all_128_fields_fit_the_report_at_the_longest_allowed_key_length() {
    use std::fmt::Write;
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("colors.toml");
    let mut data = String::from("background='#101320'\nforeground='#fafafa'\naccent='#aaccbb'\n");
    for i in 0..125 {
        writeln!(data, "{i:032}=true").unwrap();
    }
    fs::write(&file, &data).unwrap();
    let draft = omarchy(&file).unwrap();
    let details = serde_json::to_value(draft.import_report().unwrap()).unwrap();
    let skipped = details["skipped"].as_str().unwrap();
    for i in 0..125 {
        assert!(skipped.contains(&format!("{i:032}")));
    }
    fs::write(&file, format!("{data}extra=true")).unwrap();
    assert!(omarchy(&file).is_err());
}
