// SPDX-License-Identifier: MIT

use super::{ThemeStore, click, init, window};
use crowbar_actions::appearance::{
    self, AppearancePaths,
    drafts::{self, Draft},
};
use crowbar_ui::assert_window_tree;
use gpui::{Role, TestAppContext, Toggled, VisualTestContext, px, size};

fn keys(cx: &mut VisualTestContext, keys: &str) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

fn selected(cx: &mut VisualTestContext, label: &str) {
    let tree = assert_window_tree(cx);
    let item = tree.find(Role::Button, label).unwrap_or_else(|| {
        panic!(
            "missing {label} in {:?}",
            tree.controls.iter().map(|c| &c.name).collect::<Vec<_>>()
        )
    });
    assert_eq!(item.toggled, Some(Toggled::True), "{label}");
}

#[gpui::test]
fn three_warmer_drafts_stay_together_and_comparison_prefers_the_same_request(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let mut mine = Draft::blank();
    mine.name = "Anchor".into();
    drafts::save_draft(&paths, &mine).unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    keys(cx, "ctrl-b home enter");
    keys(cx, "ctrl-a f o a m");
    cx.update(|_, cx| assert!(studio.read(cx).draft.is_dirty()));
    keys(cx, "ctrl-shift-b home");
    let index = store.list_themes().iter().position(|t| t.id == "nord").unwrap();
    for _ in 0..index {
        keys(cx, "down");
    }
    selected(cx, "Select Nord");
    click(cx, "Three warmer versions");
    let ideas = drafts::summaries(&paths).unwrap();
    assert_eq!(ideas.len(), 4);
    assert!(!cx.did_prompt_for_paths());
    selected(cx, "Open draft Nord Honey");
    for style in ["Honey", "Clay", "Rosewood"] {
        let tree = assert_window_tree(cx);
        let row = tree.find(Role::Button, &format!("Open draft Nord {style}")).unwrap();
        assert!(row.value.as_deref().unwrap().contains("Suggestion"));
    }
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(s.draft.is_dirty());
        assert_eq!(s.design.as_ref().unwrap().name, "foam");
    });
    keys(cx, "enter");
    click(cx, "Keep editing");
    keys(cx, "ctrl-s");
    keys(cx, "ctrl-b home enter");
    keys(cx, "ctrl-shift-c");
    selected(cx, "A · Nord Honey · Dark");
    keys(cx, "right");
    selected(cx, "B · Nord Clay · Dark");
    keys(cx, "ctrl-b down enter");
    selected(cx, "B · Nord Rosewood · Dark");
    keys(cx, "escape ctrl-b down enter");
    keys(cx, "ctrl-shift-c");
    selected(cx, "A · Nord Clay · Dark");
    keys(cx, "right");
    selected(cx, "B · Nord Honey · Dark");
    assert!(store.saved_appearance().unwrap().is_none());
    assert!(store.appearance_history().unwrap().is_empty());
    assert_eq!(drafts::open_draft(&paths, "anchor").unwrap().name, "foam");
}

#[gpui::test]
fn dismissing_protects_working_edits_and_keeps_independently_saved_drafts(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    keys(cx, "ctrl-shift-b home ctrl-shift-d");
    assert_eq!(drafts::summaries(&paths).unwrap().len(), 3);
    keys(cx, "enter");
    keys(cx, "ctrl-a b a y ctrl-b down");
    click(cx, "Dismiss suggestions…");
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(s.draft.is_dirty() && s.error);
        assert_eq!(s.design.as_ref().unwrap().name, "bay");
        assert!(s.message.contains("Save"), "{}", s.message);
    });
    keys(cx, "ctrl-s");
    keys(cx, "ctrl-b home");
    click(cx, "Dismiss suggestions…");
    assert!(
        assert_window_tree(cx)
            .find(Role::Group, "Dismiss 2 suggestions?")
            .is_some()
    );
    keys(cx, "escape");
    assert_eq!(drafts::summaries(&paths).unwrap().len(), 3);
    cx.update(|_, cx| assert_eq!(studio.read(cx).design.as_ref().unwrap().name, "bay"));
    keys(cx, "ctrl-b home enter");
    cx.update(|_, cx| {
        let draft = studio.read(cx).design.as_ref().unwrap();
        assert!(draft.saved().unwrap().info.suggestion.is_some());
    });
    click(cx, "Dismiss suggestions…");
    keys(cx, "tab enter");
    let rows = drafts::summaries(&paths).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].info.name, "bay");
    assert!(rows[0].info.suggestion.is_none());
    cx.update(|_, cx| assert!(studio.read(cx).design.is_none()));
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn applying_a_suggestion_waits_for_confirmation_and_notice_of_a_desktop_change(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    drafts::suggest(&paths, Some("nord")).unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    keys(cx, "ctrl-b home enter");
    click(cx, "Apply draft…");
    let question = "Add “Nord Honey” to Themes and apply it?";
    assert!(assert_window_tree(cx).find(Role::Group, question).is_some());
    keys(cx, "ctrl-shift-d ctrl-shift-e ctrl-s ctrl-2 ctrl-n ctrl-o enter");
    assert!(!cx.did_prompt_for_paths());
    assert!(assert_window_tree(cx).find(Role::Group, question).is_none());
    assert!(store.saved_appearance().unwrap().is_none());
    assert!(store.get_theme("nord-honey").is_none());
    keys(cx, "ctrl-shift-a");
    appearance::set(
        &paths,
        &appearance::AppearanceSetArgs {
            studio: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    keys(cx, "tab enter");
    assert!(store.get_theme("nord-honey").is_none());
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(s.error && s.message.contains("appearance changed"), "{}", s.message);
    });
    keys(cx, "ctrl-shift-a");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Group, question).is_some());
    let detail = tree
        .controls
        .iter()
        .find(|c| c.role == Role::Status && c.name.contains("Studio Mode"))
        .unwrap();
    assert!(detail.name.contains("Manrope") && detail.name.contains("IBM Plex Mono"));
    click(cx, "Apply draft");
    let saved = appearance::get(&paths).unwrap();
    assert!(saved.studio);
    assert_eq!(saved.theme_id, "nord-honey");
    assert_eq!(saved.revision, 2);
    assert_eq!(store.appearance_history().unwrap().len(), 2);
    assert_eq!(drafts::summaries(&paths).unwrap().len(), 3);
    cx.update(|_, cx| assert!(!studio.read(cx).error));
}

pub(super) fn compact(
    cx: &mut TestAppContext,
    store: ThemeStore,
) -> (gpui::Entity<super::Studio>, &mut VisualTestContext) {
    use crowbar_theme::typography::Weight;
    cx.update(init);
    let (studio, cx) = window(cx, store, None);
    cx.update(|_, cx| {
        studio.update(cx, |s, cx| {
            s.palette = s.palette.with_text_size(super::large_text());
            s.palette.interface.weight = Weight::Bold;
            s.palette.contrast = crowbar_theme::accessibility::ContrastMode::High;
            cx.notify();
        });
    });
    keys(cx, "f11");
    cx.simulate_resize(size(px(213.), px(133.)));
    (studio, cx)
}

#[gpui::test]
fn compact_alternatives_keep_all_decisions_reachable_and_can_be_read_by_keyboard(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let (_, cx) = compact(cx, store.clone());
    keys(cx, "ctrl-shift-b home");
    click(cx, "Three warmer versions");
    keys(cx, "enter");
    click(cx, "Apply draft…");
    keys(cx, "end");
    click(cx, "Cancel");
    keys(cx, "ctrl-b down");
    click(cx, "Dismiss suggestions…");
    keys(cx, "end");
    click(cx, "Dismiss");
    assert!(drafts::summaries(&(&store).into()).unwrap().is_empty());
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn draft_samples_and_comparison_honor_a_locked_accent_without_painting_it_into_the_design(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let accent = "#e8b79a".parse().unwrap();
    appearance::set(
        &paths,
        &appearance::AppearanceSetArgs {
            accent: Some(appearance::AccentEdit::Set(accent)),
            lock_accent: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    let ideas = drafts::suggest(&paths, Some("nord")).unwrap();
    let draft = drafts::open_draft(&paths, &ideas.choices[0].id).unwrap();
    let expected = appearance::ThemeTrial::stage_draft(&paths, &draft.saved().unwrap().review(draft.variant).unwrap())
        .unwrap()
        .active(false);
    assert_ne!(draft.colors().accent, expected.colors.accent);
    cx.update(init);
    let (studio, cx) = window(cx, store, None);
    keys(cx, "ctrl-b home enter");
    cx.update(|_, cx| {
        studio.update(cx, |s, cx| {
            s.palette.interface.weight = crowbar_theme::typography::Weight::Bold;
            s.palette = s.palette.with_text_size(super::largest_text());
            let sample = s.preview_palette();
            assert_eq!(sample.accent, expected.colors.accent);
            assert_eq!(sample.interface, s.palette.interface);
            assert_eq!(sample.mono, s.palette.mono);
            assert_eq!(s.design.as_ref().unwrap().colors(), draft.colors());
            cx.notify();
        });
    });
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(Role::Status, "Accent locked").is_some());
    keys(cx, "ctrl-shift-c");
    let mut pair = false;
    for _ in 0..8 {
        pair = cx.update(|w, _| {
            w.painted_quads()
                .iter()
                .filter(|q| q.background.as_solid() == Some(gpui::rgb(expected.colors.accent).into()))
                .count()
                >= 2
        });
        if pair {
            break;
        }
        keys(cx, "pagedown");
    }
    assert!(pair, "Both Save changes buttons should use the locked accent.");
    cx.simulate_resize(size(px(800.), px(580.)));
    cx.run_until_parked();
    assert!(assert_window_tree(cx).find(Role::Status, "Accent locked").is_some());
    keys(cx, "escape");
    appearance::set(
        &paths,
        &appearance::AppearanceSetArgs {
            lock_accent: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    keys(cx, "ctrl-r");
    cx.update(|_, cx| assert_eq!(studio.read(cx).preview_palette().accent, draft.colors().accent));
    assert!(assert_window_tree(cx).find(Role::Status, "Accent locked").is_none());
    assert_eq!(
        drafts::open_draft(&paths, &ideas.choices[0].id).unwrap().colors(),
        draft.colors()
    );
}

#[gpui::test]
fn a_set_opens_with_three_previews_and_an_unchanged_choice_can_be_kept(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let ideas = drafts::suggest(&paths, Some("nord")).unwrap();
    let selected_id = &ideas.choices[2].id;
    let original = drafts::open_draft(&paths, selected_id).unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    let tree = assert_window_tree(cx);
    for choice in &ideas.choices {
        let name = format!("Edit {}", choice.name);
        let tile = tree.find(Role::Button, &name).unwrap_or_else(|| panic!("{name}"));
        let detail = tile.value.as_deref().unwrap();
        assert!(detail.contains(&choice.changes[&crowbar_theme::editing::Role::Canvas][1].to_string()));
    }
    selected(cx, "Edit Nord Honey");
    keys(cx, "ctrl-b home down");
    selected(cx, "Edit Nord Clay");
    click(cx, "Edit Nord Rosewood");
    selected(cx, "Open draft Nord Rosewood");
    assert!(
        assert_window_tree(cx)
            .find(Role::Status, "Temporary suggestion")
            .is_some()
    );
    click(cx, "Keep draft");
    let kept = drafts::open_draft(&paths, selected_id).unwrap();
    assert_eq!(kept.revision(), 2);
    assert_eq!(kept.colors(), original.colors());
    assert!(kept.saved().unwrap().info.suggestion.is_none());
    keys(cx, "ctrl-b home enter");
    keys(cx, "ctrl-s");
    assert_eq!(drafts::cancel_suggestions(&paths, &ideas.request).unwrap(), 1);
    keys(cx, "ctrl-r");
    cx.update(|_, cx| assert!(!studio.read(cx).superseded()));
    assert_eq!(drafts::summaries(&paths).unwrap().len(), 2);
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn compact_apply_reveals_the_actual_selected_personal_theme(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    drafts::suggest(&(&store).into(), Some("nord")).unwrap();
    let (studio, cx) = compact(cx, store.clone());
    keys(cx, "ctrl-b home down enter");
    keys(cx, "ctrl-shift-c right ctrl-b end enter");
    selected(cx, "B · Nord Rosewood · Dark");
    let name = cx.debug_bounds("Compared suggestion").unwrap();
    let tone = cx.debug_bounds("Compared tone").unwrap();
    assert!(
        name.size.width >= px(58.) && name.bottom() <= tone.top(),
        "{name:?}, {tone:?}"
    );
    keys(cx, "escape");
    keys(cx, "ctrl-shift-a");
    keys(cx, "tab enter");
    selected(cx, "Nord Clay · Active");
    cx.update(|_, cx| {
        let lib = &studio.read(cx).library;
        let list = &lib.scroll;
        let row = list.bounds_for_item(lib.index).unwrap();
        assert!(row.origin.y + list.offset().y >= list.bounds().origin.y);
        assert!(
            row.bottom() + list.offset().y <= list.bounds().bottom(),
            "{row:?} in {:?}, offset {:?}",
            list.bounds(),
            list.offset()
        );
    });
    keys(cx, "escape");
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Apply draft…")
            .unwrap()
            .disabled
    );
    assert_eq!(store.appearance_history().unwrap().len(), 1);
}

#[gpui::test]
fn refreshing_a_dismissed_suggestion_keeps_the_keyboard_on_edit_a_copy(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let ideas = drafts::suggest(&paths, Some("nord")).unwrap();
    let (studio, cx) = compact(cx, store.clone());
    keys(cx, "ctrl-b home enter");
    keys(cx, "ctrl-shift-a");
    keys(cx, "escape");
    assert_eq!(drafts::cancel_suggestions(&paths, &ideas.request).unwrap(), 3);
    keys(cx, "ctrl-r");
    assert!(assert_window_tree(cx).find(Role::Button, "Edit a copy").is_some());
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(
            s.controls
                .get(&super::super::StudioControl::DraftAction)
                .unwrap()
                .is_focused(w)
        );
    });
    keys(cx, "enter b a y ctrl-s");
    let kept = drafts::open_draft(&paths, "bay").unwrap();
    assert_eq!(kept.name, "bay");
    assert_eq!(kept.revision(), 1);
    assert_eq!(drafts::summaries(&paths).unwrap().len(), 1);
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn compact_apply_shows_a_complete_warning_when_the_desktop_changes(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    drafts::suggest(&paths, Some("nord")).unwrap();
    let (_, cx) = compact(cx, store.clone());
    keys(cx, "ctrl-b home enter");
    keys(cx, "ctrl-shift-a");
    appearance::set(
        &paths,
        &appearance::AppearanceSetArgs {
            studio: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    keys(cx, "tab enter");
    let tree = assert_window_tree(cx);
    let warning = tree
        .controls
        .iter()
        .find(|c| c.role == Role::Status && c.name.contains("appearance changed"))
        .unwrap()
        .bounds
        .unwrap();
    let text = cx.debug_bounds("Draft message").unwrap();
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    assert!(
        f64::from(f32::from(text.size.height)) * scale <= warning.height(),
        "{text:?} in {warning:?}"
    );
    assert!(store.get_theme("nord-honey").is_none());
    keys(cx, "ctrl-shift-a");
    assert!(assert_window_tree(cx).find(Role::Button, "Apply draft").is_some());
}

#[gpui::test]
fn refreshing_a_removed_set_from_dismiss_returns_focus_to_the_library(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let ideas = drafts::suggest(&paths, Some("nord")).unwrap();
    let (studio, cx) = compact(cx, store);
    keys(cx, "ctrl-b home tab");
    cx.update(|w, cx| {
        assert!(
            studio
                .read(cx)
                .controls
                .get(&super::super::StudioControl::Dismiss)
                .unwrap()
                .is_focused(w)
        );
    });
    drafts::cancel_suggestions(&paths, &ideas.request).unwrap();
    keys(cx, "ctrl-r");
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(s.controls.get(&s.library.current()).unwrap().is_focused(w));
    });
    keys(cx, "ctrl-shift-b home ctrl-shift-d");
    assert_eq!(drafts::summaries(&paths).unwrap().len(), 3);
}

#[gpui::test]
fn a_prepared_gallery_starts_with_keyboard_access_to_the_selected_draft(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    drafts::suggest(&paths, Some("nord")).unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    keys(cx, "down enter");
    assert!(!cx.did_prompt_for_paths());
    cx.update(|_, cx| {
        assert_eq!(studio.read(cx).design.as_ref().unwrap().name, "Nord Clay");
    });
    assert!(store.saved_appearance().unwrap().is_none());
}
