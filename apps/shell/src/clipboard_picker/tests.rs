// SPDX-License-Identifier: MIT

mod compact;

use super::{Kind, Picker, toggle};
use crate::{
    compositor::{CompositorClient, test_support::scripted},
    events::Event,
    launcher_client::LauncherClient,
    model::Model,
    tests::test_model,
};
use gpui::{Entity, Role, TestAppContext, VisualTestContext, WindowHandle, point, px, size};
use std::sync::Arc;

const READ: &str = r#"{"op":"clipboard_history"}"#;
const HISTORY: &[&str] = &[r#"{"reply":"clipboard_history","items":["first","second\nline","third"]}"#];

struct Panel {
    model: Entity<Model>,
    handle: WindowHandle<Picker>,
    win: VisualTestContext,
}

fn open(model: Entity<Model>, kind: Kind, cx: &mut TestAppContext) -> Panel {
    cx.update(|cx| {
        crate::ui::bind_keys(cx);
        crowbar_ui::bind_text_input_keys(cx);
        toggle(model.clone(), kind, cx);
    });
    cx.run_until_parked();
    let handle = model.read_with(cx, |m, _| m.popover::<Picker>().unwrap());
    let win = VisualTestContext::from_window(*handle, cx);
    win.simulate_resize(size(px(800.), px(600.)));
    win.run_until_parked();
    Panel { model, handle, win }
}

fn characters(cx: &mut TestAppContext) -> Panel {
    open(test_model(LauncherClient::default(), cx), Kind::Characters, cx)
}

fn history(
    cx: &mut TestAppContext,
    script: Vec<(&'static str, &'static [&'static str])>,
) -> (Panel, std::thread::JoinHandle<()>) {
    let model = test_model(LauncherClient::default(), cx);
    let (adapter, peer) = scripted(script);
    model.update(cx, |m, _| {
        m.compositor = CompositorClient::from_adapter(Arc::new(adapter));
    });
    (open(model, Kind::History, cx), peer)
}

fn copied(cx: &mut TestAppContext) -> Option<String> {
    cx.read_from_clipboard().and_then(|item| item.text())
}

#[gpui::test]
fn two_wheel_steps_before_redraw_select_the_third_character(cx: &mut TestAppContext) {
    use gpui::{PlatformInput, ScrollDelta, ScrollEvent};
    let mut panel = characters(cx);
    let position = point(px(415.), px(191.));
    panel.win.simulate_mouse_move(position, None, Default::default());
    panel.win.update(|w, cx| {
        for _ in 0..2 {
            w.dispatch_event(
                PlatformInput::Scroll(ScrollEvent {
                    position,
                    delta: ScrollDelta::Lines(point(0., -1.)),
                    ..Default::default()
                }),
                cx,
            );
        }
    });
    panel.win.simulate_keystrokes("enter");
    assert_eq!(copied(cx).as_deref(), Some("·"));
}

#[gpui::test]
fn page_keys_and_resize_keep_the_choice_in_view(cx: &mut TestAppContext) {
    let mut panel = characters(cx);
    panel.win.simulate_keystrokes("pagedown down");
    panel.win.simulate_resize(size(px(320.), px(196.)));
    panel.win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut panel.win);
    let chosen = tree.find(Role::ListBoxOption, "Right single quote").unwrap();
    assert_eq!(chosen.selected, Some(true));
    let rect = chosen.bounds.unwrap();
    let scale = f64::from(panel.win.update(|w, _| w.scale_factor()));
    assert!(rect.y0 >= 0. && rect.y1 / scale <= 196.);
    panel.win.simulate_keystrokes("pageup enter");
    assert_eq!(copied(cx).as_deref(), Some("‘"));
}

#[gpui::test]
fn refreshed_history_tracks_the_chosen_text_and_preserves_newlines(cx: &mut TestAppContext) {
    let (mut panel, peer) = history(
        cx,
        vec![
            (READ, HISTORY),
            (
                READ,
                &[r#"{"reply":"clipboard_history","items":["new","first","second\nline","third"]}"#],
            ),
        ],
    );
    panel.win.simulate_keystrokes("down");
    refresh(&mut panel, cx);
    peer.join().unwrap();
    panel.win.simulate_keystrokes("enter");
    assert_eq!(copied(cx).as_deref(), Some("second\nline"));
}

#[gpui::test]
fn a_miss_can_be_reset_without_clearing_history(cx: &mut TestAppContext) {
    let (mut panel, peer) = history(cx, vec![(READ, HISTORY)]);
    peer.join().unwrap();
    panel.win.simulate_input("zzz");
    panel.win.simulate_keystrokes("enter");
    assert!(copied(cx).is_none());
    let tree = crowbar_ui::assert_window_tree(&mut panel.win);
    assert!(tree.find(Role::Status, "No matches").is_some());
    let scale = panel.win.update(|w, _| w.scale_factor());
    let at = tree
        .find(Role::Button, "Reset search")
        .unwrap()
        .center_logical(scale)
        .unwrap();
    panel.win.simulate_mouse_move(at, None, Default::default());
    panel.win.simulate_click(at, Default::default());
    panel.win.run_until_parked();
    panel.win.simulate_keystrokes("enter");
    assert_eq!(copied(cx).as_deref(), Some("first"));
}

#[gpui::test]
fn clear_history_has_distinct_focus_and_returns_to_the_search_after_clearing(cx: &mut TestAppContext) {
    let (mut panel, peer) = history(
        cx,
        vec![
            (READ, HISTORY),
            (r#"{"op":"clipboard_clear"}"#, &[r#"{"reply":"ok"}"#]),
            (READ, &[r#"{"reply":"clipboard_history","items":[]}"#]),
        ],
    );
    panel.win.simulate_keystrokes("tab");
    let tree = crowbar_ui::capture_window_tree(&mut panel.win).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    assert_eq!(tree.focus, report.find(Role::Button, "Clear history").unwrap().id);
    assert!(!report.controls.iter().any(|c| c.selected == Some(true)));
    panel.win.simulate_keystrokes("space");
    panel.win.run_until_parked();
    peer.join().unwrap();
    let tree = crowbar_ui::capture_window_tree(&mut panel.win).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    assert!(report.find(Role::Status, "Nothing copied yet").is_some());
    assert!(report.find(Role::Button, "Clear history").is_none());
    assert_eq!(
        tree.focus,
        report.find(Role::TextInput, "Search copied text").unwrap().id
    );
    assert!(copied(cx).is_none());
}

#[gpui::test]
fn composing_text_cannot_move_or_copy_a_choice(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let mut panel = characters(cx);
    panel
        .handle
        .update(cx, |picker, w, cx| {
            picker.input.update(cx, |input, cx| {
                input.replace_and_mark_text_in_range(None, "emoji", Some(0..5), w, cx);
            });
        })
        .unwrap();
    panel.win.run_until_parked();
    let selected = |win: &mut VisualTestContext| {
        crowbar_ui::assert_window_tree(win)
            .controls
            .into_iter()
            .find(|item| item.selected == Some(true))
            .unwrap()
            .name
    };
    let composing = |win: &mut VisualTestContext| {
        crowbar_ui::assert_window_tree(win)
            .find(Role::Status, "Finish typing to choose")
            .is_some()
    };
    let before = selected(&mut panel.win);
    assert_eq!(before, "Grinning face");
    assert!(composing(&mut panel.win));
    panel.win.simulate_keystrokes("pagedown down tab enter");
    assert!(copied(cx).is_none());
    assert_eq!(selected(&mut panel.win), before);
    panel
        .handle
        .update(cx, |picker, w, cx| {
            picker.input.update(cx, |input, cx| {
                assert!(input.is_composing());
                input.unmark_text(w, cx);
            });
        })
        .unwrap();
    panel.win.run_until_parked();
    assert!(!composing(&mut panel.win));
    panel.win.simulate_keystrokes("enter");
    assert_eq!(copied(cx).as_deref(), Some("😀"));
}

#[gpui::test]
fn a_lost_selection_requires_a_new_choice(cx: &mut TestAppContext) {
    let (mut panel, peer) = history(
        cx,
        vec![
            (READ, HISTORY),
            (READ, &[r#"{"reply":"clipboard_history","items":["replacement"]}"#]),
        ],
    );
    panel.win.simulate_keystrokes("down");
    refresh(&mut panel, cx);
    peer.join().unwrap();
    panel.win.simulate_keystrokes("enter");
    assert!(copied(cx).is_none());
    panel.win.simulate_keystrokes("down enter");
    assert_eq!(copied(cx).as_deref(), Some("replacement"));
}

#[gpui::test]
fn a_modified_space_on_clear_does_not_send_a_request(cx: &mut TestAppContext) {
    let (mut panel, peer) = history(cx, vec![(READ, HISTORY)]);
    peer.join().unwrap();
    panel.win.simulate_keystrokes("tab shift-space");
    panel.win.run_until_parked();
    assert!(panel.handle.read_with(cx, |v, _| v.history.can_copy()).unwrap());
}

#[gpui::test]
fn clicking_a_previous_page_during_navigation_cannot_copy_its_text(cx: &mut TestAppContext) {
    use gpui::{MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput};
    let mut panel = characters(cx);
    let position = point(px(414.), px(190.));
    panel.win.simulate_mouse_move(position, None, Default::default());
    panel.win.update(|w, cx| {
        let view = w.root::<Picker>().unwrap().unwrap();
        for _ in 0..7 {
            view.update(cx, |v, cx| v.step(1, w, cx));
        }
        w.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                position,
                button: MouseButton::Left,
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        w.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                position,
                button: MouseButton::Left,
                modifiers: Default::default(),
                click_count: 1,
            }),
            cx,
        );
    });
    assert!(copied(cx).is_none());
    panel.win.simulate_keystrokes("enter");
    assert_eq!(copied(cx).as_deref(), Some("’"));
}

const FAILED: &[&str] = &[r#"{"reply":"error","message":"unavailable"}"#];

fn refresh(panel: &mut Panel, cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::handle_events(&panel.model, vec![Event::ClipboardChanged], cx);
    });
    panel.win.run_until_parked();
}

#[gpui::test]
fn retry_reads_the_list_without_repeating_an_unconfirmed_clear(cx: &mut TestAppContext) {
    let (mut panel, peer) = history(
        cx,
        vec![
            (READ, HISTORY),
            (r#"{"op":"clipboard_clear"}"#, FAILED),
            (READ, HISTORY),
        ],
    );
    panel.win.simulate_keystrokes("tab enter");
    let report = crowbar_ui::assert_window_tree(&mut panel.win);
    assert!(report.find(Role::Status, "Clear was not confirmed.").is_some());
    assert!(report.find(Role::Button, "Retry").is_some());
    assert!(report.find(Role::Button, "Clear history").is_none());
    let item = report
        .find(Role::ListBoxOption, "Clipboard item 1, 5 characters")
        .unwrap();
    assert!(item.disabled);
    panel.win.simulate_keystrokes("enter");
    assert!(copied(cx).is_none());
    panel.win.simulate_keystrokes("tab enter");
    let report = crowbar_ui::assert_window_tree(&mut panel.win);
    assert!(report.find(Role::Button, "Clear history").is_some());
    peer.join().unwrap();
    panel.win.simulate_keystrokes("enter");
    assert_eq!(copied(cx).as_deref(), Some("first"));
}

#[gpui::test]
fn automatic_recovery_does_not_give_clear_the_focus_from_retry(cx: &mut TestAppContext) {
    let (mut panel, peer) = history(cx, vec![(READ, HISTORY), (READ, FAILED), (READ, HISTORY)]);
    refresh(&mut panel, cx);
    panel.win.simulate_keystrokes("tab");
    let tree = crowbar_ui::capture_window_tree(&mut panel.win).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    assert_eq!(tree.focus, report.find(Role::Button, "Retry").unwrap().id);
    refresh(&mut panel, cx);
    peer.join().unwrap();
    let tree = crowbar_ui::capture_window_tree(&mut panel.win).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    assert!(report.find(Role::Button, "Clear history").is_some());
    assert_eq!(
        tree.focus,
        report.find(Role::TextInput, "Search copied text").unwrap().id
    );
}

#[gpui::test]
fn a_failed_first_read_offers_retry_and_does_not_report_empty_history(cx: &mut TestAppContext) {
    let (mut panel, peer) = history(cx, vec![(READ, FAILED), (READ, HISTORY)]);
    let report = crowbar_ui::assert_window_tree(&mut panel.win);
    assert!(report.find(Role::Status, "Could not read history.").is_some());
    assert!(report.find(Role::Status, "Nothing copied yet").is_none());
    panel.win.simulate_keystrokes("tab space");
    let tree = crowbar_ui::capture_window_tree(&mut panel.win).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    assert!(
        report
            .find(Role::ListBoxOption, "Clipboard item 2, 11 characters")
            .is_some()
    );
    assert!(tree.nodes.iter().all(|(_, node)| {
        [node.label(), node.value()]
            .into_iter()
            .flatten()
            .all(|text| !["first", "second", "third"].iter().any(|s| text.contains(s)))
    }));
    peer.join().unwrap();
}

#[gpui::test]
fn a_short_desktop_keeps_the_panel_between_the_bar_and_dock(cx: &mut TestAppContext) {
    let mut panel = characters(cx);
    for (height, rows) in [(480., 6), (440., 5), (420., 4), (320., 2)] {
        panel.win.simulate_resize(size(px(640.), px(height)));
        panel.win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(&mut panel.win);
        let scale = f64::from(panel.win.update(|w, _| w.scale_factor()));
        let items: Vec<_> = tree.controls.iter().filter(|c| c.role == Role::ListBoxOption).collect();
        let start = tree
            .find(Role::Heading, "Characters & emoji")
            .unwrap()
            .bounds
            .unwrap()
            .y0
            / scale;
        let end = items.last().unwrap().bounds.unwrap().y1 / scale + f64::from(super::view::FOOTER);
        assert!(start >= f64::from(crate::ui::BAR_HEIGHT), "{height}: {start}");
        assert!(end <= f64::from(height - crate::ui::DOCK_HEIGHT), "{height}: {end}");
        assert_eq!(items.len(), rows);
    }
}

#[gpui::test]
fn wheel_input_rounds_to_the_nearest_row_and_stops_at_the_edges(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollEvent};
    let mut panel = characters(cx);
    let position = point(px(415.), px(191.));
    panel.win.simulate_mouse_move(position, None, Default::default());
    let mut scroll = |delta, control| {
        panel.win.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), px(delta))),
            modifiers: gpui::Modifiers {
                control,
                ..Default::default()
            },
            ..Default::default()
        });
        panel.handle.read_with(cx, |picker, _| picker.first).unwrap()
    };
    assert_eq!(scroll(100., false), 0);
    assert_eq!(scroll(-35., false), 1);
    assert_eq!(scroll(-11., true), 1);
    assert_eq!(scroll(-13., false), 1);
    assert_eq!(scroll(-13., false), 2);
    assert_eq!(scroll(1000., false), 0);
}

#[gpui::test]
fn releasing_a_press_after_a_new_copy_arrives_does_not_copy_it(cx: &mut TestAppContext) {
    use gpui::MouseButton;
    let (mut panel, peer) = history(
        cx,
        vec![
            (READ, HISTORY),
            (
                READ,
                &[r#"{"reply":"clipboard_history","items":["new","first","second\nline","third"]}"#],
            ),
        ],
    );
    let scale = panel.win.update(|w, _| w.scale_factor());
    let row = crowbar_ui::assert_window_tree(&mut panel.win)
        .find(Role::ListBoxOption, "Clipboard item 1, 5 characters")
        .unwrap()
        .center_logical(scale)
        .unwrap();
    panel.win.simulate_mouse_move(row, None, Default::default());
    panel
        .win
        .simulate_mouse_down(row, MouseButton::Left, Default::default());
    refresh(&mut panel, cx);
    peer.join().unwrap();
    panel.win.simulate_mouse_up(row, MouseButton::Left, Default::default());
    assert!(copied(cx).is_none());
    panel.win.simulate_keystrokes("enter");
    assert_eq!(copied(cx).as_deref(), Some("first"));
}

#[gpui::test]
fn releasing_retry_after_a_read_does_not_clear_the_result(cx: &mut TestAppContext) {
    use gpui::MouseButton;
    let (mut panel, peer) = history(cx, vec![(READ, FAILED), (READ, HISTORY)]);
    let scale = panel.win.update(|w, _| w.scale_factor());
    let retry = crowbar_ui::assert_window_tree(&mut panel.win)
        .find(Role::Button, "Retry")
        .unwrap()
        .center_logical(scale)
        .unwrap();
    panel.win.simulate_mouse_move(retry, None, Default::default());
    panel
        .win
        .simulate_mouse_down(retry, MouseButton::Left, Default::default());
    refresh(&mut panel, cx);
    peer.join().unwrap();
    panel
        .win
        .simulate_mouse_up(retry, MouseButton::Left, Default::default());
    assert!(panel.handle.read_with(cx, |v, _| v.history.can_copy()).unwrap());
}

#[gpui::test]
fn a_new_match_after_an_empty_refresh_still_needs_a_choice(cx: &mut TestAppContext) {
    let (mut panel, peer) = history(
        cx,
        vec![
            (
                READ,
                &[r#"{"reply":"clipboard_history","items":["ticket X","ticket A"]}"#],
            ),
            (READ, &[r#"{"reply":"clipboard_history","items":["unrelated"]}"#]),
            (
                READ,
                &[r#"{"reply":"clipboard_history","items":["ticket B","unrelated"]}"#],
            ),
        ],
    );
    panel.win.simulate_input("ticket");
    panel.win.simulate_keystrokes("down");
    refresh(&mut panel, cx);
    assert!(
        crowbar_ui::assert_window_tree(&mut panel.win)
            .find(Role::Status, "No matches")
            .is_some()
    );
    refresh(&mut panel, cx);
    peer.join().unwrap();
    panel.win.simulate_keystrokes("enter");
    assert!(copied(cx).is_none());
    let report = crowbar_ui::assert_window_tree(&mut panel.win);
    assert!(!report.controls.iter().any(|item| item.selected == Some(true)));
    panel.win.simulate_keystrokes("down enter");
    assert_eq!(copied(cx).as_deref(), Some("ticket B"));
}

#[gpui::test]
fn a_refresh_keeps_focus_on_clear_while_it_remains_available(cx: &mut TestAppContext) {
    let (mut panel, peer) = history(cx, vec![(READ, HISTORY), (READ, HISTORY)]);
    panel.win.simulate_keystrokes("tab");
    refresh(&mut panel, cx);
    peer.join().unwrap();
    let tree = crowbar_ui::capture_window_tree(&mut panel.win).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    assert_eq!(tree.focus, report.find(Role::Button, "Clear history").unwrap().id);
    assert!(!report.controls.iter().any(|c| c.selected == Some(true)));
}

#[gpui::test]
fn scrolling_after_a_choice_disappears_waits_for_an_explicit_selection(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollEvent};
    let (mut panel, peer) = history(
        cx,
        vec![
            (READ, HISTORY),
            (
                READ,
                &[r#"{"reply":"clipboard_history","items":["a","b","c","d","e","f","g","h"]}"#],
            ),
        ],
    );
    refresh(&mut panel, cx);
    peer.join().unwrap();
    let position = point(px(415.), px(191.));
    panel.win.simulate_mouse_move(position, None, Default::default());
    panel.win.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Lines(point(0., -2.)),
        ..Default::default()
    });
    panel.win.simulate_keystrokes("enter");
    assert!(copied(cx).is_none());
    panel.win.simulate_keystrokes("down enter");
    assert_eq!(copied(cx).as_deref(), Some("c"));
}

#[gpui::test]
fn refreshing_a_scrolled_list_keeps_the_chosen_text_in_its_visible_slot(cx: &mut TestAppContext) {
    let (mut panel, peer) = history(
        cx,
        vec![
            (
                READ,
                &[r#"{"reply":"clipboard_history","items":["a","b","c","d","e","f","g","h","i","j","k","l","m"]}"#],
            ),
            (
                READ,
                &[
                    r#"{"reply":"clipboard_history","items":["new","a","b","c","d","e","f","g","h","i","j","k","l","m"]}"#,
                ],
            ),
        ],
    );
    let slot = |win: &mut VisualTestContext| {
        crowbar_ui::assert_window_tree(win)
            .controls
            .into_iter()
            .filter(|item| item.role == Role::ListBoxOption)
            .position(|item| item.selected == Some(true))
    };
    panel.win.simulate_keystrokes("pagedown down");
    assert_eq!(slot(&mut panel.win), Some(1));
    refresh(&mut panel, cx);
    peer.join().unwrap();
    assert_eq!(slot(&mut panel.win), Some(1));
    panel.win.simulate_keystrokes("enter");
    assert_eq!(copied(cx).as_deref(), Some("h"));
}

#[gpui::test]
fn clicking_the_search_icon_takes_focus_off_clear(cx: &mut TestAppContext) {
    let (mut panel, peer) = history(cx, vec![(READ, HISTORY)]);
    peer.join().unwrap();
    panel.win.simulate_keystrokes("tab");
    let icon = point(px(168.), px(136.));
    panel.win.simulate_mouse_move(icon, None, Default::default());
    panel.win.simulate_click(icon, Default::default());
    let tree = crowbar_ui::capture_window_tree(&mut panel.win).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    assert_eq!(
        tree.focus,
        report.find(Role::TextInput, "Search copied text").unwrap().id
    );
    panel.win.simulate_input("third");
    panel.win.simulate_keystrokes("enter");
    assert_eq!(copied(cx).as_deref(), Some("third"));
}

#[test]
fn the_picker_grows_its_rows_and_stays_between_the_bar_and_dock_at_every_text_size() {
    use crate::ui::{DOCK_HEIGHT, bar_strip, text_sizes};

    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    let mut panel = characters(&mut cx);
    let scale = f64::from(panel.win.update(|w, _| w.scale_factor()));
    for (width, height) in [(800., 600.), (640., 400.), (320., 200.)] {
        let mut rows = Vec::new();
        for pixels in text_sizes::WALK {
            let p = text_sizes::set(&panel.model, pixels, &mut panel.win);
            let text = p.text_size();
            panel.win.simulate_resize(size(px(width), px(height)));
            panel.win.run_until_parked();
            let report = crowbar_ui::assert_window_tree(&mut panel.win);
            text_sizes::assert_apart(
                &mut panel.win,
                &report,
                &[
                    Role::Button,
                    Role::ListBoxOption,
                    Role::TextInput,
                    Role::Heading,
                    Role::Status,
                ],
            );
            let frame = panel.win.debug_bounds("Picker panel").unwrap();
            let bottom = if height >= text.grow(196.) {
                height - DOCK_HEIGHT
            } else {
                height - 4.
            };
            assert!(
                frame.top() >= px(bar_strip(text, width)) && frame.bottom() <= px(bottom),
                "{pixels} at {width} × {height}: {frame:?}"
            );
            let options: Vec<_> = report
                .controls
                .iter()
                .filter(|c| c.role == Role::ListBoxOption && !c.hidden)
                .map(|c| c.bounds.unwrap())
                .collect();
            assert!(!options.is_empty(), "{pixels} at {width} × {height}");
            let line = text_sizes::line(p.interface.px(13.5));
            let name = panel.win.debug_bounds("Picker result name").unwrap();
            assert_eq!(name.size.height, line, "{pixels}");
            let glyph = f64::from(f32::from(p.interface.px(20.))) * scale;
            for row in &options {
                assert!(
                    row.height() >= f64::from(f32::from(line)) * scale && row.height() >= glyph,
                    "{pixels}: {row:?}"
                );
                assert!(
                    row.y0 >= f64::from(f32::from(frame.top())) * scale
                        && row.y1 <= f64::from(f32::from(frame.bottom())) * scale
                );
            }
            rows.push(options[0].height());
        }
        assert!(text_sizes::grows(&rows), "{width} × {height}: {rows:?}");
    }
}
