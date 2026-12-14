// SPDX-License-Identifier: MIT
use super::{CalendarMonth, CalendarPopover, toggle};
use crate::{launcher_client::LauncherClient, model::Model, tests::test_model};
use gpui::{Entity, Role, TestAppContext, VisualTestContext, px, size};

fn open(model: &Entity<Model>, cx: &mut TestAppContext) -> VisualTestContext {
    cx.update(|cx| toggle(model.clone(), cx));
    let handle = model.read_with(cx, |m, _| m.popover::<CalendarPopover>().unwrap());
    let win = VisualTestContext::from_window(*handle, cx);
    win.simulate_resize(size(px(800.), px(600.)));
    win.run_until_parked();
    win
}

fn calendar(cx: &mut TestAppContext) -> (Entity<Model>, VisualTestContext) {
    cx.update(crate::ui::bind_keys);
    let model = test_model(LauncherClient::default(), cx);
    let win = open(&model, cx);
    (model, win)
}

fn focused(win: &mut VisualTestContext, role: Role, name: &str) {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    let item = report
        .find(role, name)
        .unwrap_or_else(|| panic!("Missing {name} in {report:?}"));
    assert_eq!(tree.focus, item.id, "{name}");
    assert!(!item.hidden && !item.disabled && item.bounds.is_some(), "{item:?}");
}

#[gpui::test]
fn browsing_months_offers_a_direct_return_to_today(cx: &mut TestAppContext) {
    let (_, mut win) = calendar(cx);
    let current = CalendarMonth::current();
    win.simulate_keystrokes("right");
    let away = crowbar_ui::assert_window_tree(&mut win);
    assert!(away.find(Role::Heading, &current.next().title()).is_some());
    assert!(away.find(Role::Button, "Today").is_some());
    win.simulate_keystrokes("home");
    let back = crowbar_ui::assert_window_tree(&mut win);
    assert!(back.find(Role::Heading, &current.title()).is_some());
    assert!(back.find(Role::Button, "Today").is_none());
    win.simulate_keystrokes("tab");
    focused(&mut win, Role::Button, "Previous month");
    win.simulate_keystrokes("enter");
    focused(&mut win, Role::Button, "Previous month");
    win.simulate_keystrokes("shift-tab");
    focused(&mut win, Role::Button, "Today");
    win.simulate_keystrokes("space tab tab");
    focused(&mut win, Role::Button, "Next month");
    win.simulate_keystrokes("enter");
    assert!(
        crowbar_ui::assert_window_tree(&mut win)
            .find(Role::Heading, &current.next().title())
            .is_some()
    );
}

#[gpui::test]
fn choose_start_close_pause_resume_and_reset_from_the_keyboard(cx: &mut TestAppContext) {
    let (model, mut win) = calendar(cx);
    win.simulate_keystrokes("tab tab tab");
    focused(&mut win, Role::RadioButton, "5 minutes");
    win.simulate_keystrokes("right");
    focused(&mut win, Role::RadioButton, "10 minutes");
    assert_eq!(model.read_with(cx, |m, _| m.timer.preset_secs), 600);
    let month = CalendarMonth::current().title();
    assert!(
        crowbar_ui::assert_window_tree(&mut win)
            .find(Role::Heading, &month)
            .is_some()
    );
    win.simulate_keystrokes("tab");
    focused(&mut win, Role::Button, "Start");
    win.simulate_keystrokes("space");
    focused(&mut win, Role::Button, "Pause");
    assert!(
        crowbar_ui::assert_window_tree(&mut win)
            .find(Role::RadioButton, "5 minutes")
            .is_none()
    );
    win.simulate_keystrokes("escape");
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
    let mut win = open(&model, cx);
    win.simulate_keystrokes("shift-tab");
    focused(&mut win, Role::Button, "Pause");
    win.simulate_keystrokes("enter");
    focused(&mut win, Role::Button, "Resume");
    win.simulate_keystrokes("space");
    focused(&mut win, Role::Button, "Pause");
    win.simulate_keystrokes("shift-tab");
    focused(&mut win, Role::Button, "Reset");
    win.simulate_keystrokes("enter");
    focused(&mut win, Role::RadioButton, "10 minutes");
    let idle = crowbar_ui::assert_window_tree(&mut win);
    assert!(idle.find(Role::Button, "Reset").is_none());
    assert!(idle.find(Role::Button, "Start").is_some());
}

#[gpui::test]
fn the_bar_keeps_the_clock_centered_and_the_running_timer_visible(cx: &mut TestAppContext) {
    let (model, mut win) = calendar(cx);
    model.update(cx, |model, _| model.clock = "Mon, Dec 14 · 16:40".into());
    let (_, bar) = cx.add_window_view(|_, _| crate::chrome::Bar { model: model.clone() });
    bar.simulate_resize(size(px(800.), px(24.)));
    let scale = bar.update(|w, _| w.scale_factor());
    let clock = |bar: &mut VisualTestContext| {
        let tree = crowbar_ui::assert_window_tree(bar);
        tree.find(Role::Button, "Calendar, Mon, Dec 14 · 16:40")
            .unwrap()
            .center_logical(scale)
            .unwrap()
    };
    let before = clock(bar);
    assert!((f32::from(before.x) - 400.).abs() < 1., "{before:?}");
    win.simulate_keystrokes("shift-tab enter escape");
    assert_eq!(clock(bar), before);
    let report = crowbar_ui::assert_window_tree(bar);
    let timer = report.find(Role::Button, "Timer running, 05:00").unwrap();
    assert!(!timer.hidden);
    let point = timer.center_logical(scale).unwrap();
    assert!(point.x > before.x && point.x < px(685.), "{point:?}");
    bar.simulate_click(point, Default::default());
    bar.run_until_parked();
    assert!(model.read_with(bar, |m, _| m.popover::<CalendarPopover>().is_some()));
}
