// SPDX-License-Identifier: MIT

use super::*;

const HARBOR: &str = include_str!("../ghostty/harbor.ghostty");
const SHELL: &str = include_str!("../ghostty/shell.conf");
const INVALID: &str = include_str!("../ghostty/invalid.ghostty");

#[test]
fn ghostty_keeps_the_indexed_palette_and_cursor_in_a_private_copy() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let live = paths.config_dir().join("ghostty.conf");
    let config = paths.xdg_config_dir().join("ghostty/config.ghostty");
    fs::create_dir_all(paths.config_dir()).unwrap();
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(&live, SHELL).unwrap();
    fs::write(&config, "config-file = ../crowbaros/ghostty.conf").unwrap();
    let file = home.path().join("Unrelated filename");
    let marker = home.path().join("ran");
    let script = home.path().join("launch");
    fs::write(&script, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let content = HARBOR.replace("unused", script.to_str().unwrap());
    fs::write(&file, &content).unwrap();
    let run = |act, args| run_json("theme", act, args, &paths).unwrap().1;
    let before = run("list", json!({}));
    let draft = run(
        "create",
        json!({"name":"Quay", "import":{"format":"ghostty","path":file}}),
    );
    assert_eq!(draft["variant"], "dark");
    assert_eq!(draft["pictures"], 0);
    let report = &draft["import"];
    assert_eq!(report["source"], "Ghostty · Harbor Light");
    assert_eq!(
        report["credits"],
        "Harbor Light · Signal House · Breakwater · CC-BY-4.0"
    );
    assert_eq!(report["export"], "private-pictures");
    assert!(report["mapping"]["desktop"].as_str().unwrap().contains("Cursor"));
    assert_eq!(
        report["mapping"]["terminal"],
        "ANSI 0–15 from palette. Selection text follows Text for contrast. Original selection text #eff7ff."
    );
    let inferred = report["inferred"].as_str().unwrap();
    for role in [
        "Muted from slot 8",
        "Focus from Accent",
        "Danger from slot 1",
        "Success from slot 2",
        "Warning from slot 3",
    ] {
        assert!(inferred.contains(role), "{role}");
    }
    for name in ["command", "config-file", "237", "selection-foreground"] {
        assert!(report["skipped"].as_str().unwrap().contains(name), "{name}");
    }
    assert!(!draft.to_string().contains(home.path().to_str().unwrap()));
    assert!(!draft.to_string().contains("Unrelated filename"));
    assert_eq!(fs::read_to_string(&file).unwrap(), content);
    fs::remove_file(file).unwrap();
    let saved = open_draft(&paths, "quay").unwrap();
    let colors = saved.colors();
    assert_eq!((colors.canvas, colors.text), (0x102133, 0xd8e9fa));
    assert_eq!(
        (colors.accent, colors.focus, colors.on_accent),
        (0x69dbcf, 0x69dbcf, 0x123140)
    );
    assert_eq!((colors.line, colors.inks().selection), (0x445d84, 0x445d84));
    assert_eq!(
        colors.ansi,
        [
            0x142539, 0xf2808d, 0x74d2a2, 0xe9be68, 0x609cee, 0xc59cee, 0x5eced0, 0xaabbce, 0x8195af, 0xffa2ad,
            0x93efbf, 0xffda8e, 0x97c5ff, 0xe2b9ff, 0x97f6f8, 0xfbfeff,
        ]
    );
    assert_eq!(
        (colors.danger, colors.success, colors.warning, colors.muted),
        (0xf2808d, 0x74d2a2, 0xe9be68, 0x8195af)
    );
    let review = saved.saved().unwrap().review(saved.variant).unwrap();
    assert_eq!(
        ThemeTrial::stage_draft(&paths, &review).unwrap().design().colors,
        colors
    );
    let args = json!({"id":"quay","expected_revision":1,"color":{"action":"set","role":"accent","value":"#ddffff"}});
    assert_eq!(run("edit", args)["import"], *report);
    let edited = open_draft(&paths, "quay").unwrap().colors();
    assert_eq!(edited.ansi, colors.ansi);
    assert_eq!(edited.on_accent, colors.on_accent);
    assert_eq!(edited.accent, 0xddffff);
    assert_eq!(run("list", json!({})), before);
    assert!(paths.theme_store().saved_appearance().unwrap().is_none());
    assert_eq!(fs::read_to_string(live).unwrap(), SHELL);
    assert_eq!(
        fs::read_to_string(config).unwrap(),
        "config-file = ../crowbaros/ghostty.conf"
    );
    assert!(!marker.exists());
}

#[test]
fn the_ghostty_picker_fills_missing_roles_without_reordering_the_palette() {
    let home = tempfile::tempdir().unwrap();
    let load = |name: &str, text: &str| {
        let file = home.path().join(name);
        fs::write(&file, text).unwrap();
        let draft = import_palette(&file, None).unwrap();
        (draft.variant, draft.colors(), draft.import_report().unwrap().clone())
    };
    let scheme = load("Shell.conf", SHELL);
    let c = &scheme.1;
    assert_eq!(scheme.0, crowbar_theme::Appearance::Light);
    assert_eq!((c.canvas, c.text, c.accent), (0xf7f2e9, 0x243441, 0x185c99));
    assert_eq!(
        (c.ansi[0], c.ansi[4], c.ansi[7], c.ansi[12]),
        (0xfffbf1, 0x185c99, 0x314152, 0x206bb0)
    );
    let report = serde_json::to_value(&scheme.2).unwrap();
    assert_eq!(report["source"], "Ghostty · Sand Dollar · No credit supplied");
    assert_eq!(report["credits"], "Sand Dollar");
    assert_eq!(
        report["mapping"]["terminal"],
        "ANSI 0, 4, 7, 12 from palette. Selection text follows Text for contrast."
    );
    for role in [
        "Tone",
        "Accent from slot 4",
        "On accent",
        "Selection",
        "Muted from Canvas and Text",
        "ANSI",
    ] {
        assert!(report["inferred"].as_str().unwrap().contains(role), "{role}");
    }
    let reversed = SHELL
        .lines()
        .rev()
        .collect::<Vec<_>>()
        .join("\r\n")
        .replace("=12=", " = 0xc = #")
        .replace("=7=", " = 0o7 = ")
        .replace("=4=", " = 0b100 = ");
    assert_eq!(load("Sand", &format!("\u{feff}{reversed}")), scheme);
    assert_eq!(load("Theme.GHOSTTY", SHELL), scheme);
}

#[test]
fn ghostty_refuses_bad_or_repeated_slots_and_missing_required_colors_without_saving() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let file = home.path().join("input.ghostty");
    for text in [
        INVALID.to_owned(),
        HARBOR.replace("12=", "-1="),
        HARBOR.replace("12=", "+1="),
        HARBOR.replace("12=", "0x100="),
        HARBOR.replace("12=", "0o9="),
        HARBOR.replace("12=", "0b="),
        HARBOR.replace("12=", "0x4="),
        HARBOR.replace("12=", "004="),
        HARBOR.replace("12=", "237="),
        HARBOR.replace("#97c5ff", "unused"),
        HARBOR.replace("#445d84", "unused"),
        HARBOR.replace("#eff7ff", "unused"),
        HARBOR.replace("#69dbcf", "unused"),
        HARBOR.replace("background = #102133", ""),
        HARBOR.replace("foreground = #d8e9fa", ""),
        format!("{HARBOR}foreground = #111111"),
        format!("{HARBOR}palette = #112233"),
        format!("#!/bin/false\n{HARBOR}"),
        format!("{HARBOR}# Author: unused"),
    ] {
        fs::write(&file, &text).unwrap();
        let err = import_palette(&file, None).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
        if text == INVALID {
            assert!(err.message.contains("0 to 255"), "{}", err.message);
        }
        let args = json!({"name":"Quay", "import":{"format":"ghostty","path":file}});
        let err = run_json("theme", "create", args, &paths).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
        assert!(!err.message.contains("unused"));
        assert!(!paths.config_dir().exists());
    }
}

#[test]
fn ghostty_accepts_all_256_slots_and_bounds_every_other_setting_and_the_file() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("Signal");
    let load = |text: &str| {
        fs::write(&file, text).unwrap();
        import_palette(&file, None)
    };
    use std::fmt::Write as _;
    let mut source = String::from("foreground = ffffff\nbackground = 090807\n");
    let sparse = load(&source).unwrap();
    assert_eq!(sparse.name, "Signal");
    let report = serde_json::to_value(sparse.import_report().unwrap()).unwrap();
    assert_eq!(report["source"], "Ghostty · Signal · No credit supplied");
    assert!(report["inferred"].as_str().unwrap().contains("Accent from Text"));
    assert_eq!(report["credits"], "Ghostty");
    assert!(report["inferred"].as_str().unwrap().contains("ANSI 0–15"));
    assert_eq!(
        report["mapping"]["terminal"],
        "ANSI 0–15 from Natural. Selection text follows Text for contrast."
    );
    let extra = load(&format!("{source}palette = 255=#334455")).unwrap();
    let extra = serde_json::to_value(extra.import_report().unwrap()).unwrap();
    assert_eq!(extra["mapping"], report["mapping"]);
    assert_eq!(extra["skipped"], "palette 255");
    let mut mixed = format!("{source}selection-foreground = cell-foreground\n");
    for i in [0, 1, 3, 4, 6, 7, 9, 10, 12, 13, 15] {
        writeln!(mixed, "palette = {i}=#112233").unwrap();
    }
    let mixed = load(&mixed).unwrap();
    let mixed = serde_json::to_value(mixed.import_report().unwrap()).unwrap();
    assert_eq!(
        mixed["mapping"]["terminal"],
        "ANSI 0–1, 3–4, 6–7, 9–10, 12–13, 15 from palette. Selection text follows Text for contrast. Original cell-foreground ≈ #ffffff."
    );
    for i in 0..=255 {
        writeln!(source, "palette = {i}=#{i:06x}").unwrap();
    }
    for i in 0..126 {
        writeln!(source, "{i:x<32}=unused").unwrap();
    }
    let draft = load(&source).unwrap();
    assert_eq!(draft.colors().ansi, std::array::from_fn(|i| i as u32));
    let report = serde_json::to_value(draft.import_report().unwrap()).unwrap();
    assert!(report["skipped"].as_str().unwrap().contains("palette 16–255"));
    assert!(!report.to_string().contains("unused"));
    assert!(load(&format!("{source}command=unused")).is_err());
    let full = format!("{source}#{}", "x".repeat(256 * 1024 - source.len() - 1));
    assert!(load(&full).is_ok());
    assert!(load(&format!("{full}x")).is_err());
    assert!(load(&format!("{SHELL}{}=unused", "x".repeat(33))).is_err());
    fs::write(&file, [0xff]).unwrap();
    assert!(import_palette(&file, None).is_err());
    fs::write(&file, SHELL).unwrap();
    let link = home.path().join("Link");
    symlink(&file, &link).unwrap();
    assert!(import_palette(&link, None).is_err());
    fs::hard_link(&file, home.path().join("Alias")).unwrap();
    assert!(import_palette(&file, None).is_err());
    fs::remove_file(home.path().join("Alias")).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(import_palette(&file, None).is_err());
}

#[test]
fn ghostty_cell_references_use_the_plain_cell_and_skipped_settings_only_report_names() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("colors.ghostty");
    let data = format!(
        "{SHELL}cursor-color = \"cell-foreground\"\ncursor-text = cell-background\nselection-background=cell-foreground\nselection-foreground=cell-background\nkeybind=a=unused\nkeybind=b=unused\n"
    );
    fs::write(&file, data).unwrap();
    let draft = import_palette(&file, Some(ImportFormat::Ghostty)).unwrap();
    let c = draft.colors();
    assert_eq!(
        (c.accent, c.on_accent, c.line, c.inks().selection),
        (c.text, c.canvas, c.text, c.text)
    );
    let report = serde_json::to_value(draft.import_report().unwrap()).unwrap();
    assert!(
        report["inferred"]
            .as_str()
            .unwrap()
            .contains("cursor-text from cell-background")
    );
    assert_eq!(report["skipped"], "keybind, selection-foreground");
    assert!(!report["inferred"].as_str().unwrap().contains("selection-foreground"));
    assert_eq!(
        report["mapping"]["terminal"],
        "ANSI 0, 4, 7, 12 from palette. Selection text follows Text for contrast. Original cell-background ≈ #f7f2e9."
    );
    assert!(!report.to_string().contains("unused"));
}

#[test]
fn ghostty_checks_public_metadata_and_keeps_a_filename_out_of_the_credit() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("Local copy.ghostty");
    for value in [
        "unused/path",
        "unused@host",
        "\tunused",
        "unused\u{2028}",
        "unused\u{2066}",
        "~unused",
        &"x".repeat(129),
    ] {
        for key in ["Theme", "NAME", "Author", "Credits", "License"] {
            let source = format!("# {key}: {value}\nforeground=ffffff\nbackground=000000");
            fs::write(&file, source).unwrap();
            let err = import_palette(&file, None).unwrap_err();
            assert_eq!(err.kind, ErrorKind::InvalidInput);
            assert!(!err.message.contains("unused"));
        }
    }
    fs::write(&file, "# Author: Sea Studio\nforeground=ffffff\nbackground=000000").unwrap();
    let draft = import_palette(&file, None).unwrap();
    let report = serde_json::to_value(draft.import_report().unwrap()).unwrap();
    assert_eq!(report["source"], "Ghostty · Local copy");
    assert_eq!(report["credits"], "Ghostty · Sea Studio");
}

#[test]
fn ghostty_credit_fields_and_headers_agree_and_do_not_follow_a_theme_reference() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("Palette");
    let load = |text: &str| {
        fs::write(&file, text).unwrap();
        import_palette(&file, None).map(|d| d.import_report().unwrap().clone())
    };
    let settings = HARBOR
        .replace("# Name: Harbor Light", "name = \"Harbor Light\"")
        .replace("# Author: Signal House", "author = Signal House")
        .replace("# Credits: Breakwater", "credits=Breakwater")
        .replace("# License: CC-BY-4.0", "license = CC-BY-4.0");
    let reference = "theme = unused/other\n";
    let expected = load(&format!("{reference}{HARBOR}")).unwrap();
    let report = load(&format!("{settings}{reference}")).unwrap();
    assert_eq!(report, expected);
    let rows = report.rows();
    assert!(
        rows.iter()
            .any(|&(key, value)| key == "Skipped" && value.contains("theme"))
    );
    assert!(!rows.iter().any(|&(_, value)| value.contains("unused")));
    for field in ["name", "author", "credits", "license"] {
        assert!(load(&format!("{HARBOR}{field} = duplicate")).is_err());
        assert!(
            load(&format!(
                "foreground = ffffff\nbackground = 000000\n{field} = unused/path"
            ))
            .is_err()
        );
    }
}

#[test]
fn ghostty_measures_the_public_credit_without_the_header_separator() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("Palette");
    let name = "x".repeat(128);
    for header in ["# Name: ", "# Theme: ", "name = "] {
        let body = format!("{header}{name}\nbackground=#000000\nforeground=#ffffff\n");
        fs::write(&file, &body).unwrap();
        let draft = import_palette(&file, None).unwrap();
        assert_eq!(draft.name, "Imported colors");
        assert_eq!(draft.import_report().unwrap().rows()[1].1, name);
        for invalid in [
            format!("{body}# Author: Shore"),
            body.replace(&name, &format!("{name}x")),
        ] {
            fs::write(&file, invalid).unwrap();
            assert!(import_palette(&file, None).is_err());
        }
    }
}
