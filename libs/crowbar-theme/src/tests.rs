// SPDX-License-Identifier: MIT

use super::*;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static TEST_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TestFixture {
    root: PathBuf,
    store: ThemeStore,
}

impl TestFixture {
    fn new(label: &str) -> Self {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let seq = TEST_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "crowbar-theme-test-{label}-{}-{stamp}-{seq}",
            std::process::id()
        ));
        let config_dir = root.join("xdg/crowbaros");
        let system_dir = root.join("system-themes");
        fs::create_dir_all(&config_dir).unwrap();
        fs::create_dir_all(&system_dir).unwrap();
        let store = ThemeStore::new(config_dir, system_dir);
        Self { root, store }
    }

    fn write_stub_png(&self, filename: &str, tag: &[u8]) -> PathBuf {
        let path = self.root.join(filename);
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        bytes.extend_from_slice(tag);
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for TestFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn theme_paths_refuse_symlink_escape_and_mismatched_manifest_ids() {
    use std::os::unix::fs::symlink;
    let fx = TestFixture::new("escape");
    let outside = fx.root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(fx.store.user_themes_dir()).unwrap();
    symlink(&outside, fx.store.user_themes_dir().join("escape")).unwrap();
    assert!(
        fx.store
            .save_custom_theme("Escape", builtin::nord().colors, Appearance::Dark, &[])
            .is_err()
    );
    assert!(!outside.join("theme.json").exists());
    let mut theme = builtin::nord();
    theme.id = "../escape".into();
    assert!(fx.store.resolve_background_path(&theme, Some("one.png")).is_none());
    let folder = fx.store.user_themes_dir().join("mismatch");
    fs::create_dir_all(&folder).unwrap();
    theme.id = "somewhere-else".into();
    fs::write(folder.join("theme.json"), serde_json::to_vec(&theme).unwrap()).unwrap();
    assert!(fx.store.get_theme("somewhere-else").is_none());
    let bg = fx.write_stub_png("one.png", b"one");
    let saved = fx
        .store
        .save_custom_theme("Safe", builtin::nord().colors, Appearance::Dark, &[bg])
        .unwrap();
    let target = saved.root_dir.as_ref().unwrap().join("backgrounds/one.png");
    fs::remove_file(&target).unwrap();
    fs::write(outside.join("one.png"), b"outside").unwrap();
    symlink(outside.join("one.png"), &target).unwrap();
    assert!(fx.store.resolve_background_path(&saved, Some("one.png")).is_none());
}

#[test]
fn hex_and_contrast_helpers_work() {
    assert_eq!(hex(0x080d12), "#080d12");
    assert_eq!(hex(0xff49_d7e8), "#49d7e8");
    assert_eq!(parse_hex("#49D7E8").unwrap(), 0x49d7e8);
    assert_eq!(parse_hex("080d12").unwrap(), 0x080d12);
    assert!(parse_hex("#fff").is_err());
    assert!(parse_hex("#12345g").is_err());
    assert!(parse_hex("").is_err());

    let bw = contrast_ratio(0xffffff, 0x000000);
    assert!((bw - 21.0).abs() < 0.01);
    assert!((contrast_ratio(0x123456, 0x123456) - 1.0).abs() < 0.001);

    let fixed_dark = ensure_contrast(0x223344, 0x080d12, 4.5);
    assert!(contrast_ratio(fixed_dark, 0x080d12) >= 4.5);

    let fixed_light = ensure_contrast(0xccddee, 0xf4f7f9, 4.5);
    assert!(contrast_ratio(fixed_light, 0xf4f7f9) >= 4.5);

    assert_eq!(contrast_fg(0x49d7e8), 0x080d12);
    assert_eq!(contrast_fg(0x1f3a5f), 0xf4f7f9);
    assert_eq!(contrast_fg(0xffffff), 0x080d12);
    assert_eq!(contrast_fg(0x000000), 0xf4f7f9);
}

pub(super) const SHIPPED_V1_IDS: [&str; 6] = [
    "nullkeel-dark",
    "nullkeel-light",
    "nullkeel-black",
    "nullkeel-paper",
    "nullkeel-mono",
    "warm-paper",
];

#[test]
fn embedded_community_themes_keep_the_reviewed_palettes_and_shared_shell_art() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let desktop = root.join("../../base/desktop/themes");
    let feather = "signal-feather.png";
    let night = "nightwatch.png";
    let quiet = "quiet-signal.png";
    for (id, name, family, variant, art) in [
        (
            "catppuccin-mocha",
            "Catppuccin Mocha",
            "catppuccin",
            "mocha",
            [feather, night],
        ),
        ("tokyo-night", "Tokyo Night", "tokyo-night", "night", [feather, night]),
        ("nord", "Nord", "nord", "dark", [feather, quiet]),
        ("gruvbox-dark", "Gruvbox Dark", "gruvbox", "dark", [night, quiet]),
    ] {
        let path = root.join("collection").join(family).join("theme.json");
        let manifest: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(manifest["default_variant"], variant);
        let reviewed = &manifest["variants"][variant];
        let theme = builtin_theme(id).unwrap();
        assert!(theme.builtin && theme.root_dir.is_none());
        assert_eq!(theme.id, id);
        assert_eq!(theme.name, name);
        assert_eq!(manifest["author"], theme.author);
        assert_eq!(reviewed["appearance"], theme.appearance.as_str());
        assert_eq!(reviewed["colors"], serde_json::to_value(&theme.colors).unwrap(), "{id}");
        assert_eq!(theme.backgrounds, art);
        assert!(
            !desktop.join(id).join("theme.json").exists(),
            "{id} shadows the collection"
        );
    }
}

#[test]
fn builtin_themes_are_complete_and_match_repo_manifests() {
    let fx = TestFixture::new("builtins");
    let themes = fx.store.list_themes();
    assert_eq!(themes.len(), BUILTIN_THEME_IDS.len());
    let ids: Vec<&str> = themes.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, BUILTIN_THEME_IDS);
    for id in SHIPPED_V1_IDS {
        let theme = themes.iter().find(|theme| theme.id == id).unwrap();
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../base/desktop/themes")
            .join(id)
            .join("theme.json");
        let installed: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(installed, serde_json::to_value(theme).unwrap());
    }

    let dark = fx.store.get_theme("nullkeel-dark").unwrap();
    assert_eq!(dark.colors.canvas, 0x080d12);
    assert_eq!(dark.colors.surface, 0x17212b);
    assert_eq!(dark.colors.accent, 0x49d7e8);
    assert_eq!(
        dark.backgrounds,
        vec!["signal-feather.png", "nightwatch.png", "quiet-signal.png"]
    );

    let light = fx.store.get_theme("nullkeel-light").unwrap();
    assert_eq!(light.colors.canvas, 0xf4f7f9);
    assert_eq!(light.colors.surface, 0xeaf0f3);
    assert_eq!(light.colors.accent, 0x086a78);
    assert_eq!(light.colors.focus, 0x003c48);

    let paper = fx.store.get_theme("warm-paper").unwrap();
    assert_eq!(paper.appearance, Appearance::WarmPaper);
    assert_eq!(paper.colors.canvas, 0xf7f2e8);
    assert_eq!(paper.colors.surface, 0xeae3d7);
    assert_eq!(paper.colors.focus, 0x243934);

    let studio = ThemeColors::studio_neutral();
    assert_eq!(studio.canvas, 0x111111);
    assert_eq!(studio.surface, 0x212121);
    assert_eq!(studio.surface_elevated, 0x2b2b2b);
    assert_eq!(studio.text, 0xe5e5e5);
    assert_eq!(studio.muted, 0xb8b8b8);
    assert_eq!(studio.line, 0x767676);
    assert_eq!(studio.accent, 0xe5e5e5);
    assert_eq!(studio.on_accent, 0x111111);
    assert_eq!(studio.focus, 0xe5e5e5);

    let json = serde_json::to_value(&dark).unwrap();
    assert_eq!(json["colors"]["canvas"], "#080d12");
    assert_eq!(json["colors"]["ansi"].as_array().unwrap().len(), 16);
    assert_eq!(json["colors"]["ansi"][6], "#49d7e8");

    let resolved = fx
        .store
        .resolve_background_path(&dark, Some("signal-feather.png"))
        .expect("signal-feather resolves via repo fallback");
    assert!(resolved.is_file());
    for background in &dark.backgrounds {
        assert!(
            fx.store.resolve_background_path(&dark, Some(background)).is_some(),
            "{background} does not resolve"
        );
    }
    assert_eq!(dark.backgrounds.len(), 3);
}

#[test]
fn embedded_art_resolves_and_shared_backgrounds_keep_the_settings_order() {
    let fx = TestFixture::new("embedded-art");
    let order = ["signal-feather.png", "nightwatch.png", "quiet-signal.png"];
    for theme in builtin_themes() {
        let shared: Vec<_> = theme
            .backgrounds
            .iter()
            .map(String::as_str)
            .filter(|bg| order.contains(bg))
            .collect();
        let expected: Vec<_> = order
            .into_iter()
            .filter(|bg| theme.backgrounds.iter().any(|b| b == bg))
            .collect();
        assert_eq!(shared, expected, "{}", theme.id);
        for bg in &theme.backgrounds {
            assert!(
                fx.store.resolve_background_path(&theme, Some(bg)).is_some(),
                "{}: {bg}",
                theme.id
            );
        }
    }
    assert!(
        builtin::nullkeel_light()
            .backgrounds
            .ends_with(&builtin::nullkeel_dark().backgrounds)
    );
}

#[test]
fn a_new_builtin_id_does_not_turn_a_personal_design_into_a_system_theme() {
    let fx = TestFixture::new("personal-design");
    for id in ["nullkeel-black", "nullkeel-paper", "nullkeel-mono"] {
        let original = builtin_theme(id).unwrap();
        let folder = fx.store.user_themes_dir().join(id);
        fs::create_dir_all(&folder).unwrap();
        let mut personal = original.clone();
        personal.name = "My design".into();
        personal.colors = builtin::nord().colors;
        fs::write(folder.join("theme.json"), serde_json::to_vec(&personal).unwrap()).unwrap();
        let selected = fx.store.get_theme(id).unwrap();
        assert!(!selected.builtin);
        assert_eq!(selected.colors, personal.colors);
        fx.store.delete_custom_theme(id).unwrap();
        assert_eq!(fx.store.get_theme(id), Some(original));
        assert!(fx.store.delete_custom_theme(id).is_err());
    }
}

#[test]
fn custom_theme_save_list_and_delete() {
    let fx = TestFixture::new("custom-crud");
    let bg1 = fx.write_stub_png("Ocean Wave.png", b"ocean");
    let bg2 = fx.write_stub_png("dusk.png", b"dusk");

    let saved = fx
        .store
        .save_custom_theme("Ocean Signal", builtin::nord().colors, Appearance::Dark, &[bg1, bg2])
        .unwrap();

    assert_eq!(saved.id, "ocean-signal");
    assert_eq!(saved.name, "Ocean Signal");
    assert!(!saved.builtin);
    assert_eq!(saved.backgrounds, vec!["ocean-wave.png", "dusk.png"]);

    let resolved = fx
        .store
        .resolve_background_path(&saved, Some("ocean-wave.png"))
        .unwrap();
    assert!(resolved.is_file());
    assert!(fx.store.resolve_background_path(&saved, Some("dusk.png")).is_some());

    let all = fx.store.list_themes();
    assert_eq!(all.len(), BUILTIN_THEME_IDS.len() + 1);
    assert_eq!(all[BUILTIN_THEME_IDS.len()].id, "ocean-signal");

    assert!(fx.store.delete_custom_theme("nullkeel-dark").is_err());
    assert!(fx.store.delete_custom_theme("nord").is_err());

    fx.store.delete_custom_theme("ocean-signal").unwrap();
    assert!(fx.store.get_theme("ocean-signal").is_none());
    assert_eq!(fx.store.list_themes().len(), BUILTIN_THEME_IDS.len());
}

#[test]
fn applying_a_design_keeps_motion_and_sets_the_active_palette_foot_and_gtk() {
    let fx = TestFixture::new("apply");
    let initial = preferences::AppearancePreferences {
        reduced_motion: false,
        ..Default::default()
    };
    assert_eq!(fx.store.active_fingerprint(), None);
    fx.store
        .lock_appearance()
        .unwrap()
        .commit(&initial, None, store::WallpaperEdit::Keep)
        .unwrap();
    let before = fx.store.active_fingerprint().unwrap();
    let active = fx
        .store
        .apply_theme("catppuccin-mocha", Some("nightwatch.png"), Some(false))
        .unwrap();
    assert_eq!(active.schema_version, 1);
    assert_eq!(active.theme_id, "catppuccin-mocha");
    assert_eq!(active.generation, 1);
    assert_eq!(active.colors.canvas, 0x1e1e2e);
    assert_ne!(fx.store.active_fingerprint().unwrap(), before);

    let reloaded = fx.store.load_active();
    assert_eq!(reloaded.theme_id, "catppuccin-mocha");
    assert_eq!(reloaded.generation, 1);
    assert_eq!(reloaded.colors.accent, 0x89b4fa);

    let saved = fx.store.display_appearance().unwrap();
    assert_eq!(saved.revision(), 2);
    assert_eq!(saved.preferences().theme, preferences::Theme::Dark);
    assert_eq!(saved.preferences().wallpaper, preferences::Wallpaper::Nightwatch);
    assert!(!saved.preferences().studio);
    assert!(!saved.preferences().reduced_motion);

    let foot_path = fx.store.xdg_config_dir().join("foot/theme.ini");
    let foot = fs::read_to_string(&foot_path).unwrap();
    assert!(foot.contains("initial-color-theme=dark"));
    assert!(foot.contains("[colors-dark]"));
    assert!(foot.contains("[colors-light]"));
    assert!(foot.contains("background=1e1e2e"));
    assert!(foot.contains("foreground=cdd6f4"));
    assert!(foot.contains("cursor=11111b 89b4fa"));
    assert!(foot.contains("regular0=9399b2"));
    assert!(foot.contains("bright7=bac2de"));

    for ver in ["gtk-3.0", "gtk-4.0"] {
        let css_path = fx.store.xdg_config_dir().join(ver).join("colors.css");
        let css = fs::read_to_string(&css_path).unwrap();
        assert!(css.contains("@define-color window_bg_color #1e1e2e;"));
        assert!(css.contains("@define-color window_fg_color #cdd6f4;"));
        assert!(css.contains("@define-color view_bg_color #11111b;"));
        assert!(css.contains("@define-color headerbar_bg_color #11111b;"));
        assert!(css.contains("@define-color accent_bg_color #89b4fa;"));
        assert!(css.contains("@define-color accent_fg_color #11111b;"));
        assert!(css.contains("@define-color card_bg_color #181825;"));
        assert!(css.contains("@define-color borders #6c7086;"));
    }

    let studio_active = fx.store.apply_theme("nullkeel-light", None, Some(true)).unwrap();
    assert_eq!(studio_active.theme_id, "nullkeel-light");
    assert_eq!(studio_active.appearance, Appearance::Light);
    assert!(studio_active.studio);
    assert_eq!(studio_active.colors, ThemeColors::studio_neutral());
    assert_eq!(studio_active.generation, 2);
    let foot_studio = fs::read_to_string(&foot_path).unwrap();
    assert!(foot_studio.contains("initial-color-theme=dark"));
    assert!(foot_studio.contains("background=111111"));
}

#[test]
fn path_traversal_and_invalid_inputs_are_rejected() {
    let fx = TestFixture::new("security");

    assert!(fx.store.apply_theme("../etc", None, None).is_err());
    assert!(fx.store.apply_theme("a/b", None, None).is_err());
    assert!(fx.store.apply_theme("", None, None).is_err());
    assert!(
        fx.store
            .apply_theme("nullkeel-dark", Some("../secret.png"), None)
            .is_err()
    );
    assert!(fx.store.apply_theme("nullkeel-dark", Some("sub/bg.png"), None).is_err());
    assert!(
        fx.store
            .apply_theme("nullkeel-dark", Some(".hidden.png"), None)
            .is_err()
    );

    assert!(
        fx.store
            .save_custom_theme("../escape", builtin::nord().colors, Appearance::Dark, &[])
            .is_err()
    );
    assert!(
        fx.store
            .save_custom_theme("bad/name", builtin::nord().colors, Appearance::Dark, &[])
            .is_err()
    );
    assert!(
        fx.store
            .save_custom_theme("   ", builtin::nord().colors, Appearance::Dark, &[])
            .is_err()
    );

    assert!(fx.store.delete_custom_theme("../nord").is_err());
    assert!(fx.store.delete_custom_theme("a/b").is_err());

    let bad_file = fx.root.join("notes.txt");
    fs::write(&bad_file, b"hello").unwrap();
    let bad_err = fx
        .store
        .save_custom_theme("Bad Format", builtin::nord().colors, Appearance::Dark, &[bad_file])
        .unwrap_err();
    assert!(bad_err.contains("tiff"), "{bad_err}");

    let dark = fx.store.get_theme("nullkeel-dark").unwrap();
    assert!(
        fx.store
            .resolve_background_path(&dark, Some("../../Cargo.toml"))
            .is_none()
    );
}

#[test]
fn system_and_user_overrides_keep_the_last_builtin_wallpaper_choice() {
    let fx = TestFixture::new("overrides");
    fx.store
        .apply_theme("warm-paper", Some("quiet-signal.png"), Some(true))
        .unwrap();
    let active = fx.store.load_active();
    assert_eq!(active.theme_id, "warm-paper");
    assert_eq!(active.appearance, Appearance::WarmPaper);
    assert!(active.studio);
    assert_eq!(active.background.as_deref(), Some("quiet-signal.png"));
    assert_eq!(active.colors, ThemeColors::studio_neutral());

    let mut sys_theme = builtin::nord();
    sys_theme.id = "solarized-dark".into();
    sys_theme.name = "Solarized Dark".into();
    let sys_dir = fx.store.system_dir().join("solarized-dark");
    fs::create_dir_all(&sys_dir).unwrap();
    fs::write(
        sys_dir.join("theme.json"),
        serde_json::to_vec_pretty(&sys_theme).unwrap(),
    )
    .unwrap();

    let mut user_nord = builtin::nord();
    user_nord.colors.accent = 0xff8800;
    let user_nord_dir = fx.store.user_themes_dir().join("nord");
    fs::create_dir_all(&user_nord_dir).unwrap();
    fs::write(
        user_nord_dir.join("theme.json"),
        serde_json::to_vec_pretty(&user_nord).unwrap(),
    )
    .unwrap();

    let themes = fx.store.list_themes();
    assert_eq!(themes.len(), BUILTIN_THEME_IDS.len() + 1);
    let nord = themes.iter().find(|theme| theme.id == "nord").unwrap();
    assert_eq!(nord.colors.accent, 0xff8800);
    assert_eq!(themes[BUILTIN_THEME_IDS.len()].id, "solarized-dark");

    let custom_bg = fx.write_stub_png("custom-art.png", b"custom");
    let custom = fx
        .store
        .save_custom_theme(
            "Zebra Theme",
            builtin::gruvbox_dark().colors,
            Appearance::Dark,
            &[custom_bg],
        )
        .unwrap();
    let applied = fx.store.apply_theme(&custom.id, None, Some(false)).unwrap();
    assert_eq!(applied.background.as_deref(), Some("custom-art.png"));
    assert_eq!(
        fx.store.display_appearance().unwrap().preferences().wallpaper,
        preferences::Wallpaper::QuietSignal
    );

    fx.store.delete_custom_theme(&custom.id).unwrap();
    assert_eq!(fx.store.load_active().theme_id, "nullkeel-dark");
}

#[test]
fn ensure_contrast_flips_direction_for_mid_gray_backgrounds() {
    let flipped = ensure_contrast(0x909090, 0x808080, 4.5);
    assert!(contrast_ratio(flipped, 0x808080) >= 4.5);
}

#[test]
fn all_builtin_themes_meet_wcag_readability_targets() {
    for theme in builtin_themes() {
        let c = &theme.colors;
        assert!(
            contrast_ratio(c.text, c.canvas) >= 7.0,
            "{}: text/canvas < 7.0",
            theme.id
        );
        assert!(
            contrast_ratio(c.text, c.surface) >= 4.5,
            "{}: text/surface < 4.5",
            theme.id
        );
        assert!(
            contrast_ratio(c.on_accent, c.accent) >= 4.5,
            "{}: on_accent/accent < 4.5",
            theme.id
        );
        assert!(
            contrast_ratio(c.muted, c.surface) >= 4.5,
            "{}: muted/surface < 4.5",
            theme.id
        );
        assert!(
            contrast_ratio(c.focus, c.canvas) >= 3.0,
            "{}: focus/canvas < 3.0",
            theme.id
        );
    }
}

#[test]
fn the_store_reads_the_catalog_id_and_wallpaper_origin_without_changing_the_pixels() {
    for case in saved_appearance_fixtures::cases() {
        let fx = TestFixture::new("identity");
        case.install(&fx.store).unwrap();
        let identity = fx.store.load_identity().unwrap();
        assert_eq!(identity, case.expected, "{}", case.name);
        assert_eq!(identity.selected_background(), case.selected, "{}", case.name);
        let after = fx
            .store
            .display_appearance()
            .unwrap()
            .wallpaper_bytes(&fx.store)
            .unwrap();
        assert_eq!(after, case.pixels, "{}", case.name);
    }
}

#[test]
fn the_installed_theme_copy_of_shell_art_counts_but_a_personal_override_does_not() {
    let fx = TestFixture::new("installed-art");
    let theme = builtin::nord();
    let filename = "signal-feather.png";
    let manifest = serde_json::to_vec(&theme).unwrap();
    let system = fx.store.system_dir().join(&theme.id);
    fs::create_dir_all(system.join("backgrounds")).unwrap();
    fs::write(system.join("theme.json"), &manifest).unwrap();
    let source = store::builtin_background_path(filename, store::ShellAssetName::Shipped).unwrap();
    fs::copy(source, system.join("backgrounds").join(filename)).unwrap();
    fx.store.apply_theme("nord", Some(filename), None).unwrap();
    assert_eq!(fx.store.load_identity().unwrap().selected_background(), Some(filename));

    let personal = fx.store.user_themes_dir().join(&theme.id);
    fs::create_dir_all(personal.join("backgrounds")).unwrap();
    fs::write(personal.join("theme.json"), manifest).unwrap();
    fs::write(personal.join("backgrounds").join(filename), b"personal artwork").unwrap();
    let saved = fx.store.display_appearance().unwrap();
    assert!(saved.selected_theme(&fx.store).unwrap().builtin);
    assert!(saved.active(&fx.store).background_path.is_none());
    assert_eq!(fx.store.load_identity().unwrap().selected_background(), None);
}

#[test]
fn invalid_design_ids_and_picture_bindings_leave_the_saved_revision_unchanged() {
    let fx = TestFixture::new("identity-path");
    fx.store.apply_theme("nord", None, None).unwrap();
    let mut lock = fx.store.lock_appearance().unwrap();
    let previous = lock.current().clone();
    let mut active = previous.active(&fx.store);
    active.background_path = Some(fx.root.join("private/photo.png"));
    for (id, file, revision) in [
        ("../private", Some("quiet-signal.png"), None),
        ("nord", Some("private/photo.png"), None),
        ("nord", None, Some("ab".repeat(16))),
        ("nord", Some("quiet-signal.png"), Some("incorrect".to_owned())),
    ] {
        active.theme_id = id.into();
        active.background = file.map(str::to_owned);
        active.background_revision = revision;
        assert!(
            lock.commit(
                &previous.preferences(),
                Some(active.clone()),
                store::WallpaperEdit::Keep
            )
            .is_err()
        );
        assert_eq!(lock.current(), &previous);
        assert_eq!(fx.store.display_appearance().unwrap(), previous);
    }
}

#[test]
fn every_saved_theme_choice_stands_for_the_built_in_theme_it_names() {
    use preferences::{Theme as Choice, Wallpaper};
    for choice in Choice::ALL {
        let theme = choice.builtin();
        assert_eq!(theme.id, choice.theme_id());
        assert_eq!(builtin_theme(choice.theme_id()), Some(theme.clone()));
        assert_eq!(Choice::from(theme.appearance), choice);
        assert_eq!(choice.slug(), theme.appearance.as_str());
        assert_eq!(choice.slug().parse(), Ok(choice));
    }
    for wallpaper in Wallpaper::ALL {
        assert_eq!(wallpaper.slug().parse(), Ok(wallpaper));
        assert!(
            builtin::nullkeel_dark()
                .backgrounds
                .iter()
                .any(|background| background == wallpaper.background_filename())
        );
    }
    assert_eq!(
        "nord".parse::<Choice>().unwrap_err().to_string(),
        "Invalid theme 'nord'. Expected one of: dark, light, warm-paper."
    );
    assert_eq!(
        "aurora".parse::<Wallpaper>().unwrap_err().to_string(),
        "Invalid wallpaper 'aurora'. Expected one of: signal-feather, nightwatch, quiet-signal."
    );
}

fn gtk_settings_path(fx: &TestFixture) -> PathBuf {
    fx.store.xdg_config_dir().join("gtk-3.0/settings.ini")
}

fn gtk_settings(fx: &TestFixture) -> String {
    fs::read_to_string(gtk_settings_path(fx)).unwrap()
}

#[test]
fn apply_theme_sets_gtk_dark_preference_from_the_appearance() {
    let fx = TestFixture::new("gtk-prefer-dark");

    fx.store.apply_theme("nullkeel-dark", None, Some(false)).unwrap();
    assert_eq!(
        gtk_settings(&fx),
        "[Settings]\ngtk-application-prefer-dark-theme=true\n"
    );

    fx.store.apply_theme("nullkeel-light", None, Some(false)).unwrap();
    assert_eq!(
        gtk_settings(&fx),
        "[Settings]\ngtk-application-prefer-dark-theme=false\n"
    );

    fx.store.apply_theme("nullkeel-light", None, Some(true)).unwrap();
    assert_eq!(
        gtk_settings(&fx),
        "[Settings]\ngtk-application-prefer-dark-theme=true\n"
    );
}

#[test]
fn apply_theme_keeps_the_persons_other_gtk_settings() {
    let fx = TestFixture::new("gtk-settings-kept");
    let path = gtk_settings_path(&fx);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        "# mine\n[Settings]\ngtk-font-name=Inter 11\ngtk-application-prefer-dark-theme = 0\n\n[Other]\nkey=value\n",
    )
    .unwrap();

    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();

    fx.store.apply_theme("nullkeel-dark", None, Some(false)).unwrap();

    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o644);
    assert!(!fx.store.xdg_config_dir().join("gtk-4.0/settings.ini").exists());
    assert_eq!(
        gtk_settings(&fx),
        "# mine\n[Settings]\ngtk-font-name=Inter 11\ngtk-application-prefer-dark-theme=true\n\n[Other]\nkey=value\n"
    );
}

#[test]
fn render_gtk_settings_adds_the_preference_where_it_is_missing() {
    assert_eq!(
        render_gtk_settings("[Settings]\ngtk-font-name=Inter 11\n\n[Other]\nk=v\n", true),
        "[Settings]\ngtk-font-name=Inter 11\ngtk-application-prefer-dark-theme=true\n\n[Other]\nk=v\n"
    );
    assert_eq!(
        render_gtk_settings("# mine\r\n[Settings]\r\ngtk-font-name=Inter 11", true),
        "# mine\n[Settings]\ngtk-font-name=Inter 11\ngtk-application-prefer-dark-theme=true\n"
    );
    assert_eq!(
        render_gtk_settings("[Other]\nk=v\n", false),
        "[Other]\nk=v\n\n[Settings]\ngtk-application-prefer-dark-theme=false\n"
    );
    assert_eq!(
        render_gtk_settings("[Other]\ngtk-application-prefer-dark-theme=true\n", false),
        "[Other]\ngtk-application-prefer-dark-theme=true\n\n[Settings]\ngtk-application-prefer-dark-theme=false\n"
    );
    assert_eq!(
        render_gtk_settings(
            "[Settings]\ngtk-application-prefer-dark-theme=1\ngtk_application_prefer_dark_theme=1\n",
            false
        ),
        "[Settings]\ngtk-application-prefer-dark-theme=false\n"
    );
}

#[test]
fn apply_theme_leaves_a_linked_or_unreadable_gtk_settings_file_alone() {
    let fx = TestFixture::new("gtk-settings-linked");
    let path = gtk_settings_path(&fx);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let target = fx.root.join("dotfiles-settings.ini");
    fs::write(&target, "[Settings]\ngtk-font-name=Inter 11\n").unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();

    fx.store.apply_theme("nullkeel-dark", None, Some(false)).unwrap();

    assert!(fs::symlink_metadata(&path).unwrap().file_type().is_symlink());
    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        "[Settings]\ngtk-font-name=Inter 11\n"
    );

    fs::remove_file(&path).unwrap();
    fs::write(&path, b"[Settings]\ngtk-font-name=Caf\xe9 11\n").unwrap();

    fx.store.apply_theme("nullkeel-dark", None, Some(false)).unwrap();

    assert_eq!(fs::read(&path).unwrap(), b"[Settings]\ngtk-font-name=Caf\xe9 11\n");

    fs::write(&path, "[Settings]\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    let unreadable = fs::read(&path).is_err();

    let applied = fx.store.apply_theme("nullkeel-light", None, Some(false));

    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    applied.unwrap();
    if unreadable {
        assert_eq!(fs::read_to_string(&path).unwrap(), "[Settings]\n");
    }
}

#[test]
fn apply_theme_leaves_a_gtk_settings_file_over_the_limit_alone() {
    let fx = TestFixture::new("gtk-settings-large");
    let path = gtk_settings_path(&fx);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let large = format!("[Settings]\n{}", "#".repeat(256 * 1024));
    fs::write(&path, &large).unwrap();

    fx.store.apply_theme("nullkeel-dark", None, Some(false)).unwrap();

    assert_eq!(gtk_settings(&fx), large);
}

#[test]
fn ghostty_starts_with_nullkeel_and_only_its_palette_follows_theme_changes() {
    let fx = TestFixture::new("ghostty");
    let dir = fx.store.xdg_config_dir().join("ghostty");
    fs::create_dir_all(&dir).unwrap();
    let config = dir.join("config");
    let defaults = include_str!("../../../base/desktop/ghostty/config");
    let include = defaults
        .lines()
        .find_map(|line| line.strip_prefix("config-file = "))
        .unwrap();
    let palette = dir.join(include);
    let personal = format!("{defaults}\nfont-size = 13\n");
    fs::write(&config, &personal).unwrap();
    fx.store.apply_theme("nullkeel-dark", None, Some(false)).unwrap();
    assert_eq!(
        fs::read_to_string(&palette).unwrap(),
        include_str!("../../../base/desktop/ghostty/ghostty.conf")
    );

    for studio in [false, true] {
        let active = fx.store.apply_theme("nullkeel-light", None, Some(studio)).unwrap();
        let colors = fs::read_to_string(&palette).unwrap();
        assert!(colors.contains(if studio {
            "background = #111111"
        } else {
            "background = #f4f7f9"
        }));
        for (index, color) in active.colors.ansi.iter().enumerate() {
            assert!(colors.contains(&format!("palette = {index}={}\n", hex(*color))));
        }
        assert_eq!(fs::read_to_string(&config).unwrap(), personal);
    }
}

#[test]
fn ghostty_scales_the_font_size_its_own_configuration_sets_and_keeps_it_at_the_default_text_size() {
    use crate::typography::TextSize;

    let defaults = include_str!("../../../base/desktop/ghostty/config");
    let shipped = include_str!("../../../base/desktop/ghostty/ghostty.conf");
    let without = defaults.replace("font-size = 9\n", "");
    assert_ne!(without, defaults);
    for (label, config, own) in [
        ("Base's starter", defaults.to_owned(), 9.),
        ("a person's own size", format!("{defaults}\nfont-size = 13\n"), 13.),
        ("a quoted size", format!("{defaults}\nfont-size = \"10.5\"\n"), 10.5),
        ("no size", without, 12.),
        ("an unusable size", format!("{defaults}\nfont-size = huge\n"), 9.),
    ] {
        let fx = TestFixture::new("ghostty-text-size");
        let dir = fx.store.xdg_config_dir().join("ghostty");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config"), &config).unwrap();
        let palette = dir.join("../crowbaros/ghostty.conf");
        let mut previous = 0.;
        for size in TextSize::STOPS {
            let mut writer = fx.store.lock_appearance().unwrap();
            let prefs = preferences::AppearancePreferences {
                text_size: size,
                ..writer.current().preferences()
            };
            writer.commit(&prefs, None, store::WallpaperEdit::Keep).unwrap();
            writer.project_app_files();
            drop(writer);
            let written = fs::read_to_string(&palette).unwrap();
            let fonts: Vec<_> = written.lines().filter(|line| line.starts_with("font-size")).collect();
            assert!(written.starts_with(shipped), "{label} at {size}");
            let points = if size.is_default() {
                assert_eq!(written, shipped, "{label}");
                own
            } else {
                let [font] = fonts[..] else {
                    panic!("{label} at {size}: {fonts:?}")
                };
                font.strip_prefix("font-size = ").unwrap().parse::<f32>().unwrap()
            };
            assert_eq!((points * 2.).fract(), 0., "{label} at {size}");
            assert!(points > previous, "{label} at {size}");
            let exact = own * f32::from(size.px()) / 13.;
            assert!(
                (points - exact).abs() <= 0.25,
                "{label} at {size}: {points} for {exact}"
            );
            previous = points;
        }
        assert_eq!(fs::read_to_string(dir.join("config")).unwrap(), config, "{label}");
    }
}

#[test]
fn foot_and_an_unlinked_ghostty_take_no_ghostty_font_size() {
    use crate::typography::TextSize;

    let fx = TestFixture::new("ghostty-unlinked");
    let dir = fx.store.xdg_config_dir().join("ghostty");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("config"), "font-size = 13\n").unwrap();
    let mut writer = fx.store.lock_appearance().unwrap();
    let prefs = preferences::AppearancePreferences {
        text_size: TextSize::new(20).unwrap(),
        ..writer.current().preferences()
    };
    writer.commit(&prefs, None, store::WallpaperEdit::Keep).unwrap();
    writer.project_app_files();
    drop(writer);
    assert!(!fx.store.config_dir().join("ghostty.conf").exists());
    let foot = fs::read_to_string(fx.store.xdg_config_dir().join("foot/theme.ini")).unwrap();
    assert!(!foot.contains("font-size"), "{foot}");
    assert!(foot.contains("font=IBM Plex Mono:size=16"), "{foot}");
}

#[test]
fn changing_generated_files_cannot_replace_the_saved_design_or_pixels() {
    let fx = TestFixture::new("authoritative");
    let store = &fx.store;
    let original = wallpaper::Origin::Personal
        .encode(1, 1, [8; 16], &[1, 2, 3, 4])
        .unwrap();
    store
        .lock_appearance()
        .unwrap()
        .commit(
            &preferences::AppearancePreferences::default(),
            None,
            store::WallpaperEdit::Replace(&original),
        )
        .unwrap();
    let active = store.apply_theme("nord", Some("quiet-signal.png"), Some(true)).unwrap();
    let identity = store.load_identity().unwrap();
    let fingerprint = store.active_fingerprint();
    fs::write(store.xdg_config_dir().join("foot/theme.ini"), b"partial").unwrap();
    fs::remove_file(store.config_dir().join("ghostty.conf")).unwrap();
    assert_eq!(store.load_active(), active);
    assert_eq!(store.load_identity().unwrap(), identity);
    assert_eq!(store.active_fingerprint(), fingerprint);
    assert_eq!(
        store.display_appearance().unwrap().wallpaper_bytes(store).unwrap(),
        Some(original)
    );
}

#[test]
fn a_failed_app_does_not_hide_the_commit_or_skip_other_apps() {
    let fx = TestFixture::new("independent-app-files");
    let store = &fx.store;
    let xdg = store.xdg_config_dir();
    fs::create_dir_all(xdg.join("foot/theme.ini")).unwrap();
    fs::create_dir_all(xdg.join("gtk-3.0/colors.css")).unwrap();

    let warning = store.apply_theme("nullkeel-light", None, None).unwrap_err();
    let saved = store.display_appearance().unwrap();
    assert_eq!(saved.revision(), 1);
    assert_eq!(saved.theme_id(), "nullkeel-light");
    let active = saved.active(store);
    assert_eq!(
        fs::read_to_string(store.config_dir().join("ghostty.conf")).unwrap(),
        generators::render_ghostty(&active)
    );
    assert_eq!(
        fs::read_to_string(xdg.join("gtk-4.0/colors.css")).unwrap(),
        render_gtk_css(&active)
    );
    assert!(warning.contains("saved") && warning.contains("Foot") && warning.contains("GTK 3"));
    assert!(!warning.contains('/') && !warning.contains("Ghostty") && !warning.contains("GTK 4"));
}

#[test]
fn a_dangling_personal_include_is_never_replaced() {
    let fx = TestFixture::new("linked-app-entry");
    let xdg = fx.store.xdg_config_dir();
    for file in ["foot/foot.ini", "gtk-3.0/gtk.css", "gtk-4.0/gtk.css"] {
        let path = xdg.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink("personal", &path).unwrap();
    }
    let _ = fx.store.apply_theme("nullkeel-light", None, None);
    for file in ["foot/foot.ini", "gtk-3.0/gtk.css", "gtk-4.0/gtk.css"] {
        assert_eq!(fs::read_link(xdg.join(file)).unwrap(), Path::new("personal"));
    }
    assert!(xdg.join("gtk-4.0/colors.css").is_file());
}
