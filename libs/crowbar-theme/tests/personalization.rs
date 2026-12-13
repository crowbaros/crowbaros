// SPDX-License-Identifier: MIT

use crowbar_theme::personalization::{Field, Source};

#[test]
fn a_locked_monospace_font_wins_in_every_app_until_unlocked() {
    let mut font = Field {
        locked: Some("IBM Plex Mono"),
        app: Some("JetBrains Mono"),
        profile: Some("Space Mono"),
        adjustment: Some("Source Code Pro"),
        variant: Some("Light Mono"),
        author: Some("Book Mono"),
        ..Field::default()
    };
    for (source, value) in [
        (Source::Locked, "IBM Plex Mono"),
        (Source::App, "JetBrains Mono"),
        (Source::Profile, "Space Mono"),
        (Source::Adjustment, "Source Code Pro"),
        (Source::Variant, "Light Mono"),
        (Source::Author, "Book Mono"),
        (Source::Default, "Monospace"),
    ] {
        let resolved = font.resolve("Monospace");
        assert_eq!((resolved.source, resolved.value), (source, value));
        assert_eq!((resolved.choice_source, resolved.choice), (source, value));
        match source {
            Source::Locked => font.locked = None,
            Source::App => font.app = None,
            Source::Profile => font.profile = None,
            Source::Adjustment => font.adjustment = None,
            Source::Variant => font.variant = None,
            Source::Author => font.author = None,
            _ => (),
        }
    }
}

#[test]
fn protected_and_accessible_presentations_leave_the_chosen_value_intact() {
    let mut material = Field {
        style: Some("Glass"),
        variant: Some("Paper"),
        fallback: Some("Opaque"),
        ..Field::default()
    };
    assert_eq!(material.resolve("Classic").source, Source::Fallback);
    assert_eq!(material.resolve("Classic").value, "Opaque");
    assert_eq!(material.resolve("Classic").choice, "Glass");
    material.fallback = None;
    assert_eq!(material.resolve("Classic").source, Source::Style);
    assert_eq!(material.resolve("Classic").value, "Glass");

    let mut accent = Field {
        locked: Some(0xff8c42),
        studio: Some(0xcccccc),
        accessibility: Some(0xffffff),
        protected: Some(0x00ff00),
        ..Field::default()
    };
    for (source, value) in [
        (Source::Protected, 0x00ff00),
        (Source::Accessibility, 0xffffff),
        (Source::Studio, 0xcccccc),
        (Source::Locked, 0xff8c42),
    ] {
        let result = accent.resolve(0);
        assert_eq!((result.source, result.value), (source, value));
        assert_eq!((result.choice_source, result.choice), (Source::Locked, 0xff8c42));
        match source {
            Source::Protected => accent.protected = None,
            Source::Accessibility => accent.accessibility = None,
            Source::Studio => accent.studio = None,
            _ => (),
        }
    }
}

#[test]
fn accent_edits_keep_the_requested_color_beneath_studio_and_readable_fills() {
    use crowbar_theme::{
        ThemeColors, builtin, contrast_ratio,
        personalization::{Accent, Accents},
    };
    let orange = "#ff8c42".parse::<Accent>().unwrap();
    assert_eq!(orange.to_string(), "#ff8c42");
    assert!("no color".parse::<Accent>().is_err());
    let local = Accents {
        adjustment: Some(orange),
        locked: None,
    };
    let dark = builtin::nullkeel_dark().colors;
    assert_eq!(local.resolve(&dark, false).source, Source::Adjustment);
    assert_eq!(local.colors(&dark, false).accent, 0xff8c42);
    let blue = "#587dfb".parse().unwrap();
    let locked = Accents {
        locked: Some(blue),
        ..local
    };
    let masked = locked.resolve(&dark, true);
    assert_eq!((masked.choice, masked.choice_source), (blue, Source::Locked));
    assert_eq!(masked.source, Source::Studio);
    assert_eq!(masked.value.rgb(), ThemeColors::studio_neutral().accent);
    assert_eq!(locked.colors(&dark, true), ThemeColors::studio_neutral());
    for (id, colors) in crowbar_theme::review::variants() {
        let inherited = Accents::default();
        assert_eq!(inherited.colors(&colors, false), colors);
        assert_eq!(inherited.resolve(&colors, false).source, Source::Author);
        for requested in [orange, blue, "#000000".parse().unwrap(), "#ffffff".parse().unwrap()] {
            let edits = Accents {
                locked: Some(requested),
                ..local
            };
            let view = edits.resolve(&colors, false);
            let palette = edits.colors(&colors, false);
            assert_eq!((view.choice, view.choice_source), (requested, Source::Locked));
            assert_eq!(view.value.rgb(), palette.accent);
            assert_eq!(view.source == Source::Accessibility, view.value != requested);
            for surface in [palette.canvas, palette.surface, palette.surface_elevated] {
                assert!(contrast_ratio(palette.accent, surface) >= 4.5, "{id} {requested}");
            }
            assert!(
                contrast_ratio(palette.on_accent, palette.accent) >= 4.5,
                "{id} {requested}"
            );
            assert_eq!(palette.ansi, colors.ansi);
        }
    }
}

#[test]
fn edits_follow_the_selected_theme_across_restarts_and_locks_survive_a_local_reset() {
    use crowbar_theme::{ThemeStore, builtin, personalization::Accents, store::WallpaperEdit};
    let root = tempfile::tempdir().unwrap();
    let open = || ThemeStore::new(root.path().join("config"), root.path().join("system"));
    let dark = builtin::nullkeel_dark();
    let light = builtin::nullkeel_light();
    let orange = "#ff8c42".parse().unwrap();
    let blue = "#2255aa".parse().unwrap();
    let store = open();
    let start = store.display_appearance().unwrap();
    assert_eq!(start.accents(), Accents::default());
    assert_eq!(start.accent().source, Source::Author);
    assert!(!store.config_dir().exists());

    let mut draft = start.personalization().clone();
    draft.set_accent(&dark, Some(orange));
    let mut writer = store.lock_appearance().unwrap();
    writer.stage_personalization(&start, &draft).unwrap();
    writer.commit(&start.preferences(), None, WallpaperEdit::Keep).unwrap();
    drop(writer);
    let saved = open().display_appearance().unwrap();
    assert_eq!(saved.revision(), 1);
    assert_eq!(saved.active(&store).colors.accent, 0xff8c42);
    assert!(saved.matches_theme(&dark));
    assert_eq!(saved.colors(), &dark.colors);
    assert_eq!(saved.accent().choice_source, Source::Adjustment);

    let mut other = dark.clone();
    other.builtin = false;
    assert_eq!(saved.personalization().accents(&other), Accents::default());
    store.apply_theme(&light.id, None, None).unwrap();
    let saved = open().display_appearance().unwrap();
    assert_eq!(saved.accent().source, Source::Author);
    assert_eq!(saved.effective_colors(), light.colors);
    let mut draft = saved.personalization().clone();
    draft.set_accent(&light, Some(blue));
    draft.locked_accent = Some(orange);
    let mut writer = store.lock_appearance().unwrap();
    writer.stage_personalization(&saved, &draft).unwrap();
    writer.commit(&saved.preferences(), None, WallpaperEdit::Keep).unwrap();
    drop(writer);
    store.apply_theme(&dark.id, None, None).unwrap();
    let saved = open().display_appearance().unwrap();
    assert_eq!(saved.revision(), 4);
    assert_eq!(saved.accents().adjustment, Some(orange));
    assert_eq!(saved.accent().choice_source, Source::Locked);
    let mut draft = saved.personalization().clone();
    draft.set_accent(&dark, None);
    let mut writer = store.lock_appearance().unwrap();
    writer.stage_personalization(&saved, &draft).unwrap();
    writer.commit(&saved.preferences(), None, WallpaperEdit::Keep).unwrap();
    assert_eq!(writer.current().accents().adjustment, None);
    assert_eq!(writer.current().accent().choice_source, Source::Locked);
    let saved = writer.current().clone();
    draft.locked_accent = None;
    writer.stage_personalization(&saved, &draft).unwrap();
    writer.commit(&saved.preferences(), None, WallpaperEdit::Keep).unwrap();
    assert_eq!(writer.current().effective_colors(), dark.colors);
    drop(writer);

    store.apply_theme(&light.id, None, None).unwrap();
    let saved = open().display_appearance().unwrap();
    assert_eq!(saved.accent().choice, blue);
    assert_eq!(saved.accent().source, Source::Adjustment);
}
