// SPDX-License-Identifier: MIT

use crowbar_theme::{
    ThemeStore, builtin,
    icons::{FolderColor, IconEdits, IconStyle, Icons, Reset, Treatment},
    personalization::Source,
    store::{AppearanceField, WallpaperEdit},
};

fn set() -> IconEdits {
    IconEdits {
        treatment: Some(Treatment::Duotone),
        folder: Some(FolderColor::Gold),
        lock: Some(true),
        ..Default::default()
    }
}

#[test]
fn inherited_fields_and_the_cross_theme_lock_have_independent_sources() {
    let mut icons = Icons::default();
    let defaults = icons.resolve(false);
    assert_eq!(defaults.treatment.value, Treatment::Outline);
    assert_eq!(defaults.folder.value, FolderColor::Accent);
    assert_eq!(defaults.folder.source, Source::Default);
    set().apply(&mut icons);
    let choice = icons.resolve(false);
    assert_eq!(choice.treatment.source, Source::Locked);
    assert_eq!(choice.folder.value, FolderColor::Gold);
    let masked = icons.resolve(true);
    assert_eq!(masked.treatment, choice.treatment);
    assert_eq!(masked.folder.value, FolderColor::Neutral);
    assert_eq!(masked.folder.source, Source::Studio);
    assert_eq!(masked.folder.choice, FolderColor::Gold);
    assert_eq!(masked.folder.choice_source, Source::Locked);
    IconEdits {
        treatment: Some(Treatment::Solid),
        reset: Some(Reset::Folder),
        ..Default::default()
    }
    .apply(&mut icons);
    IconEdits {
        lock: Some(true),
        ..Default::default()
    }
    .apply(&mut icons);
    assert_eq!(icons.resolve(false), choice);
    IconEdits {
        lock: Some(false),
        ..Default::default()
    }
    .apply(&mut icons);
    let local = icons.resolve(false);
    assert_eq!(local.treatment.value, Treatment::Solid);
    assert_eq!(local.treatment.source, Source::Adjustment);
    assert_eq!(local.folder, defaults.folder);
}

#[test]
fn switches_preserve_the_lock_and_local_adjustments_while_recovery_restores_bundled_icons() {
    let root = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(root.path().join("config"), root.path().join("themes"));
    let dark = builtin::nullkeel_dark();
    let mut personal = dark.clone();
    personal.builtin = false;
    let base = store.display_appearance().unwrap();
    let mut draft = base.personalization().draft();
    draft.apply_icons(&base, None, set());
    let icons = draft.values.icons(&dark);
    assert!(draft.changed());
    assert_eq!(draft.values.icons(&personal).adjustment, Default::default());
    let mut writer = store.lock_appearance().unwrap();
    writer.stage_personalization(&base, &draft).unwrap();
    writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
    drop(writer);
    assert_eq!(store.load_active().icons, icons);
    let nord = store.apply_theme("nord", None, None).unwrap();
    assert_eq!(nord.icons.adjustment, Default::default());
    assert_eq!(
        nord.icons.locked,
        Some(IconStyle {
            treatment: Treatment::Duotone,
            folder: FolderColor::Gold
        })
    );
    assert_eq!(store.apply_theme(&dark.id, None, None).unwrap().icons, icons);
    drop(store.reset_appearance(false).unwrap());
    assert_eq!(store.load_active().icons, Icons::default());
    assert_eq!(store.history_choice(3).unwrap().icons(), icons);
}

#[test]
fn edits_merge_by_field_and_design_but_review_overlapping_changes() {
    let root = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(root.path().join("config"), root.path().join("themes"));
    let dark = builtin::nullkeel_dark();
    let nord = builtin::nord();
    let mut writer = store.lock_appearance().unwrap();
    let base = writer.current().clone();
    let mut draft = base.personalization().draft();
    let mut other = draft.clone();
    let mut mine = Icons::default();
    mine.adjustment.treatment = Some(Treatment::Solid);
    draft.values.set_icons(&dark, mine);
    let mut external = Icons::default();
    external.adjustment.folder = Some(FolderColor::Teal);
    other.values.set_icons(&dark, external);
    external.adjustment.treatment = Some(Treatment::Duotone);
    other.values.set_icons(&nord, external);
    writer.stage_personalization(&base, &other).unwrap();
    writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
    draft.follow(writer.current().personalization());
    assert_eq!(draft.values.icons(&nord), external);
    assert_eq!(draft.values.icons(&dark).adjustment.folder, Some(FolderColor::Teal));
    assert!(draft.conflicts(writer.current(), None).is_empty());
    let reviewed = writer.current().clone();
    let mut competing = reviewed.personalization().draft();
    competing.values.set_icons(&dark, external);
    writer.stage_personalization(&reviewed, &competing).unwrap();
    writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
    draft.follow(writer.current().personalization());
    let message = draft.conflicts(writer.current(), Some(&dark)).join(" ");
    for part in ["Icon treatment", "nullkeel-dark", "Solid", "Duotone"] {
        assert!(message.contains(part), "{message}");
    }
    assert_eq!(
        draft.conflicting_fields(&base, writer.current()),
        [AppearanceField::IconTreatment]
    );
    assert_eq!(
        writer.stage_personalization(&base, &draft).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn undo_skips_later_folder_edits_and_restore_keeps_other_designs() {
    let root = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(root.path().join("config"), root.path().join("themes"));
    let dark = builtin::nullkeel_dark();
    let nord = builtin::nord();
    let mut writer = store.lock_appearance().unwrap();
    let mut icons = Icons::default();
    set().apply(&mut icons);
    let mut later = icons;
    later.adjustment.folder = Some(FolderColor::Violet);
    for (theme, choices) in [(&dark, icons), (&dark, later), (&nord, icons)] {
        let base = writer.current().clone();
        let mut draft = base.personalization().draft();
        draft.values.set_icons(theme, choices);
        writer.stage_personalization(&base, &draft).unwrap();
        writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
    }
    let entries = store.appearance_history().unwrap();
    assert_eq!(entries[1].fields, [AppearanceField::FolderColor]);
    assert_eq!(entries[0].before.icons, entries[0].after.icons);
    assert_eq!(entries[0].icon_changes.len(), 1);
    let other = entries[0].icon_changes[0].to_string();
    for part in ["installed nord", "Duotone", "Gold"] {
        assert!(other.contains(part), "{other}");
    }
    assert_eq!(entries[2].icon_changes.len(), 2);
    assert_eq!(
        serde_json::from_slice::<Vec<crowbar_theme::store::HistoryEntry>>(&serde_json::to_vec(&entries).unwrap())
            .unwrap(),
        entries
    );
    let undo = writer.prepare_undo(1).unwrap();
    assert_eq!(undo.conflicts(), [AppearanceField::FolderColor]);
    assert_eq!(
        undo.fields(),
        [AppearanceField::IconTreatment, AppearanceField::IconLock]
    );
    assert_eq!(undo.icon_changes(writer.current()).len(), 2);
    assert!(undo.icon_conflicts()[0].to_string().contains("Violet"));
    writer.apply_history(undo).unwrap();
    let current = writer.current().icons();
    assert_eq!(current.adjustment.treatment, None);
    assert_eq!(current.locked, None);
    assert_eq!(current.adjustment.folder, later.adjustment.folder);
    let restore = writer.prepare_restore(1).unwrap();
    writer.apply_history(restore).unwrap();
    assert_eq!(writer.current().icons(), icons);
    assert_eq!(writer.current().personalization().icons(&nord), icons);
}

#[test]
fn every_adjustment_targets_the_same_design_even_when_the_catalog_is_unavailable() {
    use crowbar_theme::{
        store::DesignKey,
        typography::{FontEdits, Pairing, Typography},
    };

    let root = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(root.path().join("config"), root.path().join("themes"));
    let base = store.display_appearance().unwrap();
    let installed = builtin::nullkeel_dark();
    let mut personal = installed.clone();
    personal.builtin = false;
    let key = DesignKey::selected(&base, None);
    assert_eq!(key, DesignKey::from(&installed));
    assert_ne!(key, DesignKey::selected(&base, Some(&personal)));
    let mut values = base.personalization().clone();
    let mut fonts = Typography::default();
    FontEdits {
        pairing: Some(Pairing::Geometric),
        ..Default::default()
    }
    .apply(&mut fonts);
    let mut icons = Icons::default();
    IconEdits {
        folder: Some(FolderColor::Violet),
        ..Default::default()
    }
    .apply(&mut icons);
    let accent = Some("#46c992".parse().unwrap());
    values.set_accent(&base, accent);
    values.set_typography(key, fonts);
    values.set_icons(&installed, icons);
    assert_eq!(values.accents(&installed).adjustment, accent);
    assert_eq!(values.typography(&base), fonts);
    assert_eq!(values.icons(&base), icons);
    assert_eq!(values.accents(&personal).adjustment, None);
    assert_eq!(values.typography(&personal), Typography::default());
    assert_eq!(values.icons(&personal), Icons::default());
}

#[test]
fn relocking_the_treatment_keeps_the_folder_source_until_the_folder_is_replaced() {
    let base = crowbar_theme::store::SavedAppearance::default();
    let dark = builtin::nullkeel_dark();
    let nord = builtin::nord();
    let lock = IconEdits {
        lock: Some(true),
        ..Default::default()
    };
    let mut draft = base.personalization().draft();
    draft.apply_icons(&base, Some(&dark), lock);
    draft.apply_icons(
        &base,
        Some(&nord),
        IconEdits {
            treatment: Some(Treatment::Solid),
            ..lock
        },
    );
    let mut other = base.personalization().draft();
    other.apply_icons(&base, Some(&dark), IconEdits { lock: None, ..set() });
    draft.follow(&other.values);
    let icons = draft.values.icons(&dark);
    assert_eq!(icons.adjustment.treatment, set().treatment);
    assert_eq!(icons.adjustment.folder, None);
    assert_eq!(icons.locked.unwrap().folder, FolderColor::Accent);
    draft.apply_icons(
        &base,
        Some(&nord),
        IconEdits {
            folder: Some(FolderColor::Teal),
            ..lock
        },
    );
    draft.follow(&other.values);
    assert_eq!(draft.values.icons(&dark).adjustment.folder, set().folder);
    assert_eq!(draft.values.icons(&dark).locked.unwrap().folder, FolderColor::Teal);
}
