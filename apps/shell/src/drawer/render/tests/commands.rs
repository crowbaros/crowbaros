// SPDX-License-Identifier: MIT
use super::{child_drawer, click_drawer_control, projects};
use crate::agent::{AgentEvent, types::CommandInfo};
use crate::drawer::AgentSurface;
use gpui::{Focusable, TestAppContext, px, size};

#[gpui::test]
fn inline_commands_complete_at_the_caret_with_tab_or_click_and_keep_focus(cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    model.update(cx, |m, _| {
        m.agent.handle_event(AgentEvent::Commands {
            thread: Some("parent".into()),
            instance: None,
            commands: vec![CommandInfo {
                name: "review".into(),
                ..Default::default()
            }],
            known: true,
        });
    });
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(427.), px(960.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    for (before, after, click) in [
        ("Please ", " before lunch", false),
        ("Please ", "", true),
        ("Check this.\nRésumé ", " src/main.rs", true),
        ("", " before lunch", false),
    ] {
        win.simulate_keystrokes("ctrl-a");
        win.simulate_input(&format!("{before}{after}"));
        for _ in after.chars() {
            win.simulate_keystrokes("left");
        }
        win.simulate_input("/rev");
        win.run_until_parked();
        assert!(
            projects::control_bounds(&view, win, "command:review").is_some(),
            "{before:?} {after:?}"
        );
        if click {
            click_drawer_control(&view, win, "command:review");
        } else {
            win.simulate_keystrokes("tab");
        }
        win.run_until_parked();
        let completed = if after.is_empty() { "/review " } else { "/review" };
        let expected = format!("{before}{completed}{after}");
        win.update(|w, cx| {
            let agent = &model.read(cx).agent;
            let input = view.read(cx).input.read(cx);
            assert_eq!(agent.current_draft(), expected);
            assert_eq!(input.text(), expected);
            assert_eq!(input.cursor_offset(), before.len() + completed.len());
            assert!(input.focus_handle(cx).is_focused(w));
            assert!(agent.menu().is_none());
            assert!(!agent.state().sending());
        });
    }
    win.simulate_keystrokes("left");
    win.run_until_parked();
    assert!(projects::control_bounds(&view, win, "command:review").is_some());
    win.simulate_keystrokes("shift-left");
    win.run_until_parked();
    assert!(model.read_with(win, |m, _| m.agent.menu().is_none()));
    win.simulate_keystrokes("right escape");
    win.run_until_parked();
    assert!(model.read_with(win, |m, _| m.agent.menu().is_none()
        && m.agent.current_draft() == "/review before lunch"));
}

#[gpui::test]
fn inline_commands_pick_delete_explicitly_and_escape_keeps_the_surrounding_draft(cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(427.), px(960.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("Keep /del this");
    win.simulate_keystrokes("left left left left left");
    win.run_until_parked();
    assert!(!model.read_with(win, |m, _| m.agent.confirm_delete()));
    click_drawer_control(&view, win, "command:delete");
    assert!(model.read_with(win, |m, _| m.agent.confirm_delete()));
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    win.update(|_, cx| {
        let agent = &model.read(cx).agent;
        assert_eq!(agent.state().thread(), Some("parent"));
        assert!(!agent.confirm_delete());
        assert_eq!(agent.current_draft(), "Keep  this");
        assert_eq!(view.read(cx).input.read(cx).cursor_offset(), "Keep ".len());
    });
}

#[gpui::test]
fn vertical_motion_over_stop_does_not_arm_an_action(cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(427.), px(960.)));
    projects::deliver(
        &view,
        win,
        serde_json::json!({"event":"message","thread":"parent","turn":2,"text":"Read this"}),
    );
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    let draft = "First /stop\nA longer second line";
    win.simulate_input(draft);
    win.run_until_parked();
    win.simulate_keystrokes("up");
    win.run_until_parked();
    assert!(projects::control_bounds(&view, win, "command:stop").is_some());
    assert!(model.read_with(win, |m, _| m.agent.menu().unwrap().enter_sends));
    win.simulate_keystrokes("down");
    win.run_until_parked();
    assert_eq!(
        view.read_with(win, |v, cx| v.input.read(cx).cursor_offset()),
        draft.len()
    );
    win.simulate_keystrokes("up");
    win.run_until_parked();
    assert!(model.read_with(win, |m, _| m.agent.menu().unwrap().enter_sends));
}

#[gpui::test]
fn empty_lists_let_arrows_move_between_lines(cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(427.), px(960.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("First line\n/zzzzzz");
    win.run_until_parked();
    assert!(model.read_with(win, |m, _| m.agent.menu().unwrap().items.is_empty()));
    win.simulate_keystrokes("up");
    win.run_until_parked();
    assert!(view.read_with(win, |v, cx| v.input.read(cx).cursor_offset()) <= "First line".len());
}

#[gpui::test]
fn the_send_button_cannot_run_archive_even_after_the_list_closes(cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(427.), px(960.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("/archive ");
    win.run_until_parked();
    projects::assert_send(win, false, "Press Enter to use this drawer command");
    win.simulate_keystrokes("left left");
    win.run_until_parked();
    projects::assert_send(win, false, "Choose an item or press Escape");
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    projects::assert_send(win, false, "Press Enter to use this drawer command");
    win.simulate_keystrokes("ctrl-a");
    win.simulate_input("Read /archive");
    win.run_until_parked();
    projects::assert_send(win, true, "Send message · Enter");
}

#[gpui::test]
fn command_lookup_the_send_button_cannot_change_access_while_editing_a_mode(cx: &mut TestAppContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    let model = child_drawer(cx);
    let (view, win) =
        cx.add_window_view(|_, cx| AgentSurface::new(model.clone(), "Virtual-1".into(), 0., 1080., false, cx));
    win.simulate_resize(size(px(427.), px(960.)));
    win.update(|w, cx| w.focus(&view.read(cx).input.focus_handle(cx), cx));
    win.simulate_input("/mode full-access");
    for _ in "e full-access".chars() {
        win.simulate_keystrokes("left");
    }
    win.run_until_parked();
    assert_eq!(
        view.read_with(win, |v, cx| v.input.read(cx).cursor_offset()),
        "/mod".len()
    );
    projects::assert_send(win, false, "Press Enter to use this drawer command");
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    projects::assert_send(win, false, "Press Enter to use this drawer command");
}
