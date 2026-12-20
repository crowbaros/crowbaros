// SPDX-License-Identifier: MIT

use super::{app_entry, control_center, opened, second_click};
use crate::ui::{BAR_HEIGHT, DOCK_HEIGHT};
use gpui::{FontWeight, Role, TestAppContext, TestDispatcher, TextRun, VisualTestContext, font, px, size};

fn resize(view: &mut VisualTestContext, width: f32, height: f32) {
    view.simulate_resize(size(px(width), px(height)));
    view.run_until_parked();
}

fn fits(view: &mut VisualTestContext, width: f32, height: f32) {
    resize(view, width, height);
    let panel = view.debug_bounds("Applications panel").unwrap();
    let footer = view.debug_bounds("Applications footer");
    let bottom = if height >= 200. {
        height - DOCK_HEIGHT
    } else {
        height - 4.
    };
    assert!(
        panel.left() >= px(4.)
            && panel.right() <= px(width - 4.)
            && panel.top() >= px(BAR_HEIGHT)
            && panel.bottom() <= px(bottom),
        "{panel:?} at {width}×{height}"
    );
    if let Some(footer) = footer {
        assert!(
            footer.size.height >= px(24.) && footer.bottom() <= panel.bottom(),
            "footer {footer:?} in {panel:?}"
        );
    } else {
        assert!(view.debug_bounds("Calculation content").is_some());
    }
    let scale = f64::from(view.update(|w, _| w.scale_factor()));
    for control in crowbar_ui::assert_window_tree(view).controls {
        let Some(b) = control.bounds else { continue };
        assert!(
            b.x0 / scale >= f64::from(f32::from(panel.left()))
                && b.x1 / scale <= f64::from(f32::from(panel.right()))
                && b.y0 / scale >= f64::from(f32::from(panel.top()))
                && b.y1 / scale <= f64::from(f32::from(panel.bottom())),
            "{} {b:?} in {panel:?}",
            control.name
        );
    }
}

#[gpui::test]
fn the_launcher_leaves_room_for_search_a_result_and_its_footer(cx: &mut TestAppContext) {
    let (_, handle, mut view) = opened(cx);
    view.simulate_input("App");
    view.simulate_keystrokes("pagedown down");
    for (w, h) in [
        (213., 133.),
        (232., 145.),
        (256., 160.),
        (284., 177.),
        (320., 200.),
        (365., 228.),
        (426., 266.),
        (512., 320.),
        (640., 400.),
        (213., 133.),
    ] {
        fits(&mut view, w, h);
        let tree = crowbar_ui::assert_window_tree(&mut view);
        let selected = tree.find(Role::ListBoxOption, "App 09").unwrap();
        let input = tree
            .find(Role::TextInput, "Search apps, commands and projects")
            .unwrap();
        let footer = view.debug_bounds("Applications footer").unwrap();
        let scale = f64::from(view.update(|w, _| w.scale_factor()));
        let row = selected.bounds.unwrap();
        assert_eq!(selected.selected, Some(true));
        assert!(input.bounds.unwrap().y1 <= row.y0 && row.y1 / scale <= f64::from(f32::from(footer.top())));
        assert!((row.y1 - row.y0) / scale >= 28.);
        assert_eq!(handle.read_with(cx, |v, _| v.selected).unwrap(), 9);
    }
}

#[gpui::test]
fn a_small_calculator_and_an_empty_search_keep_their_actions_in_view(cx: &mut TestAppContext) {
    let (_, _, mut view) = opened(cx);
    view.simulate_input(">missing");
    fits(&mut view, 213., 133.);
    let empty = crowbar_ui::assert_window_tree(&mut view);
    assert!(empty.find(Role::Status, "No results found").is_some());
    let clear = control_center(&mut view, Role::Button, "Clear search");
    view.simulate_click(clear, Default::default());
    view.simulate_input("7+");
    for (w, h) in [(320., 200.), (384., 224.), (384., 244.), (384., 256.)] {
        fits(&mut view, w, h);
    }
    view.simulate_keystrokes("enter");
    assert!(cx.read_from_clipboard().is_none());
    view.simulate_input("17");
    fits(&mut view, 213., 133.);
    let copy = control_center(&mut view, Role::Button, "Copy 24");
    view.simulate_click(copy, Default::default());
    assert_eq!(cx.read_from_clipboard().unwrap().text().as_deref(), Some("24"));
}

#[test]
fn a_pinned_app_has_room_for_its_name_and_menu_on_a_narrow_display() {
    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    let (model, handle, mut view) = opened(&mut cx);
    let id = "files.desktop";
    let mut files = app_entry(id, "Files");
    files.description = "Browse and organize documents".into();
    model.update(&mut cx, |m, _| assert!(m.dock.pin(id)));
    handle.update(&mut cx, |v, _, cx| v.set_apps(vec![files], cx)).unwrap();
    view.simulate_input("files");
    resize(&mut view, 213., 133.);
    let needed = view.update(|w, _| {
        let mut face = font(crowbar_ui::FONT_UI);
        face.weight = FontWeight::SEMIBOLD;
        let run = TextRun {
            font: face,
            len: "Files".len(),
            ..Default::default()
        };
        w.text_system()
            .shape_line("Files".into(), px(13.5), &[run], None)
            .width()
    });
    let name = view.debug_bounds("Application name").unwrap();
    assert!(name.size.width >= needed, "{name:?} needs {needed:?}");
    let tree = crowbar_ui::capture_window_tree(&mut view).unwrap();
    let files = tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::ListBoxOption && node.label() == Some("Files"))
        .unwrap();
    assert_eq!(files.1.description(), Some("Browse and organize documents · In Dock"));
    let more = control_center(&mut view, Role::Button, "Actions for Files");
    view.simulate_click(more, Default::default());
    view.run_until_parked();
    second_click(&mut view, more);
    assert!(model.read_with(&cx, |m, _| m.dock.is_pinned(id)));
    assert!(handle.read_with(&cx, |v, _| v.menu.is_some() && !v.busy).unwrap());
    view.simulate_keystrokes("up up");
    for (w, h) in [(213., 133.), (320., 200.), (640., 400.), (213., 133.)] {
        fits(&mut view, w, h);
        let tree = crowbar_ui::assert_window_tree(&mut view);
        let scale = f64::from(view.update(|w, _| w.scale_factor()));
        let action = tree
            .find(Role::MenuItem, "Remove Files from Dock")
            .unwrap()
            .bounds
            .unwrap();
        let back = tree.find(Role::Button, "Back to search").unwrap().bounds.unwrap();
        assert!(
            back.y1 <= action.y0 && (action.x1 - action.x0) / scale >= 112.,
            "{action:?} {back:?}"
        );
        assert!(view.debug_bounds("Action target").unwrap().size.width >= needed);
    }
    view.simulate_keystrokes("enter");
    assert!(!model.read_with(&cx, |m, _| m.dock.is_pinned(id)));
    assert!(
        handle
            .read_with(&cx, |v, _| !v.busy && v.query == "files" && v.menu.is_none())
            .unwrap()
    );
}

#[gpui::test]
fn a_single_row_counts_choices_one_at_a_time(cx: &mut TestAppContext) {
    let (_, _, mut view) = opened(cx);
    resize(&mut view, 213., 133.);
    view.simulate_keystrokes("pagedown");
    let tree = crowbar_ui::assert_window_tree(&mut view);
    assert!(tree.find(Role::Status, "2 of 6").is_some());
    resize(&mut view, 320., 200.);
    let tree = crowbar_ui::assert_window_tree(&mut view);
    assert!(tree.find(Role::Status, "2–3 of 6").is_some());
}

#[test]
fn a_narrow_calculator_leaves_room_for_the_whole_error() {
    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    let (_, _, mut view) = opened(&mut cx);
    resize(&mut view, 213., 133.);
    view.simulate_input("7+");
    let text = view.debug_bounds("Calculation content").unwrap();
    let panel = view.debug_bounds("Applications panel").unwrap();
    assert!(
        text.size.height >= px(30.) && text.bottom() <= panel.bottom() - px(4.),
        "{text:?}"
    );
    let error = crowbar_calc::Error::Syntax.to_string();
    let tree = crowbar_ui::assert_window_tree(&mut view);
    assert!(tree.find(Role::Status, &error).is_some());
    view.simulate_input("17");
    assert_eq!(panel, view.debug_bounds("Applications panel").unwrap());
    view.simulate_keystrokes("enter");
    assert_eq!(cx.read_from_clipboard().unwrap().text().as_deref(), Some("24"));
}

#[test]
fn a_recurring_fraction_fits_beside_its_copy_icon() {
    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    let (_, handle, mut view) = opened(&mut cx);
    resize(&mut view, 213., 133.);
    view.simulate_input("1/3");
    let answer = crowbar_calc::launcher_result("1/3").unwrap().unwrap().to_string();
    let font_size = handle
        .read_with(&cx, |v, _| v.layout.answer_size(answer.len()))
        .unwrap();
    let frame = view.debug_bounds("Calculation content").unwrap();
    let required = view.update(|w, _| {
        let run = TextRun {
            font: font(crowbar_ui::FONT_MONO),
            len: answer.len(),
            ..Default::default()
        };
        w.text_system()
            .shape_line(answer.clone().into(), px(font_size), &[run], None)
            .width()
    });
    assert!(
        font_size >= 12. && required <= frame.size.width,
        "{required:?} in {frame:?}"
    );
    view.simulate_keystrokes("enter");
    assert_eq!(cx.read_from_clipboard().unwrap().text(), Some(answer));
}

#[gpui::test]
fn actions_keep_the_name_above_the_list_on_later_rows(cx: &mut TestAppContext) {
    let (model, handle, mut view) = opened(cx);
    view.simulate_input("App");
    resize(&mut view, 320., 200.);
    view.simulate_keystrokes("down");
    for (w, h) in [(320., 200.), (213., 133.), (320., 400.), (360., 350.)] {
        resize(&mut view, w, h);
        let more = control_center(&mut view, Role::Button, "Actions for App 01");
        view.simulate_click(more, Default::default());
        fits(&mut view, w, h);
        let report = crowbar_ui::assert_window_tree(&mut view);
        let back = control_center(&mut view, Role::Button, "Back to search");
        let scale = f64::from(view.update(|w, _| w.scale_factor()));
        let action = report.find(Role::MenuItem, "Open").unwrap().bounds.unwrap();
        let target = view.debug_bounds("Action target").unwrap();
        let gap = action.y0 / scale - f64::from(f32::from(target.bottom()));
        assert!((0.0..=24.0).contains(&gap), "Name to action gap {gap} at {w}×{h}");
        assert!(!report.controls.iter().any(|c| c.role == Role::ListBoxOption));
        assert!(report.find(Role::Heading, "App 01").is_some());
        view.simulate_click(back, Default::default());
        view.run_until_parked();
        assert!(
            handle
                .read_with(cx, |v, _| v.selected == 1
                    && v.query == "App"
                    && v.menu.is_none()
                    && !v.busy)
                .unwrap()
        );
    }
    view.simulate_keystrokes("shift-f10 up up enter");
    assert!(model.read_with(cx, |m, _| m.dock.is_pinned("1.desktop")));
    assert!(!model.read_with(cx, |m, _| m.dock.is_pinned("0.desktop")));
}

#[gpui::test]
fn the_selected_action_stays_visible_when_only_one_row_fits(cx: &mut TestAppContext) {
    let (_, _, mut view) = opened(cx);
    view.simulate_input("App 00");
    resize(&mut view, 213., 133.);
    for (keys, label) in [
        ("tab", "Open"),
        ("ctrl-n", "Open new window"),
        ("down", "Keep App 00 in Dock"),
        ("up", "Open new window"),
    ] {
        view.simulate_keystrokes(keys);
        fits(&mut view, 213., 133.);
        let tree = crowbar_ui::capture_window_tree(&mut view).unwrap();
        let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
        assert_eq!(tree.focus, report.find(Role::MenuItem, label).unwrap().id);
    }
}

#[gpui::test]
fn pointer_navigation_reaches_every_action_on_one_row(cx: &mut TestAppContext) {
    let (model, _, mut view) = opened(cx);
    resize(&mut view, 213., 133.);
    view.simulate_keystrokes("tab");
    for (role, label) in [
        (Role::Button, "Next action"),
        (Role::Button, "Next action"),
        (Role::MenuItem, "Keep App 00 in Dock"),
    ] {
        let at = control_center(&mut view, role, label);
        view.simulate_click(at, Default::default());
        view.run_until_parked();
    }
    assert!(model.read_with(cx, |m, _| m.dock.is_pinned("0.desktop")));
}

#[gpui::test]
fn home_headings_leave_the_first_recent_app_and_its_menu_reachable(cx: &mut TestAppContext) {
    let (model, _, mut view) = opened(cx);
    model.update(cx, |m, _| {
        m.agent = crate::agent::connected_controller();
        m.agent
            .handle_intent(crate::agent::AgentIntent::AsksWaiting(vec!["thread".into()]));
    });
    cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
    view.simulate_keystrokes("down");
    for (width, height) in [(320., 320.), (512., 400.), (800., 600.)] {
        fits(&mut view, width, height);
        let tree = crowbar_ui::assert_window_tree(&mut view);
        let bounds = |role, name| tree.find(role, name).unwrap().bounds.unwrap();
        let waiting = bounds(Role::Group, "Waiting for you");
        let group = bounds(Role::Group, "Recent");
        let recent = bounds(Role::ListBoxOption, "App 00");
        assert!(waiting.y1 <= group.y0);
        assert!(group.y0 < recent.y0 && recent.y1 <= group.y1);
        view.simulate_keystrokes("shift-f10");
        fits(&mut view, width, height);
        let tree = crowbar_ui::assert_window_tree(&mut view);
        let target = tree.find(Role::Heading, "App 00").unwrap().bounds.unwrap();
        let action = tree.find(Role::MenuItem, "Open").unwrap().bounds.unwrap();
        assert!(target.y1 <= action.y0);
        view.simulate_keystrokes("escape");
    }
}
