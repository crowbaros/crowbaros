// SPDX-License-Identifier: MIT AND Apache-2.0

use super::*;
use gpui::{
    Context, Entity, Focusable, KeyBinding, Render, TestAppContext, VisualTestContext, Window, actions, div, prelude::*,
};
use std::{cell::RefCell, rc::Rc};

actions!(text_input_test_parent, [ParentEnter, ParentEscape]);

struct Host {
    input: Entity<TextInput>,
    parent_enters: Rc<RefCell<usize>>,
    parent_escapes: Rc<RefCell<usize>>,
    _sub: gpui::Subscription,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let enters = self.parent_enters.clone();
        let escapes = self.parent_escapes.clone();
        div()
            .key_context("TestParent")
            .on_action(move |_: &ParentEnter, _, _| *enters.borrow_mut() += 1)
            .on_action(move |_: &ParentEscape, _, _| *escapes.borrow_mut() += 1)
            .child(self.input.clone())
    }
}

#[gpui::test]
fn text_input_emits_submit_and_cancel_and_honors_parent_key_delegation(cx: &mut TestAppContext) {
    cx.update(|cx| {
        bind_text_input_keys(cx);
        cx.bind_keys([
            KeyBinding::new("enter", ParentEnter, Some("TestParent")),
            KeyBinding::new("escape", ParentEscape, Some("TestParent")),
        ]);
    });

    let events = Rc::new(RefCell::new(Vec::new()));
    let parent_enters = Rc::new(RefCell::new(0usize));
    let parent_escapes = Rc::new(RefCell::new(0usize));

    let enters_ref = parent_enters.clone();
    let escapes_ref = parent_escapes.clone();
    let ev = events.clone();
    let (view, cx): (Entity<Host>, &mut VisualTestContext) = cx.add_window_view(|_, cx| {
        let input = cx.new(|cx| TextInput::new("Search…", 64, cx));
        let sub = cx.subscribe(&input, move |_, _, event: &TextInputEvent, _| {
            ev.borrow_mut().push(*event);
        });
        Host {
            input,
            parent_enters: enters_ref,
            parent_escapes: escapes_ref,
            _sub: sub,
        }
    });

    cx.update(|window, cx| {
        let handle = view.read(cx).input.focus_handle(cx);
        window.focus(&handle, cx);
    });
    cx.run_until_parked();

    cx.simulate_keystrokes("enter escape");
    cx.run_until_parked();
    assert_eq!(*events.borrow(), vec![TextInputEvent::Submit, TextInputEvent::Cancel]);
    assert_eq!(*parent_enters.borrow(), 0);
    assert_eq!(*parent_escapes.borrow(), 0);
}

#[gpui::test]
fn bare_text_input_without_submit_cancel_lets_parent_handle_enter_and_escape(cx: &mut TestAppContext) {
    cx.update(|cx| {
        bind_text_input_keys(cx);
        cx.bind_keys([
            KeyBinding::new("enter", ParentEnter, Some("TestParent")),
            KeyBinding::new("escape", ParentEscape, Some("TestParent")),
        ]);
    });

    let events = Rc::new(RefCell::new(Vec::new()));
    let parent_enters = Rc::new(RefCell::new(0usize));
    let parent_escapes = Rc::new(RefCell::new(0usize));

    let enters_ref = parent_enters.clone();
    let escapes_ref = parent_escapes.clone();
    let ev = events.clone();
    let (view, cx): (Entity<Host>, &mut VisualTestContext) = cx.add_window_view(|_, cx| {
        let input = cx.new(|cx| {
            TextInput::new("Search…", 64, cx)
                .with_style(TextInputStyle::Bare)
                .with_submit_cancel_keys(false)
        });
        let sub = cx.subscribe(&input, move |_, _, event: &TextInputEvent, _| {
            ev.borrow_mut().push(*event);
        });
        Host {
            input,
            parent_enters: enters_ref,
            parent_escapes: escapes_ref,
            _sub: sub,
        }
    });

    cx.update(|window, cx| {
        let input = view.read(cx).input.clone();
        input.update(cx, |i, cx| {
            i.set_placeholder("Filter…", cx);
            i.set_text_selected("report.pdf", 0..6, cx);
        });
        let handle = input.focus_handle(cx);
        window.focus(&handle, cx);
    });
    cx.run_until_parked();

    cx.simulate_keystrokes("backspace enter escape");
    cx.run_until_parked();

    let text = cx.read(|cx| view.read(cx).input.read(cx).text().to_string());
    assert_eq!(text, ".pdf");
    assert_eq!(*parent_enters.borrow(), 1);
    assert_eq!(*parent_escapes.borrow(), 1);
    assert!(
        !events
            .borrow()
            .iter()
            .any(|e| matches!(e, TextInputEvent::Submit | TextInputEvent::Cancel))
    );
}

#[gpui::test]
fn text_input_ime_range_methods_follow_shared_utf16_rules_and_masking_policy(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;

    let (input, cx): (Entity<TextInput>, &mut VisualTestContext) =
        cx.add_window_view(|_, cx| TextInput::new("", 64, cx));

    let cases = [
        ("hello world", 0..5, "hello", 0..5),
        ("a🦀b🦀c", 1..4, "🦀b", 1..4),
        ("a🦀b🦀c", 2..4, "b", 3..4),
        ("a🦀b🦀c", 0..2, "a🦀", 0..3),
        ("a🦀b🦀c", 3..5, "b🦀", 3..6),
        ("a🦀b", 0..99, "a🦀b", 0..4),
        ("hello", 2..2, "", 2..2),
        ("", 0..5, "", 0..0),
    ];

    cx.update(|window, cx| {
        input.update(cx, |ti, cx| {
            for (text, req, expected_text, expected_actual) in cases {
                ti.set_text(text, cx);
                let mut actual = None;
                let got = ti.text_for_range(req.clone(), &mut actual, window, cx);
                assert_eq!(got.as_deref(), Some(expected_text), "text={text:?} req={req:?}");
                assert_eq!(actual, Some(expected_actual), "text={text:?} req={req:?}");
            }

            ti.set_text_selected("a🦀b", 1..5, cx);
            let sel = ti.selected_text_range(false, window, cx).unwrap();
            assert_eq!((sel.range, sel.reversed), (1..3, false));
            assert_eq!(ti.marked_text_range(window, cx), None);
            ti.replace_and_mark_text_in_range(Some(1..3), "🦀x", Some(0..3), window, cx);
            assert_eq!(ti.marked_text_range(window, cx), Some(1..4));

            ti.set_masked(true, cx);
            let mut actual = None;
            assert_eq!(ti.text_for_range(0..4, &mut actual, window, cx), None);
            assert_eq!(actual, None);
        });
    });
}

#[gpui::test]
fn spelling_is_absent_from_ordinary_disabled_and_ever_masked_fields(cx: &mut TestAppContext) {
    let _updates = cx.update(|cx| {
        crate::spelling::install_for_tests(
            || panic!("ineligible field requested a dictionary"),
            |_| panic!("unexpected save"),
            cx,
        )
    });
    cx.update(bind_text_input_keys);
    let (input, win) = cx.add_window_view(|_, cx| TextInput::new("Search", 128, cx));
    win.update(|window, cx| window.focus(&input.focus_handle(cx), cx));
    for mode in ["plain", "disabled", "masked", "revealed"] {
        input.update(win, |input, cx| {
            input.set_disabled(mode == "disabled");
            input.set_masked(mode == "masked", cx);
            input.set_text("instalation", cx);
            if mode != "plain" {
                input.begin_writing(cx);
            }
        });
        win.run_until_parked();
        win.simulate_keystrokes("menu shift-f10");
        input.read_with(win, |input, _| {
            assert!(input.writing.is_none(), "{mode}");
            assert!(!input.has_edit_menu());
        });
    }
}

#[gpui::test]
fn spelling_in_a_scrolled_line_preserves_selection_and_tracks_dictionary_changes(cx: &mut TestAppContext) {
    use crowbar_protocol::launcher::SpellingSnapshot;
    use gpui::{MouseButton, point, size};
    let updates = cx.update(|cx| {
        crate::spelling::install_for_tests(
            || crowbar_spelling::Checker::for_tests(&["installation", "notes"]),
            |_| Ok(()),
            cx,
        )
    });
    cx.update(bind_text_input_keys);
    let original = "instalation notes notes notes notes 📚instalation";
    let last = original.rfind("instalation").unwrap();
    let (input, win) = cx.add_window_view(|_, cx| TextInput::new("Title", 128, cx));
    win.simulate_resize(size(px(180.), px(175.)));
    win.update(|window, cx| {
        window.focus(&input.focus_handle(cx), cx);
        input.update(cx, |input, cx| {
            input.set_text_selected(original, 0..original.len(), cx);
            input.begin_writing(cx);
        });
    });
    win.run_until_parked();
    let marks = |win: &mut VisualTestContext| {
        win.run_until_parked();
        input.read_with(win, |input, _| {
            input.writing.as_ref().unwrap().marks().collect::<Vec<_>>()
        })
    };
    assert_eq!(marks(win), vec![0..11, last..original.len()]);
    let pos = input.read_with(win, |input, _| {
        let bounds = input.last_bounds.unwrap();
        assert!(input.scroll_x > px(0.));
        let x = input.last_layout.as_ref().unwrap().x_for_index(last + 3);
        point(bounds.left() + x - input.scroll_x, bounds.center().y)
    });
    for key in ["escape", "enter", "space"] {
        win.simulate_mouse_down(pos, MouseButton::Right, Default::default());
        win.simulate_mouse_up(pos, MouseButton::Right, Default::default());
        win.run_until_parked();
        assert!(input.read_with(win, |input, _| input.has_edit_menu()));
        win.simulate_keystrokes(key);
        if key != "escape" {
            assert_eq!(
                input.read_with(win, |input, _| input.text().to_owned()),
                format!("{}installation", &original[..last])
            );
            win.simulate_keystrokes("ctrl-z");
        }
        input.read_with(win, |input, _| {
            assert_eq!(input.text(), original);
            assert_eq!(input.state.selected_range(), 0..original.len());
        });
    }
    win.simulate_keystrokes("ctrl-shift-z shift-f10");
    assert_eq!(marks(win), std::slice::from_ref(&(0..11)));
    for (enabled, words, expected) in [
        (true, vec!["instalation".into()], 0),
        (false, vec![], 0),
        (true, vec![], 1),
    ] {
        updates.try_send(Some(SpellingSnapshot { enabled, words })).unwrap();
        assert_eq!(marks(win).len(), expected);
        assert!(!input.read_with(win, |input, _| input.has_edit_menu()));
    }
    input.update(win, |input, cx| {
        input.end_writing(cx);
        input.begin_writing(cx);
    });
    win.simulate_keystrokes("ctrl-z");
    assert_eq!(marks(win).len(), 1);
}

#[gpui::test]
fn a_late_spelling_save_cannot_reopen_a_finished_edit(cx: &mut TestAppContext) {
    let (saved, edits) = async_channel::bounded(1);
    let _updates = cx.update(|cx| {
        crate::spelling::install_for_tests(
            || crowbar_spelling::Checker::for_tests(&["notes"]),
            move |word| {
                saved.try_send(word).unwrap();
                Ok(())
            },
            cx,
        )
    });
    cx.update(bind_text_input_keys);
    let (input, win) = cx.add_window_view(|_, cx| TextInput::new("Title", 128, cx));
    win.update(|w, cx| {
        w.focus(&input.focus_handle(cx), cx);
        input.update(cx, |input, cx| {
            input.set_text("Velorian", cx);
            input.begin_writing(cx);
        });
    });
    win.run_until_parked();
    win.simulate_keystrokes("menu");
    win.simulate_keystrokes("down");
    win.update(|w, cx| {
        input.update(cx, |input, cx| {
            EditMenu::confirm(input, w, cx);
            input.end_writing(cx);
        });
    });
    win.run_until_parked();
    assert!(edits.try_recv().is_ok());
    assert!(input.read_with(win, |input, _| input.writing.is_none()));
}

#[gpui::test]
fn clipboard_shortcuts_and_spelling_choices_never_submit_or_leave_a_stale_menu(cx: &mut TestAppContext) {
    let _updates = cx.update(|cx| {
        let updates = crate::spelling::install_for_tests(
            || crowbar_spelling::Checker::for_tests(&["installation"]),
            |_| Ok(()),
            cx,
        );
        let _menu = EditMenu::new(
            Default::default(),
            crate::spelling::Editing::for_buffer(&TextBuffer::new("", 32), false),
            cx,
        );
        bind_text_input_keys(cx);
        updates
    });
    let (input, win) = cx.add_window_view(|_, cx| TextInput::new("Title", 128, cx));
    win.update(|w, cx| {
        w.focus(&input.focus_handle(cx), cx);
        input.update(cx, |i, cx| {
            i.set_text("instalation", cx);
            i.begin_writing(cx);
        });
    });
    win.run_until_parked();
    for key in ["ctrl-x", "ctrl-v", "ctrl-c", "tab", "shift-tab", "escape", "enter"] {
        if key == "ctrl-c" {
            win.simulate_keystrokes("ctrl-a");
        }
        win.simulate_keystrokes("menu");
        assert!(input.read_with(win, |i, _| i.has_edit_menu()));
        win.simulate_keystrokes(key);
        assert!(!input.read_with(win, |i, _| i.has_edit_menu()), "{key}");
    }
    assert_eq!(input.read_with(win, |i, _| i.text().to_owned()), "installation");
}
