// SPDX-License-Identifier: MIT

use crate::{Editor, Root, init};
use crowbar_protocol::launcher::SpellingSnapshot;
use crowbar_spelling::Checker;
use crowbar_ui::spelling::{EditAction, MenuHost};
use gpui::{
    AppContext, Entity, EntityInputHandler, Focusable, MouseButton, Role, TestAppContext, VisualTestContext, point, px,
    size,
};
use gpui_component::RopeExt;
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

fn assert_first_word_marked(editor: &Entity<Editor>, win: &mut VisualTestContext) {
    assert!(matches!(marks(editor, win).as_slice(), [word] if word == &(0..11)));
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
    assert_first_word_marked(&editor, win);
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
    assert_first_word_marked(&editor, win);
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
    assert!(offers(win, "Ask Agent"));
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
    assert_first_word_marked(&editor, win);
    win.simulate_keystrokes("home menu");
    assert!(offers(win, "Ignore"));
    win.simulate_keystrokes("ctrl-tab");
    assert_eq!(text(&editor, win), "instalation instalation");
    assert!(!offers(win, "Ignore"));
    assert!(marks(&editor, win).is_empty());
    win.simulate_keystrokes("ctrl-w ctrl-enter");
    assert_eq!(text(&editor, win), "instalation ");
    assert_first_word_marked(&editor, win);
    win.simulate_keystrokes("ctrl-n");
    win.simulate_input("instalation ");
    assert_first_word_marked(&editor, win);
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
            assert_eq!(e.writing.as_ref().is_some_and(|w| w.worker.is_some()), eligible);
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
    assert_first_word_marked(&editor, win);
    win.update(|w, cx| {
        buffer.update(cx, |input, cx| {
            input.replace_and_mark_text_in_range(None, "n", Some(1..1), w, cx);
        });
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

#[gpui::test]
fn scrolling_repaints_only_visible_words_and_respects_a_fence_above_the_view(cx: &mut TestAppContext) {
    let _updates = install(cx);
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("notes.md");
    let row = "instalation 📚\n";
    let original = format!("{}~~~\n{}~~~\n{}", row.repeat(50), row.repeat(300), row.repeat(200));
    std::fs::write(&file, &original).unwrap();
    let (editor, win) = open(cx, vec![file]);
    let buffer = win.update(|_, cx| editor.read(cx).tab().buffer.clone());
    for (offset, in_code) in [(0., false), (-3000., true), (-30000., false)] {
        win.update(|_, cx| {
            buffer.update(cx, |state, cx| state.set_scroll_offset(point(px(0.), px(offset)), cx));
        });
        let visible = marks(&editor, win);
        win.update(|_, cx| {
            let state = buffer.read(cx);
            let view = state.visible_row_range().unwrap();
            assert_eq!((51..351).contains(&view.start), in_code);
            let expected: Vec<_> = view
                .filter(|&i| !(50..352).contains(&i) && i < 552)
                .map(|i| state.text().line_start_offset(i))
                .map(|start| start..start + 11)
                .collect();
            assert_eq!(visible, expected);
        });
    }
    assert_eq!(text(&editor, win), original);
}

#[gpui::test]
fn ignore_while_another_batch_owns_the_scan_rechecks_the_cached_view(cx: &mut TestAppContext) {
    let _updates = install(cx);
    let (editor, win) = open(cx, vec![]);
    win.simulate_input("instalation ");
    assert_first_word_marked(&editor, win);
    win.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let writing = e.writing.as_mut().unwrap();
            writing.schedule(cx);
            assert!(writing.task.is_some());
            writing.ignored.ignore("instalation");
            e.apply_edit(EditAction::Ignore, w, cx);
        });
    });
    assert!(marks(&editor, win).is_empty());
    assert_eq!(text(&editor, win), "instalation ");
}

#[gpui::test]
fn queued_pastes_and_deletions_use_their_own_snapshots(cx: &mut TestAppContext) {
    let _updates = install(cx);
    let (editor, win) = open(cx, vec![]);
    let buffer = win.update(|_, cx| editor.read(cx).tab().buffer.clone());
    let paste = "instalation 📚\n".repeat(530);
    win.update(|w, cx| {
        buffer.update(cx, |input, cx| {
            input.replace_text_in_range(None, &paste, w, cx);
            input.replace_text_in_range(Some(0..paste.encode_utf16().count()), "notes", w, cx);
            input.replace_text_in_range(Some(0..0), "instalation ", w, cx);
        });
    });
    assert_eq!(text(&editor, win), "instalation notes");
    assert_first_word_marked(&editor, win);
}

#[gpui::test]
fn changing_and_closing_tabs_cancels_their_pending_checks_and_lookups(cx: &mut TestAppContext) {
    let _updates = install(cx);
    let (editor, win) = open(cx, vec![]);
    win.simulate_input("instalation ");
    win.simulate_keystrokes("home");
    assert_first_word_marked(&editor, win);
    win.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.open_document_menu(w, cx);
            assert!(e.writing.as_ref().unwrap().menu.is_some());
            e.add(None, "instalation\n".repeat(1000), w, cx);
            assert!(e.writing.as_ref().unwrap().task.is_some());
            e.remove(w, cx);
            e.add(None, "the notes".into(), w, cx);
        });
    });
    assert!(marks(&editor, win).is_empty());
    assert!(!offers(win, "Ignore"));
    assert_eq!(text(&editor, win), "the notes");
    win.simulate_keystrokes("ctrl-tab");
    assert_first_word_marked(&editor, win);
    assert!(!offers(win, "Ignore"));
}

#[gpui::test]
fn clipboard_shortcuts_dismiss_the_menu_even_when_they_leave_text_intact(cx: &mut TestAppContext) {
    let _updates = install(cx);
    let (editor, win) = open(cx, vec![]);
    win.simulate_input("instalation");
    win.simulate_keystrokes("ctrl-a menu");
    assert!(offers(win, "Copy"));
    win.simulate_keystrokes("ctrl-c");
    assert!(!offers(win, "Copy"));
    win.simulate_keystrokes("end menu");
    assert!(offers(win, "Paste"));
    win.simulate_keystrokes("ctrl-v");
    assert_eq!(text(&editor, win), "instalationinstalation");
    assert!(!offers(win, "Paste"));
}

#[gpui::test]
fn confirming_before_the_visible_words_arrive_cannot_cut_the_selection(cx: &mut TestAppContext) {
    let _updates = install(cx);
    let (editor, win) = open(cx, vec![]);
    win.simulate_input("instalation");
    win.simulate_keystrokes("ctrl-a");
    win.update(|w, cx| {
        editor.update(cx, |e, cx| {
            e.start_spelling(cx);
            e.open_document_menu(w, cx);
            assert!(e.edit_menu().is_some());
            super::EditMenu::confirm(e, w, cx);
        });
    });
    assert_eq!(text(&editor, win), "instalation");
    assert!(offers(win, "installation"));
    win.simulate_keystrokes("enter");
    assert_eq!(text(&editor, win), "installation");
}

#[gpui::test]
fn typing_keeps_finished_lines_marked_while_the_changed_line_is_pending(cx: &mut TestAppContext) {
    let _updates = install(cx);
    let (editor, win) = open(cx, vec![]);
    let buffer = win.update(|_, cx| editor.read(cx).tab().buffer.clone());
    win.update(|w, cx| {
        buffer.update(cx, |s, cx| {
            s.replace_text_in_range(None, "instalation\ninstalation", w, cx);
        });
    });
    assert_eq!(marks(&editor, win), [0..11, 12..23]);
    win.update(|w, cx| {
        buffer.update(cx, |s, cx| s.replace_text_in_range(None, "x", w, cx));
    });
    win.update(|_, cx| {
        let ranges = editor.read(cx).tab().marks.as_ref().unwrap().get_ranges(cx);
        assert!(matches!(ranges.as_slice(), [word] if word == &(0..11)));
    });
    assert_first_word_marked(&editor, win);
    win.simulate_keystrokes("home");
    assert_eq!(marks(&editor, win), [0..11, 12..24]);
}

#[gpui::test]
fn save_starts_with_a_check_outstanding_and_preserves_crlf_and_unicode(cx: &mut TestAppContext) {
    let _updates = install(cx);
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("notes.txt");
    let original = "📚 instalation\r\nnotes\r\n".repeat(320);
    std::fs::write(&file, &original).unwrap();
    let (editor, win) = open(cx, vec![file.clone()]);
    assert_eq!(text(&editor, win), original);
    win.update(|w, cx| {
        editor.update(cx, |e, cx| {
            let target = crate::FileTarget::inspect(&file).unwrap();
            e.start_spelling(cx);
            assert!(e.writing.as_ref().unwrap().task.is_some());
            e.write(target, w, cx);
            assert!(matches!(e.working, Some(crate::FileWork::Writing)));
            assert!(e.writing.as_ref().unwrap().task.is_some());
        });
    });
    let visible = marks(&editor, win);
    assert!(!visible.is_empty());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
    win.update(|_, cx| {
        let e = editor.read(cx);
        assert!(e.working.is_none() && !e.tab().dirty(cx));
    });
}

#[gpui::test]
fn idle_tabs_reuse_the_worker_until_the_buffer_or_dictionary_changes(cx: &mut TestAppContext) {
    let updates = install(cx);
    let (editor, win) = open(cx, vec![]);
    win.simulate_input("instalation ");
    assert_first_word_marked(&editor, win);
    let worker = |win: &mut VisualTestContext| {
        win.update(|_, cx| editor.read(cx).writing.as_ref().unwrap().worker.clone().unwrap())
    };
    let first = worker(win);
    win.simulate_keystrokes("ctrl-n ctrl-tab");
    assert_first_word_marked(&editor, win);
    assert!(first.same(&worker(win)));
    win.simulate_keystrokes("ctrl-tab");
    win.update(|w, cx| {
        let other = editor.read(cx).tabs[0].buffer.clone();
        other.update(cx, |input, cx| input.set_value("notes", w, cx));
    });
    win.simulate_keystrokes("ctrl-tab");
    assert!(marks(&editor, win).is_empty());
    assert_eq!(text(&editor, win), "notes");
    let second = worker(win);
    assert!(!first.same(&second));
    win.simulate_keystrokes("ctrl-tab");
    updates
        .try_send(Some(SpellingSnapshot {
            enabled: false,
            words: vec![],
        }))
        .unwrap();
    win.run_until_parked();
    win.update(|_, cx| assert!(editor.read(cx).tabs.iter().all(|tab| tab.idle.is_none())));
    assert!(!second.current());
    updates
        .try_send(Some(SpellingSnapshot {
            enabled: true,
            words: vec![],
        }))
        .unwrap();
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-tab");
    assert!(!second.same(&worker(win)));
}

#[gpui::test]
#[ignore = "peer for the spelling desktop check"]
fn desktop(cx: &mut TestAppContext) {
    use crate::spelling::{change, subscribe};
    use crowbar_actions::spelling::SpellingPaths;
    use crowbar_ui::spelling::desktop::{Desktop, Stage, Updates};

    let (stage, mut desktop) = Desktop::connect().unwrap();
    let paths = SpellingPaths::for_user().unwrap();
    let (seen, changes) = std::sync::mpsc::channel();
    let _watch = subscribe(paths.clone(), move |snapshot| seen.send(snapshot).is_ok()).unwrap();
    let updates = cx.update(|cx| Updates::install(changes, move |edit| change(&paths, edit), cx));
    updates
        .deliver(true, if stage == Stage::Remove { &["Omarchy"] } else { &[] })
        .unwrap();
    cx.run_until_parked();
    let (editor, win) = open(cx, vec![]);
    match stage {
        Stage::Add => {
            win.simulate_input("instalation Omachry");
            assert_first_word_marked(&editor, win);
            let file = std::env::current_dir().unwrap().join("draft.md");
            win.simulate_keystrokes("ctrl-s");
            win.simulate_new_path_selection(|_| Some(file.clone()));
            win.run_until_parked();
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "instalation Omachry");
            win.simulate_keystrokes("menu");
            assert!(offers(win, "Ignore"));
            assert!(!offers(win, "Omarchy"));
            desktop.meet("retry").unwrap();
            updates.deliver(true, &["Omarchy"]).unwrap();
            assert!(!offers(win, "Ignore"));
            assert_eq!(marks(&editor, win), [0..11, 12..19]);
            win.simulate_keystrokes("shift-f10");
            assert!(offers(win, "Omarchy"));
            win.simulate_keystrokes("enter");
            assert_eq!(text(&editor, win), "instalation Omarchy");
            win.simulate_keystrokes("ctrl-z");
            assert_eq!(text(&editor, win), "instalation Omachry");
            win.simulate_keystrokes("ctrl-shift-z");
            assert_eq!(text(&editor, win), "instalation Omarchy");
        }
        Stage::Remove => {
            win.simulate_input("Omarchy");
            win.simulate_keystrokes("menu");
            assert!(offers(win, "Remove from Dictionary"));
            desktop.meet("remove").unwrap();
            win.simulate_keystrokes("enter");
            win.run_until_parked();
            updates.deliver(true, &[]).unwrap();
            assert!(!marks(&editor, win).is_empty());
            win.simulate_keystrokes("ctrl-a");
            win.simulate_input("Omachry");
            win.simulate_keystrokes("menu");
            assert!(offers(win, "Ignore"));
            assert!(!offers(win, "Omarchy"));
            win.simulate_keystrokes("escape ctrl-a");
            let paste = "instalation 📚\n".repeat(5100);
            let buffer = win.update(|_, cx| editor.read(cx).tab().buffer.clone());
            win.update(|w, cx| {
                buffer.update(cx, |input, cx| input.replace_text_in_range(None, &paste, w, cx));
            });
            win.update(|_, cx| {
                let writing = editor.read(cx).writing.as_ref().unwrap();
                assert!(writing.task.as_ref().is_some_and(|task| !task.is_ready()));
            });
            let previous = win.update(|_, cx| crowbar_ui::spelling::Dictionary::current(cx).unwrap());
            desktop.meet("paste").unwrap();
            updates.deliver(false, &[]).unwrap();
            assert!(marks(&editor, win).is_empty());
            assert_eq!(text(&editor, win), paste);
            assert!(!previous.is_current());
            desktop.meet("disabled").unwrap();
            updates.deliver(true, &[]).unwrap();
            assert!(!marks(&editor, win).is_empty());
            assert_eq!(text(&editor, win), paste);
        }
        Stage::Recover => {
            let file = std::env::current_dir().unwrap().join("article.txt");
            win.simulate_input("instalation ");
            assert!(marks(&editor, win).is_empty());
            Desktop::assert_quiet(win);
            win.simulate_keystrokes("ctrl-s");
            win.simulate_new_path_selection(|_| Some(file.clone()));
            win.run_until_parked();
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "instalation ");
            desktop.meet("corrupt").unwrap();
            win.simulate_input("Omarchy ");
            assert!(marks(&editor, win).is_empty());
            Desktop::assert_quiet(win);
            win.simulate_keystrokes("ctrl-s");
            win.run_until_parked();
            let saved = "instalation Omarchy ";
            assert_eq!(std::fs::read_to_string(&file).unwrap(), saved);
            desktop.meet("repair").unwrap();
            win.simulate_input("the ");
            assert_eq!(marks(&editor, win), [0..11, 12..19]);
            assert_eq!(text(&editor, win), format!("{saved}the "));
            assert_eq!(std::fs::read_to_string(&file).unwrap(), saved);
        }
    }
}
