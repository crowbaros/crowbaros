// SPDX-License-Identifier: MIT
use super::*;
use crate::app::Document;
use crowbar_ui::{
    TreeReport,
    quote::{Intake, QuoteMetadata, QuoteOffer, QuoteRequest},
};
use gpui::point;

const TWO_PAGES: &[&str] = &[
    "BT /F1 18 Tf 40 240 Td (Hello Viewer) Tj ET",
    "BT /F1 18 Tf 40 240 Td (Second page) Tj ET",
];

fn right_click(win: &mut VisualTestContext, at: Point<Pixels>) -> TreeReport {
    win.simulate_mouse_down(at, MouseButton::Right, Default::default());
    win.simulate_mouse_up(at, MouseButton::Right, Default::default());
    win.run_until_parked();
    assert_window_tree(win)
}

fn rows(tree: &TreeReport) -> Vec<(&str, bool)> {
    tree.controls
        .iter()
        .filter(|c| c.role == Role::MenuItem)
        .map(|c| (c.name.as_str(), !c.disabled))
        .collect()
}

fn picture(folder: &Path) -> PathBuf {
    let path = folder.join("photo.png");
    image::RgbaImage::new(340, 210).save(&path).unwrap();
    path
}

fn quoted(request: QuoteRequest) -> (String, QuoteMetadata) {
    let QuoteRequest::Submit {
        text,
        images,
        metadata,
        destination,
    } = request;
    assert!(images.is_empty() && destination.is_none());
    assert_eq!(metadata.app.as_deref(), Some("com.crowbaros.Viewer"));
    (text.unwrap(), metadata)
}

const MIDDLE: Point<Pixels> = point(px(580.), px(400.));

#[gpui::test]
fn escape_sends_nothing_and_a_picture_goes_to_quote_as_its_path_with_an_offer(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let Some(intake) = Intake::isolated(dir.path(), &[]) else {
        return;
    };
    cx.executor().allow_parking();
    let path = picture(dir.path());
    let (view, win) = window(cx, Some(path.clone()));
    let expected = [("Copy image", true), ("Ask Agent", true)];
    let open = right_click(win, MIDDLE);
    open.assert_visible(Role::Menu, "Picture");
    assert_eq!(rows(&open), expected);
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    intake.assert_quiet();
    for opener in ["shift-f10", "menu"] {
        win.simulate_keystrokes(opener);
        assert_eq!(rows(&assert_window_tree(win)), expected);
        win.simulate_keystrokes("down enter");
        win.run_until_parked();
        let (text, metadata) = quoted(intake.only());
        assert_eq!(Some(text.as_str()), path.to_str());
        assert_eq!(metadata.file_path, Some(text));
        assert_eq!(metadata.offer, Some(QuoteOffer::VisibleImage));
        assert!(rows(&assert_window_tree(win)).is_empty());
        win.update(|w, cx| {
            let viewer = view.read(cx);
            assert!(viewer.focus.is_focused(w) && viewer.status.is_empty());
        });
    }
}

#[test]
fn an_unavailable_clipboard_never_reports_that_the_picture_was_copied() {
    for message in ["Image copied.", "Frame copied."] {
        let result = app::copy_png(|_| false, vec![1, 2, 3], message);
        assert_eq!(result, "Clipboard unavailable. Try copying again.");
    }
}

#[gpui::test]
fn the_shortcuts_beside_the_rows_work_and_close_the_menu(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let Some(intake) = Intake::isolated(dir.path(), &[]) else {
        return;
    };
    cx.executor().allow_parking();
    let path = picture(dir.path());
    let (view, win) = window(cx, Some(path.clone()));
    right_click(win, MIDDLE);
    win.simulate_keystrokes("ctrl-shift-a");
    win.run_until_parked();
    assert_eq!(Some(quoted(intake.only()).0.as_str()), path.to_str());
    assert!(rows(&assert_window_tree(win)).is_empty());
    right_click(win, MIDDLE);
    win.simulate_keystrokes("ctrl-c");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while view.read_with(win, |s, _| s.status != "Image copied.") {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(5));
        win.run_until_parked();
    }
    assert!(rows(&assert_window_tree(win)).is_empty());
    let pdf = pdf_document::tests::fixture_with_streams(TWO_PAGES);
    let (view, win) = window(win, Some(pdf.path().into()));
    let copied = |win: &mut VisualTestContext| {
        assert!(rows(&assert_window_tree(win)).is_empty());
        copied(win)
    };
    win.simulate_keystrokes("menu ctrl-a menu ctrl-c");
    assert_eq!(copied(win).as_deref(), Some("Hello Viewer"));
    win.simulate_keystrokes("ctrl-t ctrl-home shift-right menu ctrl-c");
    assert_eq!(copied(win).as_deref(), Some("H"));
    win.simulate_keystrokes("menu ctrl-a");
    assert!(rows(&assert_window_tree(win)).is_empty());
    win.simulate_keystrokes("menu ctrl-shift-a");
    win.run_until_parked();
    assert_eq!(quoted(intake.only()).0.trim_end(), "Hello Viewer");
    assert!(view.read_with(win, |s, _| s.menu.is_none()));
}

#[gpui::test]
fn a_page_menu_copies_and_quotes_the_same_selection_from_the_text_panel(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let Some(intake) = Intake::isolated(dir.path(), &[]) else {
        return;
    };
    let pdf = pdf_document::tests::fixture_with_streams(TWO_PAGES);
    let (_, win) = window(cx, Some(pdf.path().into()));
    win.simulate_keystrokes("ctrl-t ctrl-home shift-right shift-right shift-right shift-right shift-right");
    win.run_until_parked();
    let page = point(px(300.), px(300.));
    let open = right_click(win, page);
    open.assert_visible(Role::Menu, "Page");
    assert_eq!(rows(&open), [("Copy", true), ("Select All", true), ("Ask Agent", true)]);
    win.simulate_keystrokes("enter");
    win.update(|_, cx| {
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some("Hello"));
    });
    right_click(win, page)
        .assert_visible(Role::MenuItem, "Ask Agent")
        .click(win);
    win.run_until_parked();
    let (text, metadata) = quoted(intake.only());
    assert_eq!((text.as_str(), metadata.page, metadata.offer), ("Hello", Some(1), None));
}

#[gpui::test]
fn a_page_menu_keeps_the_selection_and_quotes_the_page_it_was_opened_on(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let Some(intake) = Intake::isolated(dir.path(), &[]) else {
        return;
    };
    cx.executor().allow_parking();
    let pdf = pdf_document::tests::fixture_with_streams(TWO_PAGES);
    let path = pdf.path().to_str().map(str::to_owned);
    let (view, win) = window(cx, Some(pdf.path().into()));
    let height = |win: &mut VisualTestContext| view.read_with(win, |s, _| s.pdf_layout().1);
    while height(win) > 340. {
        win.simulate_keystrokes("ctrl--");
        win.run_until_parked();
    }
    let row = height(win);
    let on_page = |page: f32| point(px(580.), px(60. + row * (page + 0.5)));
    let unselected = right_click(win, on_page(0.));
    unselected.assert_visible(Role::Menu, "Page");
    assert_eq!(
        rows(&unselected),
        [("Copy", false), ("Select All", true), ("Ask Agent", true)]
    );
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    let selected = right_click(win, on_page(0.));
    assert_eq!(
        rows(&selected),
        [("Copy", true), ("Select All", true), ("Ask Agent", true)]
    );
    win.simulate_keystrokes("space");
    win.update(|_, cx| {
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some("Hello Viewer"));
    });
    right_click(win, on_page(0.))
        .assert_visible(Role::MenuItem, "Ask Agent")
        .click(win);
    win.run_until_parked();
    let (text, metadata) = quoted(intake.only());
    assert_eq!(text, "Hello Viewer");
    assert_eq!(
        (metadata.file_path, metadata.page, metadata.offer),
        (path.clone(), Some(1), None)
    );
    right_click(win, on_page(1.))
        .assert_visible(Role::MenuItem, "Ask Agent")
        .click(win);
    win.run_until_parked();
    let (text, metadata) = quoted(intake.only());
    assert_eq!(Some(text), path);
    assert_eq!(
        (metadata.page, metadata.offer),
        (Some(2), Some(QuoteOffer::VisibleImage))
    );
}

#[gpui::test]
fn the_page_text_panel_has_one_menu_and_quotes_its_selection(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let Some(intake) = Intake::isolated(dir.path(), &[]) else {
        return;
    };
    let pdf = pdf_document::tests::fixture_with_streams(TWO_PAGES);
    let (view, win) = window(cx, Some(pdf.path().into()));
    win.simulate_keystrokes("ctrl-t ctrl-home shift-right shift-right shift-right shift-right shift-right");
    win.run_until_parked();
    let (word, below) = win.update(|_, cx| {
        let field = view.read(cx).text_field.read(cx);
        let bounds = field.range_to_bounds(&(1..3)).unwrap();
        (bounds.center(), bounds.center() + point(px(0.), px(200.)))
    });
    let open = right_click(win, word);
    open.assert_visible(Role::Menu, "Page text");
    assert_eq!(rows(&open), [("Copy", true), ("Select All", true), ("Ask Agent", true)]);
    win.simulate_keystrokes("up enter");
    win.run_until_parked();
    let (text, metadata) = quoted(intake.only());
    assert_eq!((text.as_str(), metadata.page), ("Hello", Some(1)));
    win.simulate_keystrokes("shift-f10 enter");
    win.update(|w, cx| {
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()).as_deref(),
            Some("Hello")
        );
        let field = view.read(cx).text_field.clone();
        assert!(gpui::Focusable::focus_handle(field.read(cx), cx).is_focused(w));
    });
    let outside = right_click(win, below);
    assert_eq!(
        rows(&outside),
        [("Copy", false), ("Select All", true), ("Ask Agent", true)]
    );
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    let whole = win.update(|_, cx| view.read(cx).text_field.read(cx).selected_range());
    assert!(whole.start == 0 && whole.end >= "Hello Viewer".len());
}

#[gpui::test]
fn an_open_menu_holds_the_keys_and_escape_leaves_fullscreen_alone(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, win) = window(cx, Some(picture(dir.path())));
    win.simulate_keystrokes("f");
    win.run_until_parked();
    assert!(view.read_with(win, |s, _| s.fullscreen));
    right_click(win, MIDDLE).assert_visible(Role::MenuItem, "Ask Agent");
    let zoom = view.read_with(win, |s, _| s.view.zoom);
    win.simulate_keystrokes("+ i ctrl-e ? delete");
    win.run_until_parked();
    view.read_with(win, |s, _| {
        assert_eq!(s.view.zoom, zoom);
        assert!(!s.inspector && s.markup.is_none() && !s.sheet && s.path.is_some());
    });
    win.simulate_keystrokes("escape");
    assert!(rows(&assert_window_tree(win)).is_empty());
    assert!(view.read_with(win, |s, _| s.fullscreen));
    win.simulate_keystrokes("escape");
    assert!(!view.read_with(win, |s, _| s.fullscreen));
}

#[gpui::test]
fn the_menu_stays_out_of_every_mode_with_controls_of_its_own(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = picture(dir.path());
    let (view, win) = window(cx, Some(path.clone()));
    let assert_none = |win: &mut VisualTestContext, mode: &str| {
        win.run_until_parked();
        assert!(rows(&right_click(win, MIDDLE)).is_empty(), "{mode}");
        win.simulate_keystrokes("shift-f10");
        assert!(rows(&assert_window_tree(win)).is_empty(), "{mode}");
        assert!(view.read_with(win, |s, _| s.menu.is_none()), "{mode}");
    };
    for (mode, enter, leave) in [
        ("shortcuts", "?", "escape"),
        ("markup", "ctrl-e", "escape"),
        ("select area", "ctrl-shift-l", "escape"),
        ("grid", "ctrl-m", "ctrl-m"),
    ] {
        win.simulate_keystrokes(enter);
        assert_none(win, mode);
        win.simulate_keystrokes(leave);
        win.run_until_parked();
        assert!(!rows(&right_click(win, MIDDLE)).is_empty(), "after {mode}");
        win.simulate_keystrokes("escape");
    }
    win.simulate_keystrokes("ctrl-d");
    win.simulate_path_prompt_response(|_| Some(vec![path]));
    assert_none(win, "comparison");
}

#[gpui::test]
fn page_prompts_and_fill_and_sign_keep_the_menu_away(cx: &mut TestAppContext) {
    let pdf = pdf_document::tests::fixture_with_streams(TWO_PAGES);
    let (view, win) = window(cx, Some(pdf.path().into()));
    for (enter, leave) in [("ctrl-g", "escape"), ("ctrl-shift-s", "ctrl-shift-s")] {
        win.simulate_keystrokes(enter);
        win.run_until_parked();
        assert!(rows(&right_click(win, MIDDLE)).is_empty(), "{enter}");
        win.simulate_keystrokes("shift-f10");
        assert!(view.read_with(win, |s, _| s.menu.is_none()), "{enter}");
        win.simulate_keystrokes(leave);
        win.run_until_parked();
        assert!(!rows(&right_click(win, MIDDLE)).is_empty(), "after {enter}");
        win.simulate_keystrokes("escape");
    }
}

#[gpui::test]
fn a_change_of_document_closes_the_menu(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = picture(dir.path());
    let (view, win) = window(cx, Some(path.clone()));
    right_click(win, MIDDLE).assert_visible(Role::MenuItem, "Copy image");
    image::RgbaImage::new(90, 70).save(&path).unwrap();
    view.update(win, Viewer::reload_current);
    win.run_until_parked();
    assert!(rows(&assert_window_tree(win)).is_empty());
    let (empty, win) = window(win, None);
    assert!(rows(&right_click(win, MIDDLE)).is_empty());
    win.simulate_keystrokes("shift-f10");
    assert!(empty.read_with(win, |s, _| s.menu.is_none()));
}

#[gpui::test]
fn a_recording_offers_its_frame_only_after_the_quote_asks(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let Some(intake) = Intake::isolated(dir.path(), &[(crowbar_actions::windows::ENV_ACTIONS_SOCKET, "")]) else {
        return;
    };
    cx.executor().allow_parking();
    for (kind, expected) in [
        ("mp4", &["Play", "Copy frame", "Ask Agent"][..]),
        ("wav", &["Play", "Ask Agent"][..]),
    ] {
        let path = media::tests::fixture(dir.path(), kind);
        let (view, win) = window(cx, Some(path.clone()));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !view.read_with(
            win,
            |s, _| matches!(&s.document, Some(Document::Media(media)) if kind != "mp4" || media.frame().is_some()),
        ) {
            assert!(std::time::Instant::now() < deadline, "{kind}");
            std::thread::sleep(std::time::Duration::from_millis(10));
            win.run_until_parked();
        }
        let open = right_click(win, MIDDLE);
        open.assert_visible(Role::Menu, "Recording");
        assert_eq!(rows(&open).iter().map(|row| row.0).collect::<Vec<_>>(), expected);
        win.simulate_keystrokes("escape");
        intake.assert_quiet();
        win.simulate_keystrokes("shift-f10 up space");
        win.run_until_parked();
        let (text, metadata) = quoted(intake.only());
        assert_eq!(Some(text.as_str()), path.to_str());
        assert_eq!(metadata.timestamp_ms, Some(0));
        assert_eq!(metadata.offer, (kind == "mp4").then_some(QuoteOffer::Frame));
        win.simulate_keystrokes("menu");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        for (control, label) in [
            (media::Control::Pause(false), "Pause"),
            (media::Control::Pause(true), "Play"),
            (media::Control::Seek(2_700), "Play"),
            (media::Control::Pause(false), "Replay"),
        ] {
            view.update(win, |s, cx| media_view::control(s, control, cx));
            while rows(&assert_window_tree(win))[0].0 != label {
                assert!(std::time::Instant::now() < deadline, "{kind} {label}");
                std::thread::sleep(std::time::Duration::from_millis(5));
                win.run_until_parked();
            }
        }
        assert_eq!(rows(&assert_window_tree(win)).len(), expected.len());
    }
}

fn copied(win: &mut VisualTestContext) -> Option<String> {
    win.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
}

fn panel_bounds(view: &Entity<Viewer>, win: &mut VisualTestContext, range: std::ops::Range<usize>) -> Bounds<Pixels> {
    win.update(|_, cx| view.read(cx).text_field.read(cx).range_to_bounds(&range).unwrap())
}

#[gpui::test]
fn the_page_and_its_text_never_both_hold_a_selection_and_the_latest_one_is_quoted(cx: &mut TestAppContext) {
    use crowbar_ui::quote::QuoteRequest;

    let pdf = pdf_document::tests::fixture_with_streams(TWO_PAGES);
    let (view, win) = window(cx, Some(pdf.path().into()));
    win.update(|w, _| w.activate_window());
    win.simulate_keystrokes("ctrl-t");
    view.update(win, |s, cx| {
        s.thumbnails = false;
        s.refresh_pdf_layout(cx);
        cx.notify();
    });
    win.run_until_parked();
    let on_page = win.update(|_, cx| {
        let s = view.read(cx);
        let (page, layout) = (s.pdf_page_placement(0), &s.page_layouts[&0]);
        let top = crowbar_ui::titlebar_height(s.palette) + px(page.top);
        [0, 1].map(|word| {
            let word = layout.words[word].bounds;
            point(
                px(page.left + page.page_w * word.center_x() / layout.width),
                top + px(page.page_h * f32::midpoint(word.y_min, word.y_max) / layout.height),
            )
        })
    });
    let letters = panel_bounds(&view, win, 0..1);
    let word = panel_bounds(&view, win, 6..12);
    let select = |win: &mut VisualTestContext, how: usize| match how {
        0 => {
            win.update(|w, cx| view.read(cx).focus.clone().focus(w, cx));
            win.simulate_keystrokes("shift-right");
        }
        1 => {
            win.update(|w, cx| view.read(cx).focus.clone().focus(w, cx));
            win.simulate_keystrokes("ctrl-a");
        }
        2 | 3 => {
            let [from, to] = if how == 2 {
                on_page
            } else {
                [letters.center(), word.center()]
            };
            win.simulate_mouse_down(from, MouseButton::Left, Default::default());
            win.simulate_mouse_move(to, MouseButton::Left, Default::default());
            win.simulate_mouse_up(to, MouseButton::Left, Default::default());
        }
        _ => {
            win.update(|w, cx| {
                let field = view.read(cx).text_field.clone();
                field.update(cx, |field, cx| field.focus(w, cx));
            });
            win.simulate_keystrokes("ctrl-home shift-right");
        }
    };
    for first in 0..5 {
        for second in 0..5 {
            for how in [first, second] {
                select(win, how);
                win.run_until_parked();
                win.update(|_, cx| {
                    let s = view.read(cx);
                    let page = s.page_text_range().map(|(text, range)| text[range].to_owned());
                    let panel = s.panel_selection(cx).map(|(text, range)| text.slice(range).to_string());
                    assert_eq!(
                        (page.is_some(), panel.is_some()),
                        (how < 3, how >= 3),
                        "{first} {second}"
                    );
                    let QuoteRequest::Submit { text, .. } = s.quote(cx).unwrap();
                    assert_eq!(text, page.or(panel), "{first} {second}");
                });
            }
        }
    }
}

#[gpui::test]
fn a_shortcut_of_the_page_text_closes_its_menu(cx: &mut TestAppContext) {
    let pdf = pdf_document::tests::fixture_with_streams(TWO_PAGES);
    let (_, win) = window(cx, Some(pdf.path().into()));
    win.simulate_keystrokes("ctrl-t");
    for key in [
        "left",
        "right",
        "home",
        "end",
        "shift-right",
        "shift-left",
        "shift-end",
        "ctrl-end",
        "pageup",
        "pagedown",
        "ctrl-a",
        "ctrl-c",
    ] {
        win.simulate_keystrokes("ctrl-home shift-right shift-right shift-right shift-right shift-right");
        win.simulate_keystrokes("menu");
        assert!(rows(&assert_window_tree(win)).contains(&("Copy", true)), "{key}");
        win.simulate_keystrokes(key);
        assert!(rows(&assert_window_tree(win)).is_empty(), "{key}");
    }
    win.simulate_keystrokes("ctrl-home menu");
    assert!(rows(&assert_window_tree(win)).contains(&("Copy", false)));
    win.simulate_keystrokes("ctrl-c");
    assert!(rows(&assert_window_tree(win)).is_empty());
}

#[gpui::test]
fn a_right_click_on_blank_space_in_the_page_text_drops_the_selection(cx: &mut TestAppContext) {
    let pdf =
        pdf_document::tests::fixture_with_streams(&["BT /F1 18 Tf 40 240 Td (Hello Viewer) Tj 0 -30 Td (Next) Tj ET"]);
    let (view, win) = window(cx, Some(pdf.path().into()));
    win.simulate_keystrokes("ctrl-t");
    win.run_until_parked();
    let line = panel_bounds(&view, win, 11..12);
    let end = win.update(|_, cx| view.read(cx).text_field.read(cx).text().len());
    let edge = point(line.right() - px(1.), line.center().y);
    let beyond = point(line.right() + px(30.), line.center().y);
    let below = line.center() + point(px(0.), px(200.));
    for (keys, selection, press, kept) in [
        ("ctrl-home shift-end", 0..12, edge, true),
        ("ctrl-home shift-end", 0..12, beyond, false),
        ("ctrl-a", 0..end, below, false),
    ] {
        win.simulate_keystrokes(keys);
        assert_eq!(
            view.update(win, |s, cx| s.text_field.read(cx).selected_range()),
            selection
        );
        let open = right_click(win, press);
        assert_eq!(rows(&open)[0], ("Copy", kept), "{keys} {press:?}");
        win.simulate_keystrokes("escape");
    }
}

#[gpui::test]
fn the_keyboard_still_opens_the_menu_after_moving_from_page_text_to_a_page_without_any(cx: &mut TestAppContext) {
    let pdf = pdf_document::tests::fixture_with_streams(&[TWO_PAGES[0], ""]);
    let (view, win) = window(cx, Some(pdf.path().into()));
    win.simulate_keystrokes("ctrl-t");
    win.run_until_parked();
    win.simulate_keystrokes("menu");
    assert_window_tree(win).assert_visible(Role::Menu, "Page text");
    win.simulate_keystrokes("escape");
    view.update(win, |s, cx| {
        s.text_page = None;
        cx.notify();
    });
    win.simulate_keystrokes("menu");
    let loading = assert_window_tree(win);
    loading.assert_visible(Role::Status, "Loading page text…");
    loading.assert_visible(Role::Menu, "Page");
    win.simulate_keystrokes("escape");
    view.update(win, |s, cx| s.point_at_page(1, cx));
    win.run_until_parked();
    win.update(|w, cx| assert!(view.read(cx).focus.is_focused(w)));
    win.simulate_keystrokes("menu");
    let open = assert_window_tree(win);
    open.assert_visible(Role::Menu, "Page");
    assert_eq!(
        rows(&open),
        [("Copy", false), ("Select All", false), ("Ask Agent", true)]
    );
}

#[gpui::test]
fn a_page_menu_offers_select_all_once_the_words_arrive(cx: &mut TestAppContext) {
    let pdf = pdf_document::tests::fixture_with_streams(TWO_PAGES);
    let (view, win) = window(cx, Some(pdf.path().into()));
    view.update(win, |s, cx| {
        s.page_layouts.clear();
        cx.notify();
    });
    let loading = right_click(win, MIDDLE);
    assert_eq!(
        rows(&loading),
        [("Copy", false), ("Select All", false), ("Ask Agent", true)]
    );
    view.update(win, Viewer::fetch_pages);
    win.run_until_parked();
    let ready = assert_window_tree(win);
    assert_eq!(
        rows(&ready),
        [("Copy", false), ("Select All", true), ("Ask Agent", true)]
    );
    assert_eq!(ready.assert_visible(Role::MenuItem, "Ask Agent").selected, Some(true));
    win.simulate_keystrokes("up enter menu enter");
    assert_eq!(copied(win).as_deref(), Some("Hello Viewer"));
}

#[gpui::test]
fn quit_works_while_the_menu_is_open(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, win) = window(cx, Some(picture(dir.path())));
    right_click(win, MIDDLE).assert_visible(Role::MenuItem, "Ask Agent");
    win.simulate_keystrokes("ctrl-q");
    win.run_until_parked();
    assert!(win.windows().is_empty());
}
