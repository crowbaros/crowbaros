// SPDX-License-Identifier: MIT

use super::Switcher;
use crowbar_theme::accessibility::ContrastMode;
use crowbar_ui::{TreeControl, assert_window_tree, audit_tree, capture_window_tree};
use gpui::{Role, TestAppContext, px, size};

fn resize(ui: &mut Switcher, width: f32, height: f32) {
    ui.window.simulate_resize(size(px(width), px(height)));
    ui.window.run_until_parked();
}

fn contrast(ui: &mut Switcher, mode: ContrastMode) {
    ui.window.update(|_, cx| {
        ui.model.update(cx, |m, _| {
            m.themes.as_mut().unwrap().active.contrast = mode;
        });
        cx.refresh_windows();
    });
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
        if width >= 600. {
            visible(&mut ui, Role::Button, "Customize", 58., 22.);
        }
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
        visible(&mut ui, Role::Button, "Create theme…", 93., 23.);
        ui.keys("home");
        focus(&mut ui, "All themes");
        visible(&mut ui, Role::Button, "All themes", 42., 23.);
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

#[gpui::test]
fn compact_options_can_hand_the_displayed_preview_to_appearance(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    resize(&mut ui, 213., 133.);
    ui.keys("right");
    ui.observe(1);
    ui.click_button("Theme options");
    ui.keys("end up");
    focus(&mut ui, "Customize");
    visible(&mut ui, Role::Button, "Customize", 68., 23.);
    ui.click_button("Customize · Nullkeel Light");
    assert_eq!(ui.calls("customize_theme")[0]["trial_id"], format!("{:032x}", 1));
    assert_eq!(ui.trials().len(), 1);
    ui.assert_disconnected();
}

#[gpui::test]
fn compact_keep_is_only_available_on_the_displayed_choice(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    resize(&mut ui, 320., 200.);
    ui.keys("right");
    ui.observe(1);
    ui.keys("n o r d");
    visible(&mut ui, Role::RadioButton, "Nord", 85., 24.);
    resize(&mut ui, 213., 133.);
    for mode in [ContrastMode::Standard, ContrastMode::High, ContrastMode::Adjusted] {
        contrast(&mut ui, mode);
        visible(&mut ui, Role::Status, "Preview · Nullkeel Light", 92., 12.);
        assert!(assert_window_tree(&mut ui.window).find(Role::Button, "Keep").is_none());
    }
    assert_eq!(ui.trials().len(), 1);
    ui.keys("enter");
    assert_eq!(ui.trials()[1]["action"], "browse");
    ui.observe(2);
    visible(&mut ui, Role::Button, "Keep", 38., 22.);
    ui.keys("escape");
}

#[test]
fn a_corrected_trial_names_the_warning_and_keeps_cancel_at_every_width() {
    use crowbar_theme::typography::{Font, TextSize, Weight};
    use gpui::{TestDispatcher, TextRun};
    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    let mut ui = Switcher::open(false, &mut cx);
    ui.keys("right");
    ui.observe(1);
    for pixels in [11, 13, 20] {
        let face = ui.model.update(&mut cx, |m, _| {
            let active = &mut m.themes.as_mut().unwrap().active;
            active.typography.locked.interface = Some(Font {
                weight: Weight::Bold,
                ..Default::default()
            });
            active.text_size = TextSize::new(pixels).unwrap();
            m.palette().interface
        });
        for mode in [ContrastMode::High, ContrastMode::Adjusted] {
            contrast(&mut ui, mode);
            for (width, height, narrow) in [(1000., 640., false), (360., 200., false), (213., 133., true)] {
                resize(&mut ui, width, height);
                let tree = capture_window_tree(&mut ui.window).unwrap();
                let report = audit_tree(Some(&tree)).unwrap();
                let cancel = report.find(Role::Button, "Cancel").unwrap();
                let keep = report.find(Role::Button, "Keep").unwrap();
                assert!(!cancel.disabled && !keep.disabled);
                let status = report.controls.iter().find(|c| c.role == Role::Status).unwrap();
                let notice = mode.notice().unwrap();
                if width > 360. {
                    assert!(status.name.contains(notice), "{status:?}");
                    continue;
                }
                let shaped = |ui: &mut Switcher, label: &str| {
                    ui.window.update(|w, _| {
                        let run = TextRun {
                            font: face.font(),
                            len: label.len(),
                            ..Default::default()
                        };
                        let line = w
                            .text_system()
                            .shape_line(label.to_owned().into(), face.px(11.5), &[run], None);
                        f64::from(f32::from(line.width()) * w.scale_factor())
                    })
                };
                let available = status.bounds.unwrap().width();
                let larger = pixels > 13;
                if larger {
                    let (status, keep, cancel) = (status.bounds.unwrap(), keep.bounds.unwrap(), cancel.bounds.unwrap());
                    assert!(
                        status.x0 >= 0. && status.x1 <= keep.x0 && keep.x1 <= cancel.x0,
                        "{pixels} {width}"
                    );
                    for (label, button) in [("Keep", keep), ("Cancel", cancel)] {
                        let needed = shaped(&mut ui, label);
                        assert!(
                            button.width() >= needed,
                            "{pixels}: {label} needs {needed}, has {button:?}"
                        );
                    }
                } else {
                    let needed = shaped(&mut ui, &status.name);
                    assert!(
                        available >= needed,
                        "{pixels}: {} needs {needed}, has {available}",
                        status.name
                    );
                }
                if mode == ContrastMode::Adjusted && (narrow || larger) {
                    assert_eq!(status.name, "Safer colors");
                    let (_, node) = tree.nodes.iter().find(|(id, _)| *id == status.id).unwrap();
                    assert_eq!(node.description(), Some(notice));
                } else {
                    assert_eq!(status.name, notice);
                }
            }
        }
    }
    ui.keys("escape");
    ui.assert_disconnected();
    assert_eq!(ui.trials().len(), 1);
}

#[gpui::test]
fn a_pinned_picture_requires_a_separate_choice_to_release_it(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(true, cx);
    resize(&mut ui, 213., 133.);
    ui.click_button("Wallpapers");
    focus(&mut ui, "Follow theme wallpaper");
    visible(&mut ui, Role::Button, "Follow theme wallpaper", 122., 24.);
    for mode in [ContrastMode::Standard, ContrastMode::High, ContrastMode::Adjusted] {
        contrast(&mut ui, mode);
        visible(&mut ui, Role::Status, "Unpins your picture", 92., 12.);
    }
    resize(&mut ui, 320., 200.);
    ui.keys("up");
    focus(&mut ui, "Nullkeel Dark");
    ui.keys("right");
    ui.observe(1);
    ui.keys("down");
    focus(&mut ui, "Nullkeel Light");
    ui.click_button("Cancel");
    assert!(ui.calls("follow_theme_wallpaper").is_empty());
    assert_eq!(ui.trials().len(), 1);
}

#[gpui::test]
fn scrolling_the_options_menu_never_leaves_a_hidden_action_armed(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point};
    let mut ui = Switcher::open(false, cx);
    resize(&mut ui, 213., 92.);
    ui.keys("shift-tab");
    let target = visible(&mut ui, Role::Button, "Create theme…", 93., 23.);
    let scale = ui.window.update(|w, _| w.scale_factor());
    ui.window.simulate_event(ScrollEvent {
        position: target.center_logical(scale).unwrap(),
        delta: ScrollDelta::Lines(point(0., 10.)),
        modifiers: gpui::Modifiers::none(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    ui.window.run_until_parked();
    visible(&mut ui, Role::Button, "All themes", 42., 23.);
    ui.keys("enter");
    assert!(ui.calls("launch").is_empty());
    ui.keys("down");
    focus(&mut ui, "All themes");
    ui.keys("escape escape");
    assert!(ui.trials().is_empty());
}

#[gpui::test]
fn the_focused_preview_has_space_for_its_outline_on_every_side(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    ui.keys("right");
    ui.observe(1);
    for (width, height) in [(213., 133.), (320., 200.), (480., 280.)] {
        resize(&mut ui, width, height);
        focus(&mut ui, "Nullkeel Light");
        let scale = f64::from(ui.window.update(|w, _| w.scale_factor()));
        let current = visible(&mut ui, Role::RadioButton, "Nullkeel Light", 92., 24.)
            .bounds
            .unwrap();
        let next = visible(&mut ui, Role::Button, "Next theme", 22., 22.).bounds.unwrap();
        let previous = visible(&mut ui, Role::Button, "Previous theme", 22., 22.)
            .bounds
            .unwrap();
        let keep = visible(&mut ui, Role::Button, "Keep", 38., 22.).bounds.unwrap();
        let field = visible(&mut ui, Role::TextInput, "Search themes", 56., 16.)
            .bounds
            .unwrap();
        for gap in [
            next.x0 - current.x1,
            current.x0 - previous.x1,
            current.y0 - field.y1,
            keep.y0 - current.y1,
        ] {
            assert!(gap >= 6. * scale, "At {width} the gap is {}px", gap / scale);
        }
    }
    ui.keys("escape");
}

#[gpui::test]
fn the_compact_preview_leaves_a_strip_of_wallpaper_above_the_chooser(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    resize(&mut ui, 320., 200.);
    ui.keys("right");
    ui.observe(1);
    for step in ["down", "right", "up"] {
        ui.keys(step);
        let panel = visible(&mut ui, Role::Dialog, "Quick Theme Switcher", 290., 100.)
            .bounds
            .unwrap();
        let scale = f64::from(ui.window.update(|w, _| w.scale_factor()));
        assert!(panel.y0 >= 60. * scale, "{panel:?}");
    }
    ui.keys("escape");
}

#[gpui::test]
fn all_theme_options_fit_at_three_times_scale(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    resize(&mut ui, 213., 133.);
    ui.click_button("Theme options");
    let menu = visible(&mut ui, Role::Group, "Theme options", 180., 80.)
        .bounds
        .unwrap();
    let scale = f64::from(ui.window.update(|w, _| w.scale_factor()));
    assert!(menu.y0 / scale >= 27., "{menu:?}");
    for (name, width) in [
        ("All themes", 42.),
        ("Favorites", 63.),
        ("Recent", 51.),
        ("Add to favorites", 118.),
        ("See theme defaults", 118.),
        ("Customize", 68.),
        ("Create theme…", 93.),
    ] {
        visible(&mut ui, Role::Button, name, width, 23.);
    }
    ui.keys("right");
    focus(&mut ui, "Favorites");
    ui.keys("enter");
    focus(&mut ui, "Nord");
    ui.click_button("Theme options");
    visible(&mut ui, Role::Button, "Remove from favorites", 150., 23.);
    ui.keys("end left");
    focus(&mut ui, "Customize");
    ui.keys("escape escape");
    assert!(ui.calls("launch").is_empty());
    assert!(ui.trials().is_empty());
}

#[gpui::test]
fn compact_search_names_the_active_filter_until_it_is_cleared(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    resize(&mut ui, 213., 133.);
    ui.keys("ctrl-2");
    visible(&mut ui, Role::Status, "Favorites · 1/1", 92., 14.);
    ui.keys("ctrl-3");
    visible(&mut ui, Role::Status, "Recent · 2/3", 92., 14.);
    ui.click_button("Clear search");
    visible(&mut ui, Role::Status, "Saved · 1/3", 92., 14.);
    ui.keys("escape");
    assert!(ui.trials().is_empty());
}

#[gpui::test]
fn the_menu_keeps_focus_when_customize_moves_back_to_the_footer(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    resize(&mut ui, 213., 133.);
    ui.keys("shift-tab left");
    focus(&mut ui, "Customize");
    resize(&mut ui, 800., 600.);
    focus(&mut ui, "All themes");
    ui.keys("enter");
    focus(&mut ui, "Nullkeel Dark");
    assert!(ui.calls("customize_theme").is_empty());
    ui.keys("escape");
}

#[gpui::test]
fn following_a_theme_names_the_saved_design_even_during_a_filtered_search(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(true, cx);
    resize(&mut ui, 213., 133.);
    ui.keys("ctrl-2");
    focus(&mut ui, "Nord");
    ui.keys("down");
    focus(&mut ui, "Follow theme wallpaper");
    visible(&mut ui, Role::Heading, "Wallpapers for Nullkeel Dark", 60., 14.);
    ui.keys("enter");
    assert_eq!(ui.calls("follow_theme_wallpaper")[0]["id"], "nullkeel-dark");
    assert!(ui.trials().is_empty());
}

#[gpui::test]
fn down_on_an_untried_result_keeps_the_search_field_visible(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    resize(&mut ui, 213., 133.);
    ui.keys("n o r d down down");
    focus(&mut ui, "Nord");
    visible(&mut ui, Role::TextInput, "Search themes", 56., 16.);
    assert!(
        assert_window_tree(&mut ui.window)
            .find(Role::Button, "Themes")
            .is_none()
    );
    ui.keys("escape");
    assert!(ui.trials().is_empty());
}

#[gpui::test]
fn a_refused_wallpaper_stays_unconfirmed_when_returning_to_the_theme(cx: &mut TestAppContext) {
    let mut ui = Switcher::fixture(false, super::Reply::RefuseSecond, cx);
    resize(&mut ui, 213., 133.);
    ui.keys("right");
    ui.observe(1);
    visible(&mut ui, Role::Button, "Keep", 44., 24.);
    ui.keys("down right");
    assert_eq!(ui.trials().len(), 2);
    let refused = ui.trials()[1].clone();
    assert!(refused["background"].is_string());
    visible(&mut ui, Role::Status, "Could not preview", 92., 14.);
    ui.keys("up");
    focus(&mut ui, "Nullkeel Light");
    assert!(assert_window_tree(&mut ui.window).find(Role::Button, "Keep").is_none());
    ui.keys("enter");
    assert_eq!(ui.trials()[2]["action"], "browse");
    assert_eq!(ui.trials()[2]["background"], refused["background"]);
    ui.keys("escape");
}

#[gpui::test]
fn the_follow_action_never_stars_a_hidden_search_result(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(true, cx);
    resize(&mut ui, 213., 133.);
    ui.keys("ctrl-2 down");
    visible(&mut ui, Role::Heading, "Wallpapers for Nullkeel Dark", 60., 14.);
    ui.keys("ctrl-d");
    assert!(ui.calls("favorite_theme").is_empty());
    ui.keys("up ctrl-d");
    let stars = ui.calls("favorite_theme");
    assert_eq!(stars.len(), 1);
    assert_eq!(stars[0]["id"], "nord");
    assert_eq!(stars[0]["favorite"], false);
    ui.keys("escape");
}

#[gpui::test]
fn favorites_are_only_available_for_the_identified_theme(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(true, cx);
    resize(&mut ui, 213., 133.);
    ui.keys("ctrl-2 down");
    ui.click_button("Theme options");
    assert!(
        assert_window_tree(&mut ui.window)
            .controls
            .iter()
            .all(|c| !c.name.contains("Remove from favorites"))
    );
    ui.keys("escape up");
    ui.click_button("Theme options");
    visible(&mut ui, Role::Button, "Remove from favorites", 150., 23.);
    ui.keys("escape escape");
    assert!(ui.calls("favorite_theme").is_empty());
}

#[gpui::test]
fn favorite_and_customize_name_their_independent_choices(cx: &mut TestAppContext) {
    let mut ui = Switcher::open(false, cx);
    resize(&mut ui, 213., 133.);
    ui.keys("ctrl-2");
    ui.click_button("Theme options");
    visible(&mut ui, Role::Button, "Remove from favorites · Nord", 150., 23.);
    visible(&mut ui, Role::Button, "Customize · Nullkeel Dark", 68., 23.);
    ui.keys("escape ctrl-1 right");
    ui.observe(1);
    ui.keys("ctrl-2");
    ui.click_button("Theme options");
    visible(&mut ui, Role::Button, "Remove from favorites · Nord", 150., 23.);
    visible(&mut ui, Role::Button, "Customize · Nullkeel Light", 68., 23.);
    ui.keys("escape escape");
    assert!(ui.calls("favorite_theme").is_empty());
    assert!(ui.calls("customize_theme").is_empty());
}

#[test]
fn the_switcher_and_its_menu_grow_their_rows_and_keep_controls_apart_at_every_text_size() {
    use crate::ui::text_sizes;
    use gpui::{Font, TestDispatcher};

    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    let mut ui = Switcher::open(false, &mut cx);
    let scale = f64::from(ui.window.update(|w, _| w.scale_factor()));
    let roles = [
        Role::Button,
        Role::RadioButton,
        Role::Tab,
        Role::TextInput,
        Role::Status,
    ];
    for (width, height) in [(1280., 800.), (640., 400.), (320., 200.)] {
        let small = width < 600. || height < 368.;
        let mut rows = Vec::new();
        for pixels in text_sizes::WALK {
            let p = text_sizes::set(&ui.model, pixels, &mut ui.window);
            let text = p.text_size();
            resize(&mut ui, width, height);
            let report = assert_window_tree(&mut ui.window);
            text_sizes::assert_apart(&mut ui.window, &report, &roles);
            visible(&mut ui, Role::Dialog, "Quick Theme Switcher", 190., 88.);
            let name = f64::from(text.grow(21.));
            visible(&mut ui, Role::RadioButton, "Nullkeel Dark", 90., name);
            let (row, size) = if small { (24., 11.5) } else { (32., 13.) };
            let close = visible(&mut ui, Role::Button, "Close", 42., f64::from(text.grow(row)));
            let close = close.bounds.unwrap();
            assert_eq!(
                close.height(),
                f64::from(text.grow(row)) * scale,
                "{pixels} at {width} × {height}"
            );
            assert!(close.height() >= f64::from(f32::from(text_sizes::line(p.interface.px(size)))) * scale);
            let emphasis = Font {
                weight: p.interface.emphasis(),
                ..p.interface.font()
            };
            let needed = text_sizes::shaped(&mut ui.window, "Close", emphasis.clone(), p.interface.px(size));
            assert!(close.width() >= needed, "{pixels}: Close needs {needed} in {close:?}");
            rows.push(close.height());

            ui.click_button("Theme options");
            let report = assert_window_tree(&mut ui.window);
            let menu = visible(&mut ui, Role::Group, "Theme options", 150., 30.)
                .bounds
                .unwrap();
            let options: Vec<_> = [
                "All themes",
                "Favorites",
                "Recent",
                "See theme defaults",
                "Create theme…",
            ]
            .into_iter()
            .filter_map(|name| report.find(Role::Button, name).filter(|c| !c.hidden)?.bounds)
            .collect();
            assert!(options.len() >= 3, "{pixels} at {width} × {height}: {options:?}");
            for (i, a) in options.iter().enumerate() {
                for b in &options[..i] {
                    assert!(
                        a.x0 >= b.x1 || a.x1 <= b.x0 || a.y0 >= b.y1 || a.y1 <= b.y0,
                        "{pixels} at {width} × {height}: {a:?} crosses {b:?}"
                    );
                }
            }
            let grouped = small && height < text.grow(240.);
            let (title, size) = match (grouped, height < text.grow(164.)) {
                (true, true) => ("All", 11.5),
                (true, false) => ("All", 12.5),
                (false, _) => ("All themes", 13.),
            };
            let option = report.find(Role::Button, "All themes").unwrap().bounds.unwrap();
            assert!(
                option.y0 >= menu.y0 && option.y1 <= menu.y1 && option.x0 >= menu.x0 && option.x1 <= menu.x1,
                "{pixels} at {width} × {height}: {option:?} in {menu:?}"
            );
            assert!(
                option.height() >= f64::from(f32::from(text_sizes::line(p.interface.px(size)))) * scale,
                "{pixels}"
            );
            let needed = text_sizes::shaped(&mut ui.window, title, emphasis, p.interface.px(size));
            assert!(
                option.width() >= needed,
                "{pixels} at {width} × {height}: {title} needs {needed} in {option:?}"
            );
            ui.keys("escape");
        }
        assert!(text_sizes::grows(&rows), "{rows:?}");
    }
    ui.click_button("Close");
    assert!(ui.trials().is_empty());
    assert!(ui.model.read_with(&cx, |m, _| m.active_popover.is_none()));
}
