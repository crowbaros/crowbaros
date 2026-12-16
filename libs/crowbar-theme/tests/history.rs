// SPDX-License-Identifier: MIT

use crowbar_theme::{
    ThemeColors, ThemeStore, builtin,
    preferences::{AppearancePreferences, Wallpaper},
    store::{AppearanceField, ChangeSource, WallpaperEdit},
    wallpaper::Origin,
};
use std::{fs, io, os::unix::fs::PermissionsExt, time::SystemTime};

fn store(root: &tempfile::TempDir) -> ThemeStore {
    ThemeStore::new(root.path().join("crowbaros"), root.path().join("system"))
}

#[test]
fn local_history_shows_only_published_choices_with_their_actual_changes() {
    let root = tempfile::tempdir().unwrap();
    let first = store(&root);
    assert!(first.appearance_history().unwrap().is_empty());
    assert!(!first.config_dir().exists());
    let start = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let (active, mut prefs) = first
        .prepare_selection("nord", Some("quiet-signal.png"), Some(true), None)
        .unwrap();
    assert!(first.appearance_history().unwrap().is_empty());
    let mut writer = first.lock_appearance().unwrap();
    writer.commit(&prefs, Some(active), WallpaperEdit::Keep).unwrap();
    let previous = fs::read(first.active_path()).unwrap();
    prefs.reduced_motion = false;
    writer.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
    drop(writer);
    let history = store(&root).appearance_history().unwrap();
    assert_eq!(history.len(), 2);
    let latest = &history[0];
    assert_eq!(latest.revision, 2);
    assert_eq!(latest.source, ChangeSource::Appearance);
    assert_eq!(latest.fields, [AppearanceField::ReducedMotion]);
    assert!(latest.before.reduced_motion);
    assert!(!latest.after.reduced_motion);
    assert_eq!(latest.before, history[1].after);
    let original = &history[1];
    assert_eq!(original.revision, 1);
    assert!(!original.pinned);
    assert!(original.unix_seconds >= start);
    assert_eq!(original.source, ChangeSource::Theme);
    assert_eq!(
        original.fields,
        [
            AppearanceField::Theme,
            AppearanceField::Wallpaper,
            AppearanceField::Studio
        ]
    );
    assert_eq!(original.before.theme_id, "nullkeel-dark");
    assert_eq!(original.before.wallpaper, AppearancePreferences::default().wallpaper);
    assert_eq!(original.after.theme_id, "nord");
    assert_eq!(original.after.wallpaper, Wallpaper::QuietSignal);
    assert_eq!(original.after.background.as_deref(), Some("quiet-signal.png"));
    assert!(original.after.studio);
    assert!(
        !serde_json::to_string(&history)
            .unwrap()
            .contains(root.path().to_str().unwrap())
    );
    fs::write(first.active_path(), previous).unwrap();
    assert_eq!(store(&root).appearance_history().unwrap(), history[1..]);
    let mut writer = first.lock_appearance().unwrap();
    assert_eq!(writer.prepare_restore(2).unwrap_err().kind(), io::ErrorKind::NotFound);
    assert_eq!(writer.prepare_undo(2).unwrap_err().kind(), io::ErrorKind::NotFound);
    assert_eq!(writer.set_pinned(2, true).unwrap_err().kind(), io::ErrorKind::NotFound);
}

#[test]
fn history_pages_cross_gaps_between_recent_changes_and_older_pins() {
    let root = tempfile::tempdir().unwrap();
    let first = store(&root);
    let page = |before, limit| {
        let (entries, next) = first.appearance_history_page(before, limit).unwrap();
        (entries.into_iter().map(|e| e.revision).collect::<Vec<_>>(), next)
    };
    assert_eq!(page(None, 3), (vec![], None));
    let mut writer = first.lock_appearance().unwrap();
    for revision in 1..=37 {
        let mut prefs = writer.current().preferences();
        prefs.studio = !prefs.studio;
        writer.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
        if [1, 4, 8, 9].contains(&revision) {
            writer.set_pinned(revision, true).unwrap();
        }
    }
    assert_eq!(page(Some(u64::MAX), 2), (vec![37, 36], Some(36)));
    assert_eq!(page(None, 0), (vec![], None));
    assert_eq!(page(Some(10), 3), (vec![9, 8, 4], Some(4)));
    assert_eq!(page(Some(8), 1), (vec![4], Some(4)));
    assert_eq!(page(Some(7), 2), (vec![4, 1], None));
    assert_eq!(page(Some(4), 3), (vec![1], None));
    assert_eq!(page(Some(1), 2), (vec![], None));
}

#[test]
fn pins_survive_restart_without_using_recent_slots_and_unpinning_releases_only_unused_pixels() {
    let root = tempfile::tempdir().unwrap();
    let first = store(&root);
    let mut writer = first.lock_appearance().unwrap();
    let mut pictures = Vec::new();
    for i in 1..=35 {
        let bytes = Origin::Personal.encode(1, 1, [i; 16], &[i; 4]).unwrap();
        writer
            .commit(&writer.current().preferences(), None, WallpaperEdit::Replace(&bytes))
            .unwrap();
        pictures.push((writer.current().clone(), bytes));
        if i == 2 || i == 30 {
            writer.set_pinned(u64::from(i), true).unwrap();
        }
    }
    let active = writer.current().clone();
    drop(writer);
    let reopened = store(&root);
    let entries = reopened.appearance_history().unwrap();
    assert_eq!(entries.len(), 31);
    assert_eq!(entries[0].revision, 35);
    assert_eq!(entries[29].revision, 6);
    assert_eq!(entries[30].revision, 2);
    assert_eq!(
        entries
            .iter()
            .filter(|entry| entry.pinned)
            .map(|entry| entry.revision)
            .collect::<Vec<_>>(),
        [30, 2]
    );
    for (saved, bytes) in &pictures[..2] {
        assert_eq!(saved.wallpaper_bytes(&reopened).unwrap().as_ref(), Some(bytes));
    }
    assert!(pictures[2].0.wallpaper_bytes(&reopened).is_err());
    assert!(pictures[4].0.wallpaper_bytes(&reopened).is_ok());
    let mut writer = reopened.lock_appearance().unwrap();
    assert_eq!(writer.set_pinned(3, true).unwrap_err().kind(), io::ErrorKind::NotFound);
    writer.set_pinned(30, false).unwrap();
    writer.set_pinned(2, false).unwrap();
    assert_eq!(writer.current(), &active);
    assert_eq!(reopened.display_appearance().unwrap(), active);
    assert_eq!(
        reopened.active_path().metadata().unwrap().permissions().mode() & 0o777,
        0o600
    );
    let entries = store(&root).appearance_history().unwrap();
    assert_eq!(entries.len(), 30);
    assert!(!entries.iter().any(|entry| entry.pinned));
    assert!(pictures[0].0.wallpaper_bytes(&reopened).is_err());
    assert!(pictures[1].0.wallpaper_bytes(&reopened).is_err());
    assert!(pictures[29].0.wallpaper_bytes(&reopened).is_ok());
}

#[test]
fn restoring_a_retained_choice_recovers_the_original_design_and_bundled_pixels_under_studio_mode() {
    let root = tempfile::tempdir().unwrap();
    let first = store(&root);
    let mut writer = first.lock_appearance().unwrap();
    let bytes = Origin::Bundled.encode(1, 1, [7; 16], &[9; 4]).unwrap();
    let (active, prefs) = first
        .prepare_selection("nord", Some("quiet-signal.png"), Some(true), Some("07".repeat(16)))
        .unwrap();
    writer
        .commit(&prefs, Some(active), WallpaperEdit::Replace(&bytes))
        .unwrap();
    let original = writer.current().clone();
    writer
        .commit_builtin(&AppearancePreferences::default(), WallpaperEdit::Restore)
        .unwrap();
    let plan = writer.prepare_restore(1).unwrap();
    let builtin = AppearancePreferences::default().wallpaper;
    assert_eq!(plan.builtin_wallpapers(writer.current()).collect::<Vec<_>>(), [builtin]);
    let same = writer.prepare_restore(2).unwrap();
    assert_eq!(same.builtin_wallpapers(writer.current()).collect::<Vec<_>>(), [builtin]);
    assert_eq!(
        plan.fields(),
        [
            AppearanceField::Theme,
            AppearanceField::Wallpaper,
            AppearanceField::Studio
        ]
    );
    assert!(plan.conflicts().is_empty());
    assert!(plan.reduced_motion());
    assert_eq!(writer.current().revision(), 2);
    writer.apply_history(plan).unwrap();
    assert_eq!(writer.current().revision(), 3);
    let reopened = store(&root);
    let restored = reopened.display_appearance().unwrap();
    assert_eq!(restored.preferences(), original.preferences());
    assert_eq!(restored.identity(&reopened), original.identity(&first));
    assert_eq!(restored.colors(), &builtin::nord().colors);
    assert_eq!(restored.active(&reopened).colors, ThemeColors::studio_neutral());
    assert_eq!(restored.wallpaper_bytes(&reopened).unwrap(), Some(bytes));
    assert_eq!(reopened.appearance_history().unwrap()[0].source, ChangeSource::Restore);
    let same = writer.prepare_restore(1).unwrap();
    assert!(same.fields().is_empty());
    writer.apply_history(same).unwrap();
    assert_eq!(writer.current().revision(), 3);
}

#[test]
fn undo_the_first_save_preserves_a_later_motion_choice() {
    let root = tempfile::tempdir().unwrap();
    let first = store(&root);
    let mut writer = first.lock_appearance().unwrap();
    let (active, mut prefs) = first
        .prepare_selection("nord", Some("quiet-signal.png"), Some(true), None)
        .unwrap();
    let picture = Origin::Personal.encode(1, 1, [5; 16], &[2; 4]).unwrap();
    writer
        .commit(&prefs, Some(active), WallpaperEdit::Replace(&picture))
        .unwrap();
    prefs.reduced_motion = false;
    writer.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
    let plan = writer.prepare_undo(1).unwrap();
    assert_eq!(
        plan.fields(),
        [
            AppearanceField::Theme,
            AppearanceField::Wallpaper,
            AppearanceField::Studio
        ]
    );
    assert!(!plan.reduced_motion());
    assert!(plan.conflicts().is_empty());
    writer.apply_history(plan).unwrap();
    let reopened = store(&root);
    let saved = reopened.display_appearance().unwrap();
    assert_eq!(saved.theme_id(), "nullkeel-dark");
    assert_eq!(saved.colors(), &builtin::nullkeel_dark().colors);
    assert_eq!(
        saved.preferences(),
        AppearancePreferences {
            reduced_motion: false,
            ..AppearancePreferences::default()
        }
    );
    assert!(saved.wallpaper_bytes(&reopened).unwrap().is_none());
    let history = reopened.appearance_history().unwrap();
    assert_eq!(history.len(), 3);
    assert_eq!(history[0].source, ChangeSource::Undo);
    assert_eq!(history[0].fields, history[2].fields);
    assert_eq!(history[0].before, history[1].after);
}

#[test]
fn undo_detects_a_changed_palette_and_changed_pixels_even_when_ids_and_headers_match() {
    let root = tempfile::tempdir().unwrap();
    let first = store(&root);
    let mut writer = first.lock_appearance().unwrap();
    let (mut active, mut prefs) = first.prepare_selection("nord", None, None, None).unwrap();
    prefs.reduced_motion = false;
    let bytes = |pixel| Origin::Personal.encode(1, 1, [7; 16], &[pixel; 4]).unwrap();
    writer
        .commit(&prefs, Some(active.clone()), WallpaperEdit::Replace(&bytes(1)))
        .unwrap();
    active.colors = builtin::tokyo_night().colors;
    writer
        .commit(&prefs, Some(active.clone()), WallpaperEdit::Replace(&bytes(2)))
        .unwrap();
    let plan = writer.prepare_undo(1).unwrap();
    assert_eq!(plan.conflicts(), [AppearanceField::Theme, AppearanceField::Wallpaper]);
    assert_eq!(plan.fields(), [AppearanceField::ReducedMotion]);
    assert!(plan.reduced_motion());
    writer.apply_history(plan).unwrap();
    let saved = writer.current();
    assert_eq!(saved.revision(), 3);
    assert!(saved.preferences().reduced_motion);
    assert_eq!(saved.colors(), &active.colors);
    assert_eq!(saved.wallpaper_bytes(&first).unwrap(), Some(bytes(2)));
    let no_changes = writer.prepare_undo(1).unwrap();
    assert!(no_changes.fields().is_empty());
    assert_eq!(
        no_changes.conflicts(),
        [
            AppearanceField::Theme,
            AppearanceField::Wallpaper,
            AppearanceField::ReducedMotion
        ]
    );
    writer.apply_history(no_changes).unwrap();
    assert_eq!(writer.current().revision(), 3);
}

#[test]
fn accepting_an_overlap_requires_the_reviewed_revision_and_stale_plans_never_commit() {
    let root = tempfile::tempdir().unwrap();
    let first = store(&root);
    first.apply_theme("nord", None, None).unwrap();
    first.apply_theme("tokyo-night", None, None).unwrap();
    let mut writer = first.lock_appearance().unwrap();
    let reviewed = writer.prepare_undo_including_conflicts(1, 2).unwrap();
    let mut prefs = writer.current().preferences();
    prefs.studio = true;
    writer.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
    let active = writer.current().clone();
    assert_eq!(
        writer.apply_history(reviewed).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(
        writer.prepare_undo_including_conflicts(1, 2).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(writer.current(), &active);
    let plan = writer.prepare_undo_including_conflicts(1, 3).unwrap();
    assert!(plan.conflicts().is_empty());
    assert_eq!(plan.fields(), [AppearanceField::Theme]);
    writer.apply_history(plan).unwrap();
    assert_eq!(writer.current().revision(), 4);
    assert_eq!(writer.current().theme_id(), "nullkeel-dark");
    assert!(writer.current().preferences().studio);
}

#[test]
fn missing_or_damaged_old_pictures_block_their_restore_and_undo_without_blocking_unrelated_changes_or_unpin() {
    for missing in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let first = store(&root);
        let mut writer = first.lock_appearance().unwrap();
        let bytes = Origin::Personal.encode(1, 1, [2; 16], &[3; 4]).unwrap();
        writer
            .commit(&AppearancePreferences::default(), None, WallpaperEdit::Replace(&bytes))
            .unwrap();
        writer.set_pinned(1, true).unwrap();
        writer
            .commit(&writer.current().preferences(), None, WallpaperEdit::Restore)
            .unwrap();
        let before = fs::read(first.active_path()).unwrap();
        let plan = writer.prepare_restore(1).unwrap();
        let path = fs::read_dir(first.appearance_directory())
            .unwrap()
            .map(Result::unwrap)
            .find(|file| file.path().extension().is_some_and(|ext| ext == "rgba"))
            .unwrap()
            .path();
        if missing {
            fs::remove_file(path).unwrap();
        } else {
            fs::write(path, Origin::Personal.encode(1, 1, [2; 16], &[4; 4]).unwrap()).unwrap();
        }
        assert!(writer.apply_history(plan).is_err());
        assert!(writer.prepare_restore(1).is_err());
        assert!(writer.prepare_undo(2).is_err());
        assert_eq!(fs::read(first.active_path()).unwrap(), before);
        assert_eq!(first.appearance_history().unwrap().len(), 2);
        writer.set_pinned(1, false).unwrap();
        let mut prefs = writer.current().preferences();
        prefs.reduced_motion = false;
        writer.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
        let motion = writer.prepare_undo(3).unwrap();
        writer.apply_history(motion).unwrap();
        assert_eq!(writer.current().revision(), 4);
        assert!(writer.current().preferences().reduced_motion);
    }
}

#[test]
fn a_theme_edit_keeping_the_same_picture_does_not_overlap_a_wallpaper_change() {
    let root = tempfile::tempdir().unwrap();
    let catalog = store(&root);
    let mut writer = catalog.lock_appearance().unwrap();
    let picture = |i| Origin::Bundled.encode(1, 1, [i; 16], &[i; 4]).unwrap();
    let (active, prefs) = catalog
        .prepare_selection("nord", Some("signal-feather.png"), None, Some("01".repeat(16)))
        .unwrap();
    writer
        .commit(&prefs, Some(active), WallpaperEdit::Replace(&picture(1)))
        .unwrap();
    writer.commit_background("quiet-signal.png", &picture(2)).unwrap();
    let mut light = writer.current().preferences();
    light.theme = crowbar_theme::preferences::Theme::Light;
    writer.commit_builtin(&light, WallpaperEdit::Keep).unwrap();
    assert_eq!(
        catalog.appearance_history().unwrap()[0].fields,
        [AppearanceField::Theme]
    );

    let plan = writer.prepare_undo(2).unwrap();
    assert!(plan.conflicts().is_empty());
    assert_eq!(plan.fields(), [AppearanceField::Wallpaper]);
    writer.apply_history(plan).unwrap();
    assert_eq!(writer.current().theme_id(), "nullkeel-light");
    assert_eq!(writer.current().wallpaper_bytes(&catalog).unwrap(), Some(picture(1)));
    assert_eq!(writer.current().identity(&catalog).selected_background(), None);

    let plan = writer.prepare_undo(1).unwrap();
    assert_eq!(plan.conflicts(), [AppearanceField::Theme]);
    assert_eq!(plan.fields(), [AppearanceField::Wallpaper]);
    writer.apply_history(plan).unwrap();
    assert_eq!(writer.current().theme_id(), "nullkeel-light");
    assert_eq!(
        writer.current().identity(&catalog).selected_background(),
        Some("signal-feather.png")
    );
    assert!(writer.current().wallpaper_bytes(&catalog).unwrap().is_none());
}

#[test]
fn undoing_a_theme_keeps_a_later_picture_without_attributing_it_to_a_different_design() {
    let root = tempfile::tempdir().unwrap();
    let first = store(&root);
    let mut writer = first.lock_appearance().unwrap();
    let picture = |i| Origin::Bundled.encode(1, 1, [i; 16], &[i; 4]).unwrap();
    for (theme, i) in [("nord", 1), ("tokyo-night", 2), ("tokyo-night", 3)] {
        let (active, prefs) = first
            .prepare_selection(
                theme,
                Some("signal-feather.png"),
                None,
                Some(format!("{i:02x}").repeat(16)),
            )
            .unwrap();
        writer
            .commit(&prefs, Some(active), WallpaperEdit::Replace(&picture(i)))
            .unwrap();
    }
    let plan = writer.prepare_undo(2).unwrap();
    assert_eq!(plan.conflicts(), [AppearanceField::Wallpaper]);
    assert_eq!(plan.fields(), [AppearanceField::Theme]);
    writer.apply_history(plan).unwrap();
    assert_eq!(writer.current().theme_id(), "nord");
    assert_eq!(writer.current().wallpaper_bytes(&first).unwrap(), Some(picture(3)));
    assert_eq!(writer.current().identity(&first).selected_background(), None);
    assert_eq!(
        writer.current().active(&first).background_revision,
        Some("01".repeat(16))
    );
    assert_eq!(first.appearance_history().unwrap()[0].fields, [AppearanceField::Theme]);
}

#[test]
fn undo_the_oldest_recent_or_pinned_change_after_its_predecessor_is_evicted() {
    for pinned in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let first = store(&root);
        let mut writer = first.lock_appearance().unwrap();
        let original = Origin::Personal.encode(1, 1, [12; 16], &[18; 4]).unwrap();
        writer
            .commit(
                &AppearancePreferences::default(),
                None,
                WallpaperEdit::Replace(&original),
            )
            .unwrap();
        writer
            .commit(&writer.current().preferences(), None, WallpaperEdit::Restore)
            .unwrap();
        if pinned {
            writer.set_pinned(2, true).unwrap();
        }
        for _ in 0..if pinned { 33 } else { 29 } {
            let mut prefs = writer.current().preferences();
            prefs.studio = !prefs.studio;
            writer.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
        }
        drop(writer);
        let reopened = store(&root);
        let mut writer = reopened.lock_appearance().unwrap();
        assert_eq!(writer.prepare_undo(1).unwrap_err().kind(), io::ErrorKind::NotFound);
        assert_eq!(writer.prepare_restore(1).unwrap_err().kind(), io::ErrorKind::NotFound);
        let active = writer.current().revision();
        let plan = writer.prepare_undo(2).unwrap();
        assert_eq!(plan.fields(), [AppearanceField::Wallpaper]);
        assert!(plan.conflicts().is_empty());
        writer.apply_history(plan).unwrap();
        assert_eq!(writer.current().revision(), active + 1);
        assert!(writer.current().preferences().studio);
        assert_eq!(writer.current().wallpaper_bytes(&reopened).unwrap(), Some(original));
    }
}

#[test]
fn a_removed_personal_theme_is_still_restorable_and_a_same_id_replacement_cannot_supply_its_art() {
    let root = tempfile::tempdir().unwrap();
    let first = store(&root);
    let design = first
        .save_custom_theme("Harbor", builtin::nord().colors, crowbar_theme::Appearance::Dark, &[])
        .unwrap();
    first.apply_theme(&design.id, None, Some(true)).unwrap();
    first.lock_appearance().unwrap().set_pinned(1, true).unwrap();
    first.delete_custom_theme(&design.id).unwrap();
    let replacement = first
        .save_custom_theme(
            "Harbor",
            builtin::tokyo_night().colors,
            crowbar_theme::Appearance::Dark,
            &[],
        )
        .unwrap();
    let mut writer = first.lock_appearance().unwrap();
    let plan = writer.prepare_restore(1).unwrap();
    writer.apply_history(plan).unwrap();
    let recovered = writer.current();
    assert!(recovered.personal_theme());
    assert!(recovered.matches_theme(&design));
    assert!(!recovered.matches_theme(&replacement));
    assert_eq!(recovered.colors(), &design.colors);
    assert_eq!(recovered.active(&first).colors, ThemeColors::studio_neutral());
}

#[test]
fn a_history_reader_can_finish_one_snapshot_while_a_writer_evicts_old_revisions() {
    let root = tempfile::tempdir().unwrap();
    let first = store(&root);
    let mut writer = first.lock_appearance().unwrap();
    let toggle = |lock: &mut crowbar_theme::store::AppearanceLock| {
        let mut prefs = lock.current().preferences();
        prefs.studio = !prefs.studio;
        lock.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
    };
    for _ in 0..30 {
        toggle(&mut writer);
    }
    let snapshot = || {
        let entries = first.appearance_history().unwrap();
        assert_eq!(entries.len(), 30);
        for pair in entries.windows(2) {
            assert_eq!(pair[0].revision, pair[1].revision + 1);
            assert_eq!(pair[0].before, pair[1].after);
        }
        entries[0].revision
    };
    for _ in 0..10 {
        let before = writer.current().revision();
        let start = std::sync::Barrier::new(2);
        let observed = std::thread::scope(|scope| {
            scope.spawn(|| {
                start.wait();
                for _ in 0..4 {
                    toggle(&mut writer);
                }
            });
            start.wait();
            snapshot()
        });
        assert!((before..=writer.current().revision()).contains(&observed));
    }
    assert_eq!(snapshot(), 70);
}

#[test]
fn removing_history_leaves_the_desktop_pins_and_later_undo_intact_across_restart() {
    let root = tempfile::tempdir().unwrap();
    let first = store(&root);
    let mut writer = first.lock_appearance().unwrap();
    for revision in 1..=6 {
        let mut prefs = writer.current().preferences();
        prefs.studio = !prefs.studio;
        writer.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
        if revision == 2 {
            writer.set_pinned(2, true).unwrap();
        }
    }
    let current = writer.current().clone();
    let reference = fs::read(first.active_path()).unwrap();
    for revision in [0, 2, 6, 7] {
        assert!(writer.remove_history(revision).is_err());
        assert_eq!(fs::read(first.active_path()).unwrap(), reference);
    }
    let plan = writer.prepare_restore(3).unwrap();
    for revision in [1, 4, 3] {
        writer.remove_history(revision).unwrap();
        assert!(writer.prepare_restore(revision).is_err());
        assert!(writer.prepare_undo(revision).is_err());
        assert!(writer.set_pinned(revision, true).is_err());
        assert!(writer.remove_history(revision).is_err());
    }
    assert!(writer.apply_history(plan).is_err());
    drop(writer);
    let reopened = store(&root);
    assert_eq!(reopened.display_appearance().unwrap(), current);
    let (page, next) = reopened.appearance_history_page(None, 2).unwrap();
    assert_eq!(page.iter().map(|e| e.revision).collect::<Vec<_>>(), [6, 5]);
    assert_eq!(next, Some(5));
    let (older, next) = reopened.appearance_history_page(next, 2).unwrap();
    assert_eq!(older.len(), 1);
    assert_eq!(older[0].revision, 2);
    assert!(older[0].pinned);
    assert!(next.is_none());
    let mut writer = reopened.lock_appearance().unwrap();
    let undo = writer.prepare_undo(5).unwrap();
    assert_eq!(undo.conflicts(), [AppearanceField::Studio]);
    let undo = writer.prepare_undo_including_conflicts(5, 6).unwrap();
    assert!(undo.fields().is_empty());
    let restore = writer.prepare_restore(5).unwrap();
    writer.apply_history(restore).unwrap();
    assert_eq!(writer.current().revision(), 7);
    assert!(writer.current().preferences().studio);
    assert_eq!(
        store(&root)
            .appearance_history()
            .unwrap()
            .iter()
            .map(|e| e.revision)
            .collect::<Vec<_>>(),
        [7, 6, 5, 2]
    );
}

#[test]
fn removing_neighbors_prunes_only_unneeded_pixels_and_expires_the_gap_with_the_recent_window() {
    let root = tempfile::tempdir().unwrap();
    let first = store(&root);
    let mut writer = first.lock_appearance().unwrap();
    let mut choices = Vec::new();
    for i in 1..=5 {
        let bytes = Origin::Personal.encode(1, 1, [i; 16], &[i; 4]).unwrap();
        writer
            .commit(&writer.current().preferences(), None, WallpaperEdit::Replace(&bytes))
            .unwrap();
        choices.push(writer.current().clone());
    }
    writer.set_pinned(1, true).unwrap();
    writer.remove_history(4).unwrap();
    writer.remove_history(3).unwrap();
    assert!(choices[2].wallpaper_bytes(&first).is_err());
    assert!(choices[3].wallpaper_bytes(&first).unwrap().is_some());
    let undo = writer.prepare_undo(5).unwrap();
    writer.apply_history(undo).unwrap();
    assert_eq!(writer.current().wallpaper_info(), choices[3].wallpaper_info());
    for _ in 0..30 {
        let mut prefs = writer.current().preferences();
        prefs.reduced_motion = !prefs.reduced_motion;
        writer.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
    }
    drop(writer);
    let head: serde_json::Value = serde_json::from_slice(&fs::read(first.active_path()).unwrap()).unwrap();
    assert!(head.get("removed").is_none());
    let reopened = store(&root);
    let (entries, cursor) = reopened.appearance_history_page(None, 30).unwrap();
    assert_eq!(entries.len(), 30);
    assert_eq!(cursor, Some(7));
    let (pins, cursor) = reopened.appearance_history_page(cursor, 30).unwrap();
    assert_eq!(cursor, None);
    assert_eq!(pins.len(), 1);
    assert!(pins[0].pinned);
    assert_eq!(pins[0].revision, 1);
}

#[test]
fn invalid_history_gaps_never_hide_the_current_choice_pins_or_unknown_records() {
    let root = tempfile::tempdir().unwrap();
    let first = store(&root);
    let mut writer = first.lock_appearance().unwrap();
    for _ in 0..4 {
        let mut prefs = writer.current().preferences();
        prefs.studio = !prefs.studio;
        writer.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
    }
    writer.set_pinned(2, true).unwrap();
    drop(writer);
    let mut head: serde_json::Value = serde_json::from_slice(&fs::read(first.active_path()).unwrap()).unwrap();
    let digest = head["record"].clone();
    for (key, value) in [
        ("1", digest.clone()),
        ("2", digest.clone()),
        ("3", serde_json::Value::Null),
        ("3", "bad".into()),
        ("4", digest.clone()),
        ("5", digest),
    ] {
        head["removed"] = serde_json::json!({(key):value});
        let bad = serde_json::to_vec(&head).unwrap();
        fs::write(first.active_path(), &bad).unwrap();
        assert!(first.saved_appearance().is_err());
        assert!(first.appearance_history().is_err());
        assert_eq!(fs::read(first.active_path()).unwrap(), bad);
    }
}

#[test]
fn restoring_a_photo_requires_the_outgoing_builtin_for_undo() {
    let root = tempfile::tempdir().unwrap();
    let catalog = store(&root);
    let mut writer = catalog.lock_appearance().unwrap();
    let photo = Origin::Personal.encode(1, 1, [7; 16], &[37; 4]).unwrap();
    let mut prefs = AppearancePreferences::default();
    writer.commit(&prefs, None, WallpaperEdit::Replace(&photo)).unwrap();
    prefs.wallpaper = Wallpaper::Nightwatch;
    writer.commit_builtin(&prefs, WallpaperEdit::Restore).unwrap();
    let restore = writer.prepare_restore(1).unwrap();
    let required = restore.builtin_wallpapers(writer.current()).collect::<Vec<_>>();
    assert_eq!(required, [Wallpaper::Nightwatch]);
    prefs.wallpaper = Wallpaper::QuietSignal;
    writer.commit_builtin(&prefs, WallpaperEdit::Restore).unwrap();
    let restore = writer.prepare_restore(2).unwrap();
    let required = restore.builtin_wallpapers(writer.current()).collect::<Vec<_>>();
    assert_eq!(required, [Wallpaper::Nightwatch, Wallpaper::QuietSignal]);
    let undo = writer.prepare_undo(3).unwrap();
    assert_eq!(
        undo.builtin_wallpapers(writer.current()).collect::<Vec<_>>(),
        [Wallpaper::Nightwatch]
    );
}

#[test]
fn a_comparison_can_read_a_retained_choice_while_neighbors_are_removed() {
    let root = tempfile::tempdir().unwrap();
    let first = store(&root);
    let mut writer = first.lock_appearance().unwrap();
    for _ in 0..30 {
        let mut prefs = writer.current().preferences();
        prefs.studio = !prefs.studio;
        writer.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
    }
    let original = first.history_choice(1).unwrap();
    let start = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let removals = scope.spawn(|| {
            start.wait();
            for revision in 2..30 {
                writer.remove_history(revision).unwrap();
            }
        });
        start.wait();
        loop {
            assert_eq!(first.history_choice(1).unwrap(), original);
            if removals.is_finished() {
                break;
            }
        }
        removals.join().unwrap();
    });
    assert_eq!(first.history_choice(1).unwrap(), original);
    assert_eq!(first.appearance_history().unwrap().len(), 2);
}

#[test]
fn a_search_counts_all_retained_matches_in_one_snapshot_even_while_a_writer_is_open() {
    let root = tempfile::tempdir().unwrap();
    let first = store(&root);
    let mut writer = first.lock_appearance().unwrap();
    for _ in 0..34 {
        let mut prefs = writer.current().preferences();
        prefs.studio = !prefs.studio;
        writer.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
        if writer.current().revision() == 2 {
            writer.set_pinned(2, true).unwrap();
        }
    }
    writer.remove_history(6).unwrap();
    writer.remove_history(7).unwrap();
    let head = fs::read(first.active_path()).unwrap();
    let mut before = None;
    let mut revisions = Vec::new();
    loop {
        let page = first
            .search_appearance_history(before, 3, |entry| !entry.after.studio)
            .unwrap();
        assert_eq!(page.current_revision, 34);
        assert_eq!(page.total, 15);
        assert_eq!(page.entries.len(), 3);
        for entry in &page.entries {
            assert_eq!(
                entry.local_time.unwrap().timestamp(),
                i64::try_from(entry.unix_seconds).unwrap()
            );
            revisions.push(entry.revision);
        }
        before = page.next_before;
        if before.is_none() {
            break;
        }
        assert_eq!(before.as_ref(), revisions.last());
        assert!(revisions.len() < 15);
    }
    assert_eq!(revisions, [34, 32, 30, 28, 26, 24, 22, 20, 18, 16, 14, 12, 10, 8, 2]);
    assert_eq!(fs::read(first.active_path()).unwrap(), head);
}
