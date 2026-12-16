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
