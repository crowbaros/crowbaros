// SPDX-License-Identifier: MIT

use super::{FAILED, HISTORY, Panel, READ, characters, copied, history, refresh};
use crate::ui::{BAR_HEIGHT, DOCK_HEIGHT};
use gpui::{FontWeight, Role, TestAppContext, TestDispatcher, TextRun, font, px, size};

fn fit(panel: &mut Panel, width: f32, height: f32) -> crowbar_ui::TreeReport {
    let view = &mut panel.win;
    view.simulate_resize(size(px(width), px(height)));
    view.run_until_parked();
    let scale = f64::from(view.update(|w, _| w.scale_factor()));
    let report = crowbar_ui::assert_window_tree(view);
    let bottom = if height >= 196. {
        height - DOCK_HEIGHT
    } else {
        height - 4.
    };
    for c in &report.controls {
        let b = c.bounds.unwrap();
        assert!(
            !c.hidden
                && b.x0 / scale >= 4.
                && b.x1 / scale <= f64::from(width - 4.)
                && b.y0 / scale >= f64::from(BAR_HEIGHT)
                && b.y1 / scale <= f64::from(bottom),
            "{} {b:?} at {width}×{height}, scale {scale}",
            c.name,
        );
        if matches!(c.role, Role::Button | Role::ListBoxOption | Role::TextInput) {
            assert!((b.y1 - b.y0) / scale >= 26., "{} {b:?}", c.name);
        }
    }
    let frame = view.debug_bounds("Picker panel").unwrap();
    assert!(
        frame.top() >= px(BAR_HEIGHT) && frame.bottom() <= px(bottom),
        "{frame:?}"
    );
    report
}

#[gpui::test]
fn the_short_character_picker_keeps_the_selection_on_screen(cx: &mut TestAppContext) {
    let mut panel = characters(cx);
    panel.win.simulate_keystrokes("pagedown down");
    for (w, h) in [
        (213., 133.),
        (232., 145.),
        (256., 160.),
        (284., 177.),
        (320., 196.),
        (320., 200.),
        (365., 228.),
        (426., 266.),
        (512., 320.),
        (640., 400.),
        (213., 133.),
    ] {
        let report = fit(&mut panel, w, h);
        assert_eq!(
            report.find(Role::ListBoxOption, "Right single quote").unwrap().selected,
            Some(true)
        );
        assert!(report.find(Role::TextInput, "Search names or keywords").is_some());
    }
    panel.win.simulate_keystrokes("pageup enter");
    assert_eq!(copied(cx).as_deref(), Some("‘"));
}

#[gpui::test]
fn the_history_cue_and_action_keep_their_place_during_search(cx: &mut TestAppContext) {
    let (mut panel, peer) = history(cx, vec![(READ, HISTORY)]);
    peer.join().unwrap();
    for (w, h) in [(213., 133.), (320., 200.), (426., 266.), (640., 400.)] {
        let report = fit(&mut panel, w, h);
        let clear = report.find(Role::Button, "Clear history").unwrap().bounds;
        let cue = report.find(Role::Label, "Clears on lock").unwrap().bounds;
        assert!(report.find(Role::TextInput, "Search copied text").is_some());
        panel.win.simulate_input("none");
        let report = fit(&mut panel, w, h);
        assert!(report.find(Role::Status, "No matches").is_some());
        assert_eq!(report.find(Role::Label, "Clears on lock").unwrap().bounds, cue);
        assert_eq!(report.find(Role::Button, "Clear history").unwrap().bounds, clear);
        let reset = report.find(Role::Button, "Reset search").unwrap();
        let scale = panel.win.update(|window, _| window.scale_factor());
        panel
            .win
            .simulate_click(reset.center_logical(scale).unwrap(), Default::default());
        panel.win.run_until_parked();
        assert_eq!(panel.handle.read_with(cx, |p, _| p.query.clone()).unwrap(), "");
    }
    panel.win.simulate_keystrokes("down");
    let report = fit(&mut panel, 213., 133.);
    assert_eq!(
        report
            .find(Role::ListBoxOption, "Clipboard item 2, 11 characters")
            .unwrap()
            .selected,
        Some(true)
    );
    panel.win.simulate_keystrokes("enter");
    assert_eq!(copied(cx).as_deref(), Some("second\nline"));
}

#[gpui::test]
fn the_smallest_picker_keeps_failed_refresh_and_retry_visible(cx: &mut TestAppContext) {
    let (mut panel, peer) = history(cx, vec![(READ, HISTORY), (READ, FAILED)]);
    refresh(&mut panel, cx);
    peer.join().unwrap();
    for (w, h) in [(213., 133.), (320., 200.), (384., 244.)] {
        let report = fit(&mut panel, w, h);
        assert!(report.find(Role::Status, "Could not refresh history.").is_some());
        assert!(report.find(Role::Button, "Retry").is_some());
        assert!(
            report
                .find(Role::ListBoxOption, "Clipboard item 1, 5 characters")
                .unwrap()
                .disabled
        );
    }
    panel.win.simulate_keystrokes("tab");
    let report = fit(&mut panel, 213., 133.);
    let tree = crowbar_ui::capture_window_tree(&mut panel.win).unwrap();
    assert_eq!(tree.focus, report.find(Role::Button, "Retry").unwrap().id);
    assert!(report.find(Role::Status, "Enter to retry").is_some());
    panel.win.simulate_keystrokes("tab");
    let report = fit(&mut panel, 213., 133.);
    assert!(report.find(Role::Status, "Could not refresh history.").is_some());
}

#[test]
fn the_first_character_has_room_for_its_name_in_the_desktop_font() {
    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    let mut panel = characters(&mut cx);
    let view = &mut panel.win;
    view.simulate_resize(size(px(213.), px(133.)));
    view.run_until_parked();
    let name = view.debug_bounds("Picker result name").unwrap();
    let required = view.update(|w, _| {
        let mut face = font(crowbar_ui::FONT_UI);
        face.weight = FontWeight::SEMIBOLD;
        let run = TextRun {
            font: face,
            len: "Em dash".len(),
            ..Default::default()
        };
        w.text_system()
            .shape_line("Em dash".into(), px(13.5), &[run], None)
            .width()
    });
    assert!(name.size.width >= required, "{name:?} needs {required:?}");
}

#[gpui::test]
fn a_lost_choice_cannot_hide_what_enter_will_do_on_clear_history(cx: &mut TestAppContext) {
    let (mut panel, peer) = history(
        cx,
        vec![
            (READ, HISTORY),
            (READ, &[r#"{"reply":"clipboard_history","items":["replacement"]}"#]),
        ],
    );
    fit(&mut panel, 213., 133.);
    refresh(&mut panel, cx);
    peer.join().unwrap();
    let report = fit(&mut panel, 213., 133.);
    assert!(report.find(Role::Status, "Selection removed").is_some());
    panel.win.simulate_keystrokes("tab");
    let report = fit(&mut panel, 213., 133.);
    let tree = crowbar_ui::capture_window_tree(&mut panel.win).unwrap();
    assert_eq!(tree.focus, report.find(Role::Button, "Clear history").unwrap().id);
    assert!(report.find(Role::Status, "Enter clears all").is_some());
    panel.win.simulate_keystrokes("tab enter");
    assert!(copied(cx).is_none());
    panel.win.simulate_keystrokes("down enter");
    assert_eq!(copied(cx).as_deref(), Some("replacement"));
}

#[test]
fn a_compact_history_keeps_each_error_on_one_line_after_a_search_miss() {
    let platform = gpui_platform::current_platform(true);
    for (command, message) in [
        (READ, "Could not refresh history."),
        (r#"{"op":"clipboard_clear"}"#, "Clear was not confirmed."),
    ] {
        let mut cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, platform.text_system());
        cx.update(crowbar_ui::load_fonts);
        let (mut panel, peer) = history(&mut cx, vec![(READ, HISTORY), (command, FAILED)]);
        fit(&mut panel, 213., 133.);
        panel.win.simulate_input("none");
        if command == READ {
            refresh(&mut panel, &mut cx);
        } else {
            panel.win.simulate_keystrokes("tab enter");
        }
        peer.join().unwrap();
        let report = fit(&mut panel, 213., 133.);
        let status = report.find(Role::Status, message).unwrap().bounds.unwrap();
        let scale = f64::from(panel.win.update(|w, _| w.scale_factor()));
        let text = panel.win.debug_bounds("Picker message").unwrap();
        assert!(
            f64::from(f32::from(text.top())) >= status.y0 / scale
                && f64::from(f32::from(text.bottom())) <= status.y1 / scale,
            "{message} {text:?} in {status:?}"
        );
    }
}

#[gpui::test]
fn a_filtered_refresh_hides_the_clear_hint_until_the_button_works(cx: &mut TestAppContext) {
    let (mut panel, peer) = history(cx, vec![(READ, HISTORY)]);
    peer.join().unwrap();
    fit(&mut panel, 213., 133.);
    panel.win.simulate_input("none");
    panel.win.simulate_keystrokes("tab");
    let report = fit(&mut panel, 213., 133.);
    assert!(report.find(Role::Status, "Enter clears all").is_some());
    panel
        .handle
        .update(cx, |picker, _, cx| {
            assert!(picker.history.begin(crate::picker_history::Operation::Read));
            cx.notify();
        })
        .unwrap();
    let report = fit(&mut panel, 213., 133.);
    assert!(report.find(Role::Button, "Clear history").unwrap().disabled);
    assert!(report.find(Role::Status, "Refreshing history…").is_some());
    assert!(report.find(Role::Status, "Enter clears all").is_none());
    panel.win.simulate_keystrokes("enter");
    panel
        .handle
        .update(cx, |picker, w, cx| picker.finish(Ok(vec!["first".into()]), w, cx))
        .unwrap();
    let report = fit(&mut panel, 213., 133.);
    assert!(!report.find(Role::Button, "Clear history").unwrap().disabled);
    assert!(report.find(Role::Status, "Enter clears all").is_some());
}
