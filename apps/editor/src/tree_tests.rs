// SPDX-License-Identifier: MIT
use super::*;

mod menu;

use crowbar_ui::assert_window_tree;
use gpui::{Role, TestAppContext, VisualTestContext};

fn window(cx: &mut TestAppContext, paths: Vec<PathBuf>) -> (Entity<Editor>, &mut VisualTestContext) {
    cx.update(init);
    let mut editor = None;
    let (_, win) = cx.add_window_view(|w, cx| {
        let view = cx.new(|cx| Editor::new(paths, w, cx));
        editor = Some(view.clone());
        Root::new(view, w, cx)
    });
    win.simulate_resize(size(px(860.), px(640.)));
    win.run_until_parked();
    (editor.unwrap(), win)
}

#[gpui::test]
fn the_discard_question_keeps_keyboard_focus_on_its_two_choices(cx: &mut TestAppContext) {
    let (_, win) = window(cx, vec![]);
    win.simulate_keystrokes("ctrl-n");
    win.simulate_input("Draft");
    win.simulate_keystrokes("ctrl-w");
    for (key, choice) in [("", "Cancel"), ("tab", "Discard"), ("shift-tab", "Cancel")] {
        if !key.is_empty() {
            win.simulate_keystrokes(key);
        }
        assert!(assert_window_tree(win).assert_visible(Role::Button, choice).focused);
    }
    win.simulate_keystrokes("enter");
    let restored = assert_window_tree(win);
    let buffer = restored.assert_visible(Role::MultilineTextInput, "Untitled");
    assert!(buffer.focused);
    assert_eq!(buffer.value.as_deref(), Some("Draft"));
    win.simulate_keystrokes("ctrl-w shift-tab space");
    let closed = assert_window_tree(win);
    assert!(closed.find(Role::Tab, "Untitled · Tab 2 · Unsaved changes").is_none());
    assert!(closed.assert_visible(Role::MultilineTextInput, "Untitled").focused);
}

#[gpui::test]
fn switching_tabs_and_cancelling_discard_preserve_the_visible_document(cx: &mut TestAppContext) {
    let (_, win) = window(cx, vec![]);
    let first = assert_window_tree(win);
    first.assert_visible(Role::TabList, "Documents");
    for name in ["New", "Open", "Save", "Save as", "Preview", "Ask Agent"] {
        assert!(!first.assert_visible(Role::Button, name).disabled);
    }
    first.assert_visible(Role::Button, "New").click(win);
    win.simulate_input("Draft");
    let dirty = assert_window_tree(win);
    let tab = "Untitled · Tab 2 · Unsaved changes";
    assert_eq!(dirty.assert_visible(Role::Tab, tab).selected, Some(true));
    let original = dirty.assert_visible(Role::Tab, "Untitled · Tab 1");
    assert_eq!(original.selected, Some(false));
    original.click(win);
    assert_eq!(
        assert_window_tree(win)
            .assert_visible(Role::Tab, "Untitled · Tab 1")
            .selected,
        Some(true)
    );
    win.simulate_keystrokes("ctrl-tab ctrl-w");
    let question = assert_window_tree(win);
    question.assert_visible(Role::AlertDialog, "Discard unsaved changes? · Untitled · Tab 2");
    assert!(question.assert_visible(Role::Tab, tab).disabled);
    assert!(question.assert_visible(Role::MultilineTextInput, "Untitled").disabled);
    assert!(question.find(Role::Button, "Save").is_none());
    assert!(!question.assert_visible(Role::Button, "Discard").disabled);
    question.assert_visible(Role::Button, "Cancel").click(win);
    let back = assert_window_tree(win);
    let document = back.assert_visible(Role::MultilineTextInput, "Untitled");
    assert!(document.focused);
    assert_eq!(document.value.as_deref(), Some("Draft"));
    win.simulate_keystrokes("ctrl-w ctrl-enter");
    let closed = assert_window_tree(win);
    assert!(closed.find(Role::Tab, tab).is_none());
    assert_eq!(
        closed.assert_visible(Role::Tab, "Untitled · Tab 1").selected,
        Some(true)
    );
}

#[gpui::test]
fn line_and_replace_prompts_keep_the_field_named_focused_and_current(cx: &mut TestAppContext) {
    let (_, win) = window(cx, vec![]);
    win.simulate_input("First\nSecond");
    win.simulate_keystrokes("ctrl-g 9 enter");
    let invalid = assert_window_tree(win);
    invalid.assert_visible(Role::Dialog, "Go to line");
    invalid.assert_visible(Role::Alert, "Enter a line from 1 to 2");
    let line = invalid.assert_visible(Role::TextInput, "Go to line");
    assert_eq!(line.value.as_deref(), Some("9"));
    assert!(line.focused);
    win.simulate_keystrokes("ctrl-a 2 enter");
    let valid = assert_window_tree(win);
    assert!(valid.find(Role::Alert, "Enter a line from 1 to 2").is_none());
    assert!(valid.assert_visible(Role::MultilineTextInput, "Untitled").focused);
    win.simulate_keystrokes("ctrl-h");
    for (name, value) in [("Find text to replace", "Second"), ("Replace with", "Third")] {
        win.simulate_input(value);
        let prompt = assert_window_tree(win);
        prompt.assert_visible(Role::Dialog, name);
        let field = prompt.assert_visible(Role::TextInput, name);
        assert!(field.focused);
        assert_eq!(field.value.as_deref(), Some(value));
        win.simulate_keystrokes("enter");
    }
    let replaced = assert_window_tree(win);
    replaced.assert_visible(Role::Status, "Replaced one match");
    assert_eq!(
        replaced
            .assert_visible(Role::MultilineTextInput, "Untitled")
            .value
            .as_deref(),
        Some("First\nThird")
    );
    replaced.assert_visible(Role::Button, "Preview").click(win);
    let preview = assert_window_tree(win);
    preview.assert_visible(Role::Document, "Markdown preview · Untitled");
    let raw = crowbar_ui::capture_window_tree(win).unwrap();
    let text: String = raw
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == Role::TextRun)
        .filter_map(|(_, node)| node.value())
        .collect();
    assert!(text.contains("First") && text.contains("Third"));
    preview.assert_visible(Role::Status, "Markdown preview · Ctrl+Shift+P to edit");
    preview.assert_visible(Role::Button, "Edit").click(win);
    assert!(
        assert_window_tree(win)
            .assert_visible(Role::MultilineTextInput, "Untitled")
            .focused
    );
}

#[gpui::test]
fn a_file_picker_blocks_the_toolbar_and_a_failed_open_reports_the_reason(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.txt");
    let (view, win) = window(cx, vec![]);
    win.simulate_keystrokes("ctrl-o");
    let choosing = assert_window_tree(win);
    for name in ["New", "Open", "Save", "Save as", "Preview", "Ask Agent"] {
        assert!(choosing.assert_visible(Role::Button, name).disabled);
    }
    assert!(choosing.assert_visible(Role::Tab, "Untitled · Tab 1").disabled);
    win.simulate_path_prompt_response(|_| Some(vec![missing]));
    win.run_until_parked();
    let error = view.read_with(win, |s, _| s.message.clone());
    assert!(error.contains("Could not open") && error.contains("missing.txt"));
    let failed = assert_window_tree(win);
    failed.assert_visible(Role::Alert, &error);
    assert!(!failed.assert_visible(Role::Button, "Open").disabled);
}

#[gpui::test]
fn a_keyboard_tab_change_brings_its_pointer_target_back_on_screen(cx: &mut TestAppContext) {
    let (_, win) = window(cx, vec![]);
    win.simulate_resize(size(px(400.), px(440.)));
    win.simulate_keystrokes("ctrl-n ctrl-n");
    let three = assert_window_tree(win);
    for i in 1..=3 {
        assert_eq!(
            three.assert_visible(Role::Tab, &format!("Untitled · Tab {i}")).selected,
            Some(i == 3)
        );
    }
    for _ in 3..10 {
        win.simulate_keystrokes("ctrl-n");
    }
    let newest = assert_window_tree(win);
    assert_eq!(
        newest.assert_visible(Role::Tab, "Untitled · Tab 10").selected,
        Some(true)
    );
    newest.assert_visible(Role::Tab, "Untitled · Tab 9").click(win);
    win.simulate_keystrokes("ctrl-tab ctrl-tab");
    assert_eq!(
        assert_window_tree(win)
            .assert_visible(Role::Tab, "Untitled · Tab 1")
            .selected,
        Some(true)
    );
}

#[gpui::test]
fn a_blank_filename_cannot_create_an_unnamed_document(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("   ");
    std::fs::write(&path, "Text").unwrap();
    let (_, win) = window(cx, vec![path]);
    let tree = assert_window_tree(win);
    tree.assert_visible(Role::MultilineTextInput, "File with a blank name");
    tree.assert_visible(Role::Tab, "File with a blank name · Tab 1");
}

#[gpui::test]
fn find_offers_named_controls_for_repeated_matches(cx: &mut TestAppContext) {
    let (_, win) = window(cx, vec![]);
    win.simulate_input("one two one");
    win.simulate_keystrokes("ctrl-f");
    let empty = assert_window_tree(win);
    empty.assert_visible(Role::Search, "Find in document");
    for name in ["Previous match", "Next match"] {
        assert!(empty.assert_visible(Role::Button, name).disabled);
    }
    win.simulate_input("one");
    let panel = assert_window_tree(win);
    let find = panel.assert_visible(Role::TextInput, "Find");
    assert!(find.focused);
    assert_eq!(find.value.as_deref(), Some("one"));
    panel.assert_visible(Role::Status, "Match 1/2");
    panel.assert_visible(Role::Button, "Close find");
    for name in ["Match case", "Show replacement"] {
        assert_eq!(
            panel.assert_visible(Role::Button, name).toggled,
            Some(gpui::accesskit::Toggled::False)
        );
    }
    panel.assert_visible(Role::Button, "Match case").click(win);
    let precise = assert_window_tree(win);
    assert_eq!(
        precise.assert_visible(Role::Button, "Match case").toggled,
        Some(gpui::accesskit::Toggled::True)
    );
    precise.assert_visible(Role::Button, "Next match").click(win);
    assert_window_tree(win).assert_visible(Role::Status, "Match 2/2");
    win.simulate_keystrokes("shift-enter");
    let previous = assert_window_tree(win);
    previous.assert_visible(Role::Status, "Match 1/2");
    previous.assert_visible(Role::Button, "Show replacement").click(win);
    let replace = assert_window_tree(win);
    assert!(replace.assert_visible(Role::TextInput, "Replace with").focused);
    assert_eq!(
        replace.assert_visible(Role::Button, "Show replacement").toggled,
        Some(gpui::accesskit::Toggled::True)
    );
    for label in ["Replace", "Replace All"] {
        assert!(!replace.assert_visible(Role::Button, label).disabled);
    }
    win.simulate_keystrokes("tab ctrl-a");
    win.simulate_input("absent");
    let absent = assert_window_tree(win);
    absent.assert_visible(Role::Status, "Match 0/0");
    for label in ["Previous match", "Next match", "Replace", "Replace All"] {
        assert!(absent.assert_visible(Role::Button, label).disabled);
    }
    win.simulate_keystrokes("escape");
    assert!(
        assert_window_tree(win)
            .assert_visible(Role::MultilineTextInput, "Untitled")
            .focused
    );
}
