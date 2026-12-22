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
    model.update(cx, |model, _| model.clock = "Mon, Dec 14 · 4:40 PM".into());
    let (_, bar) = cx.add_window_view(|_, _| crate::chrome::Bar { model: model.clone() });
    bar.simulate_resize(size(px(800.), px(24.)));
    let scale = bar.update(|w, _| w.scale_factor());
    let clock = |bar: &mut VisualTestContext| {
        let tree = crowbar_ui::assert_window_tree(bar);
        tree.find(Role::Button, "Calendar, Mon, Dec 14 · 4:40 PM")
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
    bar.simulate_mouse_move(point, None, Default::default());
    bar.run_until_parked();
    let hover = bar.update(|w, _| w.painted_quads().len());
    bar.executor().advance_clock(std::time::Duration::from_secs(2));
    bar.run_until_parked();
    assert_eq!(
        bar.update(|w, _| w.painted_quads().len()),
        hover,
        "Hover should leave the live countdown uncovered"
    );
    bar.simulate_click(point, Default::default());
    bar.run_until_parked();
    assert!(model.read_with(bar, |m, _| m.popover::<CalendarPopover>().is_some()));
}

fn click(win: &mut VisualTestContext, role: Role, name: &str) {
    let scale = win.update(|w, _| w.scale_factor());
    let report = crowbar_ui::assert_window_tree(win);
    let target = report
        .find(role, name)
        .unwrap_or_else(|| panic!("Missing {name} in {report:?}"));
    assert!(!target.hidden);
    win.simulate_click(target.center_logical(scale).unwrap(), Default::default());
    win.run_until_parked();
}

#[gpui::test]
fn the_timer_survives_dismissal_and_can_restart_after_finishing(cx: &mut TestAppContext) {
    use std::time::Duration;
    let (model, mut win) = calendar(cx);
    let bar = cx.add_window(|_, _| crate::chrome::Bar { model: model.clone() });
    let mut strip = VisualTestContext::from_window(*bar, cx);
    strip.simulate_resize(size(px(640.), px(24.)));
    click(&mut win, Role::RadioButton, "1 minute");
    click(&mut win, Role::Button, "Start");
    cx.executor().advance_clock(Duration::from_millis(3320));
    cx.update(|cx| crate::tick(&model, bar, cx));
    assert!(
        crowbar_ui::assert_window_tree(&mut win)
            .find(Role::Timer, "Running, 00:57")
            .is_some()
    );
    click(&mut win, Role::Button, "Pause");
    win.simulate_mouse_down(
        gpui::point(px(60.), px(60.)),
        gpui::MouseButton::Left,
        Default::default(),
    );
    win.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
    cx.executor().advance_clock(Duration::from_secs(120));
    cx.update(|cx| crate::tick(&model, bar, cx));
    click(&mut strip, Role::Button, "Timer paused, 00:57");
    let current = model.read_with(cx, |m, _| m.popover::<CalendarPopover>().unwrap());
    let mut win = VisualTestContext::from_window(*current, cx);
    win.simulate_resize(size(px(640.), px(480.)));
    click(&mut win, Role::Button, "Resume");
    win.simulate_keystrokes("escape");
    model.update(cx, |m, _| m.clock.clear());
    cx.executor().advance_clock(Duration::from_secs(57));
    cx.update(|cx| crate::tick(&model, bar, cx));
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
    click(&mut strip, Role::Button, "Timer complete");
    let handle = model.read_with(cx, |m, _| m.popover::<CalendarPopover>().unwrap());
    let mut win = VisualTestContext::from_window(*handle, cx);
    win.simulate_resize(size(px(640.), px(480.)));
    assert!(
        crowbar_ui::assert_window_tree(&mut win)
            .find(Role::Timer, "Timer complete, 00:00")
            .is_some()
    );
    click(&mut win, Role::Button, "Restart");
    assert!(
        crowbar_ui::assert_window_tree(&mut win)
            .find(Role::Timer, "Running, 01:00")
            .is_some()
    );
    click(&mut win, Role::Button, "Reset");
    win.simulate_keystrokes("escape");
    assert!(
        crowbar_ui::assert_window_tree(&mut strip)
            .controls
            .iter()
            .all(|c| !c.name.starts_with("Timer"))
    );
}

#[gpui::test]
fn short_panels_follow_focus_between_timer_and_month_header(cx: &mut TestAppContext) {
    let (_, mut win) = calendar(cx);
    win.simulate_keystrokes("shift-tab");
    win.simulate_resize(size(px(320.), px(196.)));
    win.run_until_parked();
    focused(&mut win, Role::Button, "Start");
    win.simulate_keystrokes("shift-tab left");
    focused(&mut win, Role::RadioButton, "1 minute");
    win.simulate_keystrokes("up");
    focused(&mut win, Role::RadioButton, "25 minutes");
    win.simulate_keystrokes("tab enter");
    focused(&mut win, Role::Button, "Pause");
    win.simulate_keystrokes("tab");
    focused(&mut win, Role::Button, "Previous month");
    win.simulate_keystrokes("enter shift-tab");
    focused(&mut win, Role::Button, "Today");
    win.simulate_keystrokes("right tab");
    focused(&mut win, Role::Button, "Previous month");
    win.simulate_keystrokes("shift-tab");
    focused(&mut win, Role::Button, "Pause");
}

#[gpui::test]
fn calendar_names_the_dates_on_both_sides_of_a_month_boundary(cx: &mut TestAppContext) {
    let (_, mut win) = calendar(cx);
    let today = chrono::Local::now().date_naive();
    let current = crowbar_ui::assert_window_tree(&mut win);
    assert!(
        current
            .find(Role::Cell, &format!("Today, {}", today.format("%A, %B %-d, %Y")))
            .is_some()
    );
    click(&mut win, Role::Button, "Next month");
    let tree = crowbar_ui::assert_window_tree(&mut win);
    let next = CalendarMonth::current().next();
    for month in [next, next.next()] {
        let date = chrono::NaiveDate::from_ymd_opt(month.year, month.month, 1).unwrap();
        let name = date.format("%A, %B %-d, %Y").to_string();
        assert!(tree.find(Role::Cell, &name).is_some(), "{name}");
    }
}

#[gpui::test]
fn compact_bar_reserves_the_timer_and_stop_button_while_working(cx: &mut TestAppContext) {
    use crate::agent::{AgentEvent, Mark};
    cx.update(crowbar_ui::load_fonts);
    let (model, mut win) = calendar(cx);
    model.update(cx, |m, _| {
        m.clock = "Wed, Sep 30 · 11:59 PM".into();
        let _ = m.agent.handle_event(AgentEvent::Activity {
            working: vec!["notes".into()],
            waiting: Vec::new(),
        });
        assert_eq!(m.agent.state().mark(), Mark::Working);
        assert!(m.agent.state().mark_shows_stop());
    });
    let handle = cx.add_window(|_, _| crate::chrome::Bar { model: model.clone() });
    let mut bar = VisualTestContext::from_window(*handle, cx);
    bar.simulate_resize(size(px(640.), px(24.)));
    win.simulate_keystrokes("shift-tab enter escape");
    for (label, minimum) in [("Timer running, 05:00", 52.), ("Timer complete", 42.)] {
        let scale = f64::from(bar.update(|w, _| w.scale_factor()));
        let report = crowbar_ui::assert_window_tree(&mut bar);
        let clock = report
            .find(Role::Button, "Calendar, Wed, Sep 30 · 11:59 PM")
            .unwrap_or_else(|| panic!("{label} {report:?}"))
            .bounds
            .unwrap();
        assert!((f64::midpoint(clock.x0, clock.x1) / scale - 320.).abs() < 4.);
        let timer = report.find(Role::Button, label).unwrap();
        assert!(!timer.hidden, "{timer:?}");
        let rect = timer.bounds.unwrap();
        assert!(
            rect.width() / scale >= minimum,
            "{label} clipped to {}px",
            rect.width() / scale
        );
        assert!(rect.x1 <= clock.x0 || rect.x0 >= clock.x1);
        let stop = model
            .read_with(cx, |m, _| m.agent_view.lock().unwrap().mark_stop.clone())
            .unwrap();
        assert!(
            stop.w >= 35. && f64::from(stop.x) > rect.x1 / scale && stop.x + stop.w <= 640.,
            "{stop:?}"
        );
        model.update(cx, |m, cx| {
            m.timer
                .tick(cx.background_executor().now() + std::time::Duration::from_secs(301));
            cx.refresh_windows();
        });
    }
    click(&mut bar, Role::Button, "Timer complete");
    assert!(model.read_with(cx, |m, _| m.popover::<CalendarPopover>().is_some()));
}

#[gpui::test]
fn a_month_shortcut_shows_the_browsed_month_in_a_short_panel(cx: &mut TestAppContext) {
    let (_, mut win) = calendar(cx);
    win.simulate_resize(size(px(320.), px(196.)));
    win.simulate_keystrokes("shift-tab");
    focused(&mut win, Role::Button, "Start");
    win.simulate_keystrokes("right");
    let report = crowbar_ui::assert_window_tree(&mut win);
    assert!(
        !report
            .find(Role::Heading, &CalendarMonth::current().next().title())
            .unwrap()
            .hidden
    );
    win.simulate_keystrokes("left tab");
    focused(&mut win, Role::Button, "Previous month");
}

fn fully_visible(win: &mut VisualTestContext, role: Role, name: &str, min_width: f64, min_height: f64) {
    let scale = f64::from(win.update(|w, _| w.scale_factor()));
    let report = crowbar_ui::assert_window_tree(win);
    let item = report.find(role, name).unwrap_or_else(|| panic!("Missing {name}"));
    assert!(!item.hidden, "{name} is hidden");
    let bounds = item.bounds.unwrap();
    assert!(
        bounds.width() / scale >= min_width && bounds.height() / scale >= min_height,
        "{item:?} at {scale}x"
    );
}

#[gpui::test]
fn a_narrow_calendar_shows_the_month_and_year_beside_today(cx: &mut TestAppContext) {
    cx.update(crowbar_ui::load_fonts);
    let (_, mut win) = calendar(cx);
    win.simulate_resize(size(px(213.), px(133.)));
    win.simulate_keystrokes("right tab");
    focused(&mut win, Role::Button, "Today");
    fully_visible(
        &mut win,
        Role::Heading,
        &CalendarMonth::current().next().title(),
        68.,
        16.,
    );
    fully_visible(&mut win, Role::Button, "Today", 38., 24.);
    for label in ["Previous month", "Next month"] {
        fully_visible(&mut win, Role::Button, label, 24., 24.);
    }
    click(&mut win, Role::Button, "Today");
    fully_visible(&mut win, Role::Heading, &CalendarMonth::current().title(), 68., 16.);
    assert!(
        crowbar_ui::assert_window_tree(&mut win)
            .find(Role::Button, "Today")
            .is_none()
    );
}

#[gpui::test]
fn all_the_duration_choices_fit_while_start_has_focus(cx: &mut TestAppContext) {
    cx.update(crowbar_ui::load_fonts);
    let (_, mut win) = calendar(cx);
    win.simulate_keystrokes("shift-tab");
    for (width, height) in [(213., 133.), (320., 196.), (640., 400.), (213., 133.)] {
        win.simulate_resize(size(px(width), px(height)));
        win.run_until_parked();
        focused(&mut win, Role::Button, "Start");
        let (action_width, action_height) = if width < 320. { (66., 30.) } else { (76., 32.) };
        fully_visible(&mut win, Role::Button, "Start", action_width, action_height);
        for label in ["1 minute", "5 minutes", "10 minutes", "25 minutes"] {
            fully_visible(&mut win, Role::RadioButton, label, 36., 24.);
        }
    }
    click(&mut win, Role::RadioButton, "25 minutes");
    fully_visible(&mut win, Role::Timer, "Quick Timer, 25:00", 50., 28.);
    click(&mut win, Role::Button, "Start");
    fully_visible(&mut win, Role::Timer, "Running, 25:00", 50., 28.);
}

#[gpui::test]
fn the_timer_actions_fit_together_across_a_high_scale_resize(cx: &mut TestAppContext) {
    cx.update(crowbar_ui::load_fonts);
    let (model, mut win) = calendar(cx);
    win.simulate_keystrokes("shift-tab enter");
    for label in ["Pause", "Resume", "Restart"] {
        for (width, height) in [(213., 133.), (256., 160.), (320., 200.), (640., 400.), (213., 133.)] {
            win.simulate_resize(size(px(width), px(height)));
            win.run_until_parked();
            focused(&mut win, Role::Button, label);
            let (action_width, action_height) = if width < 320. { (66., 30.) } else { (76., 32.) };
            fully_visible(&mut win, Role::Button, label, action_width, action_height);
            fully_visible(&mut win, Role::Button, "Reset", 40., 24.);
        }
        click(&mut win, Role::Button, label);
        if label == "Resume" {
            model.update(cx, |m, cx| {
                m.timer
                    .tick(cx.background_executor().now() + std::time::Duration::from_secs(301));
                cx.refresh_windows();
            });
            win.run_until_parked();
        }
    }
    click(&mut win, Role::Button, "Reset");
    focused(&mut win, Role::RadioButton, "5 minutes");
    win.simulate_keystrokes("up up tab");
    fully_visible(&mut win, Role::Timer, "Quick Timer, 25:00", 50., 28.);
}

#[gpui::test]
fn scrolling_back_to_the_month_cannot_start_an_offscreen_timer(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point};
    let (model, mut win) = calendar(cx);
    win.simulate_resize(size(px(213.), px(133.)));
    win.simulate_keystrokes("shift-tab");
    focused(&mut win, Role::Button, "Start");
    let scale = win.update(|w, _| w.scale_factor());
    let position = crowbar_ui::assert_window_tree(&mut win)
        .find(Role::Group, "Calendar and Quick Timer")
        .unwrap()
        .center_logical(scale)
        .unwrap();
    win.simulate_mouse_move(position, None, Default::default());
    win.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Lines(point(0., 18.)),
        modifiers: Default::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    win.run_until_parked();
    let report = crowbar_ui::assert_window_tree(&mut win);
    assert!(report.find(Role::Button, "Start").unwrap().hidden);
    win.simulate_keystrokes("enter");
    assert_eq!(
        model.read_with(cx, |m, _| m.timer.phase),
        crate::quick_timer::Phase::Ready
    );
    win.simulate_keystrokes("tab");
    focused(&mut win, Role::Button, "Previous month");
}

#[gpui::test]
fn the_shortest_panel_separates_the_timer_from_the_last_week(cx: &mut TestAppContext) {
    let (_, mut win) = calendar(cx);
    win.simulate_resize(size(px(213.), px(133.)));
    win.simulate_keystrokes("shift-tab");
    focused(&mut win, Role::Button, "Start");
    let report = crowbar_ui::assert_window_tree(&mut win);
    assert!(
        report
            .controls
            .iter()
            .filter(|c| c.role == Role::Cell)
            .all(|d| d.hidden)
    );
    win.simulate_keystrokes("home");
    let report = crowbar_ui::assert_window_tree(&mut win);
    assert_eq!(
        report
            .controls
            .iter()
            .filter(|c| c.role == Role::Cell && !c.hidden)
            .count(),
        7
    );
}

#[gpui::test]
fn the_month_controls_leave_the_whole_keyboard_outline_inside_the_scroll_area(cx: &mut TestAppContext) {
    let (_, mut win) = calendar(cx);
    win.simulate_keystrokes("right");
    for (width, height) in [(213., 133.), (320., 200.), (640., 400.), (800., 600.)] {
        win.simulate_resize(size(px(width), px(height)));
        win.run_until_parked();
        let outline = 4. * f64::from(win.update(|w, _| w.scale_factor()));
        let report = crowbar_ui::assert_window_tree(&mut win);
        let area = report
            .find(Role::Group, "Calendar and Quick Timer")
            .unwrap()
            .bounds
            .unwrap();
        for name in ["Today", "Previous month", "Next month"] {
            let button = report.find(Role::Button, name).unwrap().bounds.unwrap();
            assert!(
                button.y0 - outline >= area.y0 && button.x1 + outline <= area.x1,
                "{width} {name} {button:?} in {area:?}"
            );
        }
    }
}

#[gpui::test]
fn a_short_desktop_fits_the_month_and_duration_choices_together(cx: &mut TestAppContext) {
    let (_, mut win) = calendar(cx);
    win.simulate_resize(size(px(640.), px(400.)));
    win.run_until_parked();
    fully_visible(&mut win, Role::Heading, &CalendarMonth::current().title(), 130., 16.);
    fully_visible(&mut win, Role::RadioButton, "25 minutes", 36., 26.);
    let report = crowbar_ui::assert_window_tree(&mut win);
    assert_eq!(
        report
            .controls
            .iter()
            .filter(|c| c.role == Role::Cell && !c.hidden)
            .count(),
        42
    );
}

#[gpui::test]
fn the_calendar_at_double_scale_shows_complete_weeks_at_each_end_of_a_scroll(cx: &mut TestAppContext) {
    let (_, mut win) = calendar(cx);
    win.simulate_resize(size(px(320.), px(200.)));
    for (key, expected) in [("home", 21), ("shift-tab", 7)] {
        win.simulate_keystrokes(key);
        let scale = f64::from(win.update(|w, _| w.scale_factor()));
        let report = crowbar_ui::assert_window_tree(&mut win);
        let cells: Vec<_> = report
            .controls
            .iter()
            .filter(|c| c.role == Role::Cell && !c.hidden)
            .collect();
        assert_eq!(cells.len(), expected);
        for cell in cells {
            assert!(cell.bounds.unwrap().height() >= 24. * scale, "{cell:?}");
        }
    }
}

#[test]
fn the_calendar_and_timer_grow_to_hold_their_text_at_every_size() {
    use crate::ui::{bar_strip, text_sizes};
    use gpui::Font;

    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    let (model, mut win) = calendar(&mut cx);
    let scale = f64::from(win.update(|w, _| w.scale_factor()));
    for (width, height) in [(900., 800.), (480., 360.)] {
        let mut starts = Vec::new();
        for pixels in text_sizes::WALK {
            let p = text_sizes::set(&model, pixels, &mut win);
            let text = p.text_size();
            win.simulate_resize(size(px(width), px(height)));
            win.run_until_parked();
            let report = crowbar_ui::assert_window_tree(&mut win);
            text_sizes::assert_apart(
                &mut win,
                &report,
                &[Role::Button, Role::RadioButton, Role::Cell, Role::Heading, Role::Timer],
            );
            let content = report
                .find(Role::Group, "Calendar and Quick Timer")
                .unwrap()
                .bounds
                .unwrap();
            assert!(
                content.y0 >= f64::from(bar_strip(text, width)) * scale,
                "{pixels}: {content:?}"
            );
            let emphasis = Font {
                weight: p.interface.emphasis(),
                ..p.interface.font()
            };
            let grown = |designed: f32| f64::from(text.grow(designed)) * scale;
            let heading = report
                .find(Role::Heading, &CalendarMonth::current().title())
                .unwrap()
                .bounds
                .unwrap();
            assert_eq!(heading.height(), f64::from(text.scale(22.)) * scale, "{pixels}");
            let today = report
                .controls
                .iter()
                .find(|c| c.role == Role::Cell && c.name.starts_with("Today, "))
                .unwrap()
                .bounds
                .unwrap();
            assert!(
                today.width() >= grown(24.) && today.height() >= grown(24.),
                "{pixels}: {today:?}"
            );
            let digits = text_sizes::shaped(&mut win, "30", p.interface.font(), p.interface.px(13.));
            assert!(grown(24.) >= digits, "{pixels}: a date needs {digits}");
            if height < 800. {
                continue;
            }
            let start = report.find(Role::Button, "Start").unwrap().bounds.unwrap();
            assert_eq!((start.width(), start.height()), (grown(76.), grown(32.)), "{pixels}");
            let needed = text_sizes::shaped(&mut win, "Start", emphasis.clone(), p.interface.px(12.5));
            assert!(start.width() >= needed, "{pixels}: Start needs {needed}");
            let choice = report.find(Role::RadioButton, "25 minutes").unwrap().bounds.unwrap();
            assert_eq!(choice.height(), grown(28.), "{pixels}");
            let needed = text_sizes::shaped(&mut win, "25 min", emphasis, p.interface.px(12.5));
            assert!(
                choice.width() >= needed,
                "{pixels}: 25 min needs {needed} in {choice:?}"
            );
            let timer = report.find(Role::Timer, "Quick Timer, 05:00").unwrap().bounds.unwrap();
            assert_eq!(timer.height(), f64::from(text.scale(18.) + text.scale(27.)) * scale);
            let mono = Font {
                weight: p.mono.emphasis(),
                ..p.mono.font()
            };
            let needed = text_sizes::shaped(&mut win, "05:00", mono, p.mono.px(22.));
            assert!(
                timer.width() >= needed,
                "{pixels}: the time needs {needed} in {timer:?}"
            );
            starts.push(start.height());
        }
        if !starts.is_empty() {
            assert!(text_sizes::grows(&starts), "{starts:?}");
        }
    }
}
