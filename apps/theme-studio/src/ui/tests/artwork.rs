// SPDX-License-Identifier: MIT

use super::{ThemeStore, click, init, suggestions::compact, window};
use crowbar_actions::appearance::{
    AppearancePaths,
    drafts::{self, Draft},
};
use crowbar_ui::assert_window_tree;
use gpui::{Role, TestAppContext, VisualTestContext};

fn keys(cx: &mut VisualTestContext, keys: &str) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

fn trial(dir: &tempfile::TempDir) -> (ThemeStore, AppearancePaths, String) {
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let mut previous = Draft::blank();
    previous.name = "Anchor".into();
    drafts::save_draft(&paths, &previous).unwrap();
    let image = dir.path().join("Sea.png");
    image::RgbImage::from_pixel(32, 18, image::Rgb([25, 146, 184]))
        .save(&image)
        .unwrap();
    let info = drafts::artwork_for_test(&paths, &image).unwrap();
    std::fs::remove_file(image).unwrap();
    (store, paths, info.id)
}

#[gpui::test]
fn reviewing_a_returned_picture_precedes_keeping_and_applying_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (store, paths, id) = trial(&dir);
    drafts::suggest(&paths, Some("nord")).unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    keys(cx, "enter");
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert_eq!(s.design.as_ref().and_then(Draft::id), Some(id.as_str()));
        assert_eq!(s.previews.len(), 1);
    });
    for shortcut in ["ctrl-shift-a", "ctrl-shift-s", "ctrl-shift-e"] {
        keys(cx, shortcut);
        let tree = assert_window_tree(cx);
        assert!(tree.find(Role::Button, "Keep draft").is_some());
        assert!(tree.find(Role::Button, "Discard artwork…").is_some());
        for command in ["Apply draft…", "Export…", "Save as new theme…"] {
            assert!(tree.find(Role::Button, command).is_none());
        }
        cx.update(|_, cx| {
            let s = studio.read(cx);
            assert!(s.decision.is_none() && !s.naming_theme && s.export.is_none());
        });
    }
    keys(cx, "ctrl-2");
    click(cx, "Discard artwork…");
    keys(cx, "enter");
    cx.update(|_, cx| assert!(studio.read(cx).draft.is_dirty()));
    assert!(drafts::open_draft(&paths, &id).unwrap().saved().unwrap().info.artwork);
    click(cx, "Keep draft");
    let kept = drafts::open_draft(&paths, &id).unwrap();
    assert_eq!(kept.revision(), 2);
    assert!(!kept.saved().unwrap().info.artwork);
    assert_eq!(kept.study, crowbar_theme::extract::Study::Muted);
    assert!(store.saved_appearance().unwrap().is_none());
    click(cx, "Apply draft…");
    keys(cx, "enter");
    assert!(store.saved_appearance().unwrap().is_none());
    keys(cx, "ctrl-shift-a");
    keys(cx, "tab enter");
    assert_eq!(store.saved_appearance().unwrap().unwrap().theme_id(), "agent-artwork");
    assert_eq!(store.appearance_history().unwrap().len(), 1);
}

#[gpui::test]
async fn an_unaccepted_wallpaper_study_cannot_follow_kept_or_discarded_artwork(cx: &mut TestAppContext) {
    use crate::ui::Action;
    use crowbar_actions::appearance::preview_fixture;
    use std::os::unix::net::UnixListener;

    cx.executor().allow_parking();
    cx.update(init);
    for keep in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (store, paths, id) = trial(&dir);
        let (studio, cx) = window(cx, store.clone(), None);
        keys(cx, "ctrl-b home enter");
        keys(cx, "ctrl-shift-g right");
        let tree = assert_window_tree(cx);
        assert!(!tree.find(Role::Button, "Add wallpaper").unwrap().disabled);
        for command in ["Keep draft", "Discard artwork…"] {
            assert!(tree.find(Role::Button, command).is_none());
        }
        keys(cx, "ctrl-s");
        cx.update(|w, cx| studio.update(cx, |s, cx| s.execute(Action::DiscardArtwork, w, cx)));
        cx.run_until_parked();
        cx.read(|cx| {
            let s = studio.read(cx);
            assert!(s.reviewing_artwork() && s.decision.is_none());
            assert!(s.art.preview().is_some() && s.live_edit(cx).is_none());
        });
        assert_eq!(drafts::open_draft(&paths, &id).unwrap().revision(), 1);
        keys(cx, "escape");
        if keep {
            click(cx, "Keep draft");
            let kept = drafts::open_draft(&paths, &id).unwrap();
            assert!(!kept.saved().unwrap().info.artwork);
            assert_eq!(kept.pictures().len(), 1);
        } else {
            click(cx, "Discard artwork…");
            keys(cx, "tab enter");
            assert!(drafts::open_draft(&paths, &id).is_err());
            keys(cx, "ctrl-b home enter");
            assert!(cx.read(|cx| studio.read(cx).design.as_ref().and_then(Draft::id) == Some("anchor")));
        }
        cx.read(|cx| {
            let s = studio.read(cx);
            assert!(!s.art.open() && s.live_edit(cx).is_none());
        });
        let socket = dir.path().join("launcher");
        let listener = UnixListener::bind(&socket).unwrap();
        cx.update(|_, cx| studio.update(cx, |s, _| s.paths = paths.with_launcher_socket(socket)));
        let peer = preview_fixture::receive(&listener);
        keys(cx, "ctrl-l");
        cx.condition(&studio, |s, _| s.desktop.showing()).await;
        let shown = peer.join().unwrap();
        if keep {
            let (_, pixels) = crowbar_theme::wallpaper::decode(&shown.pixels).unwrap();
            assert_eq!(pixels, [25, 146, 184, 255].repeat(32 * 18));
        } else {
            assert!(shown.edit.active.background.is_none() && shown.pixels.is_empty());
        }
        keys(cx, "ctrl-s");
        shown.assert_released();
        assert!(store.saved_appearance().unwrap().is_none());
    }
}

#[gpui::test]
fn compare_keeps_returned_artwork_local_until_keep(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (store, paths, id) = trial(&dir);
    cx.update(init);
    let (_, cx) = window(cx, store.clone(), None);
    keys(cx, "ctrl-b home enter");
    keys(cx, "ctrl-shift-c");
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Try A on desktop")
            .unwrap()
            .disabled
    );
    keys(cx, "ctrl-t");
    let tree = assert_window_tree(cx);
    assert!(
        tree.find(Role::Status, "Keep the artwork before trying it on the desktop.")
            .is_some()
    );
    assert!(drafts::open_draft(&paths, &id).unwrap().saved().unwrap().info.artwork);
    cx.simulate_resize(gpui::size(gpui::px(213.), gpui::px(133.)));
    keys(cx, "ctrl-t");
    let compact = assert_window_tree(cx);
    assert!(
        compact
            .find(Role::Status, "Keep artwork to try A on the desktop.")
            .is_some()
    );
    cx.simulate_resize(gpui::size(gpui::px(960.), gpui::px(640.)));
    keys(cx, "right");
    assert!(
        !assert_window_tree(cx)
            .find(Role::Button, "Try B on desktop")
            .unwrap()
            .disabled
    );
    keys(cx, "escape ctrl-s");
    keys(cx, "ctrl-shift-c");
    assert!(
        !assert_window_tree(cx)
            .find(Role::Button, "Try A on desktop")
            .unwrap()
            .disabled
    );
    assert!(!drafts::open_draft(&paths, &id).unwrap().saved().unwrap().info.artwork);
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn compact_artwork_review_starts_on_cancel_and_only_discards_the_selected_trial(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (store, paths, id) = trial(&dir);
    let (studio, cx) = compact(cx, store.clone());
    keys(cx, "ctrl-b home enter");
    click(cx, "Discard artwork…");
    keys(cx, "enter");
    assert!(drafts::open_draft(&paths, &id).is_ok());
    click(cx, "Discard artwork…");
    keys(cx, "end");
    click(cx, "Discard");
    assert!(drafts::open_draft(&paths, &id).is_err());
    assert!(drafts::open_draft(&paths, "anchor").is_ok());
    cx.update(|_, cx| assert!(studio.read(cx).design.is_none()));
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn a_concurrent_keep_leaves_the_other_windows_edits_available_as_a_copy(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (store, paths, id) = trial(&dir);
    cx.update(init);
    let (_, cx) = window(cx, store.clone(), None);
    keys(cx, "ctrl-b home enter");
    keys(cx, "ctrl-2");
    click(cx, "Discard artwork…");
    let draft = drafts::open_draft(&paths, &id).unwrap();
    drafts::keep_artwork(&paths, &draft).unwrap();
    keys(cx, "tab enter");
    click(cx, "Edit a copy");
    keys(cx, "b a y ctrl-s");
    assert_eq!(
        drafts::open_draft(&paths, "bay").unwrap().study,
        crowbar_theme::extract::Study::Muted
    );
    assert_eq!(drafts::open_draft(&paths, &id).unwrap().revision(), 2);
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
async fn a_copy_of_discarded_artwork_stays_local_until_saved(cx: &mut TestAppContext) {
    use crowbar_actions::appearance::preview_fixture;
    use std::os::unix::net::UnixListener;

    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let (store, paths, id) = trial(&dir);
    let socket = dir.path().join("launcher");
    let listener = UnixListener::bind(&socket).unwrap();
    let paths = paths.with_launcher_socket(socket);
    cx.update(init);
    let (studio, first) = window(cx, store.clone(), None);
    first.update(|_, cx| studio.update(cx, |s, _| s.paths = paths.clone()));
    keys(first, "ctrl-b home enter ctrl-l");
    {
        let (_, other) = window(first, store.clone(), None);
        keys(other, "ctrl-b home enter");
        click(other, "Discard artwork…");
        keys(other, "tab enter");
    }
    assert!(drafts::open_draft(&paths, &id).is_err());
    keys(first, "ctrl-r");
    click(first, "Edit a copy");
    keys(first, "b a y ctrl-2");
    first.read(|cx| {
        let s = studio.read(cx);
        assert!(s.design.as_ref().unwrap().id().is_none());
        assert!(s.live_edit(cx).is_none());
    });
    keys(first, "ctrl-s");
    let saved = drafts::open_draft(&paths, "bay").unwrap();
    assert_eq!(saved.pictures().len(), 1);
    assert!(first.read(|cx| studio.read(cx).live_edit(cx).is_none()));
    let peer = preview_fixture::receive(&listener);
    keys(first, "ctrl-l");
    first.condition(&studio, |s, _| s.desktop.showing()).await;
    let shown = peer.join().unwrap();
    let (_, pixels) = crowbar_theme::wallpaper::decode(&shown.pixels).unwrap();
    assert_eq!(pixels, [25, 146, 184, 255].repeat(32 * 18));
    keys(first, "ctrl-s");
    shown.assert_released();
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn checking_agent_artwork_offers_local_generation_without_a_picture_or_a_model(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    click(cx, "Agent artwork…");
    assert!(!cx.did_prompt_for_paths());
    assert!(
        assert_window_tree(cx)
            .find(
                Role::Status,
                "Image generation is unavailable. Check Lever Settings or use Generate for local wallpapers."
            )
            .is_some()
    );
    assert!(assert_window_tree(cx).find(Role::Button, "Generate").is_some());
    keys(cx, "enter");
    cx.update(|_, cx| assert!(studio.read(cx).design.is_none()));
    keys(cx, "ctrl-shift-i");
    click(cx, "Generate");
    assert!(assert_window_tree(cx).find(Role::Button, "Add wallpaper").is_some());
    keys(cx, "escape");
    assert!(store.saved_appearance().unwrap().is_none());
    assert!(drafts::summaries(&(&store).into()).unwrap().is_empty());
}

#[gpui::test]
fn compact_review_fits_the_keep_warning_and_unsaved_status(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (store, _, _) = trial(&dir);
    let (studio, cx) = compact(cx, store);
    keys(cx, "ctrl-b home enter");
    for (shortcut, status) in [("ctrl-shift-a", "Keep the draft first."), ("ctrl-2", "Unsaved changes")] {
        keys(cx, shortcut);
        let tree = assert_window_tree(cx);
        let bounds = tree.find(Role::Status, status).unwrap().bounds.unwrap();
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        assert!(bounds.width() / scale >= 75., "{status} in {bounds:?}");
        if shortcut == "ctrl-shift-a" {
            let text = cx.debug_bounds("Draft message").unwrap();
            assert!(
                f64::from(f32::from(text.size.height)) * scale <= bounds.height(),
                "{text:?} in {bounds:?}"
            );
        }
        for action in ["Discard artwork…", "Keep draft"] {
            assert!(tree.find(Role::Button, action).unwrap().bounds.unwrap().width() / scale >= 24.);
        }
    }
    cx.update(|_, cx| assert!(studio.read(cx).draft.is_dirty()));
}

#[gpui::test]
fn a_short_window_shows_the_returned_picture_before_the_person_decides(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (store, _, _) = trial(&dir);
    let (studio, cx) = compact(cx, store);
    keys(cx, "ctrl-b home enter");
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(
            s.controls
                .get(&super::super::StudioControl::Wallpaper(0))
                .unwrap()
                .is_focused(w)
        );
    });
    let tree = assert_window_tree(cx);
    let artwork = tree.find(Role::Button, "artwork.png").unwrap().bounds.unwrap();
    let footer = tree.find(Role::Button, "Keep draft").unwrap().bounds.unwrap();
    assert!(
        artwork.y0 >= 0. && artwork.y1 <= footer.y0,
        "{artwork:?} and {footer:?}"
    );
}
