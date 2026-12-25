// SPDX-License-Identifier: MIT AND Apache-2.0

use super::*;
use gpui::{
    Context, Entity, Focusable, KeyBinding, Render, TestAppContext, VisualTestContext, Window, actions, div,
    prelude::*, px,
};
use proptest::prelude::*;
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
        assert!(input.scroll.x > px(0.));
        let x = input.last_layout.as_ref().unwrap().position(last + 3).x;
        point(bounds.left() + x - input.scroll.x, bounds.center().y)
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

struct Narrow(Entity<TextInput>);

impl Render for Narrow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(200.))
            .text_size(px(14.))
            .line_height(px(20.))
            .child(self.0.clone())
    }
}

fn wrapped<'a>(text: &str, cx: &'a mut TestAppContext) -> (Entity<TextInput>, &'a mut VisualTestContext) {
    cx.update(bind_text_input_keys);
    let (view, win) = cx.add_window_view(|_, cx| {
        let hint = "Describe a wallpaper, such as a misty coast at sunrise";
        Narrow(cx.new(|cx| {
            TextInput::new(hint, 512, cx)
                .with_style(TextInputStyle::Bare)
                .with_wrapping(3)
        }))
    });
    let input = view.read_with(win, |view, _| view.0.clone());
    win.update(|window, cx| {
        window.focus(&input.focus_handle(cx), cx);
        input.update(cx, |input, cx| input.set_text(text, cx));
    });
    win.run_until_parked();
    (input, win)
}

const LONG: &str =
    "Dunes at night with a caravan of camels, a sea of stars above them, and one fire far away in the dark";

#[gpui::test]
fn a_wrapping_field_grows_to_its_most_rows_and_then_follows_the_caret(cx: &mut TestAppContext) {
    let (input, win) = wrapped("", cx);
    let height = |win: &mut VisualTestContext| {
        win.run_until_parked();
        input.read_with(win, |input, _| {
            let rows = input.last_layout.as_ref().unwrap().count();
            (input.last_bounds.unwrap().size.height / px(20.), rows)
        })
    };
    assert_eq!(height(win), (1., 1), "a hint stays on one row");
    win.simulate_input("Dunes");
    assert_eq!(height(win), (1., 1));
    for _ in 0..12 {
        win.simulate_input(" and more dunes");
        let (shown, rows) = height(win);
        assert_eq!(shown, rows.min(3) as f32);
        input.read_with(win, |input, _| {
            let caret = input.last_layout.as_ref().unwrap().position(input.text().len());
            let from_top = caret.y - input.scroll.y;
            assert!((px(0.)..=px(20.) * (shown - 1.)).contains(&from_top));
            assert_eq!(input.scroll.x, px(0.));
        });
    }
    win.simulate_keystrokes("home");
    win.run_until_parked();
    assert_eq!(input.read_with(win, |input, _| input.scroll.y), px(0.));
}

#[gpui::test]
fn every_place_in_a_wrapped_text_is_reached_by_pointer_and_by_keyboard(cx: &mut TestAppContext) {
    let (input, win) = wrapped(LONG, cx);
    input.read_with(win, |input, _| {
        let rows = input.last_layout.as_ref().unwrap();
        assert!(rows.count() > 3);
        for index in 0..=LONG.len() {
            let at = rows.position(index);
            assert_eq!(rows.closest(at + point(px(0.), px(5.))), index, "{index}");
        }
        for row in 0..rows.count() {
            let beyond = rows.closest(point(px(5000.), px(20.) * row as f32));
            assert_eq!(rows.position(beyond).y, px(20.) * row as f32, "row {row}");
        }
        let covered: Vec<_> = rows.covered(0, LONG.len()).collect();
        assert_eq!(covered.len(), rows.count());
        assert!(covered.iter().all(|(_, left, _)| *left == px(0.)));
    });
    let caret = |win: &mut VisualTestContext| {
        win.run_until_parked();
        input.read_with(win, |input, _| input.state.cursor_offset())
    };
    win.simulate_keystrokes("home");
    let mut last = caret(win);
    let rows = input.read_with(win, |input, _| input.last_layout.as_ref().unwrap().count());
    for _ in 1..rows {
        win.simulate_keystrokes("down");
        assert!(caret(win) > last);
        last = caret(win);
    }
    assert!(last < LONG.len());
    win.simulate_keystrokes("down");
    assert_eq!(caret(win), LONG.len());
    win.simulate_keystrokes("shift-up");
    let selected = input.read_with(win, |input, _| input.state.selected_range());
    assert!(!selected.is_empty() && selected.end == LONG.len());
    for _ in 0..rows {
        win.simulate_keystrokes("up");
    }
    assert_eq!(caret(win), 0);
}

#[gpui::test]
fn a_hint_that_does_not_fit_ends_in_an_ellipsis(cx: &mut TestAppContext) {
    let (input, win) = wrapped("", cx);
    let shown = |input: &TextInput| input.last_layout.as_ref().unwrap().text();
    let hint = input.read_with(win, |input, _| shown(input));
    assert!(hint.ends_with('…') && hint.len() < 50, "{hint}");
    input.update(win, |input, cx| input.set_placeholder("Dunes", cx));
    win.run_until_parked();
    assert_eq!(input.read_with(win, |input, _| shown(input)), "Dunes");
}

#[derive(Clone, Debug)]
enum Step {
    Press(&'static str),
    Select(prop::sample::Index, prop::sample::Index),
    Compose(prop::sample::Index, prop::sample::Index),
    Type(&'static str),
}

fn any_step() -> impl Strategy<Value = Step> {
    let keys = [
        "home",
        "end",
        "left",
        "right",
        "shift-left",
        "shift-right",
        "up",
        "down",
        "shift-up",
        "ctrl-a",
        "backspace",
    ];
    let place = any::<prop::sample::Index>;
    prop_oneof![
        3 => prop::sample::select(keys.to_vec()).prop_map(Step::Press),
        2 => (place(), place()).prop_map(|(from, to)| Step::Select(from, to)),
        2 => (place(), place()).prop_map(|(from, to)| Step::Compose(from, to)),
        1 => prop::sample::select(vec!["x", " ", "🦀", "mountainside "]).prop_map(Step::Type),
    ]
}

#[derive(Clone, Debug)]
struct Case {
    text: String,
    width: f32,
    size: f32,
    rows: Option<usize>,
    masked: bool,
    focused: bool,
    steps: Vec<Step>,
}

fn any_case() -> impl Strategy<Value = Case> {
    let words = prop::sample::select(vec!["a", "wide", "🦀", "é", "mountainside", "  ", "of", "0.5"]);
    let text = prop::collection::vec(words, 0..40).prop_map(|words| words.join(" "));
    let rows = prop_oneof![Just(None), (1_usize..5).prop_map(Some)];
    let steps = prop::collection::vec(any_step(), 1..8);
    let size = prop::sample::select(vec![13., 20.]);
    let focused = prop::bool::weighted(0.8);
    let fields = (text, 40_f32..420., size, rows, any::<bool>(), focused, steps);
    fields.prop_map(|(text, width, size, rows, masked, focused, steps)| Case {
        text,
        width,
        size,
        masked: masked && rows.is_none(),
        rows,
        focused,
        steps,
    })
}

struct Field(Entity<TextInput>, f32);

impl Render for Field {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(self.1)).child(self.0.clone())
    }
}

type Area = gpui::Bounds<Pixels>;

fn visible(pieces: impl IntoIterator<Item = Area>, field: Area) -> Vec<Area> {
    let seen = pieces.into_iter().map(|piece| piece.intersect(&field));
    seen.filter(|piece| piece.size.width > px(0.) && piece.size.height > px(0.))
        .collect()
}

fn beside(shown: Pixels, expected: Pixels) -> bool {
    (shown - expected).abs() <= px(1.)
}

fn along(shown: &[Area], expected: &[Area], what: &str) {
    let sliver = |piece: &Area| piece.size.width <= px(2.);
    let mut missing = expected.to_vec();
    for shown in shown {
        let same = |expected: &Area| {
            beside(shown.left(), expected.left())
                && beside(shown.right(), expected.right())
                && expected.top() - px(1.) <= shown.top()
                && shown.bottom() <= expected.bottom() + px(1.)
        };
        match missing.iter().position(same) {
            Some(index) => drop(missing.remove(index)),
            None => assert!(sliver(shown), "{what}: {shown:?} is not one of {expected:?}"),
        }
    }
    assert!(
        missing.iter().all(sliver),
        "{what}: {missing:?} is missing from {shown:?}"
    );
}

fn follows_its_characters(case: &Case, cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let palette = UiPalette::default();
    let (view, win) = cx.add_window_view(|_, cx| {
        let input = cx.new(|cx| {
            let input = TextInput::new("Search", 4096, cx).with_text_size(case.size);
            match case.rows {
                Some(rows) => input.with_style(TextInputStyle::Bare).with_wrapping(rows),
                None => input,
            }
        });
        Field(input, case.width)
    });
    let input = view.read_with(win, |view, _| view.0.clone());
    win.update(|window, cx| {
        if case.focused {
            window.focus(&input.focus_handle(cx), cx);
        }
        input.update(cx, |input, cx| {
            input.set_text(case.text.clone(), cx);
            input.set_masked(case.masked, cx);
        });
    });
    let mut scrolled = px(0.);
    for step in std::iter::once(&Step::Press("end")).chain(&case.steps) {
        let text = input.read_with(win, |input, _| input.text().to_owned());
        let places: Vec<_> = text.char_indices().map(|(at, _)| at).chain([text.len()]).collect();
        let range = |from: &prop::sample::Index, to: &prop::sample::Index| {
            let (from, to) = (*from.get(&places), *to.get(&places));
            from.min(to)..from.max(to)
        };
        match step {
            Step::Press(keys) => win.simulate_keystrokes(keys),
            Step::Type(text) => win.update(|window, cx| {
                input.update(cx, |input, cx| input.replace_text_in_range(None, text, window, cx));
            }),
            Step::Select(from, to) => input.update(win, |input, cx| {
                let range = range(from, to);
                input.state.move_to(range.start);
                input.state.select_to(range.end);
                input.moved(cx);
            }),
            Step::Compose(from, to) => {
                let range = range(from, to);
                let words = text[range.clone()].to_owned();
                win.update(|window, cx| {
                    input.update(cx, |input, cx| {
                        let replaced = Some(input.state.range_to_utf16(&range));
                        input.replace_and_mark_text_in_range(replaced, &words, None, window, cx);
                    });
                });
            }
        }
        win.run_until_parked();
        win.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        let scale = win.update(|window, _| window.scale_factor());
        let (quads, lines) = win.update(|window, _| (window.painted_quads(), window.painted_underlines()));
        let unscaled = |bounds: gpui::Bounds<gpui::ScaledPixels>| bounds.map(|edge| px(edge.0 / scale));
        let of_color = |color: gpui::Hsla| {
            let of_color = quads.iter().filter(|quad| quad.background.as_solid() == Some(color));
            of_color.map(|quad| unscaled(quad.bounds)).collect::<Vec<_>>()
        };
        let focus = gpui::Hsla::from(gpui::rgb(palette.focus));
        let selecting = gpui::Hsla::from(gpui::rgba(palette.selection_bg()));
        win.update(|window, cx| {
            input.update(cx, |input, cx| {
                let field = input.last_bounds.unwrap();
                let caret = input.state.cursor_display_offset();
                let selected = input.state.selected_display_range();
                let shown = input.state.display_text();
                let run = gpui::TextRun {
                    len: shown.len(),
                    font: palette.interface.font(),
                    color: focus,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let size = palette.interface.px(case.size);
                let line = window
                    .text_system()
                    .shape_line(shown.clone().into(), size, &[run], None);
                let room = (field.size.width - px(4.)).max(px(1.));
                let rows = input.last_layout.as_ref().unwrap();
                if case.rows.is_none() {
                    let most = (line.x_for_index(shown.len()) - room).max(px(0.));
                    let at = line.x_for_index(caret);
                    scrolled = if shown.is_empty() {
                        px(0.)
                    } else {
                        scrolled.max(at - room).min(at).max(px(0.)).min(most)
                    };
                    assert!(
                        beside(input.scroll.x, scrolled),
                        "scrolled {:?}, not {scrolled:?}",
                        input.scroll.x
                    );
                } else {
                    assert_eq!(input.scroll.x, px(0.));
                }
                let tall = rows.height();
                let pieces = |range: Range<usize>| -> Vec<Area> {
                    let pieces = if case.rows.is_none() {
                        vec![(px(0.), line.x_for_index(range.start), line.x_for_index(range.end))]
                    } else {
                        rows.covered(range.start, range.end).collect()
                    };
                    let piece = |(top, left, right): (Pixels, Pixels, Pixels)| {
                        let from = field.origin + point(left - input.scroll.x, top - input.scroll.y);
                        gpui::Bounds::new(from, gpui::size(right - left, tall))
                    };
                    visible(pieces.into_iter().map(piece), field)
                };
                let expected = match case.rows {
                    None => field.origin + point(line.x_for_index(caret) - scrolled, px(0.)),
                    Some(_) => {
                        let at = rows.position(caret) - input.scroll;
                        field.origin + point(at.x.min(room), at.y)
                    }
                };
                let drawn = of_color(focus);
                let drawn: Vec<_> = drawn
                    .iter()
                    .filter(|quad| beside(quad.size.width, px(2.)) && quad.size.height > px(8.))
                    .collect();
                if !case.focused {
                    assert!(drawn.is_empty(), "a caret without the keyboard");
                    let shown = if case.rows.is_none() {
                        pieces(selected)
                    } else {
                        Vec::new()
                    };
                    along(
                        &visible(of_color(selecting), field),
                        &shown,
                        "selection without the keyboard",
                    );
                } else if selected.is_empty() {
                    assert_eq!(drawn.len(), 1, "one caret");
                    assert!(
                        beside(drawn[0].left(), expected.x) && beside(drawn[0].top(), expected.y),
                        "caret {:?}, not {expected:?}",
                        drawn[0]
                    );
                    let inside = drawn[0].left() >= field.left() - px(0.5)
                        && drawn[0].right() <= field.right() + px(0.5)
                        && drawn[0].top() >= field.top() - px(0.5)
                        && drawn[0].bottom() <= field.bottom() + px(0.5);
                    assert!(inside, "caret {:?} outside {field:?}", drawn[0]);
                } else {
                    along(&visible(of_color(selecting), field), &pieces(selected), "selection");
                }
                let underlined = visible(lines.iter().map(|line| unscaled(line.bounds)), field);
                let marked = input.state.marked_display_range();
                let composed = marked.map_or_default(pieces);
                along(&underlined, &composed, "composed text");
                let candidates =
                    |range: Range<usize>, window: &mut Window, input: &mut TextInput, cx: &mut Context<TextInput>| {
                        input.bounds_for_range(range, field, window, cx).unwrap()
                    };
                if let Some(range) = input.marked_text_range(window, cx) {
                    let whole = candidates(range, window, input, cx);
                    for piece in &underlined {
                        assert!(whole.left() <= piece.left() + px(1.) && piece.right() <= whole.right() + px(1.));
                        assert!(whole.top() <= piece.top() + px(1.) && piece.bottom() <= whole.bottom() + px(1.));
                    }
                }
                let selection = input.selected_text_range(true, window, cx).unwrap();
                let end = if selection.reversed {
                    selection.range.start
                } else {
                    selection.range.end
                };
                let at = candidates(end..end, window, input, cx);
                assert!(
                    beside(at.left(), expected.x) && beside(at.top(), expected.y),
                    "input method {at:?}, not {expected:?}"
                );
                assert_eq!(at.size, gpui::size(px(0.), tall));
            });
        });
    }
    win.update(|window, _| window.remove_window());
}

#[gpui::test]
fn the_caret_stays_in_a_wrapping_field_narrower_than_its_characters(cx: &mut TestAppContext) {
    cx.update(bind_text_input_keys);
    let case = Case {
        text: "MM".into(),
        width: 12.,
        size: 26.,
        rows: Some(3),
        masked: false,
        focused: true,
        steps: vec![Step::Press("left"), Step::Press("end"), Step::Type("M")],
    };
    follows_its_characters(&case, cx);
}

#[gpui::test]
fn the_caret_the_selection_and_the_input_method_stay_on_their_characters(cx: &mut TestAppContext) {
    cx.update(bind_text_input_keys);
    let mut runner = proptest::test_runner::TestRunner::new(ProptestConfig {
        cases: 160,
        failure_persistence: None,
        ..ProptestConfig::default()
    });
    let cx = RefCell::new(cx);
    runner
        .run(&any_case(), |case| {
            follows_its_characters(&case, &mut cx.borrow_mut());
            Ok(())
        })
        .unwrap();
}
