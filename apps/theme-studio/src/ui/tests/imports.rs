// SPDX-License-Identifier: MIT

use super::{ThemeStore, click, init, window};
use crowbar_actions::appearance::{AppearancePaths, drafts};
use crowbar_ui::assert_window_tree;
use gpui::{Focusable, Role, TestAppContext, VisualTestContext};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn palette(dir: &tempfile::TempDir) -> PathBuf {
    let root = dir.path().join("palette");
    fs::create_dir_all(root.join("backgrounds")).unwrap();
    let file = root.join("colors.toml");
    fs::write(
        &file,
        include_str!("../../../../../libs/crowbar-actions/src/appearance/drafts/tests/omarchy/colors.toml"),
    )
    .unwrap();
    for (name, color) in [("2.png", [45, 180, 201]), ("1.png", [55, 50, 123])] {
        image::RgbImage::from_pixel(10, 6, image::Rgb(color))
            .save(root.join("backgrounds").join(name))
            .unwrap();
    }
    file
}

fn keys(cx: &mut VisualTestContext, keys: &str) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

#[track_caller]
fn choose(cx: &mut VisualTestContext, selected: Option<&Path>) {
    assert!(assert_window_tree(cx).find(Role::Button, "Choose file…").is_some());
    keys(cx, "enter");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|options| {
        assert!(options.files && !options.multiple && !options.directories);
        selected.map(|path| vec![path.to_owned()])
    });
    cx.run_until_parked();
}

fn details(cx: &mut VisualTestContext) {
    let tree = assert_window_tree(cx);
    for (label, value) in [
        ("Source", "Estuary"),
        ("Credits", "Sunrise collective"),
        ("Inferred", "Focus"),
        ("Skipped", "splash_accent"),
        ("Export", "private"),
    ] {
        assert!(
            tree.controls
                .iter()
                .any(|c| c.role == Role::Status && c.name.starts_with(label) && c.name.contains(value)),
            "missing {label}"
        );
    }
}

#[gpui::test]
fn a_repository_error_keeps_the_url_editable_and_escape_returns_to_the_working_copy(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let (studio, cx) = super::suggestions::compact(cx, store.clone());
    keys(cx, "ctrl-n b a y ctrl-p tab enter");
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    let visible = |cx: &mut VisualTestContext, role, name: &str| {
        let tree = assert_window_tree(cx);
        let rect = tree.find(role, name).unwrap().bounds.unwrap();
        assert!(
            rect.height() >= 20. * scale
                && rect.y0 >= 0.
                && rect.y1 <= 133. * scale
                && rect.x0 >= 0.
                && rect.x1 <= 213. * scale,
            "{name} {rect:?}"
        );
    };
    visible(cx, Role::Button, "Choose file…");
    keys(cx, "tab");
    visible(cx, Role::TextInput, "Omarchy repository URL");
    cx.simulate_input("https://example.org/owner/theme");
    keys(cx, "tab");
    visible(cx, Role::Button, "Preview draft");
    keys(cx, "enter");
    visible(cx, Role::TextInput, "Omarchy repository URL");
    let error = |cx: &mut VisualTestContext| {
        assert_window_tree(cx)
            .controls
            .iter()
            .any(|c| c.role == Role::Status && c.name.contains("github.com"))
    };
    assert!(error(cx));
    keys(cx, "ctrl-a");
    cx.simulate_input("https://github.com/owner");
    cx.run_until_parked();
    assert!(!error(cx));
    keys(cx, "enter");
    assert!(error(cx));
    keys(cx, "ctrl-s ctrl-n escape");
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(s.import.is_none());
        assert!(s.draft.is_dirty());
        assert_eq!(s.design.as_ref().unwrap().name, "bay");
    });
    assert!(drafts::summaries(&(&store).into()).unwrap().is_empty());
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn a_picture_outside_the_decode_limit_keeps_the_open_draft(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = palette(&dir);
    image::RgbImage::new(16_385, 1)
        .save(file.parent().unwrap().join("backgrounds/1.png"))
        .unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    keys(cx, "ctrl-n b a y ctrl-p tab enter");
    choose(cx, Some(&file));
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(s.error && s.draft.is_dirty() && s.previews.is_empty());
        assert_eq!(s.design.as_ref().unwrap().name, "bay");
    });
    assert!(drafts::summaries(&(&store).into()).unwrap().is_empty());
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn a_downloaded_palette_stays_in_the_editor_until_a_visual_edit(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = palette(&dir);
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    click(cx, "Import colors…");
    keys(cx, "tab");
    let url = "https://github.com/example/omarchy-estuary-theme/tree/summer";
    cx.simulate_input(url);
    cx.update(|w, cx| {
        studio.update(cx, |s, cx| {
            s.import.as_mut().unwrap().fetch_palette(
                move |source, cancelled| {
                    assert_eq!(source, url);
                    assert!(!cancelled());
                    drafts::import_palette(&file, None)
                },
                w,
                cx,
            );
        });
    });
    cx.run_until_parked();
    details(cx);
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(s.import.is_none());
        assert!(s.name.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(s.previews.len(), 2);
        assert!(s.draft.is_dirty() && s.live_edit(cx).is_none());
    });
    keys(cx, "ctrl-a b a y");
    cx.update(|_, cx| assert!(studio.read(cx).live_edit(cx).is_none()));
    assert!(drafts::summaries(&(&store).into()).unwrap().is_empty());
    keys(cx, "ctrl-l");
    cx.update(|_, cx| assert!(studio.read(cx).live_edit(cx).is_some()));
    keys(cx, "ctrl-s");
    assert!(drafts::open_draft(&(&store).into(), "bay").is_ok());
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn cancelling_a_download_rejects_even_a_late_success(cx: &mut TestAppContext) {
    use crate::ui::{Action, import::Command};
    let dir = tempfile::tempdir().unwrap();
    let file = palette(&dir);
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    keys(cx, "ctrl-n b a y ctrl-p tab enter");
    let (tx, rx) = async_channel::bounded(1);
    cx.update(|w, cx| {
        studio.update(cx, |s, cx| {
            s.import.as_mut().unwrap().fetch_palette(
                move |_, cancelled| {
                    tx.try_send(cancelled()).unwrap();
                    drafts::import_palette(&file, None)
                },
                w,
                cx,
            );
            s.execute(Action::Import(Command::Cancel), w, cx);
        });
    });
    cx.run_until_parked();
    assert!(rx.try_recv().unwrap());
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(s.import.is_none() && s.draft.is_dirty());
        assert_eq!(s.design.as_ref().unwrap().name, "bay");
        assert!(s.previews.is_empty());
    });
    assert!(drafts::summaries(&(&store).into()).unwrap().is_empty());
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn preview_an_omarchy_palette_then_edit_save_and_reopen_without_changing_the_desktop(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = palette(&dir);
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    click(cx, "Import colors…");
    choose(cx, None);
    cx.update(|_, cx| assert!(studio.read(cx).design.is_none()));
    keys(cx, "ctrl-p");
    choose(cx, Some(&file));
    details(cx);
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(s.draft.is_dirty());
        assert!(s.name.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(s.previews.len(), 2);
        let draft = s.design.as_ref().unwrap();
        assert_eq!(draft.name, "Estuary");
        assert_eq!(draft.colors().accent, 0x8edced);
        assert_eq!(draft.pictures()[0].name(), "1.png");
        assert!(draft.id().is_none());
    });
    assert!(drafts::summaries(&paths).unwrap().is_empty());
    assert!(store.saved_appearance().unwrap().is_none());
    keys(cx, "ctrl-a r e e f ctrl-2 ctrl-s");
    let draft = drafts::open_draft(&paths, "reef").unwrap();
    assert_eq!(draft.study, crowbar_theme::extract::Study::Muted);
    assert!(draft.import_report().is_some());
    fs::remove_dir_all(file.parent().unwrap()).unwrap();
    keys(cx, "ctrl-n ctrl-b home enter");
    details(cx);
    keys(cx, "ctrl-shift-s enter");
    let theme = store.get_theme("reef").unwrap();
    assert_eq!(theme.colors, draft.colors());
    assert!(theme.credits.unwrap().contains("Sunrise collective"));
    assert_eq!(theme.backgrounds.len(), 2);
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn cancelling_or_refusing_an_import_leaves_the_open_working_copy_intact(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = palette(&dir);
    fs::write(&file, "not a palette").unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    keys(cx, "ctrl-n b a y ctrl-p");
    assert!(!cx.did_prompt_for_paths());
    assert!(assert_window_tree(cx).find(Role::Button, "Discard & import").is_some());
    keys(cx, "enter");
    assert!(!cx.did_prompt_for_paths());
    for choice in [None, Some(file.as_path())] {
        keys(cx, "ctrl-p tab enter");
        choose(cx, choice);
        cx.update(|_, cx| {
            let s = studio.read(cx);
            assert!(s.draft.is_dirty() && !s.busy);
            assert_eq!(s.design.as_ref().unwrap().name, "bay");
            assert_eq!(s.error, choice.is_some());
            if choice.is_some() {
                assert!(s.message.contains("colors.toml"));
            }
        });
    }
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn compact_palette_import_is_keyboard_accessible_and_the_report_scrolls(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = palette(&dir);
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let (studio, cx) = super::suggestions::compact(cx, store.clone());
    keys(cx, "ctrl-p");
    choose(cx, Some(&file));
    details(cx);
    let start = cx.update(|_, cx| studio.read(cx).editor_scroll.offset());
    keys(cx, "shift-pagedown shift-pagedown");
    cx.update(|_, cx| assert!(studio.read(cx).editor_scroll.offset().y < start.y));
    keys(cx, "ctrl-s");
    assert!(drafts::open_draft(&(&store).into(), "estuary").is_ok());
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn a_base16_file_opens_as_an_editable_preview_and_keeps_its_identity_after_save(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let file = dir.path().join("scheme.YML");
    fs::write(
        &file,
        include_str!("../../../../../libs/crowbar-actions/src/appearance/drafts/tests/base16/light.yml"),
    )
    .unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    click(cx, "Import colors…");
    choose(cx, Some(&file));
    let tree = assert_window_tree(cx);
    for (label, value) in [
        ("Source", "Base16 · Linen"),
        ("Credits", "Weaver's Guild"),
        ("Inferred", "ANSI"),
        ("Skipped", "description"),
        ("Export", "permission"),
    ] {
        assert!(
            tree.controls
                .iter()
                .any(|c| c.role == Role::Status && c.name.starts_with(label) && c.name.contains(value)),
            "missing {label}"
        );
    }
    cx.update(|w, cx| {
        let view = studio.read(cx);
        assert!(view.draft.is_dirty());
        assert!(view.name.read(cx).focus_handle(cx).is_focused(w));
        let design = view.design.as_ref().unwrap();
        assert_eq!(design.name, "Linen");
        assert_eq!(design.variant, crowbar_theme::Appearance::Light);
        assert_eq!(design.colors().inks().number, 0x8e4708);
        assert!(design.pictures().is_empty());
        assert!(design.id().is_none());
    });
    assert!(drafts::summaries(&paths).unwrap().is_empty());
    assert!(store.saved_appearance().unwrap().is_none());
    fs::remove_file(file).unwrap();
    keys(cx, "ctrl-a b a y ctrl-s");
    let saved = drafts::open_draft(&paths, "bay").unwrap();
    assert_eq!(saved.import_report().unwrap().rows()[0].1, "Base16 · Linen");
    keys(cx, "ctrl-n ctrl-b home enter");
    cx.update(|_, cx| {
        let loaded = studio.read(cx).design.as_ref().unwrap();
        assert_eq!(loaded.colors(), saved.colors());
        assert_eq!(loaded.import_report(), saved.import_report());
    });
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn compact_base16_import_keeps_unsaved_work_until_a_valid_palette_opens(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("night.yaml");
    fs::write(
        &file,
        include_str!("../../../../../libs/crowbar-actions/src/appearance/drafts/tests/base16/invalid.yaml"),
    )
    .unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let (studio, cx) = super::suggestions::compact(cx, store.clone());
    keys(cx, "ctrl-n b a y ctrl-p enter");
    assert!(!cx.did_prompt_for_paths());
    keys(cx, "ctrl-p tab enter");
    choose(cx, Some(&file));
    cx.update(|_, cx| {
        let view = studio.read(cx);
        assert!(view.error && view.message.contains("base0F"));
        assert_eq!(view.design.as_ref().unwrap().name, "bay");
        assert!(view.draft.is_dirty());
    });
    fs::write(
        &file,
        include_str!("../../../../../libs/crowbar-actions/src/appearance/drafts/tests/base16/dark.yaml"),
    )
    .unwrap();
    keys(cx, "ctrl-p tab enter");
    choose(cx, Some(&file));
    assert!(
        assert_window_tree(cx)
            .controls
            .iter()
            .any(|c| c.name.contains("Base16 · Night Ferry"))
    );
    keys(cx, "shift-pagedown shift-pagedown ctrl-s");
    let saved = drafts::open_draft(&(&store).into(), "night-ferry").unwrap();
    assert_eq!(saved.colors().ansi[15], 0xffffff);
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn base24_shows_the_mapping_and_keeps_an_edited_bright_color_after_reopening(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let file = dir.path().join("scheme.YAML");
    fs::write(
        &file,
        include_str!("../../../../../libs/crowbar-actions/src/appearance/drafts/tests/base24/lagoon.yaml"),
    )
    .unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    click(cx, "Import colors…");
    choose(cx, Some(&file));
    let tree = assert_window_tree(cx);
    for (label, value) in [
        ("Source", "Base24 · Blue Lagoon"),
        ("Credits", "Reef Studio"),
        ("Desktop", "base10 → Elevated"),
        ("Terminal", "ANSI 9–14"),
        ("Inferred", "Hover"),
        ("Skipped", "description"),
        ("Export", "permission"),
    ] {
        assert!(
            tree.controls
                .iter()
                .any(|c| c.role == Role::Status && c.name.starts_with(label) && c.name.contains(value)),
            "missing {label}"
        );
    }
    cx.update(|w, cx| {
        let view = studio.read(cx);
        assert!(view.draft.is_dirty());
        assert!(view.name.read(cx).focus_handle(cx).is_focused(w));
        let draft = view.design.as_ref().unwrap();
        assert!(draft.id().is_none());
        assert_eq!(draft.colors().ansi[14], 0x97eef1);
    });
    assert!(drafts::summaries(&paths).unwrap().is_empty());
    fs::remove_file(file).unwrap();
    keys(cx, "ctrl-a r e e f ctrl-e ctrl-g end up enter ctrl-a");
    cx.simulate_input("#8df8ee");
    keys(cx, "enter escape ctrl-s");
    let saved = drafts::open_draft(&paths, "reef").unwrap();
    assert_eq!(saved.colors().ansi[14], 0x8df8ee);
    assert_eq!(saved.colors().ansi[6], 0x6ac7ce);
    keys(cx, "ctrl-n ctrl-b home enter");
    cx.update(|_, cx| {
        let loaded = studio.read(cx).design.as_ref().unwrap();
        assert_eq!(loaded.colors(), saved.colors());
        assert_eq!(loaded.import_report(), saved.import_report());
    });
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn compact_import_refuses_bad_extended_colors_and_recognizes_a_flat_base24_scheme(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("salt.yml");
    let invalid = include_str!("../../../../../libs/crowbar-actions/src/appearance/drafts/tests/base24/invalid.yaml");
    let valid = include_str!("../../../../../libs/crowbar-actions/src/appearance/drafts/tests/base24/salt.yml");
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let (studio, cx) = super::suggestions::compact(cx, store.clone());
    keys(cx, "ctrl-n b a y ctrl-p enter");
    assert!(!cx.did_prompt_for_paths());
    for (source, key) in [
        (invalid.to_owned(), "base15"),
        (valid.replace("base10: fcfbf7", ""), "base10"),
    ] {
        fs::write(&file, source).unwrap();
        keys(cx, "ctrl-p tab enter");
        choose(cx, Some(&file));
        cx.update(|_, cx| {
            let view = studio.read(cx);
            assert!(view.error && view.message.contains(key));
            assert_eq!(view.design.as_ref().unwrap().name, "bay");
            assert!(view.draft.is_dirty());
        });
    }
    assert!(drafts::summaries(&paths).unwrap().is_empty());
    fs::write(&file, valid).unwrap();
    keys(cx, "ctrl-p tab enter");
    choose(cx, Some(&file));
    let tree = assert_window_tree(cx);
    assert!(tree.controls.iter().any(|c| c.name.contains("Base24 · Salt Flats")));
    assert!(tree.controls.iter().any(|c| c.name.contains("ANSI 9–14")));
    let start = cx.update(|_, cx| studio.read(cx).editor_scroll.offset());
    keys(cx, "shift-pagedown shift-pagedown");
    cx.update(|_, cx| assert!(studio.read(cx).editor_scroll.offset().y < start.y));
    keys(cx, "ctrl-s");
    let saved = drafts::open_draft(&paths, "salt-flats").unwrap();
    assert_eq!(saved.variant, crowbar_theme::Appearance::Light);
    assert_eq!(saved.colors().ansi[15], 0x001122);
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn ghostty_shows_the_source_and_saves_cursor_edits_independently_of_the_indexed_colors(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let file = dir.path().join("Harbor Light");
    fs::write(
        &file,
        include_str!("../../../../../libs/crowbar-actions/src/appearance/drafts/tests/ghostty/harbor.ghostty"),
    )
    .unwrap();
    let live = paths.config_dir().join("ghostty.conf");
    fs::create_dir_all(paths.config_dir()).unwrap();
    fs::write(&live, "background = #181819\n").unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    let tree = assert_window_tree(cx);
    let import = tree.find(Role::Button, "Import colors…").unwrap();
    let update = crowbar_ui::capture_window_tree(cx).unwrap();
    let (_, node) = update.nodes.iter().find(|(id, _)| *id == import.id).unwrap();
    assert!(node.description().unwrap().contains("Ghostty"));
    click(cx, "Import colors…");
    choose(cx, Some(&file));
    let tree = assert_window_tree(cx);
    for (title, content) in [
        ("Source", "Ghostty · Harbor Light"),
        ("Credits", "Signal House"),
        ("Desktop", "Cursor → Accent"),
        ("Terminal", "ANSI 0–15"),
        ("Inferred", "Tone"),
        ("Skipped", "config-file"),
        ("Export", "permission"),
    ] {
        assert!(
            tree.controls
                .iter()
                .any(|c| c.role == Role::Status && c.name.starts_with(title) && c.name.contains(content)),
            "{title}"
        );
    }
    cx.update(|w, cx| {
        let view = studio.read(cx);
        assert!(view.draft.is_dirty());
        assert!(view.name.read(cx).focus_handle(cx).is_focused(w));
        let draft = view.design.as_ref().unwrap();
        assert!(draft.id().is_none());
        assert_eq!(draft.colors().accent, 0x69dbcf);
        assert_eq!(draft.colors().inks().selection, 0x445d84);
    });
    assert!(drafts::summaries(&paths).unwrap().is_empty());
    assert!(store.saved_appearance().unwrap().is_none());
    fs::remove_file(file).unwrap();
    keys(cx, "ctrl-a q u a y ctrl-e ctrl-a");
    cx.simulate_input("#89e8cf");
    keys(cx, "enter escape ctrl-s");
    let saved = drafts::open_draft(&paths, "quay").unwrap();
    assert_eq!(saved.colors().accent, 0x89e8cf);
    assert_eq!(saved.colors().ansi[6], 0x5eced0);
    assert_eq!(saved.colors().ansi[14], 0x97f6f8);
    keys(cx, "ctrl-n ctrl-b home enter");
    cx.update(|_, cx| {
        let draft = studio.read(cx).design.as_ref().unwrap();
        assert_eq!(draft.colors(), saved.colors());
        assert_eq!(draft.import_report(), saved.import_report());
    });
    assert!(store.saved_appearance().unwrap().is_none());
    assert_eq!(fs::read_to_string(live).unwrap(), "background = #181819\n");
}

#[gpui::test]
fn a_bad_ghostty_index_keeps_unsaved_work_open_until_a_valid_palette_is_chosen(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let file = dir.path().join("Theme.CONF");
    let invalid =
        include_str!("../../../../../libs/crowbar-actions/src/appearance/drafts/tests/ghostty/invalid.ghostty");
    let valid = include_str!("../../../../../libs/crowbar-actions/src/appearance/drafts/tests/ghostty/shell.conf");
    let (studio, cx) = super::suggestions::compact(cx, store.clone());
    keys(cx, "ctrl-n b a y ctrl-p enter");
    assert!(!cx.did_prompt_for_paths());
    let duplicate = format!("{valid}\npalette = 0x0c=#112233");
    let mut clipped = Vec::new();
    for (source, reason) in [
        (invalid, "0 to 255"),
        (&duplicate, "index 12"),
        ("foreground = #fefefe", "background"),
        ("background = #fefefe", "foreground"),
    ] {
        fs::write(&file, source).unwrap();
        keys(cx, "ctrl-p tab enter");
        choose(cx, Some(&file));
        let (message, scale) = cx.update(|w, cx| {
            let view = studio.read(cx);
            assert!(view.error && view.message.contains(reason));
            assert!(view.draft.is_dirty());
            assert_eq!(view.design.as_ref().unwrap().name, "bay");
            (view.message.clone(), f64::from(w.scale_factor()))
        });
        let tree = assert_window_tree(cx);
        let status = tree.find(Role::Status, &message).unwrap().bounds.unwrap();
        let save = tree.find(Role::Button, "Save draft").unwrap().bounds.unwrap();
        let text = cx.debug_bounds("Draft message").unwrap();
        if status.x1 > save.x0 || f64::from(f32::from(text.size.height)) * scale > status.height() {
            clipped.push(message);
        }
    }
    assert!(clipped.is_empty(), "{clipped:?}");
    assert!(drafts::summaries(&paths).unwrap().is_empty());
    fs::write(&file, valid).unwrap();
    keys(cx, "ctrl-p tab enter");
    choose(cx, Some(&file));
    let tree = assert_window_tree(cx);
    assert!(tree.controls.iter().any(|c| c.name.contains("Ghostty · Sand Dollar")));
    assert!(
        tree.controls
            .iter()
            .any(|c| c.name.contains("ANSI 0, 4, 7, 12 from palette"))
    );
    assert!(tree.controls.iter().any(|c| c.name.contains("ANSI 1–3")));
    let offset = cx.update(|_, cx| studio.read(cx).editor_scroll.offset());
    keys(cx, "shift-pagedown shift-pagedown");
    cx.update(|_, cx| assert!(studio.read(cx).editor_scroll.offset().y < offset.y));
    keys(cx, "ctrl-s");
    let saved = drafts::open_draft(&paths, "sand-dollar").unwrap();
    assert_eq!(saved.variant, crowbar_theme::Appearance::Light);
    assert_eq!(saved.colors().ansi[12], 0x206bb0);
    assert!(store.saved_appearance().unwrap().is_none());
}
