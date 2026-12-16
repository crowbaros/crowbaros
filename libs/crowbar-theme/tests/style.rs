// SPDX-License-Identifier: MIT

use crowbar_theme::{
    personalization::Source,
    style::{Density, Style, StyleSettings},
};

#[test]
fn six_styles_keep_their_shape_at_every_density_and_glass_can_fall_back_without_losing_the_choice() {
    for (style, border, radius, shadow, opacity) in [
        (Style::Crowbar, 1, 8, 0, 100),
        (Style::Minimal, 0, 4, 0, 100),
        (Style::Glass, 1, 10, 8, 90),
        (Style::Sharp, 1, 0, 0, 100),
        (Style::Soft, 0, 14, 12, 100),
        (Style::Classic, 2, 2, 4, 100),
    ] {
        for (density, gap, icon, title) in [
            (Density::Compact, 2, 16, 24),
            (Density::Comfortable, 4, 20, 28),
            (Density::Spacious, 6, 24, 32),
        ] {
            let choice = StyleSettings {
                style,
                density,
                ..Default::default()
            };
            let preview = choice.resolve(true);
            assert_eq!(
                (preview.frame_border, preview.corners, preview.shadow),
                (border, radius, shadow)
            );
            assert_eq!(
                (preview.gap, preview.dock_icon, preview.title_height),
                (gap, icon, title)
            );
            assert_eq!(preview.opacity.value, opacity);
            let solid = choice.resolve(false);
            assert_eq!(solid.opacity.value, 100);
            assert_eq!(solid.opacity.choice, opacity);
            assert_eq!(solid.opacity.source == Source::Fallback, style == Style::Glass);
            assert_eq!(solid.opacity.choice_source, Source::Style);
            assert_eq!(choice.resolve(true), preview);
        }
    }
    let default = StyleSettings::default();
    assert_eq!((default.style, default.density), (Style::Crowbar, Density::Comfortable));
    assert_eq!(default.resolve(true).bar_height, 24);
}

#[test]
fn individual_controls_override_the_starting_style_and_stay_within_the_bar_and_dock() {
    use crowbar_theme::style::{Border, Corners, Opacity, Shadow, Size};
    let mut settings = StyleSettings {
        style: Style::Soft,
        density: Density::Compact,
        bar_height: Size::Medium,
        dock_icons: Size::Large,
        frame_border: Border::Bold,
        corners: Corners::Square,
        shadow: Shadow::None,
        opacity: Opacity::Tinted,
        effects: Default::default(),
    };
    for style in [Style::Soft, Style::Classic, Style::Glass] {
        settings.style = style;
        let metrics = settings.resolve(true);
        assert_eq!((metrics.bar_height, metrics.dock_icon, metrics.gap), (22, 24, 2));
        assert_eq!((metrics.frame_border, metrics.corners, metrics.shadow), (2, 0, 0));
        assert_eq!(metrics.opacity.value, 96);
        assert_eq!(metrics.opacity.source, Source::Locked);
        let fallback = settings.resolve(false);
        assert_eq!((fallback.opacity.value, fallback.opacity.choice), (100, 96));
        assert_eq!(fallback.opacity.choice_source, Source::Locked);
    }
    settings.opacity = Opacity::Inherit;
    assert_eq!(settings.resolve(true).opacity.value, 90);
    settings.dock_icons = Size::Inherit;
    assert_eq!(settings.resolve(true).dock_icon, 16);
    let mut invalid = serde_json::to_value(settings).unwrap();
    for key in [
        "bar_height",
        "dock_icons",
        "frame_border",
        "corners",
        "opacity",
        "shadow",
        "auto_hide",
    ] {
        let original = invalid.clone();
        invalid[key] = "unbounded".into();
        assert!(serde_json::from_value::<StyleSettings>(invalid).is_err(), "{key}");
        invalid = original;
    }
}

#[test]
fn switching_palettes_preserves_the_style_and_recovery_clears_it_without_erasing_history() {
    use crowbar_theme::{ThemeStore, builtin, store::WallpaperEdit, style::Size};
    let root = tempfile::tempdir().unwrap();
    let open = || ThemeStore::new(root.path().join("config"), root.path().join("themes"));
    let store = open();
    let base = store.display_appearance().unwrap();
    assert_eq!(base.personalization().visuals, StyleSettings::default());
    assert!(!store.config_dir().exists());
    let chosen = StyleSettings {
        style: Style::Glass,
        density: Density::Compact,
        dock_icons: Size::Large,
        ..Default::default()
    };
    let mut draft = base.personalization().draft();
    draft.values.visuals = chosen;
    let mut writer = store.lock_appearance().unwrap();
    writer.stage_personalization(&base, &draft).unwrap();
    writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
    drop(writer);
    assert_eq!(open().load_active().visuals, chosen);
    store.apply_theme("nord", None, None).unwrap();
    let active = open().load_active();
    assert_eq!(active.colors, builtin::nord().colors);
    assert_eq!(active.visuals, chosen);
    let wire = serde_json::to_vec(&active).unwrap();
    assert_eq!(
        serde_json::from_slice::<crowbar_theme::ActiveTheme>(&wire).unwrap(),
        active
    );
    drop(store.reset_appearance(false).unwrap());
    assert_eq!(open().load_active().visuals, StyleSettings::default());
    assert_eq!(store.history_choice(1).unwrap().personalization().visuals, chosen);
}

#[test]
fn drafts_merge_different_style_controls_and_keep_a_contested_inherited_value() {
    use crowbar_theme::{ThemeStore, store::WallpaperEdit, style::Size};
    let root = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(root.path().join("config"), root.path().join("themes"));
    let mut writer = store.lock_appearance().unwrap();
    let base = writer.current().clone();
    let mut draft = base.personalization().draft();
    draft.values.visuals.style = Style::Minimal;
    draft.values.visuals.dock_icons = Size::Small;
    let mut other = base.personalization().draft();
    other.values.visuals.density = Density::Spacious;
    writer.stage_personalization(&base, &other).unwrap();
    writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
    draft.follow(writer.current().personalization());
    assert_eq!(draft.values.visuals.density, Density::Spacious);
    let current = writer.current().clone();
    let mut competing = current.personalization().draft();
    competing.values.visuals.dock_icons = Size::Large;
    writer.stage_personalization(&current, &competing).unwrap();
    writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
    draft.follow(writer.current().personalization());
    draft.values.visuals.dock_icons = Size::Inherit;
    draft.follow(writer.current().personalization());
    assert_eq!(
        draft.conflicts(writer.current(), None),
        ["Dock icons · Saved Large · Draft Inherit"]
    );
    assert_eq!(
        writer.stage_personalization(&base, &draft).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert_eq!(writer.current().personalization().visuals.style, Style::Crowbar);
    let undo = writer.prepare_undo(2).unwrap();
    writer.apply_history(undo).unwrap();
    draft.follow(writer.current().personalization());
    assert!(draft.conflicts(writer.current(), None).is_empty());
    writer.stage_personalization(&base, &draft).unwrap();
    writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
    let saved = writer.current().personalization().visuals;
    assert_eq!(
        (saved.style, saved.density, saved.dock_icons),
        (Style::Minimal, Density::Spacious, Size::Inherit)
    );
}

#[test]
fn history_undoes_only_uncontested_style_fields_and_restores_the_whole_style() {
    use crowbar_theme::{
        ThemeStore,
        store::{AppearanceField::Visual, WallpaperEdit},
        style::{Effects, Size, StyleField},
    };
    let root = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(root.path().join("config"), root.path().join("themes"));
    let mut writer = store.lock_appearance().unwrap();
    let first = StyleSettings {
        style: Style::Glass,
        density: Density::Spacious,
        effects: Effects::Minimal,
        ..Default::default()
    };
    let later = StyleSettings {
        density: Density::Compact,
        bar_height: Size::Medium,
        ..first
    };
    for settings in [first, later] {
        let base = writer.current().clone();
        let mut draft = base.personalization().draft();
        draft.values.visuals = settings;
        writer.stage_personalization(&base, &draft).unwrap();
        writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
    }
    let entries = store.appearance_history().unwrap();
    assert_eq!(entries[0].before.visuals, first);
    assert_eq!(entries[0].after.visuals, later);
    assert_eq!(
        serde_json::to_value(&entries[0].fields).unwrap(),
        serde_json::json!(["density", "bar-height"])
    );
    assert_eq!(
        serde_json::from_value::<crowbar_theme::store::HistoryEntry>(serde_json::to_value(&entries[0]).unwrap())
            .unwrap(),
        entries[0]
    );
    let undo = writer.prepare_undo(1).unwrap();
    assert_eq!(undo.conflicts(), [Visual(StyleField::Density)]);
    assert_eq!(undo.fields(), [Visual(StyleField::Style), Visual(StyleField::Effects)]);
    writer.apply_history(undo).unwrap();
    assert_eq!(
        writer.current().personalization().visuals,
        StyleSettings {
            style: Style::Crowbar,
            effects: Effects::Automatic,
            ..later
        }
    );
    let restore = writer.prepare_restore(1).unwrap();
    writer.apply_history(restore).unwrap();
    assert_eq!(writer.current().personalization().visuals, first);
}

#[test]
fn glass_resolves_to_the_shell_control_fixture_on_a_display_without_blur() {
    let caps: serde_json::Value = serde_json::from_str(include_str!(
        "../../../compositor/tests/fixtures/shell-control/frame_capabilities.reply.json"
    ))
    .unwrap();
    let request: serde_json::Value = serde_json::from_str(include_str!(
        "../../../compositor/tests/fixtures/shell-control/set_frame_style.request.json"
    ))
    .unwrap();
    let choice = StyleSettings {
        style: Style::Glass,
        ..Default::default()
    };
    let frame = choice.resolve(caps["blur"].as_bool().unwrap());
    assert_eq!(caps["version"], request["version"]);
    assert_eq!(caps["shadows"], true);
    assert_eq!(caps["icons"], true);
    assert_eq!(caps["cursor"], true);
    let cursor = crowbar_theme::cursor::Selection::default();
    assert_eq!(request["cursor_family"], serde_json::to_value(cursor.family).unwrap());
    assert_eq!(request["cursor_size"], cursor.size.pixels());
    assert_eq!(
        request["icons"],
        serde_json::to_value(crowbar_theme::icons::Treatment::default()).unwrap()
    );
    assert_eq!(request["border"], frame.frame_border);
    assert_eq!(request["radius"], frame.corners);
    assert_eq!(request["shadow"], frame.shadow);
    assert_eq!(request["opacity"], frame.opacity.value);
    assert_eq!(frame.opacity.source, Source::Fallback);
    assert_eq!(frame.opacity.choice, 90);
}

#[test]
fn effects_default_on_existing_styles_and_reduce_only_the_rendered_materials() {
    let original = serde_json::json!({
        "style":"glass", "density":"compact", "bar_height":"small", "dock_icons":"large",
        "frame_border":"bold", "corners":"soft", "shadow":"deep", "opacity":"glass"
    });
    let old: StyleSettings = serde_json::from_value(original.clone()).unwrap();
    assert_eq!(serde_json::to_value(old).unwrap()["effects"], "automatic");
    for effects in ["automatic", "full", "minimal"] {
        let mut value = original.clone();
        value["effects"] = effects.into();
        let saved: StyleSettings = serde_json::from_value(value.clone()).unwrap();
        for blur in [false, true] {
            let rendered = saved.resolve(blur);
            assert_eq!(rendered.frame_border, 2);
            assert_eq!(rendered.corners, 14);
            assert_eq!(rendered.shadow, if effects == "minimal" { 0 } else { 12 });
            let fallback = effects == "minimal" || !blur;
            assert_eq!(rendered.opacity.choice, 90);
            assert_eq!(rendered.opacity.value, if fallback { 100 } else { 90 });
            assert_eq!(rendered.opacity.source == Source::Fallback, fallback);
            assert_eq!(serde_json::to_value(saved).unwrap(), value);
        }
    }
    for invalid in [serde_json::json!(null), serde_json::json!("blur"), serde_json::json!(1)] {
        let mut value = original.clone();
        value["effects"] = invalid;
        assert!(serde_json::from_value::<StyleSettings>(value).is_err());
    }
}
