// SPDX-License-Identifier: MIT

use crowbar_theme::{
    personalization::Source,
    typography::{Font, Interface, Monospace, Pairing, Size, Typography, Weight},
};

#[test]
fn each_pairing_preserves_the_two_measures_and_falls_back_only_for_the_missing_face() {
    let mut fonts = Typography::default();
    fonts.adjustment.interface = Some(Font {
        family: Interface::Manrope,
        size: Size::Large,
        weight: Weight::Bold,
    });
    fonts.adjustment.monospace = Some(Font {
        family: Monospace::IbmPlexMono,
        size: Size::Small,
        weight: Weight::Regular,
    });
    for (pair, ui, mono) in [
        (Pairing::Crowbar, "Manrope", "IBM Plex Mono"),
        (Pairing::Modern, "Inter", "JetBrains Mono"),
        (Pairing::Industrial, "IBM Plex Sans", "IBM Plex Mono"),
        (Pairing::Geometric, "Space Grotesk", "Space Mono"),
        (Pairing::Traditional, "Source Sans 3", "Source Code Pro"),
    ] {
        fonts.adjustment.pair(pair);
        let before = fonts;
        let found = fonts.resolve(|_| true);
        assert_eq!(found.interface.value.family.name(), ui);
        assert_eq!(found.monospace.value.family.name(), mono);
        assert_eq!(found.pairing(), Some(pair));
        let one = fonts.resolve(|family| family == mono);
        assert_eq!(one.interface.value.family, Interface::Manrope);
        assert_eq!(one.interface.value.size, Size::Large);
        assert_eq!(one.interface.value.weight, Weight::Bold);
        assert_eq!(one.interface.choice, found.interface.value);
        assert_eq!(one.interface.choice_source, Source::Adjustment);
        assert_eq!(one.interface.source == Source::Fallback, ui != "Manrope");
        assert_eq!(one.monospace, found.monospace);
        let other = fonts.resolve(|family| family == ui);
        assert_eq!(other.monospace.value.family, Monospace::IbmPlexMono);
        assert_eq!(other.monospace.value.size, Size::Small);
        assert_eq!(other.monospace.choice, found.monospace.value);
        assert_eq!(other.monospace.source == Source::Fallback, mono != "IBM Plex Mono");
        assert_eq!(other.interface, found.interface);
        assert_eq!(fonts, before);
    }
}

#[test]
fn a_locked_missing_monospace_face_survives_switches_and_theme_reset_until_recovery() {
    use crowbar_theme::{ThemeStore, builtin, store::WallpaperEdit};

    let root = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(root.path().join("config"), root.path().join("themes"));
    let dark = builtin::nullkeel_dark();
    let mut personal = dark.clone();
    personal.builtin = false;
    let base = store.display_appearance().unwrap();
    let mut draft = base.personalization().draft();
    let mut fonts = draft.values.typography(&dark);
    assert_eq!(fonts.resolve(|_| false).interface.source, Source::Default);
    fonts.adjustment.pair(Pairing::Modern);
    fonts.locked.monospace = fonts.adjustment.monospace;
    draft.values.set_typography(&dark, fonts);
    assert!(draft.changed());
    assert_eq!(draft.values.typography(&personal).adjustment, Default::default());
    let mut writer = store.lock_appearance().unwrap();
    writer.stage_personalization(&base, &draft).unwrap();
    writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
    drop(writer);
    assert_eq!(store.load_active().typography, fonts);
    let switched = store.apply_theme("nord", None, None).unwrap();
    let offline = switched.typography.resolve(|_| false);
    assert_eq!(offline.interface.source, Source::Default);
    assert_eq!(offline.monospace.choice.family, Monospace::JetBrainsMono);
    assert_eq!(offline.monospace.choice_source, Source::Locked);
    assert_eq!(offline.monospace.value.family, Monospace::IbmPlexMono);
    let returned = store.apply_theme(&dark.id, None, None).unwrap();
    assert_eq!(returned.typography, fonts);
    let mut writer = store.lock_appearance().unwrap();
    let selected = writer.current().clone();
    let mut reset = selected.personalization().draft();
    fonts.adjustment = Default::default();
    reset.values.set_typography(&dark, fonts);
    writer.stage_personalization(&selected, &reset).unwrap();
    writer
        .commit(&selected.preferences(), None, WallpaperEdit::Keep)
        .unwrap();
    drop(writer);
    assert_eq!(store.load_active().typography, fonts);
    assert_eq!(fonts.resolve(|_| true).monospace.value.family, Monospace::JetBrainsMono);
    drop(store.reset_appearance(false).unwrap());
    assert_eq!(store.load_active().typography, Typography::default());
    assert_eq!(store.history_choice(4).unwrap().typography(), fonts);
}

#[test]
fn a_draft_follows_other_roles_and_designs_and_reports_conflicting_edits_before_the_save() {
    use crowbar_theme::{ThemeStore, builtin, store::WallpaperEdit};

    let root = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(root.path().join("config"), root.path().join("themes"));
    let dark = builtin::nullkeel_dark();
    let nord = builtin::nord();
    let mut writer = store.lock_appearance().unwrap();
    let base = writer.current().clone();
    let mut first = base.personalization().draft();
    let mut second = first.clone();
    let mut local = Typography::default();
    local.adjustment.interface = Some(Font {
        family: Interface::Inter,
        ..Default::default()
    });
    first.values.set_typography(&dark, local);
    let mut external = Typography::default();
    external.adjustment.monospace = Some(Font {
        family: Monospace::SpaceMono,
        ..Default::default()
    });
    second.values.set_typography(&dark, external);
    external.adjustment.pair(Pairing::Traditional);
    second.values.set_typography(&nord, external);
    writer.stage_personalization(&base, &second).unwrap();
    writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
    first.follow(writer.current().personalization());
    assert_eq!(first.values.typography(&nord), external);
    assert_eq!(
        first.values.typography(&dark).adjustment.monospace.unwrap().family,
        Monospace::SpaceMono
    );
    assert!(first.conflicts(writer.current(), None).is_empty());
    writer.stage_personalization(&base, &first).unwrap();
    writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
    let current = writer.current().clone();
    let mut draft = current.personalization().draft();
    let mut competing = draft.clone();
    let mut fonts = current.typography();
    fonts.adjustment.interface.as_mut().unwrap().family = Interface::IbmPlexSans;
    draft.values.set_typography(&dark, fonts);
    fonts.adjustment.interface.as_mut().unwrap().family = Interface::SpaceGrotesk;
    competing.values.set_typography(&dark, fonts);
    writer.stage_personalization(&current, &competing).unwrap();
    writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
    draft.follow(writer.current().personalization());
    let message = draft.conflicts(writer.current(), Some(&dark)).join(" ");
    for part in ["Interface", "nullkeel-dark", "Space Grotesk", "IBM Plex Sans"] {
        assert!(message.contains(part), "{message}");
    }
    assert_eq!(
        writer.stage_personalization(&current, &draft).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert_eq!(writer.current().typography(), fonts);
}

#[test]
fn undo_keeps_later_role_edits_and_restore_keeps_other_designs() {
    use crowbar_theme::{
        ThemeStore, builtin,
        store::{AppearanceField, WallpaperEdit},
    };

    let root = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(root.path().join("config"), root.path().join("themes"));
    let dark = builtin::nullkeel_dark();
    let nord = builtin::nord();
    let mut writer = store.lock_appearance().unwrap();
    let mut fonts = Typography::default();
    fonts.adjustment.pair(Pairing::Geometric);
    fonts.locked.interface = fonts.adjustment.interface;
    let mut later = fonts;
    later.adjustment.monospace.as_mut().unwrap().weight = Weight::Bold;
    for (theme, choices) in [(&dark, fonts), (&dark, later), (&nord, fonts)] {
        let base = writer.current().clone();
        let mut draft = base.personalization().draft();
        draft.values.set_typography(theme, choices);
        writer.stage_personalization(&base, &draft).unwrap();
        writer.commit(&base.preferences(), None, WallpaperEdit::Keep).unwrap();
    }
    let entries = store.appearance_history().unwrap();
    assert_eq!(
        entries[2].fields,
        [AppearanceField::InterfaceFont, AppearanceField::MonospaceFont]
    );
    assert_eq!(entries[1].fields, [AppearanceField::MonospaceFont]);
    assert_eq!(entries[0].before.typography, entries[0].after.typography);
    assert_eq!(entries[0].font_changes.len(), 1);
    let other = entries[0].font_changes[0].to_string();
    for part in ["installed nord", "Space Grotesk", "Space Mono"] {
        assert!(other.contains(part), "{other}");
    }
    assert_eq!(entries[2].font_changes.len(), 2);
    assert_eq!(
        serde_json::from_slice::<Vec<crowbar_theme::store::HistoryEntry>>(&serde_json::to_vec(&entries).unwrap())
            .unwrap(),
        entries
    );
    let undo = writer.prepare_undo(1).unwrap();
    assert_eq!(undo.conflicts(), [AppearanceField::MonospaceFont]);
    assert_eq!(undo.fields(), [AppearanceField::InterfaceFont]);
    assert_eq!(undo.font_changes(writer.current()).len(), 2);
    assert_eq!(undo.font_conflicts().len(), 1);
    assert!(undo.font_conflicts()[0].to_string().contains("Space Mono"));
    writer.apply_history(undo).unwrap();
    let current = writer.current().typography();
    assert_eq!(current.adjustment.interface, None);
    assert_eq!(current.locked.interface, None);
    assert_eq!(current.adjustment.monospace, later.adjustment.monospace);
    let restore = writer.prepare_restore(1).unwrap();
    writer.apply_history(restore).unwrap();
    assert_eq!(writer.current().typography(), fonts);
    assert_eq!(writer.current().personalization().typography(&nord), fonts);
}

#[test]
fn relocking_one_font_leaves_the_other_attached_to_its_original_design() {
    use crowbar_theme::{builtin, store::SavedAppearance, typography::FontEdits};

    let base = SavedAppearance::default();
    let dark = builtin::nullkeel_dark();
    let nord = builtin::nord();
    let lock = FontEdits {
        lock_interface: Some(true),
        lock_monospace: Some(true),
        ..Default::default()
    };
    let mut draft = base.personalization().draft();
    draft.apply_fonts(&base, Some(&dark), lock);
    draft.apply_fonts(
        &base,
        Some(&nord),
        FontEdits {
            interface_size: Some(Size::Large),
            ..lock
        },
    );
    let mut other = base.personalization().draft();
    other.apply_fonts(
        &base,
        Some(&dark),
        FontEdits {
            pairing: Some(Pairing::Modern),
            ..Default::default()
        },
    );
    draft.follow(&other.values);
    let fonts = draft.values.typography(&dark);
    assert_eq!(
        fonts.adjustment.interface,
        other.values.typography(&dark).adjustment.interface
    );
    assert_eq!(fonts.adjustment.monospace, None);
    assert_eq!(fonts.locked.interface.unwrap().size, Size::Large);
    assert_eq!(fonts.locked.monospace, Some(Font::default()));
}
