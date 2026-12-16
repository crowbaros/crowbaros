// SPDX-License-Identifier: MIT

use crowbar_theme::{
    ThemeStore, builtin,
    cursor::{Cursor, CursorEdits, Family, Reset, Size},
    personalization::Source,
    store::{AppearanceField, WallpaperEdit},
};

#[cfg(test)]
fn edit() -> CursorEdits {
    CursorEdits {
        family: Some(Family::Duotone),
        size: Some(Size::try_from(40).unwrap()),
        lock_size: Some(true),
        ..Default::default()
    }
}

#[test]
fn only_bundled_families_and_supported_logical_sizes_cross_the_boundary() {
    let mut choices = Cursor::default();
    let defaults = choices.resolve();
    assert_eq!(defaults.family.value, Family::Outline);
    assert_eq!(defaults.size.value.pixels(), 24);
    for family in Family::ALL {
        for pixels in [20, 24, 32, 40, 48] {
            let input = serde_json::json!({"family":family, "size":pixels});
            serde_json::from_value::<CursorEdits>(input.clone())
                .unwrap()
                .apply(&mut choices);
            assert_eq!(serde_json::to_value(choices.selection()).unwrap(), input);
        }
    }
    for invalid in [
        r#"{"family":"../cursor"}"#,
        r#"{"family":"missing"}"#,
        r#"{"size":null}"#,
        r#"{"size":22}"#,
        r#"{"size":-1}"#,
        r#"{"size":"24"}"#,
        r#"{"size":24.5}"#,
        r#"{"size":512}"#,
        r#"{"family":null}"#,
        r#"{"theme":"example"}"#,
        r#"{"size":20,"size":24}"#,
    ] {
        assert!(serde_json::from_str::<CursorEdits>(invalid).is_err(), "{invalid}");
    }
}

#[test]
fn size_and_family_can_be_locked_inherited_and_unlocked_independently() {
    let mut cursor = Cursor::default();
    edit().apply(&mut cursor);
    assert_eq!(cursor.resolve().family.source, Source::Adjustment);
    assert_eq!(cursor.resolve().size.source, Source::Locked);
    CursorEdits {
        reset: Some(Reset::Size),
        lock_family: Some(true),
        ..Default::default()
    }
    .apply(&mut cursor);
    CursorEdits {
        family: Some(Family::Solid),
        lock_size: Some(true),
        ..Default::default()
    }
    .apply(&mut cursor);
    let retained = cursor.resolve();
    assert_eq!(retained.family.value, Family::Duotone);
    assert_eq!(retained.family.source, Source::Locked);
    assert_eq!(retained.size.value.pixels(), 40);
    assert_eq!(cursor.adjustment.family, Some(Family::Solid));
    assert_eq!(cursor.adjustment.size, None);
    CursorEdits {
        lock_size: Some(false),
        ..Default::default()
    }
    .apply(&mut cursor);
    assert_eq!(cursor.resolve().size.source, Source::Default);
    assert_eq!(cursor.resolve().family, retained.family);
    CursorEdits {
        lock_family: Some(false),
        ..Default::default()
    }
    .apply(&mut cursor);
    assert_eq!(cursor.resolve().family.value, Family::Solid);
}

#[test]
fn a_theme_switch_a_live_trial_and_recovery_resolve_from_the_same_choices() {
    let root = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(root.path().join("config"), root.path().join("themes"));
    let dark = builtin::nullkeel_dark();
    let mut personal = dark.clone();
    personal.builtin = false;
    let base = store.display_appearance().unwrap();
    let mut draft = base.personalization().draft();
    draft.apply_cursor(&base, None, edit());
    let cursor = draft.values.cursor(&dark);
    assert!(draft.changed());
    assert_eq!(draft.values.cursor(&personal).adjustment, Default::default());
    let mut writer = store.lock_appearance().unwrap();
    writer.stage_personalization(&base, &draft).unwrap();
    writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
    drop(writer);
    let mut preview = store.load_active();
    assert_eq!(preview.cursor, cursor);
    let nord = store.apply_theme("nord", None, None).unwrap();
    assert_eq!(nord.cursor.resolve().family.source, Source::Default);
    assert_eq!(nord.cursor.resolve().size, cursor.resolve().size);
    assert_eq!(store.apply_theme(&dark.id, None, None).unwrap().cursor, cursor);
    drop(store.reset_appearance(false).unwrap());
    let fresh = store.load_active();
    assert_eq!(fresh.cursor, Cursor::default());
    preview.follow_saved(&fresh);
    assert_eq!(preview.cursor.resolve().family, cursor.resolve().family);
    assert_eq!(preview.cursor.resolve().size.source, Source::Adjustment);
    assert_eq!(store.history_choice(3).unwrap().cursor(), cursor);
}

#[test]
fn concurrent_writes_merge_by_design_field_and_lock_and_flag_a_stale_lock_capture() {
    let root = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(root.path().join("config"), root.path().join("themes"));
    let dark = builtin::nullkeel_dark();
    let nord = builtin::nord();
    let mut writer = store.lock_appearance().unwrap();
    let base = writer.current().clone();
    let mut mine = base.personalization().draft();
    let mut theirs = mine.clone();
    let mut capture = mine.clone();
    capture.apply_cursor(
        &base,
        None,
        CursorEdits {
            lock_size: Some(true),
            ..Default::default()
        },
    );
    mine.apply_cursor(
        &base,
        None,
        CursorEdits {
            family: Some(Family::Solid),
            ..Default::default()
        },
    );
    theirs.apply_cursor(
        &base,
        None,
        CursorEdits {
            size: edit().size,
            ..Default::default()
        },
    );
    theirs.apply_cursor(
        &base,
        Some(&nord),
        CursorEdits {
            family: edit().family,
            ..Default::default()
        },
    );
    writer.stage_personalization(&base, &theirs).unwrap();
    writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
    assert_eq!(
        capture.conflicting_fields(&base, writer.current()),
        [AppearanceField::CursorSize]
    );
    mine.follow(writer.current().personalization());
    assert_eq!(mine.values.cursor(&dark).adjustment.size, edit().size);
    assert_eq!(mine.values.cursor(&nord).adjustment.family, edit().family);
    assert!(mine.conflicts(writer.current(), None).is_empty());
    let latest = writer.current().clone();
    let mut competing = latest.personalization().draft();
    competing.apply_cursor(&latest, None, edit());
    writer.stage_personalization(&latest, &competing).unwrap();
    writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
    mine.follow(writer.current().personalization());
    assert_eq!(mine.values.cursor(&dark).locked.size, edit().size);
    let messages = mine.conflicts(writer.current(), Some(&dark)).join(" ");
    for part in ["Cursor family", "nullkeel-dark", "Solid", "Duotone"] {
        assert!(messages.contains(part), "{messages}");
    }
    assert_eq!(
        mine.conflicting_fields(&base, writer.current()),
        [AppearanceField::CursorFamily]
    );
    assert_eq!(
        writer.stage_personalization(&base, &mine).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn undo_and_restore_preserve_unrelated_cursor_adjustments() {
    let root = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(root.path().join("config"), root.path().join("themes"));
    let nord = builtin::nord();
    let mut writer = store.lock_appearance().unwrap();
    let later = CursorEdits {
        size: Some(Size::try_from(32).unwrap()),
        ..Default::default()
    };
    for (theme, changes) in [(None, edit()), (None, later), (Some(&nord), edit())] {
        let base = writer.current().clone();
        let mut draft = base.personalization().draft();
        draft.apply_cursor(&base, theme, changes);
        writer.stage_personalization(&base, &draft).unwrap();
        writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
    }
    let entries = store.appearance_history().unwrap();
    assert_eq!(entries[0].before.cursor, entries[0].after.cursor);
    assert_eq!(entries[0].cursor_changes.len(), 1);
    assert!(entries[0].cursor_changes[0].to_string().contains("installed nord"));
    assert_eq!(entries[2].cursor_changes.len(), 2);
    let undo = writer.prepare_undo(1).unwrap();
    assert_eq!(undo.conflicts(), [AppearanceField::CursorSize]);
    assert!(undo.cursor_conflicts()[0].to_string().contains("32 px"));
    assert_eq!(undo.cursor_changes(writer.current()).len(), 2);
    writer.apply_history(undo).unwrap();
    let after = writer.current().cursor();
    assert_eq!(after.adjustment.family, None);
    assert_eq!(after.adjustment.size, later.size);
    assert_eq!(after.locked.size, None);
    let restore = writer.prepare_restore(1).unwrap();
    writer.apply_history(restore).unwrap();
    assert_eq!(writer.current().cursor(), entries[2].after.cursor);
    assert_eq!(
        writer.current().personalization().cursor(&nord).adjustment.family,
        edit().family
    );
}

#[test]
fn following_unrelated_changes_keeps_only_the_lock_source_until_unlock() {
    let root = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(root.path().join("config"), root.path().join("themes"));
    let dark = builtin::nullkeel_dark();
    let nord = builtin::nord();
    let mut writer = store.lock_appearance().unwrap();
    let base = writer.current().clone();
    let mut pending = base.personalization().draft();
    pending.apply_cursor(
        &base,
        Some(&dark),
        CursorEdits {
            lock_size: Some(true),
            ..Default::default()
        },
    );
    pending.follow(base.personalization());
    let mut canceled = pending.clone();
    canceled.apply_cursor(
        &base,
        Some(&nord),
        CursorEdits {
            lock_size: Some(false),
            ..Default::default()
        },
    );
    canceled.follow(base.personalization());
    assert!(!canceled.changed());
    let size = CursorEdits {
        size: Some(Size::try_from(40).unwrap()),
        ..Default::default()
    };
    let mut other = base.personalization().draft();
    other.apply_cursor(&base, Some(&nord), size);
    writer.stage_personalization(&base, &other).unwrap();
    writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
    let first = writer.current().clone();
    pending.follow(first.personalization());
    assert!(pending.conflicting_fields(&base, &first).is_empty());
    assert_eq!(pending.values.cursor(&nord).adjustment.size, size.size);
    let mut change = first.personalization().draft();
    change.apply_cursor(&first, Some(&dark), size);
    writer.stage_personalization(&first, &change).unwrap();
    writer.commit(&first.preferences(), None, WallpaperEdit::Keep).unwrap();
    let latest = writer.current();
    pending.follow(latest.personalization());
    canceled.follow(latest.personalization());
    assert!(!canceled.changed());
    assert_eq!(canceled.values.cursor(&dark).adjustment.size, size.size);
    assert_eq!(pending.conflicting_fields(&base, latest), [AppearanceField::CursorSize]);
    assert_eq!(pending.values.cursor(&dark).locked.size, Some(Size::default()));
    let mut released = pending.clone();
    released.apply_cursor(
        &base,
        Some(&nord),
        CursorEdits {
            family: Some(Family::Duotone),
            lock_size: Some(false),
            ..Default::default()
        },
    );
    released.follow(latest.personalization());
    assert!(released.conflicting_fields(&base, latest).is_empty());
    assert_eq!(released.values.cursor(&dark).adjustment.size, size.size);
    assert_eq!(released.values.cursor(&nord).adjustment.family, Some(Family::Duotone));
    assert_eq!(
        writer.stage_personalization(&base, &pending).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn relocking_the_size_uses_the_new_design_even_if_the_pixel_count_matches() {
    let base = crowbar_theme::store::SavedAppearance::default();
    let dark = builtin::nullkeel_dark();
    let nord = builtin::nord();
    let lock = CursorEdits {
        lock_size: Some(true),
        ..Default::default()
    };
    let mut pending = base.personalization().draft();
    pending.apply_cursor(&base, Some(&dark), lock);
    let mut other = base.personalization().draft();
    let changed = CursorEdits {
        size: Some(Size::try_from(40).unwrap()),
        ..Default::default()
    };
    other.apply_cursor(&base, Some(&dark), changed);
    for pixels in [24, 48] {
        let mut draft = pending.clone();
        let next = CursorEdits {
            size: Some(Size::try_from(pixels).unwrap()),
            ..lock
        };
        draft.apply_cursor(&base, Some(&nord), next);
        draft.follow(&other.values);
        assert_eq!(draft.values.cursor(&dark).adjustment.size, changed.size);
        assert_eq!(draft.values.cursor(&nord).locked.size, next.size);
    }
    pending.apply_cursor(&base, Some(&nord), changed);
    pending.apply_cursor(&base, Some(&nord), lock);
    pending.follow(&other.values);
    assert_eq!(pending.values.cursor(&dark).adjustment.size, None);
    assert_eq!(pending.values.cursor(&nord).locked.size, Some(Size::default()));
}
