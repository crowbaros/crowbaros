// SPDX-License-Identifier: MIT
use crowbar_actions::{
    ErrorKind,
    appearance::{
        self, AppearancePaths,
        drafts::{self, Draft, open_draft, save_draft},
    },
};
use crowbar_theme::{
    color::Rgb,
    editing::{Role, differences},
};

#[test]
fn a_request_returns_three_editable_choices_without_applying_or_copying_any_picture() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("no-art"));
    let store = paths.theme_store();
    let before = appearance::get(&paths).unwrap();
    let nord = store.get_theme("nord").unwrap();
    let report = drafts::suggest(&paths, Some("nord")).unwrap();
    assert_eq!(report.from, "nord");
    assert_eq!(report.appearance_revision, 0);
    assert_eq!(report.choices.len(), 3);
    assert_eq!(drafts::summaries(&paths).unwrap().len(), 3);
    let mut seen = Vec::new();
    for choice in &report.choices {
        let draft = open_draft(&paths, &choice.id).unwrap();
        assert_eq!(draft.name, choice.name);
        assert!(draft.unchanged());
        assert!(draft.pictures().is_empty());
        assert_eq!(draft.revision(), 1);
        assert_eq!(draft.saved().unwrap().info.suggestion.as_ref(), Some(&report.request));
        assert_eq!(draft.variant, nord.appearance);
        assert!(!seen.contains(&draft.colors().canvas));
        seen.push(draft.colors().canvas);
        let expected = differences(&nord.colors, &draft.colors())
            .map(|diff| (diff.role, [Rgb::from_color(diff.a), Rgb::from_color(diff.b)]))
            .collect();
        assert_eq!(choice.changes, expected);
        assert!(choice.changes.contains_key(&Role::Canvas));
    }
    assert_eq!(appearance::get(&paths).unwrap(), before);
    assert!(store.saved_appearance().unwrap().is_none());
    assert!(store.appearance_history().unwrap().is_empty());
    assert!(!store.user_themes_dir().exists());
}

#[test]
fn cancel_dismisses_only_untouched_choices_of_one_request_and_preserves_saved_edits() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let mut mine = Draft::blank();
    mine.name = "Nord Honey".into();
    let mine = save_draft(&paths, &mine).unwrap();
    let first = drafts::suggest(&paths, Some("nord")).unwrap();
    let other = drafts::suggest(&paths, Some("nord")).unwrap();
    assert_ne!(first.request, other.request);
    assert_eq!(drafts::summaries(&paths).unwrap().len(), 7);
    for (a, b) in first.choices.iter().zip(&other.choices) {
        assert_ne!(a.id, b.id);
        assert_ne!(a.name, b.name);
        assert_ne!(a.name, mine.name);
        assert_eq!(a.changes, b.changes);
    }
    let stale = open_draft(&paths, &first.choices[0].id).unwrap();
    let mut edited = open_draft(&paths, &first.choices[1].id).unwrap();
    edited.name = "Bluff".into();
    let kept = save_draft(&paths, &edited).unwrap();
    assert_eq!(kept.revision(), 2);
    assert_eq!(kept.id(), edited.id());
    assert_eq!(kept.saved().unwrap().info.suggestion, None);
    assert_eq!(drafts::summaries(&paths).unwrap().len(), 7);
    assert_eq!(save_draft(&paths, &edited).unwrap_err().kind, ErrorKind::Conflict);
    assert_eq!(drafts::cancel_suggestions(&paths, &first.request).unwrap(), 2);
    assert_eq!(drafts::summaries(&paths).unwrap().len(), 5);
    assert!(drafts::cancel_suggestions(&paths, &first.request).is_err());
    assert!(save_draft(&paths, &stale).is_err());
    assert!(open_draft(&paths, &first.choices[0].id).is_err());
    assert_eq!(drafts::cancel_suggestions(&paths, &other.request).unwrap(), 3);
    assert_eq!(drafts::summaries(&paths).unwrap().len(), 2);
    for draft in [mine, kept] {
        assert!(draft.check_saved(&paths).is_ok());
    }
    assert!(paths.theme_store().saved_appearance().unwrap().is_none());
}

#[test]
fn the_preview_and_choice_keep_the_same_fonts_local_settings_pin_and_locked_accent() {
    use crowbar_theme::{
        cursor::{CursorEdits, Family},
        icons::{FolderColor, IconEdits},
        typography::{FontEdits, Pairing},
    };
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let store = paths.theme_store();
    let (base, _) = appearance::load_for_edit(&paths).unwrap();
    appearance::set_personal_wallpaper(&paths, &base, 1, 1, &[30, 50, 80, 255]).unwrap();
    let before = appearance::set(
        &paths,
        &appearance::AppearanceSetArgs {
            typography: FontEdits {
                pairing: Some(Pairing::Traditional),
                lock_monospace: Some(true),
                ..Default::default()
            },
            icons: IconEdits {
                folder: Some(FolderColor::Violet),
                ..Default::default()
            },
            cursor: CursorEdits {
                family: Some(Family::Solid),
                ..Default::default()
            },
            accent: Some(appearance::AccentEdit::Set("#e8b79a".parse().unwrap())),
            lock_accent: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    let saved = store.display_appearance().unwrap();
    let pinned = saved.wallpaper_bytes(&store).unwrap().unwrap();
    let report = drafts::suggest(&paths, None).unwrap();
    assert!(report.wallpaper_pinned);
    assert_eq!(report.from, before.theme_id);
    assert_eq!(report.typography, before.typography);
    let choice = &report.choices[2];
    let draft = open_draft(&paths, &choice.id).unwrap();
    let trial =
        appearance::ThemeTrial::stage_draft(&paths, &draft.saved().unwrap().review(draft.variant).unwrap()).unwrap();
    assert!(trial.keeps_photo() && trial.pixels().is_none());
    let active = trial.active(false);
    assert_eq!(active.typography, saved.typography());
    assert_eq!(active.icons, saved.icons());
    assert_eq!(active.cursor, saved.cursor());
    let expected = differences(&saved.active(&store).colors, &active.colors)
        .map(|d| (d.role, [Rgb::from_color(d.a), Rgb::from_color(d.b)]))
        .collect();
    assert_eq!(choice.changes, expected);
    assert_eq!(appearance::get(&paths).unwrap(), before);
    let receipt = appearance::apply_saved_draft(&paths, &draft, report.appearance_revision).unwrap();
    assert_eq!(receipt.appearance.revision, before.revision + 1);
    assert_eq!(receipt.appearance.typography, before.typography);
    assert_eq!(receipt.appearance.accent, before.accent);
    assert_eq!(receipt.appearance.wallpaper_revision, before.wallpaper_revision);
    assert!(receipt.appearance.wallpaper_pinned);
    let after = store.display_appearance().unwrap();
    assert_eq!(after.wallpaper_bytes(&store).unwrap().unwrap(), pinned);
    assert_eq!(after.active(&store).colors, active.colors);
    assert!(
        store
            .get_theme(&receipt.appearance.theme_id)
            .unwrap()
            .backgrounds
            .is_empty()
    );
}

#[test]
fn suggestions_compare_the_displayed_lock_before_the_local_accent_adjustment() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let store = paths.theme_store();
    let mut nord = store.get_theme("nord").unwrap();
    nord.colors.on_accent = 0x666666;
    let theme = store
        .save_custom_theme("Dune", nord.colors, nord.appearance, &[])
        .unwrap();
    appearance::apply_theme(&paths, &theme.id, None).unwrap();
    for (accent, lock_accent) in [("#ffffff", Some(true)), ("#bbbbbb", None)] {
        appearance::set(
            &paths,
            &appearance::AppearanceSetArgs {
                accent: Some(appearance::AccentEdit::Set(accent.parse().unwrap())),
                lock_accent,
                ..Default::default()
            },
        )
        .unwrap();
    }
    let before = store.display_appearance().unwrap();
    let displayed = before.effective_colors();
    assert_eq!(displayed.accent, 0xffffff);
    assert_eq!(displayed.on_accent, 0x666666);
    for from in [None, Some(theme.id.as_str())] {
        let report = drafts::suggest(&paths, from).unwrap();
        for choice in &report.choices {
            let draft = open_draft(&paths, &choice.id).unwrap();
            assert_eq!(draft.colors().accent, 0xbbbbbb);
            let review = draft.saved().unwrap().review(draft.variant).unwrap();
            let preview = appearance::ThemeTrial::stage_draft(&paths, &review)
                .unwrap()
                .active(false);
            assert_eq!(preview.colors.accent, displayed.accent);
            assert_ne!(preview.colors.on_accent, displayed.on_accent);
            let expected = differences(&displayed, &preview.colors)
                .map(|d| (d.role, [Rgb::from_color(d.a), Rgb::from_color(d.b)]))
                .collect();
            assert_eq!(choice.changes, expected);
        }
        assert_eq!(drafts::cancel_suggestions(&paths, &report.request).unwrap(), 3);
        assert_eq!(store.display_appearance().unwrap(), before);
    }
}

#[test]
fn a_working_edit_a_changed_saved_copy_and_a_dismissed_choice_cannot_be_applied() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let store = paths.theme_store();
    let report = drafts::suggest(&paths, Some("nord")).unwrap();
    let old = open_draft(&paths, &report.choices[0].id).unwrap();
    let mut working = old.clone();
    working.name = "Bay".into();
    assert_eq!(
        appearance::apply_saved_draft(&paths, &working, 0).unwrap_err().kind,
        ErrorKind::InvalidInput
    );
    let mine = save_draft(&paths, &working).unwrap();
    assert_eq!(
        appearance::apply_saved_draft(&paths, &old, 0).unwrap_err().kind,
        ErrorKind::Conflict
    );
    let other = open_draft(&paths, &report.choices[1].id).unwrap();
    assert_eq!(drafts::cancel_suggestions(&paths, &report.request).unwrap(), 2);
    assert!(appearance::apply_saved_draft(&paths, &other, 0).is_err());
    assert!(store.saved_appearance().unwrap().is_none());
    for name in ["nord-honey", "nord-clay", "bay"] {
        assert!(store.get_theme(name).is_none());
    }
    let receipt = appearance::apply_saved_draft(&paths, &mine, 0).unwrap();
    assert_eq!(receipt.appearance.theme_id, "bay");
    assert_eq!(receipt.appearance.revision, 1);
}

#[test]
fn two_choices_at_one_desktop_revision_can_publish_only_one_theme() {
    let home = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(home.path().join("config"), home.path().join("system"));
    let report = drafts::suggest(&paths, Some("nord")).unwrap();
    let ready = std::sync::Barrier::new(3);
    let results = std::thread::scope(|scope| {
        let handles = report.choices.each_ref().map(|choice| {
            scope.spawn(|| {
                let draft = open_draft(&paths, &choice.id).unwrap();
                ready.wait();
                appearance::apply_saved_draft(&paths, &draft, report.appearance_revision)
            })
        });
        handles.map(|worker| worker.join().unwrap())
    });
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert!(
        results
            .iter()
            .filter_map(|r| r.as_ref().err())
            .all(|e| e.kind == ErrorKind::Conflict)
    );
    let store = paths.theme_store();
    assert_eq!(store.appearance_history().unwrap().len(), 1);
    assert_eq!(std::fs::read_dir(store.user_themes_dir()).unwrap().count(), 1);
    let saved = appearance::get(&paths).unwrap();
    assert_eq!(saved.revision, 1);
    assert_eq!(results.into_iter().flatten().next().unwrap().appearance, saved);
}
