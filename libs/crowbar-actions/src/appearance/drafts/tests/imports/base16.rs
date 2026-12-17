// SPDX-License-Identifier: MIT

use super::*;
use std::fmt::Write;

const DARK: &str = include_str!("../base16/dark.yaml");
const LIGHT: &str = include_str!("../base16/light.yml");

#[test]
fn base16_keeps_the_original_sixteen_colors_in_editable_roles_after_a_rename() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let file = home.path().join("night.yaml");
    fs::write(&file, DARK).unwrap();
    let run = |act, args| run_json("theme", act, args, &paths).unwrap().1;
    let before = run("list", json!({}));
    let draft = run(
        "create",
        json!({"name":"River", "import":{"format":"base16","path":file}}),
    );
    assert_eq!(draft["variant"], "dark");
    assert_eq!(draft["pictures"], 0);
    let report = &draft["import"];
    assert_eq!(report["source"], "Base16 · Night Ferry");
    assert_eq!(report["credits"], "Night Ferry · River Studio · CC-BY-4.0");
    assert_eq!(report["skipped"], "Nothing");
    assert_eq!(report["export"], "private-pictures");
    for role in [
        "Tone",
        "Accent",
        "On accent",
        "Focus",
        "Danger",
        "Hover",
        "Pressed",
        "ANSI",
    ] {
        assert!(report["inferred"].as_str().unwrap().contains(role));
    }
    fs::remove_file(file).unwrap();
    let saved = open_draft(&paths, "river").unwrap();
    let c = saved.colors();
    assert_eq!(
        (c.canvas, c.surface, c.surface_elevated),
        (0x101820, 0x182735, 0x2c4458)
    );
    assert_eq!((c.line, c.muted, c.text), (0x7794a9, 0xaac4d4, 0xd4e7f2));
    assert_eq!((c.accent, c.on_accent, c.focus), (0x88baf3, 0, 0x74dfde));
    assert_eq!((c.danger, c.warning, c.success), (0xff8982, 0xffd16d, 0x8ad9a1));
    let inks = c.inks();
    assert_eq!(
        (inks.selection, inks.comment, inks.keyword),
        (0x2c4458, 0x7794a9, 0xd2b4ff)
    );
    assert_eq!(
        (inks.string, inks.number, inks.punctuation),
        (0x8ad9a1, 0xffa870, 0xe9a68c)
    );
    assert_eq!(
        c.ansi,
        [
            0x101820, 0xff8982, 0x8ad9a1, 0xffd16d, 0x88baf3, 0xd2b4ff, 0x74dfde, 0xebf6ff, 0x7794a9, 0xff8982,
            0x8ad9a1, 0xffd16d, 0x88baf3, 0xd2b4ff, 0x74dfde, 0xffffff,
        ]
    );
    let review = saved.saved().unwrap().review(saved.variant).unwrap();
    assert_eq!(ThemeTrial::stage_draft(&paths, &review).unwrap().design().colors, c);
    let edit = json!({"id":"river","expected_revision":1,"color":{"action":"set","role":"keyword","value":"#b495fc"}});
    assert_eq!(run("edit", edit)["import"], *report);
    let detail = run("drafts", json!({"colors":"river"}));
    assert_eq!(detail["colors"]["roles"]["keyword"]["value"], "#b495fc");
    assert_eq!(detail["colors"]["roles"]["ansi13"]["value"], "#d2b4ff");
    assert_eq!(run("list", json!({})), before);
    run("save", json!({"id":"river","expected_revision":2}));
    let store = paths.theme_store();
    let theme = store.get_theme("river").unwrap();
    assert_eq!(theme.credits.as_deref(), report["credits"].as_str());
    assert_eq!(theme.colors.inks().keyword, 0xb495fc);
    assert!(store.saved_appearance().unwrap().is_none());
}

#[test]
fn a_nested_light_base16_scheme_shows_its_name_credits_and_skipped_metadata() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let file = home.path().join("linen.yml");
    fs::write(&file, LIGHT).unwrap();
    let (_, draft) = run_json(
        "theme",
        "create",
        json!({"name":"Day","import":{"format":"base16","path":file}}),
        &paths,
    )
    .unwrap();
    assert_eq!(draft["variant"], "light");
    assert_eq!(draft["accent"], "#265897");
    assert_eq!(draft["import"]["source"], "Base16 · Linen");
    assert_eq!(draft["import"]["credits"], "Linen · Weaver's Guild");
    assert_eq!(draft["import"]["skipped"], "description");
    assert!(!draft.to_string().contains("A study"));
    assert!(!draft["import"]["inferred"].as_str().unwrap().contains("Tone"));
    let c = open_draft(&paths, "day").unwrap().colors();
    assert_eq!((c.canvas, c.text, c.on_accent), (0xfffbef, 0x38362e, 0xffffff));
    assert_eq!(
        (c.inks().string, c.inks().number, c.inks().punctuation),
        (0x366519, 0x8e4708, 0x794733)
    );
}

#[test]
fn an_uncredited_scheme_can_use_the_full_public_label_without_adding_the_notice_to_the_credit() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let path = home.path().join("scheme.yaml");
    let scheme = |name: &str| {
        let colors = DARK
            .lines()
            .filter(|line| line.starts_with("base"))
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&path, format!("scheme: {name}\n{colors}")).unwrap();
    };
    let name = "é".repeat(128);
    scheme(&name);
    let args = json!({"name":"Bay","import":{"format":"base16","path":path}});
    let (_, draft) = run_json("theme", "create", args, &paths).unwrap();
    assert_eq!(
        draft["import"]["source"],
        format!("Base16 · {name} · No credit supplied")
    );
    assert_eq!(draft["import"]["credits"], name);
    let save = json!({"id":"bay","expected_revision":1});
    run_json("theme", "save", save, &paths).unwrap();
    assert_eq!(
        paths.theme_store().get_theme("bay").unwrap().credits,
        Some(name.clone())
    );
    scheme(&format!("{name}x"));
    assert!(import_palette(&base16(&path)).is_err());
    assert!(paths.theme_store().saved_appearance().unwrap().is_none());
}

fn base16(path: &Path) -> ImportSource {
    ImportSource {
        format: ImportFormat::Base16,
        path: path.to_owned(),
    }
}

#[test]
fn order_comments_case_and_line_endings_do_not_change_the_approved_scheme() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("oar.yaml");
    let load = |text: &str| {
        fs::write(&path, text).unwrap();
        let draft = import_palette(&base16(&path)).unwrap();
        (
            draft.name.clone(),
            draft.colors(),
            draft.import_report().unwrap().clone(),
        )
    };
    let (_, colors, _) = load(&DARK.replace(r#"base00: "101820""#, "base00: 001122"));
    assert_eq!(colors.canvas, 0x001122);
    let extra = "shell: ignored\nversion: 4";
    let original = load(&format!("{DARK}{extra}"));
    let mut reversed = DARK
        .lines()
        .rev()
        .map(|line| {
            let (k, v) = line.split_once(": ").unwrap();
            format!("{}: {v}  # metadata", k.to_lowercase())
        })
        .collect::<Vec<_>>();
    reversed.extend(["version: 4".into(), "# another comment".into(), "shell: unused".into()]);
    assert_eq!(
        load(&format!(
            "\u{feff}--- # scheme\r\n{}\r\n... # end\r\n",
            reversed.join("\r\n")
        )),
        original
    );
    let nested = DARK
        .replace("base00:", "palette: # colors\nbase00:")
        .replace("\nbase", "\n  base");
    assert_eq!(load(&format!("{nested}{extra}")), original);
    let report = serde_json::to_value(original.2).unwrap();
    assert_eq!(report["skipped"], "shell, version");
    let light = load(&LIGHT.replace("variant: light\n", ""));
    assert_eq!(light.1, load(LIGHT).1);
    assert!(light.2.rows()[2].1.contains("Tone"));
}

#[test]
fn every_color_is_required_once_and_bad_schemes_leave_the_desktop_and_drafts_alone() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let path = home.path().join("incomplete.yaml");
    let refused = |text: &str| {
        fs::write(&path, text).unwrap();
        let args = json!({"name":"Bay","import":{"format":"base16","path":path}});
        let err = run_json("theme", "create", args, &paths).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);
        assert!(!err.to_string().contains("unused"));
        assert!(!paths.config_dir().exists());
    };
    for line in DARK.lines().filter(|line| line.starts_with("base")) {
        let key = line.split_once(':').unwrap().0;
        refused(&DARK.replace(line, ""));
        refused(&DARK.replace(line, &format!("{key}: unused")));
        refused(&format!("{DARK}{}: 123456", key.to_lowercase()));
    }
    for input in [
        include_str!("../base16/invalid.yaml").into(),
        LIGHT.replace("system: base16", "system: base24"),
        LIGHT.replace("variant: light", "variant: auto"),
        LIGHT.replace("  base00", "    base00"),
        LIGHT.replace("  base0D", "base0D"),
        LIGHT.replace("  base00", "  author: unused\n  base00"),
        LIGHT.replace("palette:", "palette:\npalette:"),
        LIGHT.replace("palette:", "palette: &unused"),
        DARK.replace("scheme", "title"),
        DARK.replace("Night Ferry", "unused/folder"),
        DARK.replace("Night Ferry", "unused@elsewhere"),
        DARK.replace("Night Ferry", r"unused\u2028"),
        DARK.replace("101820", r"\t101820"),
        DARK.replace("101820", "#12345678"),
        DARK.replace(r#""101820""#, "#101820"),
        DARK.replace("River Studio", &"x".repeat(128)),
        format!("#!/bin/false\n{DARK}"),
        format!("{DARK}#\0"),
        format!("{DARK}---\nvalue: unused"),
        format!("{DARK}...\nvalue: unused"),
        format!("{DARK}base10: 112233"),
        format!("{DARK}name: unused"),
        format!("{DARK}author: unused"),
        format!("{DARK}palette:"),
        format!("{DARK}other:\n  nested: unused"),
        format!("{DARK}{}: unused", "k".repeat(33)),
    ] {
        refused(&input);
    }
    for bad in [
        "|",
        "!unused",
        "&unused",
        "*unused",
        "{a: unused}",
        "[unused]",
        "- unused",
        "'unused",
        "\"unused\"more",
        "'unused'#tail",
        "other: unused",
    ] {
        refused(&format!("{DARK}other: {bad}"));
    }
}

#[test]
fn only_the_requested_regular_file_is_read_within_the_palette_limits() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("night.yaml");
    let source = base16(&path);
    let read = || import_palette(&source);
    let marker = home.path().join("ran");
    let hook = home.path().join("install.sh");
    fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let backgrounds = home.path().join("backgrounds");
    fs::create_dir(&backgrounds).unwrap();
    fs::write(backgrounds.join("ignored.png"), "unused").unwrap();
    let mut max = DARK.to_owned();
    for i in DARK.lines().count()..128 {
        writeln!(max, "field{i}: unused").unwrap();
    }
    fs::write(&path, &max).unwrap();
    assert!(read().unwrap().pictures().is_empty());
    fs::write(&path, format!("{max}extra: unused")).unwrap();
    assert!(read().is_err());
    max.push('#');
    max.push_str(&"x".repeat(256 * 1024 - max.len()));
    fs::write(&path, &max).unwrap();
    assert!(read().is_ok());
    fs::write(&path, format!("{max}x")).unwrap();
    assert!(read().is_err());
    fs::write(&path, [0xff, 0xfe]).unwrap();
    assert!(read().is_err());
    fs::write(&path, DARK).unwrap();
    let link = home.path().join("link.yaml");
    symlink(&path, &link).unwrap();
    assert!(import_palette(&base16(&link)).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(read().is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(read().is_ok());
    fs::hard_link(&path, home.path().join("second.yaml")).unwrap();
    assert!(read().is_err());
    assert!(!marker.exists());
}
