// SPDX-License-Identifier: MIT

use super::{LauncherClient, Overlay, Screen, click, drag, show, test_model};
use crate::{
    picker::Mode,
    screenshot::{
        choose::EDIT,
        editor::{Tool, canvas},
    },
};
use gpui::{MouseButton, TestAppContext, VisualTestContext, point, px, size};

fn resize(win: &mut VisualTestContext, width: f32, height: f32) {
    win.simulate_resize(size(px(width), px(height)));
    win.run_until_parked();
}

fn inside(win: &mut VisualTestContext, label: &'static str) -> gpui::Bounds<gpui::Pixels> {
    let bounds = win.debug_bounds(label).unwrap_or_else(|| panic!("missing {label}"));
    let size = win.update(|w, _| w.viewport_size());
    assert!(
        bounds.left() >= px(2.) && bounds.right() <= size.width - px(2.),
        "{label} {bounds:?} on {size:?}"
    );
    assert!(
        bounds.top() >= px(2.) && bounds.bottom() <= size.height - px(2.),
        "{label} {bounds:?} on {size:?}"
    );
    assert!(
        bounds.size.width >= px(22.) && bounds.size.height >= px(22.),
        "{label} {bounds:?}"
    );
    bounds
}

fn picking(win: &mut VisualTestContext, mode: Mode, edit: bool) {
    win.update(|w, cx| {
        let view = w.root::<Overlay>().unwrap().unwrap();
        let Screen::Pick(picker) = &view.read(cx).screen else {
            panic!("unexpected capture")
        };
        assert!(picker.mode() == mode);
        assert_eq!(picker.is_on(EDIT), edit);
        assert!(!picker.dragging());
    });
}

#[gpui::test]
fn the_picker_keeps_the_tools_and_guide_at_one_edge(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    for (width, height) in [(213., 133.), (320., 200.), (256., 160.), (640., 400.), (1280., 800.)] {
        resize(&mut win, width, height);
        let edit = inside(&mut win, "Edit before saving");
        let cancel = inside(&mut win, "Cancel");
        let help = inside(&mut win, "Shortcuts");
        let ask = inside(&mut win, "Ask Agent");
        let mode = inside(&mut win, "Capture mode");
        let ratio = inside(&mut win, "Region aspect ratio");
        assert!(
            mode.right() <= edit.left()
                && edit.right() <= ask.left()
                && ask.right() <= help.left()
                && help.right() <= cancel.left()
        );
        assert!(cancel.top() >= px(height * 0.5), "{cancel:?}");
        assert!(ratio.top() >= cancel.bottom());
        win.simulate_keystrokes("space");
        win.run_until_parked();
        assert!(inside(&mut win, "Region aspect ratio").bottom() <= px(height * 0.5));
        win.simulate_keystrokes("space");
        win.run_until_parked();
        assert_eq!(inside(&mut win, "Cancel"), cancel);
        click(&mut win, "Edit before saving");
        picking(&mut win, Mode::Smart, true);
        click(&mut win, "Edit before saving");
    }
    click(&mut win, "Cancel");
    assert!(model.read_with(cx, |m, _| super::super::overlay(m).is_none()));
    assert!(cx.read_from_clipboard().is_none());
}

#[gpui::test]
fn closing_shortcuts_with_a_click_does_not_take_a_screenshot(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_keystrokes("e d shift-/");
    win.simulate_click(point(px(764.), px(300.)), Default::default());
    win.run_until_parked();
    assert!(win.debug_bounds("Hide shortcuts").is_none());
    picking(&mut win, Mode::Display, true);
    assert!(cx.read_from_clipboard().is_none());
}

#[gpui::test]
fn shortcuts_never_act_on_the_frozen_picture(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_keystrokes("r e");
    drag(&mut win, (150., 105.), (470., 320.));
    win.simulate_keystrokes("shift-/ d down enter ctrl-a");
    win.run_until_parked();
    picking(&mut win, Mode::Region, true);
    inside(&mut win, "Hide shortcuts");
    win.simulate_keystrokes("escape enter");
    win.update(|w, cx| {
        let view = w.root::<Overlay>().unwrap().unwrap();
        let Screen::Edit(editor) = &view.read(cx).screen else {
            panic!("missing editor")
        };
        assert_eq!(editor.picture().source.width(), 480);
    });
    assert!(cx.read_from_clipboard().is_none());
}

#[gpui::test]
fn reading_editor_shortcuts_does_not_change_or_export_the_picture(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_keystrokes("e ctrl-a");
    win.simulate_keystrokes("a shift-/ d ctrl-c");
    win.run_until_parked();
    assert!(cx.read_from_clipboard().is_none());
    inside(&mut win, "Hide shortcuts");
    win.simulate_keystrokes("escape");
    win.update(|w, cx| {
        let view = w.root::<Overlay>().unwrap().unwrap();
        let Screen::Edit(editor) = &view.read(cx).screen else {
            panic!("missing editor")
        };
        assert_eq!(editor.tool, Tool::Arrow);
        assert!(editor.picture().layers.is_empty());
    });
}

#[gpui::test]
fn editor_shortcuts_describe_the_visible_layout(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_keystrokes("e ctrl-a");
    win.run_until_parked();
    win.simulate_keystrokes("shift-/");
    win.run_until_parked();
    for (width, height, inline) in [(639., 600., false), (640., 600., true), (800., 180., false)] {
        resize(&mut win, width, height);
        assert!(win.debug_bounds("M · P").is_some());
        assert!(win.debug_bounds("O").is_some());
        for row in ["Top bar", "Below tools"] {
            assert_eq!(win.debug_bounds(row).is_some(), inline, "{row} at {width} × {height}");
        }
    }
}

#[gpui::test]
fn shortcuts_keep_the_close_control_and_last_entry_in_view_on_a_short_desktop(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    for (first_key, last_key) in [("Drag", "Esc"), ("M · P", "Enter")] {
        if first_key == "M · P" {
            win.simulate_keystrokes("e ctrl-a");
            win.run_until_parked();
        }
        win.simulate_keystrokes("shift-/");
        win.run_until_parked();
        assert!(win.debug_bounds("Hide shortcuts").is_some(), "open {first_key}");
        for (width, height) in [(213., 133.), (320., 200.), (800., 600.)] {
            resize(&mut win, width, height);
            let close = inside(&mut win, "Hide shortcuts");
            win.simulate_keystrokes("end");
            win.run_until_parked();
            let last = win.debug_bounds(last_key).unwrap();
            assert!(last.top() >= close.bottom() && last.bottom() <= px(height));
            win.simulate_keystrokes("home");
            win.run_until_parked();
            let first = win.debug_bounds(first_key).unwrap();
            assert!(first.top() >= close.bottom() && first.bottom() <= px(height));
        }
        click(&mut win, "Hide shortcuts");
    }
}

#[gpui::test]
fn a_drag_cannot_lose_its_release_to_shortcuts(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_keystrokes("e");
    win.simulate_mouse_down(point(px(260.), px(200.)), MouseButton::Left, Default::default());
    win.simulate_keystrokes("shift-/");
    assert!(win.debug_bounds("Hide shortcuts").is_none());
    win.simulate_keystrokes("escape");
    win.simulate_mouse_up(point(px(420.), px(400.)), MouseButton::Left, Default::default());
    win.run_until_parked();
    picking(&mut win, Mode::Smart, true);
}

#[gpui::test]
fn the_mode_chooser_visits_each_target_without_capturing_on_a_small_display(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    resize(&mut win, 213., 133.);
    click(&mut win, "Edit before saving");
    click(&mut win, "Capture mode");
    for choice in ["Smart", "Region", "Window", "Display", "Close modes"] {
        inside(&mut win, choice);
    }
    click(&mut win, "Region");
    click(&mut win, "Region aspect ratio");
    drag(&mut win, (40., 50.), (70., 65.));
    picking(&mut win, Mode::Region, true);
    inside(&mut win, "Capture");
    win.simulate_keystrokes("m end escape");
    picking(&mut win, Mode::Region, true);
    win.simulate_keystrokes("m end enter");
    picking(&mut win, Mode::Display, true);
    click(&mut win, "Capture");
    assert!(model.read_with(cx, |m, _| m.screenshot_editor.is_some()));
    assert!(cx.read_from_clipboard().is_none());
}

#[gpui::test]
fn a_held_confirmation_never_captures_the_display(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_keystrokes("e d");
    for key in ["enter", "ctrl-a"] {
        win.simulate_event(gpui::KeyDownEvent {
            keystroke: gpui::Keystroke::parse(key).unwrap(),
            is_held: true,
            prefer_character_input: false,
        });
        win.run_until_parked();
        picking(&mut win, Mode::Display, true);
    }
}

#[gpui::test]
fn a_repeat_click_after_dismissing_a_card_never_captures_the_display(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_keystrokes("e d shift-/");
    let position = inside(&mut win, "Hide shortcuts").center();
    click(&mut win, "Hide shortcuts");
    win.simulate_event(gpui::MouseDownEvent {
        position,
        button: MouseButton::Left,
        modifiers: Default::default(),
        click_count: 2,
        first_mouse: false,
    });
    win.simulate_event(gpui::MouseUpEvent {
        position,
        button: MouseButton::Left,
        modifiers: Default::default(),
        click_count: 2,
    });
    win.run_until_parked();
    picking(&mut win, Mode::Display, true);
    assert!(cx.read_from_clipboard().is_none());
}

#[gpui::test]
fn moving_the_strip_frees_the_original_button_position_for_a_region(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    resize(&mut win, 213., 133.);
    win.simulate_keystrokes("e");
    let at = inside(&mut win, "Edit before saving").center();
    win.simulate_keystrokes("space");
    win.run_until_parked();
    drag(&mut win, (at.x.into(), at.y.into()), (160., 115.));
    assert!(model.read_with(cx, |m, _| m.screenshot_editor.is_some() && m.last_region.is_some()));
    assert!(cx.read_from_clipboard().is_none());
}

#[gpui::test]
fn a_click_on_the_guide_does_not_capture_the_display(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_keystrokes("e");
    let y = inside(&mut win, "Region aspect ratio").center().y;
    win.simulate_click(point(px(360.), y), Default::default());
    win.run_until_parked();
    picking(&mut win, Mode::Smart, true);
    drag(&mut win, (360., y.into()), (540., 490.));
    assert!(model.read_with(cx, |m, _| m.screenshot_editor.is_some() && m.last_region.is_some()));
    assert!(cx.read_from_clipboard().is_none());
}

#[gpui::test]
fn a_mode_change_does_not_move_edit_first_or_cancel(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    for (width, height) in [(800., 600.), (213., 133.)] {
        resize(&mut win, width, height);
        let edit = inside(&mut win, "Edit before saving");
        let cancel = inside(&mut win, "Cancel");
        for key in ["w", "d", "r", "m home enter"] {
            win.simulate_keystrokes(key);
            win.run_until_parked();
            assert_eq!(inside(&mut win, "Edit before saving"), edit);
            assert_eq!(inside(&mut win, "Cancel"), cancel);
        }
    }
}

#[gpui::test]
fn three_complete_shortcuts_fit_under_the_heading_at_high_scale(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    resize(&mut win, 213., 133.);
    win.simulate_keystrokes("shift-/");
    win.run_until_parked();
    let close = inside(&mut win, "Hide shortcuts");
    let first = win.debug_bounds("Drag").unwrap();
    let third = win.debug_bounds("M").unwrap();
    let list = win.debug_bounds("Shortcut rows").unwrap();
    assert!(first.top() >= close.bottom());
    assert_eq!(third.bottom(), list.bottom());
    assert_eq!(first.size.height, third.size.height);
    win.simulate_keystrokes("down");
    win.run_until_parked();
    assert_eq!(win.debug_bounds("Space").unwrap().top(), first.top());
    assert_eq!(win.debug_bounds("Click").unwrap().bottom(), list.bottom());
    win.simulate_keystrokes("end");
    win.run_until_parked();
    assert_eq!(win.debug_bounds("Esc").unwrap().bottom(), list.bottom());
}

#[gpui::test]
fn edit_first_reports_its_state_separately_from_the_capture_action(cx: &mut TestAppContext) {
    use crowbar_ui::assert_window_tree;
    use gpui::{Role, Toggled};
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    resize(&mut win, 213., 133.);
    win.simulate_keystrokes("d");
    for state in [Toggled::False, Toggled::True] {
        let tree = assert_window_tree(&mut win);
        let edit = tree.find(Role::CheckBox, "Edit before saving").unwrap();
        assert_eq!(edit.toggled, Some(state));
        assert!(tree.find(Role::Button, "Capture").is_some());
        click(&mut win, "Edit before saving");
    }
    picking(&mut win, Mode::Display, false);
}

#[gpui::test]
fn the_keyboard_cursor_and_active_capture_mode_are_separate(cx: &mut TestAppContext) {
    use gpui::{Role, Toggled};
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    resize(&mut win, 213., 133.);
    for (keys, cursor) in [
        ("m", "Smart"),
        ("right", "Region"),
        ("down", "Display"),
        ("shift-tab", "Window"),
    ] {
        win.simulate_keystrokes(keys);
        win.run_until_parked();
        let tree = crowbar_ui::capture_window_tree(&mut win).unwrap();
        let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
        for name in ["Smart", "Region", "Window", "Display"] {
            let choice = report
                .find(Role::MenuItemRadio, name)
                .unwrap_or_else(|| panic!("missing mode {name}"));
            assert_eq!(
                choice.toggled,
                Some(if name == "Smart" { Toggled::True } else { Toggled::False })
            );
            assert_eq!(choice.id == tree.focus, name == cursor, "{name} during {keys}");
        }
    }
    win.simulate_keystrokes("enter e");
    picking(&mut win, Mode::Window, true);
    win.simulate_keystrokes("m home escape d");
    picking(&mut win, Mode::Display, true);
}

#[gpui::test]
fn a_press_to_edit_cannot_save_the_original_if_edit_first_changes(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_keystrokes("e d");
    win.run_until_parked();
    let button = inside(&mut win, "Capture");
    let at = point(button.right() - px(12.), button.center().y);
    win.simulate_mouse_move(at, None, Default::default());
    win.run_until_parked();
    win.simulate_mouse_down(at, MouseButton::Left, Default::default());
    win.run_until_parked();
    win.simulate_keystrokes("e");
    win.run_until_parked();
    win.simulate_mouse_up(at, MouseButton::Left, Default::default());
    win.run_until_parked();
    picking(&mut win, Mode::Display, false);
    win.update(|w, cx| {
        let view = w.root::<Overlay>().unwrap().unwrap();
        assert!(!view.read(cx).busy);
    });
    assert!(cx.read_from_clipboard().is_none());
}

#[gpui::test]
fn an_edit_button_waiting_for_redraw_cannot_save_the_original(cx: &mut TestAppContext) {
    use gpui::{MouseDownEvent, MouseUpEvent, PlatformInput};
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    win.simulate_keystrokes("e d");
    win.run_until_parked();
    let position = inside(&mut win, "Capture").center();
    win.simulate_mouse_move(position, None, Default::default());
    win.update(|w, cx| {
        let view = w.root::<Overlay>().unwrap().unwrap();
        w.dispatch_event(
            PlatformInput::KeyDown(gpui::KeyDownEvent {
                keystroke: gpui::Keystroke::parse("e").unwrap(),
                is_held: false,
                prefer_character_input: false,
            }),
            cx,
        );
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
        assert!(!view.read(cx).busy);
    });
    picking(&mut win, Mode::Display, false);
    assert!(cx.read_from_clipboard().is_none());
}

#[gpui::test]
fn the_dimensions_leave_a_short_drag_visible_in_both_directions(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    resize(&mut win, 213., 133.);
    win.simulate_keystrokes("e r");
    for (y1, y2) in [(36., 75.), (75., 36.), (52., 107.), (107., 52.)] {
        let start = point(px(44.), px(y1));
        let end = point(px(162.), px(y2));
        win.simulate_mouse_down(start, MouseButton::Left, Default::default());
        win.simulate_mouse_move(end, MouseButton::Left, Default::default());
        win.run_until_parked();
        let dimensions = inside(&mut win, "Selection dimensions");
        assert!(
            dimensions.bottom() <= start.y.min(end.y) || dimensions.top() >= start.y.max(end.y),
            "{dimensions:?} over {start:?} to {end:?}"
        );
        win.simulate_keystrokes("escape");
        win.simulate_mouse_up(end, MouseButton::Left, Default::default());
        win.simulate_keystrokes("space");
        win.run_until_parked();
        picking(&mut win, Mode::Region, true);
    }
}

#[gpui::test]
fn a_double_click_on_hide_shortcuts_does_not_place_a_mark_open_text_or_sample(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut win = show(&model, cx);
    resize(&mut win, 1280., 800.);
    win.simulate_keystrokes("e ctrl-a");
    for (key, tool) in [
        ("c", Tool::Number),
        ("t", Tool::Text),
        ("i", Tool::Sample),
        ("f", Tool::Pen),
        ("h", Tool::Highlighter),
    ] {
        win.simulate_keystrokes(key);
        win.simulate_keystrokes("shift-/");
        win.run_until_parked();
        let position = inside(&mut win, "Hide shortcuts").center();
        click(&mut win, "Hide shortcuts");
        win.simulate_event(gpui::MouseDownEvent {
            position,
            button: MouseButton::Left,
            modifiers: Default::default(),
            click_count: 2,
            first_mouse: false,
        });
        win.simulate_event(gpui::MouseUpEvent {
            position,
            button: MouseButton::Left,
            modifiers: Default::default(),
            click_count: 2,
        });
        win.run_until_parked();
        win.update(|w, cx| {
            let view = w.root::<Overlay>().unwrap().unwrap();
            let Screen::Edit(e) = &view.read(cx).screen else {
                panic!("not editing")
            };
            let viewport = e.viewport(canvas(crate::capture_ui::window_size(w), Default::default()));
            assert!(viewport.contains(super::Pt::from_xy(position.x.into(), position.y.into())));
            assert!(
                e.picture().layers.is_empty() && e.label.is_none() && !e.dragging(),
                "{tool:?}"
            );
            assert_eq!(e.color, super::super::editor::COLORS[0]);
            assert_eq!(e.tool, tool);
        });
    }
}

fn check_menu_focus(win: &mut VisualTestContext, name: &'static str, selected: bool) {
    let bounds = inside(win, name);
    win.update(|window, cx| {
        let overlay = window.root::<Overlay>().unwrap().unwrap();
        let p = overlay.read(cx).model.read(cx).palette();
        let quads = window.painted_quads();
        let tile = quads.iter().filter(|q| q.bounds == bounds.scale(window.scale_factor()));
        let border = tile
            .clone()
            .find(|q| q.border_style == gpui::BorderStyle::Dashed && q.border_color.is_opaque())
            .unwrap();
        let fill = if selected { p.accent } else { p.canvas };
        if selected {
            assert!(
                tile.clone()
                    .any(|q| q.background.as_solid() == Some(gpui::rgb(fill).into()))
            );
        }
        let edge = u32::from(border.border_color.to_rgb()) >> 8;
        let ratio = crowbar_theme::contrast_ratio(edge, fill);
        assert!(ratio >= 3., "{name}: #{edge:06x} over #{fill:06x} at {ratio:.2}");
    });
}

#[gpui::test]
fn the_dashed_keyboard_outline_is_visible_on_filled_and_plain_screenshot_tiles(cx: &mut TestAppContext) {
    use crate::theme::Theme;
    for theme in [Theme::Dark, Theme::Light, Theme::WarmPaper] {
        for high_contrast in [false, true] {
            let model = test_model(LauncherClient::default(), cx);
            model.update(cx, |m, _| {
                m.preferences.theme = theme;
                m.preferences.high_contrast = high_contrast;
            });
            let mut win = show(&model, cx);
            resize(&mut win, 213., 133.);
            for (keys, name, current) in [
                ("m", "Smart", true),
                ("right", "Region", false),
                ("escape e ctrl-a f m", "Pen", true),
                ("right", "Highlight", false),
            ] {
                for key in keys.split_whitespace() {
                    win.simulate_keystrokes(key);
                    win.run_until_parked();
                }
                check_menu_focus(&mut win, name, current);
            }
            win.simulate_keystrokes("escape escape");
            win.run_until_parked();
        }
    }
}

#[gpui::test]
fn the_capture_and_crop_edges_survive_matching_picture_colors(cx: &mut TestAppContext) {
    use crate::theme::Theme;
    for theme in [Theme::Dark, Theme::Light] {
        for high_contrast in [false, true] {
            let model = test_model(LauncherClient::default(), cx);
            model.update(cx, |m, _| {
                m.preferences.theme = theme;
                m.preferences.high_contrast = high_contrast;
            });
            let mut win = show(&model, cx);
            for (keys, dashed) in [("w", false), ("d", false), ("e enter", true)] {
                win.simulate_keystrokes(keys);
                win.run_until_parked();
                win.update(|w, _| {
                    let scale = w.scale_factor();
                    let quads = w.painted_quads();
                    let edges: Vec<_> = quads
                        .iter()
                        .filter(|q| {
                            q.bounds.size.width.0 >= 300. * scale
                                && q.bounds.size.height.0 >= 200. * scale
                                && q.content_mask.bounds.origin == q.bounds.origin
                                && q.border_color.is_opaque()
                        })
                        .collect();
                    assert_eq!(
                        edges.len(),
                        2,
                        "{keys}: expected a contrasting pair over the frozen picture"
                    );
                    let (base, ink) = (edges[0], edges[1]);
                    assert_eq!(base.bounds, ink.bounds);
                    assert_eq!(ink.border_style == gpui::BorderStyle::Dashed, dashed);
                    assert!(
                        dashed
                            || base.content_mask.bounds.size.height.0 >= ink.content_mask.bounds.size.height.0 + scale
                    );
                    let color = |c: gpui::Hsla| u32::from(c.to_rgb()) >> 8;
                    assert!(crowbar_theme::contrast_ratio(color(base.border_color), color(ink.border_color)) >= 3.);
                });
            }
            win.simulate_keystrokes("escape");
            win.run_until_parked();
        }
    }
}

#[test]
fn compact_capture_names_both_outputs_before_any_pixels_leave_the_picker() {
    use crowbar_theme::typography::{Font, TextSize, Weight};
    use gpui::{Role, TestDispatcher, TextRun};
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    let model = test_model(LauncherClient::default(), &mut app);
    let text_size = |pixels, app: &mut TestAppContext| {
        model.update(app, |m, cx| {
            let mut catalog = crate::theme_catalog::fallback(true, None).saved.catalog;
            catalog.active.typography.locked.interface = Some(Font {
                weight: Weight::Bold,
                ..Default::default()
            });
            catalog.active.text_size = TextSize::new(pixels).unwrap();
            m.themes = Some(catalog);
            cx.refresh_windows();
            m.palette().interface
        })
    };
    text_size(13, &mut app);
    let mut win = show(&model, &mut app);
    for pixels in [11, 13, 20] {
        let face = text_size(pixels, &mut app);
        assert_eq!((face.weight, face.text_size.px()), (Weight::Bold, pixels));
        for width in [213., 209.] {
            let face = crate::ui::display_palette(model.read_with(&app, |m, _| m.palette()), width).interface;
            resize(&mut win, width, 133.);
            for _ in 0..4 {
                let tree = crowbar_ui::assert_window_tree(&mut win);
                let guide = tree
                    .controls
                    .iter()
                    .find(|c| c.role == Role::Status && c.name.contains("Save + copy"))
                    .unwrap();
                let area = guide.bounds.unwrap();
                win.update(|w, _| {
                    let run = TextRun {
                        font: face.font(),
                        len: guide.name.len(),
                        ..Default::default()
                    };
                    let line = w
                        .text_system()
                        .shape_line(guide.name.clone().into(), face.px(12.), &[run], None);
                    let needed = f64::from(f32::from(line.width()) * w.scale_factor());
                    assert!(
                        area.width() >= needed,
                        "{pixels}: {} needs {needed}, has {area:?}",
                        guide.name
                    );
                });
                win.simulate_keystrokes("tab");
                win.run_until_parked();
            }
        }
    }
    win.simulate_keystrokes("escape");
    assert!(app.read_from_clipboard().is_none());
}

#[gpui::test]
fn asking_from_the_picker_or_editor_previews_only_the_selection_and_waits_for_confirmation(cx: &mut TestAppContext) {
    cx.update(crate::composer::bind);
    for edit in [false, true] {
        let model = test_model(LauncherClient::default(), cx);
        model.update(cx, |m, _| m.agent = crate::agent::connected_controller());
        let mut win = show(&model, cx);
        if edit {
            win.simulate_keystrokes("e");
        } else {
            win.simulate_keystrokes("ctrl-shift-a");
            win.run_until_parked();
            picking(&mut win, Mode::Smart, false);
        }
        drag(&mut win, (80., 100.), (280., 220.));
        if edit {
            win.simulate_keystrokes("d");
            drag(&mut win, (345., 270.), (430., 340.));
            click(&mut win, "Ask Agent");
        }
        win.run_until_parked();
        assert!(cx.read_from_clipboard().is_none());
        assert!(model.read_with(cx, |m, _| super::super::overlay(m).is_none()
            && m.screenshot_notice.is_none()));
        assert_eq!(model.read_with(cx, |m, _| m.agent.total_staged_quotes()), 0);
        let handle = cx.windows().into_iter().next().unwrap();
        let mut quote = VisualTestContext::from_window(handle, cx);
        resize(&mut quote, 800., 600.);
        assert!(
            crowbar_ui::assert_window_tree(&mut quote)
                .find(gpui::Role::Image, "Screenshot · 300 × 180")
                .is_some()
        );
        quote.simulate_keystrokes("escape");
        quote.run_until_parked();
        assert_eq!(model.read_with(cx, |m, _| m.agent.total_staged_quotes()), 0);
        assert!(cx.read_from_clipboard().is_none());
    }
}

#[test]
fn the_picker_tools_grow_and_keep_their_labels_at_every_text_size() {
    use crate::ui::text_sizes;
    use gpui::{Font, TestDispatcher};

    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    let model = test_model(LauncherClient::default(), &mut cx);
    let mut win = show(&model, &mut cx);
    let scale = f64::from(win.update(|w, _| w.scale_factor()));
    for (width, height) in [(1280., 800.), (640., 400.), (320., 200.), (213., 133.)] {
        let mut rows = Vec::new();
        for pixels in text_sizes::WALK {
            let p = crate::ui::display_palette(text_sizes::set(&model, pixels, &mut win), width);
            let text = p.text_size();
            resize(&mut win, width, height);
            let boxes = [
                "Capture mode",
                "Edit before saving",
                "Ask Agent",
                "Shortcuts",
                "Cancel",
                "Region aspect ratio",
            ]
            .map(|name| inside(&mut win, name));
            for (i, a) in boxes.iter().enumerate() {
                for b in &boxes[i + 1..] {
                    assert!(!a.intersects(b), "{pixels} at {width} × {height}: {a:?} {b:?}");
                }
            }
            assert!(boxes[..5].windows(2).all(|pair| pair[0].right() <= pair[1].left()));
            assert!(boxes[5].top() >= boxes[4].bottom());
            let small = width < text.grow(380.) || height < text.grow(260.);
            let row = p.grow(if small { 24. } else { 28. });
            let size = p.interface.px(if small { 12. } else { 13. });
            assert!(boxes.iter().all(|b| b.size.height == row), "{pixels}: {boxes:?}");
            assert!(row >= text_sizes::line(size), "{pixels}: {row:?}");
            if width >= text.grow(213.) {
                let emphasis = Font {
                    weight: p.interface.emphasis(),
                    ..p.interface.font()
                };
                let ask = text_sizes::shaped(
                    &mut win,
                    if small { "Ask" } else { "Ask Agent" },
                    emphasis.clone(),
                    size,
                );
                assert!(
                    f64::from(f32::from(boxes[2].size.width)) * scale >= ask,
                    "{pixels}: {:?}",
                    boxes[2]
                );
                let mode =
                    text_sizes::shaped(&mut win, "Smart", emphasis, size) / scale + if small { 20. } else { 32. };
                assert!(
                    f64::from(f32::from(boxes[0].size.width)) >= mode,
                    "{pixels} at {width} × {height}: Smart needs {mode} in {:?}",
                    boxes[0]
                );
            }
            rows.push(f64::from(f32::from(row)));
        }
        assert!(text_sizes::grows_unless_cramped(&rows, width), "{rows:?}");
    }
}
