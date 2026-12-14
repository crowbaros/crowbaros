// SPDX-License-Identifier: MIT

use super::Switcher;
use crowbar_ui::{TreeControl, assert_window_tree, audit_tree, capture_window_tree};
use gpui::{Role, TestAppContext, px, size};

fn resize(ui: &mut Switcher, width: f32, height: f32) {
    ui.window.simulate_resize(size(px(width), px(height)));
    ui.window.run_until_parked();
}

fn visible(ui: &mut Switcher, role: Role, name: &str, min_width: f64, min_height: f64) -> TreeControl {
    let report = assert_window_tree(&mut ui.window);
    let target = report
        .controls
        .into_iter()
        .find(|c| c.role == role && c.name.contains(name))
        .unwrap_or_else(|| panic!("Missing {name}"));
    let (size, scale) = ui
        .window
        .update(|w, _| (w.viewport_size(), f64::from(w.scale_factor())));
    let rect = target.bounds.unwrap_or_else(|| panic!("{target:?}"));
    assert!(
        !target.hidden && rect.width() >= min_width * scale && rect.height() >= min_height * scale,
        "{target:?} at {scale}x"
    );
    assert!(
        rect.x0 >= 3. * scale
            && rect.y0 >= 3. * scale
            && rect.x1 <= (f64::from(f32::from(size.width)) - 3.) * scale
            && rect.y1 <= (f64::from(f32::from(size.height)) - 3.) * scale,
        "{target:?} in {size:?} at {scale}x"
    );
    target
}

fn try_next(ui: &mut Switcher, name: &str) {
    ui.click_button(name);
    ui.window
        .executor()
        .advance_clock(std::time::Duration::from_millis(100));
    ui.window.run_until_parked();
}

fn focus(ui: &mut Switcher, name: &str) {
    let tree = capture_window_tree(&mut ui.window).unwrap();
    let report = audit_tree(Some(&tree)).unwrap();
    let focused = report.controls.iter().find(|c| c.id == tree.focus).unwrap();
    assert!(focused.name.contains(name) && !focused.hidden, "{focused:?}");
}

#[gpui::test]
fn search_choice_and_dismissal_fit_together_at_high_scale(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    for (width, height) in [(320., 200.), (213., 133.), (256., 160.), (640., 400.), (213., 133.)] {
        resize(&mut ui, width, height);
        visible(&mut ui, Role::Dialog, "Quick Theme Switcher", 190., 88.);
        visible(&mut ui, Role::TextInput, "Search themes", 56., 16.);
        visible(&mut ui, Role::Button, "Theme options", 22., 22.);
        visible(&mut ui, Role::Button, "Previous theme", 22., 22.);
        visible(&mut ui, Role::RadioButton, "Nullkeel Dark", 90., 24.);
        visible(&mut ui, Role::Button, "Next theme", 22., 22.);
        visible(&mut ui, Role::Button, "Customize", 58., 22.);
        visible(&mut ui, Role::Button, "Close", 42., 22.);
        focus(&mut ui, "Nullkeel Dark");
    }
    ui.click_button("Close");
    assert!(ui.trials().is_empty());
    assert!(ui.model.read_with(cx, |m, _| m.active_popover.is_none()));
}

#[gpui::test]
fn a_small_preview_keeps_cancel_in_place_and_offers_keep_only_when_shown(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    resize(&mut ui, 213., 133.);
    let close = visible(&mut ui, Role::Button, "Close", 42., 22.).bounds;
    try_next(&mut ui, "Next theme");
    assert_eq!(ui.trials()[0]["id"], "nullkeel-light");
    assert!(assert_window_tree(&mut ui.window).find(Role::Button, "Keep").is_none());
    ui.observe(1);
    let cancel = visible(&mut ui, Role::Button, "Cancel", 42., 22.).bounds;
    assert_eq!(close, cancel);
    let keep = visible(&mut ui, Role::Button, "Keep", 38., 22.).bounds.unwrap();
    assert!(keep.x1 < cancel.unwrap().x0);
    ui.keys("down");
    visible(&mut ui, Role::RadioButton, "Wallpaper:", 88., 24.);
    try_next(&mut ui, "Next wallpaper");
    assert_eq!(ui.trials()[1]["background"], "signal-feather.png");
    ui.observe(2);
    resize(&mut ui, 320., 200.);
    focus(&mut ui, "Signal Feather");
    ui.click_button("Keep");
    assert_eq!(ui.trials().len(), 3);
    assert_eq!(ui.trials()[2]["action"], "apply");
    assert_eq!(ui.trials()[2]["background"], "signal-feather.png");
}

#[gpui::test]
fn the_options_menu_scrolls_to_the_focused_action_after_a_resize(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    resize(&mut ui, 800., 600.);
    ui.keys("shift-tab");
    for (width, height) in [(213., 133.), (320., 200.), (800., 600.), (213., 133.)] {
        resize(&mut ui, width, height);
        focus(&mut ui, "Create theme…");
        visible(&mut ui, Role::Button, "Create theme…", 104., 23.);
        ui.keys("home");
        focus(&mut ui, "All themes");
        visible(&mut ui, Role::Button, "All themes", 104., 23.);
        ui.keys("end");
    }
    ui.keys("escape");
    focus(&mut ui, "Theme options");
    ui.keys("escape");
    assert!(ui.calls("launch").is_empty());
    assert!(ui.trials().is_empty());
}

#[gpui::test]
fn a_search_that_returns_no_choices_still_offers_recovery_and_cancel(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    resize(&mut ui, 213., 133.);
    ui.keys("n o r d");
    focus(&mut ui, "Search themes");
    visible(&mut ui, Role::RadioButton, "Nord", 85., 24.);
    ui.keys("enter");
    ui.observe(1);
    ui.keys("z z z");
    visible(&mut ui, Role::Status, "No matching themes", 80., 12.);
    visible(&mut ui, Role::Button, "Show all themes", 80., 22.);
    visible(&mut ui, Role::Button, "Cancel", 42., 22.);
    ui.click_button("Show all themes");
    focus(&mut ui, "Nord");
    ui.click_button("Cancel");
    ui.assert_disconnected();
    assert_eq!(ui.trials().len(), 1);
}

#[gpui::test]
fn small_choosers_leave_the_bar_and_some_of_the_desktop_visible(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    for (width, height) in [(213., 133.), (256., 160.), (320., 200.), (480., 280.)] {
        resize(&mut ui, width, height);
        let panel = visible(&mut ui, Role::Dialog, "Quick Theme Switcher", 190., 84.)
            .bounds
            .unwrap();
        let scale = f64::from(ui.window.update(|w, _| w.scale_factor()));
        assert!(panel.y0 / scale >= 28., "{width} {panel:?}");
        assert!(panel.y0 / scale >= f64::from(height) * 0.21, "{width} {panel:?}");
    }
    ui.keys("escape");
}

#[gpui::test]
fn an_empty_search_does_not_offer_to_keep_an_unidentified_preview(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    resize(&mut ui, 213., 133.);
    ui.keys("right");
    ui.observe(1);
    ui.keys("z z z");
    visible(&mut ui, Role::Status, "No matching themes", 80., 12.);
    assert!(assert_window_tree(&mut ui.window).find(Role::Button, "Keep").is_none());
    ui.keys("enter");
    assert_eq!(ui.trials().len(), 1);
    ui.click_button("Show all themes");
    visible(&mut ui, Role::Button, "Keep", 38., 22.);
    ui.keys("escape");
    assert_eq!(ui.trials().len(), 1);
}
