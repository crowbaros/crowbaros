// SPDX-License-Identifier: MIT
use super::*;
use crowbar_ui::{
    TreeReport,
    crowbar_theme::typography::TextSize,
    quote::{Intake, QuoteRequest},
};
use gpui::{ClipboardItem, MouseButton, Pixels, Point, point};

const TEXT: &str = "Alpha beta\nGamma delta\nLast line";

fn at(editor: &Entity<Editor>, win: &mut VisualTestContext, word: &str) -> Point<Pixels> {
    win.update(|_, cx| {
        let state = editor.read(cx).tab().buffer.read(cx);
        let start = state.value().find(word).unwrap();
        state.range_to_bounds(&(start..start + word.len())).unwrap().center()
    })
}

fn right_click(win: &mut VisualTestContext, at: Point<Pixels>) -> TreeReport {
    win.simulate_mouse_down(at, MouseButton::Right, Default::default());
    win.simulate_mouse_up(at, MouseButton::Right, Default::default());
    assert_window_tree(win)
}

fn rows(tree: &TreeReport) -> Vec<(&str, bool)> {
    tree.controls
        .iter()
        .filter(|c| c.role == Role::MenuItem)
        .map(|c| (c.name.as_str(), !c.disabled))
        .collect()
}

fn selection(editor: &Entity<Editor>, win: &mut VisualTestContext) -> std::ops::Range<usize> {
    win.update(|_, cx| editor.read(cx).tab().buffer.read(cx).selected_range())
}

fn document_focused(editor: &Entity<Editor>, win: &mut VisualTestContext) -> bool {
    win.update(|w, cx| editor.read(cx).tab().buffer.focus_handle(cx).is_focused(w))
}

fn file(name: &str, text: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(name);
    std::fs::write(&path, text).unwrap();
    (dir, path)
}

#[gpui::test]
fn the_same_small_menu_opens_in_prose_and_code_at_the_pointer(cx: &mut TestAppContext) {
    for name in ["notes.txt", "main.rs"] {
        let (_dir, path) = file(name, TEXT);
        let (editor, win) = window(cx, vec![path]);
        win.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("text".into())));
        let press = at(&editor, win, "Gamma");
        let open = right_click(win, press);
        assert_eq!(
            rows(&open),
            [
                ("Cut", false),
                ("Copy", false),
                ("Paste", true),
                ("Select All", true),
                ("Ask Agent", true)
            ],
            "{name}"
        );
        let scale = f64::from(win.update(|w, _| w.scale_factor()));
        let menu = open.assert_visible(Role::Menu, "Text editing").bounds.unwrap();
        assert!((menu.x0 / scale - f64::from(press.x)).abs() < 1.5);
        assert!((menu.y0 / scale - f64::from(press.y)).abs() < 1.5);
        win.simulate_click(point(px(6.), px(300.)), Default::default());
        assert!(rows(&assert_window_tree(win)).is_empty());
        assert!(document_focused(&editor, win));
    }
}

#[gpui::test]
fn a_press_keeps_the_selection_it_lands_in_and_otherwise_moves_the_caret(cx: &mut TestAppContext) {
    let (_dir, path) = file("main.rs", TEXT);
    let (editor, win) = window(cx, vec![path]);
    win.simulate_keystrokes("ctrl-home shift-end");
    assert_eq!(selection(&editor, win), 0..10);
    let inside = at(&editor, win, "beta");
    assert!(rows(&right_click(win, inside)).contains(&("Copy", true)));
    assert_eq!(selection(&editor, win), 0..10);
    win.simulate_keystrokes("escape");
    let last = win.update(|_, cx| {
        let glyph = editor.read(cx).tab().buffer.read(cx).range_to_bounds(&(9..10)).unwrap();
        point(glyph.right() - px(1.), glyph.center().y)
    });
    right_click(win, last);
    assert_eq!(selection(&editor, win), 0..10);
    win.simulate_keystrokes("escape");
    win.simulate_keystrokes("ctrl-home ctrl-right ctrl-right shift-ctrl-left");
    assert_eq!(selection(&editor, win), 6..10);
    let before = win.update(|_, cx| {
        let glyph = editor.read(cx).tab().buffer.read(cx).range_to_bounds(&(5..6)).unwrap();
        point(glyph.right() - px(1.), glyph.center().y)
    });
    assert!(rows(&right_click(win, before)).contains(&("Copy", false)));
    assert_eq!(selection(&editor, win), 6..6);
    win.simulate_keystrokes("escape");
    let outside = at(&editor, win, "delta");
    assert!(rows(&right_click(win, outside)).contains(&("Copy", false)));
    let caret = selection(&editor, win);
    assert!(caret.is_empty() && (17..=22).contains(&caret.start), "{caret:?}");
}

#[gpui::test]
fn a_press_on_a_line_number_or_a_line_cut_off_below_opens_the_menu_without_scrolling(cx: &mut TestAppContext) {
    let (_dir, path) = file("main.rs", &"let line = 1;\n".repeat(200));
    let (editor, win) = window(cx, vec![path]);
    let buffer = win.update(|_, cx| editor.read(cx).tab().buffer.clone());
    let row = win.update(|_, cx| buffer.read(cx).range_to_bounds(&(28..29)).unwrap());
    assert!(!rows(&right_click(win, point(px(24.), row.center().y))).is_empty());
    assert_eq!(selection(&editor, win), 28..28);
    win.simulate_keystrokes("escape");
    for nudge in [0., 5., 10., 15.] {
        win.update(|_, cx| {
            buffer.update(cx, |state, cx| {
                state.set_scroll_offset(point(px(0.), px(-300. - nudge)), cx);
            });
        });
        win.run_until_parked();
        let (bottom, scroll) = win.update(|_, cx| {
            let state = buffer.read(cx);
            (state.input_bounds().bottom(), state.scroll_offset())
        });
        assert!(!rows(&right_click(win, point(row.center().x, bottom - px(1.)))).is_empty());
        assert_eq!(win.update(|_, cx| buffer.read(cx).scroll_offset()), scroll);
        win.simulate_keystrokes("escape");
    }
}

#[gpui::test]
fn the_menu_reaches_ask_agent_from_the_keyboard_and_leaves_the_document_as_it_was(cx: &mut TestAppContext) {
    let (_dir, path) = file("main.rs", TEXT);
    let (editor, win) = window(cx, vec![path]);
    win.simulate_keystrokes("ctrl-home shift-end");
    for (open, close) in [("shift-f10", "escape"), ("menu", "tab"), ("shift-f10", "shift-tab")] {
        win.simulate_keystrokes(open);
        let tree = assert_window_tree(win);
        assert!(tree.assert_visible(Role::MenuItem, "Cut").selected == Some(true));
        win.simulate_keystrokes("up");
        assert!(
            assert_window_tree(win)
                .assert_visible(Role::MenuItem, "Ask Agent")
                .selected
                == Some(true)
        );
        win.simulate_keystrokes(close);
        assert!(rows(&assert_window_tree(win)).is_empty(), "{close}");
        assert_eq!(selection(&editor, win), 0..10);
        assert!(document_focused(&editor, win));
    }
    win.simulate_keystrokes("menu down space");
    win.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
            Some("Alpha beta")
        );
        assert_eq!(editor.read(cx).tab().buffer.read(cx).value().as_str(), TEXT);
    });
}

#[gpui::test]
fn escape_sends_nothing_and_ask_agent_opens_one_quote_for_review(cx: &mut TestAppContext) {
    let (dir, path) = file("main.rs", TEXT);
    let Some(intake) = Intake::isolated(dir.path(), &[]) else {
        return;
    };
    let (editor, win) = window(cx, vec![path.clone()]);
    win.simulate_keystrokes("ctrl-home down shift-end");
    win.simulate_input("Unsaved words");
    win.simulate_keystrokes("shift-home");
    let words = at(&editor, win, "Unsaved");
    right_click(win, words);
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    intake.assert_quiet();
    let submitted = |request| {
        let QuoteRequest::Submit {
            text,
            images,
            metadata,
            destination,
        } = request;
        assert!(images.is_empty() && metadata.offer.is_none() && destination.is_none());
        assert_eq!(metadata.app.as_deref(), Some("com.crowbaros.Editor"));
        assert_eq!(metadata.file_path.as_deref(), path.to_str());
        (text.unwrap(), metadata.line_start, metadata.line_end)
    };
    right_click(win, words)
        .assert_visible(Role::MenuItem, "Ask Agent")
        .click(win);
    win.run_until_parked();
    assert_eq!(submitted(intake.only()), ("Unsaved words".into(), Some(2), Some(2)));
    assert_eq!(selection(&editor, win), 11..24);
    assert!(document_focused(&editor, win));
    let elsewhere = at(&editor, win, "Last");
    right_click(win, elsewhere);
    win.simulate_keystrokes("up enter");
    win.run_until_parked();
    assert_eq!(submitted(intake.only()), (path.to_str().unwrap().into(), None, None));
    win.simulate_keystrokes("ctrl-home shift-end menu ctrl-shift-a");
    win.run_until_parked();
    assert_eq!(submitted(intake.only()), ("Alpha beta".into(), Some(1), Some(1)));
    assert!(rows(&assert_window_tree(win)).is_empty());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), TEXT);
    assert!(editor.read_with(win, |editor, _| editor.message.is_empty()));
}

#[gpui::test]
fn the_preview_offers_edit_and_the_file_to_the_agent(cx: &mut TestAppContext) {
    let (dir, path) = file("notes.md", "# Title\n\nWords\n");
    let Some(intake) = Intake::isolated(dir.path(), &[]) else {
        return;
    };
    let (editor, win) = window(cx, vec![path.clone()]);
    win.simulate_keystrokes("ctrl-shift-p");
    let expected = [("Edit", true), ("Ask Agent", true)];
    let open = right_click(win, point(px(200.), px(400.)));
    open.assert_visible(Role::Menu, "Preview");
    assert_eq!(rows(&open), expected);
    win.simulate_keystrokes("escape shift-f10");
    assert_eq!(rows(&assert_window_tree(win)), expected);
    win.simulate_keystrokes("down enter");
    win.run_until_parked();
    let QuoteRequest::Submit { text, images, .. } = intake.only();
    assert_eq!(text.as_deref(), path.to_str());
    assert!(images.is_empty());
    win.simulate_keystrokes("menu ctrl-g");
    let prompt = assert_window_tree(win);
    prompt.assert_visible(Role::Dialog, "Go to line");
    assert!(rows(&prompt).is_empty());
    win.simulate_keystrokes("escape menu space");
    assert!(!editor.read_with(win, |editor, _| editor.tab().preview));
    assert!(rows(&assert_window_tree(win)).is_empty());
    assert!(document_focused(&editor, win));
}

#[gpui::test]
fn find_and_prompts_keep_their_own_fields_out_of_the_document_menu(cx: &mut TestAppContext) {
    let (_dir, path) = file("notes.txt", TEXT);
    let (editor, win) = window(cx, vec![path]);
    win.simulate_keystrokes("ctrl-f");
    win.simulate_input("delta");
    win.simulate_keystrokes("shift-f10");
    assert!(rows(&assert_window_tree(win)).is_empty());
    let word = at(&editor, win, "Alpha");
    let open = right_click(win, word);
    open.assert_visible(Role::MenuItem, "Ask Agent");
    assert!(document_focused(&editor, win));
    win.simulate_keystrokes("escape");
    let closed = assert_window_tree(win);
    assert!(rows(&closed).is_empty());
    closed.assert_visible(Role::Search, "Find in document");
    win.simulate_keystrokes("menu ctrl-g");
    let prompt = assert_window_tree(win);
    prompt.assert_visible(Role::Dialog, "Go to line");
    assert!(rows(&prompt).is_empty());
    win.simulate_keystrokes("shift-f10");
    assert!(rows(&right_click(win, word)).is_empty());
}

#[gpui::test]
fn ask_agent_comes_back_in_an_open_menu_when_a_file_picker_closes(cx: &mut TestAppContext) {
    let (editor, win) = window(cx, vec![]);
    win.simulate_input("Draft");
    win.simulate_keystrokes("ctrl-o");
    let word = at(&editor, win, "Draft");
    assert!(rows(&right_click(win, word)).contains(&("Ask Agent", false)));
    win.simulate_path_prompt_response(|_| None);
    win.run_until_parked();
    let open = assert_window_tree(win);
    assert!(rows(&open).contains(&("Ask Agent", true)));
    assert_eq!(open.assert_visible(Role::MenuItem, "Select All").selected, Some(true));
    win.simulate_keystrokes("escape ctrl-shift-p ctrl-o menu");
    assert_eq!(rows(&assert_window_tree(win)), [("Edit", false), ("Ask Agent", false)]);
    win.simulate_path_prompt_response(|_| None);
    win.run_until_parked();
    let open = assert_window_tree(win);
    assert_eq!(rows(&open), [("Edit", true), ("Ask Agent", true)]);
    assert_eq!(open.assert_visible(Role::MenuItem, "Edit").selected, Some(true));
}

#[gpui::test]
fn a_file_picker_closes_a_menu_opened_before_it(cx: &mut TestAppContext) {
    let (_dir, path) = file("notes.md", "# Title\n");
    let (editor, win) = window(cx, vec![path]);
    for preview in [false, true] {
        assert_eq!(editor.read_with(win, |editor, _| editor.tab().preview), preview);
        for picker in ["ctrl-o", "ctrl-shift-s"] {
            win.simulate_keystrokes("menu");
            assert!(rows(&assert_window_tree(win)).contains(&("Ask Agent", true)));
            win.simulate_keystrokes(picker);
            assert!(rows(&assert_window_tree(win)).is_empty(), "{picker}");
            if picker == "ctrl-o" {
                win.simulate_path_prompt_response(|_| None);
            } else {
                win.simulate_new_path_selection(|_| None);
            }
            win.run_until_parked();
        }
        win.simulate_keystrokes("ctrl-shift-p");
    }
}

#[gpui::test]
fn the_menu_stays_whole_in_a_small_window_with_large_text(cx: &mut TestAppContext) {
    let (editor, win) = window(cx, vec![]);
    win.simulate_input("Draft");
    for (width, height, text) in [(520., 320., 20), (360., 200., 20), (860., 640., 11)] {
        win.simulate_resize(size(px(width), px(height)));
        editor.update(win, |editor, cx| {
            editor.palette = UiPalette::default().with_text_size(TextSize::new(text).unwrap());
            appearance::apply(editor.palette, cx);
            cx.notify();
        });
        win.run_until_parked();
        win.simulate_keystrokes("shift-f10 up");
        let open = assert_window_tree(win);
        let scale = f64::from(win.update(|w, _| w.scale_factor()));
        let menu = open.assert_visible(Role::Menu, "Text editing").bounds.unwrap();
        assert!(menu.x0 >= 0. && menu.y0 >= 0.);
        assert!(menu.x1 <= f64::from(width) * scale && menu.y1 <= f64::from(height) * scale);
        let ask = open.assert_visible(Role::MenuItem, "Ask Agent").bounds.unwrap();
        assert!(ask.y0 >= menu.y0 && ask.y1 <= menu.y1, "{width}x{height} at {text}");
        win.simulate_keystrokes("escape");
    }
}

#[gpui::test]
fn every_shortcut_closes_the_menu_it_is_pressed_under(cx: &mut TestAppContext) {
    let (_dir, path) = file("notes.md", TEXT);
    let (_code, code) = file("main.rs", TEXT);
    let mut left_open = Vec::new();
    for path in [path, code] {
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        for key in [
            "ctrl-n",
            "ctrl-o",
            "ctrl-s",
            "ctrl-shift-s",
            "ctrl-w",
            "ctrl-q",
            "ctrl-tab",
            "ctrl-shift-tab",
            "ctrl-h",
            "ctrl-g",
            "ctrl-shift-p",
            "alt-l",
            "alt-z",
            "ctrl-shift-z",
            "ctrl-z",
            "ctrl-f",
            "ctrl-a",
            "ctrl-x",
            "ctrl-c",
            "ctrl-v",
            "left",
            "right",
            "home",
            "end",
            "shift-right",
            "pagedown",
            "pageup",
            "shift-alt-down",
            "delete",
            "x",
        ] {
            let (editor, win) = window(cx, vec![]);
            win.simulate_input("Other");
            editor.update_in(win, |editor, w, cx| editor.load(vec![path.clone()], w, cx));
            win.run_until_parked();
            win.simulate_input("New ");
            win.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("text".into())));
            win.simulate_keystrokes("menu");
            assert!(!rows(&assert_window_tree(win)).is_empty(), "{name} {key}");
            win.simulate_keystrokes(key);
            win.run_until_parked();
            if !win.windows().is_empty() && !rows(&assert_window_tree(win)).is_empty() {
                left_open.push(format!("{name} {key}"));
            }
            while win.did_prompt_for_paths() {
                win.simulate_path_prompt_response(|_| None);
            }
        }
    }
    assert!(left_open.is_empty(), "{left_open:?}");
}

#[gpui::test]
fn select_all_closes_the_menu_even_when_everything_is_selected(cx: &mut TestAppContext) {
    let (_dir, path) = file("main.rs", TEXT);
    let (editor, win) = window(cx, vec![path]);
    for keys in ["menu ctrl-a", "menu ctrl-a"] {
        win.simulate_keystrokes(keys);
        assert!(rows(&assert_window_tree(win)).is_empty());
        assert_eq!(selection(&editor, win), 0..TEXT.len());
    }
}
