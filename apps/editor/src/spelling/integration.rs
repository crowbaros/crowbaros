// SPDX-License-Identifier: MIT

use crate::{Editor, Root, init};
use crowbar_protocol::launcher::SpellingSnapshot;
use crowbar_spelling::Checker;
use gpui::{
    AppContext, Entity, EntityInputHandler, Focusable, MouseButton, Role, TestAppContext, VisualTestContext, point, px,
    size,
};
use std::{ops::Range, path::PathBuf};

fn install(cx: &mut TestAppContext) -> async_channel::Sender<Option<SpellingSnapshot>> {
    cx.update(|cx| {
        crowbar_ui::spelling::install_for_tests(
            || Checker::for_tests(&["installation", "notes", "the", "review", "writing", "about"]),
            |_| Ok(()),
            cx,
        )
    })
}

fn open(cx: &mut TestAppContext, paths: Vec<PathBuf>) -> (Entity<Editor>, &mut VisualTestContext) {
    cx.update(init);
    let mut handle = None;
    let (_, win) = cx.add_window_view(|w, cx| {
        let editor = cx.new(|cx| Editor::new(paths, w, cx));
        handle = Some(editor.clone());
        Root::new(editor, w, cx)
    });
    win.simulate_resize(size(px(800.), px(600.)));
    win.run_until_parked();
    (handle.unwrap(), win)
}

fn marks(editor: &Entity<Editor>, win: &mut VisualTestContext) -> Vec<Range<usize>> {
    win.run_until_parked();
    win.update(|_, cx| {
        editor
            .read(cx)
            .tab()
            .marks
            .as_ref()
            .map_or_else(Vec::new, |m| m.get_ranges(cx))
    })
}

fn text(editor: &Entity<Editor>, win: &mut VisualTestContext) -> String {
    win.run_until_parked();
    win.update(|_, cx| editor.read(cx).tab().buffer.read(cx).value().to_string())
}

fn offers(win: &mut VisualTestContext, name: &str) -> bool {
    win.run_until_parked();
    crowbar_ui::capture_window_tree(win)
        .unwrap()
        .nodes
        .iter()
        .any(|(_, n)| n.role() == Role::MenuItem && n.label() == Some(name))
}

#[gpui::test]
fn keyboard_corrects_one_occurrence_and_undo_redo_use_the_normal_history(cx: &mut TestAppContext) {
    let _updates = install(cx);
    let (editor, win) = open(cx, vec![]);
    let original = "instalation 📚 instalation";
    let last = original.rfind("instalation").unwrap();
    win.simulate_input(original);
    assert_eq!(marks(&editor, win), [0..11]);
    win.simulate_keystrokes("home end");
    assert_eq!(marks(&editor, win), vec![0..11, last..last + 11]);
    win.simulate_keystrokes("shift-f10");
    assert!(offers(win, "installation"));
    win.simulate_keystrokes("escape");
    assert!(!offers(win, "Ignore"));
    assert_eq!(text(&editor, win), original);
    win.simulate_keystrokes("menu");
    assert!(offers(win, "installation"));
    win.simulate_keystrokes("enter");
    let corrected = "instalation 📚 installation";
    assert_eq!(text(&editor, win), corrected);
    assert_eq!(marks(&editor, win), vec![0..11]);
    win.simulate_keystrokes("ctrl-z");
    assert_eq!(text(&editor, win), original);
    win.simulate_keystrokes("ctrl-shift-z");
    assert_eq!(text(&editor, win), corrected);
}

#[gpui::test]
fn a_pointer_choice_preserves_selection_and_saving_keeps_the_bytes(cx: &mut TestAppContext) {
    let _updates = install(cx);
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("notes.md");
    let original = "# 📚 [instalation](target)\n`instalation`\n\n~~~\nwrongg\n~~~\n";
    std::fs::write(&file, original).unwrap();
    let (editor, win) = open(cx, vec![file.clone()]);
    let start = original.find("instalation").unwrap();
    let word = start..start + 11;
    assert_eq!(marks(&editor, win), vec![word.clone()]);
    win.update(|_, cx| assert!(!editor.read(cx).tab().dirty(cx)));
    win.simulate_keystrokes("ctrl-s");
    win.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
    win.simulate_keystrokes("ctrl-a");
    let buffer = win.update(|_, cx| editor.read(cx).tab().buffer.clone());
    let at = win.update(|_, cx| buffer.read(cx).range_to_bounds(&word).unwrap().center());
    win.simulate_mouse_down(at, MouseButton::Right, Default::default());
    win.simulate_mouse_up(at, MouseButton::Right, Default::default());
    assert!(offers(win, "installation"));
    let scale = win.update(|w, _| w.scale_factor());
    let pick = crowbar_ui::assert_window_tree(win)
        .find(Role::MenuItem, "installation")
        .unwrap()
        .center_logical(scale)
        .unwrap();
    win.simulate_click(pick, Default::default());
    assert_eq!(text(&editor, win), original.replacen("instalation", "installation", 1));
    win.update(|w, cx| {
        assert!(editor.read(cx).tab().dirty(cx));
        assert!(buffer.focus_handle(cx).is_focused(w));
    });
    win.simulate_keystrokes("ctrl-z");
    assert_eq!(text(&editor, win), original);
    win.update(|_, cx| assert_eq!(buffer.read(cx).selected_range(), 0..original.len()));
}

#[gpui::test]
fn ignores_survive_switches_but_never_cross_tabs_or_reopenings(cx: &mut TestAppContext) {
    let _updates = install(cx);
    let (editor, win) = open(cx, vec![]);
    win.simulate_input("instalation instalation");
    win.simulate_keystrokes("menu");
    assert!(offers(win, "installation"));
    win.simulate_keystrokes("down enter");
    assert!(marks(&editor, win).is_empty());
    win.simulate_keystrokes("ctrl-n");
    win.simulate_input("instalation ");
    assert_eq!(marks(&editor, win), [0..11]);
    win.simulate_keystrokes("home menu");
    assert!(offers(win, "Ignore"));
    win.simulate_keystrokes("ctrl-tab");
    assert_eq!(text(&editor, win), "instalation instalation");
    assert!(!offers(win, "Ignore"));
    assert!(marks(&editor, win).is_empty());
    win.simulate_keystrokes("ctrl-w ctrl-enter");
    assert_eq!(text(&editor, win), "instalation ");
    assert_eq!(marks(&editor, win), [0..11]);
    win.simulate_keystrokes("ctrl-n");
    win.simulate_input("instalation ");
    assert_eq!(marks(&editor, win), [0..11]);
}

#[gpui::test]
fn save_as_rechecks_the_name_and_preview_and_prompt_fields_stay_out(cx: &mut TestAppContext) {
    let _updates = install(cx);
    let temp = tempfile::tempdir().unwrap();
    let (editor, win) = open(cx, vec![]);
    let original = "[notes](instalation) instalation ";
    win.simulate_input(original);
    let last = original.rfind("instalation").unwrap();
    let word = last..last + 11;
    assert!(marks(&editor, win).contains(&word));
    for (name, eligible) in [
        ("settings.toml", false),
        ("README", true),
        ("README.rs", false),
        ("note.md", true),
    ] {
        let path = temp.path().join(name);
        win.simulate_keystrokes("ctrl-shift-s");
        assert!(win.did_prompt_for_new_path());
        win.simulate_new_path_selection(|_| Some(path.clone()));
        let visible = marks(&editor, win);
        win.update(|_, cx| {
            let e = editor.read(cx);
            assert_eq!(e.writing.is_some(), eligible);
            assert!(!e.tab().dirty(cx));
        });
        assert_eq!(visible, if eligible { vec![word.clone()] } else { vec![] });
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }
    win.simulate_keystrokes("ctrl-shift-p");
    assert!(marks(&editor, win).is_empty());
    win.simulate_keystrokes("shift-f10");
    assert!(!offers(win, "Ignore"));
    win.simulate_keystrokes("ctrl-shift-p ctrl-h");
    win.simulate_input("instalation");
    win.simulate_keystrokes("menu");
    assert!(!offers(win, "Ignore"));
    win.simulate_keystrokes("escape");
    assert_eq!(marks(&editor, win), vec![word]);
    win.simulate_keystrokes("ctrl-f");
    win.simulate_input("instalation");
    win.simulate_keystrokes("shift-f10");
    assert!(!offers(win, "Ignore"));
    assert_eq!(text(&editor, win), original);
}

#[gpui::test]
fn composition_clears_marks_and_live_settings_retire_menus(cx: &mut TestAppContext) {
    let updates = install(cx);
    let (editor, win) = open(cx, vec![]);
    win.simulate_input("instalation ");
    let buffer = win.update(|_, cx| editor.read(cx).tab().buffer.clone());
    assert_eq!(marks(&editor, win), [0..11]);
    win.update(|w, cx| {
        buffer.update(cx, |input, cx| {
            input.replace_and_mark_text_in_range(None, "n", Some(1..1), w, cx)
        })
    });
    assert!(marks(&editor, win).is_empty());
    win.simulate_keystrokes("menu");
    assert!(!offers(win, "Ignore"));
    win.update(|w, cx| buffer.update(cx, |input, cx| input.replace_text_in_range(None, "文", w, cx)));
    assert!(marks(&editor, win).contains(&(0..11)));
    win.simulate_keystrokes("home menu");
    assert!(offers(win, "installation"));
    let update = |enabled, words: Vec<String>| updates.try_send(Some(SpellingSnapshot { enabled, words })).unwrap();
    update(false, vec![]);
    assert!(marks(&editor, win).is_empty());
    assert!(!offers(win, "Ignore"));
    update(true, vec!["Instalation".into()]);
    assert!(!marks(&editor, win).contains(&(0..11)));
    win.simulate_keystrokes("menu");
    assert!(offers(win, "Remove from Dictionary"));
    update(true, vec![]);
    assert!(marks(&editor, win).contains(&(0..11)));
    assert!(!offers(win, "Remove from Dictionary"));
    assert_eq!(text(&editor, win), "instalation 文");
}
