// SPDX-License-Identifier: MIT

use super::{Composer, ComposerText, IgnoredWords, LINE_HEIGHT, bind};
use crowbar_protocol::launcher::{SpellingEdit, SpellingSnapshot};
use crowbar_spelling::{Checker, Unavailable};
use crowbar_ui::spelling::{SaveError, install_for_tests};
use gpui::{
    Context, Entity, EntityInputHandler, Focusable, MouseButton, Role, TestAppContext, VisualTestContext, Window, div,
    point, prelude::*, px, size,
};
use std::ops::Range;

struct WritingWindow(Entity<Composer>);

impl Render for WritingWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(self.0.clone())
            .children(Composer::context_menu_overlay(&self.0, window, cx))
    }
}

fn vocabulary() -> Result<Checker, Unavailable> {
    Checker::for_tests(&[
        "installation",
        "the",
        "notes",
        "in",
        "please",
        "test",
        "of",
        "a",
        "line",
    ])
}

fn field(cx: &mut TestAppContext) -> (Entity<Composer>, &mut VisualTestContext) {
    cx.update(bind);
    let entity = cx.new(|cx| {
        let mut field = Composer::new("Prompt", 16384, cx);
        field.is_thread_input = true;
        field.check_spelling(IgnoredWords::default(), cx);
        field
    });
    let (_, win) = cx.add_window_view(|window, cx| {
        window.focus(&entity.focus_handle(cx), cx);
        cx.observe(&entity, |_, _, cx| cx.notify()).detach();
        WritingWindow(entity.clone())
    });
    win.simulate_resize(size(px(224.), px(506.)));
    win.run_until_parked();
    (entity, win)
}

fn marks(input: &Entity<Composer>, win: &mut VisualTestContext) -> Vec<Range<usize>> {
    win.run_until_parked();
    input.read_with(win, |input, _| input.writing.marks().collect())
}

fn menu_items(win: &mut VisualTestContext) -> Vec<String> {
    win.run_until_parked();
    crowbar_ui::capture_window_tree(win)
        .unwrap()
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == Role::MenuItem)
        .filter_map(|(_, n)| n.label().map(str::to_string))
        .collect()
}

fn click(win: &mut VisualTestContext, label: &str) {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let bounds = tree
        .nodes
        .iter()
        .find(|(_, n)| n.role() == Role::MenuItem && n.label() == Some(label))
        .and_then(|(_, n)| n.bounds())
        .unwrap();
    let scale = f64::from(win.update(|w, _| w.scale_factor()));
    let center = |a: f64, b: f64| px((a.midpoint(b) / scale) as f32);
    win.simulate_click(
        point(center(bounds.x0, bounds.x1), center(bounds.y0, bounds.y1)),
        Default::default(),
    );
    win.run_until_parked();
}

#[gpui::test]
fn right_click_targets_one_wrapped_occurrence_and_undo_restores_the_selection(cx: &mut TestAppContext) {
    let _updates = cx.update(|cx| install_for_tests(vocabulary, |_| Ok(()), cx));
    let (input, win) = field(cx);
    let original = "instalation the notes in the line 📝instalation❤️!";
    let second = original.rfind("instalation").unwrap();
    input.update(win, |input, cx| {
        input.paste_text(original, cx);
        input.move_to(11, cx);
        input.select_to(0, cx);
    });
    assert_eq!(marks(&input, win), vec![0..11, second..second + 11]);
    let position = input.read_with(win, |input, _| {
        let (row, x) = input.laid.place(second + 4).unwrap();
        assert!(row > 0);
        let bounds = input.laid.bounds.unwrap();
        point(
            bounds.left() + x + px(1.),
            bounds.top() + px((row as f32 + 0.5) * LINE_HEIGHT) - input.scroll_y,
        )
    });
    for correct in [false, true] {
        win.simulate_mouse_down(position, MouseButton::Right, Default::default());
        win.simulate_mouse_up(position, MouseButton::Right, Default::default());
        assert!(menu_items(win).contains(&"installation".into()));
        if correct {
            click(win, "installation");
            assert_eq!(
                input.read_with(win, |input, _| input.text()),
                "instalation the notes in the line 📝installation❤️!"
            );
            win.simulate_keystrokes("ctrl-z");
        } else {
            win.simulate_keystrokes("escape");
        }
        input.read_with(win, |input, _| {
            assert_eq!(input.text(), original);
            assert_eq!(input.state.selected_range(), 0..11);
            assert!(input.state.selection_reversed());
        });
    }
    win.simulate_keystrokes("ctrl-shift-z");
    assert_eq!(marks(&input, win), vec![0..11]);
}

#[gpui::test]
fn completed_prose_is_marked_but_hints_commands_files_and_composition_are_clear(cx: &mut TestAppContext) {
    let _updates = cx.update(|cx| install_for_tests(vocabulary, |_| Ok(()), cx));
    let (input, win) = field(cx);
    input.update(win, |input, cx| input.set_suggestion(Some("instalation".into()), cx));
    assert!(marks(&input, win).is_empty());
    win.simulate_input("instalation");
    assert!(marks(&input, win).is_empty());
    win.simulate_keystrokes("home");
    assert_eq!(marks(&input, win), vec![0..11]);
    win.simulate_keystrokes("end backspace");
    assert!(marks(&input, win).is_empty());
    win.simulate_keystrokes("space");
    assert_eq!(marks(&input, win), vec![0..10]);
    input.update(win, |input, cx| input.set_text("/effort xhigh", cx));
    assert!(marks(&input, win).is_empty());
    let text = "$review the instalation notes in README.md @\"a file.txt\"";
    input.update(win, |input, cx| input.set_text(text, cx));
    assert_eq!(marks(&input, win), vec![12..23]);
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    assert!(tree.nodes.iter().any(|(_, n)| {
        n.role() == Role::MultilineTextInput
            && n.description()
                .is_some_and(|s| s.contains("instalation") && s.contains("Shift+F10"))
    }));
    win.update(|window, cx| {
        input.update(cx, |input, cx| {
            let runs = ComposerText::new(input, window).runs;
            assert_eq!(
                runs.iter().map(|r| r.len).collect::<Vec<_>>(),
                vec![12, 11, text.len() - 23]
            );
            let wave = runs[1].underline.unwrap();
            assert!(wave.wavy);
            assert_eq!(wave.thickness, px(1.));
            input.replace_and_mark_text_in_range(Some(12..23), "mistkae", None, window, cx);
            let runs = ComposerText::new(input, window).runs;
            assert!(runs.iter().any(|r| r.underline.is_some_and(|u| !u.wavy)));
            assert!(!runs.iter().any(|r| r.underline.is_some_and(|u| u.wavy)));
        });
    });
    assert!(marks(&input, win).is_empty());
    win.simulate_keystrokes("shift-f10");
    assert!(!menu_items(win).contains(&"Ignore".into()));
    win.update(|window, cx| input.update(cx, |input, cx| input.unmark_text(window, cx)));
    assert_eq!(marks(&input, win), vec![12..19]);
}

#[gpui::test]
fn a_word_without_guesses_can_be_ignored_learned_and_removed(cx: &mut TestAppContext) {
    let (saved, edits) = async_channel::unbounded();
    let updates = cx.update(|cx| {
        install_for_tests(
            vocabulary,
            move |edit| {
                saved.try_send(edit).unwrap();
                Ok(())
            },
            cx,
        )
    });
    let (input, win) = field(cx);
    input.update(win, |input, cx| input.paste_text("Velorian Velorian", cx));
    win.simulate_keystrokes("menu");
    assert_eq!(menu_items(win)[0], "Ignore");
    win.simulate_keystrokes("enter");
    assert!(marks(&input, win).is_empty());
    assert!(edits.try_recv().is_err());
    input.update(win, |input, cx| input.check_spelling(IgnoredWords::default(), cx));
    assert_eq!(marks(&input, win), vec![0..8, 9..17]);
    win.simulate_keystrokes("shift-f10");
    win.simulate_keystrokes("down enter");
    assert_eq!(edits.try_recv().unwrap(), SpellingEdit::Add("Velorian".into()));
    assert_eq!(marks(&input, win), vec![0..8, 9..17]);
    updates
        .try_send(Some(SpellingSnapshot {
            enabled: true,
            words: vec!["Velorian".into()],
        }))
        .unwrap();
    assert!(marks(&input, win).is_empty());
    win.simulate_keystrokes("menu");
    assert_eq!(menu_items(win)[0], "Remove from Dictionary");
    win.simulate_keystrokes("enter");
    assert_eq!(edits.try_recv().unwrap(), SpellingEdit::Remove("Velorian".into()));
    updates
        .try_send(Some(SpellingSnapshot {
            enabled: true,
            words: vec![],
        }))
        .unwrap();
    assert_eq!(marks(&input, win), vec![0..8, 9..17]);
}

#[gpui::test]
fn changed_text_draft_and_dictionary_retire_checks_menus_and_corrections(cx: &mut TestAppContext) {
    let updates = cx.update(|cx| install_for_tests(vocabulary, |_| Ok(()), cx));
    let (input, win) = field(cx);
    win.update(|w, cx| {
        input.update(cx, |input, cx| {
            input.set_text("instalation", cx);
            input.open_editing(&super::OpenEditing, w, cx);
            input.set_text("installation", cx);
        });
    });
    assert!(marks(&input, win).is_empty());
    assert!(menu_items(win).is_empty());
    input.update(win, |input, cx| input.set_text("instalation", cx));
    win.simulate_keystrokes("shift-f10");
    assert_eq!(menu_items(win)[0], "installation");
    let other = IgnoredWords::default();
    other.ignore("instalation");
    win.update(|w, cx| {
        input.update(cx, |input, cx| {
            input.check_spelling(other, cx);
            super::EditMenu::confirm(input, w, cx);
        });
    });
    assert!(marks(&input, win).is_empty());
    assert_eq!(input.read_with(win, |input, _| input.text()), "instalation");
    input.update(win, |input, cx| input.check_spelling(IgnoredWords::default(), cx));
    win.simulate_keystrokes("menu");
    assert_eq!(menu_items(win)[0], "installation");
    updates
        .try_send(Some(SpellingSnapshot {
            enabled: true,
            words: vec!["instalation".into()],
        }))
        .unwrap();
    assert!(marks(&input, win).is_empty());
    assert!(menu_items(win).is_empty());
    win.update(|w, cx| {
        input.update(cx, |input, cx| {
            input.set_text("mistkae", cx);
            input.open_editing(&super::OpenEditing, w, cx);
            updates
                .try_send(Some(SpellingSnapshot {
                    enabled: false,
                    words: vec![],
                }))
                .unwrap();
        });
    });
    assert!(marks(&input, win).is_empty());
    assert!(menu_items(win).is_empty());
    win.simulate_keystrokes("menu");
    assert!(!menu_items(win).contains(&"Ignore".into()));
    updates
        .try_send(Some(SpellingSnapshot {
            enabled: true,
            words: vec![],
        }))
        .unwrap();
    assert_eq!(marks(&input, win), vec![0..7]);
}

#[gpui::test]
fn a_failed_save_can_be_retried_without_changing_the_draft(cx: &mut TestAppContext) {
    let fail = std::sync::atomic::AtomicBool::new(true);
    let _updates = cx.update(|cx| {
        install_for_tests(
            vocabulary,
            move |_| {
                if fail.swap(false, std::sync::atomic::Ordering::Relaxed) {
                    Err(SaveError::Failed)
                } else {
                    Ok(())
                }
            },
            cx,
        )
    });
    let (input, win) = field(cx);
    input.update(win, |input, cx| input.set_text("Velorian", cx));
    win.simulate_keystrokes("menu");
    win.simulate_keystrokes("down enter");
    win.run_until_parked();
    assert!(
        crowbar_ui::capture_window_tree(win)
            .unwrap()
            .nodes
            .iter()
            .any(|(_, n)| n.role() == Role::Status && n.label() == Some("Could not save the word."))
    );
    win.simulate_keystrokes("enter");
    assert!(menu_items(win).is_empty());
    assert_eq!(input.read_with(win, |input, _| input.text()), "Velorian");
}

#[gpui::test]
fn a_right_click_beyond_prose_and_a_too_long_correction_leave_the_text_intact(cx: &mut TestAppContext) {
    let _updates = cx.update(|cx| install_for_tests(vocabulary, |_| Ok(()), cx));
    let (input, win) = field(cx);
    input.update(win, |input, cx| {
        input.state = crowbar_ui::TextBuffer::new_multiline("", 11);
        input.set_text("instalation", cx);
    });
    win.run_until_parked();
    let position = input.read_with(win, |input, _| {
        let bounds = input.laid.bounds.unwrap();
        point(bounds.right() - px(2.), bounds.center().y)
    });
    win.simulate_mouse_down(position, MouseButton::Right, Default::default());
    win.simulate_mouse_up(position, MouseButton::Right, Default::default());
    let items = menu_items(win);
    assert!(items.contains(&"Select All".into()));
    assert!(!items.contains(&"Ignore".into()));
    win.simulate_keystrokes("escape menu");
    let items = menu_items(win);
    assert!(items.contains(&"Ignore".into()));
    assert!(!items.contains(&"installation".into()));
    assert_eq!(input.read_with(win, |input, _| input.text()), "instalation");
}

#[gpui::test]
fn participation_requires_explicit_opt_in_and_excludes_even_revealed_secrets(cx: &mut TestAppContext) {
    let _updates = cx.update(|cx| install_for_tests(|| panic!("ineligible field checked"), |_| Ok(()), cx));
    for sensitive in [false, true] {
        let input = cx.new(|cx| {
            let mut input = Composer::new("", 128, cx);
            if sensitive {
                input.state = crowbar_ui::TextBuffer::new_masked("", 128);
                input.state.set_masked(false);
                input.check_spelling(IgnoredWords::default(), cx);
            }
            input.set_text("example", cx);
            input.open_at(Some(super::WordAt::Caret(1)), Default::default(), cx);
            input
        });
        cx.run_until_parked();
        input.read_with(cx, |input, _| {
            assert_eq!(input.writing.marks().count(), 0);
            assert!(input.writing.description(&input.state).is_none());
        });
    }
}

#[gpui::test]
fn typing_keeps_unaffected_finished_words_visible_until_the_next_result(cx: &mut TestAppContext) {
    let _updates = cx.update(|cx| install_for_tests(vocabulary, |_| Ok(()), cx));
    let (input, win) = field(cx);
    input.update(win, |input, cx| input.set_text("teh wrold ", cx));
    assert_eq!(marks(&input, win), vec![0..3, 4..9]);
    win.update(|w, cx| {
        input.update(cx, |input, cx| {
            input.replace_text_in_range(None, "a", w, cx);
            assert_eq!(input.writing.marks().collect::<Vec<_>>(), vec![0..3, 4..9]);
            input.replace_text_in_range(Some(0..3), "the", w, cx);
            assert_eq!(input.writing.marks().count(), 0);
        });
    });
    assert_eq!(marks(&input, win), vec![4..9]);
}
