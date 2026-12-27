// SPDX-License-Identifier: MIT
use super::*;

mod menu;
mod messages;
mod wallpaper;

use crowbar_ui::assert_window_tree;
use gpui::{TestAppContext, VisualTestContext, accesskit::Toggled};

fn window(cx: &mut TestAppContext, path: Option<PathBuf>) -> (Entity<Viewer>, &mut VisualTestContext) {
    cx.update(init);
    let mut view = None;
    let (_, win) = cx.add_window_view(|w, cx| {
        let viewer = cx.new(|cx| Viewer::new(path, w, cx));
        view = Some(viewer.clone());
        Root::new(viewer, w, cx)
    });
    win.simulate_resize(size(px(1160.), px(800.)));
    win.run_until_parked();
    (view.unwrap(), win)
}

#[gpui::test]
fn a_failed_choice_keeps_the_empty_window_available(cx: &mut TestAppContext) {
    let (_, win) = window(cx, None);
    let empty = assert_window_tree(win);
    empty.assert_visible(Role::Group, "No file open");
    empty.assert_visible(Role::Button, "Compare…");
    empty.assert_visible(Role::Button, "Open file…").click(win);
    let choosing = assert_window_tree(win);
    for name in ["Open file…", "Compare…"] {
        assert!(choosing.assert_visible(Role::Button, name).disabled);
    }
    win.simulate_path_prompt_response(|_| Some(vec!["relative.png".into()]));
    let failed = assert_window_tree(win);
    failed.assert_visible(
        Role::Status,
        "Could not choose files. Try again or open them from Files.",
    );
    assert!(!failed.assert_visible(Role::Button, "Open file…").disabled);
    win.simulate_keystrokes("ctrl-o");
    assert!(win.did_prompt_for_paths());
    win.simulate_path_prompt_response(|_| None);
}

#[gpui::test]
fn thumbnail_outline_and_keyboard_navigation_report_the_same_page(cx: &mut TestAppContext) {
    let pdf = pdf_document::tests::fixture_with_outlines();
    let (view, win) = window(cx, Some(pdf.path().into()));
    let first = assert_window_tree(win);
    for name in [
        "Open…",
        "Zoom out",
        "Fit",
        "Zoom in",
        "Find",
        "Keyboard shortcuts",
        "Go to page",
        "Next",
        "Fill & Sign",
    ] {
        assert!(!first.assert_visible(Role::Button, name).disabled);
    }
    assert!(first.assert_visible(Role::Button, "Previous").disabled);
    for (name, shown) in [("Pages", true), ("Outline", false), ("Select text", false)] {
        assert_eq!(first.assert_visible(Role::Button, name).toggled, Some(shown.into()));
    }
    first.assert_visible(Role::ListBox, "PDF pages");
    for page in 1..=3 {
        assert_eq!(
            first
                .assert_visible(Role::ListBoxOption, &format!("Page {page}"))
                .selected,
            Some(page == 1)
        );
    }
    first.assert_visible(Role::ListBoxOption, "Page 2").click(win);
    let second = assert_window_tree(win);
    assert_eq!(
        second.assert_visible(Role::ListBoxOption, "Page 2").selected,
        Some(true)
    );
    second.assert_visible(Role::Status, "Page 2 / 3");
    win.simulate_keystrokes("pagedown");
    let last = assert_window_tree(win);
    assert_eq!(last.assert_visible(Role::ListBoxOption, "Page 3").selected, Some(true));
    assert!(last.assert_visible(Role::Button, "Next").disabled);
    last.assert_visible(Role::Button, "Pages").click(win);
    view.update(win, |viewer, cx| {
        let mut items = viewer.outline.items.to_vec();
        items.insert(
            1,
            pdf_outline::OutlineItem {
                title: "Part one".to_owned(),
                page: None,
                depth: 0,
            },
        );
        viewer.outline.install(Ok(items), viewer.page);
        cx.notify();
    });
    win.simulate_keystrokes("ctrl-shift-o");
    let outline = assert_window_tree(win);
    assert!(outline.find(Role::ListBox, "PDF pages").is_none());
    assert!(outline.assert_visible(Role::ListBoxOption, "Part one").disabled);
    outline
        .assert_visible(Role::ListBoxOption, "Chapter 1 · Page 1")
        .click(win);
    assert_eq!(
        assert_window_tree(win)
            .assert_visible(Role::ListBoxOption, "Chapter 1 · Page 1")
            .selected,
        Some(true)
    );
    win.simulate_keystrokes("ctrl-shift-o ctrl-shift-o down enter");
    assert_eq!(
        assert_window_tree(win)
            .assert_visible(Role::ListBoxOption, "Section 1.1 · Page 2")
            .selected,
        Some(true)
    );
}

#[gpui::test]
fn pdf_prompts_and_page_text_keep_search_results_and_errors_readable(cx: &mut TestAppContext) {
    let pdf = pdf_document::tests::fixture_with_streams(&["BT /F1 18 Tf 40 240 Td (Hello Viewer) Tj ET", ""]);
    let (_, win) = window(cx, Some(pdf.path().into()));
    win.simulate_keystrokes("ctrl-shift-o");
    assert_window_tree(win).assert_visible(Role::Status, "No outline in this document.");
    win.simulate_keystrokes("ctrl-shift-o ctrl-g 9");
    let page = assert_window_tree(win);
    page.assert_visible(Role::Dialog, "Page number");
    let field = page.assert_visible(Role::TextInput, "Page number");
    assert!(field.focused);
    assert_eq!(field.value.as_deref(), Some("9"));
    for button in ["Pages", "Outline", "Select text", "Find", "Previous", "Next", "Open…"] {
        assert!(page.assert_visible(Role::Button, button).disabled);
    }
    page.assert_visible(Role::Button, "Go").click(win);
    let error = assert_window_tree(win);
    error.assert_visible(Role::Status, "Enter a page number from 1 to 2.");
    error.assert_visible(Role::Button, "Find").click(win);
    let find = assert_window_tree(win);
    assert!(find.assert_visible(Role::TextInput, "Find in document").focused);
    find.assert_visible(Role::Button, "Cancel").click(win);
    win.simulate_keystrokes("ctrl-f");
    win.simulate_input("Hello");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    let results = assert_window_tree(win);
    results.assert_visible(Role::Status, "Match 1 / 1 · Page 1 · F3 next · Shift+F3 previous");
    for label in ["Previous match", "Next match"] {
        results.assert_visible(Role::Button, label);
    }
    results.assert_visible(Role::Label, "Hello Viewer");
    win.simulate_keystrokes("ctrl-t");
    let text = assert_window_tree(win);
    let reading = text.assert_visible(Role::MultilineTextInput, "Page text");
    assert!(reading.focused && !reading.disabled);
    assert_eq!(reading.value.as_deref().unwrap().trim(), "Hello Viewer");
    let raw = crowbar_ui::capture_window_tree(win).unwrap();
    let (_, node) = raw.nodes.iter().find(|(id, _)| *id == reading.id).unwrap();
    assert!(!node.supports_action(gpui::accesskit::Action::SetValue));
    text.assert_visible(Role::Button, "Copy page").click(win);
    assert_window_tree(win).assert_visible(Role::Status, "Page text copied.");
    win.simulate_keystrokes("ctrl-t pagedown ctrl-t");
    let scan = assert_window_tree(win);
    assert!(scan.assert_visible(Role::Button, "Copy page").disabled);
    scan.assert_visible(
        Role::Status,
        "No selectable text on this page — scanned or image-only page.",
    );
}

#[gpui::test]
fn zooming_a_pdf_places_the_horizontal_scrollbar_on_the_page_it_moves(cx: &mut TestAppContext) {
    let pdf = pdf_document::tests::fixture_with_outlines();
    let (_, win) = window(cx, Some(pdf.path().into()));
    win.simulate_resize(size(px(760.), px(640.)));
    for _ in 0..6 {
        win.simulate_keystrokes("ctrl-=");
    }
    let zoomed = assert_window_tree(win);
    zoomed
        .assert_visible(Role::ScrollBar, "Horizontal page position")
        .click(win);
    let position = |win: &mut VisualTestContext| {
        assert_window_tree(win)
            .assert_visible(Role::ScrollBar, "Horizontal page position")
            .numeric_value
            .unwrap()
    };
    let middle = position(win);
    assert!(middle > 0.);
    win.simulate_keystrokes("left");
    assert!(position(win) < middle);
}

#[gpui::test]
fn fill_items_name_their_resize_handle_and_hide_it_while_editing(cx: &mut TestAppContext) {
    let pdf = pdf_document::tests::fixture_with_outlines();
    let (_, win) = window(cx, Some(pdf.path().into()));
    win.simulate_keystrokes("ctrl-shift-s");
    let form = assert_window_tree(win);
    assert_eq!(
        form.assert_visible(Role::Button, "Fill & Sign").toggled,
        Some(Toggled::True)
    );
    for name in ["Next item", "Edit", "Delete", "Save copy…"] {
        assert!(form.assert_visible(Role::Button, name).disabled);
    }
    form.assert_visible(Role::Button, "Text").click(win);
    win.simulate_input("Notes");
    let input = assert_window_tree(win);
    input.assert_visible(Role::Dialog, "Text box");
    let field = input.assert_visible(Role::TextInput, "Text box");
    assert!(field.focused);
    assert_eq!(field.value.as_deref(), Some("Notes"));
    input.assert_visible(Role::Button, "Apply").click(win);
    let selected = assert_window_tree(win);
    let name = "Resize item 1 on page 1";
    let handle = selected.assert_visible(Role::Slider, name);
    assert!(!handle.disabled);
    let before = handle.numeric_value.unwrap();
    let at = handle.center_logical(win.update(|w, _| w.scale_factor())).unwrap();
    let end = at + gpui::point(px(24.), px(8.));
    win.simulate_mouse_down(at, MouseButton::Left, Default::default());
    win.simulate_mouse_move(end, MouseButton::Left, Default::default());
    win.simulate_mouse_up(end, MouseButton::Left, Default::default());
    let dragged = assert_window_tree(win)
        .assert_visible(Role::Slider, name)
        .numeric_value
        .unwrap();
    assert!(dragged > before);
    win.simulate_keystrokes("shift-right");
    let resized = assert_window_tree(win);
    assert!(resized.assert_visible(Role::Slider, name).numeric_value.unwrap() > dragged);
    win.simulate_keystrokes("enter");
    let editing = assert_window_tree(win);
    assert!(editing.find(Role::Slider, name).is_none());
    assert!(
        editing
            .assert_visible(Role::Group, "Text Notes, page 1, item 1")
            .disabled
    );
    win.simulate_keystrokes("escape ctrl-q");
    let confirm = assert_window_tree(win);
    confirm.assert_visible(Role::Dialog, "Discard unsaved Fill & Sign edits and close this window?");
    confirm.assert_visible(Role::Button, "Keep editing").click(win);
    assert!(assert_window_tree(win).find(Role::Button, "Discard edits").is_none());
}

#[gpui::test]
fn image_tools_markup_colors_and_discard_follow_pointer_and_keyboard(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("photo.png");
    image::RgbaImage::new(340, 210).save(&file).unwrap();
    let (_, win) = window(cx, Some(file));
    let image = assert_window_tree(win);
    for name in [
        "Rotate",
        "Hide controls",
        "Fullscreen",
        "Hold",
        "Compare…",
        "Mark up",
        "Select area",
        "Ask Agent",
    ] {
        assert!(!image.assert_visible(Role::Button, name).disabled);
    }
    image.assert_visible(Role::Button, "Image tools").click(win);
    let tools = assert_window_tree(win);
    assert_eq!(
        tools.assert_visible(Role::Button, "Image tools").toggled,
        Some(Toggled::True)
    );
    for name in [
        "Actual size",
        "Copy image",
        "Pin as wallpaper",
        "Pin as lock screen",
        "Create theme in Theme Studio",
        "Save copy…",
    ] {
        tools.assert_visible(Role::Button, name);
    }
    win.simulate_keystrokes("ctrl-e");
    win.run_until_parked();
    win.simulate_keystrokes("t 2");
    let markup = assert_window_tree(win);
    for tool in crowbar_markup::TOOLS {
        let name = tool.details().0;
        assert_eq!(
            markup.assert_visible(Role::Button, name).toggled,
            Some((name == "Text").into())
        );
    }
    for (i, color) in crowbar_markup::COLORS.iter().enumerate() {
        let name = format!("Color {} · #{color:06X}", i + 1);
        assert_eq!(markup.assert_visible(Role::Button, &name).selected, Some(i == 1));
    }
    markup.assert_visible(Role::Image, "Markup preview").click(win);
    win.simulate_input("Note");
    let label = assert_window_tree(win);
    assert_eq!(
        label.assert_visible(Role::TextInput, "Markup label").value.as_deref(),
        Some("Note")
    );
    label.assert_visible(Role::Button, "Finish label").click(win);
    assert!(!assert_window_tree(win).assert_visible(Role::Button, "Undo").disabled);
    win.simulate_keystrokes("ctrl-q");
    let discard = assert_window_tree(win);
    discard.assert_visible(Role::AlertDialog, "Discard these edits?");
    discard.assert_visible(Role::Button, "Discard");
    discard.assert_visible(Role::Button, "Keep editing").click(win);
    assert!(assert_window_tree(win).find(Role::Button, "Discard").is_none());
}

#[gpui::test]
fn a_lightbox_switch_reports_both_the_active_mode_and_the_other_choices(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ["left.png", "right.png"].map(|name| dir.path().join(name));
    for path in &paths {
        image::RgbaImage::new(120, 80).save(path).unwrap();
    }
    let (_, win) = window(cx, Some(paths[0].clone()));
    win.simulate_keystrokes("ctrl-d");
    win.simulate_path_prompt_response(|_| Some(vec![paths[1].clone()]));
    win.run_until_parked();
    let all = ["Side by side", "Swipe", "Onion skin", "Grid"];
    for mode in all {
        assert_window_tree(win).assert_visible(Role::Button, mode).click(win);
        let tree = assert_window_tree(win);
        for label in all {
            assert_eq!(tree.assert_visible(Role::Button, label).selected, Some(label == mode));
        }
        for label in [
            "Pick",
            "Reject",
            "Mark up",
            "Select area",
            "Ask Agent",
            "Zoom in",
            "Zoom out",
            "Fit",
            "Previous",
            "Next",
            "Done",
        ] {
            tree.assert_visible(Role::Button, label);
        }
    }
    win.simulate_keystrokes("3");
    let onion = assert_window_tree(win);
    assert_eq!(onion.assert_visible(Role::Button, "Onion skin").selected, Some(true));
    onion.assert_visible(Role::Button, "Blink").click(win);
    assert_eq!(
        assert_window_tree(win).assert_visible(Role::Button, "Blink").toggled,
        Some(Toggled::True)
    );
}

#[gpui::test]
fn the_media_panel_distinguishes_preview_times_from_chapter_targets(cx: &mut TestAppContext) {
    if !media_view::tests::in_player_session() {
        return;
    }
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let video = media::tests::fixture(dir.path(), "mp4");
    let (_, win) = window(cx, Some(video));
    win.simulate_resize(size(px(1180.), px(1280.)));
    let wait = |win: &mut VisualTestContext, ready: fn(&crowbar_ui::TreeReport) -> bool| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let tree = assert_window_tree(win);
            if ready(&tree) {
                return tree;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "Timed out waiting for playback controls"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    let playing = wait(win, |tree| tree.find(Role::Slider, "Playback position").is_some());
    for name in ["Back 5 s", "Play", "Forward 5 s"] {
        playing.assert_visible(Role::Button, name);
    }
    playing.assert_visible(Role::Status, "0:00:00 / 0:00:03");
    assert!(!playing.assert_visible(Role::Button, "Trim").disabled);
    playing.assert_visible(Role::Button, "Media tools").click(win);
    let tools = wait(win, |tree| tree.find(Role::Button, "Preview 1 · 0:00:00").is_some());
    for name in [
        "Save frame…",
        "Copy frame",
        "Pin as wallpaper",
        "Pin as lock screen",
        "Create theme in Theme Studio",
        "Loop",
        "Preview 2 · 0:00:01",
        "Preview 3 · 0:00:02",
        "Chapter 1 · 0:00:00 · Red",
    ] {
        tools.assert_visible(Role::Button, name);
    }
    assert_eq!(
        tools.assert_visible(Role::Button, "Media tools").toggled,
        Some(Toggled::True)
    );
    tools
        .assert_visible(Role::Button, "Chapter 2 · 0:00:01 · Blue")
        .click(win);
    let sought = wait(win, |tree| {
        tree.find(Role::Slider, "Playback position")
            .is_some_and(|c| c.numeric_value == Some(1000.))
    });
    sought.assert_visible(Role::Status, "0:00:01 / 0:00:03");
    win.simulate_keystrokes("m");
    wait(win, |tree| tree.find(Role::Button, "Unmute").is_some())
        .assert_visible(Role::Button, "Unmute")
        .click(win);
    wait(win, |tree| {
        tree.controls
            .iter()
            .any(|c| c.role == Role::Button && c.name.starts_with("Mute · "))
    });
}

#[gpui::test]
fn shortcuts_hide_the_background_targets_until_the_sheet_closes(cx: &mut TestAppContext) {
    let (_, win) = window(cx, None);
    win.simulate_keystrokes("?");
    let sheet = assert_window_tree(win);
    assert!(sheet.assert_visible(Role::Dialog, "Keyboard shortcuts").focused);
    sheet.assert_visible(Role::List, "Shortcuts");
    for label in ["Open file…", "Compare…"] {
        assert!(sheet.find(Role::Button, label).is_none_or(|c| c.hidden));
    }
    sheet.assert_visible(Role::Button, "Close").click(win);
    let back = assert_window_tree(win);
    back.assert_visible(Role::Button, "Open file…");
    back.assert_visible(Role::Button, "Compare…");
    assert!(back.find(Role::Dialog, "Keyboard shortcuts").is_none());
}
