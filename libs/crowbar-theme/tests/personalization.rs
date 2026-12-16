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
    for crowbar_theme::review::Variant { name: id, colors, .. } in crowbar_theme::review::variants() {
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
fn an_accent_on_mixed_surfaces_uses_the_readable_author_color_before_an_extreme() {
    use crowbar_theme::{builtin, contrast_ratio, personalization::Accents};
    let mut colors = builtin::nullkeel_dark().colors;
    colors.canvas = 0;
    colors.surface = 0xffffff;
    colors.surface_elevated = 0x050505;
    colors.accent = 0x777677;
    let requested = "#ffffff".parse().unwrap();
    let accents = Accents {
        adjustment: Some(requested),
        locked: None,
    };
    let resolved = accents.resolve(&colors, false);
    assert_eq!(resolved.choice, requested);
    assert_eq!(resolved.choice_source, Source::Adjustment);
    assert_eq!(resolved.source, Source::Accessibility);
    let displayed = accents.colors(&colors, false);
    assert_eq!(displayed.accent, colors.accent);
    for surface in [colors.canvas, colors.surface, colors.surface_elevated] {
        assert!(contrast_ratio(displayed.accent, surface) >= 4.5);
    }
    assert!(contrast_ratio(displayed.on_accent, displayed.accent) >= 4.5);
}

#[test]
fn an_unattainable_accent_target_keeps_the_strongest_minimum_contrast_on_mixed_surfaces() {
    use crowbar_theme::{builtin, contrast_ratio, personalization::Accents};
    let mut colors = builtin::nullkeel_dark().colors;
    colors.canvas = 0;
    colors.surface = 0xffffff;
    colors.surface_elevated = 0x777777;
    colors.accent = 0xeeeeee;
    let requested = "#000000".parse().unwrap();
    let accents = Accents {
        adjustment: None,
        locked: Some(requested),
    };
    let floor = |ink| {
        [colors.canvas, colors.surface, colors.surface_elevated]
            .map(|bg| contrast_ratio(ink, bg))
            .into_iter()
            .fold(21., f64::min)
    };
    let displayed = accents.colors(&colors, false);
    let best_gray = (0..=255).map(|v| floor(v * 0x010101)).fold(0., f64::max);
    assert!(floor(displayed.accent) >= best_gray);
    assert_eq!(accents.resolve(&colors, false).choice, requested);
    assert!(contrast_ratio(displayed.on_accent, displayed.accent) >= 4.5);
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

    let mut draft = start.personalization().draft();
    draft.values.set_accent(&dark, Some(orange));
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
    let mut draft = saved.personalization().draft();
    draft.values.set_accent(&light, Some(blue));
    draft.values.locked_accent = Some(orange);
    let mut writer = store.lock_appearance().unwrap();
    writer.stage_personalization(&saved, &draft).unwrap();
    writer.commit(&saved.preferences(), None, WallpaperEdit::Keep).unwrap();
    drop(writer);
    store.apply_theme(&dark.id, None, None).unwrap();
    let saved = open().display_appearance().unwrap();
    assert_eq!(saved.revision(), 4);
    assert_eq!(saved.accents().adjustment, Some(orange));
    assert_eq!(saved.accent().choice_source, Source::Locked);
    let mut draft = saved.personalization().draft();
    draft.values.set_accent(&dark, None);
    let mut writer = store.lock_appearance().unwrap();
    writer.stage_personalization(&saved, &draft).unwrap();
    writer.commit(&saved.preferences(), None, WallpaperEdit::Keep).unwrap();
    assert_eq!(writer.current().accents().adjustment, None);
    assert_eq!(writer.current().accent().choice_source, Source::Locked);
    let saved = writer.current().clone();
    let mut draft = saved.personalization().draft();
    draft.values.locked_accent = None;
    writer.stage_personalization(&saved, &draft).unwrap();
    writer.commit(&saved.preferences(), None, WallpaperEdit::Keep).unwrap();
    assert_eq!(writer.current().effective_colors(), dark.colors);
    drop(writer);

    store.apply_theme(&light.id, None, None).unwrap();
    let saved = open().display_appearance().unwrap();
    assert_eq!(saved.accent().choice, blue);
    assert_eq!(saved.accent().source, Source::Adjustment);
}

#[test]
fn returning_to_the_reviewed_accent_preserves_only_an_unresolved_conflict() {
    use crowbar_theme::{ThemeStore, builtin, store::WallpaperEdit};
    let root = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(root.path().join("config"), root.path().join("system"));
    let mut writer = store.lock_appearance().unwrap();
    let dark = builtin::nullkeel_dark();
    let mut copy = dark.clone();
    copy.builtin = false;
    let blue = "#587dfb".parse().unwrap();
    let green = "#46c992".parse().unwrap();
    let orange = "#ff8c42".parse().unwrap();
    let start = writer.current().clone();
    let mut seed = start.personalization().draft();
    seed.values.set_accent(&dark, Some(blue));
    writer.stage_personalization(&start, &seed).unwrap();
    writer.commit(&start.preferences(), None, WallpaperEdit::Keep).unwrap();
    let base = writer.current().clone();
    let mut draft = base.personalization().draft();
    draft.values.set_accent(&dark, Some(orange));
    draft.values.set_accent(&dark, Some(blue));
    assert!(!draft.changed());
    draft.values.set_accent(&dark, Some(orange));
    let mut other = base.personalization().draft();
    other.values.set_accent(&dark, Some(green));
    writer.stage_personalization(&base, &other).unwrap();
    writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
    draft.follow(writer.current().personalization());
    draft.values.set_accent(&dark, Some(blue));
    assert!(draft.changed());
    let next = writer.current().clone();
    let mut unrelated = next.personalization().draft();
    unrelated.values.set_accent(&copy, Some(orange));
    writer.stage_personalization(&next, &unrelated).unwrap();
    writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
    draft.follow(writer.current().personalization());
    assert_eq!(draft.values.accents(&dark).adjustment, Some(blue));
    assert_eq!(draft.values.accents(&copy).adjustment, Some(orange));
    assert_eq!(
        draft.conflicts(writer.current(), Some(&dark)),
        ["Accent for nullkeel-dark · Saved #46c992 · Draft #587dfb"]
    );
    assert_eq!(
        writer.stage_personalization(&base, &draft).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    let revert = writer.prepare_undo(next.revision()).unwrap();
    writer.apply_history(revert).unwrap();
    draft.follow(writer.current().personalization());
    assert!(!draft.changed());
    assert_eq!(&draft.values, writer.current().personalization());
}

#[test]
fn a_failed_publication_cannot_apply_its_staged_accent_to_the_next_save() {
    use crowbar_theme::{ThemeStore, builtin, store::WallpaperEdit};
    let root = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(root.path().join("config"), root.path().join("system"));
    let mut writer = store.lock_appearance().unwrap();
    let base = writer.current().clone();
    let mut draft = base.personalization().draft();
    draft
        .values
        .set_accent(&builtin::nullkeel_dark(), Some("#ff8c42".parse().unwrap()));
    let mut invalid = base.preferences();
    invalid.schema_version = 0;
    writer.stage_personalization(&base, &draft).unwrap();
    assert!(writer.commit(&invalid, None, WallpaperEdit::Keep).is_err());
    let mut prefs = base.preferences();
    prefs.reduced_motion = !prefs.reduced_motion;
    writer.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
    assert_eq!(writer.current().personalization(), base.personalization());
    writer.stage_personalization(&base, &draft).unwrap();
    assert!(writer.commit_background("missing.png", b"invalid").is_err());
    writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
    assert_eq!(writer.current().personalization(), base.personalization());
}

#[test]
fn undo_merges_other_themes_and_a_new_lock_and_restore_can_be_reversed() {
    use crowbar_theme::{
        ThemeStore, builtin,
        store::{AppearanceField, WallpaperEdit},
    };
    let root = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(root.path().join("config"), root.path().join("system"));
    let dark = builtin::nullkeel_dark();
    let light = builtin::nullkeel_light();
    let orange = "#ff8c42".parse().unwrap();
    let blue = "#2255aa".parse().unwrap();
    let mut writer = store.lock_appearance().unwrap();
    let start = writer.current().clone();
    let mut draft = start.personalization().draft();
    draft.values.set_accent(&dark, Some(orange));
    writer.stage_personalization(&start, &draft).unwrap();
    writer.commit(&start.preferences(), None, WallpaperEdit::Keep).unwrap();
    let first = writer.current().clone();
    assert_eq!(store.appearance_history().unwrap()[0].fields, [AppearanceField::Accent]);
    let mut concurrent = start.personalization().draft();
    concurrent.values.set_accent(&light, Some(blue));
    concurrent.values.locked_accent = Some(blue);
    writer.stage_personalization(&start, &concurrent).unwrap();
    writer.commit(&start.preferences(), None, WallpaperEdit::Keep).unwrap();
    assert_eq!(writer.current().accents().adjustment, Some(orange));
    assert_eq!(writer.current().accents().locked, Some(blue));
    assert_eq!(
        writer.current().personalization().accents(&light).adjustment,
        Some(blue)
    );
    let second = writer.current().clone();
    let plan = writer.prepare_undo(first.revision()).unwrap();
    assert!(plan.conflicts().is_empty());
    writer.apply_history(plan).unwrap();
    assert_eq!(writer.current().personalization(), &concurrent.values);
    let before_restore = writer.current().clone();
    let restore = writer.prepare_restore(first.revision()).unwrap();
    writer.apply_history(restore).unwrap();
    assert_eq!(writer.current().accents(), first.accents());
    assert_eq!(
        writer.current().personalization().accents(&light).adjustment,
        Some(blue)
    );
    let undo = writer.prepare_undo(writer.current().revision()).unwrap();
    writer.apply_history(undo).unwrap();
    assert_eq!(writer.current().personalization(), before_restore.personalization());
    let mut stale = second.personalization().draft();
    stale.values.set_accent(&dark, Some(blue));
    assert_eq!(
        writer.stage_personalization(&second, &stale).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert_eq!(store.display_appearance().unwrap(), *writer.current());
}

#[test]
fn overlapping_accent_edits_require_the_reviewed_revision_even_when_they_are_hidden() {
    use crowbar_theme::{
        ThemeStore, builtin,
        store::{AppearanceField, WallpaperEdit},
    };
    let root = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(root.path().join("config"), root.path().join("system"));
    let mut writer = store.lock_appearance().unwrap();
    let mut neutral = writer.current().preferences();
    neutral.studio = true;
    writer.commit(&neutral, None, WallpaperEdit::Keep).unwrap();
    for requested in ["#ff8c42", "#3355bb"] {
        let base = writer.current().clone();
        let mut draft = base.personalization().draft();
        draft
            .values
            .set_accent(&builtin::nullkeel_dark(), Some(requested.parse().unwrap()));
        writer.stage_personalization(&base, &draft).unwrap();
        writer.commit(&neutral, None, WallpaperEdit::Keep).unwrap();
        assert_eq!(writer.current().accent().source, Source::Studio);
    }
    let conflict = writer.prepare_undo(2).unwrap();
    assert_eq!(conflict.conflicts(), [AppearanceField::Accent]);
    assert!(conflict.fields().is_empty());
    assert!(writer.prepare_undo_including_conflicts(2, 2).is_err());
    let confirmed = writer.prepare_undo_including_conflicts(2, 3).unwrap();
    writer.apply_history(confirmed).unwrap();
    assert_eq!(writer.current().accent().choice_source, Source::Author);
    assert!(writer.current().preferences().studio);
}

#[test]
fn restoring_or_undoing_an_accent_at_capacity_leaves_other_designs_intact() {
    use crowbar_theme::{ThemeStore, builtin, store::WallpaperEdit};
    use std::io::ErrorKind;
    let root = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(root.path().join("config"), root.path().join("system"));
    let mut writer = store.lock_appearance().unwrap();
    let prefs = writer.current().preferences();
    let dark = builtin::nullkeel_dark();
    let orange = "#ff8c42".parse().unwrap();
    for value in [Some(orange), None] {
        let base = writer.current().clone();
        let mut draft = base.personalization().draft();
        draft.values.set_accent(&dark, value);
        writer.stage_personalization(&base, &draft).unwrap();
        writer.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
    }
    let base = writer.current().clone();
    let mut full = base.personalization().draft();
    let mut other = builtin::nord();
    for index in 0..128 {
        other.id = format!("design-{index}");
        full.values.set_accent(&other, Some(orange));
    }
    writer.stage_personalization(&base, &full).unwrap();
    writer.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
    let saved = writer.current().clone();
    let mut extra = saved.personalization().draft();
    extra.values.set_accent(&dark, Some(orange));
    let direct = writer.stage_personalization(&saved, &extra).unwrap_err();
    assert_eq!(direct.kind(), ErrorKind::InvalidInput);
    for plan in [writer.prepare_restore(1), writer.prepare_undo(2)] {
        let error = plan.and_then(|plan| writer.apply_history(plan)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
        assert_eq!(error.to_string(), direct.to_string());
        assert_eq!(store.display_appearance().unwrap(), saved);
    }
    let mut remove = saved.personalization().draft();
    remove.values.set_accent(&other, None);
    writer.stage_personalization(&saved, &remove).unwrap();
    writer.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
    let restored = writer.prepare_restore(1).unwrap();
    writer.apply_history(restored).unwrap();
    assert_eq!(writer.current().accents().adjustment, Some(orange));
    other.id = "design-0".into();
    assert_eq!(
        writer.current().personalization().accents(&other).adjustment,
        Some(orange)
    );
}

#[test]
fn recovery_clears_all_accents_and_rejects_a_draft_from_before_the_reset() {
    use crowbar_theme::{ThemeStore, builtin, store::WallpaperEdit};
    let root = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(root.path().join("config"), root.path().join("system"));
    let mut writer = store.lock_appearance().unwrap();
    let base = writer.current().clone();
    let orange = "#ff8c42".parse().unwrap();
    let mut draft = base.personalization().draft();
    draft.values.set_accent(&builtin::nullkeel_dark(), Some(orange));
    draft.values.set_accent(&builtin::nord(), Some(orange));
    draft.values.locked_accent = Some("#2255aa".parse().unwrap());
    writer.stage_personalization(&base, &draft).unwrap();
    writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
    let first = writer.current().clone();
    let mut stale = first.personalization().draft();
    stale.values.set_accent(&builtin::nullkeel_light(), Some(orange));
    drop(writer);
    store.reset_appearance(false).unwrap();
    let mut writer = store.lock_appearance().unwrap();
    assert_eq!(writer.current().personalization(), base.personalization());
    assert_eq!(writer.current().accent().source, Source::Author);
    assert_eq!(
        writer.stage_personalization(&first, &stale).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    let undo = writer.prepare_undo(writer.current().revision()).unwrap();
    writer.apply_history(undo).unwrap();
    assert_eq!(writer.current().personalization(), first.personalization());
}

#[test]
fn canceled_locks_follow_new_values_and_leave_only_the_unrelated_edit_in_history() {
    use crowbar_theme::{
        ThemeStore,
        cursor::{CursorEdits, Family, Size},
        icons::{FolderColor, IconEdits, Treatment},
        store::{AppearanceField, PersonalizationDraft, SavedAppearance, WallpaperEdit},
        typography::{FontEdits, Pairing},
    };

    let locks = |draft: &mut PersonalizationDraft, base: &SavedAppearance, on| {
        let cursor = CursorEdits {
            lock_family: Some(on),
            lock_size: Some(on),
            ..Default::default()
        };
        let fonts = FontEdits {
            lock_interface: Some(on),
            lock_monospace: Some(on),
            ..Default::default()
        };
        let icons = IconEdits {
            lock: Some(on),
            ..Default::default()
        };
        draft.apply_cursor(base, None, cursor);
        draft.apply_fonts(base, None, fonts);
        draft.apply_icons(base, None, icons);
        draft.follow(base.personalization());
    };
    for locked in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let store = ThemeStore::new(root.path().join("config"), root.path().join("themes"));
        let mut writer = store.lock_appearance().unwrap();
        if locked {
            let start = writer.current().clone();
            let mut seed = start.personalization().draft();
            locks(&mut seed, &start, true);
            writer.stage_personalization(&start, &seed).unwrap();
            writer.commit(&start.preferences(), None, WallpaperEdit::Keep).unwrap();
        }
        let base = writer.current().clone();
        let mut draft = base.personalization().draft();
        let accent = Some("#46c992".parse().unwrap());
        draft.values.set_accent(&base, accent);
        locks(&mut draft, &base, !locked);
        locks(&mut draft, &base, locked);

        let mut other = base.personalization().draft();
        let cursor = CursorEdits {
            family: Some(Family::Solid),
            size: Some(Size::try_from(40).unwrap()),
            ..Default::default()
        };
        let fonts = FontEdits {
            pairing: Some(Pairing::Modern),
            ..Default::default()
        };
        let icons = IconEdits {
            treatment: Some(Treatment::Duotone),
            folder: Some(FolderColor::Gold),
            ..Default::default()
        };
        other.apply_cursor(&base, None, cursor);
        other.apply_fonts(&base, None, fonts);
        other.apply_icons(&base, None, icons);
        writer.stage_personalization(&base, &other).unwrap();
        writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
        assert!(draft.conflicting_fields(&base, writer.current()).is_empty());
        writer.stage_personalization(&base, &draft).unwrap();
        let latest = writer.current();
        draft.follow(latest.personalization());
        assert!(draft.conflicts(latest, None).is_empty());
        let mut expected = latest.personalization().clone();
        expected.set_accent(&base, accent);
        assert_eq!(draft.values, expected);
        writer.stage_personalization(&base, &draft).unwrap();
        writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
        assert_eq!(writer.current().personalization(), &expected);
        assert_eq!(store.appearance_history().unwrap()[0].fields, [AppearanceField::Accent]);
    }
}
