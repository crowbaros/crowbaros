// SPDX-License-Identifier: MIT
use super::{
    super::pins::Pins, CompositorClient, LauncherClient, Model, TempSocketDir, click, clipboard, drag, edit_region,
    pixels, saves_one_png, scripted, test_model, window,
};
use gpui::{
    AnyWindowHandle, Bounds, Entity, MouseButton, MouseDownEvent, MouseExitEvent, MouseUpEvent, Pixels, Role,
    ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px, size,
};
use std::{os::unix::net::UnixListener, sync::Arc};

fn layer(cx: &TestAppContext) -> Option<AnyWindowHandle> {
    cx.windows().into_iter().find(|w| w.downcast::<Pins>().is_some())
}

fn pins(cx: &TestAppContext) -> VisualTestContext {
    let win = VisualTestContext::from_window(layer(cx).unwrap(), cx);
    win.simulate_resize(size(px(800.), px(600.)));
    win.run_until_parked();
    win
}

fn hover(win: &mut VisualTestContext, card: &'static str) -> Bounds<Pixels> {
    let rect = win.debug_bounds(card).unwrap();
    win.simulate_mouse_move(rect.center(), None, Default::default());
    win.run_until_parked();
    rect
}

fn zoom(win: &mut VisualTestContext, dy: f32) -> Bounds<Pixels> {
    let card = "Pinned screenshot 1";
    let position = hover(win, card).center();
    win.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
        ..Default::default()
    });
    win.run_until_parked();
    win.debug_bounds(card).unwrap()
}

#[gpui::test]
fn pin_leaves_the_clipboard_and_disk_alone_and_shows_controls_only_on_hover(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut editor = edit_region(&model, cx);
    editor.simulate_keystrokes("p");
    assert!(editor.debug_bounds("Close style").is_some());
    editor.simulate_keystrokes("escape ctrl-p");
    assert!(model.read_with(cx, |m, _| m.screenshot_editor.is_none()
        && m.screenshot_notice.is_none()));
    assert!(cx.read_from_clipboard().is_none());
    let mut win = pins(cx);
    let card = "Pinned screenshot 1";
    assert!(win.debug_bounds("Copy").is_none());
    let first = hover(&mut win, card);
    assert_eq!(first.size, size(px(160.), px(120.)));
    assert_eq!(first.origin, point(px(16.), px(40.)));
    win.simulate_keystrokes("escape");
    assert_eq!(hover(&mut win, card), first);
    for control in ["Edit", "Copy", "Save", "Ask", "Close"] {
        let rect = win.debug_bounds(control).unwrap();
        assert!(!rect.intersects(&first));
        assert!(rect.size.width >= px(22.) && rect.size.height >= px(22.));
    }
    win.simulate_event(MouseExitEvent {
        position: first.center(),
        pressed_button: None,
        modifiers: Default::default(),
    });
    win.run_until_parked();
    assert!(win.debug_bounds("Copy").is_none());
    drag(&mut win, (18., 42.), (300., 240.));
    let moved = win.debug_bounds(card).unwrap();
    assert_eq!(moved.origin, point(px(298.), px(238.)));
    let bigger = zoom(&mut win, 24.);
    assert!(bigger.size.width > moved.size.width && bigger.size.width < moved.size.width * 2.);
    assert_eq!(zoom(&mut win, 4000.).size, moved.size.map(|n| n * 2.));
    let small = zoom(&mut win, -4000.);
    assert_eq!(small.size, moved.size.map(|n| n * 0.25));
    let position = small.center();
    win.simulate_event(MouseDownEvent {
        position,
        button: MouseButton::Left,
        click_count: 2,
        modifiers: Default::default(),
        first_mouse: false,
    });
    win.simulate_event(MouseUpEvent {
        position,
        button: MouseButton::Left,
        click_count: 2,
        modifiers: Default::default(),
    });
    win.run_until_parked();
    assert_eq!(win.debug_bounds(card).unwrap().size, moved.size);
    win.simulate_keystrokes("escape");
    assert!(layer(cx).is_none());
    assert!(cx.read_from_clipboard().is_none());
}

#[gpui::test]
fn pin_controls_grow_with_the_text_size_inside_their_bar_and_clear_of_the_picture(cx: &mut TestAppContext) {
    use crate::ui::text_sizes;

    let model = test_model(LauncherClient::default(), cx);
    let mut editor = edit_region(&model, cx);
    editor.simulate_keystrokes("ctrl-p");
    let mut win = pins(cx);
    let scale = f64::from(win.update(|w, _| w.scale_factor()));
    let mut heights = Vec::new();
    for pixels in text_sizes::WALK {
        let p = text_sizes::set(&model, pixels, &mut win);
        let picture = hover(&mut win, "Pinned screenshot 1");
        let tree = crowbar_ui::assert_window_tree(&mut win);
        let bar = tree
            .find(Role::Group, "Pinned screenshot controls")
            .and_then(|group| group.bounds)
            .unwrap();
        let mut seen: Vec<Bounds<Pixels>> = Vec::new();
        for control in ["Edit", "Copy", "Save", "Ask", "Close"] {
            let rect = win.debug_bounds(control).unwrap();
            let at = format!("{pixels}: {control} at {rect:?} in {bar:?}");
            assert_eq!(rect.size.height, p.grow(28.), "{at}");
            assert!(
                f64::from(f32::from(rect.left())) * scale >= bar.x0
                    && f64::from(f32::from(rect.right())) * scale <= bar.x1
                    && f64::from(f32::from(rect.top())) * scale >= bar.y0
                    && f64::from(f32::from(rect.bottom())) * scale <= bar.y1,
                "{at}"
            );
            assert!(!rect.intersects(&picture), "{at}");
            assert!(seen.iter().all(|other| !rect.intersects(other)), "{at}");
            if control != "Close" {
                let label = text_sizes::shaped(&mut win, control, p.interface.font(), p.interface.px(12.));
                assert!(
                    f64::from(f32::from(rect.size.width)) * scale >= label,
                    "{at} needs {label}"
                );
            }
            seen.push(rect);
        }
        heights.push(bar.y1 - bar.y0);
    }
    assert!(text_sizes::grows(&heights), "{heights:?}");
}

#[gpui::test]
fn separate_cards_can_be_closed_individually_and_keep_their_places_across_a_lock(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut editor = edit_region(&model, cx);
    click(&mut editor, "Pin");
    let mut win = pins(cx);
    let first = win.debug_bounds("Pinned screenshot 1").unwrap();
    let mut editor = edit_region(&model, cx);
    editor.simulate_resize(size(px(213.), px(133.)));
    editor.run_until_parked();
    click(&mut editor, "Finish");
    click(&mut editor, "Pin");
    let second = win.debug_bounds("Pinned screenshot 2").unwrap();
    assert!(!second.intersects(&first));
    assert_eq!(cx.windows().len(), 1);
    hover(&mut win, "Pinned screenshot 1");
    for locked in [true, false] {
        model.update(cx, |m, _| m.snapshot.locked = locked);
        cx.update(|cx| crate::lock::set_lock_screen(&model, locked, cx));
        cx.run_until_parked();
        assert_eq!(win.update(|w, _| w.is_layer_mapped()), !locked);
        assert!(win.debug_bounds("Copy").is_none());
    }
    assert_eq!(win.debug_bounds("Pinned screenshot 1"), Some(first));
    assert_eq!(win.debug_bounds("Pinned screenshot 2"), Some(second));
    edit(&model, &mut win, cx).simulate_keystrokes("escape");
    assert!(model.read_with(cx, |m, _| m.screenshots.recent().is_empty()));
    win.simulate_mouse_down(second.center(), MouseButton::Middle, Default::default());
    win.simulate_mouse_up(second.center(), MouseButton::Middle, Default::default());
    win.run_until_parked();
    assert!(win.debug_bounds("Pinned screenshot 2").is_none());
    hover(&mut win, "Pinned screenshot 1");
    click(&mut win, "Close");
    assert!(layer(cx).is_none());
    assert!(cx.read_from_clipboard().is_none());
}

fn draft(model: &Entity<Model>, cx: &mut TestAppContext) -> VisualTestContext {
    let mut editor = edit_region(model, cx);
    editor.simulate_keystrokes("d");
    drag(&mut editor, (380., 280.), (420., 320.));
    editor.simulate_keystrokes("escape");
    let notice = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
    let mut view = VisualTestContext::from_window(notice, cx);
    view.run_until_parked();
    click(&mut view, "Pin");
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_none()));
    assert!(cx.read_from_clipboard().is_none());
    pins(cx)
}

#[gpui::test]
fn interrupted_drags_leave_the_card_at_its_last_held_position(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = draft(&model, cx);
    let card = "Pinned screenshot 1";
    for leave in [true, false] {
        let start = hover(&mut win, card).center();
        let end = start + point(px(50.), px(30.));
        win.simulate_mouse_down(start, MouseButton::Left, Default::default());
        win.simulate_mouse_move(end, MouseButton::Left, Default::default());
        win.run_until_parked();
        let moved = win.debug_bounds(card).unwrap();
        assert_eq!(moved.center(), end);
        if leave {
            win.simulate_event(MouseExitEvent {
                position: end,
                pressed_button: Some(MouseButton::Left),
                modifiers: Default::default(),
            });
            win.run_until_parked();
        }
        win.simulate_mouse_move(end + point(px(15.), px(20.)), None, Default::default());
        win.run_until_parked();
        assert_eq!(win.debug_bounds(card), Some(moved));
        assert!(win.debug_bounds("Edit").is_some());
    }
}

#[gpui::test]
fn the_focus_ring_follows_right_clicks_on_cards_and_their_controls(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = draft(&model, cx);
    edit_region(&model, cx).simulate_keystrokes("ctrl-p");
    win.update(|w, _| w.activate_window());
    win.run_until_parked();
    let first = hover(&mut win, "Pinned screenshot 1");
    win.simulate_click(first.center(), Default::default());
    win.run_until_parked();
    assert_eq!(win.debug_bounds("Focused pin"), Some(first));
    for (name, toolbar) in [("Pinned screenshot 2", false), ("Pinned screenshot 1", true)] {
        let card = hover(&mut win, name);
        let at = if toolbar {
            win.debug_bounds("Edit").unwrap().origin - point(px(2.), px(2.))
        } else {
            card.center()
        };
        win.simulate_mouse_move(at, None, Default::default());
        win.run_until_parked();
        win.simulate_mouse_down(at, MouseButton::Right, Default::default());
        win.run_until_parked();
        assert_eq!(win.debug_bounds("Focused pin"), Some(card), "{name}");
        win.simulate_mouse_up(at, MouseButton::Right, Default::default());
        win.run_until_parked();
    }
    win.simulate_keystrokes("escape");
    assert!(win.debug_bounds("Pinned screenshot 1").is_none());
    assert!(win.debug_bounds("Pinned screenshot 2").is_some());
}

#[gpui::test]
fn escape_deselects_a_mark_before_returning_to_the_pin(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = draft(&model, cx);
    let mut editor = edit(&model, &mut win, cx);
    editor.simulate_keystrokes("v");
    editor.simulate_click(point(px(400.), px(300.)), Default::default());
    editor.run_until_parked();
    let view = super::editing(&mut editor);
    let selection = |cx: &TestAppContext| {
        view.read_with(cx, |v, _| {
            let super::Screen::Edit(e) = &v.screen else {
                panic!("not editing")
            };
            e.selected
        })
    };
    assert_eq!(selection(cx), Some(0));
    editor.simulate_keystrokes("escape");
    assert!(model.read_with(cx, |m, _| m.screenshot_editor.is_some()));
    assert!(selection(cx).is_none());
    editor.simulate_keystrokes("escape");
    assert!(model.read_with(cx, |m, _| m.screenshot_editor.is_none()));
    assert!(win.debug_bounds("Pinned screenshot 1").is_some());
}

#[gpui::test]
fn a_pin_reports_a_keyboard_failure_briefly_without_showing_the_controls(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = draft(&model, cx);
    let position = hover(&mut win, "Pinned screenshot 1").center();
    win.simulate_click(position, Default::default());
    win.simulate_event(MouseExitEvent {
        position,
        pressed_button: None,
        modifiers: Default::default(),
    });
    win.run_until_parked();
    win.simulate_keystrokes("ctrl-s");
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Status, "Save failed").is_some());
    assert!(win.debug_bounds("Save").is_none());
    cx.executor().advance_clock(std::time::Duration::from_secs(5));
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Status, "Save failed").is_none());
    assert!(win.debug_bounds("Pinned screenshot 1").is_some());
}

#[gpui::test]
fn saving_a_pin_or_its_preview_keeps_both_and_the_recent_marked_saved(cx: &mut TestAppContext) {
    let (_dir, path) = TempSocketDir::new("pin-preview-save");
    let model = test_model(LauncherClient::with_socket(path.clone()), cx);
    let mut win = draft(&model, cx);
    for from_preview in [true, false] {
        let mut editor = edit(&model, &mut win, cx);
        editor.simulate_keystrokes(if from_preview { "ctrl-c" } else { "ctrl-z ctrl-c" });
        let notice = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
        let mut view = VisualTestContext::from_window(notice, cx);
        view.run_until_parked();
        hover(&mut win, "Pinned screenshot 1");
        let server = UnixListener::bind(&path).unwrap();
        let peer = saves_one_png(server);
        click(if from_preview { &mut view } else { &mut win }, "Save");
        assert_eq!(peer.join().unwrap(), clipboard(cx));
        std::fs::remove_file(&path).unwrap();
        win.run_until_parked();
        assert!(view.debug_bounds("Open").is_some());
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert!(tree.find(Role::Button, "Save").unwrap().disabled);
        click(&mut view, "Close");
        edit(&model, &mut win, cx).simulate_keystrokes("escape");
        model.read_with(cx, |m, _| {
            assert_eq!(
                m.screenshots.recent()[0].name.as_deref(),
                Some("screenshot-20261204-120000.png")
            );
        });
    }
}

#[gpui::test]
fn only_a_clicked_pin_accepts_output_shortcuts_even_after_the_controls_hide(cx: &mut TestAppContext) {
    cx.update(crate::composer::bind);
    let (_dir, path) = TempSocketDir::new("pin-keys");
    let server = UnixListener::bind(&path).unwrap();
    let model = test_model(LauncherClient::with_socket(path), cx);
    model.update(cx, |m, _| m.agent = crate::agent::connected_controller());
    let mut win = draft(&model, cx);
    let center = hover(&mut win, "Pinned screenshot 1").center();
    win.simulate_keystrokes("ctrl-c");
    assert!(cx.read_from_clipboard().is_none());
    win.simulate_click(center, Default::default());
    win.simulate_event(MouseExitEvent {
        position: center,
        pressed_button: None,
        modifiers: Default::default(),
    });
    win.run_until_parked();
    assert!(win.debug_bounds("Copy").is_none());
    win.simulate_keystrokes("ctrl-c");
    let copied = clipboard(cx);
    let peer = saves_one_png(server);
    win.simulate_keystrokes("ctrl-s");
    win.run_until_parked();
    assert_eq!(peer.join().unwrap(), copied);
    edit_using(&model, &mut win, cx, |win| win.simulate_keystrokes("enter")).simulate_keystrokes("escape");
    win.simulate_keystrokes("ctrl-shift-a");
    win.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.active_popover.is_some()));
}

#[gpui::test]
fn notice_pins_expose_the_same_full_resolution_marks_to_copy_and_save_at_any_zoom(cx: &mut TestAppContext) {
    let (_dir, path) = TempSocketDir::new("save-pin");
    let server = UnixListener::bind(&path).unwrap();
    let model = test_model(LauncherClient::with_socket(path), cx);
    let mut win = draft(&model, cx);
    zoom(&mut win, -4000.);
    click(&mut win, "Copy");
    let copied = clipboard(cx);
    let image = image::load_from_memory(&copied).unwrap().into_rgba8();
    assert_eq!(image.dimensions(), (240, 180));
    assert_eq!(image.get_pixel(120, 90).0, [0, 0, 0, 255]);
    let peer = saves_one_png(server);
    click(&mut win, "Save");
    assert_eq!(peer.join().unwrap(), copied);
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Button, "Save").unwrap().disabled);
    assert!(tree.find(Role::Status, "Saved").is_some());
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_none()));
    model.read_with(cx, |m, _| {
        let saved = &m.screenshots.recent()[0];
        assert_eq!(saved.name.as_deref(), Some("screenshot-20261204-120000.png"));
        assert_eq!(saved.copied, Some(true));
    });
}

#[gpui::test]
fn using_an_older_pin_keeps_the_separately_edited_recent_version(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = draft(&model, cx);
    model.update(cx, |m, _| {
        let mut revised = m.screenshots.recent()[0].clone();
        revised.document.undo();
        let saved = super::super::Saved::encode(revised.document, revised.origin).unwrap();
        m.screenshots.remember(&saved);
    });
    hover(&mut win, "Pinned screenshot 1");
    click(&mut win, "Copy");
    edit(&model, &mut win, cx).simulate_keystrokes("escape");
    assert!(model.read_with(cx, |m, _| m.screenshots.recent()[0].document.can_redo()));
    let mut editor = edit(&model, &mut win, cx);
    editor.simulate_keystrokes("r");
    drag(&mut editor, (350., 260.), (420., 350.));
    editor.simulate_keystrokes("ctrl-c");
    let notice = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
    let mut view = VisualTestContext::from_window(notice, cx);
    view.run_until_parked();
    click(&mut view, "Copy");
    model.read_with(cx, |m, _| {
        assert_eq!(m.screenshots.recent().len(), 1);
        let saved = &m.screenshots.recent()[0];
        assert!(saved.document.can_redo());
        assert!(saved.copied.is_none());
    });
}

fn edit(model: &Entity<Model>, win: &mut VisualTestContext, cx: &mut TestAppContext) -> VisualTestContext {
    edit_using(model, win, cx, |win| {
        hover(win, "Pinned screenshot 1");
        click(win, "Edit");
    })
}

fn edit_using(
    model: &Entity<Model>,
    win: &mut VisualTestContext,
    cx: &mut TestAppContext,
    open: impl FnOnce(&mut VisualTestContext),
) -> VisualTestContext {
    let (compositor, reply) = scripted(vec![(
        r#"{"op":"prepare_screenshot"}"#,
        &[r#"{"reply":"screenshot","output":"Virtual-1","width":800,"height":600,"scale_120":180,"windows":[]}"#],
    )]);
    model.update(cx, |m, _| {
        m.compositor = CompositorClient::from_adapter(Arc::new(compositor));
    });
    open(win);
    win.run_until_parked();
    reply.join().unwrap();
    window(model, cx)
}

#[gpui::test]
fn editing_a_pin_clears_the_preview_and_asking_keeps_edits_if_the_pin_closes(cx: &mut TestAppContext) {
    cx.update(crate::composer::bind);
    let model = test_model(LauncherClient::default(), cx);
    model.update(cx, |m, _| m.agent = crate::agent::connected_controller());
    let mut win = draft(&model, cx);
    edit(&model, &mut win, cx).simulate_keystrokes("ctrl-c");
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_some()));
    let mut editor = edit(&model, &mut win, cx);
    assert!(model.read_with(cx, |m, _| m.screenshot_notice.is_none()));
    let card = win.debug_bounds("Pinned screenshot 1").unwrap();
    win.simulate_mouse_down(card.center(), MouseButton::Middle, Default::default());
    win.run_until_parked();
    assert!(layer(cx).is_none());
    editor.simulate_keystrokes("ctrl-z ctrl-shift-a");
    model.read_with(cx, |m, _| {
        assert!(m.active_popover.is_some());
        assert!(m.screenshot_editor.is_none());
        assert!(m.screenshots.recent()[0].document.can_redo());
    });
}

#[gpui::test]
fn an_editor_can_still_save_once_or_pin_when_the_source_card_closes(cx: &mut TestAppContext) {
    let (_dir, path) = TempSocketDir::new("pin-closed-during-edit");
    let server = UnixListener::bind(&path).unwrap();
    let model = test_model(LauncherClient::with_socket(path), cx);
    for key in ["ctrl-s", "enter"] {
        let mut win = draft(&model, cx);
        let mut editor = edit(&model, &mut win, cx);
        let card = win.debug_bounds("Pinned screenshot 1").unwrap();
        win.simulate_mouse_down(card.center(), MouseButton::Middle, Default::default());
        win.run_until_parked();
        assert!(layer(cx).is_none());
        let peer = (key == "ctrl-s").then(|| saves_one_png(server.try_clone().unwrap()));
        editor.simulate_keystrokes(key);
        editor.run_until_parked();
        assert!(model.read_with(cx, |m, _| m.screenshot_editor.is_none()));
        if let Some(peer) = peer {
            let saved = peer.join().unwrap();
            let notice = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
            let mut view = VisualTestContext::from_window(notice, cx);
            view.run_until_parked();
            assert!(view.debug_bounds("Open").is_some());
            assert!(layer(cx).is_none());
            assert!(model.read_with(cx, |m, _| m.screenshots.recent()[0].image.bytes == saved));
            click(&mut view, "Close");
        } else {
            assert!(pins(cx).debug_bounds("Pinned screenshot 1").is_some());
        }
    }
}

#[gpui::test]
fn editing_a_pin_retains_undo_redo_and_updates_the_same_card_on_escape_or_enter(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = draft(&model, cx);
    let card = "Pinned screenshot 1";
    drag(&mut win, (20., 45.), (300., 280.));
    let place = zoom(&mut win, 100.);
    let handle = layer(cx);
    let mut editor = edit(&model, &mut win, cx);
    assert!(editor.debug_bounds("Update pin").is_some());
    editor.simulate_resize(size(px(213.), px(133.)));
    editor.run_until_parked();
    click(&mut editor, "Finish");
    assert!(editor.debug_bounds("Update pin").is_some());
    editor.simulate_keystrokes("escape ctrl-z escape");
    model.read_with(cx, |m, _| {
        assert_eq!(m.screenshots.recent().len(), 1);
        assert!(m.screenshots.recent()[0].document.can_redo());
    });
    assert_eq!(layer(cx), handle);
    assert_eq!(hover(&mut win, card), place);
    assert!(cx.read_from_clipboard().is_none());
    click(&mut win, "Copy");
    let plain = clipboard(cx);
    assert_eq!(image::load_from_memory(&plain).unwrap().into_rgba8(), pixels(240, 180));
    edit(&model, &mut win, cx).simulate_keystrokes("ctrl-y enter");
    assert!(model.read_with(cx, |m, _| m.screenshots.recent()[0].document.can_undo()));
    assert_eq!(clipboard(cx), plain);
    assert_eq!(hover(&mut win, card), place);
    click(&mut win, "Copy");
    let marked = clipboard(cx);
    let image = image::load_from_memory(&marked).unwrap().into_rgba8();
    assert_eq!(image.get_pixel(120, 90).0, [0, 0, 0, 255]);
    let mut editor = edit(&model, &mut win, cx);
    editor.simulate_keystrokes("ctrl-z");
    click(&mut editor, "Cancel");
    assert_eq!(hover(&mut win, card), place);
    click(&mut win, "Copy");
    assert_eq!(clipboard(cx), marked);
    assert_eq!(cx.windows().len(), 1);
}

#[gpui::test]
fn a_failed_save_keeps_the_card_and_ask_previews_the_capture_until_confirmed(cx: &mut TestAppContext) {
    cx.update(crate::composer::bind);
    let model = test_model(LauncherClient::default(), cx);
    model.update(cx, |m, _| m.agent = crate::agent::connected_controller());
    let mut win = draft(&model, cx);
    hover(&mut win, "Pinned screenshot 1");
    click(&mut win, "Save");
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Status, "Save failed").is_some());
    assert!(!tree.find(Role::Button, "Save").unwrap().disabled);
    click(&mut win, "Ask");
    let quote = cx.windows().into_iter().find(|w| Some(*w) != layer(cx)).unwrap();
    let mut quote = VisualTestContext::from_window(quote, cx);
    quote.simulate_resize(size(px(800.), px(600.)));
    quote.run_until_parked();
    assert!(
        crowbar_ui::assert_window_tree(&mut quote)
            .find(Role::Image, "Screenshot · 240 × 180")
            .is_some()
    );
    quote.simulate_keystrokes("escape");
    assert_eq!(model.read_with(cx, |m, _| m.agent.total_staged_quotes()), 0);
    assert!(win.debug_bounds("Pinned screenshot 1").is_some());
    assert!(cx.read_from_clipboard().is_none());
}

#[gpui::test]
fn an_unchanged_edit_keeps_the_pin_version_and_a_save_made_while_editing(cx: &mut TestAppContext) {
    let (_dir, path) = TempSocketDir::new("pin-save-while-editing");
    let server = UnixListener::bind(&path).unwrap();
    let model = test_model(LauncherClient::with_socket(path), cx);
    let mut win = draft(&model, cx);
    let version = model.read_with(cx, |m, _| m.screenshots.recent()[0].image.clone());
    let mut editor = edit(&model, &mut win, cx);
    let peer = saves_one_png(server);
    hover(&mut win, "Pinned screenshot 1");
    click(&mut win, "Save");
    assert_eq!(peer.join().unwrap(), version.bytes);
    editor.simulate_keystrokes("escape");
    model.read_with(cx, |m, _| {
        let recent = &m.screenshots.recent()[0];
        assert!(recent.name.is_some());
        assert!(Arc::ptr_eq(&recent.image, &version));
    });
    hover(&mut win, "Pinned screenshot 1");
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Button, "Save").unwrap().disabled);
}

#[gpui::test]
fn exporting_an_unchanged_pin_keeps_a_save_made_while_editing(cx: &mut TestAppContext) {
    let (_dir, path) = TempSocketDir::new("pin-save-during-copy");
    let server = UnixListener::bind(&path).unwrap();
    let model = test_model(LauncherClient::with_socket(path), cx);
    let mut win = draft(&model, cx);
    let mut editor = edit(&model, &mut win, cx);
    let peer = saves_one_png(server);
    hover(&mut win, "Pinned screenshot 1");
    click(&mut win, "Save");
    editor.simulate_keystrokes("ctrl-c");
    assert_eq!(peer.join().unwrap(), clipboard(cx));
    let notice = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
    let mut view = VisualTestContext::from_window(notice, cx);
    view.run_until_parked();
    assert!(view.debug_bounds("Open").is_some());
    assert!(model.read_with(cx, |m, _| m.screenshots.recent()[0].name.is_some()));
}

#[gpui::test]
fn locking_after_the_editor_writes_an_unchanged_pin_keeps_it_saved(cx: &mut TestAppContext) {
    let (_dir, path) = TempSocketDir::new("pin-editor-lock");
    let server = UnixListener::bind(&path).unwrap();
    let model = test_model(LauncherClient::with_socket(path), cx);
    let mut win = draft(&model, cx);
    let saved = model.read_with(cx, |m, _| m.screenshots.recent()[0].clone());
    let mut editor = edit(&model, &mut win, cx);
    let (received, written) = std::sync::mpsc::channel();
    let peer = super::save_png_with(server, move || received.send(()).unwrap());
    editor.update(|w, cx| w.dispatch_keystroke(gpui::Keystroke::parse("ctrl-s").unwrap(), cx));
    while written.try_recv().is_err() {
        assert!(cx.dispatcher.tick(false));
    }
    assert_eq!(peer.join().unwrap(), saved.image.bytes);
    for locked in [true, false] {
        model.update(cx, |m, _| m.snapshot.locked = locked);
        cx.update(|cx| crate::lock::set_lock_screen(&model, locked, cx));
        cx.run_until_parked();
        model.read_with(cx, |m, _| {
            assert!(m.screenshots.recent().is_empty());
            assert!(m.screenshot_editor.is_none());
            assert!(m.screenshot_notice.is_none());
        });
    }
    hover(&mut win, "Pinned screenshot 1");
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Button, "Save").unwrap().disabled);
}

#[gpui::test]
fn a_save_delivered_while_the_picker_loads_a_thumbnail_reaches_the_editor(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let _pin = draft(&model, cx);
    let mut saved = model.read_with(cx, |m, _| m.screenshots.recent()[0].clone());
    let mut picker = super::show(&model, cx);
    picker.simulate_keystrokes("h");
    picker.update(|w, cx| w.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx));
    assert!(super::editing(&mut picker).read_with(cx, |view, _| view.busy));
    saved.name = Some("screenshot-20261204-120000.png".into());
    cx.update(|cx| saved.report_output(&model, cx));
    picker.run_until_parked();
    picker.simulate_keystrokes("ctrl-c");
    assert_eq!(clipboard(cx), saved.image.bytes);
    model.read_with(cx, |m, _| assert_eq!(m.screenshots.recent()[0].name, saved.name));
}

#[gpui::test]
fn recalling_during_a_pin_save_keeps_the_filename_when_the_editor_finishes_opening(cx: &mut TestAppContext) {
    let (_dir, path) = TempSocketDir::new("recall-saving-pin");
    let server = UnixListener::bind(&path).unwrap();
    let model = test_model(LauncherClient::with_socket(path), cx);
    let mut win = draft(&model, cx);
    let saved = model.read_with(cx, |m, _| m.screenshots.recent()[0].clone());
    let frame = super::Frame::edit(Box::new(saved)).unwrap();
    let peer = saves_one_png(server);
    hover(&mut win, "Pinned screenshot 1");
    click(&mut win, "Save");
    let png = peer.join().unwrap();
    cx.update(|cx| super::open(&model, frame, cx).unwrap());
    window(&model, cx).simulate_keystrokes("ctrl-c");
    assert_eq!(clipboard(cx), png);
    assert!(model.read_with(cx, |m, _| m.screenshots.recent()[0].name.is_some()));
    let notice = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
    let mut view = VisualTestContext::from_window(notice, cx);
    view.run_until_parked();
    assert!(view.debug_bounds("Open").is_some());
}

#[gpui::test]
fn closing_a_saving_pin_still_marks_the_matching_pin_and_recent_saved(cx: &mut TestAppContext) {
    let (_dir, path) = TempSocketDir::new("pin-save-after-close");
    let server = UnixListener::bind(&path).unwrap();
    let model = test_model(LauncherClient::with_socket(path), cx);
    let mut win = draft(&model, cx);
    edit(&model, &mut win, cx).simulate_keystrokes("ctrl-c");
    let copied = clipboard(cx);
    let notice = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
    let mut view = VisualTestContext::from_window(notice, cx);
    view.run_until_parked();
    click(&mut view, "Pin");
    let first = hover(&mut win, "Pinned screenshot 1");
    win.simulate_click(first.center(), Default::default());
    let peer = saves_one_png(server);
    win.simulate_keystrokes("ctrl-s escape");
    assert!(win.debug_bounds("Pinned screenshot 1").is_none());
    hover(&mut win, "Pinned screenshot 2");
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Button, "Save").unwrap().disabled);
    assert_eq!(
        model
            .read_with(cx, |m, _| m.screenshots.recent()[0].name.clone())
            .as_deref(),
        Some("screenshot-20261204-120000.png")
    );
    assert_eq!(peer.join().unwrap(), copied);
}

#[gpui::test]
fn closing_the_last_card_does_not_cancel_its_save_or_reopen_the_layer(cx: &mut TestAppContext) {
    let (_dir, path) = TempSocketDir::new("last-pin-save");
    let server = UnixListener::bind(&path).unwrap();
    let model = test_model(LauncherClient::with_socket(path), cx);
    let mut win = draft(&model, cx);
    let card = hover(&mut win, "Pinned screenshot 1");
    win.simulate_click(card.center(), Default::default());
    let peer = saves_one_png(server);
    win.simulate_keystrokes("ctrl-s escape");
    cx.run_until_parked();
    assert!(layer(cx).is_none());
    model.read_with(cx, |m, _| {
        assert!(m.screenshot_notice.is_none());
        let recent = &m.screenshots.recent()[0];
        assert_eq!(recent.name.as_deref(), Some("screenshot-20261204-120000.png"));
        assert_eq!(peer.join().unwrap(), recent.image.bytes);
    });
}

#[gpui::test]
fn matching_saves_share_one_file_and_never_restore_recents_after_lock(cx: &mut TestAppContext) {
    let (_dir, path) = TempSocketDir::new("pin-save-lock");
    let server = UnixListener::bind(&path).unwrap();
    let model = test_model(LauncherClient::with_socket(path), cx);
    let mut win = draft(&model, cx);
    let saved = model.read_with(cx, |m, _| m.screenshots.recent()[0].clone());
    let peer = saves_one_png(server.try_clone().unwrap());
    cx.update(|cx| {
        drop(saved.save(&model, |_| (), cx));
        drop(saved.save(&model, |_| (), cx));
        model.update(cx, |m, _| m.snapshot.locked = true);
        crate::lock::set_lock_screen(&model, true, cx);
    });
    cx.run_until_parked();
    assert!(!win.update(|w, _| w.is_layer_mapped()));
    assert!(model.read_with(cx, |m, _| m.screenshots.recent().is_empty()));
    assert_eq!(peer.join().unwrap(), saved.image.bytes);
    server.set_nonblocking(true).unwrap();
    assert_eq!(server.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    model.update(cx, |m, _| m.snapshot.locked = false);
    cx.update(|cx| crate::lock::set_lock_screen(&model, false, cx));
    win.run_until_parked();
    let card = hover(&mut win, "Pinned screenshot 1");
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Button, "Save").unwrap().disabled);
    win.simulate_click(card.center(), Default::default());
    win.simulate_keystrokes("ctrl-s");
    assert!(
        crowbar_ui::assert_window_tree(&mut win)
            .find(Role::Status, "Saved")
            .is_some()
    );
    assert!(model.read_with(cx, |m, _| m.screenshots.recent().is_empty()));
}

#[gpui::test]
fn saving_an_unchanged_picture_marks_both_pins_but_leaves_their_histories_independent(cx: &mut TestAppContext) {
    let (_dir, path) = TempSocketDir::new("pin-save-both");
    let server = UnixListener::bind(&path).unwrap();
    let model = test_model(LauncherClient::with_socket(path), cx);
    let mut win = draft(&model, cx);
    edit(&model, &mut win, cx).simulate_keystrokes("ctrl-c");
    let copied = clipboard(cx);
    let notice = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
    let mut view = VisualTestContext::from_window(notice, cx);
    view.run_until_parked();
    click(&mut view, "Pin");
    let mut editor = edit(&model, &mut win, cx);
    let peer = saves_one_png(server);
    editor.simulate_keystrokes("ctrl-s");
    assert_eq!(peer.join().unwrap(), copied);
    for name in ["Pinned screenshot 1", "Pinned screenshot 2"] {
        hover(&mut win, name);
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert!(tree.find(Role::Button, "Save").unwrap().disabled, "{name}");
    }
    edit(&model, &mut win, cx).simulate_keystrokes("ctrl-z enter");
    for (name, saved) in [("Pinned screenshot 1", false), ("Pinned screenshot 2", true)] {
        hover(&mut win, name);
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert_eq!(tree.find(Role::Button, "Save").unwrap().disabled, saved);
        click(&mut win, "Copy");
        assert_eq!(clipboard(cx) == copied, saved);
    }
}

#[gpui::test]
fn an_unchanged_saved_pin_only_needs_saving_again_after_new_edits(cx: &mut TestAppContext) {
    let (_dir, path) = TempSocketDir::new("saved-pin");
    let peer = saves_one_png(UnixListener::bind(&path).unwrap());
    let model = test_model(LauncherClient::with_socket(path), cx);
    edit_region(&model, cx).simulate_keystrokes("ctrl-s");
    let saved = peer.join().unwrap();
    let notice = model.read_with(cx, |m, _| m.screenshot_notice.unwrap());
    let mut view = VisualTestContext::from_window(notice, cx);
    view.run_until_parked();
    click(&mut view, "Pin");
    let mut win = pins(cx);
    for stage in 0..=2 {
        if stage == 1 {
            edit(&model, &mut win, cx).simulate_keystrokes("escape");
        } else if stage == 2 {
            let mut editor = edit(&model, &mut win, cx);
            editor.simulate_keystrokes("d");
            drag(&mut editor, (380., 280.), (420., 320.));
            click(&mut editor, "Update pin");
        }
        hover(&mut win, "Pinned screenshot 1");
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert_eq!(tree.find(Role::Button, "Save").unwrap().disabled, stage < 2);
        click(&mut win, "Copy");
        assert_eq!(clipboard(cx) == saved, stage < 2);
    }
}

#[gpui::test]
fn asking_from_a_pin_edit_keeps_the_edited_version_on_the_card(cx: &mut TestAppContext) {
    cx.update(crate::composer::bind);
    let model = test_model(LauncherClient::default(), cx);
    model.update(cx, |m, _| m.agent = crate::agent::connected_controller());
    let mut win = draft(&model, cx);
    edit(&model, &mut win, cx).simulate_keystrokes("ctrl-z ctrl-shift-a");
    assert!(model.read_with(cx, |m, _| m.screenshots.recent()[0].document.can_redo()));
    assert!(cx.read_from_clipboard().is_none());
    let handle = cx.windows().into_iter().find(|w| Some(*w) != layer(cx)).unwrap();
    let mut quote = VisualTestContext::from_window(handle, cx);
    quote.simulate_resize(size(px(800.), px(600.)));
    quote.run_until_parked();
    quote.simulate_keystrokes("escape");
    assert_eq!(model.read_with(cx, |m, _| m.agent.total_staged_quotes()), 0);
    hover(&mut win, "Pinned screenshot 1");
    click(&mut win, "Copy");
    let image = image::load_from_memory(&clipboard(cx)).unwrap().into_rgba8();
    assert_eq!(image.get_pixel(120, 90).0, super::BASE.0);
}
